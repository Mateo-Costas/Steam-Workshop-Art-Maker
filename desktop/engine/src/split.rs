//! Cutting a GIF, video or image into the parts of a showcase preset
//! (`processing/splitting.py`).
//!
//! The source is decoded once for all its parts (one FFmpeg run with a split
//! graph). All parts of one run share the same fps and quality, chosen as the
//! best that keeps *every* part under the size limit, so the columns stay in
//! sync on the Steam profile: gifski with a search on quality per fps tier,
//! or an ffmpeg palette ladder when gifski is missing or fails. Both try the
//! best setting with every part first (one pass when it fits), then search
//! with the heaviest part alone and encode the others only at its answer
//! (see `shared_search`).

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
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
/// gifski quality range searched for the best value that fits.
const GIFSKI_QUALITY: (u32, u32) = (10, 95);
/// Videos are fragmented at most at this rate (GIF size grows with every frame).
const VIDEO_FPS_CAP: f64 = 30.0;

/// One output GIF of a shared encode: source + filters -> output.
///
/// `canvas` is applied once per source and shared by its jobs (the scale to
/// the preset canvas); `filters` is the job's own part (its crop). `pixels`
/// (output area) lets the encoders check the biggest part first.
#[derive(Debug, Clone)]
pub struct EncodeJob {
    pub source: PathBuf,
    /// FFmpeg filters of this output, after fps and canvas ("" for none).
    pub filters: String,
    pub output: PathBuf,
    pub canvas: String,
    pub pixels: u64,
}

/// Why a shared search stopped without an answer.
enum Stop {
    /// The encoder itself failed (not a size problem): stop the search.
    EncoderFailed,
    Error(Error),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Stop::Error(error)
    }
}

impl From<std::io::Error> for Stop {
    fn from(error: std::io::Error) -> Self {
        Stop::Error(error.into())
    }
}

