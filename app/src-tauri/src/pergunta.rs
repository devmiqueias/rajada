//! Janelinha "Novo download": antes de começar, pergunta onde salvar cada download que
//! chega (do navegador, de um endereço copiado ou colado), como nos gerenciadores
//! clássicos. Cada pedido abre uma janela pequena por cima das outras. Os pedidos ficam
//! só na memória: os cookies do navegador nunca vão para o disco.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use rajada_queue::{AddOptions, Category, Client, DownloadId, HeaderMap};
use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Emitter, Manager as _, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use tauri_plugin_dialog::DialogExt;

use crate::commands::AppState;
use crate::copiados::decode_percent;
use crate::settings;
use crate::watcher::ERROR_EVENT;
use crate::RECEIVED_EVENT;

/// Rótulo das janelas de pergunta: `pedido-<número>` (ver `capabilities/default.json`).
pub const WINDOW_PREFIX: &str = "pedido-";
/// Janelas abertas ao mesmo tempo; os demais pedidos esperam a vez.
const MAX_OPEN: usize = 4;
/// Pedidos esperando resposta, no máximo: um site não consegue inundar a tela.
const MAX_WAITING: usize = 50;
/// Quanto esperar o site dizer o tamanho do arquivo.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const WINDOW_WIDTH: f64 = 640.0;
const WINDOW_HEIGHT: f64 = 420.0;
const GONE: &str = "Este pedido já foi respondido ou cancelado.";
/// A pergunta foi desligada pela janelinha: a janela principal atualiza as Configurações.
pub const SETTINGS_EVENT: &str = "rajada://ajustes";

struct Pending {
    url: String,
    nome: Option<String>,
    headers: HeaderMap,
    opened: bool,
}

/// Pedidos esperando a pessoa responder, em ordem de chegada.
#[derive(Default)]
pub struct Perguntas {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    items: BTreeMap<u64, Pending>,
}

impl Perguntas {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn push(&self, url: String, nome: Option<String>, headers: HeaderMap) -> Result<u64, String> {
        let mut inner = self.lock();
        if inner.items.len() >= MAX_WAITING {
            return Err("Há downloads demais esperando resposta. Responda os que estão abertos e tente de novo.".into());
        }
        inner.next += 1;
        let id = inner.next;
        inner.items.insert(
            id,
            Pending {
                url,
                nome,
                headers,
                opened: false,
            },
        );
        Ok(id)
    }

    /// Marca como abertos os próximos pedidos que cabem na tela e devolve os números deles.
    fn claim_windows(&self) -> Vec<u64> {
        let mut inner = self.lock();
        let open = inner.items.values().filter(|p| p.opened).count();
        inner
            .items
            .iter_mut()
            .filter(|(_, p)| !p.opened)
            .take(MAX_OPEN.saturating_sub(open))
            .map(|(id, p)| {
                p.opened = true;
                *id
            })
            .collect()
    }

    fn take(&self, id: u64) -> Option<Pending> {
        self.lock().items.remove(&id)
    }

    fn contains(&self, id: u64) -> bool {
        self.lock().items.contains_key(&id)
    }

    fn peek(&self, id: u64) -> Option<(String, Option<String>, HeaderMap)> {
        self.lock()
            .items
            .get(&id)
            .map(|p| (p.url.clone(), p.nome.clone(), p.headers.clone()))
    }
}

/// Guarda o pedido e abre a janela de pergunta (ou espera a vez, se já há várias abertas).
pub fn ask(
    app: &AppHandle,
    url: &str,
    nome: Option<String>,
    headers: HeaderMap,
) -> Result<(), String> {
    let parsed = tauri::Url::parse(url.trim())
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .ok_or_else(|| format!("endereço inválido (use http ou https): {url}"))?;
    let state = app
        .try_state::<AppState>()
        .ok_or("O Rajada ainda está abrindo; tente de novo.")?;
    state.perguntas.push(parsed.to_string(), nome, headers)?;
    open_waiting(app);
    Ok(())
}

