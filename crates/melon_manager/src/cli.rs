//! Subcommands for AI agents and scripts: list, new, import, remove, open.

use std::io::Write;
use std::path::{Path, PathBuf};

use melon_core::project::{ProjectFile, config_dir};

use crate::launch::{Launch, Phase, Target};
use crate::store::{ProjectList, key, read_row};
use crate::template::{NewProject, create_project};

pub const ENGINE_ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

pub const USAGE: &str = "Usage: melon_manager [--projects-file <file>] <command>
  list [--json]
  new <name> --dir <parent> [--no-folder] [--no-git] [--open] [--json]
  import <path> [--json]
  remove <path|name>
  open <path|name>";

#[derive(Debug, PartialEq)]
pub enum Command {
    Gui,
    List {
        json: bool,
    },
    New {
        name: String,
        dir: PathBuf,
        folder: bool,
        git: bool,
        open: bool,
        json: bool,
    },
    Import {
        path: PathBuf,
        json: bool,
    },
    Remove {
        what: String,
    },
    Open {
        what: String,
    },
}

#[derive(Debug, PartialEq)]
pub struct Cli {
    pub projects_file: Option<PathBuf>,
    pub command: Command,
}

/// `ENGINE_ROOT` without `..`. Never `canonicalize`: its `\\?\` prefix would land in generated files.
pub fn engine_root() -> PathBuf {
    let abs = std::path::absolute(ENGINE_ROOT).unwrap_or_else(|_| PathBuf::from(ENGINE_ROOT));
    let mut out = PathBuf::new();
    for c in abs.components() {
        if c == std::path::Component::ParentDir {
            out.pop();
        } else {
            out.push(c);
        }
    }
    out
}

pub fn parse(args: &[String]) -> Result<Cli, String> {
    let mut projects_file = None;
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--projects-file" {
            let v = it.next().ok_or("--projects-file needs a file.")?;
            projects_file = Some(PathBuf::from(v));
        } else {
            rest.push(a.as_str());
        }
    }
    let Some((&cmd, rest)) = rest.split_first() else {
        return Ok(Cli {
            projects_file,
            command: Command::Gui,
        });
    };
    let mut flags = Vec::new();
    let mut dir = None;
    let mut positional = Vec::new();
    let mut rest = rest.iter();
    while let Some(&a) = rest.next() {
        if a == "--dir" {
            dir = Some(PathBuf::from(*rest.next().ok_or("--dir needs a folder.")?));
        } else if a.starts_with("--") {
            flags.push(a);
        } else {
            positional.push(a);
        }
    }
    let allowed: &[&str] = match cmd {
        "list" | "import" => &["--json"],
        "new" => &["--no-folder", "--no-git", "--open", "--json"],
        _ => &[],
    };
    if let Some(f) = flags.iter().find(|f| !allowed.contains(f)) {
        return Err(format!("Unknown option {f} for {cmd}."));
    }
    let flag = |f: &str| flags.contains(&f);
    let one = |what: &str| match positional.as_slice() {
        [x] => Ok((*x).to_owned()),
        _ => Err(format!("{cmd} needs exactly one {what}.")),
    };
    let command = match cmd {
        "list" if positional.is_empty() => Command::List {
            json: flag("--json"),
        },
        "list" => return Err("list takes no arguments.".into()),
        "new" => Command::New {
            name: one("name")?,
            dir: dir.take().ok_or("new needs --dir <parent>.")?,
            folder: !flag("--no-folder"),
            git: !flag("--no-git"),
            open: flag("--open"),
            json: flag("--json"),
        },
        "import" => Command::Import {
            path: one("path")?.into(),
            json: flag("--json"),
        },
        "remove" => Command::Remove {
            what: one("project")?,
        },
        "open" => Command::Open {
            what: one("project")?,
        },
        _ => return Err(format!("Unknown command {cmd}.")),
    };
    if dir.is_some() {
        return Err(format!("--dir is not an option of {cmd}."));
    }
    Ok(Cli {
        projects_file,
        command,
    })
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The entry named by a path (also a missing folder) or else a case-insensitive name.
fn resolve(list: &ProjectList, what: &str, engine_root: &Path) -> Result<usize, String> {
    let by_path: Vec<usize> = (0..list.entries.len())
        .filter(|&i| key(&list.entries[i].path) == key(Path::new(what)))
        .collect();
    let found = if by_path.is_empty() {
        let want = what.to_lowercase();
        (0..list.entries.len())
            .filter(|&i| read_row(&list.entries[i], engine_root).name.to_lowercase() == want)
            .collect()
    } else {
        by_path
    };
    match found.as_slice() {
        [i] => Ok(*i),
        [] => Err(format!("No project matches “{what}”.")),
        _ => Err(format!("“{what}” matches several projects. Use the path.")),
    }
}

