//! Folder layout, identical to the Python version (`app_paths.py`).
//!
//! ```text
//! <app folder>/                    WorkshopArt.exe, config.json
//!   SteamWorkshopAppData/          tools downloaded on first run (ffmpeg, gifski...)
//!     temp/                        scratch space, emptied when the app closes
//!     logs/                        runtime.log
//!     models/                      Real-ESRGAN models
//!     rife/                        RIFE models
//! ```
//!
//! The app folder is the folder of the executable. `WKART_HOME` overrides it
//! (used by development builds and tests).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub app_dir: PathBuf,
    pub data_dir: PathBuf,
    pub temp_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub models_dir: PathBuf,
    pub rife_dir: PathBuf,
    pub config_file: PathBuf,
}

static PATHS: OnceLock<AppPaths> = OnceLock::new();

impl AppPaths {
    pub fn new(app_dir: &Path) -> Self {
        let data_dir = app_dir.join("SteamWorkshopAppData");
        AppPaths {
            app_dir: app_dir.to_path_buf(),
            temp_dir: data_dir.join("temp"),
            logs_dir: data_dir.join("logs"),
            models_dir: data_dir.join("models"),
            rife_dir: data_dir.join("rife"),
            config_file: app_dir.join("config.json"),
            data_dir,
        }
    }

    /// Folder of the running executable, or `WKART_HOME` when set.
    pub fn detect() -> Self {
        if let Some(home) = std::env::var_os("WKART_HOME") {
            return AppPaths::new(Path::new(&home));
        }
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
        let dir = exe
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        AppPaths::new(&dir)
    }

    /// Create the runtime folder tree (idempotent).
    pub fn ensure_dirs(&self) {
        for dir in [
            &self.data_dir,
            &self.temp_dir,
            &self.logs_dir,
            &self.models_dir,
            &self.rife_dir,
        ] {
            let _ = std::fs::create_dir_all(dir);
        }
    }

    /// `value` as an absolute path; relative paths are anchored at the app folder.
    /// Separators are normalised like pathlib (`SteamWorkshopAppData/models`
    /// reads `SteamWorkshopAppData\models` on Windows).
    pub fn resolve(&self, value: &str) -> PathBuf {
        let path = PathBuf::from(value);
        let path = if path.is_absolute() {
            path
        } else {
            self.app_dir.join(path)
        };
        path.components().collect()
    }

    /// Locate a bundled or system-installed executable (`name` without .exe).
    ///
    /// Search order: SteamWorkshopAppData/ (where the app downloads tools), the
    /// app folder (legacy layout), `_internal/` (PyInstaller layout) and PATH.
    pub fn find_tool(&self, name: &str) -> Option<PathBuf> {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        for dir in [
            self.data_dir.clone(),
            self.app_dir.clone(),
            self.app_dir.join("_internal"),
        ] {
            let candidate = dir.join(&file);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        let path_var = std::env::var_os("PATH")?;
        std::env::split_paths(&path_var)
            .map(|dir| dir.join(&file))
            .find(|candidate| candidate.is_file())
    }

    /// Create a unique working folder inside SteamWorkshopAppData/temp.
    pub fn make_temp_dir(&self, prefix: &str) -> std::io::Result<tempfile::TempDir> {
        std::fs::create_dir_all(&self.temp_dir)?;
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(&self.temp_dir)
    }
}

/// Install the folder layout for the whole process (first call wins).
pub fn init(paths: AppPaths) -> &'static AppPaths {
    PATHS.get_or_init(|| paths)
}

/// The process-wide folder layout (detected from the executable if `init` was never called).
pub fn get() -> &'static AppPaths {
    PATHS.get_or_init(AppPaths::detect)
}

#[cfg(test)]
mod tests {
    use super::AppPaths;
    use std::path::Path;

    #[test]
    #[cfg(windows)]
    fn resolve_uses_the_platform_separator_like_pathlib() {
        let paths = AppPaths::new(Path::new(r"E:\home"));
        assert_eq!(
            paths
                .resolve("SteamWorkshopAppData/models")
                .to_string_lossy(),
            r"E:\home\SteamWorkshopAppData\models"
        );
        assert_eq!(paths.resolve(r"D:/x/./y").to_string_lossy(), r"D:\x\y");
    }

    #[test]
    fn resolve_anchors_relative_paths_at_the_app_folder() {
        let paths = AppPaths::new(Path::new("home"));
        assert_eq!(paths.resolve("models"), Path::new("home").join("models"));
    }
}
