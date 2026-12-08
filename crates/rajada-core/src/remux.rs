//! Conversão de `.ts` para `.mp4` sem recodificar (só troca a "embalagem"), usando
//! o FFmpeg se ele estiver no computador. Sem FFmpeg, o `.ts` fica como está: ele
//! abre no VLC e no player do Windows.

use std::path::{Path, PathBuf};

use tokio_util::sync::CancellationToken;

use crate::error::{EngineError, Result};
use crate::target::with_suffix;

/// Variável de ambiente que aponta um FFmpeg específico.
const FFMPEG_ENV: &str = "RAJADA_FFMPEG";
const MAX_NAME_TRIES: u32 = 100;

#[cfg(windows)]
const FFMPEG_FILE: &str = "ffmpeg.exe";
#[cfg(not(windows))]
const FFMPEG_FILE: &str = "ffmpeg";

/// Procura o FFmpeg: variável `RAJADA_FFMPEG`, pasta do Rajada e depois o PATH.
pub fn find_ffmpeg() -> Option<PathBuf> {
    let from_env = std::env::var_os(FFMPEG_ENV).map(PathBuf::from);
    let beside_app = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(FFMPEG_FILE)));
    let in_path = std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join(FFMPEG_FILE))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    from_env
        .into_iter()
        .chain(beside_app)
        .chain(in_path)
        .find(|p| p.is_file())
}

/// Primeiro `nome.mp4`, `nome (1).mp4`… que ainda não existe. Um ` (n)` que o `.ts`
/// já tinha sai antes, para não virar `nome (1) (1).mp4`.
fn free_mp4_name(input: &Path) -> Result<PathBuf> {
    let base = input.with_extension("mp4");
    if !base.exists() {
        return Ok(base);
    }
    let stem = base.file_stem().and_then(|s| s.to_str()).unwrap_or("video");
    let stem = strip_copy_number(stem);
    std::iter::once(base.with_file_name(format!("{stem}.mp4")))
        .chain((1..MAX_NAME_TRIES).map(|n| base.with_file_name(format!("{stem} ({n}).mp4"))))
        .find(|p| !p.exists())
        .ok_or_else(|| EngineError::Internal("nenhum nome livre para o .mp4".into()))
}

/// `"aula (3)"` → `"aula"`; outros nomes ficam como estão.
fn strip_copy_number(stem: &str) -> &str {
    let Some(open) = stem.rfind(" (") else {
        return stem;
    };
    let inside = &stem[open + 2..];
    match inside.strip_suffix(')') {
        Some(n) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && open > 0 => {
            &stem[..open]
        }
        _ => stem,
    }
}

/// Converte `input` (`.ts`) em `.mp4`. Se der certo, apaga o `.ts` e devolve o `.mp4`.
/// `cancel` interrompe o FFmpeg na hora; o `.ts` fica intacto.
pub async fn ts_to_mp4(ffmpeg: &Path, input: &Path, cancel: &CancellationToken) -> Result<PathBuf> {
    let output = free_mp4_name(input)?;
    let temp = with_suffix(&output, ".part");
    let mut command = tokio::process::Command::new(ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(input)
        .args([
            "-c",
            "copy",
            "-map",
            "0",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ])
        .arg(&temp)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // Sem janela preta piscando na tela.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    // Largar o `status()` no meio fecha o FFmpeg (`kill_on_drop`).
    let status = tokio::select! {
        _ = cancel.cancelled() => {
            let _ = std::fs::remove_file(&temp);
            return Err(EngineError::Cancelled);
        }
        status = command.status() => status?,
    };
    if !status.success() {
        let _ = std::fs::remove_file(&temp);
        return Err(EngineError::Internal(
            "o FFmpeg não conseguiu converter o vídeo".into(),
        ));
    }
    std::fs::rename(&temp, &output)?;
    let _ = std::fs::remove_file(input);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_free_mp4_name() {
        let dir = tempfile::tempdir().unwrap();
        let ts = dir.path().join("aula.ts");
        assert_eq!(free_mp4_name(&ts).unwrap(), dir.path().join("aula.mp4"));
        std::fs::write(dir.path().join("aula.mp4"), b"x").unwrap();
        assert_eq!(free_mp4_name(&ts).unwrap(), dir.path().join("aula (1).mp4"));
        std::fs::write(dir.path().join("aula (1).mp4"), b"x").unwrap();
        let numbered = dir.path().join("aula (1).ts");
        assert_eq!(
            free_mp4_name(&numbered).unwrap(),
            dir.path().join("aula (2).mp4"),
            "sem '(1) (1)'"
        );
    }

    #[test]
    fn copy_number_is_removed_only_when_it_is_one() {
        assert_eq!(strip_copy_number("aula (3)"), "aula");
        assert_eq!(strip_copy_number("aula (parte 2)"), "aula (parte 2)");
        assert_eq!(strip_copy_number("(1)"), "(1)");
        assert_eq!(strip_copy_number("aula"), "aula");
    }
}
