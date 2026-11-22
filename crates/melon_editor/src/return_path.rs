//! Where the editor goes after it exits: back to the project manager.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub enum ReturnAction {
    /// The manager that started this editor is waiting: just exit.
    Exit,
    /// Started by hand: start this manager exe, then exit.
    Spawn(PathBuf),
    /// No manager known: exit and say why.
    ExitWithWarning(String),
}

/// `manager_env` is `MELON_MANAGER_EXE`; `path_file` is `manager_path.txt`.
pub fn return_action(manager_env: Option<OsString>, path_file: &Path) -> ReturnAction {
    if manager_env.is_some() {
        return ReturnAction::Exit;
    }
    if let Ok(text) = std::fs::read_to_string(path_file) {
        let exe = PathBuf::from(text.trim());
        if !text.trim().is_empty() && exe.is_file() {
            return ReturnAction::Spawn(exe);
        }
    }
    ReturnAction::ExitWithWarning(
        "No project manager found: start melon_manager to pick a project.".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("melon_return_{name}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn warning() -> ReturnAction {
        ReturnAction::ExitWithWarning(
            "No project manager found: start melon_manager to pick a project.".into(),
        )
    }

    #[test]
    fn env_set_exits() {
        let d = dir("env");
        assert_eq!(
            return_action(Some("x.exe".into()), &d.join("none.txt")),
            ReturnAction::Exit
        );
    }

    #[test]
    fn path_file_spawns() {
        let d = dir("spawn");
        let exe = d.join("manager.exe");
        std::fs::write(&exe, "").unwrap();
        let file = d.join("manager_path.txt");
        std::fs::write(&file, format!("  {}\r\n", exe.display())).unwrap();
        assert_eq!(return_action(None, &file), ReturnAction::Spawn(exe));
    }

    #[test]
    fn nothing_warns() {
        let d = dir("nothing");
        assert_eq!(return_action(None, &d.join("none.txt")), warning());
    }

    #[test]
    fn empty_path_file_warns() {
        let d = dir("empty");
        let file = d.join("manager_path.txt");
        std::fs::write(&file, " \n").unwrap();
        assert_eq!(return_action(None, &file), warning());
    }

    #[test]
    fn missing_exe_warns() {
        let d = dir("missing");
        let file = d.join("manager_path.txt");
        std::fs::write(&file, d.join("gone.exe").display().to_string()).unwrap();
        assert_eq!(return_action(None, &file), warning());
    }
}
