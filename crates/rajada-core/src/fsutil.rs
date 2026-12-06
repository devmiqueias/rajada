//! Gravação atômica e durável de arquivos pequenos (estado, lista, configurações).

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Grava num `.tmp`, força para o disco (`sync_all`) e só então renomeia por cima.
/// Uma queda de energia deixa o arquivo antigo ou o novo, nunca um vazio.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut file = create_private(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// No Linux, arquivos do app (lista, configurações, pedidos) só o próprio usuário lê.
fn create_private(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_content_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        write_atomic(&path, b"1").unwrap();
        write_atomic(&path, b"22").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"22");
        assert!(!dir.path().join("a.json.tmp").exists());
    }
}
