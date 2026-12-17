//! First-run tool check and download (`check_dependencies` in `main.py`).
//!
//! FFmpeg is required; the AI models, RIFE and gifski are optional and the
//! application works without them.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::models::{base_name, open_zip, write_member, zip_err, ModelManager};
use crate::{net, Engine, Error, Result, Task};

pub const FFMPEG_URL: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip";
pub const RIFE_URL: &str = "https://github.com/nihui/rife-ncnn-vulkan/releases/download/20221029/rife-ncnn-vulkan-20221029-windows.zip";
pub const GIFSKI_API: &str = "https://api.github.com/repos/ImageOptim/gifski/releases/latest";
pub const GIFSKI_FALLBACK_URL: &str =
    "https://github.com/ImageOptim/gifski/releases/download/1.34.0/gifski-1.34.0.tar.xz";

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(90);

/// Copy the first archive member whose file name is `wanted` to `dest`.
pub fn extract_member(archive: &Path, wanted: &str, dest: &Path) -> Result<bool> {
    let name = archive
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if name.ends_with(".tar.xz") {
        let mut compressed = std::io::BufReader::new(std::fs::File::open(archive)?);
        let mut tar_bytes = Vec::new();
        lzma_rs::xz_decompress(&mut compressed, &mut tar_bytes)
            .map_err(|e| Error::msg(format!("xz no valido: {e}")))?;
        let mut tar = tar::Archive::new(std::io::Cursor::new(tar_bytes));
        for entry in tar.entries()? {
            let mut entry = entry?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry.path()?.to_string_lossy().into_owned();
            if base_name(&path).map(|n| n.to_lowercase()) == Some(wanted.to_string()) {
                let mut data = Vec::new();
                entry.read_to_end(&mut data)?;
                std::fs::write(dest, data)?;
                return Ok(true);
            }
        }
        return Ok(false);
    }
    let mut zip = open_zip(archive)?;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(zip_err)?;
        let member = file.name().map_err(zip_err)?.to_string();
        if base_name(&member).map(|n| n.to_lowercase()) == Some(wanted.to_string()) {
            write_member(&mut file, dest)?;
            return Ok(true);
        }
    }
    Ok(false)
}

fn install_ffmpeg(engine: &Engine, work: &Path, task: &Task) -> Result<()> {
    let archive = net::download_file(
        FFMPEG_URL,
        &work.join("ffmpeg.zip"),
        "FFmpeg",
        task,
        DOWNLOAD_TIMEOUT,
    )?;
    if !extract_member(
        &archive,
        "ffmpeg.exe",
        &engine.paths().data_dir.join("ffmpeg.exe"),
    )? {
        return Err(Error::msg("ffmpeg.exe no esta en el archivo descargado"));
    }
    Ok(())
}

/// gifski publishes a .tar.xz with binaries for every OS (win/gifski.exe).
fn install_gifski(engine: &Engine, work: &Path, task: &Task) -> Result<()> {
    let mut url = GIFSKI_FALLBACK_URL.to_string();
    let latest = net::get_text(
        GIFSKI_API,
        &[("Accept", "application/vnd.github+json")],
        Duration::from_secs(15),
    )
    .and_then(|text| serde_json::from_str::<Value>(&text).map_err(|e| Error::msg(e.to_string())));
    match latest {
        Ok(release) => {
            let assets = release
                .get("assets")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for asset in assets {
                let name = asset.get("name").and_then(Value::as_str).unwrap_or("");
                if (name.ends_with(".tar.xz") || name.ends_with(".zip")) && !name.contains("deb") {
                    if let Some(link) = asset.get("browser_download_url").and_then(Value::as_str) {
                        url = link.to_string();
                        break;
                    }
                }
            }
        }
        Err(e) => task.progress(
            -1.0,
            &format!("GitHub API no disponible ({e}), usando gifski 1.34.0"),
        ),
    }
    let file_name = url
        .rsplit('/')
        .next()
        .unwrap_or("gifski.tar.xz")
        .to_string();
    let archive = net::download_file(
        &url,
        &work.join(file_name),
        "gifski",
        task,
        DOWNLOAD_TIMEOUT,
    )?;
    if !extract_member(
        &archive,
        "gifski.exe",
        &engine.paths().data_dir.join("gifski.exe"),
    )? {
        return Err(Error::msg("gifski.exe no esta en el archivo descargado"));
    }
    Ok(())
}

