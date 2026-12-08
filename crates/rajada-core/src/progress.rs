//! Painel de progresso de um download, lido pela interface enquanto o motor escreve.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Debug, Default)]
pub struct Progress {
    pub(crate) downloaded: AtomicU64,
    pub(crate) total: AtomicU64,
    /// Gravando uma live agora.
    pub(crate) live: AtomicBool,
    /// Duração de vídeo já gravada (vídeos HLS), em milissegundos.
    media_ms: AtomicU64,
    /// Pedaços de vídeo HLS já gravados.
    segments: AtomicU64,
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }

    /// Progresso de um download recarregado do disco (ex.: ao reabrir o app).
    pub fn restored(downloaded: u64, total: Option<u64>) -> Self {
        Self {
            downloaded: AtomicU64::new(downloaded),
            total: AtomicU64::new(total.unwrap_or(0)),
            ..Self::default()
        }
    }

    /// Bytes já gravados no disco.
    pub fn downloaded(&self) -> u64 {
        self.downloaded.load(Ordering::Relaxed)
    }

    /// Tamanho do arquivo, se o servidor informou.
    pub fn total(&self) -> Option<u64> {
        Some(self.total.load(Ordering::Relaxed)).filter(|&t| t > 0)
    }

    pub(crate) fn set_total(&self, total: Option<u64>) {
        self.total.store(total.unwrap_or(0), Ordering::Relaxed);
    }

    /// `true` enquanto uma live está sendo gravada.
    pub fn is_live(&self) -> bool {
        self.live.load(Ordering::Relaxed)
    }

    /// Segundos de vídeo já gravados (só vídeos HLS).
    pub fn media_secs(&self) -> u64 {
        self.media_ms.load(Ordering::Relaxed) / 1000
    }

    /// Zera a contagem para recomeçar um vídeo HLS do início.
    pub(crate) fn reset_media(&self) {
        self.downloaded.store(0, Ordering::Relaxed);
        self.media_ms.store(0, Ordering::Relaxed);
        self.segments.store(0, Ordering::Relaxed);
    }

    /// Conta um pedaço gravado; devolve quantos já foram.
    pub(crate) fn add_media(&self, secs: f64) -> u64 {
        self.media_ms
            .fetch_add((secs.max(0.0) * 1000.0) as u64, Ordering::Relaxed);
        self.segments.fetch_add(1, Ordering::Relaxed) + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_total_is_none() {
        let p = Progress::new();
        assert_eq!(p.total(), None);
        p.set_total(Some(10));
        assert_eq!(p.total(), Some(10));
        p.set_total(None);
        assert_eq!(p.total(), None);
    }
}
