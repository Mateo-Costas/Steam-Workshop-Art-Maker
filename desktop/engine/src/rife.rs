//! RIFE frame interpolation (`enhance_animation` of `ui/logic/processing.py`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::encode::create_optimized_gif;
use crate::frames::{extract_gif_frames, list_pngs};
use crate::gif::MAX_GIF_FPS;
use crate::tool::{self, tail, Args};
use crate::workspace::{self, stem_of};
use crate::{Engine, Error, Result, Task};

/// RIFE model folders, best first (searched in SteamWorkshopAppData/rife and the app folder).
pub const RIFE_MODELS: &[&str] = &["rife-v4.6", "rife-v4", "rife-v3.1", "rife-v3.0", "rife-HD"];

/// Name and folder of the best installed RIFE model: a folder with both its
/// weights (`*.bin`) and its graph (`*.param`).
pub fn find_model(engine: &Engine) -> Option<(String, PathBuf)> {
    let paths = engine.paths();
    find_model_in(&[&paths.rife_dir, &paths.app_dir])
}

fn find_model_in(bases: &[&Path]) -> Option<(String, PathBuf)> {
    let has = |dir: &Path, extension: &str| {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(|e| e.ok())
                    .any(|e| e.path().extension().is_some_and(|x| x == extension))
            })
            .unwrap_or(false)
    };
    RIFE_MODELS.iter().find_map(|name| {
        bases
            .iter()
            .map(|base| base.join(name))
            .find(|dir| has(dir, "bin") && has(dir, "param"))
            .map(|dir| (name.to_string(), dir))
    })
}

/// Smooth an animation with RIFE (2x or 4x frames); returns the new GIF.
pub fn interpolate(
    engine: &Engine,
    source: &Path,
    multiply: u32,
    use_tta: bool,
    use_gpu: bool,
    task: &Task,
) -> Result<PathBuf> {
    let exe = engine.paths().find_tool("rife-ncnn-vulkan");
    let (Some(exe), Some((_, model_dir))) = (exe, find_model(engine)) else {
        // The interface offers the download before it gets here.
        return Err(Error::msg("RIFE no está instalado"));
    };
    let work = engine.paths().make_temp_dir("wkart_rife_")?;
    let frames_in = work.path().join("in");
    let frames_out = work.path().join("out");
    std::fs::create_dir_all(&frames_out)?;
    task.progress(10.0, "Extrayendo frames...");
    let Some((frames, fps)) = extract_gif_frames(
        engine,
        source,
        &frames_in,
        50.0,
        Some(engine.steam_width()),
        task,
    )?
    else {
        return Err(Error::msg("No se pudieron extraer los frames"));
    };
    task.check()?;
    task.progress(40.0, "Interpolando con RIFE...");
    let mut args = Args::new()
        .arg("-i")
        .arg(&frames_in)
        .arg("-o")
        .arg(&frames_out)
        .arg("-m")
        .arg(&model_dir)
        .arg("-n")
        .arg((frames.len() as u32 * multiply).to_string())
        .arg("-g")
        .arg(if use_gpu { "0" } else { "-1" })
        .args(["-f", "frame%08d.png", "-j", "1:2:1"]);
    if use_tta {
        args.push("-x");
    }
    let timeout = 300u64.max(frames.len() as u64 * multiply as u64 * if use_tta { 8 } else { 2 });
    let out = tool::run(&exe, &args, Duration::from_secs(timeout), None, Some(task));
    task.check()?;
    let out_frames = list_pngs(&frames_out);
    if !out.ok() || out_frames.is_empty() {
        return Err(Error::msg(format!("RIFE: {}", tail(&out.stderr, 300))));
    }
    task.progress(80.0, "Creando GIF...");
    let out_dir = workspace::workspace_dir(source, "interpolado")?;
    let output = out_dir.join(format!(
        "{}_rife_{multiply}x{}.gif",
        stem_of(source),
        if use_tta { "_tta" } else { "" }
    ));
    let new_fps = fps * multiply as f64;
    create_optimized_gif(engine, &out_frames, &output, new_fps, None, task).map_err(
        |e| match e {
            Error::Cancelled => e,
            _ => Error::msg("No se pudo crear el GIF"),
        },
    )?;
    log::info!(
        "RIFE: {} -> {} frames, {:.1} -> {:.1} fps: {}",
        frames.len(),
        out_frames.len(),
        fps,
        new_fps.min(MAX_GIF_FPS),
        output.display()
    );
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_needs_its_weights_and_its_graph() {
        let tmp = tempfile::tempdir().unwrap();
        let (rife, app) = (tmp.path().join("rife"), tmp.path().join("app"));
        let base: [&Path; 2] = [&rife, &app];
        std::fs::create_dir_all(rife.join("rife-v4.6")).unwrap();
        std::fs::write(rife.join("rife-v4.6").join("flownet.bin"), b"0").unwrap();
        assert_eq!(
            find_model_in(&base),
            None,
            "a folder without its .param is not a model"
        );

        std::fs::create_dir_all(app.join("rife-v4")).unwrap();
        std::fs::write(app.join("rife-v4").join("flownet.bin"), b"0").unwrap();
        std::fs::write(app.join("rife-v4").join("flownet.param"), b"0").unwrap();
        assert_eq!(
            find_model_in(&base),
            Some(("rife-v4".into(), app.join("rife-v4")))
        );

        std::fs::write(rife.join("rife-v4.6").join("flownet.param"), b"0").unwrap();
        assert_eq!(
            find_model_in(&base),
            Some(("rife-v4.6".into(), rife.join("rife-v4.6")))
        );
    }
}
