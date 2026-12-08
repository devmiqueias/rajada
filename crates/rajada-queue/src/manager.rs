//! Fila de downloads: limite de simultâneos, pausa/retomada, categorias e um
//! limite de velocidade global dividido entre todos os downloads.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use rajada_core::hls::{self, Quality, StreamRequest};
use rajada_core::{
    download, new_client, Client, DownloadRequest, EngineError, HeaderMap, Progress, RateLimiter,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;

use crate::category::Category;
use crate::persist::SavedItem;

pub type DownloadId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Queued,
    Running,
    Paused,
    Completed,
    Failed,
}

/// Foto de um download para a interface.
#[derive(Clone, Debug, Serialize)]
pub struct DownloadView {
    pub id: DownloadId,
    pub url: String,
    pub category: Category,
    pub status: Status,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub path: Option<PathBuf>,
    /// Nome escolhido ou vindo do navegador, antes de existir o arquivo final.
    pub file_name: Option<String>,
    pub error: Option<String>,
    /// Última vez que o download começou ou terminou (segundos desde 1970).
    pub last_try: Option<u64>,
    /// Vídeo HLS (`.m3u8`): gravado em pedaços, pode ser uma live.
    pub stream: bool,
    /// Gravando uma live agora.
    pub live: bool,
    /// Segundos de vídeo já gravados (só vídeos HLS).
    pub media_secs: u64,
}

/// Agora, em segundos desde 1970.
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

#[derive(Clone, Debug)]
pub struct QueueConfig {
    pub download_dir: PathBuf,
    pub max_concurrent: usize,
    pub connections_per_download: usize,
    /// Salva em subpastas como `Vídeos`, `Programas`…
    pub sort_by_category: bool,
    /// Bytes por segundo somando todos os downloads; `0` = sem limite.
    pub speed_limit: u64,
    /// Vídeos HLS em `.ts` viram `.mp4` no fim (se houver FFmpeg).
    pub convert_to_mp4: bool,
    /// Qualidade padrão dos vídeos HLS.
    pub video_quality: Quality,
}

impl QueueConfig {
    /// Pasta padrão de um tipo de arquivo: a subpasta dele, ou a pasta principal.
    pub fn default_dir(&self, category: Category) -> PathBuf {
        if self.sort_by_category {
            self.download_dir.join(category.folder())
        } else {
            self.download_dir.clone()
        }
    }
}

#[derive(Debug, Error)]
pub enum QueueError {
    #[error("endereço inválido (use http ou https): {0}")]
    InvalidUrl(String),
}

/// Opções de um download novo (vindo do navegador ou escolhidas na janela "Novo download").
#[derive(Clone, Debug, Default)]
pub struct AddOptions {
    /// Nome que o navegador ia usar (ou que a pessoa escolheu); `None` usa o nome dado pelo servidor.
    pub file_name: Option<String>,
    /// Cookies, página de origem e navegador. Ficam só na memória: nunca vão para o disco.
    pub headers: HeaderMap,
    /// Pasta escolhida pela pessoa. Fica fixa: mudar a pasta padrão depois não a altera.
    pub dest_dir: Option<PathBuf>,
    /// Tipo escolhido pela pessoa; `None` deduz pelo nome ou endereço.
    pub category: Option<Category>,
    /// "Baixar depois": entra na lista pausado, esperando a pessoa mandar começar.
    pub start_paused: bool,
    /// É um vídeo HLS mesmo sem terminar em `.m3u8` (o navegador viu o tipo do conteúdo).
    pub stream: bool,
    /// Qualidade escolhida para este vídeo; `None` usa a padrão.
    pub quality: Option<Quality>,
}