fn open_waiting(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    // Uma janela que falhou libera a vaga: tenta de novo até não sobrar vaga nem pedido.
    loop {
        let ids = state.perguntas.claim_windows();
        if ids.is_empty() {
            return;
        }
        let failed = ids
            .into_iter()
            .filter(|&id| open_failed(app, &state, id))
            .count();
        if failed == 0 {
            return;
        }
    }
}

/// Abre a janela do pedido; se não der, o download entra na lista com a pasta padrão.
fn open_failed(app: &AppHandle, state: &AppState, id: u64) -> bool {
    let Err(error) = open_window(app, id) else {
        return false;
    };
    // Sem janela, o download não se perde: entra na lista com a pasta padrão.
    if let Some(pending) = state.perguntas.take(id) {
        let options = AddOptions {
            file_name: pending.nome,
            headers: pending.headers,
            ..AddOptions::default()
        };
        let _ = state.manager.add_with(&pending.url, options);
    }
    let _ = app.emit(
        ERROR_EVENT,
        format!("Não consegui abrir a janela de novo download ({error}); o download entrou na lista com a pasta padrão."),
    );
    let _ = app.emit(RECEIVED_EVENT, ());
    true
}

fn open_window(app: &AppHandle, id: u64) -> tauri::Result<()> {
    let window = WebviewWindowBuilder::new(
        app,
        format!("{WINDOW_PREFIX}{id}"),
        WebviewUrl::App(format!("pergunta.html?id={id}").into()),
    )
    .title("Rajada — Novo download")
    .inner_size(WINDOW_WIDTH, WINDOW_HEIGHT)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .always_on_top(true)
    .center()
    .focused(true)
    .build()?;
    // Pede o foco de novo já com a janela na tela: o Enter vai direto para "Começar a baixar".
    let _ = window.set_focus();
    Ok(())
}

fn close_window(app: &AppHandle, id: u64) {
    if let Some(window) = app.get_webview_window(&format!("{WINDOW_PREFIX}{id}")) {
        let _ = window.close();
    }
}

/// Janela de pergunta fechada (respondida, cancelada ou no X): esquece o pedido e abre o próximo.
pub fn on_window_destroyed(app: &AppHandle, label: &str) {
    let Some(id) = label
        .strip_prefix(WINDOW_PREFIX)
        .and_then(|n| n.parse::<u64>().ok())
    else {
        return;
    };
    if let Some(state) = app.try_state::<AppState>() {
        state.perguntas.take(id);
    }
    // Criar janela dentro do evento de outra janela pode travar no Windows: vai por outra thread.
    let app = app.clone();
    std::thread::spawn(move || open_waiting(&app));
}

/// Nome sugerido: o do navegador, senão o fim do endereço, senão o nome do site.
fn suggested_name(url: &str, nome: Option<&str>) -> String {
    if let Some(nome) = nome.map(str::trim).filter(|n| !n.is_empty()) {
        return nome.to_string();
    }
    let Ok(parsed) = tauri::Url::parse(url) else {
        return "download".into();
    };
    parsed
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .map(decode_percent)
        .filter(|last| !last.trim().is_empty())
        .or_else(|| parsed.host_str().map(str::to_string))
        .unwrap_or_else(|| "download".into())
}

