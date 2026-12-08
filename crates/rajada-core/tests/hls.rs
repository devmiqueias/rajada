//! Testes de ponta a ponta dos vídeos HLS contra um servidor local que imita um
//! site de vídeo: vídeo gravado, live que cresce com o tempo, vídeo protegido.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;
use rajada_core::hls::{download_stream, Quality, StreamRequest};
use rajada_core::{new_client, EngineError, Progress};
use tokio_util::sync::CancellationToken;

/// Conteúdo do pedaço `n`: fácil de conferir depois de juntar.
fn segment_bytes(n: u64) -> Vec<u8> {
    (0..20_000u64)
        .map(|i| ((i * 7 + n * 13) % 251) as u8)
        .collect()
}

fn joined(range: std::ops::Range<u64>) -> Vec<u8> {
    range.flat_map(segment_bytes).collect()
}

#[derive(Clone)]
struct Site {
    started: Instant,
    /// Pedaços da live publicados a cada este intervalo.
    live_every: Duration,
    /// A live termina depois de tantos pedaços; `None` = nunca termina.
    live_total: Option<u64>,
}

const LIVE_WINDOW: u64 = 3;

async fn master() -> &'static str {
    "#EXTM3U\n\
#EXT-X-STREAM-INF:BANDWIDTH=500000,RESOLUTION=640x360\nbaixa/lista.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=3000000,RESOLUTION=1280x720\nalta/lista.m3u8\n"
}

async fn vod(Path(quality): Path<String>) -> Response {
    if quality != "alta" {
        return (StatusCode::FORBIDDEN, "qualidade errada").into_response();
    }
    let mut text = String::from("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:0\n");
    for n in 0..5 {
        text += &format!("#EXTINF:2.0,\nseg{n}.ts\n");
    }
    text += "#EXT-X-ENDLIST\n";
    text.into_response()
}

async fn segment(Path((_, file)): Path<(String, String)>) -> Response {
    let n: u64 = file
        .trim_start_matches("seg")
        .trim_end_matches(".ts")
        .trim_end_matches(".m4s")
        .parse()
        .unwrap_or(0);
    segment_bytes(n).into_response()
}

async fn live(State(site): State<Arc<Site>>) -> String {
    let published = 1 + (site.started.elapsed().as_millis() / site.live_every.as_millis()) as u64;
    let published = site.live_total.map_or(published, |t| published.min(t));
    let first = published.saturating_sub(LIVE_WINDOW);
    let mut text = format!("#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:{first}\n");
    for n in first..published {
        text += &format!("#EXTINF:1.0,\nao-vivo/seg{n}.ts\n");
    }
    if site.live_total == Some(published) {
        text += "#EXT-X-ENDLIST\n";
    }
    text
}

async fn protegido() -> &'static str {
    "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-KEY:METHOD=AES-128,URI=\"chave.bin\"\n#EXTINF:2,\nvod/seg0.ts\n#EXT-X-ENDLIST\n"
}

async fn fmp4() -> &'static str {
    "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-MAP:URI=\"vod/init.mp4\"\n#EXTINF:2,\nvod/seg0.m4s\n#EXTINF:2,\nvod/seg1.m4s\n#EXT-X-ENDLIST\n"
}

/// Live cujo pedaço 3 some do servidor (404) antes de ser baixado.
async fn live_quebrada(State(site): State<Arc<Site>>) -> String {
    let published = 1 + (site.started.elapsed().as_millis() / site.live_every.as_millis()) as u64;
    let mut text = String::from(
        "#EXTM3U
#EXT-X-TARGETDURATION:1
#EXT-X-MEDIA-SEQUENCE:0
",
    );
    for n in 0..published.min(6) {
        text += &format!(
            "#EXTINF:1.0,
q/seg{n}.ts
"
        );
    }
    text
}

