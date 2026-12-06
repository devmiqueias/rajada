//! Testes de ponta a ponta da fila contra um servidor de arquivos local.

use std::path::Path;
use std::time::{Duration, Instant};

use axum::Router;
use rajada_queue::{load_queue, save_queue, Category, Manager, QueueConfig, QueueError, Status};
use tower_http::services::ServeDir;

const KB: usize = 1024;
const MB: u64 = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(20);

fn sample_bytes(len: usize, seed: usize) -> Vec<u8> {
    (0..len).map(|i| ((i * 13 + seed * 7 + i / 5) % 253) as u8).collect()
}

/// Sobe um servidor (com suporte a Range) servindo os arquivos dados.
async fn serve_files(files: &[(&str, Vec<u8>)]) -> (String, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    for (name, data) in files {
        std::fs::write(root.path().join(name), data).unwrap();
    }
    let app = Router::new().fallback_service(ServeDir::new(root.path()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), root)
}

fn config(dir: &Path, max_concurrent: usize, speed_limit: u64) -> QueueConfig {
    QueueConfig {
        download_dir: dir.to_path_buf(),
        max_concurrent,
        connections_per_download: 4,
        sort_by_category: true,
        speed_limit,
    }
}

async fn wait_until(manager: &Manager, mut done: impl FnMut(&Manager) -> bool) {
    let start = Instant::now();
    while !done(manager) {
        assert!(start.elapsed() < TIMEOUT, "tempo esgotado: {:?}", manager.list());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn all_completed(manager: &Manager) -> bool {
    manager.list().iter().all(|d| d.status == Status::Completed)
}

#[tokio::test]
async fn runs_at_most_max_concurrent_and_sorts_into_category_folders() {
    let files: Vec<(&str, Vec<u8>)> =
        vec![("a.zip", sample_bytes(512 * KB, 1)), ("b.zip", sample_bytes(512 * KB, 2)), ("c.pdf", sample_bytes(512 * KB, 3))];
    let (base, _root) = serve_files(&files).await;
    let dest = tempfile::tempdir().unwrap();
    let manager = Manager::new(config(dest.path(), 1, 2 * MB));

    for (name, _) in &files {
        manager.add(&format!("{base}/{name}")).unwrap();
    }
    let mut max_running = 0;
    wait_until(&manager, |m| {
        let running = m.list().iter().filter(|d| d.status == Status::Running).count();
        max_running = max_running.max(running);
        all_completed(m)
    })
    .await;

    assert_eq!(max_running, 1);
    for (name, data) in &files {
        let folder = Category::from_file_name(name).folder();
        assert_eq!(&std::fs::read(dest.path().join(folder).join(name)).unwrap(), data, "{name}");
    }
}

#[tokio::test]
async fn pause_and_resume_finishes_byte_exact() {
    let data = sample_bytes(3 * MB as usize, 9);
    let (base, _root) = serve_files(&[("grande.iso", data.clone())]).await;
    let dest = tempfile::tempdir().unwrap();
    let manager = Manager::new(config(dest.path(), 2, MB));
    let id = manager.add(&format!("{base}/grande.iso")).unwrap();

    wait_until(&manager, |m| m.get(id).is_some_and(|d| d.downloaded > MB + MB / 4)).await;
    assert!(manager.pause(id));
    wait_until(&manager, |m| m.get(id).is_some_and(|d| d.status == Status::Paused)).await;
    tokio::time::sleep(Duration::from_millis(200)).await; // pedaço em trânsito termina de gravar
    let paused_at = manager.get(id).unwrap().downloaded;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(manager.get(id).unwrap().downloaded, paused_at, "pausado não baixa");

    manager.set_speed_limit(0);
    assert!(manager.resume(id));
    wait_until(&manager, all_completed).await;

    let view = manager.get(id).unwrap();
    assert_eq!(view.total, Some(data.len() as u64));
    assert_eq!(std::fs::read(view.path.unwrap()).unwrap(), data);
}

#[tokio::test]
async fn works_when_called_from_a_plain_thread() {
    let data = sample_bytes(300 * KB, 5);
    let (base, _root) = serve_files(&[("doc.pdf", data.clone())]).await;
    let dest = tempfile::tempdir().unwrap();
    let manager = Manager::new(config(dest.path(), 1, 0));

    // A interface chama a fila de threads que não são do Tokio.
    let from_ui = manager.clone();
    let url = format!("{base}/doc.pdf");
    let id = std::thread::spawn(move || from_ui.add(&url).unwrap()).join().unwrap();
    wait_until(&manager, all_completed).await;

    assert_eq!(std::fs::read(manager.get(id).unwrap().path.unwrap()).unwrap(), data);
    assert!(!manager.has_pending());
}

#[tokio::test]
async fn reopened_app_resumes_saved_download_byte_exact() {
    let data = sample_bytes(3 * MB as usize, 6);
    let (base, _root) = serve_files(&[("video.mp4", data.clone())]).await;
    let dest = tempfile::tempdir().unwrap();
    let saved = dest.path().join("fila.json");

    let before = Manager::new(config(dest.path(), 1, MB));
    let id = before.add(&format!("{base}/video.mp4")).unwrap();
    wait_until(&before, |m| m.get(id).is_some_and(|d| d.downloaded > MB + MB / 4)).await;
    before.stop_all();
    wait_until(&before, |m| !m.is_busy()).await;
    tokio::time::sleep(Duration::from_millis(200)).await; // tarefa solta o .part
    save_queue(&saved, &before.export()).unwrap();
    drop(before);

    let after = Manager::new(config(dest.path(), 1, 0));
    after.restore(load_queue(&saved).unwrap());
    let restored = after.list();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].status, Status::Paused);
    assert!(restored[0].downloaded > MB);
    assert_eq!(restored[0].total, Some(data.len() as u64));

    after.start_all();
    wait_until(&after, all_completed).await;
    let path = after.list()[0].path.clone().unwrap();
    assert_eq!(std::fs::read(path).unwrap(), data);
}

