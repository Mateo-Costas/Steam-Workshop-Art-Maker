//! Background jobs of the main window.
//!
//! One job runs at a time (the Python build allowed several at once and they
//! could overwrite each other's output). The work runs on a blocking thread;
//! progress reaches the status bar as `job-progress` events and the Cancel
//! button flips the job's [`Task`] flag. A cancelled job fails with
//! [`CANCELLED`]; an error the interface can translate fails with
//! `i18n:<key>`; any other error text is shown as it is.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};
use wkart_engine::color::{self, Adjustments};
use wkart_engine::encode::{self, VideoToGif};
use wkart_engine::models::ModelManager;
use wkart_engine::workspace::{self, name_of, stem_of};
use wkart_engine::{
    file_size, frames, mb, quality, rife, setup, shrink, split, Engine, Error, Task,
};

use crate::logging::SUCCESS;
use crate::state::{lock, AppState};

/// Error text of a job stopped by the user.
pub const CANCELLED: &str = "__cancelled__";
/// Error text when a job is already running.
pub const BUSY: &str = "i18n:job_busy";

/// Engine messages that have a translation (`err_*` keys of i18n.json).
const KNOWN_ERRORS: &[(&str, &str)] = &[
    ("No se pudieron extraer los frames", "err_extract_frames"),
    (
        "El procesamiento con IA ha fallado. Prueba con otro modelo o desactiva la GPU.",
        "err_ai_failed",
    ),
    ("No se pudo crear el GIF", "err_build_gif"),
];

/// One status-bar update. `key` is an i18n key the interface translates;
/// otherwise `text` is shown as is (engine messages, in Spanish). A missing
/// `pct` leaves the progress bar where it is; a missing `icon` keeps the
/// job's own icon.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Progress {
    pub pct: Option<f64>,
    pub key: Option<&'static str>,
    pub text: Option<String>,
    pub icon: Option<&'static str>,
}

/// Where the engine's progress messages go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sink {
    /// Status bar, text and percentage.
    Status,
    /// Status bar, text only: the bar stays where the job put it.
    Text,
    /// Nowhere: the engine already logs each step and the status bar keeps
    /// the job's own text (the size optimiser did this in Python).
    Quiet,
}

/// Show a translated status (`key`) with an icon.
pub fn status(app: &AppHandle, key: &'static str, pct: Option<f64>, icon: &'static str) {
    let _ = app.emit_to(
        "main",
        "job-progress",
        Progress {
            pct,
            key: Some(key),
            text: None,
            icon: Some(icon),
        },
    );
}

/// Progress event of an engine message.
pub fn engine_progress(pct: f64, message: &str, sink: Sink) -> Progress {
    let pct = if sink == Sink::Status && pct >= 0.0 {
        Some(pct)
    } else {
        None
    };
    Progress {
        pct,
        key: None,
        text: Some(message.to_string()),
        icon: None,
    }
}

/// A task whose messages go to the status bar as `sink` says, cancelled
/// together with `parent`.
fn task_for(app: &AppHandle, sink: Sink, parent: Option<&Task>) -> Task {
    let emitter = app.clone();
    let task = Task::new(move |pct, message| {
        if sink != Sink::Quiet {
            let _ = emitter.emit_to("main", "job-progress", engine_progress(pct, message, sink));
        }
    });
    match parent {
        Some(parent) => task.with_cancel_of(parent),
        None => task,
    }
}

/// An error the interface can translate.
pub fn keyed(key: &str) -> Error {
    Error::msg(format!("i18n:{key}"))
}

/// Message of a failed job as the interface receives it.
pub fn error_text(error: Error) -> String {
    match error {
        Error::Cancelled => CANCELLED.to_string(),
        Error::Msg(text) | Error::Integrity(text) => {
            match KNOWN_ERRORS.iter().find(|(message, _)| *message == text) {
                Some((_, key)) => format!("i18n:{key}"),
                None => text,
            }
        }
    }
}

