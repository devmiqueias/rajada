use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt;
use reqwest::header::{
    HeaderMap, HeaderValue, CONTENT_RANGE, COOKIE, ETAG, IF_RANGE, RANGE, REFERER, USER_AGENT,
};
use reqwest::{Client, StatusCode};
use tokio::io::AsyncWriteExt;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::error::{EngineError, Result};
use crate::probe::{probe, RemoteInfo};
use crate::progress::Progress;
use crate::rate::RateLimiter;
use crate::segment::{plan, split_largest, Segment, MIN_SEGMENT};
use crate::state::{self, SavedState};
use crate::target::{self, sanitize_file_name, Target};

const MAX_RETRIES: u32 = 5;
const STATE_SAVE_INTERVAL: Duration = Duration::from_secs(2);
const MAX_CONNECTIONS: usize = 32;
/// Cada conexão junta até 1 MB antes de gravar: poucas gravações grandes, fora
/// das tarefas de rede, em vez de milhares de gravações pequenas.
const WRITE_BUFFER: usize = 1 << 20;
/// Maior valor aceito para um cabeçalho vindo do navegador.
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Se o arquivo mudar no servidor, recomeça do zero uma vez antes de desistir.
const MAX_ATTEMPTS_ON_REMOTE_CHANGE: usize = 2;

#[derive(Clone, Debug)]
pub struct DownloadRequest {
    pub url: String,
    pub dest_dir: PathBuf,
    /// Nome escolhido pelo usuário; `None` usa o nome sugerido pelo servidor.
    pub file_name: Option<String>,
    pub connections: usize,
    /// Limite de velocidade; o mesmo limitador pode ser dividido entre vários downloads.
    pub limiter: Option<Arc<RateLimiter>>,
    /// Cabeçalhos do navegador (ver [`browser_headers`]); vazio para endereços colados.
    pub headers: HeaderMap,
}

/// Cabeçalhos que fazem o Rajada baixar "como o navegador": cookies da sessão,
/// página de origem e identificação do navegador. Só esses três passam; valores
/// inválidos (com quebra de linha, por exemplo) são descartados.
pub fn browser_headers(
    cookie: Option<&str>,
    referer: Option<&str>,
    user_agent: Option<&str>,
) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in [
        (COOKIE, cookie),
        (REFERER, referer),
        (USER_AGENT, user_agent),
    ] {
        let Some(value) = value
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.len() <= MAX_HEADER_BYTES)
        else {
            continue;
        };
        if let Ok(value) = HeaderValue::from_str(value) {
            headers.insert(name, value);
        }
    }
    headers
}

