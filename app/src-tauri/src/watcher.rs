//! Vigia em segundo plano: salva a lista quando ela muda e avisa quando um
//! download termina ou falha.

use std::collections::HashMap;
use std::io;
use std::time::{Duration, Instant};

use rajada_queue::{save_queue, DownloadId, DownloadView, SavedItem, Status};
use tauri::{AppHandle, Emitter, Manager as _};
use tauri_plugin_notification::NotificationExt;

use crate::commands::AppState;

const WATCH_INTERVAL: Duration = Duration::from_secs(1);
/// Com nada baixando nem na fila, acorda bem menos.
const IDLE_INTERVAL: Duration = Duration::from_secs(3);
/// Progresso (bytes) é gravado no máximo a cada 5 s; mudanças de situação, na hora.
const PROGRESS_SAVE_EVERY: Duration = Duration::from_secs(5);
/// Acima disso, um aviso só resume tudo.
const MAX_SEPARATE_NOTICES: usize = 3;
pub const ERROR_EVENT: &str = "rajada://erro";

pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut saver = Saver::default();
        let mut last_status: Option<HashMap<DownloadId, Status>> = None;
        let mut interval = WATCH_INTERVAL;
        loop {
            tokio::time::sleep(interval).await;
            let state = app.state::<AppState>();
            interval = if state.manager.is_busy() {
                WATCH_INTERVAL
            } else {
                IDLE_INTERVAL
            };
            if let Some(message) = saver.tick(&app, &state).await {
                let _ = app.emit(ERROR_EVENT, message);
            }
            let (next, notices) = finished_since(&state.manager.list(), last_status.as_ref());
            last_status = Some(next);
            if state.settings().notify_on_finish {
                for notice in summarize(notices) {
                    let _ = app
                        .notification()
                        .builder()
                        .title(notice.title)
                        .body(notice.body)
                        .show();
                }
            }
        }
    });
}

/// Grava já (usado ao sair do app).
pub fn save_now(app: &AppHandle) -> io::Result<()> {
    let Some(state) = app.try_state::<AppState>() else {
        return Ok(());
    };
    if !state.persist_enabled {
        return Ok(());
    }
    let _guard = state.save_lock.lock().unwrap_or_else(|p| p.into_inner());
    save_queue(&state.paths.queue, &state.manager.export())
}

#[derive(Default)]
struct Saver {
    last_full: String,
    last_shape: String,
    last_saved_at: Option<Instant>,
    last_error: Option<String>,
}

impl Saver {
    /// Grava se preciso. Devolve uma mensagem de erro só quando ela é nova
    /// (o mesmo erro a cada segundo não vira uma enxurrada de avisos).
    async fn tick(&mut self, app: &AppHandle, state: &AppState) -> Option<String> {
        if !state.persist_enabled {
            return None;
        }
        let items = state.manager.export();
        let (full, shape) = match fingerprints(&items) {
            Ok(keys) => keys,
            Err(e) => return self.report(Err(e.into())),
        };
        let shape_changed = shape != self.last_shape;
        let progress_due = full != self.last_full
            && self
                .last_saved_at
                .is_none_or(|at| at.elapsed() >= PROGRESS_SAVE_EVERY);
        if !shape_changed && !progress_due {
            return None;
        }
        let app = app.clone();
        let result = tauri::async_runtime::spawn_blocking(move || {
            let state = app.state::<AppState>();
            let _guard = state.save_lock.lock().unwrap_or_else(|p| p.into_inner());
            save_queue(&state.paths.queue, &items)
        })
        .await
        .unwrap_or_else(|e| Err(io::Error::other(e.to_string())));
        if result.is_ok() {
            self.last_full = full;
            self.last_shape = shape;
            self.last_saved_at = Some(Instant::now());
        }
        self.report(result)
    }

    fn report(&mut self, result: io::Result<()>) -> Option<String> {
        match result {
            Ok(()) => {
                self.last_error = None;
                None
            }
            Err(e) => {
                let message = format!("Não consegui salvar a lista de downloads: {e}");
                let is_new = self.last_error.as_deref() != Some(message.as_str());
                self.last_error = Some(message.clone());
                is_new.then_some(message)
            }
        }
    }
}

/// Duas "impressões digitais" da lista: completa, e sem os bytes baixados
/// (muda só quando algo é adicionado, removido ou troca de situação).
fn fingerprints(items: &[SavedItem]) -> serde_json::Result<(String, String)> {
    let full = serde_json::to_string(items)?;
    let shape = items
        .iter()
        .map(|i| format!("{}|{:?}|{:?}|{:?}", i.url, i.status, i.path, i.error))
        .collect::<Vec<_>>()
        .join("\n");
    Ok((full, shape))
}

#[derive(Debug, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
}