/// Run `work` as the job of the main window.
pub async fn run<T, F>(app: &AppHandle, sink: Sink, work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Engine, &Task) -> wkart_engine::Result<T> + Send + 'static,
{
    let state = app.state::<AppState>();
    let task = {
        let mut slot = lock(&state.job);
        if slot.is_some() {
            return Err(BUSY.to_string());
        }
        let task = task_for(app, sink, None);
        *slot = Some(task.clone());
        task
    };
    let engine = state.engine.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || work(&engine, &task)).await;
    *lock(&state.job) = None;
    let result = match joined {
        Ok(result) => result.map_err(error_text),
        Err(e) => Err(format!("Error interno: {e}")),
    };
    if let Err(text) = &result {
        if text == CANCELLED {
            status(app, "status_cancelled", Some(0.0), "🛑");
            log::warn!("Proceso cancelado por el usuario");
        } else {
            status(app, "status_error", Some(0.0), "❌");
        }
    }
    result
}

/// A file a job produced, with its size and (after an AI run) its quality report.
#[derive(Debug, Serialize)]
pub struct Produced {
    pub path: PathBuf,
    pub size_mb: f64,
    pub report: Option<u32>,
}

/// One fragment as the result dialog lists it.
#[derive(Debug, Serialize)]
pub struct FragmentFile {
    pub path: PathBuf,
    pub name: String,
    pub size_mb: f64,
}

pub fn fragment_files(paths: &[PathBuf]) -> Vec<FragmentFile> {
    paths
        .iter()
        .map(|p| FragmentFile {
            path: p.clone(),
            name: name_of(p),
            size_mb: mb(file_size(p)),
        })
        .collect()
}

/// Outcome of a fragmentation (also the last step of the pipeline).
#[derive(Debug, Serialize)]
pub struct Fragmented {
    /// The file that was cut (after the pipeline: the improved file).
    pub source: PathBuf,
    pub preset: String,
    pub fragments: Vec<FragmentFile>,
}

/// `{'contrast': 1.5, ...}`: the colour values as the Python log printed them.
pub(crate) fn adjustments_text(adj: &Adjustments) -> String {
    format!(
        "{{'contrast': {}, 'saturation': {}, 'vibrance': {}, 'sharpness': {}, 'temperature': {}}}",
        py_float(adj.contrast),
        py_float(adj.saturation),
        py_float(adj.vibrance),
        py_float(adj.sharpness),
        py_float(adj.temperature)
    )
}