/// Cliente HTTP compartilhado: reaproveita conexões entre downloads.
///
/// Só HTTP/1.1, de propósito: em HTTP/2 todas as conexões de um download viram
/// fluxos de uma única conexão TCP e a divisão em pedaços deixa de acelerar.
pub fn new_client() -> Client {
    Client::builder()
        .user_agent(concat!("Rajada/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .tcp_nodelay(true)
        .http1_only()
        .pool_max_idle_per_host(MAX_CONNECTIONS)
        .pool_idle_timeout(Duration::from_secs(30))
        .build()
        .expect("configuração estática do cliente HTTP")
}

/// Baixa `req.url` para `req.dest_dir`, atualizando `progress` durante o caminho.
/// Devolve o caminho final (pode ganhar sufixo ` (1)` se o nome já existir).
pub async fn download(
    client: &Client,
    req: &DownloadRequest,
    progress: Arc<Progress>,
    cancel: CancellationToken,
) -> Result<PathBuf> {
    let mut outcome = Err(EngineError::RemoteChanged);
    for _ in 0..MAX_ATTEMPTS_ON_REMOTE_CHANGE {
        outcome = download_once(client, req, progress.clone(), cancel.clone()).await;
        if !matches!(outcome, Err(EngineError::RemoteChanged)) {
            break;
        }
    }
    outcome
}

async fn download_once(
    client: &Client,
    req: &DownloadRequest,
    progress: Arc<Progress>,
    cancel: CancellationToken,
) -> Result<PathBuf> {
    let info = probe(client, &req.url, &req.headers).await?;
    progress.set_total(info.size);
    let name = sanitize_file_name(req.file_name.as_deref().unwrap_or(&info.file_name));
    let Target {
        final_path,
        part_path,
        part,
    } = target::reserve(&req.dest_dir, &name)?;

    match info.size {
        Some(size) if info.resumable && size > 0 => {
            let job = Job {
                client: client.clone(),
                url: req.url.clone(),
                info,
                size,
                connections: req.connections.clamp(1, MAX_CONNECTIONS),
                part_path: part_path.clone(),
                limiter: req.limiter.clone(),
                headers: req.headers.clone(),
            };
            segmented(job, part, progress, cancel).await?;
        }
        _ => single_stream(client, req, part, progress, cancel).await?,
    }
    let path = target::finish(&part_path, &final_path)?;
    // Falhar ao marcar não estraga o download; o arquivo já está completo.
    let _ = target::mark_from_internet(&path, &req.url);
    Ok(path)
}

struct Job {
    client: Client,
    url: String,
    info: RemoteInfo,
    size: u64,
    connections: usize,
    part_path: PathBuf,
    limiter: Option<Arc<RateLimiter>>,
    headers: HeaderMap,
}

impl Job {
    fn state_file(&self) -> PathBuf {
        state::state_path(&self.part_path)
    }

    fn saved(&self, segments: Vec<Segment>) -> SavedState {
        SavedState {
            url: self.url.clone(),
            size: self.size,
            etag: self.info.etag.clone(),
            last_modified: self.info.last_modified.clone(),
            segments,
        }
    }

    /// Retoma do `.rajada` só se ele comprovadamente vale; senão planeja do zero.
    fn initial_segments(&self, part_len: u64) -> Vec<Segment> {
        let current = self.saved(Vec::new());
        state::load(&self.state_file())
            .filter(|saved| saved.usable(&current, part_len))
            .map(|saved| saved.segments)
            .unwrap_or_else(|| plan(self.size, self.connections, MIN_SEGMENT))
    }

    /// Confere se a resposta é do mesmo arquivo e começa no byte pedido.
    fn check_response(&self, headers: &HeaderMap, from: u64) -> Result<()> {
        let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
        let range_ok = text(CONTENT_RANGE.as_str())
            .and_then(|v| v.strip_prefix("bytes "))
            .and_then(|v| {
                let (span, total) = v.split_once('/')?;
                let start: u64 = span.split_once('-')?.0.trim().parse().ok()?;
                Some(start == from && total.trim().parse::<u64>().ok() == Some(self.size))
            })
            .unwrap_or(false);
        let etag_ok = match (self.info.etag.as_deref(), text(ETAG.as_str())) {
            (Some(expected), Some(got)) => expected == got,
            _ => true,
        };
        if range_ok && etag_ok {
            Ok(())
        } else {
            Err(EngineError::RemoteChanged)
        }
    }
}

struct Slot {
    segment: Segment,
    claimed: bool,
    /// Bytes reservados por uma gravação em andamento (ainda não contados em `done`).
    inflight: u64,
}

/// Tabela de trechos + arquivo. A gravação acontece fora do lock: o trabalhador
/// reserva a faixa, grava, e só então avança `done`. Assim o estado salvo nunca
/// afirma bytes que não estão no disco e as conexões gravam em paralelo.
struct Shared {
    slots: Mutex<Vec<Slot>>,
    file: File,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Vec<Slot>> {
        self.slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn snapshot(&self) -> Vec<Segment> {
        self.lock().iter().map(|s| s.segment.clone()).collect()
    }

    /// Pega um trecho livre; se não houver, divide o maior trecho em andamento.
    /// A divisão enxerga as gravações em andamento para não cortar no meio delas.
    fn claim(&self) -> Option<usize> {
        let mut slots = self.lock();
        if let Some(idx) = slots
            .iter()
            .position(|s| !s.claimed && !s.segment.is_complete())
        {
            slots[idx].claimed = true;
            return Some(idx);
        }
        let views: Vec<Segment> = slots
            .iter()
            .map(|s| Segment {
                done: s.segment.done + s.inflight,
                ..s.segment.clone()
            })
            .collect();
        let (next, new_idx) = split_largest(&views, MIN_SEGMENT)?;
        let old = std::mem::take(&mut *slots);
        *slots = next
            .into_iter()
            .enumerate()
            .map(|(i, view)| match old.get(i) {
                Some(prev) => Slot {
                    segment: Segment {
                        done: prev.segment.done,
                        ..view
                    },
                    ..*prev
                },
                None => Slot {
                    segment: view,
                    claimed: true,
                    inflight: 0,
                },
            })
            .collect();
        Some(new_idx)
    }

    fn release(&self, idx: usize) {
        self.lock()[idx].claimed = false;
    }

    /// Faixa ainda pendente do trecho, ou `None` se já terminou.
    fn pending_range(&self, idx: usize) -> Option<(u64, u64)> {
        let slots = self.lock();
        let seg = &slots[idx].segment;
        (!seg.is_complete()).then(|| (seg.cursor(), seg.end - 1))
    }

    /// Reserva até `len` bytes logo depois do que já está reservado, respeitando o
    /// fim atual do trecho (que pode ter encolhido por uma divisão). Devolve quantos cabem.
    fn reserve(&self, idx: usize, len: usize) -> usize {
        let mut slots = self.lock();
        let slot = &mut slots[idx];
        let room = slot.segment.remaining().saturating_sub(slot.inflight);
        let take = room.min(len as u64);
        slot.inflight += take;
        take as usize
    }

    /// Bytes gravados no disco: passam de reservados para feitos.
    fn commit(&self, idx: usize, written: u64) -> bool {
        let mut slots = self.lock();
        let slot = &mut slots[idx];
        slot.inflight -= written;
        slot.segment.done += written;
        slot.segment.is_complete()
    }

    /// Gravação que falhou: libera a reserva (esses bytes serão pedidos de novo).
    fn unreserve(&self, idx: usize, len: u64) {
        let mut slots = self.lock();
        slots[idx].inflight = slots[idx].inflight.saturating_sub(len);
    }
}

/// Pedaços recebidos de um trecho e ainda não gravados, a partir de `offset`.
/// Guarda os próprios `Bytes` da rede (sem copiar) e grava todos de uma vez.
struct PendingWrite {
    idx: usize,
    offset: u64,
    pieces: Vec<Bytes>,
    len: usize,
}

impl PendingWrite {
    fn new(idx: usize, offset: u64) -> Self {
        Self {
            idx,
            offset,
            pieces: Vec::new(),
            len: 0,
        }
    }

    fn push(&mut self, piece: Bytes) {
        self.len += piece.len();
        self.pieces.push(piece);
    }

    /// Grava o que estiver juntado numa thread de E/S (não trava a rede).
    /// Devolve `true` quando o trecho ficou completo.
    async fn flush(&mut self, shared: &Arc<Shared>, progress: &AtomicU64) -> Result<bool> {
        if self.len == 0 {
            return Ok(shared.pending_range(self.idx).is_none());
        }
        let pieces = std::mem::take(&mut self.pieces);
        let len = std::mem::take(&mut self.len) as u64;
        let (offset, target) = (self.offset, shared.clone());
        let joined = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            let mut at = offset;
            for piece in &pieces {
                write_all_at(&target.file, piece, at)?;
                at += piece.len() as u64;
            }
            Ok(())
        })
        .await;
        let result = match joined {
            Ok(result) => result,
            Err(e) => {
                self.forget(shared, progress, len);
                return Err(EngineError::Internal(format!("gravação interrompida: {e}")));
            }
        };
        if let Err(e) = result {
            self.forget(shared, progress, len);
            return Err(e.into());
        }
        self.offset += len;
        Ok(shared.commit(self.idx, len))
    }

    fn forget(&self, shared: &Shared, progress: &AtomicU64, len: u64) {
        shared.unreserve(self.idx, len);
        progress.fetch_sub(len, Ordering::Relaxed);
    }
}

async fn segmented(
    job: Job,
    file: File,
    progress: Arc<Progress>,
    cancel: CancellationToken,
) -> Result<()> {
    let job = Arc::new(job);
    let segments = job.initial_segments(file.metadata()?.len());
    file.set_len(job.size)?;
    progress
        .downloaded
        .store(segments.iter().map(|s| s.done).sum(), Ordering::Relaxed);

    let slots = segments
        .into_iter()
        .map(|segment| Slot {
            segment,
            claimed: false,
            inflight: 0,
        })
        .collect();
    let shared = Arc::new(Shared {
        slots: Mutex::new(slots),
        file,
    });
    let run = cancel.child_token();
    let saver = spawn_state_saver(job.clone(), shared.clone(), run.clone());

    let workers: Vec<_> = (0..job.connections)
        .map(|_| spawn_worker(job.clone(), shared.clone(), progress.clone(), run.clone()))
        .collect();
    let first_error = collect_first_error(workers).await;
    run.cancel();
    let _ = saver.await;

    let segments = shared.snapshot();
    if let Some(err) = first_error.filter(|_| !segments.iter().all(Segment::is_complete)) {
        persist_after_error(&job, &shared, segments, &err);
        return Err(err);
    }
    shared.file.sync_data()?;
    drop(shared); // fecha o arquivo antes de movê-lo (exigência do Windows)
    let _ = std::fs::remove_file(job.state_file());
    Ok(())
}

/// Depois de pausa/erro: guarda o progresso para retomar, ou apaga o estado se o
/// arquivo remoto mudou (a próxima tentativa recomeça do zero). Uma falha aqui não
/// substitui o erro original, que é o que o usuário precisa ver.
fn persist_after_error(job: &Job, shared: &Shared, segments: Vec<Segment>, err: &EngineError) {
    if matches!(err, EngineError::RemoteChanged) {
        let _ = std::fs::remove_file(job.state_file());
        return;
    }
    if shared.file.sync_data().is_ok() {
        let _ = state::save(&job.state_file(), &job.saved(segments));
    }
}

fn spawn_state_saver(job: Arc<Job>, shared: Arc<Shared>, run: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = run.cancelled() => break,
                _ = tokio::time::sleep(STATE_SAVE_INTERVAL) => {
                    let (job, shared) = (job.clone(), shared.clone());
                    // Foto primeiro, sync depois: tudo que a foto conta já está no disco.
                    // Uma falha aqui só adia o salvamento; o salvamento final é feito à parte.
                    let _ = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                        let segments = shared.snapshot();
                        shared.file.sync_data()?;
                        state::save(&job.state_file(), &job.saved(segments))
                    })
                    .await;
                }
            }
        }
    })
}