#[tokio::test]
async fn browser_download_with_login_fails_clearly_after_reopening() {
    let dest = tempfile::tempdir().unwrap();
    let saved = dest.path().join("fila.json");
    let before = Manager::new(config(dest.path(), 0, 0));
    let options = rajada_queue::AddOptions {
        file_name: Some("relatorio.pdf".into()),
        headers: rajada_queue::browser_headers(Some("sessao=1"), None, None),
    };
    before.add_with("http://127.0.0.1:9/relatorio.pdf", options).unwrap();
    save_queue(&saved, &before.export()).unwrap();
    let text = std::fs::read_to_string(&saved).unwrap();
    assert!(!text.contains("sessao=1"), "cookie nunca vai para o disco");

    let after = Manager::new(config(dest.path(), 1, 0));
    after.restore(load_queue(&saved).unwrap());
    let item = &after.list()[0];
    assert_eq!(item.status, Status::Failed);
    assert!(item.error.as_deref().unwrap().contains("Baixe de novo pelo navegador"));
}

#[tokio::test]
async fn rejects_non_http_urls() {
    let dest = tempfile::tempdir().unwrap();
    let manager = Manager::new(config(dest.path(), 1, 0));

    assert!(matches!(manager.add("ftp://x.com/a.zip"), Err(QueueError::InvalidUrl(_))));
    assert!(matches!(manager.add("C:\\Windows\\a.exe"), Err(QueueError::InvalidUrl(_))));
    assert!(manager.list().is_empty());
}

#[tokio::test]
async fn removing_a_running_download_stops_it() {
    let (base, _root) = serve_files(&[("lento.mp4", sample_bytes(4 * MB as usize, 4))]).await;
    let dest = tempfile::tempdir().unwrap();
    let manager = Manager::new(config(dest.path(), 1, MB / 2));
    let id = manager.add(&format!("{base}/lento.mp4")).unwrap();
    wait_until(&manager, |m| m.get(id).is_some_and(|d| d.status == Status::Running)).await;

    assert!(manager.remove(id));

    assert!(manager.get(id).is_none());
    assert!(!manager.is_busy());
    assert!(!manager.remove(id), "remover de novo não acha nada");
}
