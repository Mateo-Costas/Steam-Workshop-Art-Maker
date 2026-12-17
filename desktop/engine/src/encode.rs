//! Video -> GIF, frames -> GIF and gifsicle (`processing/gif_encode.py`).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::gif::{format_fps, py_round, MAX_GIF_FPS};
use crate::tool::{self, tail300, Args};
use crate::{file_size, mb, net, Engine, Error, Result, Task};

/// Two-pass palette: one palette for the whole clip, then dithering with it.
/// sierra2_4a is the best-looking error diffusion for gradients in animation.
pub const PALETTE_FILTER: &str =
    "split[a][b];[a]palettegen=max_colors=256:stats_mode=full[p];[b][p]paletteuse=dither=sierra2_4a";

/// gifsicle builds and their SHA-256, newest first.
pub(crate) const GIFSICLE_DOWNLOADS: &[(&str, &str)] = &[
    (
        "https://eternallybored.org/misc/gifsicle/releases/gifsicle-1.95-win64.zip",
        "7e47dd0bfd5ee47f911464c57faeed89a8709a7625dd1c449b16579889539ee8",
    ),
    (
        "https://eternallybored.org/misc/gifsicle/releases/gifsicle-1.94-win64.zip",
        "b3e3a9e0c8ade061b5b2ef13cad3d4ad57466400552a78ed285ed0c3f97a5141",
    ),
];

/// ffmpeg scale expression that never distorts the image.
///
/// `size` -> cover (fill) and centre-crop to exactly WxH.
/// `max_width` -> keep the aspect ratio, shrink to that width if wider.
pub fn scale_filter(size: Option<(u32, u32)>, max_width: Option<u32>) -> String {
    if let Some((w, h)) = size {
        return format!(
            "scale={w}:{h}:force_original_aspect_ratio=increase:flags=lanczos,crop={w}:{h}"
        );
    }
    if let Some(w) = max_width {
        return format!("scale='min(iw,{w})':-2:flags=lanczos");
    }
    String::new()
}

/// Options of [`convert_video_to_gif`].
#[derive(Debug, Clone, Default)]
pub struct VideoToGif {
    pub fps: f64,
    pub start_s: Option<f64>,
    pub end_s: Option<f64>,
    pub size: Option<(u32, u32)>,
    pub max_width: Option<u32>,
}

/// Convert any ffmpeg-readable video (or image) to an animated GIF.
///
/// The frame rate is capped at 50 (the GIF maximum). Without `size` the
/// aspect ratio is kept and the width limited to `max_width` (default: the
/// Steam profile width).
pub fn convert_video_to_gif(
    engine: &Engine,
    video: &Path,
    output: &Path,
    opts: &VideoToGif,
    task: &Task,
) -> Result<PathBuf> {
    let ffmpeg = engine.ffmpeg().ok_or_else(|| {
        log::error!("FFmpeg no disponible para convertir video");
        Error::msg("FFmpeg no esta disponible")
    })?;
    let fps = opts.fps.min(MAX_GIF_FPS);
    let max_width = if opts.size.is_none() && opts.max_width.is_none() {
        Some(engine.steam_width())
    } else {
        opts.max_width
    };
    let mut args = Args::new().arg("-hide_banner").arg("-y");
    let start = opts.start_s.filter(|s| *s > 0.0);
    if let Some(start) = start {
        args = args.arg("-ss").arg(format!("{start:.3}")); // input seek: fast and frame-accurate
    }
    args = args.arg("-i").arg(video);
    if let Some(end) = opts.end_s.filter(|e| *e > 0.0) {
        args = args
            .arg("-t")
            .arg(format!("{:.3}", (end - start.unwrap_or(0.0)).max(0.05)));
    }
    let vf = format!(
        "fps={},{},{PALETTE_FILTER}",
        format_fps(fps),
        scale_filter(opts.size, max_width)
    );
    args = args.arg("-vf").arg(vf).arg("-loop").arg("0").arg(output);
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    log::info!(
        "Convirtiendo {} -> {} ({} fps)",
        crate::workspace::name_of(video),
        crate::workspace::name_of(output),
        format_fps(fps)
    );
    let out = tool::run(&ffmpeg, &args, Duration::from_secs(900), None, Some(task));
    discard_if_cancelled(&out, output);
    task.check()?;
    if !out.ok() || !output.exists() {
        log::error!("Error convirtiendo video: {}", tail300(&out.stderr));
        return Err(Error::msg(format!(
            "Error convirtiendo video: {}",
            tail300(&out.stderr)
        )));
    }
    // Intermediate file: the trailer is only patched on final fragments.
    log::info!("Video convertido: {:.2} MB", mb(file_size(output)));
    Ok(output.to_path_buf())
}

/// Escape a path for an ffconcat `file '...'` line.
fn concat_path(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    absolute
        .display()
        .to_string()
        .replace('\\', "/")
        .replace('\'', "'\\''")
}