fn spawn_worker(
    job: Arc<Job>,
    shared: Arc<Shared>,
    progress: Arc<Progress>,
    run: CancellationToken,
) -> JoinHandle<Result<()>> {
    tokio::spawn(async move {
        let outcome = worker(&job, &shared, &progress.downloaded, &run).await;
        if outcome.is_err() {
            run.cancel(); // um erro fatal para os demais trabalhadores
        }
        outcome
    })
}

/// O erro "de verdade" tem prioridade sobre os cancelamentos que ele provocou.
async fn collect_first_error(workers: Vec<JoinHandle<Result<()>>>) -> Option<EngineError> {
    let mut first: Option<EngineError> = None;
    for handle in workers {
        let outcome = match handle.await {
            Ok(outcome) => outcome,
            Err(join) if join.is_panic() => Err(EngineError::Internal(
                "um trabalhador parou inesperadamente".into(),
            )),
            Err(_) => Err(EngineError::Cancelled),
        };
        if let Err(e) = outcome {
            if first
                .as_ref()
                .is_none_or(|f| matches!(f, EngineError::Cancelled))
            {
                first = Some(e);
            }
        }
    }
    first
}

async fn worker(
    job: &Job,
    shared: &Arc<Shared>,
    progress: &AtomicU64,
    cancel: &CancellationToken,
) -> Result<()> {
    while let Some(idx) = shared.claim() {
        let mut attempt = 0;
        loop {
            match fetch_segment(job, shared, idx, progress, cancel).await {
                Ok(()) => break,
                Err(e) if e.is_retryable() && attempt < MAX_RETRIES => {
                    attempt += 1;
                    let backoff = Duration::from_millis(250 * 2u64.pow(attempt));
                    tokio::select! {
                        _ = cancel.cancelled() => return Err(EngineError::Cancelled),
                        _ = tokio::time::sleep(backoff) => {}
                    }
                }
                Err(e) => return Err(e),
            }
        }
        shared.release(idx);
    }
    Ok(())
}

