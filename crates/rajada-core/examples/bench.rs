//! Medição de velocidade do motor contra um servidor local em memória.
//!
//! Uso: `cargo run --release -p rajada-core --example bench`
//! Cenários: servidor livre (mede o próprio motor) e servidor que limita cada
//! conexão (como muitos sites fazem), com 1 e com 8 conexões.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use futures_util::StreamExt;
use rajada_core::{download, new_client, DownloadRequest, Progress};
use tokio_util::sync::CancellationToken;

const MB: usize = 1024 * 1024;
const FILE_SIZE: usize = 512 * MB;
const CHUNK: usize = 64 * 1024;
/// Limite por conexão no cenário "site que limita cada conexão".
const PER_STREAM_LIMIT: usize = 25 * MB;

#[derive(Clone)]
struct Server {
    data: Bytes,
    per_stream_limit: Option<usize>,
}

fn parse_range(value: &str) -> Option<(usize, Option<usize>)> {
    let (a, b) = value.strip_prefix("bytes=")?.split_once('-')?;
    let end = if b.is_empty() {
        None
    } else {
        Some(b.parse().ok()?)
    };
    Some((a.parse().ok()?, end))
}

async fn serve(State(srv): State<Server>, headers: HeaderMap) -> Response {
    let total = srv.data.len();
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_range);
    let (status, start, end) = match range {
        Some((a, b)) => (
            StatusCode::PARTIAL_CONTENT,
            a,
            b.unwrap_or(total - 1).min(total - 1),
        ),
        None => (StatusCode::OK, 0, total - 1),
    };
    let body = srv.data.slice(start..=end);
    let pieces: Vec<Bytes> = (0..body.len())
        .step_by(CHUNK)
        .map(|i| body.slice(i..(i + CHUNK).min(body.len())))
        .collect();
    // Ritmo por orçamento: só dorme quando está adiantado em relação ao limite
    // (pausas curtas no Windows viram 15 ms e distorceriam a medição).
    let limit = srv.per_stream_limit;
    let started = Instant::now();
    let mut sent = 0usize;
    let stream = futures_util::stream::iter(pieces).then(move |piece| {
        sent += piece.len();
        let due = limit.map(|l| started + Duration::from_secs_f64(sent as f64 / l as f64));
        async move {
            if let Some(due) = due {
                tokio::time::sleep_until(due.into()).await;
            }
            Ok::<_, std::io::Error>(piece)
        }
    });
    let mut builder = Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, "\"bench\"")
        .header(header::CONTENT_LENGTH, (end - start + 1).to_string());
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

async fn start_server(data: Bytes, per_stream_limit: Option<usize>) -> String {
    let app = Router::new()
        .route("/arquivo.bin", get(serve))
        .with_state(Server {
            data,
            per_stream_limit,
        });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("porta livre");
    let addr = listener.local_addr().expect("endereço");
    tokio::spawn(async move { axum::serve(listener, app).await.expect("servidor") });
    format!("http://{addr}/arquivo.bin")
}

async fn run(label: &str, url: &str, connections: usize) {
    let dir = tempfile::tempdir().expect("pasta temporária");
    let req = DownloadRequest {
        url: url.to_string(),
        dest_dir: dir.path().to_path_buf(),
        file_name: None,
        connections,
        limiter: None,
        headers: Default::default(),
    };
    let started = Instant::now();
    let path = download(
        &new_client(),
        &req,
        Arc::new(Progress::new()),
        CancellationToken::new(),
    )
    .await
    .expect("download do teste");
    let secs = started.elapsed().as_secs_f64();
    let size = std::fs::metadata(&path).expect("arquivo baixado").len() as f64;
    println!(
        "{label:<44} {connections:>2} conexões  {:>7.1} MB/s  ({secs:.2} s)",
        size / MB as f64 / secs
    );
}

#[tokio::main]
async fn main() {
    let data = Bytes::from((0..FILE_SIZE).map(|i| (i % 251) as u8).collect::<Vec<u8>>());
    let free = start_server(data.clone(), None).await;
    let limited = start_server(data, Some(PER_STREAM_LIMIT)).await;
    println!("Arquivo de {} MB em servidor local.", FILE_SIZE / MB);
    run("Servidor livre (limite = o próprio motor)", &free, 8).await;
    run("Servidor livre (limite = o próprio motor)", &free, 16).await;
    run("Site que limita cada conexão a 25 MB/s", &limited, 1).await;
    run("Site que limita cada conexão a 25 MB/s", &limited, 8).await;
}
