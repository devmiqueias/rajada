//! Lista de downloads salva em disco (`fila.json`), para sobreviver ao fechar o app.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::category::Category;
use crate::manager::Status;

const FORMAT_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedItem {
    pub url: String,
    pub category: Category,
    pub dest_dir: PathBuf,
    pub status: Status,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub path: Option<PathBuf>,
    pub error: Option<String>,
    /// Nome sugerido pelo navegador (listas antigas não têm este campo).
    #[serde(default)]
    pub file_name: Option<String>,
    /// Veio do navegador com cookies de login. Os cookies não são salvos; se o download
    /// não terminou antes de fechar o app, ele precisa ser pedido de novo pelo navegador.
    #[serde(default)]
    pub needs_browser_session: bool,
    #[serde(default)]
    pub last_try: Option<u64>,
    /// A pasta foi escolhida pela pessoa (não segue mudanças da pasta padrão).
    #[serde(default)]
    pub chosen_dir: bool,
    /// Vídeo HLS (`.m3u8`).
    #[serde(default)]
    pub stream: bool,
}

#[derive(Serialize, Deserialize)]
struct SavedQueue {
    version: u32,
    items: Vec<SavedItem>,
}

/// Grava num temporário e renomeia: um desligamento no meio nunca deixa o arquivo pela metade.
pub fn save_queue(path: &Path, items: &[SavedItem]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let doc = SavedQueue {
        version: FORMAT_VERSION,
        items: items.to_vec(),
    };
    rajada_core::write_atomic(path, &serde_json::to_vec(&doc)?)
}

/// Arquivo inexistente = lista vazia. Arquivo ilegível = erro (o app avisa e guarda uma cópia).
pub fn load_queue(path: &Path) -> io::Result<Vec<SavedItem>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let doc: SavedQueue =
        serde_json::from_slice(&bytes).map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
    if doc.version != FORMAT_VERSION {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("versão {} da fila não suportada", doc.version),
        ));
    }
    Ok(doc.items)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(status: Status) -> SavedItem {
        SavedItem {
            url: "https://x.com/a.zip".into(),
            category: Category::Compressed,
            dest_dir: PathBuf::from("C:/Downloads/Compactados"),
            status,
            downloaded: 10,
            total: Some(100),
            path: None,
            error: None,
            file_name: None,
            needs_browser_session: false,
            last_try: None,
            chosen_dir: false,
            stream: false,
        }
    }

    #[test]
    fn round_trips_items() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("fila.json");
        let items = vec![item(Status::Paused), item(Status::Completed)];

        save_queue(&path, &items).unwrap();

        assert_eq!(load_queue(&path).unwrap(), items);
    }

    #[test]
    fn missing_file_is_empty_queue() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_queue(&dir.path().join("nada.json"))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn corrupt_or_future_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let corrupt = dir.path().join("a.json");
        std::fs::write(&corrupt, b"{quebrado").unwrap();
        let future = dir.path().join("b.json");
        std::fs::write(&future, br#"{"version":99,"items":[]}"#).unwrap();

        assert_eq!(
            load_queue(&corrupt).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(
            load_queue(&future).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }
}
