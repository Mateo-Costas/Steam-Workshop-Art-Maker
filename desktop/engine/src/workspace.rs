//! The `<name>_workshop/` folder every result is written to (`processing/base.py`).
//!
//! ```text
//! clip_workshop/
//!   convertido/   video -> GIF
//!   ai/           AI upscale
//!   mejorado/     colour enhancement
//!   interpolado/  RIFE
//!   optimizado/   size optimizer
//!   fragmentos/   final Steam parts + manifest.json
//! ```

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Value};

use crate::presets;

pub const WORKSPACE_SUFFIX: &str = "_workshop";
const PROCESSING_SUFFIXES: &[&str] = &["_AI", "_AI_4x", "_enhanced", "_opt", "_converted"];

/// Remove processing suffixes and part numbering to recover the original base name.
pub fn strip_workspace_suffix(stem: &str) -> String {
    static PART: OnceLock<Regex> = OnceLock::new();
    static ARTWORK: OnceLock<Regex> = OnceLock::new();
    let part = PART.get_or_init(|| Regex::new(r"_part_\d+$").unwrap());
    let artwork = ARTWORK.get_or_init(|| Regex::new(r"_artwork_(main|side)$").unwrap());
    let stem = part.replace(stem, "").into_owned();
    let stem = artwork.replace(&stem, "").into_owned();
    for suffix in PROCESSING_SUFFIXES {
        if let Some(base) = stem.strip_suffix(suffix) {
            return base.to_string();
        }
    }
    stem
}

pub fn stem_of(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The `<stem>_workshop/` folder, climbing up if the source already lives inside one.
pub fn workspace_root(source: &Path) -> PathBuf {
    for parent in source.ancestors().skip(1) {
        if parent
            .file_name()
            .map(|n| n.to_string_lossy().ends_with(WORKSPACE_SUFFIX))
            .unwrap_or(false)
        {
            return parent.to_path_buf();
        }
    }
    let parent = source.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!(
        "{}{WORKSPACE_SUFFIX}",
        strip_workspace_suffix(&stem_of(source))
    ))
}

/// A category subfolder inside the workspace of `source` (created).
pub fn workspace_dir(source: &Path, category: &str) -> std::io::Result<PathBuf> {
    let out = workspace_root(source).join(category);
    std::fs::create_dir_all(&out)?;
    Ok(out)
}

pub fn fragments_dir(source: &Path) -> PathBuf {
    workspace_root(source).join("fragmentos")
}

/// Fragment images (GIF, JPEG or PNG) of `source`, optionally filtered by name, sorted.
pub fn list_fragments(source: &Path, pattern: &str) -> Vec<PathBuf> {
    let dir = fragments_dir(source);
    let mut found: Vec<PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && matches!(
                    p.extension()
                        .map(|e| e.to_string_lossy().to_lowercase())
                        .as_deref(),
                    Some("gif" | "jpg" | "jpeg" | "png")
                )
                && name_of(p).contains(pattern)
        })
        .collect();
    found.sort();
    found
}

/// manifest.json of the fragments of `source` (empty object when missing or unreadable).
pub fn read_fragments_manifest(source: &Path) -> Value {
    read_manifest(&fragments_dir(source))
}

