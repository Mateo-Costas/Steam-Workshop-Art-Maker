//! Cutting a GIF, video or image into the parts of a showcase preset
//! (`processing/splitting.py`).
//!
//! All parts of one run share the same fps and quality, chosen as the best
//! that keeps *every* part under the size limit, so the columns stay in sync
//! on the Steam profile. gifski is tried first (binary search on quality per
//! fps tier), then an ffmpeg palette ladder as fallback.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::gif::{self, format_fps};
use crate::presets::{self, Preset};
use crate::tool::{self, tail300, Args};
use crate::workspace::{self, name_of, stem_of};
use crate::{media, Engine, Error, Result, Task, FRAGMENT_MAX_BYTES};

/// Frame rates tried, in order, below the source rate.
const FPS_TIERS: &[f64] = &[24.0, 20.0, 15.0, 12.0, 10.0, 8.0, 6.0, 4.0, 3.0];
/// (palette colours, fps cap) steps of the ffmpeg fallback.
const FFMPEG_LADDER: &[(u32, Option<f64>)] = &[
    (256, None),
    (256, Some(24.0)),
    (192, Some(24.0)),
    (160, Some(20.0)),
    (128, Some(20.0)),
    (96, Some(15.0)),
    (64, Some(12.0)),
    (64, Some(8.0)),
    (48, Some(8.0)),
    (32, Some(6.0)),
    (24, Some(5.0)),
    (16, Some(4.0)),
    (16, Some(3.0)),
];
/// Videos are fragmented at most at this rate (GIF size grows with every frame).
const VIDEO_FPS_CAP: f64 = 30.0;

/// One output GIF of a shared encode: source + filters -> output.
#[derive(Debug, Clone)]
pub struct EncodeJob {
    pub source: PathBuf,
    pub filters: String,
    pub output: PathBuf,
}

/// Result of a shared encode, written into manifest.json.
#[derive(Debug, Clone, PartialEq)]
pub enum Encoded {
    Gifski { fps: String, quality: u32 },
    Ffmpeg { fps: String, colors: u32 },
}

impl Encoded {
    pub fn to_json(&self) -> Map<String, Value> {
        let value = match self {
            Encoded::Gifski { fps, quality } => {
                json!({"engine": "gifski", "fps": fps, "quality": quality})
            }
            Encoded::Ffmpeg { fps, colors } => {
                json!({"engine": "ffmpeg", "fps": fps, "colors": colors})
            }
        };
        value.as_object().cloned().unwrap_or_default()
    }
}

/// The repr of the Python result dict, as splitting.py logs it.
impl std::fmt::Display for Encoded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Encoded::Gifski { fps, quality } => {
                write!(
                    f,
                    "{{'engine': 'gifski', 'fps': '{fps}', 'quality': {quality}}}"
                )
            }
            Encoded::Ffmpeg { fps, colors } => {
                write!(
                    f,
                    "{{'engine': 'ffmpeg', 'fps': '{fps}', 'colors': {colors}}}"
                )
            }
        }
    }
}

