//! Settings files: TOML in the user config directory, written atomically.

use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// `$XDG_CONFIG_HOME/load-scope` (or the platform equivalent).
pub fn config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("load-scope"))
}

/// `$XDG_DATA_HOME/load-scope` (or the platform equivalent): recorded runs live here.
pub fn data_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("load-scope"))
}

#[derive(Debug)]
pub enum LoadError {
    Io(io::Error),
    Parse(toml::de::Error),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Io(e) => write!(f, "cannot read settings: {e}"),
            LoadError::Parse(e) => write!(f, "invalid settings: {e}"),
        }
    }
}

/// Reads `path`, or returns `T::default()` when it does not exist yet.
pub fn load<T: DeserializeOwned + Default>(path: &Path) -> Result<T, LoadError> {
    match fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(LoadError::Parse),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(LoadError::Io(e)),
    }
}

/// Writes through a temporary file and rename, so a crash never leaves a truncated file.
pub fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let text = toml::to_string_pretty(value).map_err(io::Error::other)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Prefs {
        mode: String,
        size: u32,
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("load-scope-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn round_trips_and_defaults_when_missing() {
        let path = temp_dir("rt").join("nested/settings.toml");
        assert_eq!(load::<Prefs>(&path).unwrap(), Prefs::default());
        let prefs = Prefs {
            mode: "dark".into(),
            size: 3,
        };
        save(&path, &prefs).unwrap();
        assert_eq!(load::<Prefs>(&path).unwrap(), prefs);
        assert!(!path.with_extension("toml.tmp").exists());
    }

    #[test]
    fn corrupt_file_is_an_error_not_a_silent_default() {
        let dir = temp_dir("bad");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.toml");
        fs::write(&path, "mode = [").unwrap();
        assert!(matches!(load::<Prefs>(&path), Err(LoadError::Parse(_))));
    }
}
