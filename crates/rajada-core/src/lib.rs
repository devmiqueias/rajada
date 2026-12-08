//! Rajada — motor de download segmentado.
//!
//! Fluxo: [`probe`] descobre tamanho/retomada/nome → [`download`] divide o arquivo em
//! segmentos, baixa em paralelo gravando direto no arquivo pré-alocado e, quando uma
//! conexão termina, divide o maior trecho restante (segmentação dinâmica).

mod engine;
mod error;
mod fsutil;
pub mod hls;
mod probe;
mod progress;
mod rate;
mod remux;
mod segment;
mod state;
mod target;

pub use engine::{browser_headers, download, new_client, DownloadRequest};
pub use error::{EngineError, Result};
pub use fsutil::write_atomic;
pub use probe::{probe, RemoteInfo};
pub use progress::Progress;
pub use rate::RateLimiter;
pub use remux::find_ffmpeg;
/// Cliente HTTP do motor, reexportado para quem monta filas de downloads.
pub use reqwest::header::{HeaderMap, COOKIE as COOKIE_HEADER};
pub use reqwest::Client;
pub use segment::Segment;
