//! Application log.
//!
//! Every record goes to `SteamWorkshopAppData/logs/runtime.log` (moved to
//! `runtime.old.log` at start-up once it passes 5 MB, like the Python build)
//! and, from INFO up, to the log panel of the windows:
//!
//! * records with target [`UPLOAD`] are Upload Tool lines: they reach the
//!   upload window as they are, without a timestamp (event `upload-log`);
//! * every other record becomes a `[HH:MM:SS] LEVEL: message` line of the
//!   main log panel (event `log`), also kept in a short history so a window
//!   that opens later can show what happened before.
//!
//! The interface never writes the panel itself: it calls `log_ui`, and the
//! line comes back through the same event, so file and panel never disagree.
//! Third-party crates only get through from WARN up.

use std::cell::Cell;
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use log::{Level, LevelFilter, Log, Metadata, Record};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

/// Target of the green "SUCCESS" lines (`log::info!(target: SUCCESS, ...)`).
pub const SUCCESS: &str = "success";
/// Target of the lines written by the interface through `log_ui`.
pub const UI: &str = "ui";
/// Target of the Upload Tool log.
pub const UPLOAD: &str = "upload";

const LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;
const HISTORY_LINES: usize = 500;

/// One line of the main log panel.
#[derive(Debug, Clone, Serialize)]
pub struct PanelLine {
    pub seq: u64,
    pub level: &'static str,
    pub text: String,
}

struct Hub {
    file: Mutex<Option<File>>,
    history: Mutex<(u64, VecDeque<PanelLine>)>,
    app: OnceLock<AppHandle>,
}

static HUB: OnceLock<Hub> = OnceLock::new();
static LOGGER: Logger = Logger;

thread_local! {
    // An emit that logs must not come back into the logger.
    static IN_LOGGER: Cell<bool> = const { Cell::new(false) };
}

/// Open runtime.log and install the logger. Called once, first thing.
pub fn init(logs_dir: &Path) {
    let path = logs_dir.join("runtime.log");
    if std::fs::metadata(&path)
        .map(|m| m.len() > LOG_MAX_BYTES)
        .unwrap_or(false)
    {
        let _ = std::fs::rename(&path, logs_dir.join("runtime.old.log"));
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok();
    let hub = Hub {
        file: Mutex::new(file),
        history: Mutex::new((0, VecDeque::new())),
        app: OnceLock::new(),
    };
    if HUB.set(hub).is_ok() && log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
}

/// Start sending lines to the windows.
pub fn attach(app: AppHandle) {
    if let Some(hub) = HUB.get() {
        let _ = hub.app.set(app);
    }
}

/// Lines of the main panel logged so far (oldest first).
pub fn history() -> Vec<PanelLine> {
    HUB.get()
        .map(|hub| lock(&hub.history).1.iter().cloned().collect())
        .unwrap_or_default()
}

/// Panel level name of a record, as the Python application spelled them.
pub fn level_name(level: Level, target: &str) -> &'static str {
    match level {
        Level::Error => "ERROR",
        Level::Warn => "WARNING",
        Level::Info if target == SUCCESS => "SUCCESS",
        Level::Info => "INFO",
        Level::Debug => "DEBUG",
        Level::Trace => "TRACE",
    }
}

/// Our own crates, the engine and the interface log from INFO up; the rest from WARN.
fn ours(target: &str) -> bool {
    target.starts_with("wkart")
        || target.starts_with(env!("CARGO_CRATE_NAME"))
        || matches!(target, SUCCESS | UI | UPLOAD)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct Logger;

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= Level::Warn
            || (metadata.level() <= Level::Info && ours(metadata.target()))
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) || IN_LOGGER.with(Cell::get) {
            return;
        }
        let Some(hub) = HUB.get() else { return };
        IN_LOGGER.with(|flag| flag.set(true));
        let now = chrono::Local::now();
        let target = record.target();
        let level = level_name(record.level(), target);
        let message = record.args().to_string();

        if let Some(file) = lock(&hub.file).as_mut() {
            let _ = writeln!(
                file,
                "{} [{level}] {target}: {message}",
                now.format("%Y-%m-%d %H:%M:%S,%3f")
            );
        }
        if target == UPLOAD {
            if let Some(app) = hub.app.get() {
                let _ = app.emit_to("upload", "upload-log", &message);
            }
        } else {
            let line = {
                let mut history = lock(&hub.history);
                history.0 += 1;
                let line = PanelLine {
                    seq: history.0,
                    level,
                    text: format!("[{}] {level}: {message}", now.format("%H:%M:%S")),
                };
                history.1.push_back(line.clone());
                while history.1.len() > HISTORY_LINES {
                    history.1.pop_front();
                }
                line
            };
            if let Some(app) = hub.app.get() {
                let _ = app.emit("log", &line);
            }
        }
        IN_LOGGER.with(|flag| flag.set(false));
    }

    fn flush(&self) {
        if let Some(hub) = HUB.get() {
            if let Some(file) = lock(&hub.file).as_mut() {
                let _ = file.flush();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_names_follow_the_python_panel() {
        assert_eq!(level_name(Level::Warn, "wkart_engine::split"), "WARNING");
        assert_eq!(level_name(Level::Info, SUCCESS), "SUCCESS");
        assert_eq!(level_name(Level::Info, UI), "INFO");
        assert_eq!(level_name(Level::Error, UI), "ERROR");
    }

    #[test]
    fn foreign_crates_are_quiet_below_warn() {
        assert!(ours("wkart_engine::frames"));
        assert!(ours(UPLOAD));
        assert!(!ours("tao::platform_impl"));
        let info = |target| {
            Metadata::builder()
                .level(Level::Info)
                .target(target)
                .build()
        };
        assert!(Logger.enabled(&info("wkart_engine::split")));
        assert!(!Logger.enabled(&info("wry::webview")));
        assert!(Logger.enabled(
            &Metadata::builder()
                .level(Level::Warn)
                .target("wry::webview")
                .build()
        ));
    }
}
