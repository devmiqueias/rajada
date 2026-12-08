//! Rajada — janela, bandeja e ligação entre a interface e a fila de downloads.

// Sem janela de console no executável final.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod copiados;
mod pergunta;
mod ponte;
mod registro;
mod settings;
mod watcher;

use std::error::Error;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use rajada_queue::{browser_headers, load_queue, spawn_scheduler, AddOptions, Manager};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Emitter, Manager as _, RunEvent, WindowEvent};
use tauri_plugin_notification::NotificationExt;
use tokio_util::sync::CancellationToken;

use crate::commands::{AppPaths, AppState};

/// Só esconde a janela ao fechar se o ícone da bandeja existe (senão não haveria como voltar).
static TRAY_OK: AtomicBool = AtomicBool::new(false);
/// Avisa a interface de que chegaram downloads de fora (navegador).
pub const RECEIVED_EVENT: &str = "rajada://recebidos";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Aberto pelo navegador como ponte: atende e sai, sem janela.
    if ponte::is_host_invocation(&args) {
        std::process::exit(ponte::run_host());
    }
    tauri::Builder::default()
        // Abrir o Rajada de novo traz a janela para a frente; vindo da ponte, só recolhe os pedidos.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if args.iter().any(|a| a == ponte::INBOX_FLAG) {
                // Fora do laço de eventos: abrir janelas aqui dentro pode travar no Windows.
                let app = app.clone();
                std::thread::spawn(move || receive_from_browser(&app));
            } else {
                show_main_window(app);
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| setup(app))
        .on_window_event(|window, event| {
            // Fechar a janela esconde: os downloads continuam na bandeja.
            match event {
                WindowEvent::CloseRequested { api, .. }
                    if window.label() == "main" && TRAY_OK.load(Ordering::Relaxed) =>
                {
                    api.prevent_close();
                    let _ = window.hide();
                }
                WindowEvent::Destroyed => {
                    pergunta::on_window_destroyed(window.app_handle(), window.label())
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_downloads,
            commands::pause_download,
            commands::resume_download,
            commands::stop_recording,
            commands::ffmpeg_available,
            commands::remove_download,
            commands::start_all,
            commands::stop_all,
            commands::get_settings,
            commands::save_settings,
            commands::choose_folder,
            commands::open_download,
            commands::show_in_folder,
            commands::take_warnings,
            commands::open_link,
            commands::app_version,
            pergunta::new_download,
            pergunta::pending_info,
            pergunta::probe_pending,
            pergunta::answer_pending,
            pergunta::cancel_pending,
            pergunta::choose_save_path,
        ])
        .build(tauri::generate_context!())
        .expect("não foi possível iniciar o Rajada")
        .run(|app, event| match event {
            // Sem código = a última janela sumiu (ex.: falha do WebView); o app segue na bandeja.
            RunEvent::ExitRequested {
                api, code: None, ..
            } => api.prevent_exit(),
            RunEvent::Exit => {
                if let Err(e) = watcher::save_now(app) {
                    eprintln!("Rajada: não consegui salvar a lista ao sair: {e}");
                }
            }
            _ => {}
        });
}

fn setup(app: &mut App) -> Result<(), Box<dyn Error>> {
    let data_dir = app.path().app_data_dir()?;
    let paths = AppPaths {
        settings: data_dir.join("config.json"),
        queue: data_dir.join("fila.json"),
    };
    let default_download_dir = app
        .path()
        .download_dir()
        .or_else(|_| app.path().home_dir())
        .unwrap_or_else(|_| data_dir.clone())
        .join("Rajada");

    let (settings, settings_warning) = settings::load(&paths.settings, default_download_dir);
    let mut warnings: Vec<String> = settings_warning.into_iter().collect();
    let schedule = Arc::new(RwLock::new(settings.schedule.clone()));

    let handle = app.handle().clone();
    let manager = tauri::async_runtime::block_on(async {
        let manager = Manager::new(settings.queue_config());
        spawn_scheduler(
            manager.clone(),
            schedule.clone(),
            CancellationToken::new(),
            move |message| {
                let _ = handle.emit(watcher::ERROR_EVENT, message);
            },
        );
        manager
    });
    let persist_enabled = match load_queue(&paths.queue) {
        Ok(items) => {
            manager.restore(items);
            true
        }
        Err(e) => {
            let (message, backed_up) = backup_unreadable_queue(&paths.queue, &e);
            warnings.push(message);
            backed_up
        }
    };

    app.manage(AppState {
        manager,
        settings: Mutex::new(settings),
        schedule,
        paths,
        save_lock: Mutex::new(()),
        persist_enabled,
        startup_warnings: Mutex::new(warnings),
        perguntas: Default::default(),
    });
    match build_tray(app) {
        Ok(()) => TRAY_OK.store(true, Ordering::Relaxed),
        Err(e) => {
            // Ex.: Linux sem suporte a ícones na bandeja. O app funciona; fechar a janela encerra.
            let message = format!("Não consegui pôr o Rajada ao lado do relógio ({e}); fechar a janela vai encerrar o app.");
            if let Some(state) = app.try_state::<AppState>() {
                state
                    .startup_warnings
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(message);
            }
        }
    }
    watcher::spawn(app.handle().clone());
    copiados::spawn(app.handle().clone());

    // A janela nasce escondida (sem piscar). Aberto pela ponte, fica na bandeja e os
    // pedidos chegam com aviso; senão (ou sem bandeja) aparece normalmente.
    let from_browser = std::env::args().any(|a| a == ponte::INBOX_FLAG);
    if !from_browser || !TRAY_OK.load(Ordering::Relaxed) {
        show_main_window(app.handle());
    }
    let handle = app.handle().clone();
    std::thread::spawn(move || receive_from_browser(&handle));
    register_browser_bridge(app.handle().clone(), data_dir);
    Ok(())
}

/// Registra a ponte nos navegadores sem atrasar a abertura da janela.
fn register_browser_bridge(app: AppHandle, data_dir: std::path::PathBuf) {
    std::thread::spawn(move || {
        let result = ponte::app_executable().and_then(|exe| registro::register(&exe, &data_dir));
        if let Err(e) = result {
            let message = format!("Não consegui ligar o Rajada aos navegadores ({e}); a extensão não vai conseguir mandar downloads.");
            let _ = app.emit(watcher::ERROR_EVENT, message);
        }
    });
}

/// Põe na fila os downloads que a extensão do navegador deixou na caixa de entrada.
fn receive_from_browser(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let requests = ponte::take_inbox(&ponte::inbox_dir());
    if requests.is_empty() {
        return;
    }
    let hidden = app
        .get_webview_window("main")
        .is_none_or(|w| !w.is_visible().unwrap_or(false));
    let ask_first = state.settings().ask_where_to_save;
    for request in requests {
        let label = request.nome.clone().unwrap_or_else(|| request.url.clone());
        let headers = browser_headers(
            request.cookie.as_deref(),
            request.origem.as_deref(),
            request.navegador.as_deref(),
        );
        // Vídeo escolhido no menu da extensão: a pessoa já decidiu, vai direto para a lista.
        if ask_first && !request.video {
            // A janelinha "Novo download" aparece sozinha: não precisa de aviso.
            if let Err(e) = pergunta::ask(app, &request.url, request.nome, headers) {
                let _ = app.emit(
                    watcher::ERROR_EVENT,
                    format!("Não consegui receber {label}: {e}"),
                );
            }
            continue;
        }
        let options = AddOptions {
            file_name: request.nome,
            headers,
            stream: request.video,
            ..AddOptions::default()
        };
        let (title, body) = match state.manager.add_with(&request.url, options) {
            Ok(_) => ("Baixando no Rajada", label),
            Err(e) => {
                let _ = app.emit(
                    watcher::ERROR_EVENT,
                    format!("Não consegui receber {label}: {e}"),
                );
                ("O Rajada não conseguiu receber", label)
            }
        };
        if hidden {
            let _ = app.notification().builder().title(title).body(body).show();
        }
    }
    let _ = app.emit(RECEIVED_EVENT, ());
}

/// Guarda a lista ilegível com data e hora no nome (não apaga cópias anteriores).
/// Devolve o aviso e se é seguro voltar a gravar a lista.
fn backup_unreadable_queue(path: &Path, error: &std::io::Error) -> (String, bool) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let backup = path.with_extension(format!("json.{stamp}.bak"));
    match std::fs::rename(path, &backup) {
        Ok(()) => (
            format!("A lista de downloads salva estava ilegível ({error}); guardei uma cópia em {}.", backup.display()),
            true,
        ),
        Err(_) => (
            format!(
                "Não consegui ler a lista de downloads salva ({error}). Ela foi mantida como está e, até reiniciar o Rajada, a lista não será gravada."
            ),
            false,
        ),
    }
}

fn build_tray(app: &App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "abrir", "Abrir o Rajada", true, None::<&str>)?;
    let start = MenuItem::with_id(app, "iniciar", "Iniciar tudo", true, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pausar", "Pausar tudo", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "sair", "Sair", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &start, &pause, &separator, &quit])?;

    let mut tray = TrayIconBuilder::with_id("principal")
        .tooltip("Rajada")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "abrir" => show_main_window(app),
            "iniciar" => app.state::<AppState>().manager.start_all(),
            "pausar" => app.state::<AppState>().manager.stop_all(),
            "sair" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}