/// A float as Python's repr writes it (`1.0`, not `1`).
fn py_float(value: f64) -> String {
    if value.fract() == 0.0 && value.is_finite() {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

fn store_report(app: &AppHandle, report: quality::Report) -> u32 {
    let state = app.state::<AppState>();
    let id = state.next_id();
    lock(&state.reports).insert(id, report);
    id
}

/// Cut `source` and log every fragment ("Creado: ...").
fn fragment(
    app: &AppHandle,
    engine: &Engine,
    source: &Path,
    preset: &str,
    task: &Task,
) -> wkart_engine::Result<Fragmented> {
    let text_task = task_for(app, Sink::Text, Some(task));
    split::fragment_media(engine, source, preset, &text_task).map_err(|e| match e {
        Error::Msg(text) if text.trim().is_empty() => keyed("err_fragment"),
        other => other,
    })?;
    let paths = workspace::list_fragments(source, "");
    let fragments = fragment_files(&paths);
    for f in &fragments {
        log::info!(target: SUCCESS, "Creado: {} ({:.2} MB)", f.name, f.size_mb);
    }
    Ok(Fragmented {
        source: source.to_path_buf(),
        preset: preset.to_string(),
        fragments,
    })
}

// ----------------------------------------------------------------------
// Commands
// ----------------------------------------------------------------------

/// Stop the running job (no-op when idle).
#[tauri::command]
pub fn cancel_job(app: AppHandle) {
    if let Some(task) = lock(&app.state::<AppState>().job).as_ref() {
        task.cancel();
    }
}

/// "Procesar con IA": upscale, optionally improve the colours, then build the quality report.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn job_ai(
    app: AppHandle,
    source: PathBuf,
    model: String,
    use_gpu: bool,
    enhance: bool,
    adjust: Adjustments,
    mode: String,
) -> Result<Produced, String> {
    let handle = app.clone();
    run(&app, Sink::Status, move |engine, task| {
        log::info!("=== IA: {} con {model} ({mode}) ===", name_of(&source));
        let mut output = frames::ai_upscale(engine, &source, &model, use_gpu, 10.0, 80.0, task)?;
        if enhance {
            status(&handle, "status_colors", Some(90.0), "🎨");
            output = color::enhance_colors(engine, &output, &adjust, task)?;
        }
        let size_mb = mb(file_size(&output));
        status(&handle, "status_done", Some(100.0), "✅");
        log::info!(target: SUCCESS, "Resultado: {} ({size_mb:.2} MB)", output.display());
        let details = json!({
            "model": model,
            "mode": mode,
            "enhance_colors": enhance,
            "contrast": adjust.contrast,
            "saturation": adjust.saturation,
            "vibrance": adjust.vibrance,
            "sharpness": adjust.sharpness,
            "temperature": adjust.temperature,
        });
        let report = quality::create_report(engine, &source, &output, details);
        Ok(Produced {
            path: output,
            size_mb,
            report: Some(store_report(&handle, report)),
        })
    })
    .await
}

/// "Solo colores": the sliders applied to a GIF or image.
#[tauri::command]
pub async fn job_colors(
    app: AppHandle,
    source: PathBuf,
    adjust: Adjustments,
) -> Result<Produced, String> {
    let handle = app.clone();
    run(&app, Sink::Status, move |engine, task| {
        status(&handle, "status_colors", Some(50.0), "🎨");
        log::info!("Ajustes de color: {}", adjustments_text(&adjust));
        let result = color::enhance_colors(engine, &source, &adjust, task)?;
        if result == source {
            return Err(keyed("err_colors"));
        }
        status(&handle, "status_done", Some(100.0), "✅");
        log::info!(target: SUCCESS, "Colores aplicados: {}", result.display());
        Ok(Produced {
            size_mb: mb(file_size(&result)),
            path: result,
            report: None,
        })
    })
    .await
}

/// Options of the Video → GIF dialog.
#[derive(Debug, serde::Deserialize)]
pub struct ConvertOptions {
    pub fps: u32,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub max_width: u32,
    pub colors: bool,
    pub adjust: Adjustments,
}

/// "Video → GIF" into the `convertido` folder of the workspace.
#[tauri::command]
pub async fn job_convert(
    app: AppHandle,
    source: PathBuf,
    options: ConvertOptions,
) -> Result<Produced, String> {
    let handle = app.clone();
    run(&app, Sink::Quiet, move |engine, task| {
        status(&handle, "status_converting", Some(20.0), "🎬");
        let out_dir = workspace::workspace_dir(&source, "convertido")?;
        let output = out_dir.join(format!("{}.gif", stem_of(&source)));
        workspace::archive_before_overwrite(&out_dir, &[name_of(&output)], Some(&source));
        let opts = VideoToGif {
            fps: options.fps as f64,
            start_s: options.start,
            end_s: options.end,
            size: None,
            max_width: Some(options.max_width),
        };
        let mut result = encode::convert_video_to_gif(engine, &source, &output, &opts, task)
            .map_err(|e| match e {
                Error::Cancelled => e,
                Error::Msg(text) | Error::Integrity(text) => {
                    log::warn!("{text}");
                    keyed("err_convert")
                }
            })?;
        if options.colors {
            status(&handle, "status_colors", Some(80.0), "🎨");
            result = color::enhance_colors(engine, &result, &options.adjust, task)?;
        }
        workspace::write_manifest(
            &out_dir,
            "convertir_video_a_gif",
            json!({
                "fps": options.fps,
                "inicio": options.start,
                "fin": options.end,
                "ancho_max": options.max_width,
                "colores": options.colors,
            }),
            std::slice::from_ref(&result),
            Some(&source),
        );
        let size_mb = mb(file_size(&result));
        status(&handle, "status_done", Some(100.0), "✅");
        log::info!(target: SUCCESS, "GIF creado: {} ({size_mb:.2} MB)", result.display());
        Ok(Produced {
            path: result,
            size_mb,
            report: None,
        })
    })
    .await
}

/// "Mejorar animación": RIFE frame interpolation.
#[tauri::command]
pub async fn job_rife(
    app: AppHandle,
    source: PathBuf,
    multiply: u32,
    tta: bool,
    use_gpu: bool,
) -> Result<Produced, String> {
    let handle = app.clone();
    run(&app, Sink::Status, move |engine, task| {
        let output = rife::interpolate(engine, &source, multiply, tta, use_gpu, task)?;
        status(&handle, "status_done", Some(100.0), "✅");
        Ok(Produced {
            size_mb: mb(file_size(&output)),
            path: output,
            report: None,
        })
    })
    .await
}

/// "Fragmentar" with a preset.
#[tauri::command]
pub async fn job_fragment(
    app: AppHandle,
    source: PathBuf,
    preset: String,
) -> Result<Fragmented, String> {
    let handle = app.clone();
    run(&app, Sink::Text, move |engine, task| {
        log::info!("=== Fragmentar {}: {preset} ===", name_of(&source));
        status(&handle, "status_fragmenting", Some(10.0), "✂️");
        let result = fragment(&handle, engine, &source, &preset, task)?;
        status(&handle, "status_done", Some(100.0), "✅");
        Ok(result)
    })
    .await
}

/// Pipeline 1-clic: AI (when a model is chosen), colours, fragments.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn job_pipeline(
    app: AppHandle,
    source: PathBuf,
    preset: String,
    model: Option<String>,
    use_gpu: bool,
    enhance: bool,
    adjust: Adjustments,
) -> Result<Fragmented, String> {
    let handle = app.clone();
    run(&app, Sink::Status, move |engine, task| {
        let mut work = source;
        if let Some(model) = model.filter(|m| !m.is_empty()) {
            log::info!("[Pipeline] IA con {model}");
            work = frames::ai_upscale(engine, &work, &model, use_gpu, 5.0, 60.0, task)?;
        }
        if enhance {
            status(&handle, "status_colors", Some(65.0), "🎨");
            work = color::enhance_colors(engine, &work, &adjust, task)?;
        }
        task.check()?;
        status(&handle, "status_fragmenting", Some(70.0), "✂️");
        let result = fragment(&handle, engine, &work, &preset, task)?;
        status(&handle, "status_done", Some(100.0), "✅");
        log::info!(target: SUCCESS, "[Pipeline] completado");
        Ok(result)
    })
    .await
}

