//! Frame extraction and AI upscaling with Real-ESRGAN / Real-CUGAN
//! (`processing/frames.py` and `_ai_upscale` of `ui/logic/processing.py`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::encode::create_optimized_gif;
use crate::gif::{format_fps, playback_fps};
use crate::media::{is_image, is_video, probe_video};
use crate::models::{model_info, model_scale, EngineKind, ModelManager};
use crate::tool::{self, tail, Args};
use crate::workspace::{self, stem_of};
use crate::{Engine, Error, Result, Task};

/// PNG files of a folder, sorted by name.
pub fn list_pngs(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .map(|e| e.eq_ignore_ascii_case("png"))
                            .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

/// Extract the frames of a GIF (or video) as PNGs at a constant rate that
/// reproduces the source speed. `max_width` shrinks wider sources.
/// Returns the sorted frames and the rate, or `None` (reason logged).
pub fn extract_gif_frames(
    engine: &Engine,
    source: &Path,
    output_dir: &Path,
    max_fps: f64,
    max_width: Option<u32>,
    task: &Task,
) -> Result<Option<(Vec<PathBuf>, f64)>> {
    std::fs::create_dir_all(output_dir)?;
    let ffmpeg = engine.require_ffmpeg()?;
    let fps = if is_video(source) {
        match probe_video(&ffmpeg, source) {
            Ok(info) if info.fps > 0.0 => info.fps,
            Ok(_) => 24.0,
            Err(e) => {
                log::error!("No se pudo leer {}: {e}", workspace::name_of(source));
                return Ok(None);
            }
        }
    } else {
        playback_fps(source)
    };
    let fps = fps.min(max_fps);
    let mut filters = format!("fps={}", format_fps(fps));
    if let Some(w) = max_width {
        filters.push_str(&format!(",scale='min(iw,{w})':-2:flags=lanczos"));
    }
    let args = Args::new()
        .args(["-hide_banner", "-y", "-i"])
        .arg(source)
        .arg("-vf")
        .arg(&filters)
        .arg(output_dir.join("frame_%06d.png"));
    let out = tool::run(&ffmpeg, &args, Duration::from_secs(900), None, Some(task));
    task.check()?;
    let frames: Vec<PathBuf> = list_pngs(output_dir)
        .into_iter()
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().starts_with("frame_"))
                .unwrap_or(false)
        })
        .collect();
    if !out.ok() || frames.is_empty() {
        log::error!("Error extrayendo frames: {}", tail(&out.stderr, 300));
        return Ok(None);
    }
    Ok(Some((frames, fps)))
}

fn progress(task: &Task, message: &str, percent: f64) {
    log::info!("{message}");
    task.progress(percent, message);
}

/// Upscale every PNG in `input_dir` with Real-ESRGAN or Real-CUGAN. A GPU
/// failure is retried once on the CPU. Progress goes 20..80 like the original.
pub fn upscale_frames_batch(
    engine: &Engine,
    input_dir: &Path,
    output_dir: &Path,
    model_name: &str,
    use_gpu: bool,
    task: &Task,
) -> Result<Option<Vec<PathBuf>>> {
    std::fs::create_dir_all(output_dir)?;
    let input_frames = list_pngs(input_dir);
    if input_frames.is_empty() {
        progress(task, "Error: no hay frames de entrada", 0.0);
        return Ok(None);
    }
    // The UI may pass "model_id - description"; keep the id only.
    let model = model_name
        .split(" - ")
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    let info = model_info(&model);
    let manager = ModelManager::new(engine.paths(), &engine.config);
    let (exe, mut args) = match info.engine {
        EngineKind::Realcugan => {
            let cugan = info.cugan.expect("cugan entries carry their arguments");
            let args = Args::new()
                .arg("-s")
                .arg(cugan.scale.to_string())
                .arg("-n")
                .arg(cugan.noise.to_string())
                .arg("-m")
                .arg(manager.cugan_models_dir(cugan.model_dir));
            (manager.cugan_exe(), args)
        }
        EngineKind::Realesrgan => {
            // -s must match the model's native scale: an x2 model run with -s 4
            // produces a scrambled image.
            let args = Args::new()
                .arg("-n")
                .arg(&model)
                .arg("-s")
                .arg(model_scale(&model).to_string())
                .arg("-m")
                .arg(&manager.models_dir);
            (manager.esrgan_exe(), args)
        }
    };
    let Some(exe) = exe else {
        let tool_name = if info.engine == EngineKind::Realcugan {
            "Real-CUGAN"
        } else {
            "Real-ESRGAN"
        };
        progress(task, &format!("Error: {tool_name} no encontrado"), 0.0);
        return Ok(None);
    };
    args = args
        .arg("-i")
        .arg(input_dir)
        .arg("-o")
        .arg(output_dir)
        .arg("-f")
        .arg("png")
        .arg("-g")
        .arg(if use_gpu { "0" } else { "-1" });

    let (ok, stderr) = run_upscaler(&exe, &args, input_frames.len(), output_dir, use_gpu, task);
    task.check()?;
    let upscaled = list_pngs(output_dir);
    if ok && !upscaled.is_empty() {
        progress(
            task,
            &format!("IA completada: {} frames", upscaled.len()),
            80.0,
        );
        return Ok(Some(upscaled));
    }
    if use_gpu {
        log::warn!(
            "Fallo con GPU ({}), reintentando con CPU",
            tail(&stderr, 200)
        );
        progress(task, "Error con la GPU, reintentando con CPU...", 20.0);
        for leftover in upscaled {
            let _ = std::fs::remove_file(leftover);
        }
        return upscale_frames_batch(engine, input_dir, output_dir, &model, false, task);
    }
    progress(
        task,
        &format!("Error en el procesamiento con IA: {}", tail(&stderr, 200)),
        0.0,
    );
    Ok(None)
}