/// `filter_complex` that decodes a source once and feeds one output per branch.
///
/// Returns (graph, output labels): `[0:v]fps,canvas,split=N` then each
/// branch's own filters, so N parts cost one decode and one scale.
fn shared_graph(fps_arg: &str, canvas: &str, branches: &[&str]) -> (String, Vec<String>) {
    fn or_null(branch: &str) -> &str {
        if branch.is_empty() {
            "null"
        } else {
            branch
        }
    }
    let head = if canvas.is_empty() {
        format!("fps={fps_arg}")
    } else {
        format!("fps={fps_arg},{canvas}")
    };
    if let [branch] = branches {
        return (
            format!("[0:v]{head},{}[o0]", or_null(branch)),
            vec!["[o0]".to_string()],
        );
    }
    let count = branches.len();
    let labels: String = (0..count).map(|i| format!("[s{i}]")).collect();
    let mut graph = vec![format!("[0:v]{head},split={count}{labels}")];
    graph.extend(
        branches
            .iter()
            .enumerate()
            .map(|(i, branch)| format!("[s{i}]{}[o{i}]", or_null(branch))),
    );
    (
        graph.join(";"),
        (0..count).map(|i| format!("[o{i}]")).collect(),
    )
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
            filters: format!("crop={}:{canvas_h}:{}:0", part.width, part.left),
            output: out_dir.join(format!("{stem}_{}.gif", part.name)),
            canvas: canvas.clone(),
            pixels: u64::from(part.width) * u64::from(canvas_h),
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
/// FFmpeg, exactly like the Python version). A cancelled encode deletes every
/// output, so no half set is ever left behind (splitting.py does it in
/// `fragment_media`; the size optimiser writes to a scratch folder, so doing
/// it here changes nothing there).
pub fn encode_shared(
    engine: &Engine,
    jobs: &[EncodeJob],
    source_fps: f64,
    max_bytes: u64,
    task: &Task,
    last_error: &mut String,
) -> Result<Option<Encoded>> {
    let result = encode_with_fallback(engine, jobs, source_fps, max_bytes, task, last_error);
    if matches!(result, Err(Error::Cancelled)) {
        for job in jobs {
            let _ = std::fs::remove_file(&job.output);
        }
    }
    result
}

fn encode_with_fallback(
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
    encode_shared_ffmpeg(
        engine, &ffmpeg, jobs, source_fps, max_bytes, task, last_error,
    )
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
    // Candidate 0 is the best quality.
    let qualities: Vec<u32> = (GIFSKI_QUALITY.0..=GIFSKI_QUALITY.1).rev().collect();
    for &fps in tiers {
        let fps_arg = format_fps(fps);
        let Some(frame_dirs) =
            extract_job_frames(ffmpeg, jobs, &fps_arg, work.path(), task, last_error)?
        else {
            return Ok(None);
        };
        // The part with the heaviest frames gives the heaviest GIF: it goes first.
        let weight: Vec<u64> = frame_dirs
            .iter()
            .map(|folder| frame_files(folder).map(|f| crate::file_size(&f)).sum())
            .collect();
        let mut order: Vec<usize> = (0..jobs.len()).collect();
        order.sort_by_key(|&i| (Reverse(weight[i]), Reverse(jobs[i].pixels)));
        let mut reported = HashSet::new();
        let encode = |index: usize, candidate: usize| -> std::result::Result<u64, Stop> {
            let (quality, job) = (qualities[candidate], &jobs[index]);
            if reported.insert(quality) {
                task.report(&format!("gifski: {fps_arg} fps, calidad {quality}"));
            }
            task.check()?;
            let out = tool::run(
                gifski,
                &Args::new()
                    .arg("--fps")
                    .arg(&fps_arg)
                    .arg("--quality")
                    .arg(quality.to_string())
                    .args(["--repeat", "0", "-o"])
                    .arg(&job.output)
                    .arg(frame_dirs[index].join("frame*.png")),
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
                return Err(Stop::EncoderFailed);
            }
            Ok(crate::file_size(&job.output))
        };
        let kept = Kept {
            jobs,
            work: work.path(),
        };
        let searched = shared_search(
            qualities.len(),
            &order,
            max_bytes,
            encode,
            |i| kept.keep(i),
            |i| kept.restore(i),
        );
        for folder in &frame_dirs {
            let _ = std::fs::remove_dir_all(folder);
        }
        match searched {
            Ok(Some(best)) => {
                return Ok(Some(Encoded::Gifski {
                    fps: fps_arg,
                    quality: qualities[best],
                }))
            }
            Ok(None) => log::info!(
                "gifski: a {fps_arg} fps no cabe en {:.2} MB, bajando fps",
                max_bytes as f64 / 1_048_576.0
            ),
            Err(Stop::EncoderFailed) => return Ok(None),
            Err(Stop::Error(error)) => return Err(error),
        }
    }
    Ok(None)
}

/// PNG frames of every job, one FFmpeg run (one decode) per source.
///
/// `Ok(None)` when FFmpeg fails, with the reason in `last_error`.
fn extract_job_frames(
    ffmpeg: &Path,
    jobs: &[EncodeJob],
    fps_arg: &str,
    work: &Path,
    task: &Task,
    last_error: &mut String,
) -> Result<Option<Vec<PathBuf>>> {
    let mut folders = vec![PathBuf::new(); jobs.len()];
    // Jobs of the same source and canvas, in order of first appearance.
    let mut groups: Vec<((&Path, &str), Vec<usize>)> = Vec::new();
    for (index, job) in jobs.iter().enumerate() {
        let key = (job.source.as_path(), job.canvas.as_str());
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, indexes)) => indexes.push(index),
            None => groups.push((key, vec![index])),
        }
    }
    for ((source, canvas), indexes) in &groups {
        task.check()?;
        let branches: Vec<&str> = indexes.iter().map(|&i| jobs[i].filters.as_str()).collect();
        let (graph, labels) = shared_graph(fps_arg, canvas, &branches);
        let mut args = Args::new()
            .args(["-hide_banner", "-y", "-i"])
            .arg(source)
            .arg("-filter_complex")
            .arg(graph);
        for (label, &index) in labels.iter().zip(indexes) {
            let folder = work.join(format!("fps{fps_arg}_{index}"));
            std::fs::create_dir_all(&folder)?;
            args = args
                .arg("-map")
                .arg(label)
                .arg(folder.join("frame%06d.png"));
            folders[index] = folder;
        }
        let timeout = Duration::from_secs(600 + 300 * indexes.len() as u64);
        let out = tool::run(ffmpeg, &args, timeout, None, Some(task));
        task.check()?;
        if !out.ok()
            || !indexes
                .iter()
                .all(|&i| frame_files(&folders[i]).next().is_some())
        {
            *last_error = format!(
                "FFmpeg no pudo extraer los frames: {}",
                tail300(&out.stderr)
            );
            return Ok(None);
        }
    }
    Ok(Some(folders))
}