async fn segment_quebrado(Path(file): Path<String>) -> Response {
    let n: u64 = file
        .trim_start_matches("seg")
        .trim_end_matches(".ts")
        .parse()
        .unwrap_or(0);
    if n >= 3 {
        return StatusCode::NOT_FOUND.into_response();
    }
    segment_bytes(n).into_response()
}

/// Lista com trechos de um arquivo só, num servidor que ignora o pedido de trecho.
async fn trechos() -> &'static str {
    "#EXTM3U
#EXT-X-TARGETDURATION:2
#EXT-X-BYTERANGE:100@0
#EXTINF:2,
vod/seg0.ts
#EXT-X-ENDLIST
"
}

async fn init() -> &'static [u8] {
    b"CABECALHO-MP4"
}

async fn start(live_every_ms: u64, live_total: Option<u64>) -> String {
    let site = Arc::new(Site {
        started: Instant::now(),
        live_every: Duration::from_millis(live_every_ms),
        live_total,
    });
    let app = Router::new()
        .route("/curso/aula-01/master.m3u8", get(master))
        .route("/curso/aula-01/{quality}/lista.m3u8", get(vod))
        .route("/curso/aula-01/{quality}/{file}", get(segment))
        .route("/canal/live.m3u8", get(live))
        .route("/canal/{dir}/{file}", get(segment))
        .route("/protegido.m3u8", get(protegido))
        .route("/fmp4/aula.m3u8", get(fmp4))
        .route("/fmp4/vod/init.mp4", get(init))
        .route("/fmp4/{dir}/{file}", get(segment))
        .route("/quebra/live.m3u8", get(live_quebrada))
        .route("/quebra/q/{file}", get(segment_quebrado))
        .route(
            "/mudou/aula.m3u8",
            get(|| async { Redirect::temporary("/fmp4/aula.m3u8") }),
        )
        .route("/trechos/aula.m3u8", get(trechos))
        .route("/trechos/{dir}/{file}", get(segment))
        .with_state(site);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

fn request(url: String, dir: &std::path::Path) -> StreamRequest {
    StreamRequest {
        url,
        dest_dir: dir.to_path_buf(),
        file_name: None,
        connections: 4,
        limiter: None,
        headers: Default::default(),
        quality: Quality::Best,
        convert_to_mp4: false,
    }
}

#[tokio::test]
async fn downloads_recorded_video_in_best_quality_and_order() {
    let base = start(1000, None).await;
    let dir = tempfile::tempdir().unwrap();
    let progress = Arc::new(Progress::new());
    let path = download_stream(
        &new_client(),
        &request(format!("{base}/curso/aula-01/master.m3u8"), dir.path()),
        progress.clone(),
        CancellationToken::new(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        path.file_name().unwrap(),
        "aula-01.ts",
        "nome vem da pasta do vídeo, não de 'master'"
    );
    assert_eq!(std::fs::read(&path).unwrap(), joined(0..5));
    assert_eq!(progress.media_secs(), 10);
    assert_eq!(progress.total(), Some(progress.downloaded()));
    assert!(!progress.is_live());
}

#[tokio::test]
async fn records_a_live_until_it_ends_without_losing_pieces() {
    let base = start(400, Some(7)).await;
    let dir = tempfile::tempdir().unwrap();
    let path = download_stream(
        &new_client(),
        &request(format!("{base}/canal/live.m3u8"), dir.path()),
        Arc::new(Progress::new()),
        CancellationToken::new(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), joined(0..7));
}

#[tokio::test]
async fn stop_ends_the_recording_and_keeps_what_was_recorded() {
    let base = start(300, None).await;
    let dir = tempfile::tempdir().unwrap();
    let progress = Arc::new(Progress::new());
    let stop = CancellationToken::new();
    let task = {
        let (req, progress, stop) = (
            request(format!("{base}/canal/live.m3u8"), dir.path()),
            progress.clone(),
            stop.clone(),
        );
        tokio::spawn(async move {
            download_stream(
                &new_client(),
                &req,
                progress,
                CancellationToken::new(),
                stop,
            )
            .await
        })
    };
    while progress.media_secs() < 3 {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(progress.is_live());
    stop.cancel();
    let path = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let data = std::fs::read(&path).unwrap();
    let pieces = data.len() as u64 / 20_000;
    assert!(pieces >= 3);
    assert_eq!(data, joined(0..pieces), "pedaços em ordem, sem buracos");
    assert!(!progress.is_live());
}

#[tokio::test]
async fn cancel_interrupts_with_cancelled() {
    let base = start(300, None).await;
    let dir = tempfile::tempdir().unwrap();
    let cancel = CancellationToken::new();
    let task = {
        let (req, cancel) = (
            request(format!("{base}/canal/live.m3u8"), dir.path()),
            cancel.clone(),
        );
        tokio::spawn(async move {
            download_stream(
                &new_client(),
                &req,
                Arc::new(Progress::new()),
                cancel,
                CancellationToken::new(),
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    cancel.cancel();
    let outcome = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(outcome, Err(EngineError::Cancelled)));
}

#[tokio::test]
async fn refuses_protected_video_and_creates_no_file() {
    let base = start(1000, None).await;
    let dir = tempfile::tempdir().unwrap();
    let outcome = download_stream(
        &new_client(),
        &request(format!("{base}/protegido.m3u8"), dir.path()),
        Arc::new(Progress::new()),
        CancellationToken::new(),
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(outcome, Err(EngineError::Protected)));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn fmp4_video_becomes_mp4_with_header_first() {
    let base = start(1000, None).await;
    let dir = tempfile::tempdir().unwrap();
    let mut req = request(format!("{base}/fmp4/aula.m3u8"), dir.path());
    req.file_name = Some("Aula de juros.mkv".into());
    let path = download_stream(
        &new_client(),
        &req,
        Arc::new(Progress::new()),
        CancellationToken::new(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        path.file_name().unwrap(),
        "Aula de juros.mp4",
        "extensão trocada pela certa"
    );
    let mut expected = b"CABECALHO-MP4".to_vec();
    expected.extend(joined(0..2));
    assert_eq!(std::fs::read(&path).unwrap(), expected);
}

#[tokio::test]
async fn live_keeps_what_was_recorded_when_a_piece_disappears() {
    let base = start(200, None).await;
    let dir = tempfile::tempdir().unwrap();
    let progress = Arc::new(Progress::new());
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        download_stream(
            &new_client(),
            &request(format!("{base}/quebra/live.m3u8"), dir.path()),
            progress.clone(),
            CancellationToken::new(),
            CancellationToken::new(),
        ),
    )
    .await
    .unwrap();
    let path = outcome.expect("a gravação termina guardando o que veio");
    assert_eq!(std::fs::read(&path).unwrap(), joined(0..3));
    assert!(!progress.is_live());
}

#[tokio::test]
async fn redirected_list_finds_its_pieces_at_the_new_address() {
    let base = start(1000, None).await;
    let dir = tempfile::tempdir().unwrap();
    let path = download_stream(
        &new_client(),
        &request(format!("{base}/mudou/aula.m3u8"), dir.path()),
        Arc::new(Progress::new()),
        CancellationToken::new(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let mut expected = b"CABECALHO-MP4".to_vec();
    expected.extend(joined(0..2));
    assert_eq!(std::fs::read(&path).unwrap(), expected);
}

#[tokio::test]
async fn server_that_ignores_ranges_is_refused() {
    let base = start(1000, None).await;
    let dir = tempfile::tempdir().unwrap();
    let progress = Arc::new(Progress::new());
    let outcome = download_stream(
        &new_client(),
        &request(format!("{base}/trechos/aula.m3u8"), dir.path()),
        progress.clone(),
        CancellationToken::new(),
        CancellationToken::new(),
    )
    .await;
    assert!(
        matches!(outcome, Err(EngineError::Unsupported(_))),
        "{outcome:?}"
    );
    assert!(!progress.is_live());
}