/// Run an ncnn-vulkan upscaler, reporting progress by counting output files.
fn run_upscaler(
    exe: &Path,
    args: &Args,
    total: usize,
    output_dir: &Path,
    use_gpu: bool,
    task: &Task,
) -> (bool, String) {
    let mode = if use_gpu { "GPU" } else { "CPU" };
    progress(task, &format!("Iniciando IA con {mode}..."), 20.0);
    let line: Vec<String> = std::iter::once(exe.display().to_string())
        .chain(
            args.as_slice()
                .iter()
                .map(|a| a.to_string_lossy().into_owned()),
        )
        .collect();
    log::info!("Ejecutando: {}", line.join(" "));
    let started = Instant::now();
    let stop = AtomicBool::new(false);
    // Generous timeout: 10 min base + 5 s per frame (CPU mode is slow).
    let timeout = 600u64.max(300 + 5 * total as u64);
    let out = std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut last = usize::MAX;
            let mut waited = Duration::ZERO;
            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(100));
                waited += Duration::from_millis(100);
                if waited < Duration::from_secs(2) {
                    continue;
                }
                waited = Duration::ZERO;
                let done = list_pngs(output_dir).len();
                if done != last {
                    last = done;
                    let rate = done as f64 / started.elapsed().as_secs_f64().max(0.001);
                    let eta = if rate > 0.01 {
                        ((total - done.min(total)) as f64 / rate) as u64
                    } else {
                        0
                    };
                    progress(
                        task,
                        &format!("IA: {done}/{total} frames ({rate:.2} f/s, ETA {eta}s)"),
                        20.0 + (done as f64 / total.max(1) as f64 * 60.0).floor(),
                    );
                }
            }
        });
        let out = tool::run(
            exe,
            args,
            Duration::from_secs(timeout),
            exe.parent(),
            Some(task),
        );
        stop.store(true, Ordering::SeqCst);
        out
    });
    (out.ok(), out.stderr)
}

/// Upscale a GIF, video or image with the given model; return the new file.
///
/// Animated results keep the source timing and are limited to the Steam
/// profile width (they are an intermediate step before fragmenting).
/// Progress is reported inside `low..high`.
pub fn ai_upscale(
    engine: &Engine,
    source: &Path,
    model_id: &str,
    use_gpu: bool,
    low: f64,
    high: f64,
    task: &Task,
) -> Result<PathBuf> {
    let work = engine.paths().make_temp_dir("wkart_ai_")?;
    let frames_in = work.path().join("in");
    let frames_out = work.path().join("out");
    std::fs::create_dir_all(&frames_in)?;
    let is_static = is_image(source);
    let fps = if is_static {
        crate::gif::open_image(source)?
            .to_rgb8()
            .save(frames_in.join("frame_000001.png"))?;
        1.0
    } else {
        task.progress(low, "Extrayendo frames...");
        let max_fps = if is_video(source) { 24.0 } else { 50.0 };
        let Some((frames, fps)) = extract_gif_frames(
            engine,
            source,
            &frames_in,
            max_fps,
            Some(engine.steam_width()),
            task,
        )?
        else {
            return Err(Error::msg("No se pudieron extraer los frames"));
        };
        log::info!("Frames extraidos: {} a {fps:.2} fps", frames.len());
        fps
    };
    task.check()?;
    // Map the upscaler's 0..100 onto low..high; a 0 percent only updates the text.
    let ai_task = {
        let parent = task.clone();
        let span = high - low;
        Task::new(move |p, m| {
            parent.progress(
                if p > 0.0 {
                    low + span * p / 100.0
                } else {
                    -1.0
                },
                m,
            )
        })
        .with_cancel_of(task)
    };
    let Some(upscaled) =
        upscale_frames_batch(engine, &frames_in, &frames_out, model_id, use_gpu, &ai_task)?
    else {
        return Err(Error::msg(
            "El procesamiento con IA ha fallado. Prueba con otro modelo o desactiva la GPU.",
        ));
    };
    task.check()?;
    let out_dir = workspace::workspace_dir(source, "ai")?;
    if is_static {
        let output = out_dir.join(format!("{}_AI.png", stem_of(source)));
        std::fs::copy(&upscaled[0], &output)?;
        Ok(output)
    } else {
        let output = out_dir.join(format!("{}_AI.gif", stem_of(source)));
        task.progress(high, "Creando GIF...");
        create_optimized_gif(engine, &upscaled, &output, fps, None, task).map_err(|e| match e {
            Error::Cancelled => e,
            _ => Error::msg("No se pudo crear el GIF"),
        })?;
        Ok(output)
    }
}
