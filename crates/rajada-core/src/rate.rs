//! Limite de velocidade compartilhado (balde de fichas com dívida).
//!
//! Um único `RateLimiter` pode ser dividido entre todas as conexões de todos os
//! downloads: cada pedaço recebido "paga" seus bytes antes de ir para o disco.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tokio::time::{Duration, Instant};

#[derive(Debug)]
pub struct RateLimiter {
    bytes_per_sec: AtomicU64,
    bucket: Mutex<Bucket>,
}

#[derive(Debug)]
struct Bucket {
    tokens: f64,
    last_refill: Instant,
}

impl RateLimiter {
    /// `bytes_per_sec == 0` significa sem limite. A rajada inicial é de 1 segundo.
    pub fn new(bytes_per_sec: u64) -> Self {
        Self {
            bytes_per_sec: AtomicU64::new(bytes_per_sec),
            bucket: Mutex::new(Bucket {
                tokens: bytes_per_sec as f64,
                last_refill: Instant::now(),
            }),
        }
    }

    pub fn unlimited() -> Self {
        Self::new(0)
    }

    pub fn rate(&self) -> u64 {
        self.bytes_per_sec.load(Ordering::Relaxed)
    }

    /// Muda o limite na hora, valendo para os próximos pedaços.
    pub fn set_rate(&self, bytes_per_sec: u64) {
        self.bytes_per_sec.store(bytes_per_sec, Ordering::Relaxed);
    }

    /// Espera até que `bytes` caibam no limite. A espera é feita em fatias curtas,
    /// relendo o limite a cada fatia: mudar ou remover o limite vale na hora, e quem
    /// é cancelado enquanto espera não gasta nada (só paga quem é liberado).
    pub async fn acquire(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        loop {
            let rate = self.rate();
            if rate == 0 {
                return;
            }
            let wait = self.try_take(rate, bytes as f64);
            if wait.is_zero() {
                return;
            }
            tokio::time::sleep(wait.min(MAX_WAIT_SLICE)).await;
        }
    }

    /// Libera os bytes (devolve zero) ou diz quanto falta esperar.
    /// Trava comum (sem `.await` dentro): bem mais barata que a assíncrona.
    fn try_take(&self, rate: u64, bytes: f64) -> Duration {
        let mut bucket = self.bucket.lock().unwrap_or_else(|p| p.into_inner());
        let capacity = rate as f64;
        let now = Instant::now();
        let refill = now.duration_since(bucket.last_refill).as_secs_f64() * capacity;
        bucket.tokens = (bucket.tokens + refill).min(capacity);
        bucket.last_refill = now;
        // Pedaços maiores que 1 s de limite passam quando o balde está cheio (e ficam
        // devendo); os demais esperam ter saldo suficiente.
        let needed = bytes.min(capacity);
        if bucket.tokens >= needed {
            bucket.tokens -= bytes;
            Duration::ZERO
        } else {
            Duration::from_secs_f64((needed - bucket.tokens) / capacity).max(MIN_WAIT)
        }
    }
}

const MAX_WAIT_SLICE: Duration = Duration::from_millis(250);
const MIN_WAIT: Duration = Duration::from_millis(1);

impl Default for RateLimiter {
    fn default() -> Self {
        Self::unlimited()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    async fn timed(limiter: &RateLimiter, chunks: usize, chunk: usize) -> f64 {
        let start = Instant::now();
        for _ in 0..chunks {
            limiter.acquire(chunk).await;
        }
        start.elapsed().as_secs_f64()
    }

    #[tokio::test(start_paused = true)]
    async fn unlimited_never_waits() {
        assert_eq!(timed(&RateLimiter::unlimited(), 100, 1_000_000).await, 0.0);
    }

    #[tokio::test(start_paused = true)]
    async fn limits_after_one_second_burst() {
        let limiter = RateLimiter::new(100_000);
        let secs = timed(&limiter, 30, 10_000).await; // 300 kB: 100 kB de rajada + 2 s
        assert!((1.9..2.1).contains(&secs), "levou {secs}s");
    }

    #[tokio::test(start_paused = true)]
    async fn limit_is_shared_between_tasks() {
        let limiter = Arc::new(RateLimiter::new(100_000));
        let start = Instant::now();
        let tasks: Vec<_> = (0..2)
            .map(|_| {
                let limiter = limiter.clone();
                tokio::spawn(async move { timed(&limiter, 15, 10_000).await })
            })
            .collect();
        for t in tasks {
            t.await.unwrap();
        }
        let secs = start.elapsed().as_secs_f64(); // 300 kB juntos, mesmo limite
        assert!((1.9..2.1).contains(&secs), "levou {secs}s");
    }

    #[tokio::test(start_paused = true)]
    async fn raising_the_limit_wakes_a_long_waiter() {
        let limiter = Arc::new(RateLimiter::new(1_000));
        limiter.acquire(1_000).await; // esvazia o balde
        let waiter = {
            let limiter = limiter.clone();
            tokio::spawn(async move {
                let start = Instant::now();
                limiter.acquire(1_000).await; // a 1 kB/s levaria 1 s
                start.elapsed().as_secs_f64()
            })
        };
        tokio::time::sleep(Duration::from_millis(10)).await;
        limiter.set_rate(0);
        let secs = waiter.await.unwrap();
        assert!(secs <= 0.3, "levou {secs}s");
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_waiter_does_not_spend_tokens() {
        let limiter = RateLimiter::new(100_000);
        limiter.acquire(100_000).await; // balde vazio
        let gave_up =
            tokio::time::timeout(Duration::from_millis(100), limiter.acquire(90_000)).await;
        assert!(gave_up.is_err());
        // Em 100 ms entram 10 kB; se o desistente tivesse pago 90 kB, isto levaria ~0,9 s.
        let secs = timed(&limiter, 1, 10_000).await;
        assert!(secs <= 0.02, "levou {secs}s");
    }

    #[tokio::test(start_paused = true)]
    async fn chunk_bigger_than_rate_still_passes() {
        let limiter = RateLimiter::new(1_000);
        let secs = timed(&limiter, 2, 16_000).await;
        assert!(secs < 20.0, "levou {secs}s");
    }

    #[tokio::test(start_paused = true)]
    async fn removing_the_limit_takes_effect_immediately() {
        let limiter = RateLimiter::new(1_000);
        limiter.set_rate(0);
        assert_eq!(timed(&limiter, 10, 1_000_000).await, 0.0);
    }
}