/// The `frame*.png` files FFmpeg wrote into `folder`.
fn frame_files(folder: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = name_of(path);
            name.starts_with("frame") && name.ends_with(".png")
        })
}

fn encode_shared_ffmpeg(
    engine: &Engine,
    ffmpeg: &Path,
    jobs: &[EncodeJob],
    source_fps: f64,
    max_bytes: u64,
    task: &Task,
    last_error: &mut String,
) -> Result<Option<Encoded>> {
    let ladder: Vec<(u32, Option<f64>)> = FFMPEG_LADDER
        .iter()
        .copied()
        .filter(|(_, cap)| cap.map(|c| c < source_fps - 0.5).unwrap_or(true))
        .collect();
    let step_fps = |step: usize| format_fps(ladder[step].1.unwrap_or(source_fps));
    let work = engine.paths().make_temp_dir("wkart_ffl_")?;
    let mut order: Vec<usize> = (0..jobs.len()).collect();
    order.sort_by_key(|&i| Reverse(jobs[i].pixels));
    let mut reported = HashSet::new();
    let encode = |index: usize, step: usize| -> std::result::Result<u64, Stop> {
        let (colors, job, fps_arg) = (ladder[step].0, &jobs[index], step_fps(step));
        if reported.insert(step) {
            task.report(&format!("FFmpeg: {fps_arg} fps, {colors} colores"));
        }
        task.check()?;
        let rate = format!("[0:v]fps={fps_arg}");
        let head: Vec<&str> = [rate.as_str(), job.canvas.as_str(), job.filters.as_str()]
            .into_iter()
            .filter(|f| !f.is_empty())
            .collect();
        let graph = format!(
            "{},split[a][b];[a]palettegen=max_colors={colors}:stats_mode=full:reserve_transparent=1[p];[b][p]paletteuse=dither=sierra2_4a:diff_mode=rectangle",
            head.join(",")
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
            return Err(Stop::EncoderFailed);
        }
        Ok(crate::file_size(&job.output))
    };
    let kept = Kept {
        jobs,
        work: work.path(),
    };
    match shared_search(
        ladder.len(),
        &order,
        max_bytes,
        encode,
        |i| kept.keep(i),
        |i| kept.restore(i),
    ) {
        Ok(best) => Ok(best.map(|step| Encoded::Ffmpeg {
            fps: step_fps(step),
            colors: ladder[step].0,
        })),
        Err(Stop::EncoderFailed) => Ok(None),
        Err(Stop::Error(error)) => Err(error),
    }
}