/// Separa "pasta\nome.ext" e confere que é um caminho completo com nome de arquivo.
fn split_save_path(caminho: &str) -> Result<(PathBuf, String), String> {
    let caminho = caminho.trim();
    let path = PathBuf::from(caminho);
    if !path.is_absolute() {
        return Err("Escreva o caminho completo (pasta e nome do arquivo) ou use Procurar.".into());
    }
    if caminho.ends_with(['\\', '/']) {
        return Err("Falta o nome do arquivo no fim do caminho.".into());
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .ok_or("Falta o nome do arquivo no fim do caminho.")?
        .to_string();
    let dir = path
        .parent()
        .ok_or("Falta a pasta no caminho.")?
        .to_path_buf();
    Ok((dir, name))
}

#[derive(Serialize)]
pub struct CategoryFolder {
    categoria: Category,
    pasta: String,
}

#[derive(Serialize)]
pub struct PendingInfo {
    url: String,
    nome: String,
    categoria: Category,
    pastas: Vec<CategoryFolder>,
}

/// Cada janelinha só mexe no próprio pedido.
fn check_own(window: &WebviewWindow, id: u64) -> Result<(), String> {
    if window.label() == format!("{WINDOW_PREFIX}{id}") {
        Ok(())
    } else {
        Err(GONE.into())
    }
}

#[tauri::command]
pub fn pending_info(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: u64,
) -> Result<PendingInfo, String> {
    check_own(&window, id)?;
    let (url, nome, _) = state.perguntas.peek(id).ok_or(GONE)?;
    let nome = suggested_name(&url, nome.as_deref());
    let categoria = match Category::from_file_name(&nome) {
        Category::Other => Category::from_url(&url),
        known => known,
    };
    let pastas = Category::ALL
        .iter()
        .map(|&categoria| CategoryFolder {
            categoria,
            pasta: state.manager.default_dir(categoria).display().to_string(),
        })
        .collect();
    Ok(PendingInfo {
        url,
        nome,
        categoria,
        pastas,
    })
}

#[derive(Serialize)]
pub struct Sondagem {
    tamanho: Option<u64>,
    /// Nome dado pelo site; só vem quando o navegador não sugeriu nenhum.
    nome: Option<String>,
}

/// Pergunta ao site o tamanho (e o nome) do arquivo, para mostrar na janela.
#[tauri::command]
pub async fn probe_pending(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: u64,
) -> Result<Sondagem, String> {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    check_own(&window, id)?;
    let (url, nome, headers) = state.perguntas.peek(id).ok_or(GONE)?;
    let client = CLIENT.get_or_init(rajada_queue::new_client);
    match tokio::time::timeout(PROBE_TIMEOUT, rajada_queue::probe(client, &url, &headers)).await {
        Ok(Ok(info)) => Ok(Sondagem {
            tamanho: info.size,
            nome: nome.is_none().then_some(info.file_name),
        }),
        Ok(Err(error)) => Err(format!("O site não informou o tamanho ({error}).")),
        Err(_) => Err("O site demorou para informar o tamanho.".into()),
    }
}

#[derive(Deserialize)]
pub struct Resposta {
    caminho: String,
    categoria: Category,
    /// "Baixar depois": entra na lista pausado.
    depois: bool,
    nao_perguntar: bool,
}

/// `async`: criar a pasta (talvez na rede) não pode travar a interface.
#[tauri::command]
pub async fn answer_pending(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: u64,
    resposta: Resposta,
) -> Result<DownloadId, String> {
    check_own(&window, id)?;
    let (dir, name) = split_save_path(&resposta.caminho)?;
    if !state.perguntas.contains(id) {
        return Err(GONE.into());
    }
    let folder = dir.clone();
    tauri::async_runtime::spawn_blocking(move || std::fs::create_dir_all(&folder))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("Não consegui usar a pasta {}: {e}", dir.display()))?;
    let pending = state.perguntas.take(id).ok_or(GONE)?;
    // Pasta igual à padrão do tipo: o download continua seguindo a pasta padrão se ela mudar.
    let chosen = (dir != state.manager.default_dir(resposta.categoria)).then_some(dir);
    let options = AddOptions {
        file_name: Some(name),
        headers: pending.headers,
        dest_dir: chosen,
        category: Some(resposta.categoria),
        start_paused: resposta.depois,
        ..AddOptions::default()
    };
    let added = state
        .manager
        .add_with(&pending.url, options)
        .map_err(|e| e.to_string());
    if let Err(error) = &added {
        let _ = app.emit(
            ERROR_EVENT,
            format!("Não consegui começar o download: {error}"),
        );
    }
    if resposta.nao_perguntar {
        match stop_asking(&state) {
            Ok(()) => {
                let _ = app.emit(SETTINGS_EVENT, ());
            }
            Err(error) => {
                let _ = app.emit(ERROR_EVENT, error);
            }
        }
    }
    close_window(&app, id);
    let _ = app.emit(RECEIVED_EVENT, ());
    added
}

