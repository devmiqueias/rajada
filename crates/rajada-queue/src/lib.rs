//! Rajada — fila de downloads, categorias e agendador sobre o motor `rajada-core`.

mod category;
mod manager;
mod persist;
mod schedule;

pub use persist::{load_queue, save_queue, SavedItem};

pub use category::Category;
pub use manager::{AddOptions, DownloadId, DownloadView, Manager, QueueConfig, QueueError, Status};
pub use rajada_core::hls::{is_hls_url, Quality};
pub use rajada_core::{
    browser_headers, find_ffmpeg, new_client, probe, write_atomic, Client, HeaderMap,
};
pub use schedule::{
    shutdown_computer, spawn_scheduler, tick, Command, QueueActivity, Schedule, SchedulerState,
};