fn save(list: &ProjectList, file: &Path, err: &mut dyn Write) -> bool {
    match list.save(file) {
        Ok(()) => true,
        Err(e) => {
            let _ = writeln!(err, "Cannot save the project list: {e}");
            false
        }
    }
}

fn created(name: &str, path: &Path, json: bool, out: &mut dyn Write, verb: &str) {
    let _ = if json {
        writeln!(out, "{}", serde_json::json!({ "name": name, "path": path }))
    } else {
        writeln!(out, "{verb} {name} at {}", path.display())
    };
}

pub fn run(cli: Cli, engine_root: &Path, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    if cli.command == Command::Gui {
        let _ = writeln!(err, "{USAGE}");
        return 2;
    }
    let file = cli
        .projects_file
        .unwrap_or_else(|| config_dir().join("projects.ron"));
    let (mut list, warning) = ProjectList::load(&file);
    if let Some(w) = warning {
        let _ = writeln!(err, "Warning: {w}");
    }
    match cli.command {
        Command::Gui => unreachable!(),
        Command::List { json } => {
            let rows: Vec<_> = list
                .entries
                .iter()
                .map(|e| read_row(e, engine_root))
                .collect();
            if json {
                let v: Vec<_> = rows
                    .iter()
                    .map(|r| {
                        serde_json::json!({
                            "name": r.name,
                            "path": r.entry.path,
                            "version": r.version,
                            "favourite": r.entry.favourite,
                            "last_opened": r.entry.last_opened,
                            "missing": r.missing,
                        })
                    })
                    .collect();
                let _ = writeln!(out, "{}", serde_json::Value::Array(v));
            } else {
                for r in &rows {
                    let note = if r.missing { "  (missing)" } else { "" };
                    let _ = writeln!(out, "{}  {}{note}", r.name, r.entry.path.display());
                }
            }
            0
        }
        Command::New {
            name,
            dir,
            folder,
            git,
            open,
            json,
        } => {
            let req = NewProject {
                name: name.clone(),
                parent: dir,
                create_folder: folder,
                git,
            };
            let made = match create_project(&req, engine_root) {
                Ok(m) => m,
                Err(e) => {
                    let _ = writeln!(err, "{e}");
                    return if e.starts_with(crate::template::IO_FAILURE) {
                        2
                    } else {
                        1
                    };
                }
            };
            if let Some(w) = &made.git_warning {
                let _ = writeln!(err, "Warning: {w}");
            }
            if let Err(e) = list.add(made.root.clone()) {
                let _ = writeln!(err, "{e}");
                return 1;
            }
            if !save(&list, &file, err) {
                return 2;
            }
            created(&name, &made.root, json, out, "Created");
            if open {
                let last = list.entries.len() - 1;
                return open_project(&mut list, &file, last, out, err);
            }
            0
        }
        Command::Import { path, json } => {
            let marker = match ProjectFile::load(&path) {
                Ok(m) => m,
                Err(e) => {
                    let _ = writeln!(err, "{e}");
                    return 1;
                }
            };
            if let Err(e) = list.add(path.clone()) {
                let _ = writeln!(err, "{e}");
                return 1;
            }
            if !save(&list, &file, err) {
                return 2;
            }
            let root = std::path::absolute(&path).unwrap_or(path);
            created(&marker.name, &root, json, out, "Imported");
            0
        }
        Command::Remove { what } => match resolve(&list, &what, engine_root) {
            Ok(i) => {
                let path = list.entries[i].path.clone();
                list.remove(&path);
                if save(&list, &file, err) { 0 } else { 2 }
            }
            Err(e) => {
                let _ = writeln!(err, "{e}");
                1
            }
        },
        Command::Open { what } => match resolve(&list, &what, engine_root) {
            Ok(i) => open_project(&mut list, &file, i, out, err),
            Err(e) => {
                let _ = writeln!(err, "{e}");
                1
            }
        },
    }
}

