//! The project marker file `melon.project.ron`, and the per-user config folder.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const PROJECT_FILE: &str = "melon.project.ron";
pub const PROJECT_FORMAT: u32 = 1;
pub const MANAGER_PATH_FILE: &str = "manager_path.txt";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ProjectFile {
    pub format: u32,
    pub name: String,
    pub crate_name: String,
}

#[derive(Debug, PartialEq)]
pub enum ProjectError {
    Missing,
    Broken(String),
    NewerFormat(u32),
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(f, "That folder has no {PROJECT_FILE}."),
            Self::Broken(m) => write!(f, "{PROJECT_FILE} cannot be read: {m}"),
            Self::NewerFormat(n) => write!(
                f,
                "This project needs a newer engine (project format {n}, engine {PROJECT_FORMAT})."
            ),
        }
    }
}

impl ProjectFile {
    pub fn new(name: &str, crate_name: &str) -> Self {
        Self {
            format: PROJECT_FORMAT,
            name: name.to_owned(),
            crate_name: crate_name.to_owned(),
        }
    }

    pub fn load(root: &Path) -> Result<Self, ProjectError> {
        let text = match std::fs::read_to_string(root.join(PROJECT_FILE)) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(ProjectError::Missing);
            }
            Err(e) => return Err(ProjectError::Broken(e.to_string())),
        };
        let file: Self = ron::from_str(&text).map_err(|e| ProjectError::Broken(e.to_string()))?;
        if file.format > PROJECT_FORMAT {
            return Err(ProjectError::NewerFormat(file.format));
        }
        Ok(file)
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(std::io::Error::other)?;
        std::fs::write(root.join(PROJECT_FILE), text)
    }

    pub fn editor_crate(&self) -> String {
        format!("{}_editor", self.crate_name)
    }

    pub fn player_crate(&self) -> String {
        format!("{}_player", self.crate_name)
    }
}

/// Per-user folder shared by the manager and the editor. Not created here.
pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    base.join("MelonEngine")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("melon_project_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn round_trips() {
        let dir = temp("round");
        let file = ProjectFile::new("Sky Jam", "sky_jam");
        file.save(&dir).unwrap();
        assert_eq!(ProjectFile::load(&dir), Ok(file.clone()));
        assert_eq!(file.editor_crate(), "sky_jam_editor");
        assert_eq!(file.player_crate(), "sky_jam_player");
    }

    #[test]
    fn missing_file_is_missing() {
        assert_eq!(
            ProjectFile::load(&temp("missing")),
            Err(ProjectError::Missing)
        );
    }

    #[test]
    fn newer_format_refused() {
        let dir = temp("newer");
        std::fs::write(
            dir.join(PROJECT_FILE),
            r#"(format: 2, name: "a", crate_name: "a")"#,
        )
        .unwrap();
        assert_eq!(ProjectFile::load(&dir), Err(ProjectError::NewerFormat(2)));
    }

    #[test]
    fn broken_file_reports() {
        let dir = temp("broken");
        std::fs::write(dir.join(PROJECT_FILE), "(nope").unwrap();
        assert!(matches!(
            ProjectFile::load(&dir),
            Err(ProjectError::Broken(_))
        ));
    }

    #[test]
    fn config_dir_ends_with_melon_engine() {
        assert!(config_dir().ends_with("MelonEngine"));
    }
}