struct Entry {
    id: DownloadId,
    url: String,
    category: Category,
    file_name: Option<String>,
    headers: HeaderMap,
    last_try: Option<u64>,
    dest_dir: PathBuf,
    /// A pasta foi escolhida pela pessoa: `reconfigure` não mexe nela.
    chosen_dir: bool,
    status: Status,
    progress: Arc<Progress>,
    /// `Some` enquanto existe uma tarefa rodando (ou terminando) para este item.
    cancel: Option<CancellationToken>,
    path: Option<PathBuf>,
    error: Option<String>,
    /// Removido pelo usuário, mas a tarefa ainda está terminando: some da lista e
    /// continua ocupando a vaga até `finish`.
    removed: bool,
    stream: bool,
    quality: Option<Quality>,
    /// `Some` enquanto um vídeo HLS roda: encerra a gravação guardando o que chegou.
    stop: Option<CancellationToken>,
}

impl Entry {
    fn view(&self) -> DownloadView {
        DownloadView {
            id: self.id,
            url: self.url.clone(),
            category: self.category,
            status: self.status,
            downloaded: self.progress.downloaded(),
            total: self.progress.total(),
            path: self.path.clone(),
            file_name: self.file_name.clone(),
            error: self.error.clone(),
            last_try: self.last_try,
            stream: self.stream,
            live: self.progress.is_live(),
            media_secs: self.progress.media_secs(),
        }
    }

    /// Live sendo gravada agora: pausar não faz sentido, o certo é encerrar a gravação.
    fn recording_live(&self) -> bool {
        self.stream && self.progress.is_live() && self.stop.is_some()
    }

    fn occupies_slot(&self) -> bool {
        self.status == Status::Running || self.cancel.is_some()
    }
}

struct Inner {
    entries: Vec<Entry>,
    next_id: DownloadId,
    config: QueueConfig,
}

impl Inner {
    fn visible(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| !e.removed)
    }

    fn find_mut(&mut self, id: DownloadId) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.id == id && !e.removed)
    }
}

enum Job {
    File(DownloadRequest),
    Stream(StreamRequest, CancellationToken),
}

struct Start {
    id: DownloadId,
    job: Job,
    progress: Arc<Progress>,
    cancel: CancellationToken,
}

/// Barato de clonar: todos os clones controlam a mesma fila. Os métodos são
/// síncronos e podem ser chamados de qualquer thread (ex.: comandos da interface).
#[derive(Clone)]
pub struct Manager {
    inner: Arc<Mutex<Inner>>,
    client: Client,
    limiter: Arc<RateLimiter>,
    runtime: Handle,
}

impl Manager {
    /// Cria a fila no runtime Tokio atual. Precisa ser chamado dentro de um runtime;
    /// fora dele, use [`Manager::with_runtime`].
    pub fn new(config: QueueConfig) -> Self {
        Self::with_runtime(config, Handle::current())
    }