fn install_rife(engine: &Engine, work: &Path, task: &Task) -> Result<()> {
    let archive = net::download_file(
        RIFE_URL,
        &work.join("rife.zip"),
        "RIFE",
        task,
        DOWNLOAD_TIMEOUT,
    )?;
    let paths = engine.paths();
    let mut zip = open_zip(&archive)?;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(zip_err)?;
        if file.is_dir() {
            continue;
        }
        let full = file.name().map_err(zip_err)?.to_string();
        let parts: Vec<&str> = full.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
        if parts.len() < 2 {
            continue;
        }
        let name = parts[parts.len() - 1];
        let folder = parts[parts.len() - 2];
        let lower = name.to_lowercase();
        let dest = if lower.ends_with(".exe") || lower.ends_with(".dll") {
            paths.data_dir.join(name)
        } else if folder.starts_with("rife") && (name.ends_with(".bin") || name.ends_with(".param"))
        {
            paths.rife_dir.join(folder).join(name)
        } else {
            continue;
        };
        write_member(&mut file, &dest)?;
    }
    Ok(())
}

fn rife_models_present(engine: &Engine) -> bool {
    let paths = engine.paths();
    [&paths.rife_dir, &paths.app_dir].iter().any(|base| {
        std::fs::read_dir(base)
            .map(|rd| {
                rd.filter_map(|e| e.ok()).any(|e| {
                    e.file_name().to_string_lossy().starts_with("rife-")
                        && std::fs::read_dir(e.path())
                            .map(|inner| {
                                inner.filter_map(|f| f.ok()).any(|f| {
                                    f.path().extension().map(|x| x == "bin").unwrap_or(false)
                                })
                            })
                            .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    })
}

/// Outcome of the start-up check.
pub struct SetupReport {
    /// FFmpeg is available (the application cannot run without it).
    pub ok: bool,
    /// Something was downloaded (the splash stays a little longer).
    pub downloaded: bool,
}

/// Verify every tool, downloading what is missing. `log(message, percent)`
/// receives each step; `percent` is `Some` while a download runs.
pub fn check_dependencies(
    engine: &Engine,
    log: impl Fn(&str, Option<f64>) + Send + Sync + 'static,
) -> SetupReport {
    let log = std::sync::Arc::new(log);
    let downloaded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let say = |message: &str, percent: Option<f64>| {
        log::info!("{message}");
        if percent.is_some() {
            downloaded.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        log(message, percent);
    };
    let task = {
        let log = log.clone();
        let downloaded = downloaded.clone();
        Task::new(move |p, m| {
            if p >= 0.0 {
                downloaded.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            log(m, (p >= 0.0).then_some(p));
        })
    };
    let report = |ok| SetupReport {
        ok,
        downloaded: downloaded.load(std::sync::atomic::Ordering::SeqCst),
    };
    let work = match engine.paths().make_temp_dir("wkart_setup_") {
        Ok(dir) => dir,
        Err(e) => {
            say(
                &format!("ERROR: no se pudo crear la carpeta temporal: {e}"),
                None,
            );
            return report(engine.ffmpeg().is_some());
        }
    };
    if engine.ffmpeg().is_some() {
        say("FFmpeg disponible", None);
    } else {
        say("Descargando FFmpeg (necesario)...", Some(0.0));
        if let Err(e) = install_ffmpeg(engine, work.path(), &task) {
            say(&format!("ERROR: no se pudo descargar FFmpeg: {e}"), None);
            return report(false);
        }
    }

    let manager = ModelManager::new(engine.paths(), &engine.config);
    if manager.has_executable() && manager.available_models().len() >= 3 {
        say("Modelos de IA disponibles", None);
    } else {
        say(
            "Descargando modelos de IA (Real-ESRGAN / Real-CUGAN)...",
            Some(0.0),
        );
        if !manager.download_all(&task) {
            say(
                "Modelos de IA no disponibles: puedes descargarlos luego desde el paso 2",
                None,
            );
        }
    }

    let rife_present =
        engine.paths().find_tool("rife-ncnn-vulkan").is_some() && rife_models_present(engine);
    if rife_present {
        say("RIFE disponible", None);
    } else {
        say("Descargando RIFE...", Some(0.0));
        if let Err(e) = install_rife(engine, work.path(), &task) {
            say(&format!("RIFE no disponible ({e})"), None);
        }
    }
    if engine.gifski().is_some() {
        say("gifski disponible", None);
    } else {
        say("Descargando gifski...", Some(0.0));
        if let Err(e) = install_gifski(engine, work.path(), &task) {
            say(&format!("gifski no disponible ({e})"), None);
        }
    }
    report(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn extracts_a_member_from_zip_by_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("tools.zip");
        {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("ffmpeg-master/bin/FFMPEG.EXE", opts)
                .unwrap();
            zip.write_all(b"binary").unwrap();
            zip.finish().unwrap();
        }
        let dest = dir.path().join("ffmpeg.exe");
        assert!(extract_member(&zip_path, "ffmpeg.exe", &dest).unwrap());
        assert_eq!(std::fs::read(&dest).unwrap(), b"binary");
        assert!(!extract_member(&zip_path, "gifski.exe", &dir.path().join("x")).unwrap());
    }
}