/// Still images are cut into high-quality JPEGs.
fn split_static(
    ffmpeg: &Path,
    image: &Path,
    preset: &Preset,
    out_dir: &Path,
    task: &Task,
) -> Result<Vec<PathBuf>> {
    // By content, like gif_utils.open_image: a JPEG named .png still opens and
    // a format the app does not read (TIFF...) is refused.
    let (width, height) = image::ImageReader::open(image)
        .and_then(|reader| reader.with_guessed_format())
        .map_err(image::ImageError::IoError)
        .and_then(|reader| reader.into_dimensions())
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

/// First (best) of `count` candidates at which every job fits `max_bytes`.
///
/// Candidates go from best to worst quality, so sizes shrink as the index
/// grows; `encode(job, candidate)` writes the job's output and returns its
/// size. `order` lists the jobs heaviest first.
///
/// The best candidate is tried with every job: a single pass when all fit.
/// Otherwise the job that did not fit (the "pilot") is searched on its own -
/// one encode per step instead of one per job, its smallest candidate first
/// so a set that cannot fit is rejected at once - and the other jobs are only
/// encoded at the pilot's answer. One of them not fitting there becomes the
/// next pilot, for the worse candidates only. `keep(job)` / `restore(job)`
/// save and bring back a job's output; every job's output is left at the
/// returned candidate.
fn shared_search<E>(
    count: usize,
    order: &[usize],
    max_bytes: u64,
    encode: impl FnMut(usize, usize) -> std::result::Result<u64, E>,
    keep: impl FnMut(usize) -> std::result::Result<(), E>,
    mut restore: impl FnMut(usize) -> std::result::Result<(), E>,
) -> std::result::Result<Option<usize>, E> {
    if count == 0 || order.is_empty() {
        return Ok(None);
    }
    let mut search = Search {
        count,
        max_bytes,
        encode,
        keep,
        at: HashMap::new(),
        kept: HashMap::new(),
    };
    let mut pilot = None;
    for &job in order {
        if !search.fits(job, 0)? {
            pilot = Some(job);
            break;
        }
    }
    let mut best = 0;
    while let Some(job) = pilot {
        let Some(found) = search.first_fit(job, best + 1)? else {
            return Ok(None);
        };
        best = found;
        pilot = None;
        for &job in order {
            if search.at.get(&job) == Some(&best) {
                continue;
            }
            if search.kept.get(&job) == Some(&best) {
                restore(job)?;
                search.at.insert(job, best);
            } else if !search.fits(job, best)? {
                pilot = Some(job);
                break;
            }
        }
    }
    Ok(Some(best))
}

/// State of one `shared_search`.
struct Search<Encode, Keep> {
    count: usize,
    max_bytes: u64,
    encode: Encode,
    keep: Keep,
    /// job -> candidate its output file holds now
    at: HashMap<usize, usize>,
    /// job -> candidate of its saved copy (always a fit)
    kept: HashMap<usize, usize>,
}

impl<Encode, Keep, E> Search<Encode, Keep>
where
    Encode: FnMut(usize, usize) -> std::result::Result<u64, E>,
    Keep: FnMut(usize) -> std::result::Result<(), E>,
{
    fn fits(&mut self, job: usize, candidate: usize) -> std::result::Result<bool, E> {
        let size = (self.encode)(job, candidate)?;
        self.at.insert(job, candidate);
        Ok(size <= self.max_bytes)
    }

    /// Best candidate from `low` on at which `job` fits, searched with that
    /// job alone (its smallest candidate first). `low` is at least 1, so
    /// neither `high` nor `mid` can go below zero.
    fn first_fit(&mut self, job: usize, mut low: usize) -> std::result::Result<Option<usize>, E> {
        let mut high = self.count - 1;
        if low > high || !self.fits(job, high)? {
            return Ok(None);
        }
        (self.keep)(job)?;
        let mut best = high;
        self.kept.insert(job, best);
        high -= 1;
        while low <= high {
            let mid = (low + high) / 2;
            if self.fits(job, mid)? {
                (self.keep)(job)?;
                best = mid;
                self.kept.insert(job, best);
                high = mid - 1;
            } else {
                low = mid + 1;
            }
        }
        Ok(Some(best))
    }
}

/// Saved copies of the job outputs: `shared_search`'s keep and restore.
struct Kept<'a> {
    jobs: &'a [EncodeJob],
    work: &'a Path,
}

