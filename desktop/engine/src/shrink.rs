//! Fit existing GIFs under a size cap without breaking their timing
//! (`processing/shrink.py`).
//!
//! Uses the same shared encoder as the fragmentation: all the GIFs of a set
//! get ONE frame rate and quality, so fragments shown side by side on the
//! Steam profile stay in sync.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::split::{encode_shared, EncodeJob};
use crate::workspace::{self, name_of, stem_of};
use crate::{file_size, gif, mb, Engine, Result, Task};

/// Re-encode a set of GIFs so each one is at most `max_mb`.
///
/// Writes `<stem>_opt.gif` into each file's workspace `optimizado` folder and
/// returns those paths (same order as the input, `None` on failure). When
/// every file already fits, the inputs are returned unchanged.
pub fn shrink_batch_to_size_cap(
    engine: &Engine,
    gif_paths: &[PathBuf],
    max_mb: f64,
    task: &Task,
) -> Result<Vec<Option<PathBuf>>> {
    let max_bytes = (max_mb * 1024.0 * 1024.0) as u64;
    let nothing = vec![None; gif_paths.len()];
    if engine.ffmpeg().is_none() {
        log::error!("FFmpeg no disponible");
        return Ok(nothing);
    }
    let existing: Vec<&PathBuf> = gif_paths.iter().filter(|p| p.exists()).collect();
    if existing.is_empty() {
        return Ok(nothing);
    }
    if existing.iter().all(|p| file_size(p) <= max_bytes) {
        task.report(&format!(
            "Todos los archivos ya ocupan como maximo {max_mb:.2} MB"
        ));
        return Ok(gif_paths
            .iter()
            .map(|p| p.exists().then(|| p.clone()))
            .collect());
    }

    // The shared rate is the fastest of the set, so no file loses motion.
    let fps = existing
        .iter()
        .map(|p| gif::playback_fps(p))
        .fold(f64::MIN, f64::max);
    let work = engine.paths().make_temp_dir("wkart_opt_")?;
    let jobs: Vec<EncodeJob> = existing
        .iter()
        .enumerate()
        .map(|(i, p)| EncodeJob {
            source: (*p).clone(),
            filters: String::new(),
            output: work.path().join(format!("{i:02}_{}_opt.gif", stem_of(p))),
            canvas: String::new(),
            pixels: pixels(p),
        })
        .collect();
    task.report(&format!(
        "Optimizando {} archivo(s) a <= {max_mb:.2} MB (estrategia compartida)",
        jobs.len()
    ));
    let mut last_error = String::new();
    let Some(result) = encode_shared(engine, &jobs, fps, max_bytes, task, &mut last_error)? else {
        task.report(&format!(
            "No se consiguio bajar de {max_mb:.2} MB. Recorta la duracion del GIF."
        ));
        return Ok(nothing);
    };

    let keep: Vec<String> = existing
        .iter()
        .map(|p| format!("{}_opt.gif", stem_of(p)))
        .collect();
    let mut cleaned = HashSet::new();
    let mut outputs = Vec::new();
    for (src, job) in existing.iter().zip(&jobs) {
        let out_dir = workspace::workspace_dir(src, "optimizado")?;
        if cleaned.insert(out_dir.clone()) {
            workspace::archive_before_overwrite(&out_dir, &keep, Some(src));
        }
        let dst = out_dir.join(format!("{}_opt.gif", stem_of(src)));
        std::fs::copy(&job.output, &dst)?;
        gif::patch_trailer(&dst);
        let mut params = Map::new();
        params.insert("max_mb".into(), json!(max_mb));
        params.insert("archivos_en_lote".into(), json!(existing.len()));
        params.extend(result.to_json());
        workspace::write_manifest(
            &out_dir,
            "optimizar_tamano",
            Value::Object(params),
            std::slice::from_ref(&dst),
            Some(src),
        );
        task.report(&format!(
            "{} -> {} ({:.2} MB)",
            name_of(src),
            name_of(&dst),
            mb(file_size(&dst))
        ));
        outputs.push(((*src).clone(), dst));
    }
    Ok(gif_paths
        .iter()
        .map(|p| {
            outputs
                .iter()
                .find(|(src, _)| src == p)
                .map(|(_, dst)| dst.clone())
        })
        .collect())
}

/// Canvas area of a GIF (0 if unreadable): bigger files are encoded first.
fn pixels(path: &Path) -> u64 {
    gif::read_timing(path)
        .map(|timing| u64::from(timing.width) * u64::from(timing.height))
        .unwrap_or(0)
}
