//! AI model registry, discovery and download (`models.py`).
//!
//! Two upscaling engines:
//!   - Real-ESRGAN (xinntao): one .bin/.param pair per model in the models folder.
//!   - Real-CUGAN (nihui): anime SE models in `models-se/`. The Pro family of
//!     the ncnn port returns black or corrupted frames on some content, so it
//!     is not offered.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde::Serialize;

use crate::{net, AppPaths, Config, Result, Task};

pub const ESRGAN_URL: &str =
    "https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/realesrgan-ncnn-vulkan-20220424-windows.zip";
pub const CUGAN_URL: &str =
    "https://github.com/nihui/realcugan-ncnn-vulkan/releases/download/20220728/realcugan-ncnn-vulkan-20220728-windows.zip";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineKind {
    Realesrgan,
    Realcugan,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct CuganArgs {
    pub scale: u32,
    pub noise: i32,
    pub model_dir: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub engine: EngineKind,
    /// Native upscale factor (Real-ESRGAN must be called with exactly this `-s`).
    pub scale: u32,
    pub cugan: Option<CuganArgs>,
    pub quality_score: u32,
    pub speed_score: u32,
}

struct Entry {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    scale: u32,
    cugan: Option<CuganArgs>,
    quality: u32,
    speed: u32,
}

const fn esrgan(
    id: &'static str,
    name: &'static str,
    description: &'static str,
    scale: u32,
    quality: u32,
    speed: u32,
) -> Entry {
    Entry {
        id,
        name,
        description,
        scale,
        cugan: None,
        quality,
        speed,
    }
}

const fn cugan(
    id: &'static str,
    name: &'static str,
    description: &'static str,
    scale: u32,
    noise: i32,
    quality: u32,
    speed: u32,
) -> Entry {
    Entry {
        id,
        name,
        description,
        scale,
        cugan: Some(CuganArgs {
            scale,
            noise,
            model_dir: "models-se",
        }),
        quality,
        speed,
    }
}

/// Registry, in the order the model list shows it.
const REGISTRY: &[Entry] = &[
    // Anime
    esrgan(
        "realesr-animevideov3-x2",
        "Real-ESRGAN Anime Video v3 (2x)",
        "Anime/Gaming 2x - Rapido",
        2,
        8,
        10,
    ),
    esrgan(
        "realesr-animevideov3-x3",
        "Real-ESRGAN Anime Video v3 (3x)",
        "Anime/Gaming 3x - Equilibrado",
        3,
        8,
        8,
    ),
    esrgan(
        "realesr-animevideov3-x4",
        "Real-ESRGAN Anime Video v3 (4x)",
        "Anime/Gaming 4x - Alta calidad",
        4,
        9,
        7,
    ),
    esrgan(
        "realesrgan-x4plus-anime",
        "Real-ESRGAN x4plus Anime 6B",
        "Ilustracion anime - Maxima calidad",
        4,
        10,
        5,
    ),
    // General purpose
    esrgan(
        "realesrgan-x4plus",
        "Real-ESRGAN x4plus",
        "Uso general - Versatil",
        4,
        8,
        6,
    ),
    // Not in the official download; recognised if the user adds them.
    esrgan(
        "realesrnet-x4plus",
        "Real-ESRNet x4plus",
        "Fotos realistas",
        4,
        7,
        9,
    ),
    esrgan(
        "realesr-general-x4v3",
        "Real-ESRGAN General v3",
        "Ligero y rapido",
        4,
        7,
        10,
    ),
    // Real-CUGAN (anime)
    cugan(
        "cugan-se-2x-no-denoise",
        "Real-CUGAN SE 2x",
        "CUGAN anime 2x - Sin denoise",
        2,
        0,
        9,
        9,
    ),
    cugan(
        "cugan-se-2x-denoise3",
        "Real-CUGAN SE 2x Denoise",
        "CUGAN anime 2x - Denoise fuerte",
        2,
        3,
        9,
        8,
    ),
    cugan(
        "cugan-se-3x-no-denoise",
        "Real-CUGAN SE 3x",
        "CUGAN anime 3x - Sin denoise",
        3,
        0,
        9,
        7,
    ),
    cugan(
        "cugan-se-4x-no-denoise",
        "Real-CUGAN SE 4x",
        "CUGAN anime 4x - Maxima calidad",
        4,
        0,
        10,
        5,
    ),
];

fn entry(id: &str) -> Option<&'static Entry> {
    REGISTRY.iter().find(|e| e.id == id)
}