async fn fetch_segment(
    job: &Job,
    shared: &Arc<Shared>,
    idx: usize,
    progress: &AtomicU64,
    cancel: &CancellationToken,
) -> Result<()> {
    let Some((from, to)) = shared.pending_range(idx) else {
        return Ok(());
    };
    let mut request = job
        .client
        .get(&job.url)
        .headers(job.headers.clone())
        .header(RANGE, format!("bytes={from}-{to}"));
    if let Some(validator) = job.info.if_range_validator() {
        request = request.header(IF_RANGE, validator);
    }
    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err(EngineError::Cancelled),
        r = request.send() => r?,
    };
    match resp.status() {
        StatusCode::PARTIAL_CONTENT => job.check_response(resp.headers(), from)?,
        // `If-Range` falhou: o servidor mandou o arquivo inteiro porque ele mudou.
        StatusCode::OK => return Err(EngineError::RemoteChanged),
        other => return Err(EngineError::Status(other.as_u16())),
    }
    let mut pending = PendingWrite::new(idx, from);
    let outcome = receive(job, shared, resp, &mut pending, progress, cancel).await;
    if let Err(original) = outcome {
        // Pausa/erro: grava o que já chegou para não baixar de novo na retomada.
        // Se a gravação falhar (ex.: disco cheio), esse é o erro que importa mostrar.
        return match pending.flush(shared, progress).await {
            Err(disk) if !matches!(original, EngineError::Cancelled) => Err(disk),
            _ => Err(original),
        };
    }
    outcome
}