/// One line of the optimiser's report.
#[derive(Debug, Serialize)]
pub struct Optimized {
    pub name: String,
    pub before_mb: f64,
    pub after_mb: Option<f64>,
    pub path: Option<PathBuf>,
}

/// "Optimizar ≤ 5 MB": re-encode GIFs together under a size cap.
#[tauri::command]
pub async fn job_optimize(
    app: AppHandle,
    files: Vec<PathBuf>,
    max_mb: f64,
) -> Result<Vec<Optimized>, String> {
    let handle = app.clone();
    run(&app, Sink::Quiet, move |engine, task| {
        status(&handle, "status_optimizing", Some(10.0), "🎯");
        let outputs = shrink::shrink_batch_to_size_cap(engine, &files, max_mb, task)?;
        let rows = files
            .iter()
            .zip(outputs)
            .map(|(src, out)| Optimized {
                name: name_of(src),
                before_mb: mb(file_size(src)),
                after_mb: out.as_ref().map(|p| mb(file_size(p))),
                path: out,
            })
            .collect();
        status(&handle, "status_done", Some(100.0), "✅");
        Ok(rows)
    })
    .await
}

/// Result of "Descargar modelos".
#[derive(Debug, Serialize)]
pub struct Downloaded {
    pub ok: bool,
    pub models: Vec<String>,
    pub dir: PathBuf,
}