/// Native scale of a Real-ESRGAN model, from the registry or its name.
pub fn model_scale(model_id: &str) -> u32 {
    if let Some(e) = entry(model_id) {
        return e.scale;
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"x(\d)(?:plus|v\d)?$|-x(\d)").expect("valid regex"));
    re.captures(model_id)
        .and_then(|c| c.get(1).or_else(|| c.get(2)))
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(4)
}

/// Registry entry of a model (a generic one for user-added models).
pub fn model_info(model_id: &str) -> ModelInfo {
    match entry(model_id) {
        Some(e) => ModelInfo {
            id: e.id.to_string(),
            name: e.name.to_string(),
            description: e.description.to_string(),
            engine: if e.cugan.is_some() {
                EngineKind::Realcugan
            } else {
                EngineKind::Realesrgan
            },
            scale: e.scale,
            cugan: e.cugan,
            quality_score: e.quality,
            speed_score: e.speed,
        },
        None => ModelInfo {
            id: model_id.to_string(),
            name: model_id.to_string(),
            description: format!("Modelo: {model_id}"),
            engine: EngineKind::Realesrgan,
            scale: model_scale(model_id),
            cugan: None,
            quality_score: 7,
            speed_score: 7,
        },
    }
}

/// Real-CUGAN networks an old downloader left in the ESRGAN folder.
fn is_cugan_file(stem: &str) -> bool {
    let b = stem.as_bytes();
    b.len() >= 4
        && b[0] == b'u'
        && b[1] == b'p'
        && b[2].is_ascii_digit()
        && b[3] == b'x'
        && b.get(4) == Some(&b'-')
}

/// Discovers, downloads and describes the AI upscaling models.
pub struct ModelManager {
    pub models_dir: PathBuf,
    paths: &'static AppPaths,
}

impl ModelManager {
    pub fn new(paths: &'static AppPaths, config: &Config) -> Self {
        let models_dir =
            paths.resolve(&config.get_str("paths.models", "SteamWorkshopAppData/models"));
        let _ = std::fs::create_dir_all(&models_dir);
        ModelManager { models_dir, paths }
    }

    pub fn esrgan_exe(&self) -> Option<PathBuf> {
        self.paths.find_tool("realesrgan-ncnn-vulkan")
    }

    pub fn cugan_exe(&self) -> Option<PathBuf> {
        self.paths.find_tool("realcugan-ncnn-vulkan")
    }