/// Compara com a foto anterior e devolve avisos para quem acabou de terminar ou
/// falhar. A primeira foto (`None`) é só a base: o que já estava pronto ao abrir
/// não avisa. Um item novo conta como "na fila" antes, então um download que
/// termina em menos de um segundo também avisa.
pub fn finished_since(
    list: &[DownloadView],
    previous: Option<&HashMap<DownloadId, Status>>,
) -> (HashMap<DownloadId, Status>, Vec<Notice>) {
    let next = list.iter().map(|d| (d.id, d.status)).collect();
    let Some(previous) = previous else {
        return (next, Vec::new());
    };
    let notices = list
        .iter()
        .filter(|d| previous.get(&d.id).copied().unwrap_or(Status::Queued) != d.status)
        .filter_map(|d| match d.status {
            Status::Completed => Some(Notice {
                title: "Download concluído".into(),
                body: display_name(d),
            }),
            Status::Failed => Some(Notice {
                title: "Download falhou".into(),
                body: format!(
                    "{}: {}",
                    display_name(d),
                    d.error.as_deref().unwrap_or("erro desconhecido")
                ),
            }),
            _ => None,
        })
        .collect();
    (next, notices)
}

/// Muitos avisos de uma vez viram um só.
pub fn summarize(notices: Vec<Notice>) -> Vec<Notice> {
    if notices.len() <= MAX_SEPARATE_NOTICES {
        return notices;
    }
    let failed = notices
        .iter()
        .filter(|n| n.title == "Download falhou")
        .count();
    let done = notices.len() - failed;
    let body = match failed {
        0 => format!("{done} downloads concluídos."),
        _ => format!("{done} concluídos e {failed} com falha. Abra o Rajada para ver."),
    };
    vec![Notice {
        title: "Downloads terminados".into(),
        body,
    }]
}

pub fn display_name(d: &DownloadView) -> String {
    d.path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .or_else(|| d.file_name.clone())
        .or_else(|| {
            d.url
                .rsplit('/')
                .find(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| d.url.clone())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rajada_queue::Category;

    use super::*;

    fn view(id: DownloadId, status: Status) -> DownloadView {
        DownloadView {
            id,
            url: "https://x.com/pasta/filme.mp4".into(),
            category: Category::Video,
            status,
            downloaded: 0,
            total: None,
            path: (status == Status::Completed).then(|| PathBuf::from("C:/D/Vídeos/filme (1).mp4")),
            file_name: None,
            error: (status == Status::Failed)
                .then(|| "o servidor respondeu com o código 404".into()),
            last_try: None,
            stream: false,
            live: false,
            media_secs: 0,
        }
    }

    #[test]
    fn notifies_only_on_transition() {
        let (seen, on_load) = finished_since(
            &[view(1, Status::Completed), view(2, Status::Running)],
            None,
        );
        assert!(
            on_load.is_empty(),
            "o que já estava concluído ao abrir não avisa"
        );

        let (seen, notices) = finished_since(
            &[view(1, Status::Completed), view(2, Status::Completed)],
            Some(&seen),
        );
        assert_eq!(
            notices,
            vec![Notice {
                title: "Download concluído".into(),
                body: "filme (1).mp4".into()
            }]
        );

        let (_, again) = finished_since(&[view(2, Status::Completed)], Some(&seen));
        assert!(again.is_empty(), "não repete o aviso");
    }

    #[test]
    fn download_that_finishes_between_two_looks_still_notifies() {
        let (seen, _) = finished_since(&[], None);
        let (_, notices) = finished_since(&[view(7, Status::Completed)], Some(&seen));
        assert_eq!(notices.len(), 1);
    }

    #[test]
    fn failure_notice_carries_the_reason() {
        let previous = HashMap::from([(3, Status::Running)]);
        let (_, notices) = finished_since(&[view(3, Status::Failed)], Some(&previous));
        assert_eq!(notices[0].title, "Download falhou");
        assert!(notices[0]
            .body
            .starts_with("filme.mp4: o servidor respondeu"));
    }

    #[test]
    fn many_notices_become_one_summary() {
        let few: Vec<Notice> = (0..3)
            .map(|_| Notice {
                title: "Download concluído".into(),
                body: "a".into(),
            })
            .collect();
        assert_eq!(summarize(few).len(), 3);

        let mut many: Vec<Notice> = (0..4)
            .map(|_| Notice {
                title: "Download concluído".into(),
                body: "a".into(),
            })
            .collect();
        many.push(Notice {
            title: "Download falhou".into(),
            body: "b".into(),
        });
        let summary = summarize(many);
        assert_eq!(summary.len(), 1);
        assert_eq!(
            summary[0].body,
            "4 concluídos e 1 com falha. Abra o Rajada para ver."
        );
    }

    #[test]
    fn repeated_save_error_is_reported_once() {
        let mut saver = Saver::default();
        assert!(saver.report(Err(io::Error::other("disco cheio"))).is_some());
        assert!(saver.report(Err(io::Error::other("disco cheio"))).is_none());
        assert!(saver.report(Ok(())).is_none());
        assert!(
            saver.report(Err(io::Error::other("disco cheio"))).is_some(),
            "volta a avisar depois de melhorar"
        );
    }
}