/// Desliga a pergunta e grava; volta a perguntar se marcar de novo nas Configurações.
fn stop_asking(state: &AppState) -> Result<(), String> {
    let mut changed = state.settings().clone();
    changed.ask_where_to_save = false;
    settings::save(&state.paths.settings, &changed)
        .map_err(|e| format!("Não consegui salvar a escolha de não perguntar: {e}"))?;
    *state.settings() = changed;
    Ok(())
}

#[tauri::command]
pub fn cancel_pending(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: u64,
) -> Result<(), String> {
    check_own(&window, id)?;
    state.perguntas.take(id);
    close_window(&app, id);
    Ok(())
}

/// Janela "Salvar como" do sistema, presa à janelinha de pergunta.
#[tauri::command]
pub async fn choose_save_path(window: WebviewWindow, caminho: String) -> Option<String> {
    let path = PathBuf::from(caminho.trim());
    let mut dialog = window
        .app_handle()
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Salvar como");
    if let Some(dir) = path.parent().filter(|d| d.is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        dialog = dialog.set_file_name(name);
    }
    dialog
        .blocking_save_file()
        .and_then(|picked| picked.into_path().ok())
        .map(|p| p.display().to_string())
}

/// Download pedido na janela principal (campo de endereço ou endereço copiado): pergunta
/// onde salvar, se essa opção está ligada. Devolve o número só quando entrou direto na lista.
#[tauri::command]
pub async fn new_download(app: AppHandle, url: String) -> Result<Option<DownloadId>, String> {
    let state = app.state::<AppState>();
    let ask_first = state.settings().ask_where_to_save;
    // Lista de vídeo (.m3u8): não há tamanho nem tipo para perguntar; vai direto.
    if ask_first && !rajada_queue::is_hls_url(url.trim()) {
        ask(&app, &url, None, HeaderMap::new())?;
        return Ok(None);
    }
    state.manager.add(&url).map(Some).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_at_most_a_few_windows_and_the_next_after_one_closes() {
        let perguntas = Perguntas::default();
        let ids: Vec<u64> = (0..6)
            .map(|i| {
                perguntas
                    .push(format!("https://x.com/{i}.zip"), None, HeaderMap::new())
                    .unwrap()
            })
            .collect();
        assert_eq!(perguntas.claim_windows(), ids[..MAX_OPEN].to_vec());
        assert!(
            perguntas.claim_windows().is_empty(),
            "nenhuma janela a mais enquanto as primeiras estão abertas"
        );
        perguntas.take(ids[0]);
        assert_eq!(perguntas.claim_windows(), vec![ids[MAX_OPEN]]);
    }

    #[test]
    fn refuses_a_flood_of_requests() {
        let perguntas = Perguntas::default();
        for i in 0..MAX_WAITING {
            perguntas
                .push(format!("https://x.com/{i}"), None, HeaderMap::new())
                .unwrap();
        }
        assert!(perguntas
            .push("https://x.com/a".into(), None, HeaderMap::new())
            .is_err());
    }

    #[test]
    fn suggests_browser_name_then_address_then_site() {
        assert_eq!(
            suggested_name("https://x.com/a.zip", Some("Relatório.pdf")),
            "Relatório.pdf"
        );
        assert_eq!(
            suggested_name("https://x.com/pasta/Filme%20Bom.mp4?t=1", None),
            "Filme Bom.mp4"
        );
        assert_eq!(suggested_name("https://x.com/", Some("  ")), "x.com");
    }

    #[test]
    fn save_path_needs_a_full_folder_and_a_file_name() {
        #[cfg(windows)]
        let full = r"C:\Users\ana\Downloads\aula.mp4";
        #[cfg(not(windows))]
        let full = "/home/ana/Downloads/aula.mp4";
        let (dir, name) = split_save_path(full).unwrap();
        assert_eq!(name, "aula.mp4");
        assert!(dir.ends_with("Downloads"));
        assert!(split_save_path("aula.mp4").is_err(), "sem pasta");
        assert!(
            split_save_path(&format!("{}{}", dir.display(), std::path::MAIN_SEPARATOR)).is_err(),
            "sem nome"
        );
        assert!(split_save_path("").is_err());
    }
}
