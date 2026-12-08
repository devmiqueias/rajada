//! Nome do arquivo final: limpeza, reserva exclusiva do `.part` e movimento final
//! que nunca sobrescreve um arquivo existente.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// Em bytes: Linux (ext4/btrfs) aceita 255 por nome; sobra espaço para " (n)", ".part" e ".rajada".
const MAX_NAME_BYTES: usize = 150;
/// Extensões maiores que isso não são tratadas como extensão ao encurtar.
const MAX_EXT_BYTES: usize = 16;
const MAX_CANDIDATES: usize = 10_000;
const RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Onde o download vai parar. `part` está travado com exclusividade enquanto existir.
pub struct Target {
    pub final_path: PathBuf,
    pub part_path: PathBuf,
    pub part: File,
}

pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Remove caracteres proibidos no Windows, impede `../x` e nomes de dispositivo.
pub fn sanitize_file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let cleaned: String = base
        .chars()
        .filter(|&c| !is_invisible_format(c))
        .map(|c| {
            if c.is_control() || "<>:\"|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let shortened = shorten_keeping_extension(cleaned.trim(), MAX_NAME_BYTES);
    let name = shortened.trim().trim_end_matches('.').trim();
    if name.is_empty() {
        return "download".to_string();
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    if RESERVED_NAMES.contains(&stem.as_str()) {
        format!("_{name}")
    } else {
        name.to_string()
    }
}

/// Caracteres invisíveis de direção/formatação (ex.: U+202E inverte o texto e
/// disfarça "fatura\u{202E}fdp.exe" como "fatura exe.pdf").
fn is_invisible_format(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// Corta o nome para caber em `max` bytes sem partir caracteres e mantendo a extensão.
fn shorten_keeping_extension(name: &str, max: usize) -> String {
    if name.len() <= max {
        return name.to_string();
    }
    let ext = name
        .rfind('.')
        .map(|i| &name[i..])
        .filter(|e| e.len() <= MAX_EXT_BYTES && e.len() < max)
        .unwrap_or("");
    let stem = &name[..name.len() - ext.len()];
    let mut cut = max - ext.len();
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}{ext}", &stem[..cut])
}

/// Sistemas de arquivo sem trava (algumas pastas de rede/FUSE): segue sem trava,
/// que só serve para impedir dois downloads no mesmo `.part`.
fn lock_unsupported(e: &io::Error) -> bool {
    const ENOLCK: i32 = 37;
    e.kind() == ErrorKind::Unsupported
        || (cfg!(target_os = "linux") && e.raw_os_error() == Some(ENOLCK))
}

/// `a.zip`, `a (1).zip`, `a (2).zip`…
fn candidates(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    std::iter::once(path.to_path_buf())
        .chain((1..).map(move |n| path.with_file_name(format!("{stem} ({n}){ext}"))))
        .take(MAX_CANDIDATES)
}

/// Escolhe o primeiro nome livre cujo `.part` ninguém está usando e trava esse `.part`.
/// Um `.part` antigo e destravado é reaproveitado (é assim que a retomada o encontra).
pub fn reserve(dir: &Path, name: &str) -> io::Result<Target> {
    for final_path in candidates(&dir.join(name)) {
        if final_path.exists() {
            continue;
        }
        let part_path = with_suffix(&final_path, ".part");
        let part = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&part_path)?;
        match part.try_lock() {
            Ok(()) => {
                return Ok(Target {
                    final_path,
                    part_path,
                    part,
                })
            }
            Err(TryLockError::WouldBlock) => continue,
            Err(TryLockError::Error(e)) if lock_unsupported(&e) => {
                return Ok(Target {
                    final_path,
                    part_path,
                    part,
                })
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        "nenhum nome de arquivo livre",
    ))
}

/// Move o `.part` para o nome final sem sobrescrever nada. Se alguém criou o nome
/// nesse meio-tempo, usa o próximo livre. Devolve o caminho realmente usado.
pub fn finish(part_path: &Path, final_path: &Path) -> io::Result<PathBuf> {
    for candidate in candidates(final_path) {
        match std::fs::hard_link(part_path, &candidate) {
            Ok(()) => {
                std::fs::remove_file(part_path)?;
                return Ok(candidate);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            // Sistemas de arquivo sem hard link (FAT32/exFAT de pendrives).
            Err(_) if candidate.exists() => continue,
            Err(_) => {
                std::fs::rename(part_path, &candidate)?;
                return Ok(candidate);
            }
        }
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        "nenhum nome de arquivo livre",
    ))
}

/// Marca o arquivo como vindo da internet (Mark-of-the-Web), para o Windows
/// (SmartScreen, Office) avisar antes de abrir um programa ou documento baixado.
/// Sem usuário/senha no endereço gravado. Em outros sistemas não faz nada.
pub fn mark_from_internet(path: &Path, url: &str) -> io::Result<()> {
    #[cfg(windows)]
    {
        let host_url = url::Url::parse(url)
            .map(|mut u| {
                let _ = u.set_username("");
                let _ = u.set_password(None);
                u.to_string()
            })
            .unwrap_or_default();
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        std::fs::write(
            stream,
            format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={host_url}\r\n"),
        )
    }
    #[cfg(not(windows))]
    {
        let _ = (path, url);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn marks_file_as_downloaded_without_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("programa.exe");
        std::fs::write(&file, b"x").unwrap();
        mark_from_internet(&file, "https://ana:segredo@exemplo.com/programa.exe").unwrap();
        let mut stream = file.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let zone = std::fs::read_to_string(stream).unwrap();
        assert!(zone.contains("ZoneId=3"));
        assert!(zone.contains("HostUrl=https://exemplo.com/programa.exe"));
        assert!(!zone.contains("segredo"));
    }

    #[test]
    fn sanitize_blocks_traversal_reserved_chars_and_devices() {
        assert_eq!(sanitize_file_name("../../Windows/evil.exe"), "evil.exe");
        assert_eq!(sanitize_file_name("a<b>:c?.txt"), "a_b__c_.txt");
        assert_eq!(sanitize_file_name(".."), "download");
        assert_eq!(sanitize_file_name("   "), "download");
        assert_eq!(sanitize_file_name("nome. "), "nome");
        assert_eq!(sanitize_file_name("CON"), "_CON");
        assert_eq!(sanitize_file_name("aux.txt"), "_aux.txt");
        assert_eq!(sanitize_file_name("console.txt"), "console.txt");
        assert_eq!(sanitize_file_name(&"x".repeat(500)).len(), MAX_NAME_BYTES);
    }

    #[test]
    fn reserve_skips_taken_names_and_locked_parts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.zip"), b"x").unwrap();

        let first = reserve(dir.path(), "a.zip").unwrap();
        let second = reserve(dir.path(), "a.zip").unwrap();

        assert_eq!(first.final_path, dir.path().join("a (1).zip"));
        assert_eq!(
            second.final_path,
            dir.path().join("a (2).zip"),
            "a (1).zip.part está travado"
        );
    }

    #[test]
    fn finish_never_overwrites_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("b.bin.part");
        std::fs::write(&part, b"novo").unwrap();
        std::fs::write(dir.path().join("b.bin"), b"antigo").unwrap();

        let used = finish(&part, &dir.path().join("b.bin")).unwrap();

        assert_eq!(used, dir.path().join("b (1).bin"));
        assert_eq!(std::fs::read(dir.path().join("b.bin")).unwrap(), b"antigo");
        assert_eq!(std::fs::read(&used).unwrap(), b"novo");
        assert!(!part.exists());
    }

    #[test]
    fn long_multibyte_names_fit_in_bytes_and_keep_extension() {
        let name = sanitize_file_name(&format!("{}.mp4", "ção".repeat(200)));
        assert!(name.len() <= MAX_NAME_BYTES, "{} bytes", name.len());
        assert!(name.ends_with(".mp4"));
        assert!(name.starts_with("ção"));
    }

    #[test]
    fn invisible_direction_marks_are_removed() {
        assert_eq!(sanitize_file_name("fatura\u{202E}fdp.exe"), "faturafdp.exe");
        assert_eq!(sanitize_file_name("a\u{200B}b.txt"), "ab.txt");
    }
}
