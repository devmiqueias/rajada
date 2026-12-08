//! Vigia da área de transferência: quando a pessoa copia o endereço de um arquivo
//! (vídeo, música, programa, compactado, documento), o Rajada oferece baixar.
//! Nunca baixa sozinho; só pergunta.
//!
//! No Windows ele só consulta o contador de mudanças do sistema e lê o texto quando
//! algo novo foi copiado: não prende a área de transferência nem atrapalha outros
//! programas.

use std::time::Duration;

use rajada_queue::Category;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager as _};
use tauri_plugin_notification::NotificationExt;

use crate::commands::AppState;

pub const COPIED_EVENT: &str = "rajada://copiado";
/// No Windows a checagem é só um contador; no Linux cada leitura conversa com o
/// dono da área de transferência, então olha com menos frequência.
const CHECK_EVERY: Duration = if cfg!(windows) {
    Duration::from_millis(800)
} else {
    Duration::from_millis(1500)
};
/// Desligado nas configurações: só confere de vez em quando se voltou a valer.
const CHECK_WHEN_OFF: Duration = Duration::from_secs(5);
const MAX_URL_BYTES: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Copied {
    pub url: String,
    pub nome: String,
}

/// O texto copiado é o endereço de um arquivo que vale oferecer?
/// Precisa ser um endereço http/https sozinho, cujo nome termina num tipo conhecido.
pub fn download_address(text: &str) -> Option<Copied> {
    let url = text.trim();
    let lower = url.to_ascii_lowercase();
    let web = lower.starts_with("http://") || lower.starts_with("https://");
    if !web || url.len() > MAX_URL_BYTES || url.chars().any(char::is_whitespace) {
        return None;
    }
    if Category::from_url(url) == Category::Other {
        return None;
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let raw = path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(url);
    Some(Copied {
        url: url.to_string(),
        nome: decode_percent(raw),
    })
}

/// `Aula%20de%20viol%C3%A3o.mp4` → `Aula de violão.mp4` (só para mostrar o nome).
pub(crate) fn decode_percent(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn spawn(app: AppHandle) {
    std::thread::Builder::new()
        .name("rajada-copiados".into())
        .spawn(move || watch(&app))
        .map(drop)
        .unwrap_or_else(|e| eprintln!("Rajada: vigia da área de transferência não iniciou: {e}"));
}

fn watch(app: &AppHandle) {
    let mut clipboard = Clipboard::new();
    let mut last_offered = String::new();
    loop {
        let enabled = app
            .try_state::<AppState>()
            .is_some_and(|s| s.settings().watch_clipboard);
        std::thread::sleep(if enabled { CHECK_EVERY } else { CHECK_WHEN_OFF });
        if !enabled {
            // Desligado: não lê nada; ao religar, o que estiver copiado vira a nova base.
            clipboard.forget();
            continue;
        }
        let Some(text) = clipboard.new_text() else {
            continue;
        };
        let Some(copied) = download_address(&text) else {
            continue;
        };
        if copied.url == last_offered {
            continue;
        }
        last_offered = copied.url.clone();
        offer(app, copied);
    }
}

fn offer(app: &AppHandle, copied: Copied) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if state
        .manager
        .list()
        .iter()
        .any(|d| d.url.trim_end_matches('/') == copied.url.trim_end_matches('/'))
    {
        return; // já está na lista
    }
    let hidden = app
        .get_webview_window("main")
        .is_none_or(|w| !w.is_visible().unwrap_or(false));
    if hidden {
        let _ = app
            .notification()
            .builder()
            .title("Endereço de arquivo copiado")
            .body(format!("Abra o Rajada para baixar {}.", copied.nome))
            .show();
    }
    let _ = app.emit(COPIED_EVENT, copied);
}

/// Lê o texto só quando algo novo foi copiado. A primeira leitura vira a base:
/// o que já estava copiado antes de abrir o Rajada não é oferecido.
struct Clipboard {
    #[cfg(windows)]
    last_sequence: Option<u32>,
    #[cfg(not(windows))]
    last_text: Option<String>,
    reader: Option<arboard::Clipboard>,
}

impl Clipboard {
    fn new() -> Self {
        Self {
            #[cfg(windows)]
            last_sequence: None,
            #[cfg(not(windows))]
            last_text: None,
            reader: None,
        }
    }

    fn read_text(&mut self) -> Option<String> {
        if self.reader.is_none() {
            self.reader = arboard::Clipboard::new().ok();
        }
        self.reader.as_mut()?.get_text().ok()
    }

    /// Esquece a base (vigia desligado): nada é lido enquanto isso.
    fn forget(&mut self) {
        #[cfg(windows)]
        {
            self.last_sequence = None;
        }
        #[cfg(not(windows))]
        {
            self.last_text = None;
        }
    }

    #[cfg(windows)]
    fn new_text(&mut self) -> Option<String> {
        // SAFETY: função do Windows sem parâmetros e sem efeitos colaterais.
        let sequence =
            unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() };
        match self.last_sequence {
            None => {
                self.last_sequence = Some(sequence); // primeira olhada: só a base
                None
            }
            Some(last) if last == sequence => None,
            Some(_) => {
                // Só conta como visto se deu para ler (outro programa pode estar segurando).
                let text = self.read_text()?;
                self.last_sequence = Some(sequence);
                Some(text)
            }
        }
    }

    #[cfg(not(windows))]
    fn new_text(&mut self) -> Option<String> {
        let text = self.read_text()?;
        let first = self.last_text.is_none();
        if self.last_text.as_deref() == Some(text.as_str()) {
            return None;
        }
        self.last_text = Some(text.clone());
        (!first).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_only_single_web_addresses_of_known_file_types() {
        let got =
            download_address("  https://site.com/arquivos/Filme%20Bom.mp4?token=1#x \n").unwrap();
        assert_eq!(
            got.url,
            "https://site.com/arquivos/Filme%20Bom.mp4?token=1#x"
        );
        assert_eq!(got.nome, "Filme Bom.mp4");
        assert_eq!(
            decode_percent("viol%C3%A3o%2"),
            "violão%2",
            "sequência incompleta fica como está"
        );
        assert!(download_address("http://x.com/setup.EXE").is_some());

        for text in [
            "https://site.com/pagina",
            "https://site.com/noticia.html",
            "ftp://site.com/a.zip",
            "veja https://site.com/a.zip",
            "https://site.com/a.zip https://site.com/b.zip",
            "C:\\Users\\x\\a.zip",
            "",
        ] {
            assert!(download_address(text).is_none(), "{text:?}");
        }
        let long = format!("https://site.com/{}.zip", "a".repeat(MAX_URL_BYTES));
        assert!(download_address(&long).is_none());
    }
}
