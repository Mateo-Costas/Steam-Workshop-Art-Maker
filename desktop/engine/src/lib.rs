//! WorkshopArt processing engine.
//!
//! Everything that turns a GIF, video or image into Steam showcase parts lives
//! here, with no UI code: the Tauri shell (`desktop/app`) only calls into this
//! crate. Heavy lifting is delegated to the same external tools the Python
//! version used (ffmpeg, gifski, gifsicle, Real-ESRGAN, Real-CUGAN, RIFE),
//! launched as processes so their licences stay separate from this binary.

pub mod color;
pub mod config;
pub mod encode;
pub mod export;
pub mod frames;
pub mod gif;
pub mod gpu;
pub mod media;
pub mod models;
pub mod net;
pub mod paths;
pub mod presets;
pub mod quality;
pub mod rife;
pub mod setup;
pub mod shrink;
pub mod split;
pub mod steam;
pub mod tool;
pub mod updates;
pub mod workspace;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub use config::Config;
pub use paths::AppPaths;

/// Steam rejects artwork/workshop uploads above 5 MiB (5,242,880 bytes).
pub const STEAM_MAX_BYTES: u64 = 5 * 1024 * 1024;
/// Fragments are encoded with 16 KiB of headroom below the hard limit.
pub const FRAGMENT_MAX_BYTES: u64 = STEAM_MAX_BYTES - 16 * 1024;

/// Engine error. `Cancelled` is the user pressing "Cancel"; everything else
/// carries a message that is shown to the user as is (in Spanish, like the
/// original application). `Integrity` is a download that is incomplete or
/// does not match its expected SHA-256 (`IntegrityError` in `downloads.py`).
#[derive(Debug)]
pub enum Error {
    Cancelled,
    Msg(String),
    Integrity(String),
}

impl Error {
    pub fn msg(text: impl Into<String>) -> Self {
        Error::Msg(text.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Cancelled => f.write_str("Cancelado por el usuario"),
            Error::Msg(text) | Error::Integrity(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Msg(e.to_string())
    }
}

impl From<image::ImageError> for Error {
    fn from(e: image::ImageError) -> Self {
        Error::Msg(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

type ProgressFn = dyn Fn(f64, &str) + Send + Sync;

/// Cancellation flag and progress sink shared by one running job.
#[derive(Clone)]
pub struct Task {
    cancel: Arc<AtomicBool>,
    progress: Arc<ProgressFn>,
}

impl Default for Task {
    fn default() -> Self {
        Task::new(|_, _| {})
    }
}

impl Task {
    pub fn new(progress: impl Fn(f64, &str) + Send + Sync + 'static) -> Self {
        Task {
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(progress),
        }
    }

    /// This task with the cancel flag of `other` (progress sink unchanged).
    pub fn with_cancel_of(mut self, other: &Task) -> Task {
        self.cancel = other.cancel.clone();
        self
    }

    /// Ask the job to stop at its next check point (running tools are killed).
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// `Err(Cancelled)` once the user has asked to stop.
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Report progress: `percent` in 0..=100, or negative to keep the bar as is.
    pub fn progress(&self, percent: f64, message: &str) {
        (self.progress)(percent, message);
    }

    /// Same cancel flag, with progress mapped to `offset + percent * factor`.
    pub fn scaled(&self, offset: f64, factor: f64) -> Task {
        let parent = self.progress.clone();
        Task {
            cancel: self.cancel.clone(),
            progress: Arc::new(move |p, m| {
                parent(if p < 0.0 { p } else { offset + p * factor }, m)
            }),
        }
    }

    /// Log a step and show it in the status line without moving the bar.
    pub fn report(&self, message: &str) {
        log::info!("{message}");
        (self.progress)(-1.0, message);
    }
}

/// Shared state of the processing engine: the configuration and the tools.
pub struct Engine {
    pub config: Arc<Config>,
    gifsicle_unavailable: AtomicBool,
}

impl Engine {
    pub fn new(config: Arc<Config>) -> Self {
        Engine {
            config,
            gifsicle_unavailable: AtomicBool::new(false),
        }
    }

    pub fn paths(&self) -> &'static AppPaths {
        paths::get()
    }

    pub fn ffmpeg(&self) -> Option<std::path::PathBuf> {
        paths::get().find_tool("ffmpeg")
    }

    /// ffmpeg, or the error every operation reports when it is missing.
    pub fn require_ffmpeg(&self) -> Result<std::path::PathBuf> {
        self.ffmpeg()
            .ok_or_else(|| Error::msg("FFmpeg no esta disponible"))
    }

    pub fn gifski(&self) -> Option<std::path::PathBuf> {
        paths::get().find_tool("gifski")
    }

    /// Width of the Steam profile canvas (config `steam_profile.width`).
    pub fn steam_width(&self) -> u32 {
        self.config.get_i64("steam_profile.width", 638).max(1) as u32
    }

    pub(crate) fn gifsicle_unavailable(&self) -> bool {
        self.gifsicle_unavailable.load(Ordering::SeqCst)
    }

    pub(crate) fn mark_gifsicle_unavailable(&self) {
        self.gifsicle_unavailable.store(true, Ordering::SeqCst);
    }
}

/// Megabytes (MiB) of a byte count, for messages.
pub fn mb(bytes: u64) -> f64 {
    bytes as f64 / 1_048_576.0
}

/// Size of a file in bytes (0 when missing).
pub fn file_size(path: &std::path::Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}