pub fn read_manifest(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join("manifest.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

/// Preset that produced a manifest; understands the operation names of older versions.
pub fn manifest_preset(manifest: &Value) -> Option<String> {
    let known = |key: &str| presets::PRESET_KEYS.contains(&key);
    if let Some(preset) = manifest
        .pointer("/parametros/preset")
        .and_then(Value::as_str)
    {
        if known(preset) {
            return Some(preset.to_string());
        }
    }
    let operation = manifest
        .get("operacion")
        .and_then(Value::as_str)
        .unwrap_or("");
    match operation {
        "fragmentar_steam" => return Some("workshop_5part".into()),
        "fragmentar_artwork_showcase" | "fragmentar_artwork_showcase_image" => {
            return Some("artwork_2part".into())
        }
        _ => {}
    }
    static OPERATION: OnceLock<Regex> = OnceLock::new();
    let re = OPERATION
        .get_or_init(|| Regex::new(r"^(?:fragmentar_)?showcase(?:_image)?_(.+)$").unwrap());
    let key = re.captures(operation)?.get(1)?.as_str();
    known(key).then(|| key.to_string())
}

/// Empty `out_dir` before a new run.
///
/// Keeps manifest.json, the names in `keep_names` and `protect` (the source
/// file, in case the user picked a file that lives in this folder).
pub fn archive_before_overwrite(out_dir: &Path, keep_names: &[String], protect: Option<&Path>) {
    let Ok(entries) = std::fs::read_dir(out_dir) else {
        return;
    };
    let protected = protect.and_then(|p| std::fs::canonicalize(p).ok());
    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(protected) = &protected {
            if std::fs::canonicalize(&path).ok().as_ref() == Some(protected) {
                continue;
            }
        }
        let result = if path.is_file() {
            let name = name_of(&path);
            if keep_names.contains(&name) || name == "manifest.json" {
                continue;
            }
            std::fs::remove_file(&path)
        } else if path.is_dir() {
            let _ = std::fs::remove_dir_all(&path);
            Ok(())
        } else {
            Ok(())
        };
        if let Err(e) = result {
            log::warn!("No se pudo limpiar {}: {e}", name_of(&path));
        }
    }
}

/// Write manifest.json describing the run that produced `out_dir`.
pub fn write_manifest(
    out_dir: &Path,
    operacion: &str,
    parametros: Value,
    archivos: &[PathBuf],
    fuente: Option<&Path>,
) {
    let files: Vec<Value> = archivos
        .iter()
        .filter(|p| p.exists())
        .map(|p| {
            let size = crate::file_size(p) as f64 / (1024.0 * 1024.0);
            json!({"nombre": name_of(p), "tamano_mb": crate::gif::py_round(size, 3)})
        })
        .collect();
    let data = json!({
        "operacion": operacion,
        "fecha": chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        "fuente": fuente.map(|p| p.display().to_string()),
        "parametros": parametros,
        "archivos": files,
    });
    let text = crate::config::to_pretty_json(&data, b"  ");
    let result = std::fs::create_dir_all(out_dir)
        .and_then(|_| std::fs::write(out_dir.join("manifest.json"), text));
    if let Err(e) = result {
        log::warn!("No se pudo escribir manifest: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_processing_suffixes() {
        assert_eq!(strip_workspace_suffix("clip_AI"), "clip");
        assert_eq!(strip_workspace_suffix("clip_part_3"), "clip");
        assert_eq!(strip_workspace_suffix("clip_artwork_side"), "clip");
        assert_eq!(strip_workspace_suffix("clip_enhanced"), "clip");
        assert_eq!(strip_workspace_suffix("clip_AI_4x"), "clip");
        assert_eq!(strip_workspace_suffix("clip"), "clip");
    }

    #[test]
    fn workspace_is_reused_from_inside() {
        let root = Path::new("C:/x/clip_workshop");
        assert_eq!(workspace_root(Path::new("C:/x/clip.gif")), root);
        assert_eq!(
            workspace_root(Path::new("C:/x/clip_workshop/ai/clip_AI.gif")),
            root
        );
        assert_eq!(workspace_root(Path::new("C:/x/clip_opt.gif")), root);
    }

    #[test]
    fn manifest_presets_including_legacy_names() {
        assert_eq!(
            manifest_preset(&json!({"parametros": {"preset": "artwork_4grid"}})).as_deref(),
            Some("artwork_4grid")
        );
        assert_eq!(
            manifest_preset(&json!({"operacion": "fragmentar_steam"})).as_deref(),
            Some("workshop_5part")
        );
        assert_eq!(
            manifest_preset(&json!({"operacion": "showcase_image_panorama_5_630"})).as_deref(),
            Some("panorama_5_630")
        );
        assert_eq!(
            manifest_preset(&json!({"operacion": "showcase_bogus"})),
            None
        );
        assert_eq!(manifest_preset(&json!({})), None);
    }

    #[test]
    fn archive_keeps_manifest_kept_names_and_source() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.gif", "b.gif", "manifest.json", "keep.gif"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        archive_before_overwrite(
            dir.path(),
            &["keep.gif".into()],
            Some(&dir.path().join("a.gif")),
        );
        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| name_of(&e.path()))
            .collect();
        left.sort();
        assert_eq!(left, ["a.gif", "keep.gif", "manifest.json"]);
    }
}