/// Cut `source` into the parts of `preset` and write them (plus manifest.json)
/// to `<stem>_workshop/fragmentos/`, emptied first. Returns the part paths.
pub fn fragment_media(
    engine: &Engine,
    source: &Path,
    preset_key: &str,
    task: &Task,
) -> Result<Vec<PathBuf>> {
    let preset = presets::preset_config(preset_key, &engine.config)?;
    let ffmpeg = engine.require_ffmpeg()?;
    let out_dir = workspace::workspace_dir(source, "fragmentos")?;
    workspace::archive_before_overwrite(&out_dir, &[], Some(source));
    log::info!(
        "Fragmentando {} con el preset {preset_key}",
        name_of(source)
    );
    if media::is_image(source) {
        return split_static(&ffmpeg, source, &preset, &out_dir, task);
    }
    let (width, height, fps) = source_geometry(&ffmpeg, source)
        .map_err(|e| Error::msg(format!("No se pudo leer {}: {e}", name_of(source))))?;
    let (canvas_h, canvas) = presets::canvas_filter(&preset, width, height);
    let stem = stem_of(source);
    let jobs: Vec<EncodeJob> = preset
        .parts
        .iter()
        .map(|part| EncodeJob {
            source: source.to_path_buf(),
            filters: format!("{canvas},crop={}:{canvas_h}:{}:0", part.width, part.left),
            output: out_dir.join(format!("{stem}_{}.gif", part.name)),
        })
        .collect();
    let mut last_error = String::new();
    let result = encode_shared(engine, &jobs, fps, FRAGMENT_MAX_BYTES, task, &mut last_error)?.ok_or_else(|| {
        if last_error.is_empty() {
            Error::msg("No se pudo generar ningun fragmento por debajo de 5 MB. Recorta la duracion del clip.")
        } else {
            Error::msg(last_error.clone())
        }
    })?;
    for job in &jobs {
        gif::patch_trailer(&job.output);
    }
    let mut params = Map::new();
    params.insert("preset".into(), json!(preset_key));
    params.insert("total_w".into(), json!(preset.total_w));
    params.insert("height".into(), json!(canvas_h));
    params.extend(result.to_json());
    let outputs: Vec<PathBuf> = jobs.iter().map(|j| j.output.clone()).collect();
    workspace::write_manifest(
        &out_dir,
        &format!("showcase_{preset_key}"),
        Value::Object(params),
        &outputs,
        Some(source),
    );
    log::info!(
        "Preset {preset_key} completado: {} parte(s) [{}]",
        jobs.len(),
        result
    );
    Ok(outputs)
}

/// (width, height, fps to encode at) of an animated source.
fn source_geometry(ffmpeg: &Path, source: &Path) -> Result<(u32, u32, f64)> {
    if media::is_video(source) {
        let info = media::probe_video(ffmpeg, source)?;
        let fps = if info.fps > 0.0 { info.fps } else { 24.0 };
        return Ok((info.width, info.height, fps.min(VIDEO_FPS_CAP)));
    }
    let timing = gif::read_timing(source).map_err(Error::msg)?;
    Ok((timing.width, timing.height, gif::playback_fps(source)))
}

/// Encode all jobs with one shared fps/quality so every output fits `max_bytes`.
///
/// `Ok(None)` when nothing fits or a tool failed; the tool failure, if any, is
/// left in `last_error` (a failed gifski frame extraction still falls back to
/// FFmpeg, exactly like the Python version).
pub fn encode_shared(
    engine: &Engine,
    jobs: &[EncodeJob],
    source_fps: f64,
    max_bytes: u64,
    task: &Task,
    last_error: &mut String,
) -> Result<Option<Encoded>> {
    let ffmpeg = engine.require_ffmpeg()?;
    let mut tiers = vec![source_fps];
    tiers.extend(FPS_TIERS.iter().copied().filter(|t| *t < source_fps - 0.5));
    if let Some(gifski) = engine.gifski() {
        if let Some(result) = encode_shared_gifski(
            engine, &ffmpeg, &gifski, jobs, &tiers, max_bytes, task, last_error,
        )? {
            return Ok(Some(result));
        }
        log::warn!("gifski no consiguio un resultado valido, usando FFmpeg");
    }
    encode_shared_ffmpeg(&ffmpeg, jobs, source_fps, max_bytes, task, last_error)
}

