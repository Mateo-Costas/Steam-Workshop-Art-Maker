//! First-run tool check and download (`check_dependencies` in `main.py`,
//! `tools.py`).
//!
//! FFmpeg is required; the AI models and gifski are optional and the
//! application works without them. RIFE (~410 MB) is not downloaded at start:
//! step 2 offers it the first time "Smooth animation" is used. Archives come
//! from the official releases and are verified before anything is extracted
//! (see [`net::download_file`]); only the files the app needs are written, by
//! name, into SteamWorkshopAppData/.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::models::{
    member_parts, open_zip, safe_member_name, write_member, zip_err, ModelManager,
};
use crate::rife::RIFE_MODELS;
use crate::{net, AppPaths, Engine, Error, Result, Task};

pub const FFMPEG_URL: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip";
/// BtbN rebuilds "latest" every day and publishes the SHA-256 of each asset here.
pub const FFMPEG_SUMS_URL: &str =
    "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/checksums.sha256";
pub const GIFSKI_API: &str = "https://api.github.com/repos/ImageOptim/gifski/releases/latest";
pub const GIFSKI_FALLBACK_URL: &str =
    "https://github.com/ImageOptim/gifski/releases/download/1.34.0/gifski-1.34.0.tar.xz";
pub const GIFSKI_FALLBACK_SHA256: &str =
    "b9b6591aa163123d737353d9c8581efdf3234d28eeaa45329b31da905cd5a996";
const GIFSKI_RELEASES: &str = "https://github.com/ImageOptim/gifski/releases/download/";
pub const RIFE_URL: &str = "https://github.com/nihui/rife-ncnn-vulkan/releases/download/20221029/rife-ncnn-vulkan-20221029-windows.zip";
pub const RIFE_SHA256: &str = "d8e4d772d26cd8006ef0ad0bc82eb191b53c68677d1ae2f42506d74cbbbea606";
/// Size of the RIFE release (431,540,241 bytes), shown before downloading it.
pub const RIFE_DOWNLOAD_MB: u32 = 412;

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(90);

