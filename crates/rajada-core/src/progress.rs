//! Painel de progresso de um download, lido pela interface enquanto o motor escreve.

use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Default)]
pub struct Progress {
    pub(crate) downloaded: AtomicU64,
    pub(crate) total: AtomicU64,
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }

    /// Progresso de um download recarregado do disco (ex.: ao reabrir o app).
    pub fn restored(downloaded: u64, total: Option<u64>) -> Self {
        Self { downloaded: AtomicU64::new(downloaded), total: AtomicU64::new(total.unwrap_or(0)) }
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