/// The ffconcat list and the `-final_delay` for a sequence of frames.
pub fn concat_script(frames: &[PathBuf], durations_ms: &[f64]) -> (String, Vec<String>, u32) {
    let mut text = String::from("ffconcat version 1.0\n");
    for (path, ms) in frames.iter().zip(durations_ms) {
        text.push_str(&format!(
            "file '{}'\noption framerate 100\nduration {:.4}\n",
            concat_path(path),
            ms.max(1.0) / 1000.0
        ));
    }
    let total: f64 = durations_ms.iter().sum();
    let real_fps = 1000.0 * durations_ms.len() as f64 / total.max(1.0);
    let mut filters = Vec::new();
    let final_delay_cs = if real_fps > MAX_GIF_FPS {
        filters.push(format!("fps={}", format_fps(MAX_GIF_FPS)));
        2
    } else {
        let last = durations_ms.last().copied().unwrap_or(100.0);
        (py_round(last / 10.0, 0) as i64).max(2) as u32
    };
    (text, filters, final_delay_cs)
}

/// Delete the half-written GIF of an encode that Cancel stopped.
fn discard_if_cancelled(out: &tool::ToolOutput, output: &Path) {
    if out.cancelled {
        let _ = std::fs::remove_file(output);
    }
}

/// Encode image files (any names, same size) into one GIF with ffmpeg.
///
/// Give either a constant `fps` or one duration per frame. Frame rates above
/// 50 fps are resampled down so the animation keeps its real speed.
pub fn encode_frames_to_gif(
    engine: &Engine,
    frames: &[PathBuf],
    output: &Path,
    fps: Option<f64>,
    durations_ms: Option<&[f64]>,
    max_width: Option<u32>,
    task: &Task,
) -> Result<()> {
    let ffmpeg = engine.require_ffmpeg()?;
    if frames.is_empty() {
        return Err(Error::msg("No hay frames validos para crear el GIF"));
    }
    let durations: Vec<f64> = match durations_ms {
        Some(d) => d.to_vec(),
        None => {
            let fps = fps.unwrap_or(24.0).min(1000.0);
            vec![1000.0 / fps; frames.len()]
        }
    };
    let (script, mut filters, final_delay) = concat_script(frames, &durations);
    let temp = engine.paths().temp_dir.clone();
    std::fs::create_dir_all(&temp)?;
    let mut list = tempfile::Builder::new()
        .prefix("wkart_")
        .suffix(".ffconcat")
        .tempfile_in(&temp)?;
    list.write_all(script.as_bytes())?;
    list.flush()?;
    filters.push(scale_filter(None, max_width));
    filters.push(PALETTE_FILTER.to_string());
    let vf: Vec<String> = filters.into_iter().filter(|f| !f.is_empty()).collect();
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let args = Args::new()
        .args(["-hide_banner", "-y", "-f", "concat", "-safe", "0", "-i"])
        .arg(list.path())
        .arg("-vf")
        .arg(vf.join(","))
        .args(["-fps_mode", "vfr", "-final_delay"])
        .arg(final_delay.to_string())
        .args(["-loop", "0"])
        .arg(output);
    let out = tool::run(&ffmpeg, &args, Duration::from_secs(900), None, Some(task));
    discard_if_cancelled(&out, output);
    task.check()?;
    if !out.ok() || !output.exists() {
        log::error!("Error creando GIF: {}", tail300(&out.stderr));
        return Err(Error::msg(format!(
            "Error creando GIF: {}",
            tail300(&out.stderr)
        )));
    }
    Ok(())
}

/// Assemble processed frames (AI upscale, RIFE) into an intermediate GIF.
///
/// The aspect ratio is kept; the width is limited to the Steam profile width
/// (unless `max_width` says otherwise), then gifsicle squeezes it if it can.
pub fn create_optimized_gif(
    engine: &Engine,
    frames: &[PathBuf],
    output: &Path,
    fps: f64,
    max_width: Option<u32>,
    task: &Task,
) -> Result<()> {
    let valid: Vec<PathBuf> = frames.iter().filter(|p| p.exists()).cloned().collect();
    if valid.is_empty() {
        log::error!("No hay frames validos para crear el GIF");
        return Err(Error::msg("No hay frames validos para crear el GIF"));
    }
    let max_width = max_width.unwrap_or_else(|| engine.steam_width());
    encode_frames_to_gif(
        engine,
        &valid,
        output,
        Some(fps),
        None,
        Some(max_width),
        task,
    )?;
    try_gifsicle_optimize(engine, output, task);
    log::info!(
        "GIF creado: {} ({:.2} MB)",
        crate::workspace::name_of(output),
        mb(file_size(output))
    );
    Ok(())
}