/// "Descargar modelos" (Real-ESRGAN and Real-CUGAN).
#[tauri::command]
pub async fn job_download_models(app: AppHandle) -> Result<Downloaded, String> {
    let handle = app.clone();
    run(&app, Sink::Status, move |engine, task| {
        let manager = ModelManager::new(engine.paths(), &engine.config);
        let ok = manager.download_all(task);
        task.check()?;
        let models = manager.available_models();
        if ok {
            status(&handle, "models_ready", Some(100.0), "✅");
            log::info!(target: SUCCESS, "Modelos disponibles: {}", models.join(", "));
        } else {
            status(&handle, "status_error", Some(0.0), "❌");
        }
        Ok(Downloaded {
            ok,
            models,
            dir: manager.models_dir,
        })
    })
    .await
}

/// Download and install RIFE the first time "Mejorar animación" is used
/// (`download_rife` in `ui/logic/processing.py`). `true` once it is ready.
#[tauri::command]
pub async fn job_download_rife(app: AppHandle) -> Result<bool, String> {
    let handle = app.clone();
    run(&app, Sink::Status, move |engine, task| {
        let work = engine.paths().make_temp_dir("wkart_rife_dl_")?;
        setup::install_rife(engine, work.path(), task)?;
        drop(work);
        if !setup::rife_installed(engine) {
            return Err(keyed("rife_install_failed"));
        }
        status(&handle, "rife_ready", Some(100.0), "✅");
        log::info!(target: SUCCESS, "RIFE instalado");
        Ok(true)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_percent_keeps_the_bar() {
        assert_eq!(engine_progress(-1.0, "x", Sink::Status).pct, None);
        assert_eq!(engine_progress(0.0, "x", Sink::Status).pct, Some(0.0));
        assert_eq!(engine_progress(42.5, "x", Sink::Text).pct, None);
        assert_eq!(
            engine_progress(42.5, "Creando GIF...", Sink::Status)
                .text
                .as_deref(),
            Some("Creando GIF...")
        );
    }

    #[test]
    fn errors_reach_the_interface_translated_when_possible() {
        assert_eq!(error_text(Error::Cancelled), CANCELLED);
        assert_eq!(
            error_text(Error::msg("FFmpeg no esta disponible")),
            "FFmpeg no esta disponible"
        );
        assert_eq!(
            error_text(Error::msg("No se pudo crear el GIF")),
            "i18n:err_build_gif"
        );
        assert_eq!(
            error_text(Error::msg(
                "El procesamiento con IA ha fallado. Prueba con otro modelo o desactiva la GPU."
            )),
            "i18n:err_ai_failed"
        );
        assert_eq!(error_text(keyed("err_colors")), "i18n:err_colors");
    }

    #[test]
    fn colour_values_print_like_a_python_dict() {
        let adj = Adjustments {
            contrast: 1.5,
            saturation: 1.0,
            vibrance: 0.25,
            sharpness: 0.0,
            temperature: -0.1,
        };
        assert_eq!(
            adjustments_text(&adj),
            "{'contrast': 1.5, 'saturation': 1.0, 'vibrance': 0.25, 'sharpness': 0.0, 'temperature': -0.1}"
        );
    }
}
