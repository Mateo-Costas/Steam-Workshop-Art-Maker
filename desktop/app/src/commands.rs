//! Commands the interface calls with `invoke`.
//!
//! They wrap the engine and keep the behaviour of the Python interface (log
//! texts, recent files, model choice). Long work runs on blocking threads so
//! the windows stay responsive; the jobs of the main window live in
//! [`crate::jobs`] and the Steam upload in [`crate::uploader`].

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use image::RgbImage;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::ipc::Response;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;
use wkart_engine::color::{self, Adjustments};
use wkart_engine::media::{self, MediaInfo};
use wkart_engine::models::{self, ModelManager};
use wkart_engine::presets::{self, Preset};
use wkart_engine::steam::{self, ProfileError};
use wkart_engine::updates::{self, Release};
use wkart_engine::workspace::{self, name_of};
use wkart_engine::{export, file_size, gpu, mb, quality, rife, setup, Engine};

use crate::logging::{self, PanelLine, SUCCESS, UI};
use crate::state::{lock, AppState};
use crate::{jobs, uploader, windows, APP_VERSION};

/// Most entries kept in `ui.recent_files` (files.py `_MAX_RECENT_FILES`).
pub const MAX_RECENT: usize = 8;

/// Size of the live colour preview (color_preview.py).
const COLOR_PREVIEW_W: u32 = 300;
const COLOR_PREVIEW_H: u32 = 170;
const COLOR_PREVIEW_FRAMES: usize = 20;

pub fn handler() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        app_info,
        set_config,
        save_colors,
        color_style,
        check_for_update,
        log_ui,
        log_history,
        run_setup,
        check_system,
        choose_model,
        file_loaded,
        recent_files,
        poster,
        color_preview,
        presets_list,
        fragments_info,
        export_zip,
        open_path,
        open_url,
        reveal_path,
        steam_profile,
        steam_profile_url,
        file_sizes,
        rife_info,
        report_get,
        report_export,
        open_report,
        open_fragment_preview,
        fragment_preview_data,
        jobs::cancel_job,
        jobs::job_ai,
        jobs::job_colors,
        jobs::job_convert,
        jobs::job_rife,
        jobs::job_fragment,
        jobs::job_pipeline,
        jobs::job_optimize,
        jobs::job_download_models,
        jobs::job_download_rife,
        uploader::open_upload_tool,
        uploader::upload_init,
        uploader::upload_presets,
        uploader::upload_open_steam,
        uploader::upload_check_session,
        uploader::upload_start,
        uploader::upload_files,
        uploader::upload_folder_files,
        fragment_preview_layout,
        windows::window_args,
        windows::fit_window,
    ]
}

fn engine(state: &State<'_, AppState>) -> Arc<Engine> {
    state.engine.clone()
}

/// Run blocking work off the async runtime.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| format!("Error interno: {e}"))
}

/// Let the windows show `path` through the asset protocol.
pub fn allow_asset(app: &AppHandle, path: &Path) {
    if let Err(e) = app.asset_protocol_scope().allow_file(path) {
        log::debug!("No se pudo permitir {}: {e}", path.display());
    }
}