    pub fn with_runtime(config: QueueConfig, runtime: Handle) -> Self {
        let limiter = Arc::new(RateLimiter::new(config.speed_limit));
        let inner = Inner {
            entries: Vec::new(),
            next_id: 1,
            config,
        };
        Self {
            inner: Arc::new(Mutex::new(inner)),
            client: new_client(),
            limiter,
            runtime,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Coloca um endereço http/https na fila e já inicia se houver vaga.
    pub fn add(&self, url: &str) -> Result<DownloadId, QueueError> {
        self.add_with(url, AddOptions::default())
    }

    /// Como [`Manager::add`], com nome e cabeçalhos vindos do navegador.
    pub fn add_with(&self, url: &str, options: AddOptions) -> Result<DownloadId, QueueError> {
        let parsed =
            url::Url::parse(url.trim()).map_err(|_| QueueError::InvalidUrl(url.to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(QueueError::InvalidUrl(url.to_string()));
        }
        let stream = options.stream || hls::is_hls_url(parsed.as_str());
        let category = options
            .category
            .unwrap_or_else(|| match options.file_name.as_deref() {
                _ if stream => Category::Video,
                Some(name) => Category::from_file_name(name),
                None => Category::from_url(parsed.as_str()),
            });
        let id = {
            let mut inner = self.lock();
            let id = inner.next_id;
            inner.next_id += 1;
            let chosen_dir = options.dest_dir.is_some();
            let dest_dir = options
                .dest_dir
                .unwrap_or_else(|| inner.config.default_dir(category));
            inner.entries.push(Entry {
                id,
                url: parsed.to_string(),
                category,
                file_name: options.file_name,
                headers: options.headers,
                last_try: None,
                dest_dir,
                chosen_dir,
                status: if options.start_paused {
                    Status::Paused
                } else {
                    Status::Queued
                },
                progress: Arc::new(Progress::new()),
                cancel: None,
                path: None,
                error: None,
                removed: false,
                stream,
                quality: options.quality,
                stop: None,
            });
            id
        };
        self.pump();
        Ok(id)
    }

    pub fn pause(&self, id: DownloadId) -> bool {
        let mut inner = self.lock();
        let Some(entry) = inner.find_mut(id) else {
            return false;
        };
        if !matches!(entry.status, Status::Running | Status::Queued) {
            return false;
        }
        if entry.recording_live() {
            return entry.stop.as_ref().map(CancellationToken::cancel).is_some();
        }
        if let Some(cancel) = &entry.cancel {
            cancel.cancel();
        }
        entry.status = Status::Paused;
        true
    }

    /// Encerra a gravação de uma live guardando o que já foi gravado.
    pub fn stop_recording(&self, id: DownloadId) -> bool {
        let mut inner = self.lock();
        match inner.find_mut(id) {
            Some(entry) if entry.recording_live() => {
                entry.stop.as_ref().map(CancellationToken::cancel).is_some()
            }
            _ => false,
        }
    }

    /// Volta um item pausado ou com erro para a fila.
    pub fn resume(&self, id: DownloadId) -> bool {
        {
            let mut inner = self.lock();
            let Some(entry) = inner.find_mut(id) else {
                return false;
            };
            if !matches!(entry.status, Status::Paused | Status::Failed) {
                return false;
            }
            entry.status = Status::Queued;
            entry.error = None;
        }
        self.pump();
        true
    }

    /// Tira o item da lista, parando-o se estiver rodando. O `.part` fica no disco.
    pub fn remove(&self, id: DownloadId) -> bool {
        let running_task = {
            let mut inner = self.lock();
            let Some(pos) = inner.entries.iter().position(|e| e.id == id && !e.removed) else {
                return false;
            };
            match inner.entries[pos].cancel.clone() {
                Some(cancel) => {
                    inner.entries[pos].removed = true; // sai de vez em `finish`
                    Some(cancel)
                }
                None => {
                    inner.entries.remove(pos);
                    None
                }
            }
        };
        if let Some(cancel) = running_task {
            cancel.cancel();
        }
        self.pump();
        true
    }

    /// Usado pelo agendador: retoma tudo que está pausado.
    pub fn start_all(&self) {
        {
            let mut inner = self.lock();
            for entry in inner
                .entries
                .iter_mut()
                .filter(|e| e.status == Status::Paused)
            {
                entry.status = Status::Queued;
            }
        }
        self.pump();
    }

    /// Usado pelo agendador: pausa tudo que está rodando ou esperando.
    pub fn stop_all(&self) {
        let mut inner = self.lock();
        for entry in inner
            .entries
            .iter_mut()
            .filter(|e| matches!(e.status, Status::Running | Status::Queued))
        {
            if entry.recording_live() {
                if let Some(stop) = &entry.stop {
                    stop.cancel(); // live: encerra guardando o que foi gravado
                }
                continue;
            }
            if let Some(cancel) = &entry.cancel {
                cancel.cancel();
            }
            entry.status = Status::Paused;
        }
    }

    /// Aplica novas configurações. Vale para os próximos downloads; o limite de
    /// velocidade e o número de simultâneos valem na hora.
    /// Aplica a nova configuração. Itens que ainda não baixaram nada passam a usar a
    /// nova pasta (os já começados continuam onde está o `.part`, para poder retomar).
    pub fn reconfigure(&self, config: QueueConfig) {
        self.limiter.set_rate(config.speed_limit);
        {
            let mut inner = self.lock();
            inner.config = QueueConfig {
                max_concurrent: config.max_concurrent.max(1),
                ..config
            };
            let config = inner.config.clone();
            for entry in inner.entries.iter_mut() {
                let untouched =
                    entry.cancel.is_none() && entry.progress.downloaded() == 0 && !entry.chosen_dir;
                if untouched
                    && matches!(
                        entry.status,
                        Status::Queued | Status::Paused | Status::Failed
                    )
                {
                    entry.dest_dir = config.default_dir(entry.category);
                }
            }
        }
        self.pump();
    }

    /// Pasta onde um arquivo deste tipo vai, se a pessoa não escolher outra.
    pub fn default_dir(&self, category: Category) -> PathBuf {
        self.lock().config.default_dir(category)
    }

    pub fn set_max_concurrent(&self, max: usize) {
        self.lock().config.max_concurrent = max.max(1);
        self.pump();
    }

    /// Vale na hora, inclusive para downloads em andamento.
    pub fn set_speed_limit(&self, bytes_per_sec: u64) {
        self.limiter.set_rate(bytes_per_sec);
    }

    pub fn list(&self) -> Vec<DownloadView> {
        self.lock().visible().map(Entry::view).collect()
    }

    pub fn get(&self, id: DownloadId) -> Option<DownloadView> {
        self.lock().visible().find(|e| e.id == id).map(Entry::view)
    }

    /// `true` se há algo rodando ou esperando vaga.
    pub fn is_busy(&self) -> bool {
        self.lock()
            .visible()
            .any(|e| matches!(e.status, Status::Running | Status::Queued))
    }

    /// Foto da lista para salvar em disco.
    pub fn export(&self) -> Vec<SavedItem> {
        self.lock()
            .visible()
            .map(|e| SavedItem {
                url: e.url.clone(),
                category: e.category,
                dest_dir: e.dest_dir.clone(),
                status: e.status,
                downloaded: e.progress.downloaded(),
                total: e.progress.total(),
                path: e.path.clone(),
                error: e.error.clone(),
                file_name: e.file_name.clone(),
                needs_browser_session: e.headers.contains_key(rajada_core::COOKIE_HEADER),
                last_try: e.last_try,
                chosen_dir: e.chosen_dir,
                stream: e.stream,
            })
            .collect()
    }

    /// Recarrega uma lista salva. O que estava baixando volta como pausado, para o
    /// app não sair usando a internet sozinho ao abrir.
    pub fn restore(&self, items: Vec<SavedItem>) {
        let mut inner = self.lock();
        for item in items {
            let id = inner.next_id;
            inner.next_id += 1;
            let lost_session = item.needs_browser_session && item.status != Status::Completed;
            let status = match item.status {
                _ if lost_session => Status::Failed,
                Status::Running | Status::Queued => Status::Paused,
                other => other,
            };
            let error = if lost_session {
                Some("O login do site não fica guardado quando o Rajada fecha. Baixe de novo pelo navegador.".to_string())
            } else {
                item.error
            };
            inner.entries.push(Entry {
                id,
                url: item.url,
                category: item.category,
                file_name: item.file_name,
                headers: HeaderMap::new(),
                last_try: item.last_try,
                dest_dir: item.dest_dir,
                chosen_dir: item.chosen_dir,
                status,
                progress: Arc::new(Progress::restored(item.downloaded, item.total)),
                cancel: None,
                path: item.path,
                error,
                removed: false,
                stream: item.stream,
                quality: None,
                stop: None,
            });
        }
    }

    /// `true` se ainda há algo por terminar, contando os pausados.
    pub fn has_pending(&self) -> bool {
        self.lock()
            .visible()
            .any(|e| matches!(e.status, Status::Running | Status::Queued | Status::Paused))
    }

    /// Inicia itens da fila até preencher as vagas livres. O download roda numa
    /// tarefa própria: se ela falhar de forma inesperada (panic), o item vira
    /// `Failed` e a vaga é devolvida, em vez de ficar presa para sempre.
    fn pump(&self) {
        for start in self.claim_free_slots() {
            let manager = self.clone();
            let download_task = self.runtime.spawn(run(
                self.client.clone(),
                start.job,
                start.progress,
                start.cancel,
            ));
            self.runtime.spawn(async move {
                let outcome = download_task.await.unwrap_or_else(|e| {
                    Err(EngineError::Internal(format!(
                        "o download parou inesperadamente: {e}"
                    )))
                });
                manager.finish(start.id, outcome);
            });
        }
    }

    fn claim_free_slots(&self) -> Vec<Start> {
        let mut inner = self.lock();
        let busy = inner.entries.iter().filter(|e| e.occupies_slot()).count();
        let free = inner.config.max_concurrent.saturating_sub(busy);
        let connections = inner.config.connections_per_download;
        let (convert_to_mp4, video_quality) =
            (inner.config.convert_to_mp4, inner.config.video_quality);
        inner
            .entries
            .iter_mut()
            .filter(|e| e.status == Status::Queued && e.cancel.is_none())
            .take(free)
            .map(|entry| {
                let cancel = CancellationToken::new();
                entry.status = Status::Running;
                entry.last_try = Some(now_secs());
                entry.cancel = Some(cancel.clone());
                entry.error = None;
                let job = if entry.stream {
                    let stop = CancellationToken::new();
                    entry.stop = Some(stop.clone());
                    Job::Stream(
                        StreamRequest {
                            url: entry.url.clone(),
                            dest_dir: entry.dest_dir.clone(),
                            file_name: entry.file_name.clone(),
                            connections,
                            limiter: Some(self.limiter.clone()),
                            headers: entry.headers.clone(),
                            quality: entry.quality.unwrap_or(video_quality),
                            convert_to_mp4,
                        },
                        stop,
                    )
                } else {
                    Job::File(DownloadRequest {
                        url: entry.url.clone(),
                        dest_dir: entry.dest_dir.clone(),
                        file_name: entry.file_name.clone(),
                        connections,
                        limiter: Some(self.limiter.clone()),
                        headers: entry.headers.clone(),
                    })
                };
                Start {
                    id: entry.id,
                    job,
                    progress: entry.progress.clone(),
                    cancel,
                }
            })
            .collect()
    }

    fn finish(&self, id: DownloadId, outcome: Result<PathBuf, EngineError>) {
        {
            let mut inner = self.lock();
            if let Some(pos) = inner.entries.iter().position(|e| e.id == id && e.removed) {
                inner.entries.remove(pos); // removido pelo usuário: agora sim libera a vaga
            } else if let Some(entry) = inner.find_mut(id) {
                entry.cancel = None;
                entry.stop = None;
                entry.last_try = Some(now_secs());
                match outcome {
                    Ok(path) => {
                        entry.status = Status::Completed;
                        entry.path = Some(path);
                    }
                    // Pausado/parado: o status já foi ajustado por quem cancelou.
                    Err(EngineError::Cancelled) if entry.status == Status::Running => {
                        entry.status = Status::Paused
                    }
                    Err(EngineError::Cancelled) => {}
                    Err(err) if entry.status == Status::Running => {
                        entry.status = Status::Failed;
                        entry.error = Some(err.to_string());
                    }
                    Err(_) => {}
                }
            }
        }
        self.pump();
    }
}

async fn run(
    client: Client,
    job: Job,
    progress: Arc<Progress>,
    cancel: CancellationToken,
) -> Result<PathBuf, EngineError> {
    match job {
        Job::File(request) => {
            tokio::fs::create_dir_all(&request.dest_dir).await?;
            download(&client, &request, progress, cancel).await
        }
        Job::Stream(request, stop) => {
            tokio::fs::create_dir_all(&request.dest_dir).await?;
            hls::download_stream(&client, &request, progress, cancel, stop).await
        }
    }
}
