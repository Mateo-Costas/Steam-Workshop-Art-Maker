//! State shared by every command.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use wkart_engine::color::PreviewSource;
use wkart_engine::quality::Report;
use wkart_engine::{Engine, Task};

/// Files and preset the Upload Tool opens with (`--fragments`, `--preset`, or
/// the fragments handed over by the main window).
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct UploadInit {
    pub files: Vec<PathBuf>,
    pub preset: Option<String>,
}

pub struct AppState {
    pub engine: Arc<Engine>,
    /// The running job of the main window (only one at a time).
    pub job: Mutex<Option<Task>>,
    /// Source of the live colour preview: downscaled frames of the current file.
    pub preview: Mutex<Option<(PathBuf, Arc<PreviewSource>)>>,
    /// Quality reports waiting to be shown or exported, by id.
    pub reports: Mutex<HashMap<u32, Report>>,
    /// What the next Upload Tool window starts with.
    pub upload_init: Mutex<UploadInit>,
    /// The running Steam upload (cancelled when its window closes).
    pub upload: Mutex<Option<Task>>,
    /// What each secondary window shows (report id, source and preset), by label.
    pub window_args: Mutex<HashMap<String, serde_json::Value>>,
    next_id: AtomicU32,
}

impl AppState {
    pub fn new(engine: Arc<Engine>, upload_init: UploadInit) -> Self {
        AppState {
            engine,
            job: Mutex::new(None),
            preview: Mutex::new(None),
            reports: Mutex::new(HashMap::new()),
            upload_init: Mutex::new(upload_init),
            upload: Mutex::new(None),
            window_args: Mutex::new(HashMap::new()),
            next_id: AtomicU32::new(1),
        }
    }

    /// A new id for a report or a secondary window.
    pub fn next_id(&self) -> u32 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }
}

/// Lock a mutex, recovering the data if a thread panicked while holding it.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