pub fn png_data_url(img: &RgbImage) -> Result<String, String> {
    let mut bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

// ----------------------------------------------------------------------
// Application, configuration and log
// ----------------------------------------------------------------------

#[derive(Serialize)]
pub struct AppInfo {
    version: &'static str,
    config: Value,
    upload_only: bool,
    app_dir: PathBuf,
    logs_dir: PathBuf,
    steam_upload_url: &'static str,
    colors: ColorSettings,
}

/// The colour sliders of step 2: their ranges, the one-click styles and the
/// values the user left them at (config `ui.colors`).
#[derive(Serialize)]
pub struct ColorSettings {
    ranges: [(&'static str, f64, f64); 5],
    styles: Vec<&'static str>,
    saved: Adjustments,
}

#[tauri::command]
pub fn app_info(app: AppHandle, state: State<'_, AppState>) -> AppInfo {
    AppInfo {
        version: APP_VERSION,
        config: state.engine.config.snapshot(),
        upload_only: app.get_webview_window("main").is_none(),
        app_dir: state.engine.paths().app_dir.clone(),
        logs_dir: state.engine.paths().logs_dir.clone(),
        steam_upload_url: presets::STEAM_UPLOAD_URL,
        colors: ColorSettings {
            ranges: color::RANGES,
            styles: color::PRESETS.iter().map(|(key, _)| *key).collect(),
            saved: color::clamp(&state.engine.config.get("ui.colors").unwrap_or(Value::Null)),
        },
    }
}

/// Remember the colour sliders (`ui.colors`), rounded to 3 decimals and clamped.
#[tauri::command]
pub fn save_colors(state: State<'_, AppState>, values: Value) -> Adjustments {
    let round = |value: f64| (value * 1000.0).round() / 1000.0;
    let adj = color::clamp(&values);
    let saved = Adjustments {
        contrast: round(adj.contrast),
        saturation: round(adj.saturation),
        vibrance: round(adj.vibrance),
        sharpness: round(adj.sharpness),
        temperature: round(adj.temperature),
    };
    state.engine.config.set("ui.colors", json!(saved));
    saved
}

/// The slider values of one-click style `key` (`color::PRESETS`).
#[tauri::command]
pub fn color_style(key: String) -> Result<Adjustments, String> {
    let adj = color::preset(&key).ok_or_else(|| format!("Estilo de color desconocido: {key}"))?;
    log::info!(target: UI, "Estilo de color: {key} {}", jobs::adjustments_text(&adj));
    Ok(adj)
}

/// The newer release to announce, if any: at most one request a day unless
/// `force`, none when the user turned the notice off (`updates.check`).
#[tauri::command]
pub async fn check_for_update(
    state: State<'_, AppState>,
    force: bool,
) -> Result<Option<Release>, String> {
    let engine = engine(&state);
    blocking(move || {
        updates::check_for_update(&engine.config, APP_VERSION, force, || {
            updates::latest_release(Duration::from_secs(8))
        })
    })
    .await
}

/// Change one setting (`ui.language`, `ui.steam_vanity`...); it is saved at once.
#[tauri::command]
pub fn set_config(state: State<'_, AppState>, key: String, value: Value) {
    state.engine.config.set(&key, value);
}

/// A line the interface writes to the log (`level` INFO, SUCCESS, WARNING or ERROR).
#[tauri::command]
pub fn log_ui(level: String, text: String) {
    match level.as_str() {
        "SUCCESS" => log::info!(target: SUCCESS, "{text}"),
        "WARNING" => log::warn!(target: UI, "{text}"),
        "ERROR" => log::error!(target: UI, "{text}"),
        _ => log::info!(target: UI, "{text}"),
    }
}

/// Lines logged before the window was ready to receive them.
#[tauri::command]
pub fn log_history() -> Vec<PanelLine> {
    logging::history()
}

// ----------------------------------------------------------------------
// Start-up and system status
// ----------------------------------------------------------------------

#[derive(Clone, Serialize)]
struct SetupLine {
    msg: String,
    pct: Option<f64>,
}

#[derive(Serialize)]
pub struct SetupResult {
    ok: bool,
    downloaded: bool,
}

/// Check (and download when missing) FFmpeg, gifski, the AI models and RIFE.
/// Each step reaches the splash as a `setup-log` event.
#[tauri::command]
pub async fn run_setup(app: AppHandle, state: State<'_, AppState>) -> Result<SetupResult, String> {
    let engine = engine(&state);
    blocking(move || {
        log::info!("WorkshopArt v{APP_VERSION} iniciado");
        let emitter = app.clone();
        let report = setup::check_dependencies(&engine, move |msg, pct| {
            let _ = emitter.emit_to(
                "main",
                "setup-log",
                SetupLine {
                    msg: msg.to_string(),
                    pct,
                },
            );
        });
        SetupResult {
            ok: report.ok,
            downloaded: report.downloaded,
        }
    })
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelEntry {
    id: String,
    name: String,
    description: String,
    quality_score: u32,
    speed_score: u32,
}

#[derive(Serialize)]
pub struct SystemStatus {
    gpu: bool,
    gpu_info: String,
    ffmpeg: bool,
    gifski: bool,
    models: Vec<ModelEntry>,
    models_dir: PathBuf,
}

static GPU: OnceLock<(bool, String)> = OnceLock::new();

/// GPU, FFmpeg, gifski and installed models, logged like system.py did.
#[tauri::command]
pub async fn check_system(state: State<'_, AppState>) -> Result<SystemStatus, String> {
    let engine = engine(&state);
    blocking(move || {
        let manager = ModelManager::new(engine.paths(), &engine.config);
        let (gpu, gpu_info) = GPU.get_or_init(|| gpu::detect(manager.esrgan_exe().is_some())).clone();
        if gpu {
            log::info!("GPU: {gpu_info}");
        } else {
            log::warn!("No se detecto GPU: la IA usara la CPU (mas lento). Si tienes GPU, actualiza los drivers.");
        }
        let ffmpeg = engine.ffmpeg().is_some();
        if !ffmpeg {
            log::error!("FFmpeg no encontrado: reinicia la app para descargarlo");
        }
        let gifski = engine.gifski().is_some();
        if !gifski {
            log::warn!("gifski no encontrado: se usara FFmpeg (fragmentos algo mas pesados). Reinicia la app para descargarlo.");
        }
        let models: Vec<ModelEntry> = manager
            .available_models()
            .iter()
            .map(|id| {
                let info = models::model_info(id);
                ModelEntry {
                    id: info.id,
                    name: info.name,
                    description: info.description,
                    quality_score: info.quality_score,
                    speed_score: info.speed_score,
                }
            })
            .collect();
        if models.is_empty() {
            log::warn!("No hay modelos de IA: usa 'Descargar modelos' en el paso 2");
        }
        SystemStatus { gpu, gpu_info, ffmpeg, gifski, models, models_dir: manager.models_dir }
    })
    .await
}

const ANIME_MODEL_PRIORITY: &[&str] = &[
    "realesr-animevideov3-x4",
    "realesrgan-x4plus-anime",
    "cugan-se-4x-no-denoise",
    "realesr-animevideov3-x3",
];
const GENERAL_MODEL_PRIORITY: &[&str] = &[
    "realesrgan-x4plus",
    "realesr-general-x4v3",
    "realesrnet-x4plus",
];

/// Best installed model for the kind of content (system.py `set_content_is_anime`).
pub fn pick_model(is_anime: bool, available: &[String]) -> Option<String> {
    let priority = if is_anime {
        ANIME_MODEL_PRIORITY
    } else {
        GENERAL_MODEL_PRIORITY
    };
    priority
        .iter()
        .find(|m| available.iter().any(|a| a == *m))
        .map(|m| m.to_string())
        .or_else(|| available.first().cloned())
}

/// Save the anime / not-anime answer and return the model to select.
#[tauri::command]
pub fn choose_model(state: State<'_, AppState>, is_anime: bool) -> Option<String> {
    let engine = &state.engine;
    engine.config.set("ui.is_anime", Value::Bool(is_anime));
    let available = ModelManager::new(engine.paths(), &engine.config).available_models();
    let chosen = pick_model(is_anime, &available)?;
    log::info!(
        "Contenido {}: modelo {chosen}",
        if is_anime { "anime" } else { "no anime" }
    );
    Some(chosen)
}

// ----------------------------------------------------------------------
// Current file
// ----------------------------------------------------------------------

/// `path` first, without repeats, at most [`MAX_RECENT`] entries.
pub fn push_recent(recent: &[String], path: &str) -> Vec<String> {
    std::iter::once(path.to_string())
        .chain(recent.iter().filter(|p| p.as_str() != path).cloned())
        .take(MAX_RECENT)
        .collect()
}

fn stored_recent(engine: &Engine) -> Vec<String> {
    match engine.config.get("ui.recent_files") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

#[derive(Serialize)]
pub struct LoadedFile {
    path: PathBuf,
    name: String,
    kind: &'static str,
    info: Option<MediaInfo>,
    error: Option<String>,
    suggestion: Option<&'static str>,
}

/// A file was chosen: remember it, read its facts and log it (files.py `show_file_info`).
#[tauri::command]
pub async fn file_loaded(
    app: AppHandle,
    state: State<'_, AppState>,
    path: PathBuf,
) -> Result<LoadedFile, String> {
    if !path.is_file() {
        return Err("i18n:file_missing".into());
    }
    let engine = engine(&state);
    allow_asset(&app, &path);
    let recent = push_recent(&stored_recent(&engine), &path.to_string_lossy());
    engine.config.set("ui.recent_files", json!(recent));
    blocking(move || {
        let name = name_of(&path);
        let kind = if media::is_gif(&path) {
            "gif"
        } else if media::is_video(&path) {
            "video"
        } else {
            "image"
        };
        let (info, error) = match media::media_info(engine.ffmpeg().as_deref(), &path) {
            Ok(info) => (Some(info), None),
            Err(e) => {
                log::warn!("No se pudo leer {name}: {e}");
                (None, Some(e.to_string()))
            }
        };
        let suggestion = info
            .as_ref()
            .and_then(|i| presets::format_suggestion(i.width, i.height));
        log::info!("Archivo cargado: {name}");
        LoadedFile {
            path,
            name,
            kind,
            info,
            error,
            suggestion,
        }
    })
    .await
}

/// Recent files that still exist, most recent first.
#[tauri::command]
pub fn recent_files(state: State<'_, AppState>) -> Vec<PathBuf> {
    stored_recent(&state.engine)
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .collect()
}

/// First frame of a video as a PNG data URL (the file panel's still image when
/// the web view cannot play the video).
#[tauri::command]
pub async fn poster(
    state: State<'_, AppState>,
    path: PathBuf,
    max_width: u32,
) -> Result<String, String> {
    let engine = engine(&state);
    blocking(move || {
        let ffmpeg = engine.require_ffmpeg().map_err(|e| e.to_string())?;
        let work = engine
            .paths()
            .make_temp_dir("wkart_poster_")
            .map_err(|e| e.to_string())?;
        let png = media::first_frame(
            &ffmpeg,
            &path,
            &work.path().join("poster.png"),
            Some(max_width),
        )
        .map_err(|e| e.to_string())?;
        let img = image::open(&png).map_err(|e| e.to_string())?.to_rgb8();
        png_data_url(&img)
    })
    .await?
}

/// Header of [`color_preview`]'s answer: width, height, frame count and delay
/// (little-endian u32), then `count` RGBA frames.
pub fn encode_frames(frames: &[RgbImage], delay_ms: u32) -> Vec<u8> {
    let (w, h) = frames.first().map(|f| f.dimensions()).unwrap_or((0, 0));
    let mut out = Vec::with_capacity(16 + frames.len() * (w * h * 4) as usize);
    for value in [w, h, frames.len() as u32, delay_ms] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    for frame in frames {
        for px in frame.pixels() {
            out.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
    }
    out
}

/// The colour sliders applied to a small copy of the current file.
#[tauri::command]
pub async fn color_preview(
    state: State<'_, AppState>,
    path: PathBuf,
    adjust: Adjustments,
) -> Result<Response, String> {
    let cached = lock(&state.preview)
        .as_ref()
        .filter(|(p, _)| *p == path)
        .map(|(_, s)| s.clone());
    let source = match cached {
        Some(source) => source,
        None => {
            let p = path.clone();
            let loaded = blocking(move || {
                color::load_preview_source(
                    &p,
                    COLOR_PREVIEW_W,
                    COLOR_PREVIEW_H,
                    COLOR_PREVIEW_FRAMES,
                )
            })
            .await?
            .map_err(|e| e.to_string())?;
            let loaded = Arc::new(loaded);
            *lock(&state.preview) = Some((path, loaded.clone()));
            loaded
        }
    };
    let bytes = blocking(move || {
        let frames: Vec<RgbImage> = source
            .frames
            .iter()
            .map(|f| color::apply(f, &adjust))
            .collect();
        encode_frames(&frames, source.delay_ms)
    })
    .await?;
    Ok(Response::new(bytes))
}

// ----------------------------------------------------------------------
// Presets, fragments and the Steam pack
// ----------------------------------------------------------------------

/// Every fragmentation preset with the user's sizes applied.
#[tauri::command]
pub fn presets_list(state: State<'_, AppState>) -> Vec<Preset> {
    presets::PRESET_KEYS
        .iter()
        .filter_map(|key| presets::preset_config(key, &state.engine.config).ok())
        .collect()
}

#[derive(Serialize)]
pub struct FragmentsInfo {
    files: Vec<jobs::FragmentFile>,
    preset: Option<String>,
    js: String,
    /// The fragments folder of `source`, when it exists.
    dir: Option<PathBuf>,
}

/// JavaScript for the browser console (upload.py `steam_js_for_current`).
fn steam_js_for(engine: &Engine, preset: Option<&str>) -> String {
    match preset.and_then(|key| presets::preset_config(key, &engine.config).ok()) {
        Some(p) => presets::steam_js_snippet(p.upload_hint, p.spoof_dims),
        None => presets::steam_js_snippet("workshop", false),
    }
}

/// Fragments already made from `source`, the preset that made them (unless
/// given) and its console snippet. Without a source: no files, and the
/// snippet of `preset` (Workshop when none).
#[tauri::command]
pub fn fragments_info(
    app: AppHandle,
    state: State<'_, AppState>,
    source: Option<PathBuf>,
    preset: Option<String>,
) -> FragmentsInfo {
    let engine = &state.engine;
    let Some(source) = source else {
        return FragmentsInfo {
            files: Vec::new(),
            js: steam_js_for(engine, preset.as_deref()),
            preset,
            dir: None,
        };
    };
    let paths = workspace::list_fragments(&source, "");
    for p in &paths {
        allow_asset(&app, p);
    }
    let preset =
        preset.or_else(|| workspace::manifest_preset(&workspace::read_fragments_manifest(&source)));
    let dir = Some(workspace::fragments_dir(&source)).filter(|d| d.is_dir());
    FragmentsInfo {
        files: jobs::fragment_files(&paths),
        js: steam_js_for(engine, preset.as_deref()),
        preset,
        dir,
    }
}

/// Write `{stem}_steam_pack.zip` next to the fragments.
#[tauri::command]
pub async fn export_zip(source: PathBuf, readme: String) -> Result<PathBuf, String> {
    blocking(move || {
        let fragments = workspace::list_fragments(&source, "");
        let zip = export::pack_path(&fragments, &source).ok_or("i18n:no_fragments_yet")?;
        let written = export::write_pack(&zip, &fragments, &readme).map_err(|e| e.to_string())?;
        log::info!(target: SUCCESS, "Pack exportado: {}", written.display());
        Ok(written)
    })
    .await?
}

#[tauri::command]
pub fn open_path(app: AppHandle, path: PathBuf) -> Result<(), String> {
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_url(app: AppHandle, url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("URL no valida".into());
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn reveal_path(app: AppHandle, path: PathBuf) -> Result<(), String> {
    app.opener()
        .reveal_item_in_dir(path)
        .map_err(|e| e.to_string())
}

/// Sizes in MB of several files (0 when missing).
#[tauri::command]
pub fn file_sizes(paths: Vec<PathBuf>) -> Vec<f64> {
    paths.iter().map(|p| mb(file_size(p))).collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RifeInfo {
    /// Best installed model; `None` when RIFE is not installed.
    model: Option<String>,
    /// Size of the download offered when it is missing.
    download_mb: u32,
}

/// Is RIFE installed, and with which model.
#[tauri::command]
pub fn rife_info(state: State<'_, AppState>) -> RifeInfo {
    let engine = &state.engine;
    let model = engine
        .paths()
        .find_tool("rife-ncnn-vulkan")
        .and_then(|_| rife::find_model(engine))
        .map(|(name, _)| name);
    RifeInfo {
        model,
        download_mb: setup::RIFE_DOWNLOAD_MB,
    }
}

// ----------------------------------------------------------------------
// Steam profile
// ----------------------------------------------------------------------

#[derive(Serialize, Default)]
pub struct ProfileAnswer {
    url: String,
    name: Option<String>,
    online: bool,
    avatar: Option<String>,
    level: Option<u32>,
    /// `profile_bad_url`, `steam_unreachable`, `steam_bad_answer` or
    /// `profile_unavailable`.
    error: Option<&'static str>,
    detail: Option<String>,
}

/// Canonical steamcommunity.com URL of what the user typed, or `None` when it
/// is not a Steam profile (nothing is fetched).
#[tauri::command]
pub fn steam_profile_url(raw: String) -> Option<String> {
    steam::profile_url(&raw)
}

/// Look up a public Steam profile (name, avatar, level).
#[tauri::command]
pub async fn steam_profile(
    raw: String,
    with_level: bool,
    with_avatar: bool,
) -> Result<ProfileAnswer, String> {
    blocking(move || {
        let Some(url) = steam::profile_url(&raw) else {
            return ProfileAnswer {
                error: Some("profile_bad_url"),
                ..ProfileAnswer::default()
            };
        };
        let mut answer = ProfileAnswer {
            url: url.clone(),
            ..ProfileAnswer::default()
        };
        match steam::fetch_profile(&url) {
            Ok(profile) => {
                answer.name = Some(profile.name);
                answer.online = profile.online;
                if with_avatar && !profile.avatar_url.is_empty() {
                    answer.avatar =
                        steam::fetch_avatar(&profile.avatar_url).map(|(bytes, mime)| {
                            format!(
                                "data:{mime};base64,{}",
                                base64::engine::general_purpose::STANDARD.encode(bytes)
                            )
                        });
                }
                if with_level {
                    answer.level = steam::fetch_level(&url);
                }
            }
            Err(ProfileError::Unreachable(detail)) => {
                answer.error = Some("steam_unreachable");
                answer.detail = Some(detail);
            }
            Err(ProfileError::BadAnswer) => answer.error = Some("steam_bad_answer"),
            Err(ProfileError::Unavailable(detail)) => {
                answer.error = Some("profile_unavailable");
                answer.detail = Some(detail);
            }
        }
        answer
    })
    .await
}

// ----------------------------------------------------------------------
// Quality report
// ----------------------------------------------------------------------

#[derive(Serialize)]
pub struct ReportView {
    report: quality::Report,
    original_thumb: Option<String>,
    processed_thumb: Option<String>,
    original_info: Option<MediaInfo>,
    processed_info: Option<MediaInfo>,
}

fn thumb(engine: &Engine, path: &Path) -> Option<String> {
    let frame = quality::first_frame_rgb(engine, path).ok()?;
    let small = image::DynamicImage::ImageRgb8(frame)
        .thumbnail(300, 200)
        .to_rgb8();
    png_data_url(&small).ok()
}

fn report_of(state: &State<'_, AppState>, id: u32) -> Result<quality::Report, String> {
    lock(&state.reports)
        .get(&id)
        .cloned()
        .ok_or_else(|| "Reporte no encontrado".to_string())
}

/// Everything the report window shows.
#[tauri::command]
pub async fn report_get(state: State<'_, AppState>, id: u32) -> Result<ReportView, String> {
    let report = report_of(&state, id)?;
    let engine = engine(&state);
    blocking(move || {
        let ffmpeg = engine.ffmpeg();
        let info = |p: &Path| media::media_info(ffmpeg.as_deref(), p).ok();
        ReportView {
            original_thumb: thumb(&engine, &report.original_file),
            processed_thumb: thumb(&engine, &report.processed_file),
            original_info: info(&report.original_file),
            processed_info: info(&report.processed_file),
            report,
        }
    })
    .await
}

/// Save the report as text next to the processed file.
#[tauri::command]
pub fn report_export(state: State<'_, AppState>, id: u32) -> Result<PathBuf, String> {
    quality::export_report(&report_of(&state, id)?).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn open_report(app: AppHandle, id: u32) -> Result<(), String> {
    windows::open_report(&app, id).map_err(|e| e.to_string())
}

// ----------------------------------------------------------------------
// Fragment preview ("how it will look on Steam")
// ----------------------------------------------------------------------

#[tauri::command]
pub async fn open_fragment_preview(
    app: AppHandle,
    state: State<'_, AppState>,
    source: PathBuf,
    preset: String,
) -> Result<(), String> {
    allow_asset(&app, &source);
    let id = state.next_id();
    windows::open_fragment_preview(&app, id, &source, &preset).map_err(|e| e.to_string())
}

#[derive(Serialize)]
pub struct FragmentPreviewData {
    source: PathBuf,
    name: String,
    kind: &'static str,
    preset: Preset,
    width: u32,
    height: u32,
    /// For a video, what is shown: an animated WebP of up to 60 frames
    /// spread over the whole video (fragment_preview._load_frames).
    animation: Option<PathBuf>,
    layout: windows::PreviewLayout,
}

/// fragment_preview.py: `_MAX_FRAMES` and `_LOAD_WIDTH`.
const PREVIEW_MAX_FRAMES: u32 = 60;
const PREVIEW_LOAD_WIDTH: u32 = 1000;

/// Geometry of the source and the preset for the preview window.
#[tauri::command]
pub async fn fragment_preview_data(
    app: AppHandle,
    state: State<'_, AppState>,
    source: PathBuf,
    preset: String,
) -> Result<FragmentPreviewData, String> {
    let engine = engine(&state);
    allow_asset(&app, &source);
    blocking(move || {
        let preset = presets::preset_config(&preset, &engine.config).map_err(|e| e.to_string())?;
        let info =
            media::media_info(engine.ffmpeg().as_deref(), &source).map_err(|e| e.to_string())?;
        let animation = match info.kind {
            "video" => {
                let ffmpeg = engine.ffmpeg().ok_or("FFmpeg no esta disponible")?;
                // Kept until the app closes, which empties the temp folder.
                let work = engine
                    .paths()
                    .make_temp_dir("wkart_preview_")
                    .map_err(|e| e.to_string())?;
                let webp = media::sample_animation(
                    &ffmpeg,
                    &source,
                    &work.keep().join("preview.webp"),
                    PREVIEW_MAX_FRAMES,
                    PREVIEW_LOAD_WIDTH,
                )
                .map_err(|e| e.to_string())?;
                allow_asset(&app, &webp);
                Some(webp)
            }
            _ => None,
        };
        let layout = windows::PreviewLayout::new(&preset, info.width, info.height);
        Ok(FragmentPreviewData {
            layout,
            name: name_of(&source),
            kind: info.kind,
            width: info.width,
            height: info.height,
            source,
            preset,
            animation,
        })
    })
    .await?
}

#[derive(Serialize)]
pub struct PresetLayout {
    preset: Preset,
    layout: windows::PreviewLayout,
}

/// Another preset's geometry for the same source (the preview's preset menu).
#[tauri::command]
pub fn fragment_preview_layout(
    state: State<'_, AppState>,
    preset: String,
    width: u32,
    height: u32,
) -> Result<PresetLayout, String> {
    let preset =
        presets::preset_config(&preset, &state.engine.config).map_err(|e| e.to_string())?;
    let layout = windows::PreviewLayout::new(&preset, width, height);
    Ok(PresetLayout { preset, layout })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_files_keep_eight_without_repeats() {
        let recent: Vec<String> = (0..8).map(|i| format!("f{i}")).collect();
        assert_eq!(push_recent(&recent, "f3")[..3], ["f3", "f0", "f1"]);
        assert_eq!(push_recent(&recent, "f3").len(), 8);
        let pushed = push_recent(&recent, "new");
        assert_eq!(pushed.len(), 8);
        assert_eq!(pushed[0], "new");
        assert!(!pushed.contains(&"f7".to_string()));
        assert_eq!(push_recent(&[], "a"), ["a"]);
    }

    #[test]
    fn model_choice_follows_the_python_priority() {
        let available: Vec<String> = [
            "realesrgan-x4plus-anime",
            "realesr-general-x4v3",
            "cugan-se-2x",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            pick_model(true, &available).as_deref(),
            Some("realesrgan-x4plus-anime")
        );
        assert_eq!(
            pick_model(false, &available).as_deref(),
            Some("realesr-general-x4v3")
        );
        let other = vec!["cugan-se-2x".to_string()];
        assert_eq!(pick_model(true, &other).as_deref(), Some("cugan-se-2x"));
        assert_eq!(pick_model(false, &[]), None);
    }

    #[test]
    fn preview_frames_are_packed_as_rgba_with_a_header() {
        let frame = RgbImage::from_pixel(2, 1, image::Rgb([10, 20, 30]));
        let bytes = encode_frames(&[frame.clone(), frame], 70);
        assert_eq!(
            &bytes[..16],
            &[2, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 70, 0, 0, 0]
        );
        assert_eq!(bytes.len(), 16 + 2 * 2 * 4);
        assert_eq!(&bytes[16..20], &[10, 20, 30, 255]);
    }

    #[test]
    fn console_snippet_falls_back_to_workshop() {
        let paths = wkart_engine::paths::init(wkart_engine::AppPaths::new(
            &std::env::temp_dir().join("wkart_cmd_test"),
        ));
        let config = Arc::new(wkart_engine::Config::load(&paths.config_file));
        let engine = Engine::new(config);
        assert_eq!(
            steam_js_for(&engine, None),
            presets::steam_js_snippet("workshop", false)
        );
        assert_eq!(
            steam_js_for(&engine, Some("nope")),
            presets::steam_js_snippet("workshop", false)
        );
        let panorama = presets::preset_config("panorama_5_630", &engine.config).unwrap();
        assert_eq!(
            steam_js_for(&engine, Some("panorama_5_630")),
            presets::steam_js_snippet(panorama.upload_hint, true)
        );
    }
}
