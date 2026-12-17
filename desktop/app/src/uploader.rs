//! The Steam Upload Tool: the file list, the session check and the upload
//! itself (upload_tool.py and steam_uploader.py).
//!
//! The Python build drove a separate Firefox through Playwright with cookies
//! read from the user's browser. Here the user logs in to Steam inside the
//! application's own `steam` window, and the uploader fills Steam's form in
//! that window with the same steps, selectors, texts, retries and waits as
//! `upload_fragments_playwright`. No credential passes through this code: the
//! session check reads the names of Steam's cookies, never their values, and
//! the HTML dumps written on failure have the session cookies blanked out.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State, Url, WebviewWindow};
use wkart_engine::steam::{self, UploadMode, UploadPreset, UPLOAD_PRESETS};
use wkart_engine::{gif, mb, Error, Task};

use crate::logging::UPLOAD as LOG;
use crate::state::{lock, AppState, UploadInit};
use crate::windows::{self, STEAM, UPLOAD as UPLOAD_WINDOW};

/// Pause between two uploads, so Steam does not answer "LimitExceeded".
const UPLOAD_DELAY: Duration = Duration::from_secs(15);
/// Failure dumps kept of each kind in the logs folder.
pub const LOGS_KEEP: usize = 10;
/// Attempts per file.
const ATTEMPTS: u32 = 3;
/// Extensions the Upload Tool lists ("Añadir carpeta").
const IMAGE_EXTS: &[&str] = &["gif", "jpg", "jpeg", "png", "bmp", "webp"];
/// Base64 characters sent to the page per script (a multiple of 4).
const CHUNK: usize = 1 << 20;
/// Longest wait for one script of the page to answer.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(20);

/// Steam Community. Debug builds accept `WKART_STEAM_BASE` so the uploader
/// can be tested end to end against a local mock of Steam's form.
pub fn steam_base() -> String {
    #[cfg(debug_assertions)]
    if let Ok(base) = std::env::var("WKART_STEAM_BASE") {
        let base = base.trim().trim_end_matches('/');
        if !base.is_empty() {
            return base.to_string();
        }
    }
    "https://steamcommunity.com".to_string()
}

/// Script run in every document of the Steam window before Steam's own code.
/// It does nothing unless an upload is running in this tab: then it records
/// the dialogs, uncaught errors and console errors/warnings Steam produces
/// (the Python build listened to Playwright's `dialog`, `pageerror` and
/// `console` events), dismisses the dialogs so the upload never blocks, and
/// drops "leave this page?" prompts.
pub const PAGE_HOOKS: &str = r#"(function () {
  try { if (sessionStorage.getItem('__wkart_upload') !== '1') return; } catch (e) { return; }
  var messages = window.__wkartMessages = [];
  window.alert = function (m) { messages.push('alert: ' + m); };
  window.confirm = function (m) { messages.push('confirm: ' + m); return false; };
  window.prompt = function (m) { messages.push('prompt: ' + m); return null; };
  window.addEventListener('error', function (ev) {
    messages.push('pageerror: ' + ((ev.error && ev.error.message) || ev.message));
  });
  window.addEventListener('unhandledrejection', function (ev) {
    messages.push('pageerror: ' + ((ev.reason && ev.reason.message) || ev.reason));
  });
  [['error', 'error'], ['warn', 'warning']].forEach(function (pair) {
    var original = console[pair[0]];
    console[pair[0]] = function () {
      var args = Array.prototype.slice.call(arguments);
      messages.push('console.' + pair[1] + ': ' + args.map(String).join(' '));
      return original.apply(this, args);
    };
  });
  var add = window.addEventListener;
  window.addEventListener = function (type) {
    if (type === 'beforeunload') return;
    return add.apply(this, arguments);
  };
  Object.defineProperty(window, 'onbeforeunload', { get: function () { return null; }, set: function () {} });
})();"#;

// ----------------------------------------------------------------------
// The file list
// ----------------------------------------------------------------------

/// One row of "Archivos a subir": `{name}  —  {size_mb:.2f} MB`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileRow {
    pub path: PathBuf,
    pub name: String,
    pub size_mb: f64,
}

/// Rows of the files that exist, by absolute path, without repeats
/// (upload_tool `_add_one`).
pub fn file_rows(paths: impl IntoIterator<Item = PathBuf>) -> Vec<FileRow> {
    let mut rows: Vec<FileRow> = Vec::new();
    for path in paths {
        let path = std::path::absolute(&path).unwrap_or(path);
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        let key = path.to_string_lossy().to_lowercase();
        if rows
            .iter()
            .any(|row| row.path.to_string_lossy().to_lowercase() == key)
        {
            continue;
        }
        rows.push(FileRow {
            name: wkart_engine::workspace::name_of(&path),
            size_mb: mb(meta.len()),
            path,
        });
    }
    rows
}

/// Images of a folder in upload order ("📁 Añadir carpeta").
pub fn folder_images(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut images = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if path.is_file() && IMAGE_EXTS.contains(&ext.as_str()) {
            images.push(path);
        }
    }
    Ok(steam::sort_by_part(&images))
}

#[derive(Serialize)]
pub struct UploadInitView {
    files: Vec<FileRow>,
    preset: Option<String>,
}

/// Open the Upload Tool with these files and preset (or hand them to the open one).
#[tauri::command]
pub async fn open_upload_tool(
    app: AppHandle,
    state: State<'_, AppState>,
    files: Vec<PathBuf>,
    preset: Option<String>,
) -> Result<(), String> {
    *lock(&state.upload_init) = UploadInit { files, preset };
    windows::open_upload(&app).map_err(|e| e.to_string())
}

/// What the Upload Tool starts with: the handed-over files and preset.
#[tauri::command]
pub fn upload_init(state: State<'_, AppState>) -> UploadInitView {
    let init = lock(&state.upload_init).clone();
    UploadInitView {
        files: file_rows(init.files),
        preset: init
            .preset
            .filter(|key| UPLOAD_PRESETS.iter().any(|p| p.key == key)),
    }
}

#[tauri::command]
pub fn upload_presets() -> Vec<UploadPreset> {
    UPLOAD_PRESETS.to_vec()
}

/// Rows for files picked in "➕ Añadir archivos…".
#[tauri::command]
pub fn upload_files(paths: Vec<PathBuf>) -> Vec<FileRow> {
    file_rows(paths)
}

/// Rows for "📁 Añadir carpeta".
#[tauri::command]
pub fn upload_folder_files(folder: PathBuf) -> Result<Vec<FileRow>, String> {
    folder_images(&folder)
        .map(file_rows)
        .map_err(|e| e.to_string())
}

