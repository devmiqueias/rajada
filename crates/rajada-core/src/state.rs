//! Arquivo `.rajada` ao lado do `.part`: guarda os trechos para retomar depois.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::segment::{segments_tile, Segment};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedState {
    pub url: String,
    pub size: u64,
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    pub segments: Vec<Segment>,
}

impl SavedState {
    /// Só retoma se o arquivo remoto é comprovadamente o mesmo (há validador e ele
    /// bate), se o `.part` em disco tem o tamanho certo e se a tabela é coerente.
    pub fn usable(&self, current: &SavedState, part_len: u64) -> bool {
        let has_validator = current.etag.is_some() || current.last_modified.is_some();
        has_validator
            && self.url == current.url
            && self.size == current.size
            && self.etag == current.etag
            && self.last_modified == current.last_modified
            && part_len == self.size
            && segments_tile(&self.segments, self.size)
    }
}

pub fn state_path(part_path: &Path) -> PathBuf {
    let mut name = part_path.as_os_str().to_owned();
    name.push(".rajada");
    PathBuf::from(name)
}

/// Estado ilegível ou inexistente conta como "começar do zero".
pub fn load(path: &Path) -> Option<SavedState> {
    let text = std::fs::read(path).ok()?;
    serde_json::from_slice(&text).ok()
}

/// Grava num temporário e renomeia, para nunca deixar um estado pela metade.
pub fn save(path: &Path, state: &SavedState) -> std::io::Result<()> {
    crate::fsutil::write_atomic(path, &serde_json::to_vec(state)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SavedState {
        SavedState {
            url: "http://x/a.bin".into(),
            size: 10,
            etag: Some("\"e\"".into()),
            last_modified: None,
            segments: vec![Segment {
                start: 0,
                end: 10,
                done: 4,
            }],
        }
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = state_path(&dir.path().join("a.bin.part"));
        save(&path, &sample()).unwrap();
        assert_eq!(load(&path), Some(sample()));
        assert!(path.to_string_lossy().ends_with("a.bin.part.rajada"));
    }

    #[test]
    fn corrupt_state_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.rajada");
        std::fs::write(&path, b"{quebrado").unwrap();
        assert_eq!(load(&path), None);
    }

    #[test]
    fn usable_only_when_remote_and_disk_match() {
        let saved = sample();
        let current = SavedState {
            segments: vec![],
            ..sample()
        };
        assert!(saved.usable(&current, 10));
        assert!(!saved.usable(&current, 4), ".part truncado");
        let changed = SavedState {
            etag: Some("\"outro\"".into()),
            ..current.clone()
        };
        assert!(!saved.usable(&changed, 10), "ETag mudou");
        let no_validator = SavedState {
            etag: None,
            last_modified: None,
            ..current.clone()
        };
        let saved_no_validator = SavedState {
            etag: None,
            ..sample()
        };
        assert!(
            !saved_no_validator.usable(&no_validator, 10),
            "sem validador não dá para provar que é o mesmo arquivo"
        );
        let broken = SavedState {
            segments: vec![Segment {
                start: 0,
                end: 5,
                done: 5,
            }],
            ..sample()
        };
        assert!(!broken.usable(&current, 10), "tabela não cobre o arquivo");
    }
}
