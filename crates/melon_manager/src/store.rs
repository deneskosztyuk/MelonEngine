//! The per-user project list (`projects.ron`) and the rows the manager shows.

use std::cmp::Ordering;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use melon_core::PlayerSettings;
use melon_core::player::LoadOutcome;
use melon_core::project::{ProjectError, ProjectFile};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Debug)]
pub enum Sort {
    #[default]
    LastOpened,
    Name,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Entry {
    pub path: PathBuf,
    pub favourite: bool,
    /// Unix seconds.
    pub last_opened: Option<u64>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ProjectList {
    pub entries: Vec<Entry>,
    pub sort: Sort,
    pub default_parent: Option<PathBuf>,
    /// Set by `load` when an unreadable file could not be backed up: `save` refuses.
    #[serde(skip)]
    pub read_only: bool,
}

fn with_suffix(file: &Path, suffix: &str) -> PathBuf {
    let mut s: OsString = file.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Identity of a path: canonical when it exists, else absolute; lowercase on Windows.
pub fn key(p: &Path) -> String {
    let c = std::fs::canonicalize(p)
        .or_else(|_| std::path::absolute(p))
        .unwrap_or_else(|_| p.to_path_buf());
    let s = c.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_string()
    }
}

impl ProjectList {
    pub fn load(file: &Path) -> (Self, Option<String>) {
        let text = match std::fs::read_to_string(file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::default(), None),
            Err(_) => return Self::broken(file),
        };
        match ron::from_str(&text) {
            Ok(list) => (list, None),
            Err(_) => Self::broken(file),
        }
    }

    /// Keeps the unreadable file as `<file>.bak` (replacing an older one). Without a backup the
    /// list is read-only, so a save never destroys the file.
    fn broken(file: &Path) -> (Self, Option<String>) {
        let bak = with_suffix(file, ".bak");
        if std::fs::rename(file, &bak).is_ok() || std::fs::copy(file, &bak).is_ok() {
            return (
                Self::default(),
                Some("Cannot read projects.ron. Starting with an empty list.".into()),
            );
        }
        (
            Self {
                read_only: true,
                ..Self::default()
            },
            Some(
                "Cannot read projects.ron, and it could not be backed up. Fix or delete it before changing the list."
                    .into(),
            ),
        )
    }

    /// Writes `<file>.tmp`, then renames it over `file`.
    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        if self.read_only {
            return Err(std::io::Error::other(
                "projects.ron could not be read or backed up",
            ));
        }
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(std::io::Error::other)?;
        let tmp = with_suffix(file, ".tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, file)
    }

    pub fn add(&mut self, path: PathBuf) -> Result<(), String> {
        let k = key(&path);
        if self.entries.iter().any(|e| key(&e.path) == k) {
            return Err("That project is already in the list.".into());
        }
        let path = std::path::absolute(&path).unwrap_or(path);
        self.entries.push(Entry {
            path,
            favourite: false,
            last_opened: None,
        });
        Ok(())
    }

    pub fn remove(&mut self, path: &Path) {
        let k = key(path);
        self.entries.retain(|e| key(&e.path) != k);
    }

    pub fn touch(&mut self, path: &Path, now: u64) {
        let k = key(path);
        for e in self.entries.iter_mut().filter(|e| key(&e.path) == k) {
            e.last_opened = Some(now);
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum EngineState {
    Same,
    Other(PathBuf),
    NotFound(PathBuf),
    Unknown,
}

#[derive(Debug)]
pub struct Row {
    pub entry: Entry,
    pub name: String,
    pub version: Option<String>,
    pub missing: bool,
    pub error: Option<String>,
    pub engine: EngineState,
}

pub fn read_row(entry: &Entry, engine_root: &Path) -> Row {
    let root = &entry.path;
    let folder = root.file_name().map_or_else(
        || root.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let loaded = if root.is_dir() {
        ProjectFile::load(root)
    } else {
        Err(ProjectError::Missing)
    };
    let (name, missing, error) = match loaded {
        Ok(f) => (f.name, false, None),
        Err(ProjectError::Missing) => (folder, true, None),
        Err(e) => (folder, false, Some(e.to_string())),
    };
    let version = if missing {
        None
    } else {
        match PlayerSettings::load(&root.join("config").join("player.ron")) {
            (s, LoadOutcome::Loaded) => Some(s.version),
            _ => None,
        }
    };
    let engine = match engine_of(root) {
        None => EngineState::Unknown,
        Some(p) if !p.exists() => EngineState::NotFound(p),
        Some(p) if key(&p) == key(engine_root) => EngineState::Same,
        Some(p) => EngineState::Other(p),
    };
    Row {
        entry: entry.clone(),
        name,
        version,
        missing,
        error,
        engine,
    }
}

/// The engine root a project's `Cargo.toml` points at through its `melon_core` path dependency.
// shortcut: line-based TOML read (single-line `melon_core = { path = "..." }`), upgrade to the
// `toml` crate if projects start hand-editing that line's shape.
pub fn engine_of(project_root: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(project_root.join("Cargo.toml")).ok()?;
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with("melon_core") && l.contains("path"))?;
    let after = &line[line.find("path")? + 4..];
    let after = &after[after.find('=')? + 1..];
    let after = &after[after.find('"')? + 1..];
    let value = after[..after.find('"')?]
        .replace(r"\\", r"\")
        .replace('\\', "/");
    let mut dep = PathBuf::from(value);
    if dep.is_relative() {
        dep = project_root.join(dep);
    }
    let mut out = PathBuf::new();
    for c in dep.parent()?.parent()?.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            c => out.push(c),
        }
    }
    Some(out)
}

pub fn visible(rows: &[Row], filter: &str, sort: Sort) -> Vec<usize> {
    let f = filter.to_lowercase();
    let mut idx: Vec<usize> = (0..rows.len())
        .filter(|&i| {
            let r = &rows[i];
            r.name.to_lowercase().contains(&f)
                || r.entry.path.to_string_lossy().to_lowercase().contains(&f)
        })
        .collect();
    idx.sort_by(|&a, &b| {
        let (a, b) = (&rows[a], &rows[b]);
        let by_name = || a.name.to_lowercase().cmp(&b.name.to_lowercase());
        b.entry
            .favourite
            .cmp(&a.entry.favourite)
            .then_with(|| match sort {
                Sort::Name => by_name(),
                // `None` sorts below `Some`, so the reversed compare puts it last.
                Sort::LastOpened => match b.entry.last_opened.cmp(&a.entry.last_opened) {
                    Ordering::Equal => by_name(),
                    o => o,
                },
            })
    });
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("melon_store_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entry(path: &str, favourite: bool, last: Option<u64>) -> Entry {
        Entry {
            path: PathBuf::from(path),
            favourite,
            last_opened: last,
        }
    }

    fn row(name: &str, path: &str, favourite: bool, last: Option<u64>) -> Row {
        Row {
            entry: entry(path, favourite, last),
            name: name.into(),
            version: None,
            missing: false,
            error: None,
            engine: EngineState::Unknown,
        }
    }

    fn project(dir: &Path, name: &str) {
        ProjectFile::new(name, "x").save(dir).unwrap();
    }

    #[test]
    fn save_load_round_trip() {
        let dir = temp("round_trip");
        let file = dir.join("projects.ron");
        let list = ProjectList {
            entries: vec![entry("C:/a", true, Some(5)), entry("C:/b", false, None)],
            sort: Sort::Name,
            default_parent: Some(PathBuf::from("C:/games")),
            read_only: false,
        };
        list.save(&file).unwrap();
        assert_eq!(ProjectList::load(&file), (list, None));
    }

    #[test]
    fn older_file_without_new_fields_loads() {
        let dir = temp("older");
        let file = dir.join("projects.ron");
        std::fs::write(&file, r#"(entries: [(path: "C:/a")])"#).unwrap();
        let (list, msg) = ProjectList::load(&file);
        assert_eq!(msg, None);
        assert_eq!(list.sort, Sort::LastOpened);
        assert_eq!(list.default_parent, None);
        assert_eq!(list.entries, vec![entry("C:/a", false, None)]);
    }

    #[test]
    fn missing_file_is_empty() {
        let dir = temp("missing_file");
        assert_eq!(
            ProjectList::load(&dir.join("projects.ron")),
            (ProjectList::default(), None)
        );
    }

    #[test]
    fn broken_file_becomes_bak() {
        let dir = temp("broken");
        let file = dir.join("projects.ron");
        std::fs::write(&file, "not ron (").unwrap();
        let (list, msg) = ProjectList::load(&file);
        assert_eq!(list, ProjectList::default());
        assert_eq!(
            msg.as_deref(),
            Some("Cannot read projects.ron. Starting with an empty list.")
        );
        assert!(dir.join("projects.ron.bak").exists());
        assert!(!file.exists());
    }

    #[test]
    fn leftover_tmp_ignored() {
        let dir = temp("leftover_tmp");
        let file = dir.join("projects.ron");
        let list = ProjectList {
            entries: vec![entry("C:/a", false, None)],
            ..Default::default()
        };
        list.save(&file).unwrap();
        std::fs::write(dir.join("projects.ron.tmp"), "junk (").unwrap();
        assert_eq!(ProjectList::load(&file), (list.clone(), None));
        list.save(&file).unwrap();
        assert!(!dir.join("projects.ron.tmp").exists());
    }

    #[test]
    fn save_leaves_no_tmp() {
        let dir = temp("no_tmp");
        let file = dir.join("sub").join("projects.ron");
        ProjectList::default().save(&file).unwrap();
        assert!(file.exists());
        assert!(!dir.join("sub").join("projects.ron.tmp").exists());
    }

    #[test]
    fn add_refuses_duplicate() {
        let dir = temp("dup");
        let mut list = ProjectList::default();
        list.add(dir.clone()).unwrap();
        let again = dir.join("..").join(dir.file_name().unwrap());
        assert_eq!(
            list.add(again.clone()),
            Err("That project is already in the list.".into())
        );
        assert_eq!(list.entries.len(), 1);
        list.touch(&again, 9);
        assert_eq!(list.entries[0].last_opened, Some(9));
        list.remove(&again);
        assert!(list.entries.is_empty());
    }

    #[test]
    fn row_turns_missing_when_folder_deleted() {
        let dir = temp("deleted").join("My Game");
        std::fs::create_dir_all(&dir).unwrap();
        project(&dir, "My Game Display");
        let e = Entry {
            path: dir.clone(),
            favourite: false,
            last_opened: None,
        };
        let r = read_row(&e, Path::new("C:/engine"));
        assert!(!r.missing);
        assert_eq!(r.name, "My Game Display");
        std::fs::remove_dir_all(&dir).unwrap();
        let r = read_row(&e, Path::new("C:/engine"));
        assert!(r.missing);
        assert_eq!(r.name, "My Game");
        assert_eq!(r.engine, EngineState::Unknown);
    }

    #[test]
    fn row_reads_name_and_version() {
        let dir = temp("name_version");
        project(&dir, "Sky Jam");
        let s = PlayerSettings {
            version: "2.3.4".into(),
            ..Default::default()
        };
        s.save(&dir.join("config").join("player.ron"), false)
            .unwrap();
        let e = Entry {
            path: dir.clone(),
            favourite: false,
            last_opened: None,
        };
        let r = read_row(&e, &dir);
        assert_eq!(r.name, "Sky Jam");
        assert_eq!(r.version.as_deref(), Some("2.3.4"));
        assert_eq!(r.error, None);

        std::fs::write(dir.join("melon.project.ron"), "junk (").unwrap();
        let r = read_row(&e, &dir);
        assert!(!r.missing);
        assert!(r.error.is_some());
    }

    #[test]
    fn engine_of_reads_path_dep() {
        let dir = temp("engine_of");
        let toml = |p: &str| {
            std::fs::write(
                dir.join("Cargo.toml"),
                format!("[dependencies]\nmelon_core = {{ path = \"{p}\" }}\n"),
            )
            .unwrap();
            engine_of(&dir)
        };
        let want = Some(PathBuf::from("C:/Engine"));
        assert_eq!(toml("C:/Engine/crates/melon_core"), want);
        assert_eq!(toml(r"C:\\Engine\\crates\\melon_core"), want);
        assert_eq!(toml("C:/Engine/x/../crates/./melon_core"), want);
        std::fs::write(dir.join("Cargo.toml"), "[dependencies]\n").unwrap();
        assert_eq!(engine_of(&dir), None);
    }

    #[test]
    fn visible_favourites_first_then_last_opened() {
        let rows = [
            row("old", "C:/1", false, Some(1)),
            row("never", "C:/2", false, None),
            row("fav", "C:/3", true, None),
            row("new", "C:/4", false, Some(9)),
            row("Alpha", "C:/5", false, None),
        ];
        assert_eq!(visible(&rows, "", Sort::LastOpened), vec![2, 3, 0, 4, 1]);
        assert_eq!(visible(&rows, "", Sort::Name), vec![2, 4, 1, 3, 0]);
    }

    #[test]
    fn visible_filters_name_and_path() {
        let rows = [
            row("Sky Jam", "C:/games/a", false, None),
            row("Other", "C:/Games/b", false, None),
            row("Third", "C:/x/c", false, None),
        ];
        assert_eq!(visible(&rows, "sky", Sort::Name), vec![0]);
        assert_eq!(visible(&rows, "GAMES", Sort::Name), vec![1, 0]);
    }

    #[test]
    fn read_only_list_never_saves() {
        let dir = temp("read_only");
        let file = dir.join("projects.ron");
        std::fs::write(&file, "keep me (").unwrap();
        let list = ProjectList {
            read_only: true,
            ..Default::default()
        };
        assert!(list.save(&file).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"keep me (");
        assert!(!dir.join("projects.ron.tmp").exists());
    }

    #[test]
    fn engine_state_same_other_not_found() {
        let base = temp("engine_state");
        let (eng, other) = (base.join("eng"), base.join("other"));
        let proj = base.join("proj");
        for d in [&eng, &other, &proj] {
            std::fs::create_dir_all(d).unwrap();
        }
        project(&proj, "P");
        let e = Entry {
            path: proj.clone(),
            favourite: false,
            last_opened: None,
        };
        let state = |engine: &Path| {
            let core = engine.join("crates").join("melon_core");
            let p = core.to_string_lossy().replace('\\', "/");
            std::fs::write(
                proj.join("Cargo.toml"),
                format!(
                    "[dependencies]
melon_core = {{ path = \"{p}\" }}
"
                ),
            )
            .unwrap();
            read_row(&e, &eng).engine
        };
        assert_eq!(state(&eng), EngineState::Same);
        assert_eq!(state(&other), EngineState::Other(other.clone()));
        let gone = base.join("gone");
        assert_eq!(state(&gone), EngineState::NotFound(gone.clone()));
    }
}