impl Kept<'_> {
    fn copy(&self, index: usize) -> PathBuf {
        self.work.join(format!("keep_{index}.gif"))
    }

    fn keep(&self, index: usize) -> std::result::Result<(), Stop> {
        std::fs::copy(&self.jobs[index].output, self.copy(index))?;
        Ok(())
    }

    fn restore(&self, index: usize) -> std::result::Result<(), Stop> {
        std::fs::copy(self.copy(index), &self.jobs[index].output)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::convert::Infallible;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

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

    type SearchRun = (Option<usize>, HashMap<usize, usize>, Vec<(usize, usize)>);

    /// `shared_search` over synthetic jobs: `table[job][candidate]` = output size.
    ///
    /// Returns (best, candidate each job's "file" holds at the end, encode calls).
    fn run_search(table: &[Vec<u64>], max_bytes: u64) -> SearchRun {
        let files = RefCell::new(HashMap::new());
        let copies = RefCell::new(HashMap::new());
        let calls = RefCell::new(Vec::new());
        let mut order: Vec<usize> = (0..table.len()).collect();
        order.sort_by_key(|&job| Reverse(table[job][0])); // heaviest first
        let Ok(best) = shared_search::<Infallible>(
            table[0].len(),
            &order,
            max_bytes,
            |job, candidate| {
                calls.borrow_mut().push((job, candidate));
                files.borrow_mut().insert(job, candidate);
                Ok(table[job][candidate])
            },
            |job| {
                let candidate = files.borrow()[&job];
                copies.borrow_mut().insert(job, candidate);
                Ok(())
            },
            |job| {
                let candidate = copies.borrow()[&job];
                files.borrow_mut().insert(job, candidate);
                Ok(())
            },
        );
        (best, files.into_inner(), calls.into_inner())
    }

    /// Small deterministic generator (SplitMix64) for the random cases.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        /// Uniform in `low..=high`.
        fn between(&mut self, low: u64, high: u64) -> u64 {
            low + self.next() % (high - low + 1)
        }
    }

    #[test]
    fn shared_search_matches_brute_force() {
        let mut rng = Rng(1234);
        for _case in 0..400 {
            let jobs = rng.between(1, 6) as usize;
            let count = [1, 2, 5, 13, 86][rng.between(0, 4) as usize];
            let mut table = Vec::new();
            for _job in 0..jobs {
                let (mut size, mut sizes) = (rng.between(50, 400), Vec::new());
                for _candidate in 0..count {
                    // sizes never grow along the candidates
                    sizes.push(size);
                    size = size.saturating_sub(rng.between(0, 12)).max(1);
                }
                table.push(sizes);
            }
            let expected = (0..count).find(|&c| table.iter().all(|t| t[c] <= 100));
            let (best, files, calls) = run_search(&table, 100);
            assert_eq!(best, expected, "{table:?}");
            if let Some(best) = best {
                // every output left at the chosen candidate
                assert!((0..jobs).all(|job| files[&job] == best), "{table:?}");
            }
            let steps = (usize::BITS - count.leading_zeros()) as usize + 1; // one binary search per pilot
            assert!(
                calls.len() <= jobs + jobs * (steps + jobs),
                "too many encodes"
            );
        }
    }

    #[test]
    fn shared_search_costs() {
        // everything fits at the best quality: one pass
        let (best, _files, calls) = run_search(&vec![vec![90; 86]; 5], 100);
        assert_eq!((best, calls.len()), (Some(0), 5));
        // nothing fits: rejected at once
        let (best, _files, calls) = run_search(&vec![vec![500; 86]; 5], 100);
        assert_eq!((best, calls.len()), (None, 2));
        // the heaviest part decides: one encode per search step, the rest once at the end
        let mut table = vec![(0..86).map(|c| 200 - 2 * c).collect::<Vec<u64>>()];
        table.extend(vec![(0..86).map(|c| 90 - c / 2).collect::<Vec<u64>>(); 4]);
        let (best, files, calls) = run_search(&table, 100);
        assert_eq!(best, Some(50));
        assert!(calls.len() <= 1 + 8 + 4, "{} encodes", calls.len());
        assert!(files.values().all(|&candidate| candidate == 50));
    }

    #[test]
    fn one_decode_feeds_every_part() {
        let (graph, labels) = shared_graph(
            "25",
            "scale=638:354",
            &["crop=127:354:0:0", "crop=127:354:127:0"],
        );
        assert_eq!(
            graph,
            "[0:v]fps=25,scale=638:354,split=2[s0][s1];\
             [s0]crop=127:354:0:0[o0];[s1]crop=127:354:127:0[o1]"
        );
        assert_eq!(labels, ["[o0]", "[o1]"]);
        assert_eq!(
            shared_graph("10", "", &[""]),
            ("[0:v]fps=10,null[o0]".to_string(), vec!["[o0]".to_string()])
        );
    }

    /// An engine on the test home (WKART_HOME, the app folder or PATH) with a
    /// scratch configuration; `None` when ffmpeg cannot be found.
    fn tool_engine(dir: &Path) -> Option<Engine> {
        crate::paths::get().find_tool("ffmpeg")?;
        let config = crate::Config::load(&dir.join("config.json"));
        Some(Engine::new(Arc::new(config)))
    }

    /// A 2 s, 10 fps GIF of FFmpeg's test pattern.
    fn test_gif(engine: &Engine, dir: &Path) -> PathBuf {
        let gif = dir.join("clip.gif");
        let made = tool::run(
            &engine.require_ffmpeg().unwrap(),
            &Args::new()
                .args(["-hide_banner", "-y", "-f", "lavfi", "-i"])
                .arg("testsrc2=size=320x180:rate=10:duration=2")
                .arg(&gif),
            Duration::from_secs(60),
            None,
            None,
        );
        assert!(made.ok(), "{}", made.stderr);
        gif
    }

    /// The two halves of the test GIF, written into `dir`.
    fn halves(source: &Path, dir: &Path) -> Vec<EncodeJob> {
        (0..2)
            .map(|i| EncodeJob {
                source: source.to_path_buf(),
                filters: format!("crop=160:180:{}:0", 160 * i),
                output: dir.join(format!("half{i}.gif")),
                canvas: String::new(),
                pixels: 160 * 180,
            })
            .collect()
    }

    /// Parts play together: same length within two frames at 50 fps. The
    /// frame lists may differ, since an encoder merges identical frames.
    fn assert_in_sync(durations: &[u64]) {
        let (low, high) = (durations.iter().min(), durations.iter().max());
        assert!(
            high.unwrap() - low.unwrap() <= 40,
            "piezas desincronizadas: {durations:?}"
        );
    }

    /// Runs when ffmpeg can be found; uses gifski too when it is there.
    #[test]
    fn fragments_share_one_rate_and_one_quality() {
        let dir = tempfile::tempdir().unwrap();
        let Some(engine) = tool_engine(dir.path()) else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let source = test_gif(&engine, dir.path());
        let preset = presets::preset_config("workshop_5slot_119", &engine.config).unwrap();
        let parts = fragment_media(&engine, &source, preset.key, &Task::default()).unwrap();
        assert_eq!(parts.len(), preset.parts.len());
        let mut durations = Vec::new();
        for (part, path) in preset.parts.iter().zip(&parts) {
            assert!(crate::file_size(path) <= FRAGMENT_MAX_BYTES);
            let timing = gif::read_timing(path).unwrap();
            assert_eq!(timing.width, part.width);
            if let Some(height) = preset.fixed_h {
                assert_eq!(timing.height, height);
            }
            assert_eq!(
                std::fs::read(path).unwrap().last(),
                Some(&0x21),
                "falta el parche de Steam"
            );
            durations.push(timing.duration_ms());
        }
        assert_in_sync(&durations);
        let manifest = workspace::read_manifest(parts[0].parent().unwrap());
        let params = &manifest["parametros"];
        assert_eq!(params["preset"], json!(preset.key));
        assert_eq!(params["fps"], json!("10"));
        // A small clip fits at the best setting, in one pass.
        if engine.gifski().is_some() {
            assert_eq!(
                (&params["engine"], &params["quality"]),
                (&json!("gifski"), &json!(95))
            );
        } else {
            assert_eq!(
                (&params["engine"], &params["colors"]),
                (&json!("ffmpeg"), &json!(256))
            );
        }
    }

    /// Runs when ffmpeg can be found.
    #[test]
    fn ffmpeg_fallback_stays_in_sync() {
        let dir = tempfile::tempdir().unwrap();
        let Some(engine) = tool_engine(dir.path()) else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let source = test_gif(&engine, dir.path());
        let jobs = halves(&source, dir.path());
        let mut last_error = String::new();
        let result = encode_shared_ffmpeg(
            &engine,
            &engine.require_ffmpeg().unwrap(),
            &jobs,
            10.0,
            FRAGMENT_MAX_BYTES,
            &Task::default(),
            &mut last_error,
        )
        .unwrap();
        let expected = Encoded::Ffmpeg {
            fps: "10".into(),
            colors: 256,
        };
        assert_eq!(result, Some(expected), "{last_error}");
        let timings: Vec<_> = jobs
            .iter()
            .map(|job| gif::read_timing(&job.output).unwrap())
            .collect();
        assert!(timings.iter().all(|t| t.width == 160 && t.height == 180));
        assert_in_sync(
            &timings
                .iter()
                .map(gif::GifTiming::duration_ms)
                .collect::<Vec<_>>(),
        );
    }

    /// Runs when ffmpeg can be found; uses gifski too when it is there.
    #[test]
    fn a_cancelled_encode_leaves_no_partial_set() {
        let dir = tempfile::tempdir().unwrap();
        let Some(engine) = tool_engine(dir.path()) else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let source = test_gif(&engine, dir.path());
        let jobs = halves(&source, dir.path());
        // Nothing fits in 1 byte: the first part is encoded at the best
        // setting, then the search reports its next setting and is cancelled
        // there, with that first output already on disk.
        let reports = Arc::new(AtomicUsize::new(0));
        let flag = Task::default();
        let task = {
            let (reports, cancel) = (reports.clone(), flag.clone());
            Task::new(move |_, _| {
                if reports.fetch_add(1, Ordering::SeqCst) + 1 == 2 {
                    cancel.cancel();
                }
            })
            .with_cancel_of(&flag)
        };
        let mut last_error = String::new();
        let result = encode_shared(&engine, &jobs, 10.0, 1, &task, &mut last_error);
        assert!(
            matches!(result, Err(Error::Cancelled)),
            "{result:?} {last_error}"
        );
        assert_eq!(reports.load(Ordering::SeqCst), 2);
        for job in &jobs {
            assert!(!job.output.exists(), "{} se quedo", job.output.display());
        }
    }
}