#[allow(clippy::too_many_arguments)]
fn encode_shared_gifski(
    engine: &Engine,
    ffmpeg: &Path,
    gifski: &Path,
    jobs: &[EncodeJob],
    tiers: &[f64],
    max_bytes: u64,
    task: &Task,
    last_error: &mut String,
) -> Result<Option<Encoded>> {
    let work = engine.paths().make_temp_dir("wkart_frag_")?;
    for &fps in tiers {
        let fps_arg = format_fps(fps);
        let mut frame_dirs = Vec::new();
        for (index, job) in jobs.iter().enumerate() {
            task.check()?;
            let folder = work.path().join(format!("fps{fps_arg}_{index}"));
            std::fs::create_dir_all(&folder)?;
            let filters: Vec<String> = [format!("fps={fps_arg}"), job.filters.clone()]
                .into_iter()
                .filter(|f| !f.is_empty())
                .collect();
            let out = tool::run(
                ffmpeg,
                &Args::new()
                    .args(["-hide_banner", "-y", "-i"])
                    .arg(&job.source)
                    .arg("-vf")
                    .arg(filters.join(","))
                    .arg(folder.join("frame%06d.png")),
                Duration::from_secs(900),
                None,
                Some(task),
            );
            task.check()?;
            if !out.ok() || !has_frames(&folder) {
                *last_error = format!(
                    "FFmpeg no pudo extraer los frames: {}",
                    tail300(&out.stderr)
                );
                return Ok(None);
            }
            frame_dirs.push(folder);
        }
        let mut best_quality = None;
        let (mut low, mut high) = (10u32, 95u32);
        while low <= high {
            let quality = (low + high) / 2;
            task.report(&format!("gifski: {fps_arg} fps, calidad {quality}"));
            if gifski_all_fit(
                gifski,
                jobs,
                &frame_dirs,
                &fps_arg,
                quality,
                max_bytes,
                task,
            )? {
                best_quality = Some(quality);
                for job in jobs {
                    std::fs::copy(
                        &job.output,
                        work.path().join(format!("best_{}", name_of(&job.output))),
                    )?;
                }
                low = quality + 1;
            } else {
                high = quality - 1;
            }
        }
        for folder in &frame_dirs {
            let _ = std::fs::remove_dir_all(folder);
        }
        if let Some(quality) = best_quality {
            for job in jobs {
                std::fs::copy(
                    work.path().join(format!("best_{}", name_of(&job.output))),
                    &job.output,
                )?;
            }
            return Ok(Some(Encoded::Gifski {
                fps: fps_arg,
                quality,
            }));
        }
        log::info!(
            "gifski: a {fps_arg} fps no cabe en {:.2} MB, bajando fps",
            max_bytes as f64 / 1_048_576.0
        );
    }
    Ok(None)
}

fn has_frames(folder: &Path) -> bool {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| name_of(&e.path()).starts_with("frame") && name_of(&e.path()).ends_with(".png"))
}

fn gifski_all_fit(
    gifski: &Path,
    jobs: &[EncodeJob],
    frame_dirs: &[PathBuf],
    fps_arg: &str,
    quality: u32,
    max_bytes: u64,
    task: &Task,
) -> Result<bool> {
    for (job, folder) in jobs.iter().zip(frame_dirs) {
        task.check()?;
        let out = tool::run(
            gifski,
            &Args::new()
                .arg("--fps")
                .arg(fps_arg)
                .arg("--quality")
                .arg(quality.to_string())
                .args(["--repeat", "0", "-o"])
                .arg(&job.output)
                .arg(folder.join("frame*.png")),
            Duration::from_secs(900),
            None,
            Some(task),
        );
        task.check()?;
        if !out.ok() || !job.output.exists() {
            log::warn!(
                "gifski fallo ({}): {}",
                name_of(&job.output),
                tail300(&out.stderr)
            );
            return Ok(false);
        }
        if crate::file_size(&job.output) > max_bytes {
            return Ok(false);
        }
    }
    Ok(true)
}