/// gifsicle.exe, downloaded into SteamWorkshopAppData/ the first time (once per session).
fn gifsicle(engine: &Engine) -> Option<PathBuf> {
    if let Some(found) = engine.paths().find_tool("gifsicle") {
        return Some(found);
    }
    if engine.gifsicle_unavailable() || !cfg!(windows) {
        return None;
    }
    let dest = engine.paths().data_dir.join("gifsicle.exe");
    let work = engine.paths().make_temp_dir("wkart_gifsicle_").ok()?;
    for (url, sha256) in GIFSICLE_DOWNLOADS {
        let result = (|| -> Result<()> {
            let archive = net::download_file(
                url,
                &work.path().join("gifsicle.zip"),
                "gifsicle",
                &Task::default(),
                Duration::from_secs(30),
                Some(sha256),
            )?;
            crate::setup::extract_member(&archive, "gifsicle.exe", &dest)?;
            Ok(())
        })();
        match result {
            Ok(()) if dest.exists() => {
                log::info!("gifsicle descargado: {}", dest.display());
                return Some(dest);
            }
            Ok(()) => {}
            Err(e) => log::warn!("No se pudo descargar gifsicle ({url}): {e}"),
        }
    }
    engine.mark_gifsicle_unavailable();
    None
}

/// Run gifsicle --optimize=3 in place; keep the result only if smaller.
pub fn try_gifsicle_optimize(engine: &Engine, gif_path: &Path, task: &Task) {
    let Some(exe) = gifsicle(engine) else { return };
    let out = gif_path.with_file_name(format!("{}_gs.gif", crate::workspace::stem_of(gif_path)));
    let result = tool::run(
        &exe,
        &Args::new()
            .arg("--optimize=3")
            .arg("-o")
            .arg(&out)
            .arg(gif_path),
        Duration::from_secs(180),
        None,
        Some(task),
    );
    if result.ok() && out.exists() && file_size(&out) < file_size(gif_path) {
        let before = file_size(gif_path);
        if std::fs::rename(&out, gif_path).is_ok() {
            log::info!(
                "gifsicle: {:.2} -> {:.2} MB",
                mb(before),
                mb(file_size(gif_path))
            );
        }
    }
    let _ = std::fs::remove_file(&out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// An engine on the test home (WKART_HOME, the app folder or PATH) with a
    /// scratch configuration; `None` when ffmpeg cannot be found.
    fn tool_engine(dir: &Path) -> Option<Engine> {
        crate::paths::get().find_tool("ffmpeg")?;
        let config = crate::Config::load(&dir.join("config.json"));
        Some(Engine::new(Arc::new(config)))
    }

    /// A task that is already cancelled: ffmpeg is killed as soon as it starts.
    fn cancelled_task() -> Task {
        let task = Task::default();
        task.cancel();
        task
    }

    /// Runs when ffmpeg can be found.
    #[test]
    fn a_cancelled_video_conversion_leaves_no_partial_gif() {
        let dir = tempfile::tempdir().unwrap();
        let Some(engine) = tool_engine(dir.path()) else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let output = dir.path().join("out.gif");
        std::fs::write(&output, b"GIF89a half-written").unwrap();
        let opts = VideoToGif {
            fps: 10.0,
            ..Default::default()
        };
        let result = convert_video_to_gif(
            &engine,
            &dir.path().join("clip.mp4"),
            &output,
            &opts,
            &cancelled_task(),
        );
        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        assert!(!output.exists());
    }

    /// Runs when ffmpeg can be found.
    #[test]
    fn a_cancelled_frame_encode_leaves_no_partial_gif() {
        let dir = tempfile::tempdir().unwrap();
        let Some(engine) = tool_engine(dir.path()) else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let output = dir.path().join("out.gif");
        std::fs::write(&output, b"GIF89a half-written").unwrap();
        let frames = vec![dir.path().join("frame_000001.png")];
        let result = encode_frames_to_gif(
            &engine,
            &frames,
            &output,
            Some(10.0),
            None,
            None,
            &cancelled_task(),
        );
        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        assert!(!output.exists());
    }

    #[test]
    fn scale_filters() {
        assert_eq!(
            scale_filter(Some((638, 354)), None),
            "scale=638:354:force_original_aspect_ratio=increase:flags=lanczos,crop=638:354"
        );
        assert_eq!(
            scale_filter(None, Some(638)),
            "scale='min(iw,638)':-2:flags=lanczos"
        );
        assert_eq!(scale_filter(None, None), "");
    }

    #[test]
    fn concat_script_resamples_above_50_fps() {
        let frames: Vec<PathBuf> = (0..4)
            .map(|i| PathBuf::from(format!("C:/f/it's_{i}.png")))
            .collect();
        let (text, filters, final_delay) = concat_script(&frames, &[10.0; 4]);
        assert!(text.starts_with("ffconcat version 1.0\nfile 'C:/f/it'\\''s_0.png'\noption framerate 100\nduration 0.0100\n"));
        assert_eq!(filters, ["fps=50"]);
        assert_eq!(final_delay, 2);
        let (_, filters, final_delay) = concat_script(&frames, &[40.0, 40.0, 40.0, 125.0]);
        assert!(filters.is_empty());
        assert_eq!(final_delay, 12); // round(12.5) == 12 in Python
    }
}