    /// Folder of a Real-CUGAN model family (`models-se`).
    pub fn cugan_models_dir(&self, family: &str) -> PathBuf {
        let mut candidates = vec![self.paths.data_dir.join(family)];
        if let Some(exe) = self.cugan_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join(family));
            }
        }
        candidates.push(self.paths.app_dir.join(family));
        candidates
            .iter()
            .find(|c| c.is_dir())
            .unwrap_or(&candidates[0])
            .clone()
    }

    fn has_model_files(&self, model_id: &str) -> bool {
        self.models_dir.join(format!("{model_id}.bin")).exists()
            && self.models_dir.join(format!("{model_id}.param")).exists()
    }

    /// IDs of the models whose files are on disk (registry order, then user-added).
    pub fn available_models(&self) -> Vec<String> {
        let cugan_exe = self.cugan_exe().is_some();
        let mut available: Vec<String> = REGISTRY
            .iter()
            .filter(|e| match e.cugan {
                Some(args) => cugan_exe && self.cugan_models_dir(args.model_dir).is_dir(),
                None => self.has_model_files(e.id),
            })
            .map(|e| e.id.to_string())
            .collect();
        let mut extra: Vec<PathBuf> = std::fs::read_dir(&self.models_dir)
            .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
        extra.sort();
        for bin in extra {
            if bin.extension().and_then(|e| e.to_str()) != Some("bin") {
                continue;
            }
            let id = bin
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if entry(&id).is_none() && !is_cugan_file(&id) && bin.with_extension("param").exists() {
                available.push(id);
            }
        }
        available
    }

    /// True when the Real-ESRGAN executable is available.
    pub fn has_executable(&self) -> bool {
        self.esrgan_exe().is_some()
    }

    /// Download Real-ESRGAN (required) and Real-CUGAN (optional). Returns true
    /// when the Real-ESRGAN executable and at least one model are available.
    pub fn download_all(&self, task: &Task) -> bool {
        let report = |message: &str, percent: f64| {
            log::info!("{message}");
            task.progress(percent, message);
        };
        let outcome = (|| -> Result<()> {
            let work = self.paths.make_temp_dir("wkart_models_")?;
            if !(self.has_executable() && self.has_model_files("realesrgan-x4plus")) {
                let zip = net::download_file(
                    ESRGAN_URL,
                    &work.path().join("esrgan.zip"),
                    "Real-ESRGAN",
                    &task.scaled(5.0, 0.45),
                    Duration::from_secs(90),
                )?;
                report("Extrayendo Real-ESRGAN...", 50.0);
                self.extract_esrgan(&zip)?;
            }
            if self.cugan_exe().is_none() {
                let attempt = (|| -> Result<()> {
                    let zip = net::download_file(
                        CUGAN_URL,
                        &work.path().join("cugan.zip"),
                        "Real-CUGAN",
                        &task.scaled(55.0, 0.40),
                        Duration::from_secs(90),
                    )?;
                    report("Extrayendo Real-CUGAN...", 95.0);
                    self.extract_cugan(&zip)
                })();
                if let Err(e) = attempt {
                    if matches!(e, crate::Error::Cancelled) {
                        return Err(e);
                    }
                    log::warn!("Real-CUGAN no se pudo descargar: {e}");
                }
            }
            Ok(())
        })();
        if let Err(e) = outcome {
            log::error!("Error descargando modelos: {e}");
            task.progress(0.0, &format!("Error descargando modelos: {e}"));
            return false;
        }
        let available = self.available_models();
        report(&format!("Modelos disponibles: {}", available.len()), 100.0);
        self.has_executable() && !available.is_empty()
    }

    /// exe + OpenMP runtime DLL into SteamWorkshopAppData/, models into models_dir.
    fn extract_esrgan(&self, zip_path: &Path) -> Result<()> {
        let mut archive = open_zip(zip_path)?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(zip_err)?;
            if file.is_dir() {
                continue;
            }
            let Some(name) = base_name(&file.name().map_err(zip_err)?) else {
                continue;
            };
            let lower = name.to_lowercase();
            let dest = if name.ends_with(".bin") || name.ends_with(".param") {
                self.models_dir.join(&name)
            } else if (lower.ends_with(".exe") || lower.ends_with(".dll"))
                && !lower.contains("vcomp140d")
            {
                self.paths.data_dir.join(&name)
            } else {
                continue; // sample images, demo video, readme
            };
            write_member(&mut file, &dest)?;
        }
        Ok(())
    }

    /// exe + DLL into SteamWorkshopAppData/, plus the model folders the app offers.
    fn extract_cugan(&self, zip_path: &Path) -> Result<()> {
        let families: Vec<&str> = REGISTRY
            .iter()
            .filter_map(|e| e.cugan.map(|c| c.model_dir))
            .collect();
        let mut archive = open_zip(zip_path)?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(zip_err)?;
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
            let dest = if families.contains(&folder)
                && (name.ends_with(".bin") || name.ends_with(".param"))
            {
                self.paths.data_dir.join(folder).join(name)
            } else if lower.ends_with(".exe") || lower.ends_with(".dll") {
                self.paths.data_dir.join(name)
            } else {
                continue;
            };
            write_member(&mut file, &dest)?;
        }
        Ok(())
    }
}

pub(crate) fn zip_err(e: zip::result::ZipError) -> crate::Error {
    crate::Error::msg(format!("ZIP no valido: {e}"))
}

pub(crate) fn open_zip(path: &Path) -> Result<zip::ZipArchive<std::fs::File>> {
    zip::ZipArchive::new(std::fs::File::open(path)?).map_err(zip_err)
}

pub(crate) fn base_name(member: &str) -> Option<String> {
    member
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty())
        .map(str::to_string)
}

pub(crate) fn write_member(reader: &mut impl std::io::Read, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = std::fs::File::create(dest)?;
    std::io::copy(reader, &mut out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_from_registry_and_name() {
        assert_eq!(model_scale("realesr-animevideov3-x2"), 2);
        assert_eq!(model_scale("realesrgan-x4plus"), 4);
        assert_eq!(model_scale("mi-modelo-x3"), 3);
        assert_eq!(model_scale("custom-x2plus"), 2);
        assert_eq!(model_scale("sin-escala"), 4);
    }

    #[test]
    fn user_models_get_a_generic_entry() {
        let info = model_info("foo-x2");
        assert_eq!(info.description, "Modelo: foo-x2");
        assert_eq!(info.scale, 2);
        assert_eq!(
            model_info("cugan-se-3x-no-denoise").engine,
            EngineKind::Realcugan
        );
    }

    #[test]
    fn cugan_networks_are_not_user_models() {
        assert!(is_cugan_file("up2x-conservative"));
        assert!(!is_cugan_file("upscaler-x2"));
    }
}