fn encode_shared_ffmpeg(
    ffmpeg: &Path,
    jobs: &[EncodeJob],
    source_fps: f64,
    max_bytes: u64,
    task: &Task,
    last_error: &mut String,
) -> Result<Option<Encoded>> {
    let ladder = FFMPEG_LADDER
        .iter()
        .filter(|(_, cap)| cap.map(|c| c < source_fps - 0.5).unwrap_or(true));
    for &(colors, cap) in ladder {
        let fps_arg = format_fps(cap.unwrap_or(source_fps));
        task.report(&format!("FFmpeg: {fps_arg} fps, {colors} colores"));
        let mut fits = true;
        for job in jobs {
            task.check()?;
            let parts: Vec<String> = [format!("[0:v]fps={fps_arg}"), job.filters.clone()]
                .into_iter()
                .filter(|f| !f.is_empty())
                .collect();
            let graph = format!(
                "{},split[a][b];[a]palettegen=max_colors={colors}:stats_mode=full:reserve_transparent=1[p];[b][p]paletteuse=dither=sierra2_4a:diff_mode=rectangle",
                parts.join(",")
            );
            let out = tool::run(
                ffmpeg,
                &Args::new()
                    .args(["-hide_banner", "-y", "-i"])
                    .arg(&job.source)
                    .arg("-filter_complex")
                    .arg(graph)
                    .args(["-loop", "0"])
                    .arg(&job.output),
                Duration::from_secs(900),
                None,
                Some(task),
            );
            task.check()?;
            if !out.ok() || !job.output.exists() {
                *last_error = format!("FFmpeg fallo: {}", tail300(&out.stderr));
                return Ok(None);
            }
            if crate::file_size(&job.output) > max_bytes {
                fits = false;
                break;
            }
        }
        if fits {
            return Ok(Some(Encoded::Ffmpeg {
                fps: fps_arg,
                colors,
            }));
        }
    }
    Ok(None)
}

/// Still images are cut into high-quality JPEGs.
fn split_static(
    ffmpeg: &Path,
    image: &Path,
    preset: &Preset,
    out_dir: &Path,
    task: &Task,
) -> Result<Vec<PathBuf>> {
    let (width, height) = image::image_dimensions(image)
        .map_err(|e| Error::msg(format!("No se pudo abrir la imagen: {e}")))?;
    let (canvas_h, canvas) = presets::canvas_filter(preset, width, height);
    let stem = stem_of(image);
    let mut created = Vec::new();
    for part in &preset.parts {
        task.check()?;
        let out_path = out_dir.join(format!("{stem}_{}.jpg", part.name));
        let out = tool::run(
            ffmpeg,
            &Args::new()
                .args(["-hide_banner", "-y", "-i"])
                .arg(image)
                .arg("-vf")
                .arg(format!(
                    "{canvas},crop={}:{canvas_h}:{}:0",
                    part.width, part.left
                ))
                .args(["-q:v", "2"])
                .arg(&out_path),
            Duration::from_secs(120),
            None,
            Some(task),
        );
        task.check()?;
        if !out.ok() || !out_path.exists() {
            return Err(Error::msg(format!(
                "FFmpeg fallo en {}: {}",
                part.name,
                tail300(&out.stderr)
            )));
        }
        created.push(out_path);
    }
    workspace::write_manifest(
        out_dir,
        &format!("showcase_{}", preset.key),
        json!({"preset": preset.key, "total_w": preset.total_w, "height": canvas_h, "engine": "jpeg"}),
        &created,
        Some(image),
    );
    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::Encoded;

    #[test]
    fn encoded_logs_like_the_python_dict() {
        let gifski = Encoded::Gifski {
            fps: "24".into(),
            quality: 95,
        };
        assert_eq!(
            gifski.to_string(),
            "{'engine': 'gifski', 'fps': '24', 'quality': 95}"
        );
        let ffmpeg = Encoded::Ffmpeg {
            fps: "12.5".into(),
            colors: 128,
        };
        assert_eq!(
            ffmpeg.to_string(),
            "{'engine': 'ffmpeg', 'fps': '12.5', 'colors': 128}"
        );
    }
}
