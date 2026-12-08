//! Testes de ponta a ponta do motor contra um servidor HTTP local.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use futures_util::StreamExt;
use rajada_core::{
    download, new_client, probe, DownloadRequest, EngineError, Progress, RateLimiter,
};
use tokio_util::sync::CancellationToken;

const CHUNK: usize = 16 * 1024;
const MB: u64 = 1024 * 1024;

/// Servidor de teste com versões do arquivo: `current` diz qual está publicada.
#[derive(Clone)]
struct TestServer {
    versions: Arc<Vec<Vec<u8>>>,
    current: Arc<AtomicUsize>,
    accepts_ranges: bool,
    delay_per_chunk_ms: u64,
    /// Se definido, só entrega o arquivo para quem manda este cookie (site com login).
    required_cookie: Option<&'static str>,
}

impl TestServer {
    fn new(data: Vec<u8>, accepts_ranges: bool, delay_per_chunk_ms: u64) -> Self {
        Self::with_versions(vec![data], accepts_ranges, delay_per_chunk_ms)
    }

    fn with_versions(
        versions: Vec<Vec<u8>>,
        accepts_ranges: bool,
        delay_per_chunk_ms: u64,
    ) -> Self {
        Self {
            versions: Arc::new(versions),
            current: Arc::new(AtomicUsize::new(0)),
            accepts_ranges,
            delay_per_chunk_ms,
            required_cookie: None,
        }
    }
}

fn sample_bytes(len: usize, seed: usize) -> Vec<u8> {
    (0..len)
        .map(|i| ((i * 31 + i / 7 + seed * 101) % 251) as u8)
        .collect()
}

fn parse_range(value: &str) -> Option<(u64, Option<u64>)> {
    let spec = value.strip_prefix("bytes=")?;
    let (a, b) = spec.split_once('-')?;
    let start = a.trim().parse().ok()?;
    let end = if b.trim().is_empty() {
        None
    } else {
        Some(b.trim().parse().ok()?)
    };
    Some((start, end))
}

async fn serve_file(State(srv): State<TestServer>, headers: HeaderMap) -> Response {
    if let Some(expected) = srv.required_cookie {
        if headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) != Some(expected) {
            return Response::builder()
                .status(StatusCode::FORBIDDEN)
                .body(Body::empty())
                .expect("resposta válida");
        }
    }
    let version = srv.current.load(Ordering::SeqCst);
    let data = &srv.versions[version];
    let etag = format!("\"v{version}\"");
    let total = data.len() as u64;
    let if_range_ok = headers
        .get(header::IF_RANGE)
        .is_none_or(|v| v.to_str().ok() == Some(etag.as_str()));
    let range = (srv.accepts_ranges && if_range_ok)
        .then(|| {
            headers
                .get(header::RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_range)
        })
        .flatten();
    let (status, start, end) = match range {
        Some((a, b)) => (
            StatusCode::PARTIAL_CONTENT,
            a,
            b.unwrap_or(total - 1).min(total - 1),
        ),
        None => (StatusCode::OK, 0, total - 1),
    };
    let chunks: Vec<Vec<u8>> = data[start as usize..=end as usize]
        .chunks(CHUNK)
        .map(<[u8]>::to_vec)
        .collect();
    let delay = srv.delay_per_chunk_ms;
    let stream = futures_util::stream::iter(chunks).then(move |c| async move {
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        Ok::<_, std::io::Error>(c)
    });

    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_LENGTH, end - start + 1)
        .header(
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"relatorio final.bin\"",
        );
    if srv.accepts_ranges {
        builder = builder
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::ETAG, etag);
    }
    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total}"),
        );
    }
    builder
        .body(Body::from_stream(stream))
        .expect("resposta válida")
}

async fn start_server(srv: TestServer) -> String {
    let app = Router::new()
        .route("/arquivo.bin", get(serve_file))
        .with_state(srv);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/arquivo.bin")
}

fn request(url: &str, dir: &std::path::Path, connections: usize) -> DownloadRequest {
    DownloadRequest {
        url: url.to_string(),
        dest_dir: dir.to_path_buf(),
        file_name: None,
        connections,
        limiter: None,
        headers: Default::default(),
    }
}

/// Baixa até passar de `threshold` bytes e cancela; devolve quantos bytes ficaram salvos.
async fn download_then_cancel(req: &DownloadRequest, threshold: u64) -> u64 {
    let progress = Arc::new(Progress::new());
    let cancel = CancellationToken::new();
    let watcher = {
        let (progress, cancel) = (progress.clone(), cancel.clone());
        tokio::spawn(async move {
            while progress.downloaded() < threshold {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            cancel.cancel();
        })
    };
    let outcome = download(&new_client(), req, progress.clone(), cancel).await;
    watcher.await.unwrap();
    assert!(
        matches!(outcome, Err(EngineError::Cancelled)),
        "esperava cancelamento: {outcome:?}"
    );
    progress.downloaded()
}

#[tokio::test]
async fn probe_reads_size_resumability_and_file_name() {
    let url = start_server(TestServer::new(sample_bytes(1_000_000, 0), true, 0)).await;

    let info = probe(&new_client(), &url, &Default::default())
        .await
        .unwrap();

    assert_eq!(info.size, Some(1_000_000));
    assert!(info.resumable);
    assert_eq!(info.file_name, "relatorio final.bin");
    assert_eq!(info.etag.as_deref(), Some("\"v0\""));
}

#[tokio::test]
async fn downloads_byte_exact_with_eight_connections() {
    let data = sample_bytes(5 * MB as usize + 123, 0);
    let url = start_server(TestServer::new(data.clone(), true, 0)).await;
    let dir = tempfile::tempdir().unwrap();
    let progress = Arc::new(Progress::new());

    let path = download(
        &new_client(),
        &request(&url, dir.path(), 8),
        progress.clone(),
        CancellationToken::new(),
    )
    .await
    .unwrap();

    assert_eq!(std::fs::read(&path).unwrap(), data);
    assert_eq!(progress.downloaded(), data.len() as u64);
    assert_eq!(progress.total(), Some(data.len() as u64));
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        1,
        "sem sobras .part/.rajada"
    );
}

