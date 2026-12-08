//! Comandos chamados pela interface (via `invoke`). Cada um valida a entrada e
//! devolve mensagens de erro já em português, prontas para mostrar.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use rajada_queue::{DownloadId, DownloadView, Manager, Schedule, Status};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::pergunta::Perguntas;
use crate::settings::{self, Settings};

pub struct AppPaths {
    pub settings: PathBuf,
    pub queue: PathBuf,
}

pub struct AppState {
    pub manager: Manager,
    pub settings: Mutex<Settings>,
    pub schedule: Arc<RwLock<Schedule>>,
    pub paths: AppPaths,
    /// Uma gravação da lista por vez (vigia e saída do app usam o mesmo arquivo temporário).
    pub save_lock: Mutex<()>,
    /// Falso quando a lista salva não pôde ser lida nem copiada: não sobrescrever.
    pub persist_enabled: bool,
    /// Avisos do início (ex.: configuração inválida), mostrados uma vez na interface.
    pub startup_warnings: Mutex<Vec<String>>,
    /// Downloads esperando a pessoa dizer onde salvar.
    pub perguntas: Perguntas,
}

impl AppState {
    pub fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn finished_path(&self, id: DownloadId) -> Result<PathBuf, String> {
        let path = self
            .manager
            .get(id)
            .filter(|d| d.status == Status::Completed)
            .and_then(|d| d.path)
            .ok_or_else(|| "O arquivo ainda não está pronto.".to_string())?;
        if !path.is_file() {
            return Err("O arquivo não está mais na pasta (foi movido ou apagado).".into());
        }
        Ok(path)
    }
}

#[tauri::command]
pub fn list_downloads(state: State<'_, AppState>) -> Vec<DownloadView> {
    state.manager.list()
}

#[tauri::command]
pub fn pause_download(state: State<'_, AppState>, id: DownloadId) -> bool {
    state.manager.pause(id)
}

/// O FFmpeg está no computador (para converter vídeos em MP4).
#[tauri::command]
pub async fn ffmpeg_available() -> bool {
    tauri::async_runtime::spawn_blocking(|| rajada_queue::find_ffmpeg().is_some())
        .await
        .unwrap_or(false)
}

/// Encerra a gravação de uma live, guardando o que já foi gravado.
#[tauri::command]
pub fn stop_recording(state: State<'_, AppState>, id: DownloadId) -> bool {
    state.manager.stop_recording(id)
}

#[tauri::command]
pub fn resume_download(state: State<'_, AppState>, id: DownloadId) -> bool {
    state.manager.resume(id)
}

#[tauri::command]
pub fn remove_download(state: State<'_, AppState>, id: DownloadId) -> bool {
    state.manager.remove(id)
}

#[tauri::command]
pub fn start_all(state: State<'_, AppState>) {
    state.manager.start_all();
}

#[tauri::command]
pub fn stop_all(state: State<'_, AppState>) {
    state.manager.stop_all();
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings().clone()
}

/// Valida, grava em disco e só então aplica: se a gravação falhar, nada muda.
#[tauri::command]
pub fn save_settings(state: State<'_, AppState>, settings: Settings) -> Result<Settings, String> {
    settings.validate()?;
    std::fs::create_dir_all(&settings.download_dir).map_err(|e| {
        format!(
            "Não consegui usar a pasta {}: {e}",
            settings.download_dir.display()
        )
    })?;
    settings::save(&state.paths.settings, &settings)
        .map_err(|e| format!("Não consegui salvar as configurações: {e}"))?;
    state.manager.reconfigure(settings.queue_config());
    *state.schedule.write().unwrap_or_else(|p| p.into_inner()) = settings.schedule.clone();
    *state.settings() = settings.clone();
    Ok(settings)
}

/// `async` para a janela de escolher pasta não travar a thread principal.
#[tauri::command]
pub async fn choose_folder(app: AppHandle) -> Option<String> {
    app.dialog()
        .file()
        .blocking_pick_folder()
        .and_then(|picked| picked.into_path().ok())
        .map(|path| path.display().to_string())
}

#[tauri::command]
pub fn open_download(
    app: AppHandle,
    state: State<'_, AppState>,
    id: DownloadId,
) -> Result<(), String> {
    let path = state.finished_path(id)?;
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| format!("Não consegui abrir o arquivo: {e}"))
}

#[tauri::command]
pub fn show_in_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    id: DownloadId,
) -> Result<(), String> {
    let path = state.finished_path(id)?;
    app.opener()
        .reveal_item_in_dir(path)
        .map_err(|e| format!("Não consegui abrir a pasta: {e}"))
}

/// Endereços dos créditos ("Sobre o Rajada"). Ficam fixos aqui: a interface só escolhe qual abrir.
const CREDIT_LINKS: [(&str, &str); 3] = [
    ("github", "https://github.com/devmiqueias"),
    ("linkedin", "https://www.linkedin.com/in/miqueias-brandao/"),
    ("codigo", "https://github.com/devmiqueias/rajada"),
];

#[tauri::command]
pub fn open_link(app: AppHandle, qual: String) -> Result<(), String> {
    let url = CREDIT_LINKS
        .iter()
        .find(|(key, _)| *key == qual)
        .map(|(_, url)| *url)
        .ok_or("Link desconhecido.")?;
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| format!("Não consegui abrir o navegador: {e}"))
}

#[tauri::command]
pub fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[tauri::command]
pub fn take_warnings(state: State<'_, AppState>) -> Vec<String> {
    std::mem::take(
        &mut *state
            .startup_warnings
            .lock()
            .unwrap_or_else(|p| p.into_inner()),
    )
}