/// Lê o corpo da resposta, juntando em `pending` e gravando a cada `WRITE_BUFFER`.
async fn receive(
    job: &Job,
    shared: &Arc<Shared>,
    resp: reqwest::Response,
    pending: &mut PendingWrite,
    progress: &AtomicU64,
    cancel: &CancellationToken,
) -> Result<()> {
    let mut body = resp.bytes_stream();
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => return Err(EngineError::Cancelled),
            n = body.next() => n,
        };
        let Some(chunk) = next else {
            return match pending.flush(shared, progress).await? {
                true => Ok(()),
                false => Err(EngineError::Incomplete),
            };
        };
        let chunk = chunk?;
        throttle(job.limiter.as_deref(), chunk.len(), cancel).await?;
        let take = shared.reserve(pending.idx, chunk.len());
        let segment_end = take < chunk.len();
        if take > 0 {
            pending.push(chunk.slice(..take));
        }
        // Conta na hora para a tela; volta atrás se a gravação falhar.
        progress.fetch_add(take as u64, Ordering::Relaxed);
        if (segment_end || pending.len >= WRITE_BUFFER) && pending.flush(shared, progress).await? {
            return Ok(());
        }
        if segment_end {
            // O trecho encolheu (divisão) e já está todo reservado e gravado.
            return Ok(());
        }
    }
}

/// Espera o limitador liberar `bytes`, sem impedir o cancelamento.
pub(crate) async fn throttle(
    limiter: Option<&RateLimiter>,
    bytes: usize,
    cancel: &CancellationToken,
) -> Result<()> {
    let Some(limiter) = limiter else {
        return Ok(());
    };
    tokio::select! {
        _ = cancel.cancelled() => Err(EngineError::Cancelled),
        _ = limiter.acquire(bytes) => Ok(()),
    }
}

/// Servidor sem suporte a trechos: uma conexão só, do início ao fim.
async fn single_stream(
    client: &Client,
    req: &DownloadRequest,
    file: File,
    progress: Arc<Progress>,
    cancel: CancellationToken,
) -> Result<()> {
    let limiter = req.limiter.as_deref();
    progress.downloaded.store(0, Ordering::Relaxed);
    let resp = client
        .get(&req.url)
        .headers(req.headers.clone())
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(EngineError::Status(resp.status().as_u16()));
    }
    file.set_len(0)?;
    let mut out = tokio::io::BufWriter::with_capacity(1 << 20, tokio::fs::File::from_std(file));
    let mut body = resp.bytes_stream();
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => return Err(EngineError::Cancelled),
            n = body.next() => n,
        };
        let Some(chunk) = next else { break };
        let chunk = chunk?;
        throttle(limiter, chunk.len(), &cancel).await?;
        out.write_all(&chunk).await?;
        progress
            .downloaded
            .fetch_add(chunk.len() as u64, Ordering::Relaxed);
    }
    out.flush().await?;
    out.into_inner().sync_data().await?;
    Ok(())
}

