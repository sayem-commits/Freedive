use anyhow::{Context, Result};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Local storage locations for config, model weights, logs and screenshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub root: PathBuf,
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub models_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub screenshots_dir: PathBuf,
}

impl Paths {
    pub fn discover() -> Self {
        if let Some(custom) = env::var_os("FREEDIVE_HOME").map(PathBuf::from) {
            return Self::under(&custom);
        }

        // Portable mode: put an empty file named `freedive-portable.txt` beside Freedive.exe.
        if let Ok(exe) = env::current_exe() {
            if let Some(dir) = exe.parent() {
                if dir.join("freedive-portable.txt").exists() {
                    return Self::under(&dir.join("FreediveData"));
                }
            }
        }

        #[cfg(windows)]
        {
            let roaming = env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let local = env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| roaming.clone());
            let pictures = env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join("Pictures")
                .join("Freedive");
            let config_dir = roaming.join("Freedive");
            let data_dir = local.join("Freedive");
            return Self {
                root: data_dir.clone(),
                models_dir: data_dir.join("models"),
                cache_dir: data_dir.join("cache"),
                logs_dir: data_dir.join("logs"),
                config_dir,
                data_dir,
                screenshots_dir: pictures,
            };
        }

        #[cfg(not(windows))]
        {
            let base = env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
                .unwrap_or_else(|| PathBuf::from("./freedive-data"));
            Self::under(&base.join("Freedive"))
        }
    }

    /// Construct a complete directory tree below `root` (used for portable mode and tests).
    pub fn under(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            models_dir: root.join("models"),
            cache_dir: root.join("cache"),
            logs_dir: root.join("logs"),
            screenshots_dir: root.join("screenshots"),
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn instructions_file(&self) -> PathBuf {
        self.data_dir.join("instructions.txt")
    }

    pub fn log_file(&self) -> PathBuf {
        self.logs_dir.join("freedive.log")
    }

    pub fn ensure_all(&self) -> Result<()> {
        for dir in [
            &self.root,
            &self.config_dir,
            &self.data_dir,
            &self.models_dir,
            &self.cache_dir,
            &self.logs_dir,
            &self.screenshots_dir,
        ] {
            fs::create_dir_all(dir).with_context(|| format!("create folder {}", dir.display()))?;
        }
        Ok(())
    }

    pub fn load_instructions(&self) -> String {
        let raw = fs::read_to_string(self.instructions_file()).unwrap_or_default();
        truncate_utf8(raw.trim(), 4_000).to_string()
    }

    pub fn append_instruction(&self, note: &str) -> Result<String> {
        self.ensure_all()?;
        let clean = note.trim();
        anyhow::ensure!(!clean.is_empty(), "There is nothing to remember.");
        let mut current = self.load_instructions();
        if !current.is_empty() {
            current.push('\n');
        }
        current.push_str("- ");
        current.push_str(&clean.replace(['\r', '\n'], " "));
        if current.len() > 4_000 {
            let keep_from = current.len() - 3_900;
            let mut start = keep_from;
            while !current.is_char_boundary(start) {
                start += 1;
            }
            current = current[start..].to_string();
        }
        write_atomic(&self.instructions_file(), current.as_bytes())?;
        Ok(clean.to_string())
    }
}

pub fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Write a file through a sibling temporary file, then move it into place.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let tmp = path.with_extension("tmp-freedive");
    {
        use std::io::Write;
        let mut file = fs::File::create(&tmp)
            .with_context(|| format!("create temporary file {}", tmp.display()))?;
        file.write_all(bytes)?;
        file.sync_all().ok();
    }
    if let Err(err) = fs::rename(&tmp, path) {
        if path.exists() {
            // Windows refuses rename over an existing destination.
            fs::remove_file(path).with_context(|| format!("replace {}", path.display()))?;
            fs::rename(&tmp, path).with_context(|| format!("finalize {}", path.display()))?;
            return Ok(());
        }
        return Err(err).with_context(|| format!("save {}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_instructions_work_in_temp_dir() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        paths.ensure_all().unwrap();
        assert_eq!(paths.load_instructions(), "");
        paths.append_instruction("Prefer Chrome over Edge").unwrap();
        paths.append_instruction("Keep replies brief").unwrap();
        let loaded = paths.load_instructions();
        assert!(loaded.contains("Prefer Chrome"));
        assert!(loaded.contains("Keep replies brief"));
        assert_eq!(fs::read_to_string(&paths.instructions_file()).unwrap(), loaded);
    }

    #[test]
    fn atomic_replace_handles_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
    }
}
