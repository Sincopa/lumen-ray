use crate::domain::errors::{BackendError, Result};
use std::path::{Path, PathBuf};

#[cfg(windows)]
pub const XRAY_BINARY: &str = "xray.exe";
#[cfg(not(windows))]
pub const XRAY_BINARY: &str = "xray";

fn error() -> BackendError {
    BackendError::new(
        "CORE_NOT_FOUND",
        "Verified bundled Xray runtime is missing or invalid",
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimePaths {
    root: PathBuf,
}

impl RuntimePaths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn xray_dir(&self) -> PathBuf {
        self.root.join("xray")
    }

    pub fn xray_binary(&self) -> PathBuf {
        self.xray_dir().join(XRAY_BINARY)
    }

    pub fn geoip_path(&self) -> PathBuf {
        self.xray_dir().join("geoip.dat")
    }

    pub fn geosite_path(&self) -> PathBuf {
        self.xray_dir().join("geosite.dat")
    }

    pub fn drivers_dir(&self) -> PathBuf {
        self.root.join("drivers")
    }

    pub fn wintun_path(&self) -> PathBuf {
        self.drivers_dir().join("wintun.dll")
    }

    pub fn licenses_dir(&self) -> PathBuf {
        self.root.join("licenses")
    }

    pub fn xray_license_path(&self) -> PathBuf {
        let modern = self.licenses_dir().join("xray.txt");
        if modern.is_file() {
            modern
        } else {
            self.licenses_dir().join("LICENSE")
        }
    }

    pub fn is_valid(&self) -> bool {
        has_runtime(&self.root) && (!cfg!(windows) || self.wintun_path().is_file())
    }
}

impl From<PathBuf> for RuntimePaths {
    fn from(root: PathBuf) -> Self {
        Self::new(root)
    }
}

impl From<&PathBuf> for RuntimePaths {
    fn from(root: &PathBuf) -> Self {
        Self::new(root.clone())
    }
}

impl From<&RuntimePaths> for RuntimePaths {
    fn from(paths: &RuntimePaths) -> Self {
        paths.clone()
    }
}

impl From<&Path> for RuntimePaths {
    fn from(root: &Path) -> Self {
        Self::new(root.to_path_buf())
    }
}

fn has_runtime(root: &Path) -> bool {
    if cfg!(target_os = "android") {
        root.join("xray").join("geosite.dat").is_file()
    } else {
        root.join("xray").join(XRAY_BINARY).is_file()
    }
}

pub fn resolve_from(base: Option<&Path>) -> Result<RuntimePaths> {
    let mut candidates = Vec::new();

    if let Some(dir) = base {
        if has_runtime(dir) {
            candidates.push(dir.to_path_buf());
        }
        let runtime_sub = dir.join("runtime");
        if has_runtime(&runtime_sub) {
            candidates.push(runtime_sub);
        }
    }

    if let Some(env_dir) = std::env::var_os("LUMEN_RUNTIME_DIR") {
        let path = PathBuf::from(env_dir);
        if has_runtime(&path) {
            candidates.push(path.clone());
        }
        let sub = path.join("runtime");
        if has_runtime(&sub) {
            candidates.push(sub);
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            #[cfg(target_os = "macos")]
            candidates.push(parent.join("..").join("Resources").join("runtime"));
            candidates.push(parent.join("runtime"));
            candidates.push(parent.join("..").join("runtime"));
            candidates.push(parent.join("..").join("..").join("runtime"));
            candidates.push(parent.join("..").join("..").join("..").join("runtime"));
            candidates.push(
                parent
                    .join("..")
                    .join("..")
                    .join("src-tauri")
                    .join("runtime"),
            );
        }
    }

    if cfg!(debug_assertions) {
        candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"));
    }

    for candidate in candidates {
        let paths = RuntimePaths::new(candidate);
        if paths.is_valid() {
            return Ok(paths);
        }
    }

    Err(error())
}

pub fn resolve() -> Result<RuntimePaths> {
    resolve_from(None)
}