// ----------------------------------------------------------------------
// The Steam session
// ----------------------------------------------------------------------

fn steam_url(path: &str) -> Result<Url, String> {
    Url::parse(&format!("{}{path}", steam_base())).map_err(|e| e.to_string())
}

/// Show the Steam window on the user's profile: Steam asks to log in there.
#[tauri::command]
pub async fn upload_open_steam(app: AppHandle) -> Result<(), String> {
    let window = windows::steam_window(&app, steam_url("/my/")?).map_err(|e| e.to_string())?;
    let _ = window.unminimize();
    let _ = window.show();
    window.set_focus().map_err(|e| e.to_string())
}

/// Whether the Steam window holds a Steam session: Steam's login cookie is
/// present. Only the cookie names are looked at.
#[tauri::command]
pub async fn upload_check_session(window: WebviewWindow) -> Result<bool, String> {
    let cookies = window
        .cookies_for_url(steam_url("/")?)
        .map_err(|e| e.to_string())?;
    Ok(cookies
        .iter()
        .any(|cookie| cookie.name() == "steamLoginSecure"))
}

// ----------------------------------------------------------------------
// Starting and stopping an upload
// ----------------------------------------------------------------------

/// The form of the Upload Tool when "🚀 Subir seleccionados a Steam" is pressed.
#[derive(Debug, Deserialize)]
pub struct UploadRequest {
    pub files: Vec<PathBuf>,
    pub prefix: String,
    pub preset: String,
    pub appid: String,
    pub spoof: bool,
    pub existing_ids: String,
}

/// What `upload_fragments_playwright` receives, resolved like upload_tool `_on_upload`.
#[derive(Debug, Clone, PartialEq)]
pub struct UploadJob {
    pub files: Vec<PathBuf>,
    pub title_prefix: String,
    pub mode: UploadMode,
    pub workshop_appid: String,
    pub spoof_dimensions: bool,
    pub pubids: Vec<String>,
}

/// `(x or default).strip()`: an empty field takes the default, then spaces go.
fn field_or(value: &str, default: &str) -> String {
    if value.is_empty() { default } else { value }
        .trim()
        .to_string()
}

impl UploadJob {
    pub fn from_request(request: UploadRequest) -> Self {
        let preset = UPLOAD_PRESETS
            .iter()
            .find(|p| p.key == request.preset)
            .unwrap_or(&UPLOAD_PRESETS[0]);
        // The checkbox is off and disabled in screenshot mode.
        let checkbox = request.spoof && preset.mode != UploadMode::Screenshot;
        // Only digits reach Steam's form; anything else is Spacewar, the app
        // every Workshop showcase upload uses.
        let appid = field_or(&request.appid, "480");
        let numeric = !appid.is_empty() && appid.bytes().all(|b| b.is_ascii_digit());
        UploadJob {
            files: request.files,
            title_prefix: field_or(&request.prefix, "WorkshopArt"),
            mode: preset.mode,
            workshop_appid: if numeric { appid } else { "480".into() },
            spoof_dimensions: preset.auto_spoof || checkbox,
            pubids: steam::parse_existing_ids(request.existing_ids.trim()),
        }
    }
}

/// Start uploading in the background. Progress, log lines and the end come
/// back to the Upload Tool as `upload-progress`, `upload-log` and `upload-done`.
#[tauri::command]
pub fn upload_start(
    app: AppHandle,
    state: State<'_, AppState>,
    request: UploadRequest,
) -> Result<(), String> {
    let job = UploadJob::from_request(request);
    let task = Task::default();
    {
        let mut running = lock(&state.upload);
        if running.is_some() {
            return Err("Ya hay una subida en curso".into());
        }
        *running = Some(task.clone());
    }
    progress(&app, 0.0);
    log::info!(target: LOG, "=== Subiendo {} archivos ===", job.files.len());
    std::thread::Builder::new()
        .name("steam-upload".into())
        .spawn(move || {
            let total = job.files.len();
            let outcome = Uploader { app: &app, task: &task }.run(&job);
            lock(&app.state::<AppState>().upload).take();
            let summary = match outcome {
                Ok(results) => {
                    let ok = results.iter().filter(|r| r.ok).count();
                    let summary = format!("Subidos: {ok}/{total}");
                    log::info!(target: LOG, "");
                    log::info!(target: LOG, "=== {summary} ===");
                    for result in &results {
                        let tag = if result.ok { "OK " } else { "ERR" };
                        log::info!(target: LOG, "[{tag}] {}: {}", wkart_engine::workspace::name_of(&result.path), result.message);
                    }
                    summary
                }
                Err(e) => {
                    log::info!(target: LOG, "ERROR crítico: {e}");
                    format!("Error: {e}")
                }
            };
            progress(&app, 1.0);
            let _ = app.emit_to(UPLOAD_WINDOW, "upload-done", json!({ "summary": summary }));
        })
        .map(|_| ())
        .map_err(|e| {
            lock(&state.upload).take();
            e.to_string()
        })
}

/// Stop the running upload (its window, or the Steam window, was closed).
pub fn cancel(state: &AppState) {
    if let Some(task) = lock(&state.upload).as_ref() {
        task.cancel();
    }
}

fn progress(app: &AppHandle, value: f64) {
    let _ = app.emit_to(UPLOAD_WINDOW, "upload-progress", value);
}

// ----------------------------------------------------------------------
// The upload (steam_uploader.upload_fragments_playwright)
// ----------------------------------------------------------------------

/// Result of one file: `(path, ok, message)`.
#[derive(Debug, Clone, PartialEq)]
pub struct UploadResult {
    pub path: PathBuf,
    pub ok: bool,
    pub message: String,
}

/// Hidden fields that classify the upload: `(consumer_app_id, file_type)`.
pub fn hidden_fields(mode: UploadMode, workshop_appid: &str) -> (String, &'static str) {
    match mode {
        UploadMode::Workshop => (workshop_appid.to_string(), "0"),
        UploadMode::Screenshot => ("767".to_string(), "5"),
        UploadMode::Artwork => ("767".to_string(), "3"),
    }
}

/// Steam's form for a new item, or for replacing an existing one.
pub fn form_path(pubid: Option<&str>) -> String {
    match pubid {
        Some(id) => format!("/sharedfiles/edititem/767/3/{id}/"),
        None => "/sharedfiles/edititem/767/3/".to_string(),
    }
}

