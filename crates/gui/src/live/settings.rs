use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use vmstudio_backend_smolvm::{valid_version, LEGACY_VERSION};

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Executable {
    pub path: PathBuf,
    pub version: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub smolvm: Option<PathBuf>,
    pub version: Option<String>,
    pub executables: Vec<Executable>,
}

impl Settings {
    fn read(path: &Path) -> io::Result<Self> {
        let mut state: Self = match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e),
        };
        if state.smolvm.is_none() && state.version.is_some() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Some(path) = state.smolvm.clone() {
            let version = state
                .version
                .get_or_insert_with(|| LEGACY_VERSION.into())
                .clone();
            if !path.is_absolute() || !valid_version(&version) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            // Legacy settings did not carry an executable list.
            if state.executables.is_empty() {
                state.remember(path, &version);
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        if state
            .executables
            .iter()
            .any(|e| !e.path.is_absolute() || !valid_version(&e.version) || !seen.insert(&e.path))
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(state)
    }
    pub fn load() -> io::Result<Self> {
        Self::read(&super::settings()?)
    }
    pub fn remember(&mut self, path: PathBuf, version: &str) {
        if let Some(entry) = self.executables.iter_mut().find(|e| e.path == path) {
            version.clone_into(&mut entry.version);
        } else {
            self.executables.push(Executable {
                path,
                version: version.into(),
            });
        }
    }
    pub fn update(change: impl FnOnce(&mut Self)) -> io::Result<()> {
        static WRITER: Mutex<()> = Mutex::new(());
        let _guard = WRITER
            .lock()
            .map_err(|_| io::Error::other("settings writer unavailable"))?;
        let path = super::settings()?;
        let mut state = Self::read(&path)?;
        change(&mut state);
        fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let pending = path.with_extension("pending");
        let mut file = fs::File::create(&pending)?;
        file.write_all(&serde_json::to_vec_pretty(&state)?)?;
        file.sync_all()?;
        drop(file);
        vmstudio_journal::replace_file(&pending, &path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_settings_use_the_legacy_root_and_remember_the_path() {
        let file = std::env::temp_dir().join(format!(
            "vmstudio-settings-test-{}.json",
            std::process::id()
        ));
        let exe = std::env::current_exe().unwrap();
        fs::write(
            &file,
            serde_json::to_vec(&serde_json::json!({"smolvm":exe})).unwrap(),
        )
        .unwrap();
        let saved = Settings::read(&file).unwrap();
        fs::remove_file(file).unwrap();
        assert_eq!(saved.version.as_deref(), Some(LEGACY_VERSION));
        assert_eq!(saved.executables.len(), 1);
        assert_eq!(saved.executables[0].path, exe);
    }
}