/// Copy the first archive member whose file name is `wanted` to `dest`.
pub fn extract_member(archive: &Path, wanted: &str, dest: &Path) -> Result<bool> {
    let matches = |member: &str| {
        safe_member_name(member)
            .map(|n| n.to_lowercase())
            .as_deref()
            == Some(wanted)
    };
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
            if matches(&entry.path()?.to_string_lossy()) {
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
        if matches(&file.name().map_err(zip_err)?) {
            write_member(&mut file, dest)?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// Latest FFmpeg build, checked against the checksum list of the same release.
fn install_ffmpeg(engine: &Engine, work: &Path, task: &Task) -> Result<()> {
    let filename = FFMPEG_URL.rsplit('/').next().unwrap_or_default();
    let mut attempt = 1;
    let archive = loop {
        let expected = net::published_sha256(FFMPEG_SUMS_URL, filename);
        if expected.is_none() {
            task.report(
                "Aviso: no se pudo obtener el checksum de FFmpeg; se descarga sin verificar",
            );
        }
        match net::download_file(
            FFMPEG_URL,
            &work.join("ffmpeg.zip"),
            "FFmpeg",
            task,
            DOWNLOAD_TIMEOUT,
            expected.as_deref(),
        ) {
            Ok(archive) => break archive,
            // "latest" may have been rebuilt between the two requests.
            Err(Error::Integrity(_)) if attempt == 1 => {
                attempt += 1;
                task.report("El checksum de FFmpeg no coincide; reintentando la descarga...");
            }
            Err(e) => return Err(e),
        }
    };
    if !extract_member(
        &archive,
        "ffmpeg.exe",
        &engine.paths().data_dir.join("ffmpeg.exe"),
    )? {
        return Err(Error::msg("ffmpeg.exe no esta en el archivo descargado"));
    }
    Ok(())
}

/// The download URL and published digest of gifski's latest release, from
/// the GitHub API answer (a .tar.xz with binaries for every OS: win/gifski.exe).
fn gifski_asset(release: &Value) -> Option<(String, Option<String>)> {
    release
        .get("assets")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|asset| {
            let name = asset.get("name").and_then(Value::as_str).unwrap_or("");
            let link = asset
                .get("browser_download_url")
                .and_then(Value::as_str)
                .unwrap_or("");
            ((name.ends_with(".tar.xz") || name.ends_with(".zip"))
                && !name.contains("deb")
                && link.starts_with(GIFSKI_RELEASES))
            .then(|| {
                // GitHub publishes "sha256:<hex>" digests for release assets.
                let digest = asset.get("digest").and_then(Value::as_str);
                (
                    link.to_string(),
                    digest.filter(|d| !d.is_empty()).map(str::to_string),
                )
            })
        })
}

fn install_gifski(engine: &Engine, work: &Path, task: &Task) -> Result<()> {
    let (mut url, mut expected) = (
        GIFSKI_FALLBACK_URL.to_string(),
        Some(GIFSKI_FALLBACK_SHA256.to_string()),
    );
    let latest = net::get_text(
        GIFSKI_API,
        &[("Accept", "application/vnd.github+json")],
        Duration::from_secs(15),
    )
    .and_then(|text| serde_json::from_str::<Value>(&text).map_err(|e| Error::msg(e.to_string())));
    match latest {
        Ok(release) => {
            if let Some(found) = gifski_asset(&release) {
                (url, expected) = found;
            }
        }
        Err(e) => task.report(&format!(
            "GitHub API no disponible ({e}), usando gifski 1.34.0"
        )),
    }
    if expected.is_none() {
        task.report(
            "Aviso: GitHub no publica el checksum de este gifski; se descarga sin verificar",
        );
    }
    let file_name = safe_member_name(&url).unwrap_or_else(|| "gifski.tar.xz".to_string());
    let archive = net::download_file(
        &url,
        &work.join(file_name),
        "gifski",
        task,
        DOWNLOAD_TIMEOUT,
        expected.as_deref(),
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

/// rife-ncnn-vulkan (pinned release): the exe, its runtime DLL and the
/// [`RIFE_MODELS`] folders. Cancellable; reports download progress.
pub fn install_rife(engine: &Engine, work: &Path, task: &Task) -> Result<()> {
    let archive = net::download_file(
        RIFE_URL,
        &work.join("rife.zip"),
        "RIFE",
        task,
        DOWNLOAD_TIMEOUT,
        Some(RIFE_SHA256),
    )?;
    task.report("Extrayendo RIFE...");
    extract_rife(engine.paths(), &archive)
}

fn extract_rife(paths: &AppPaths, archive: &Path) -> Result<()> {
    let mut zip = open_zip(archive)?;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(zip_err)?;
        let full = file.name().map_err(zip_err)?.to_string();
        let parts = member_parts(&full);
        let name = safe_member_name(&full);
        let (false, true, Some(name)) = (file.is_dir(), parts.len() >= 2, name) else {
            continue;
        };
        let folder = parts[parts.len() - 2];
        let lower = name.to_lowercase();
        let dest = if (lower.ends_with(".exe") || lower.ends_with(".dll"))
            && !lower.contains("vcomp140d")
        {
            paths.data_dir.join(&name)
        } else if RIFE_MODELS.contains(&folder)
            && (name.ends_with(".bin") || name.ends_with(".param"))
        {
            paths.rife_dir.join(folder).join(&name)
        } else {
            continue; // sample images, readme and the models the app never uses
        };
        write_member(&mut file, &dest)?;
    }
    Ok(())
}

/// True when the RIFE executable and at least one of its models are present.
pub fn rife_installed(engine: &Engine) -> bool {
    engine.paths().find_tool("rife-ncnn-vulkan").is_some()
        && crate::rife::find_model(engine).is_some()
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

    if engine.gifski().is_some() {
        say("gifski disponible", None);
    } else {
        say("Descargando gifski...", Some(0.0));
        if let Err(e) = install_gifski(engine, work.path(), &task) {
            say(&format!("gifski no disponible ({e})"), None);
        }
    }
    say(
        if rife_installed(engine) {
            "RIFE disponible"
        } else {
            "RIFE se descargará la primera vez que lo uses (paso 2)"
        },
        None,
    );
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

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn rife_extracts_only_the_models_the_app_uses() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("rife.zip");
        {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
            for member in [
                "pkg/rife-ncnn-vulkan.exe",
                "pkg/vcomp140.dll",
                "pkg/vcomp140d.dll",
                "pkg/input0.png",
                "pkg/README.md",
                "pkg/rife-v4.6/flownet.bin",
                "pkg/rife-v4.6/flownet.param",
                "pkg/rife-anime/flownet.bin",
                "pkg/rife-UHD/flownet.bin",
                "pkg/../rife-v4/flownet.bin",
            ] {
                zip.start_file(member, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(b"0").unwrap();
            }
            zip.finish().unwrap();
        }
        let paths = AppPaths::new(&dir.path().join("app"));
        extract_rife(&paths, &archive).unwrap();
        assert_eq!(
            names(&paths.data_dir),
            ["rife", "rife-ncnn-vulkan.exe", "vcomp140.dll"]
        );
        assert_eq!(names(&paths.rife_dir), ["rife-v4", "rife-v4.6"]);
        assert_eq!(
            names(&paths.rife_dir.join("rife-v4.6")),
            ["flownet.bin", "flownet.param"]
        );
    }
}