/// The bytes Steam receives: GIFs end in 0x21 instead of the trailer 0x3B
/// (`_ensure_trailer_patch`), which keeps Steam from re-encoding them.
pub fn upload_bytes(mut data: Vec<u8>, path: &Path) -> Vec<u8> {
    if is_gif_path(path) {
        if let Some(last) = data.last_mut() {
            *last = gif::STEAM_TRAILER;
        }
    }
    data
}

fn is_gif_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"))
}

fn lower_ext(path: &Path) -> String {
    path.extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

/// MIME type Playwright gave the file it attached.
pub fn mime_type(path: &Path) -> &'static str {
    match lower_ext(path).as_str() {
        ".gif" => "image/gif",
        ".jpg" | ".jpeg" => "image/jpeg",
        ".png" => "image/png",
        ".bmp" => "image/bmp",
        ".webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

/// Size of the image sent (`_image_size`): GIFs from their header, so the
/// patched trailer does not matter.
pub fn image_size(data: &[u8], path: &Path) -> Option<(u32, u32)> {
    if is_gif_path(path) {
        return gif::parse_timing(data).ok().map(|t| (t.width, t.height));
    }
    image::ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// Whether an error means the Steam session is gone: retrying cannot help.
fn is_session_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("login")
        || lower.contains("cookies inválidas")
        || lower.contains("sesión expirada")
}

/// Python's `repr()` of a value read back from the page, for the log lines.
pub fn py_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => py_str(s),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(py_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => {
            format!(
                "{{{}}}",
                map.iter()
                    .map(|(k, v)| format!("{}: {}", py_str(k), py_repr(v)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    }
}

fn py_str(s: &str) -> String {
    if s.contains('\'') && !s.contains('"') {
        format!("\"{}\"", s.replace('\\', "\\\\"))
    } else {
        format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

/// Fields whose value read back is not the one set: `{name: (read, expected)}`.
pub fn hidden_field_mismatch(applied: &Value, appid: &str, file_type: &str) -> Option<String> {
    let mismatched: Vec<String> = [("consumer_app_id", appid), ("file_type", file_type)]
        .iter()
        .filter_map(|&(name, expected)| {
            let read = applied.get(name).unwrap_or(&Value::Null);
            let as_text = match read {
                Value::String(s) => s.clone(),
                other => py_repr(other),
            };
            (as_text != expected).then(|| {
                format!(
                    "{}: ({}, {})",
                    py_str(name),
                    py_repr(read),
                    py_str(expected)
                )
            })
        })
        .collect();
    (!mismatched.is_empty()).then(|| format!("{{{}}}", mismatched.join(", ")))
}

/// Blank the values of Steam's session cookies and tokens in a page before it
/// is written to disk (`_redact_sensitive`).
pub fn redact_sensitive(text: &str) -> String {
    static SENSITIVE: OnceLock<Regex> = OnceLock::new();
    let re = SENSITIVE.get_or_init(|| {
        Regex::new(
            r#"(?i)("(?:steamLoginSecure|sessionid|wg_hmac|steamMachineAuth\w*|steamRefresh_steam)"\s*:\s*")[^"]*(")|((?:steamLoginSecure|sessionid|wg_hmac|steamMachineAuth\w*|steamRefresh_steam)=)[^;"&\s]+"#,
        )
        .unwrap()
    });
    re.replace_all(text, |caps: &regex::Captures| match caps.get(1) {
        Some(key) => format!("{}[REDACTED]{}", key.as_str(), &caps[2]),
        None => format!("{}[REDACTED]", &caps[3]),
    })
    .into_owned()
}

/// Dump kinds rotated in the logs folder: `(prefix, suffix)` of their names
/// (`pw_fail_*.html`, `pw_no_fileinput_*`, …; `"."` stands for `*.*`).
const DUMP_PATTERNS: &[(&str, &str)] = &[
    ("pw_fail_", ".html"),
    ("pw_no_fileinput_", ""),
    ("pw_login_check_", ".png"),
    ("pw_redir_login_", ".png"),
    ("upload_fail_", ".html"),
    ("up_", "."),
];

fn dump_matches(name: &str, prefix: &str, suffix: &str) -> bool {
    let Some(rest) = name.strip_prefix(prefix) else {
        return false;
    };
    match suffix {
        "" => true,
        "." => rest.contains('.'),
        _ => rest.ends_with(suffix),
    }
}

/// Keep only the newest `keep` dumps of each kind (`_rotate_logs`).
pub fn rotate_dumps(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let files: Vec<(String, SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((
                entry.file_name().to_string_lossy().to_lowercase(),
                modified,
                entry.path(),
            ))
        })
        .collect();
    for (prefix, suffix) in DUMP_PATTERNS {
        let mut kind: Vec<&(String, SystemTime, PathBuf)> = files
            .iter()
            .filter(|(name, _, _)| dump_matches(name, prefix, suffix))
            .collect();
        kind.sort_by_key(|(_, modified, _)| *modified);
        let excess = kind.len().saturating_sub(keep);
        for (_, _, path) in &kind[..excess] {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Literal for a script: a JSON string is a valid JavaScript string.
fn js(text: &str) -> String {
    Value::String(text.to_string()).to_string()
}

/// Selectors of the terms checkbox, in order of preference.
const AGREE_SELECTORS: &[&str] = &[
    "input#agree_terms",
    "input[name='agree_terms']",
    "input#rightsAttested",
    "input[name='rightsAttested']",
    "input#agreementCheck",
    "input[name='agreementCheck']",
    "input[type='checkbox'][name*='rights' i]",
    "input[type='checkbox'][name*='agree' i]",
    "input[type='checkbox'][id*='rights' i]",
    "input[type='checkbox'][id*='agree' i]",
];

/// Submit buttons, when the page has no `SubmitItem()`: `(label, css, text)`.
/// The last two are Playwright's `:has-text()` selectors.
const SUBMIT_SELECTORS: &[(&str, &str, &str)] = &[
    ("#submitAssetButton", "#submitAssetButton", ""),
    ("input[type='submit']", "input[type='submit']", ""),
    ("button[type='submit']", "button[type='submit']", ""),
    ("#btnSubmitAsset", "#btnSubmitAsset", ""),
    (
        "a.btn_green_steamui:has-text('Save')",
        "a.btn_green_steamui",
        "Save",
    ),
    ("a:has-text('Save and Continue')", "a", "Save and Continue"),
];

struct Uploader<'a> {
    app: &'a AppHandle,
    task: &'a Task,
}

impl Uploader<'_> {
    /// One line in the Upload Tool's log and the bar at `index / total`.
    fn say(&self, index: usize, total: usize, message: &str) {
        log::info!(target: LOG, "{message}");
        progress(self.app, index as f64 / total.max(1) as f64);
    }

    fn sleep(&self, duration: Duration) -> Result<(), Error> {
        let end = Instant::now() + duration;
        loop {
            self.task.check()?;
            let now = Instant::now();
            if now >= end {
                return Ok(());
            }
            std::thread::sleep((end - now).min(Duration::from_millis(100)));
        }
    }

    fn window(&self) -> Result<WebviewWindow, Error> {
        self.app.get_webview_window(STEAM).ok_or(Error::Cancelled)
    }

    /// Run `body` (statements ending in `return value;`) in the Steam page and
    /// return the value. A thrown exception comes back as an error.
    fn eval(&self, body: &str, timeout: Duration) -> Result<Value, Error> {
        self.task.check()?;
        let script = format!(
            "(function () {{ try {{\n{body}\n}} catch (e) {{ return {{ __wkart_error: String((e && e.message) || e) }}; }} }})()"
        );
        let (tx, rx) = mpsc::channel::<String>();
        self.window()?
            .eval_with_callback(script, move |result| {
                let _ = tx.send(result);
            })
            .map_err(|e| Error::msg(e.to_string()))?;
        let deadline = Instant::now() + timeout;
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(json) => {
                    let value: Value = serde_json::from_str(&json)
                        .map_err(|_| Error::msg("La página de Steam no respondió al script"))?;
                    if let Some(error) = value.get("__wkart_error") {
                        return Err(Error::msg(
                            error.as_str().unwrap_or("error de JavaScript").to_string(),
                        ));
                    }
                    return Ok(value);
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.task.check()?;
                    if Instant::now() >= deadline {
                        return Err(Error::msg(format!(
                            "Timeout {}ms exceeded.",
                            timeout.as_millis()
                        )));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.task.check()?;
                    return Err(Error::msg("La ventana de Steam no respondió"));
                }
            }
        }
    }

    fn url(&self) -> String {
        self.window()
            .ok()
            .and_then(|w| w.url().ok())
            .map(|u| u.to_string())
            .unwrap_or_default()
    }

    /// `page.goto(url, wait_until="domcontentloaded")`: load `path` of Steam in
    /// the Steam window and wait for the new document. With `hooks`, the new
    /// document records Steam's dialogs and errors ([`PAGE_HOOKS`]).
    fn goto(&self, path: &str, timeout: Duration, hooks: bool) -> Result<String, Error> {
        let url = steam_url(path).map_err(Error::msg)?;
        if let Some(window) = self.app.get_webview_window(STEAM) {
            let flag = if hooks {
                "sessionStorage.setItem('__wkart_upload', '1');"
            } else {
                "sessionStorage.removeItem('__wkart_upload');"
            };
            let _ = self.eval(
                &format!("window.__wkartOld = true; try {{ {flag} }} catch (e) {{}} return true;"),
                Duration::from_secs(5),
            );
            window
                .navigate(url.clone())
                .map_err(|e| Error::msg(e.to_string()))?;
        } else {
            windows::steam_window(self.app, url.clone()).map_err(|e| Error::msg(e.to_string()))?;
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::msg(format!(
                    "Timeout {}ms exceeded navegando a {url}",
                    timeout.as_millis()
                )));
            }
            let state = self.eval(
                "return { old: window.__wkartOld === true, state: document.readyState, href: location.href };",
                left.min(Duration::from_secs(5)),
            );
            match state {
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Ok(s)
                    if s["old"] == false
                        && s["state"] != "loading"
                        && s["href"] != "about:blank" =>
                {
                    return Ok(s["href"].as_str().unwrap_or_default().to_string());
                }
                _ => self.sleep(Duration::from_millis(150))?,
            }
        }
    }

    /// `wait_for_load_state("networkidle", timeout)`: the page has loaded and
    /// fetched nothing new for half a second. Gives up quietly at `timeout`.
    fn wait_idle(&self, timeout: Duration) -> Result<(), Error> {
        let deadline = Instant::now() + timeout;
        let mut last: Option<(u64, Instant)> = None;
        while Instant::now() < deadline {
            let state = self.eval(
                "return { complete: document.readyState === 'complete', resources: performance.getEntriesByType('resource').length };",
                Duration::from_secs(5),
            );
            match state {
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Ok(s) if s["complete"] == true => {
                    let resources = s["resources"].as_u64().unwrap_or(0);
                    match last {
                        Some((count, since)) if count == resources => {
                            if since.elapsed() >= Duration::from_millis(500) {
                                return Ok(());
                            }
                        }
                        _ => last = Some((resources, Instant::now())),
                    }
                }
                _ => last = None,
            }
            self.sleep(Duration::from_millis(100))?;
        }
        Ok(())
    }

    /// `page.content()`, written to the logs folder with the session cookies blanked.
    fn dump_html(&self, kind: &str) -> Option<PathBuf> {
        let html = self
            .eval(
                "var out = ''; if (document.doctype) out = new XMLSerializer().serializeToString(document.doctype);\
                 if (document.documentElement) out += document.documentElement.outerHTML; return out;",
                SCRIPT_TIMEOUT,
            )
            .ok()?;
        let logs = &wkart_engine::paths::get().logs_dir;
        std::fs::create_dir_all(logs).ok()?;
        let path = logs.join(format!("{kind}_{}.html", unix_time()));
        std::fs::write(&path, redact_sensitive(html.as_str().unwrap_or_default())).ok()?;
        Some(path)
    }

    /// Put the file in the page as `window.__wkartFile`, in base64 pieces.
    fn send_file(&self, data: &[u8], name: &str, mime: &str) -> Result<(), Error> {
        let encoded = base64::engine::general_purpose::STANDARD.encode(data);
        self.eval("window.__wkartChunks = []; return true;", SCRIPT_TIMEOUT)?;
        for chunk in encoded.as_bytes().chunks(CHUNK) {
            let chunk = std::str::from_utf8(chunk).unwrap_or_default();
            self.eval(
                &format!("window.__wkartChunks.push('{chunk}'); return true;"),
                SCRIPT_TIMEOUT,
            )?;
        }
        self.eval(
            &format!(
                "var text = atob(window.__wkartChunks.join('')); window.__wkartChunks = null;\
                 var bytes = new Uint8Array(text.length);\
                 for (var i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i);\
                 window.__wkartFile = new File([bytes], {name}, {{ type: {mime} }});\
                 return bytes.length;",
                name = js(name),
                mime = js(mime)
            ),
            SCRIPT_TIMEOUT,
        )?;
        Ok(())
    }

    /// `query_selector(selector).set_input_files(file)`: false when nothing matches.
    fn set_files(&self, selector: &str) -> Result<bool, Error> {
        self.eval(
            &format!(
                "var el = document.querySelector({sel}); if (!el) return false;\
                 if (el.tagName !== 'INPUT' || el.type !== 'file') throw new Error('Node is not an HTMLInputElement of type file');\
                 var dt = new DataTransfer(); dt.items.add(window.__wkartFile); el.files = dt.files;\
                 el.dispatchEvent(new Event('input', {{ bubbles: true }}));\
                 el.dispatchEvent(new Event('change', {{ bubbles: true }}));\
                 return true;",
                sel = js(selector)
            ),
            SCRIPT_TIMEOUT,
        )
        .map(|v| v == true)
    }

    fn try_set_files(&self, index: usize, total: usize, selector: &str) -> Result<bool, Error> {
        match self.set_files(selector) {
            Ok(set) => Ok(set),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(e) => {
                self.say(
                    index,
                    total,
                    &format!("   set_input_files({selector}) fallo: {e}"),
                );
                Ok(false)
            }
        }
    }

    /// Set the hidden fields that classify the item and read them back (`js_apply`).
    fn apply_hidden_fields(&self, appid: &str, file_type: &str) -> Result<Value, Error> {
        self.eval(
            &format!(
                "var set = function (n, v) {{ var el = document.querySelector('[name=\"' + n + '\"]');\
                   if (!el) return null; el.value = v;\
                   el.dispatchEvent(new Event('change', {{ bubbles: true }})); return el.value; }};\
                 return {{ consumer_app_id: set('consumer_app_id', {appid}), file_type: set('file_type', {file_type}),\
                   visibility: set('visibility', '0') }};",
                appid = js(appid),
                file_type = js(file_type)
            ),
            SCRIPT_TIMEOUT,
        )
    }

    /// Upload every file. Errors are only "cancelled" and failures to start:
    /// a file that fails is a result like in the Python build.
    fn run(&self, job: &UploadJob) -> Result<Vec<UploadResult>, Error> {
        let files = steam::sort_by_part(&job.files);
        let total = files.len();
        let mut results: Vec<UploadResult> = Vec::new();

        // Session check before the loop: a clear message instead of a window
        // that does nothing.
        match self.goto("/my/", Duration::from_secs(25), false) {
            Ok(url) => {
                let title = self
                    .eval("return document.title || '';", SCRIPT_TIMEOUT)
                    .ok()
                    .and_then(|t| t.as_str().map(str::to_string))
                    .unwrap_or_default();
                let logged_in = (url.contains("/id/") || url.contains("/profiles/"))
                    && !url.to_lowercase().contains("login");
                self.say(
                    0,
                    total,
                    &format!(
                        "Sesión check: url={url} title={}",
                        title.chars().take(60).collect::<String>()
                    ),
                );
                if !logged_in {
                    let message = format!("Sesión no activa. Steam redirigió a {url}. Inicia sesión en la ventana de Steam y vuelve a subir.");
                    if let Ok(window) = self.window() {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                    return Ok(files
                        .into_iter()
                        .map(|path| UploadResult {
                            path,
                            ok: false,
                            message: message.clone(),
                        })
                        .collect());
                }
            }
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => self.say(
                0,
                total,
                &format!("⚠️ No se pudo verificar sesión: {e} (continuando igualmente)"),
            ),
        }

        for (position, path) in files.iter().enumerate() {
            let index = position + 1;
            let part = steam::upload_part(path, index);
            let title = format!("{} - {part}/{total}", job.title_prefix);
            let name = wkart_engine::workspace::name_of(path);
            let pubid = job.pubids.get(position).map(String::as_str);
            let mut result: Option<UploadResult> = None;

            for attempt in 1..=ATTEMPTS {
                let hint = if attempt > 1 {
                    format!(" [intento {attempt}/{ATTEMPTS}]")
                } else {
                    String::new()
                };
                if attempt > 1 {
                    self.say(index, total, &format!("Reintentando {name}{hint}..."));
                    self.sleep(Duration::from_secs(3 * attempt as u64))
                        .map_err(|e| self.stop(e, &mut results, &files))?;
                }
                self.say(
                    index,
                    total,
                    &format!("Subiendo {name} ({part}/{total}){hint}..."),
                );
                match self.upload_one(job, path, index, total, &title, pubid) {
                    Ok(Ok(id_message)) => {
                        let id = id_message.0;
                        self.say(
                            index,
                            total,
                            &format!("[OK] {name} (Parte {part}): id={id}"),
                        );
                        result = Some(UploadResult {
                            path: path.clone(),
                            ok: true,
                            message: id_message.1,
                        });
                        break;
                    }
                    Ok(Err(no_pubid)) => {
                        if attempt == ATTEMPTS {
                            self.say(index, total, &format!("[FAIL] {name}: {no_pubid}"));
                            result = Some(UploadResult {
                                path: path.clone(),
                                ok: false,
                                message: no_pubid,
                            });
                        } else {
                            self.say(
                                index,
                                total,
                                &format!("[RETRY {attempt}/{ATTEMPTS}] {name}: {no_pubid}"),
                            );
                        }
                    }
                    Err(Error::Cancelled) => {
                        return Err(self.stop(Error::Cancelled, &mut results, &files))
                    }
                    Err(e) => {
                        let message = e.to_string();
                        if is_session_error(&message) || attempt == ATTEMPTS {
                            self.say(index, total, &format!("[ERR] {name}: {message}"));
                            result = Some(UploadResult {
                                path: path.clone(),
                                ok: false,
                                message: format!("Excepción: {message}"),
                            });
                            break;
                        }
                        self.say(
                            index,
                            total,
                            &format!("[RETRY {attempt}/{ATTEMPTS}] {name}: {message}"),
                        );
                    }
                }
            }
            results.push(result.unwrap_or_else(|| UploadResult {
                path: path.clone(),
                ok: false,
                message: "Error desconocido tras todos los intentos".into(),
            }));

            if index < total {
                self.sleep(UPLOAD_DELAY)
                    .map_err(|e| self.stop(e, &mut results, &files))?;
            }
        }

        // browser.close(): the session stays in the WebView profile.
        if let Ok(window) = self.window() {
            let _ = window.close();
        }
        Ok(results)
    }

    /// The upload was cancelled: show what was done before it stopped.
    fn stop(&self, error: Error, results: &mut Vec<UploadResult>, files: &[PathBuf]) -> Error {
        if matches!(error, Error::Cancelled) {
            log::info!(target: LOG, "Subida cancelada: se cerró la ventana de Steam o el Upload Tool.");
            for path in &files[results.len()..] {
                results.push(UploadResult {
                    path: path.clone(),
                    ok: false,
                    message: "Cancelado por el usuario".into(),
                });
            }
            let ok = results.iter().filter(|r| r.ok).count();
            for result in results.iter() {
                let tag = if result.ok { "OK " } else { "ERR" };
                log::info!(target: LOG, "[{tag}] {}: {}", wkart_engine::workspace::name_of(&result.path), result.message);
            }
            return Error::msg(format!(
                "Cancelado por el usuario (subidos {ok}/{})",
                files.len()
            ));
        }
        error
    }

    /// One attempt for one file: `Ok(Ok((id, message)))` when Steam answered
    /// with the item's page, `Ok(Err(message))` when it did not ("No pubid"),
    /// `Err` for an exception.
    #[allow(clippy::type_complexity)]
    fn upload_one(
        &self,
        job: &UploadJob,
        path: &Path,
        index: usize,
        total: usize,
        title: &str,
        pubid: Option<&str>,
    ) -> Result<Result<(String, String), String>, Error> {
        let data = std::fs::read(path)?;
        if data.is_empty() {
            return Err(Error::msg(format!("{} está vacío", path.display())));
        }
        let data = upload_bytes(data, path);
        if is_gif_path(path) {
            let last = *data.last().unwrap_or(&0);
            let state = if last == gif::STEAM_TRAILER {
                "(OK)"
            } else {
                "(NO patcheado!)"
            };
            self.say(
                index,
                total,
                &format!("   trailer byte: 0x{last:02X} {state}"),
            );
        }
        if let Some(id) = pubid {
            self.say(index, total, &format!("   editando item existente id={id}"));
        }

        self.goto(&form_path(pubid), Duration::from_secs(30), true)?;
        self.wait_idle(Duration::from_secs(15))?;
        let form_url = self.url();
        if form_url.to_lowercase().contains("login") {
            return Err(Error::msg(
                "Sesión expirada: Steam redirigió a login. Inicia sesión en la ventana de Steam y vuelve a subir.",
            ));
        }
        self.say(index, total, &format!("   form URL: {form_url}"));

        let (appid, file_type) = hidden_fields(job.mode, &job.workshop_appid);
        let classify = matches!(job.mode, UploadMode::Workshop | UploadMode::Screenshot);
        if classify {
            let applied = self.apply_hidden_fields(&appid, file_type)?;
            self.say(
                index,
                total,
                &format!("   hidden fields (pre-upload): {}", py_repr(&applied)),
            );
        }

        let _ = self.eval(
            "document.querySelectorAll('input[type=file]').forEach(function (el) {\
               el.style.display = 'block'; el.style.visibility = 'visible';\
               el.style.opacity = '1'; el.style.width = '200px'; el.style.height = '30px';\
               el.style.position = 'static'; el.style.pointerEvents = 'auto';\
               el.hidden = false; el.disabled = false; el.removeAttribute('hidden'); });\
             return true;",
            SCRIPT_TIMEOUT,
        );

        let inputs = self.eval(
            "return document.querySelectorAll(\"input[type='file']\").length;",
            SCRIPT_TIMEOUT,
        )?;
        let inputs = inputs.as_u64().unwrap_or(0);
        if inputs == 0 {
            let dump = self.dump_html("pw_no_fileinput");
            return Err(Error::msg(format!(
                "No se encontró input[type=file] en {form_url}. Probable: sesión caducada o Steam cambió el form.{}",
                dump.map(|d| format!(" html={}", d.display())).unwrap_or_default()
            )));
        }

        let upload_name = format!("up_{index}{}", lower_ext(path));
        self.send_file(&data, &upload_name, mime_type(path))?;
        let primary = self.try_set_files(index, total, "input#file")?
            || self.try_set_files(index, total, "input[name='file']")?
            || self.try_set_files(index, total, "input[type='file']")?;
        if !primary {
            return Err(Error::msg("set_input_files falló en todos los selectores"));
        }
        if inputs > 1 && !self.try_set_files(index, total, "input[name='preview_file']")? {
            self.try_set_files(index, total, "#preview_file")?;
        }

        self.eval(
            &format!(
                "var sels = ['#title', \"input[name='title']\", \"textarea[name='title']\"];\
                 for (var i = 0; i < sels.length; i++) {{ var el = document.querySelector(sels[i]); if (!el) continue;\
                   el.focus(); el.value = {title};\
                   el.dispatchEvent(new Event('input', {{ bubbles: true }}));\
                   el.dispatchEvent(new Event('change', {{ bubbles: true }})); return true; }}\
                 return false;",
                title = js(title)
            ),
            SCRIPT_TIMEOUT,
        )?;

        self.sleep(Duration::from_millis(3000))?;

        if matches!(job.mode, UploadMode::Artwork | UploadMode::Screenshot) {
            if let Some((width, height)) = image_size(&data, path) {
                let (w, h) = if job.spoof_dimensions {
                    (1000, 1)
                } else {
                    (width, height)
                };
                let dims = self.eval(
                    &format!(
                        "var w = document.querySelector('[name=image_width]');\
                         var h = document.querySelector('[name=image_height]');\
                         if (w) w.value = '{w}'; if (h) h.value = '{h}';\
                         return {{ w: w ? w.value : null, h: h ? h.value : null }};"
                    ),
                    SCRIPT_TIMEOUT,
                );
                match dims {
                    Ok(dims) => self.say(index, total, &format!("   dims → {}", py_repr(&dims))),
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(_) => {}
                }
            }
        }

        let checked = self.eval(
            &format!(
                "var sels = {sels};\
                 var check = function (el) {{ if (!el.checked) el.click();\
                   if (!el.checked) {{ el.checked = true; el.dispatchEvent(new Event('change', {{ bubbles: true }})); }} }};\
                 for (var i = 0; i < sels.length; i++) {{ var el = document.querySelector(sels[i]);\
                   if (el) {{ try {{ check(el); return true; }} catch (e) {{}} }} }}\
                 var any = false;\
                 document.querySelectorAll(\"input[type='checkbox']\").forEach(function (el) {{\
                   try {{ check(el); any = true; }} catch (e) {{}} }});\
                 return any;",
                sels = serde_json::to_string(AGREE_SELECTORS).unwrap_or_default()
            ),
            SCRIPT_TIMEOUT,
        )?;
        self.say(
            index,
            total,
            &format!(
                "   checkbox: {}",
                if checked == true {
                    "OK"
                } else {
                    "NO encontrado"
                }
            ),
        );

        if classify {
            let applied = self.apply_hidden_fields(&appid, file_type)?;
            self.say(
                index,
                total,
                &format!("   hidden fields (pre-submit): {}", py_repr(&applied)),
            );
            if let Some(mismatch) = hidden_field_mismatch(&applied, &appid, file_type) {
                self.say(
                    index,
                    total,
                    &format!("   ⚠️  MISMATCH hidden fields: {mismatch}"),
                );
            }
        }

        self.submit(index, total)?;

        // wait_for_url(r"filedetails|workshop", timeout=60000); a timeout is not an error.
        static RESULT_URL: OnceLock<Regex> = OnceLock::new();
        let result_url = RESULT_URL.get_or_init(|| Regex::new("filedetails|workshop").unwrap());
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline && !result_url.is_match(&self.url()) {
            self.sleep(Duration::from_millis(250))?;
        }
        if result_url.is_match(&self.url()) {
            let left = deadline.saturating_duration_since(Instant::now());
            let _ = self.wait_loaded(left);
        }

        let final_url = self.url();
        if let Some(id) = steam::published_id(&final_url) {
            return Ok(Ok((id.clone(), format!("OK (id={id}) url={final_url}"))));
        }
        let dump = self.dump_html("pw_fail");
        rotate_dumps(&wkart_engine::paths::get().logs_dir, LOGS_KEEP);
        let mut message = format!("No pubid. URL final: {final_url}");
        if let Some(dump) = dump {
            message.push_str(&format!(" (dump: {})", dump.display()));
        }
        Ok(Err(message))
    }

    /// The new document reached the `load` event (`wait_until="load"`).
    fn wait_loaded(&self, timeout: Duration) -> Result<(), Error> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Ok(state) = self.eval("return document.readyState;", Duration::from_secs(5)) {
                if state == "complete" {
                    return Ok(());
                }
            }
            self.sleep(Duration::from_millis(150))?;
        }
        Ok(())
    }

    /// Send the form: Steam's `SubmitItem(false)` or the first submit button.
    /// The action runs right after the script returns, so a navigation it
    /// starts cannot swallow the answer; Steam's alerts and errors are read
    /// half a second later.
    fn submit(&self, index: usize, total: usize) -> Result<(), Error> {
        let _ = self.eval(
            "if (window.__wkartMessages) window.__wkartMessages.length = 0; return true;",
            SCRIPT_TIMEOUT,
        );
        let mut clicked = false;
        match self.eval("return typeof SubmitItem === 'function';", SCRIPT_TIMEOUT) {
            Ok(has) if has == true => {
                match self.eval(
                    "setTimeout(function () { try { SubmitItem(false); } catch (e) { console.error('SubmitItem err:', e); } }, 0); return true;",
                    SCRIPT_TIMEOUT,
                ) {
                    Ok(_) => {
                        clicked = true;
                        self.say(index, total, "   submit via SubmitItem(false)");
                    }
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(e) => self.say(index, total, &format!("   SubmitItem eval fallo: {e}")),
                }
            }
            Ok(_) => {}
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => self.say(index, total, &format!("   SubmitItem eval fallo: {e}")),
        }
        if !clicked {
            for (label, css, text) in SUBMIT_SELECTORS {
                let found = self.eval(
                    &format!(
                        "var text = {text}.toLowerCase();\
                         var el = Array.prototype.find.call(document.querySelectorAll({css}), function (el) {{\
                           return !text || (el.innerText || el.textContent || '').toLowerCase().indexOf(text) >= 0; }});\
                         if (!el) return false;\
                         setTimeout(function () {{ el.click(); }}, 0); return true;",
                        text = js(text),
                        css = js(css)
                    ),
                    SCRIPT_TIMEOUT,
                )?;
                if found == true {
                    clicked = true;
                    self.say(index, total, &format!("   submit via click {label}"));
                    break;
                }
            }
        }
        if !clicked {
            return Err(Error::msg("No se encontró botón de submit ni SubmitItem()"));
        }
        self.sleep(Duration::from_millis(500))?;
        if let Ok(Value::Array(messages)) = self.eval(
            "return (window.__wkartMessages || []).slice(0, 5);",
            Duration::from_secs(3),
        ) {
            for message in messages {
                self.say(
                    index,
                    total,
                    &format!("   JS: {}", message.as_str().unwrap_or_default()),
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(preset: &str, spoof: bool) -> UploadRequest {
        UploadRequest {
            files: vec![PathBuf::from("a.gif")],
            prefix: String::new(),
            preset: preset.into(),
            appid: "  ".into(),
            spoof,
            existing_ids: " 123456, x;789012 ".into(),
        }
    }

    #[test]
    fn the_form_is_resolved_like_upload_tool() {
        let job = UploadJob::from_request(request("panorama_5_630", false));
        assert_eq!(job.title_prefix, "WorkshopArt");
        assert_eq!(
            job.workshop_appid, "480",
            "'  ' is stripped after the default, and an empty appid is Spacewar"
        );
        assert_eq!(job.mode, UploadMode::Artwork);
        assert!(job.spoof_dimensions, "the panorama spoofs on its own");
        assert_eq!(job.pubids, ["123456", "789012"]);

        // The checkbox is ignored in screenshot mode, auto-spoof is not.
        assert!(!UploadJob::from_request(request("screenshot_638", true)).spoof_dimensions);
        assert!(UploadJob::from_request(request("manual_screenshot", false)).spoof_dimensions);
        assert!(UploadJob::from_request(request("artwork_2part", true)).spoof_dimensions);
        // An unknown preset falls back to the first one.
        assert_eq!(
            UploadJob::from_request(request("nope", false)).mode,
            UploadMode::Workshop
        );
    }

    #[test]
    fn only_a_numeric_appid_reaches_the_form() {
        let appid = |raw: &str| {
            let mut form = request("workshop_5part", false);
            form.appid = raw.into();
            UploadJob::from_request(form).workshop_appid
        };
        assert_eq!(appid(" 4000 "), "4000");
        assert_eq!(appid(""), "480");
        assert_eq!(appid("480'); alert(1); ('"), "480");
        assert_eq!(appid("-1"), "480");
        assert_eq!(appid("1e3"), "480");
    }

    #[test]
    fn hidden_fields_and_form_follow_the_mode() {
        assert_eq!(
            hidden_fields(UploadMode::Workshop, "480"),
            ("480".to_string(), "0")
        );
        assert_eq!(
            hidden_fields(UploadMode::Screenshot, "480"),
            ("767".to_string(), "5")
        );
        assert_eq!(
            hidden_fields(UploadMode::Artwork, "480"),
            ("767".to_string(), "3")
        );
        assert_eq!(form_path(None), "/sharedfiles/edititem/767/3/");
        assert_eq!(
            form_path(Some("123456")),
            "/sharedfiles/edititem/767/3/123456/"
        );
    }

    #[test]
    fn gifs_end_in_the_steam_trailer() {
        let data = vec![b'G', b'I', b'F', gif::GIF_TRAILER];
        assert_eq!(
            upload_bytes(data.clone(), Path::new("a.GIF")).last(),
            Some(&gif::STEAM_TRAILER)
        );
        assert_eq!(upload_bytes(data.clone(), Path::new("a.png")), data);
        assert_eq!(mime_type(Path::new("x.JPEG")), "image/jpeg");
        assert_eq!(mime_type(Path::new("x.gif")), "image/gif");
        assert_eq!(mime_type(Path::new("x")), "application/octet-stream");
    }

    #[test]
    fn image_size_reads_patched_gifs_and_other_images() {
        let mut gif_bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif_bytes);
            encoder
                .encode(&[0u8; 3 * 4 * 4], 3, 4, image::ExtendedColorType::Rgba8)
                .unwrap();
        }
        let patched = upload_bytes(gif_bytes, Path::new("a.gif"));
        assert_eq!(image_size(&patched, Path::new("a.gif")), Some((3, 4)));

        let mut png = Vec::new();
        image::RgbImage::new(7, 5)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(image_size(&png, Path::new("b.png")), Some((7, 5)));
        assert_eq!(image_size(b"nope", Path::new("c.jpg")), None);
    }

    #[test]
    fn sensitive_cookies_are_redacted() {
        let page = r#"{"steamLoginSecure": "7656%7C%7Csecret", "other": "keep"} sessionid=abc123; SessionID=XYZ&x=1 steamMachineAuth7656=zz wg_hmac="q""#;
        let redacted = redact_sensitive(page);
        assert!(
            !redacted.contains("secret")
                && !redacted.contains("abc123")
                && !redacted.contains("XYZ")
                && !redacted.contains("=zz")
        );
        assert!(redacted.contains(r#""steamLoginSecure": "[REDACTED]""#));
        assert!(redacted.contains("sessionid=[REDACTED];"));
        assert!(redacted.contains("SessionID=[REDACTED]&x=1"));
        assert!(redacted.contains("steamMachineAuth7656=[REDACTED]"));
        assert!(redacted.contains(r#""other": "keep""#));
        assert_eq!(redact_sensitive("nothing here"), "nothing here");
    }

    #[test]
    fn rotation_keeps_the_newest_of_each_kind() {
        let dir = std::env::temp_dir().join(format!("wkart_rotate_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let base = SystemTime::now() - Duration::from_secs(1000);
        let touch = |name: &str, age: u64| {
            let path = dir.join(name);
            std::fs::write(&path, b"x").unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(base + Duration::from_secs(age)).unwrap();
        };
        for i in 0..13 {
            touch(&format!("pw_fail_{i}.html"), i);
        }
        touch("pw_fail_x.txt", 0);
        touch("runtime.log", 0);
        for i in 0..3 {
            touch(&format!("pw_no_fileinput_{i}.html"), i);
        }
        rotate_dumps(&dir, 10);
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        let fails: Vec<&String> = left
            .iter()
            .filter(|n| n.starts_with("pw_fail_") && n.ends_with(".html"))
            .collect();
        assert_eq!(fails.len(), 10);
        assert!(
            !left.contains(&"pw_fail_0.html".to_string())
                && !left.contains(&"pw_fail_2.html".to_string())
        );
        assert!(
            left.contains(&"pw_fail_3.html".to_string())
                && left.contains(&"pw_fail_12.html".to_string())
        );
        assert!(
            left.contains(&"pw_fail_x.txt".to_string())
                && left.contains(&"runtime.log".to_string())
        );
        assert_eq!(
            left.iter()
                .filter(|n| n.starts_with("pw_no_fileinput_"))
                .count(),
            3
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dump_patterns_follow_fnmatch() {
        assert!(dump_matches("up_3.gif", "up_", "."));
        assert!(!dump_matches("up_3", "up_", "."));
        assert!(!dump_matches("upload_fail_1.html", "up_", "."));
        assert!(dump_matches(
            "pw_no_fileinput_1.png",
            "pw_no_fileinput_",
            ""
        ));
        assert!(!dump_matches("pw_fail_1.png", "pw_fail_", ".html"));
    }

    #[test]
    fn log_values_print_like_python() {
        let applied = json!({ "consumer_app_id": "480", "file_type": "0", "visibility": null });
        assert_eq!(
            py_repr(&applied),
            "{'consumer_app_id': '480', 'file_type': '0', 'visibility': None}"
        );
        assert_eq!(
            py_repr(&json!({ "w": "1000", "h": "1" })),
            "{'w': '1000', 'h': '1'}"
        );
        assert_eq!(py_repr(&json!("it's")), "\"it's\"");
        assert_eq!(hidden_field_mismatch(&applied, "480", "0"), None);
        assert_eq!(
            hidden_field_mismatch(
                &json!({ "consumer_app_id": null, "file_type": "3" }),
                "767",
                "5"
            ),
            Some("{'consumer_app_id': (None, '767'), 'file_type': ('3', '5')}".to_string())
        );
    }

    #[test]
    fn session_errors_are_not_retried() {
        assert!(is_session_error(
            "Sesión expirada: Steam redirigió a login."
        ));
        assert!(!is_session_error("Timeout 30000ms exceeded."));
    }

    #[test]
    fn folders_list_images_in_upload_order() {
        let dir = std::env::temp_dir().join(format!("wkart_folder_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub.gif")).unwrap();
        for name in ["b_part_2.gif", "a_part_1.PNG", "notes.txt", "c.webp"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let names: Vec<String> = folder_images(&dir)
            .unwrap()
            .iter()
            .map(|p| wkart_engine::workspace::name_of(p))
            .collect();
        assert_eq!(names, ["a_part_1.PNG", "b_part_2.gif", "c.webp"]);

        let rows = file_rows(vec![
            dir.join("c.webp"),
            dir.join("C.WEBP"),
            dir.join("missing.gif"),
        ]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "c.webp");
        assert!(rows[0].path.is_absolute());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