/// Runs the project's editor, echoing cargo's and the editor's lines until it exits.
fn open_project(
    list: &mut ProjectList,
    file: &Path,
    index: usize,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let path = list.entries[index].path.clone();
    if !path.is_dir() {
        let _ = writeln!(err, "Folder not found: {}", path.display());
        return 1;
    }
    let marker = match ProjectFile::load(&path) {
        Ok(m) => m,
        Err(e) => {
            let _ = writeln!(err, "{e}");
            return 1;
        }
    };
    let launched = melon_core::package::find_cargo()
        .map_err(|e| format!("{e:#}"))
        .and_then(|cargo| {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            Launch::spawn(&path, &marker.crate_name, Target::Editor, &cargo, &exe)
        });
    let mut launch = match launched {
        Ok(l) => l,
        Err(e) => {
            let _ = writeln!(err, "{e}");
            return 2;
        }
    };
    let (mut printed, mut code, mut touched) = (0, 0, false);
    loop {
        let phase = launch.poll().clone();
        let lines = launch.lines();
        let fresh = (launch.pushed() - printed).min(lines.len());
        for line in lines.iter().skip(lines.len() - fresh) {
            let _ = writeln!(out, "{line}");
        }
        printed = launch.pushed();
        match phase {
            Phase::Running if !touched => {
                touched = true;
                list.touch(&path, now());
                if !save(list, file, err) {
                    code = 2;
                }
            }
            Phase::Exited { code: c, ran } => {
                return if c == 0 && ran { code } else { 2 };
            }
            Phase::Cancelled => return 2,
            _ => {}
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("melon_cli_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Runs a command line against a projects file in `dir`: (exit, stdout, stderr).
    fn go(dir: &Path, line: &str) -> (u8, String, String) {
        let mut a = vec![
            "--projects-file".to_owned(),
            dir.join("projects.ron").to_string_lossy().into_owned(),
        ];
        a.extend(args(line));
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(parse(&a).unwrap(), &engine_root(), &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    fn new_demo(dir: &Path) {
        let line = format!("new Demo --no-git --dir {}", dir.join("games").display());
        std::fs::create_dir_all(dir.join("games")).unwrap();
        let (code, out, err) = go(dir, &line);
        assert_eq!(code, 0, "{err}");
        assert!(out.contains("Demo"), "{out}");
    }

    #[test]
    fn parse_each_command() {
        let p = |s: &str| parse(&args(s)).unwrap().command;
        assert_eq!(p(""), Command::Gui);
        assert_eq!(p("list --json"), Command::List { json: true });
        assert_eq!(
            p("new Demo --dir x --no-folder --no-git --open --json"),
            Command::New {
                name: "Demo".into(),
                dir: "x".into(),
                folder: false,
                git: false,
                open: true,
                json: true
            }
        );
        assert_eq!(
            p("new Demo --dir x"),
            Command::New {
                name: "Demo".into(),
                dir: "x".into(),
                folder: true,
                git: true,
                open: false,
                json: false
            }
        );
        assert_eq!(
            p("import some/dir"),
            Command::Import {
                path: "some/dir".into(),
                json: false
            }
        );
        assert_eq!(
            p("remove demo"),
            Command::Remove {
                what: "demo".into()
            }
        );
        assert_eq!(
            p("open demo"),
            Command::Open {
                what: "demo".into()
            }
        );
        let cli = parse(&args("--projects-file f.ron list")).unwrap();
        assert_eq!(cli.projects_file, Some("f.ron".into()));
    }

    #[test]
    fn parse_rejects_unknown() {
        for bad in [
            "frobnicate",
            "list --bogus",
            "new Demo",
            "open",
            "remove a b",
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn new_then_list_json() {
        let dir = temp("new");
        new_demo(&dir);
        let (code, out, _) = go(&dir, "list --json");
        assert_eq!(code, 0);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["name"], "Demo");
        assert_eq!(v[0]["missing"], false);
        assert_eq!(v[0]["favourite"], false);
        assert!(v[0]["path"].as_str().unwrap().ends_with("Demo"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_refuses_non_project() {
        let dir = temp("import");
        let (code, _, err) = go(&dir, &format!("import {}", dir.display()));
        assert_eq!(code, 1);
        assert!(
            err.contains("That folder has no melon.project.ron."),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_by_name() {
        let dir = temp("remove");
        new_demo(&dir);
        let (code, _, err) = go(&dir, "remove demo");
        assert_eq!(code, 0, "{err}");
        let (_, out, _) = go(&dir, "list --json");
        assert_eq!(out.trim(), "[]");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_missing_project_by_path() {
        let dir = temp("remove_missing");
        new_demo(&dir);
        let path = dir.join("games").join("Demo");
        std::fs::remove_dir_all(&path).unwrap();
        let (code, _, err) = go(&dir, &format!("remove {}", path.display()));
        assert_eq!(code, 0, "{err}");
        let (_, out, _) = go(&dir, "list --json");
        assert_eq!(out.trim(), "[]");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_exit_codes_split_user_error_and_failure() {
        let dir = temp("new_codes");
        let games = dir.join("games");
        std::fs::create_dir_all(&games).unwrap();
        let (code, _, _) = go(&dir, &format!("new fn --dir {}", games.display()));
        assert_eq!(code, 1);
        // A file where the temp folder must go: generation fails with an I/O error.
        std::fs::write(games.join(".demo.creating"), "x").unwrap();
        let (code, _, err) = go(
            &dir,
            &format!("new Demo --no-git --dir {}", games.display()),
        );
        assert_eq!(code, 2, "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ambiguous_name_is_user_error() {
        let dir = temp("ambiguous");
        new_demo(&dir);
        // A second project with the same display name, in another folder.
        let other = dir.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let (code, _, err) = go(&dir, &format!("new Demo --dir {}", other.display()));
        assert_eq!(code, 0, "{err}");
        let (code, _, err) = go(&dir, "remove demo");
        assert_eq!(code, 1);
        assert!(
            err.contains("“demo” matches several projects. Use the path."),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
