//! Configurações do usuário (`config.json` na pasta de dados do app).

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use rajada_queue::{Quality, QueueConfig, Schedule};
use serde::{Deserialize, Serialize};

pub const MAX_CONCURRENT_RANGE: std::ops::RangeInclusive<usize> = 1..=16;
pub const CONNECTIONS_RANGE: std::ops::RangeInclusive<usize> = 1..=32;
/// ~10 GB/s: acima disso o número só pode ser erro de digitação.
pub const MAX_SPEED_LIMIT_KBPS: u64 = 10_000_000;
/// Qualidades oferecidas para vídeos (altura em pixels); 0 = a melhor disponível.
pub const VIDEO_QUALITIES: [u32; 6] = [0, 2160, 1080, 720, 480, 360];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub download_dir: PathBuf,
    pub max_concurrent: usize,
    pub connections_per_download: usize,
    /// KB/s somando todos os downloads; 0 = sem limite.
    pub speed_limit_kbps: u64,
    pub sort_by_category: bool,
    pub notify_on_finish: bool,
    /// Oferecer baixar quando a pessoa copia o endereço de um arquivo.
    pub watch_clipboard: bool,
    /// Perguntar onde salvar cada download novo (janelinha "Novo download").
    pub ask_where_to_save: bool,
    /// Altura máxima dos vídeos (ex.: 720); 0 = a melhor disponível.
    pub video_quality: u32,
    /// Vídeos `.ts` viram `.mp4` no fim, se houver FFmpeg no computador.
    pub convert_to_mp4: bool,
    pub schedule: Schedule,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            download_dir: PathBuf::new(),
            max_concurrent: 3,
            connections_per_download: 8,
            speed_limit_kbps: 0,
            sort_by_category: true,
            notify_on_finish: true,
            watch_clipboard: true,
            ask_where_to_save: true,
            video_quality: 0,
            convert_to_mp4: true,
            schedule: Schedule::default(),
        }
    }
}

impl Settings {
    pub fn queue_config(&self) -> QueueConfig {
        QueueConfig {
            download_dir: self.download_dir.clone(),
            max_concurrent: self.max_concurrent,
            connections_per_download: self.connections_per_download,
            sort_by_category: self.sort_by_category,
            speed_limit: self.speed_limit_kbps.saturating_mul(1024),
            convert_to_mp4: self.convert_to_mp4,
            video_quality: video_quality(self.video_quality),
        }
    }

    /// Confere o que veio da interface antes de aplicar.
    pub fn validate(&self) -> Result<(), String> {
        let escapes = self
            .download_dir
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir));
        if !self.download_dir.is_absolute() || escapes {
            return Err("Escolha uma pasta de downloads válida.".into());
        }
        if self.speed_limit_kbps > MAX_SPEED_LIMIT_KBPS {
            return Err(format!(
                "Limite de velocidade: use até {MAX_SPEED_LIMIT_KBPS} KB/s (0 deixa sem limite)."
            ));
        }
        if !MAX_CONCURRENT_RANGE.contains(&self.max_concurrent) {
            return Err(format!(
                "Downloads ao mesmo tempo: use de {} a {}.",
                MAX_CONCURRENT_RANGE.start(),
                MAX_CONCURRENT_RANGE.end()
            ));
        }
        if !VIDEO_QUALITIES.contains(&self.video_quality) {
            return Err("Escolha uma qualidade de vídeo da lista.".into());
        }
        if !CONNECTIONS_RANGE.contains(&self.connections_per_download) {
            return Err(format!(
                "Conexões por download: use de {} a {}.",
                CONNECTIONS_RANGE.start(),
                CONNECTIONS_RANGE.end()
            ));
        }
        Ok(())
    }
}

/// Altura escolhida → qualidade do motor (0 = a melhor).
pub fn video_quality(height: u32) -> Quality {
    if height == 0 {
        Quality::Best
    } else {
        Quality::MaxHeight(height)
    }
}

/// Lê as configurações. Arquivo ausente usa o padrão; arquivo inválido é guardado
/// como `.bak` e devolve o padrão junto com um aviso para a interface.
pub fn load(path: &Path, default_download_dir: PathBuf) -> (Settings, Option<String>) {
    let defaults = Settings {
        download_dir: default_download_dir.clone(),
        ..Settings::default()
    };
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return (defaults, None),
        Err(e) => {
            return (
                defaults,
                Some(format!("Não consegui ler as configurações: {e}")),
            )
        }
    };
    match serde_json::from_slice::<Settings>(&bytes) {
        Ok(settings) if settings.validate().is_ok() => (settings, None),
        _ => {
            let _ = std::fs::rename(path, path.with_extension("json.bak"));
            (defaults, Some("As configurações estavam inválidas e voltaram ao padrão (cópia salva como .bak).".into()))
        }
    }
}

pub fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    rajada_queue::write_atomic(path, &serde_json::to_vec_pretty(settings)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid(dir: &Path) -> Settings {
        Settings {
            download_dir: dir.to_path_buf(),
            ..Settings::default()
        }
    }

    #[test]
    fn rejects_out_of_range_values_and_relative_folder() {
        let dir = tempfile::tempdir().unwrap();
        assert!(valid(dir.path()).validate().is_ok());
        assert!(Settings {
            max_concurrent: 0,
            ..valid(dir.path())
        }
        .validate()
        .is_err());
        assert!(Settings {
            connections_per_download: 33,
            ..valid(dir.path())
        }
        .validate()
        .is_err());
        assert!(Settings {
            video_quality: 999,
            ..valid(dir.path())
        }
        .validate()
        .is_err());
        assert!(Settings {
            video_quality: 720,
            ..valid(dir.path())
        }
        .validate()
        .is_ok());
        assert_eq!(video_quality(0), Quality::Best);
        assert_eq!(video_quality(720), Quality::MaxHeight(720));
        assert!(Settings {
            download_dir: "relativa".into(),
            ..valid(dir.path())
        }
        .validate()
        .is_err());
        assert!(Settings {
            download_dir: dir.path().join(".."),
            ..valid(dir.path())
        }
        .validate()
        .is_err());
        assert!(Settings {
            speed_limit_kbps: MAX_SPEED_LIMIT_KBPS + 1,
            ..valid(dir.path())
        }
        .validate()
        .is_err());
    }

    #[test]
    fn missing_file_uses_defaults_with_given_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (settings, warning) = load(&dir.path().join("config.json"), dir.path().to_path_buf());
        assert_eq!(settings, valid(dir.path()));
        assert!(warning.is_none());
    }

    #[test]
    fn invalid_file_is_backed_up_and_warned() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, br#"{"max_concurrent": 999}"#).unwrap();

        let (settings, warning) = load(&path, dir.path().to_path_buf());

        assert_eq!(settings, valid(dir.path()));
        assert!(warning.is_some());
        assert!(dir.path().join("config.json.bak").exists());
    }

    #[test]
    fn save_then_load_round_trips_and_converts_speed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let settings = Settings {
            speed_limit_kbps: 500,
            ..valid(dir.path())
        };

        save(&path, &settings).unwrap();

        assert_eq!(load(&path, PathBuf::new()).0, settings);
        assert_eq!(settings.queue_config().speed_limit, 512_000);
    }
}