#[cfg(windows)]
fn write_all_at(file: &File, mut buf: &[u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = file.seek_write(buf, offset)?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        buf = &buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(unix)]
fn write_all_at(file: &File, buf: &[u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, buf, offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(size: u64, etag: Option<&str>) -> Job {
        Job {
            client: Client::new(),
            url: "http://x/a".into(),
            info: RemoteInfo {
                size: Some(size),
                resumable: true,
                file_name: "a".into(),
                etag: etag.map(Into::into),
                last_modified: None,
            },
            size,
            connections: 4,
            part_path: PathBuf::from("a.part"),
            limiter: None,
            headers: HeaderMap::new(),
        }
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        pairs
            .iter()
            .map(|(k, v)| (k.parse().unwrap(), v.parse().unwrap()))
            .collect()
    }

    #[test]
    fn check_response_requires_matching_offset_size_and_etag() {
        let j = job(1000, Some("\"v1\""));
        let good = headers(&[("content-range", "bytes 200-999/1000"), ("etag", "\"v1\"")]);
        assert!(j.check_response(&good, 200).is_ok());
        let wrong_start = headers(&[("content-range", "bytes 0-999/1000")]);
        assert!(matches!(
            j.check_response(&wrong_start, 200),
            Err(EngineError::RemoteChanged)
        ));
        let wrong_size = headers(&[("content-range", "bytes 200-999/2000")]);
        assert!(j.check_response(&wrong_size, 200).is_err());
        let wrong_etag = headers(&[("content-range", "bytes 200-999/1000"), ("etag", "\"v2\"")]);
        assert!(j.check_response(&wrong_etag, 200).is_err());
        assert!(
            j.check_response(&HeaderMap::new(), 200).is_err(),
            "206 sem Content-Range"
        );
    }

    #[test]
    fn split_never_cuts_into_a_write_in_progress() {
        let dir = tempfile::tempdir().unwrap();
        let file = File::create(dir.path().join("f")).unwrap();
        let seg = Segment {
            start: 0,
            end: 8 * MIN_SEGMENT,
            done: 0,
        };
        let shared = Shared {
            slots: Mutex::new(vec![Slot {
                segment: seg,
                claimed: true,
                inflight: 3 * MIN_SEGMENT,
            }]),
            file,
        };

        let new_idx = shared.claim().expect("ainda cabe uma divisão");

        let segs = shared.snapshot();
        assert!(
            segs[new_idx].start >= 3 * MIN_SEGMENT,
            "novo trecho começa depois da gravação em andamento"
        );
        assert_eq!(segs[0].done, 0, "done não inclui bytes ainda não gravados");
    }

    #[test]
    fn reserve_stops_at_segment_end_and_commit_moves_bytes_to_done() {
        let dir = tempfile::tempdir().unwrap();
        let file = File::create(dir.path().join("f")).unwrap();
        let seg = Segment {
            start: 0,
            end: 100,
            done: 0,
        };
        let shared = Shared {
            slots: Mutex::new(vec![Slot {
                segment: seg,
                claimed: true,
                inflight: 0,
            }]),
            file,
        };

        assert_eq!(shared.reserve(0, 60), 60);
        assert_eq!(shared.reserve(0, 60), 40, "só cabe o que falta no trecho");
        assert_eq!(shared.reserve(0, 10), 0);
        assert!(!shared.commit(0, 60));
        shared.unreserve(0, 40);
        assert_eq!(shared.snapshot()[0].done, 60);
        assert_eq!(
            shared.reserve(0, 100),
            40,
            "a reserva liberada volta a valer"
        );
        assert!(shared.commit(0, 40), "trecho completo");
    }

    #[test]
    fn browser_headers_keep_only_valid_known_values() {
        let h = browser_headers(
            Some("sessao=abc"),
            Some("https://site.com/pagina"),
            Some("Mozilla/5.0"),
        );
        assert_eq!(h.len(), 3);
        assert_eq!(h[COOKIE], "sessao=abc");

        let bad = browser_headers(Some("a=1\r\nX-Injetado: 1"), Some("  "), None);
        assert!(bad.is_empty(), "quebra de linha e vazio são descartados");
        let huge = "a".repeat(MAX_HEADER_BYTES + 1);
        assert!(browser_headers(Some(&huge), None, None).is_empty());
    }
}