#[tokio::test]
async fn browser_cookies_reach_every_connection() {
    let data = sample_bytes(3 * MB as usize, 0);
    let srv = TestServer {
        required_cookie: Some("sessao=ok"),
        ..TestServer::new(data.clone(), true, 0)
    };
    let url = start_server(srv).await;
    let dir = tempfile::tempdir().unwrap();

    let without = download(
        &new_client(),
        &request(&url, dir.path(), 4),
        Arc::new(Progress::new()),
        CancellationToken::new(),
    )
    .await;
    assert!(
        matches!(without, Err(EngineError::Status(403))),
        "sem cookie o site recusa: {without:?}"
    );

    let req = DownloadRequest {
        headers: rajada_core::browser_headers(Some("sessao=ok"), Some("https://site.com/"), None),
        ..request(&url, dir.path(), 4)
    };
    let path = download(
        &new_client(),
        &req,
        Arc::new(Progress::new()),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data);
}

#[tokio::test]
async fn speed_limit_is_respected_across_all_connections() {
    let data = sample_bytes(2 * MB as usize, 0);
    let url = start_server(TestServer::new(data.clone(), true, 0)).await;
    let dir = tempfile::tempdir().unwrap();
    let req = DownloadRequest {
        limiter: Some(Arc::new(RateLimiter::new(MB))),
        ..request(&url, dir.path(), 8)
    };

    let start = std::time::Instant::now();
    let path = download(
        &new_client(),
        &req,
        Arc::new(Progress::new()),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let secs = start.elapsed().as_secs_f64();

    assert_eq!(std::fs::read(&path).unwrap(), data);
    // 2 MB a 1 MB/s: 1 MB sai na rajada inicial, o outro leva ~1 s.
    assert!((0.85..2.5).contains(&secs), "levou {secs}s");
}

#[tokio::test]
async fn falls_back_to_single_stream_when_server_ignores_ranges() {
    let data = sample_bytes(700_000, 0);
    let url = start_server(TestServer::new(data.clone(), false, 0)).await;
    let dir = tempfile::tempdir().unwrap();

    let path = download(
        &new_client(),
        &request(&url, dir.path(), 8),
        Arc::new(Progress::new()),
        CancellationToken::new(),
    )
    .await
    .unwrap();

    assert_eq!(std::fs::read(&path).unwrap(), data);
}

#[tokio::test]
async fn resumes_after_cancel_without_losing_bytes() {
    let data = sample_bytes(4 * MB as usize, 0);
    let url = start_server(TestServer::new(data.clone(), true, 4)).await;
    let dir = tempfile::tempdir().unwrap();
    let req = request(&url, dir.path(), 4);

    let saved = download_then_cancel(&req, MB).await;
    let resumed_progress = Arc::new(Progress::new());
    let path = download(
        &new_client(),
        &req,
        resumed_progress.clone(),
        CancellationToken::new(),
    )
    .await
    .unwrap();

    assert_eq!(std::fs::read(&path).unwrap(), data);
    assert!(saved >= MB && saved < data.len() as u64);
    assert_eq!(resumed_progress.downloaded(), data.len() as u64);
}

#[tokio::test]
async fn restarts_instead_of_splicing_when_remote_file_changed() {
    let (old, new) = (
        sample_bytes(4 * MB as usize, 0),
        sample_bytes(4 * MB as usize, 1),
    );
    let srv = TestServer::with_versions(vec![old, new.clone()], true, 4);
    let current = srv.current.clone();
    let url = start_server(srv).await;
    let dir = tempfile::tempdir().unwrap();
    let req = request(&url, dir.path(), 4);

    download_then_cancel(&req, MB).await;
    current.store(1, Ordering::SeqCst); // servidor publica outra versão, mesmo tamanho
    let path = download(
        &new_client(),
        &req,
        Arc::new(Progress::new()),
        CancellationToken::new(),
    )
    .await
    .unwrap();

    assert_eq!(
        std::fs::read(&path).unwrap(),
        new,
        "nada da versão antiga pode sobrar"
    );
}

#[tokio::test]
async fn concurrent_downloads_with_same_name_do_not_collide() {
    let data = sample_bytes(2 * MB as usize, 0);
    let url = start_server(TestServer::new(data.clone(), true, 1)).await;
    let dir = tempfile::tempdir().unwrap();
    let client = new_client();
    let req = request(&url, dir.path(), 4);

    let (a, b) = tokio::join!(
        download(
            &client,
            &req,
            Arc::new(Progress::new()),
            CancellationToken::new()
        ),
        download(
            &client,
            &req,
            Arc::new(Progress::new()),
            CancellationToken::new()
        ),
    );
    let (a, b) = (a.unwrap(), b.unwrap());

    assert_ne!(a, b);
    assert_eq!(std::fs::read(&a).unwrap(), data);
    assert_eq!(std::fs::read(&b).unwrap(), data);
}
