use std::path::{Path, PathBuf};

const KEYWORDS: &[&str] = &[
    "as",
    "break",
    "const",
    "continue",
    "crate",
    "else",
    "enum",
    "extern",
    "false",
    "fn",
    "for",
    "if",
    "impl",
    "in",
    "let",
    "loop",
    "match",
    "mod",
    "move",
    "mut",
    "pub",
    "ref",
    "return",
    "self",
    "static",
    "struct",
    "super",
    "trait",
    "true",
    "type",
    "unsafe",
    "use",
    "where",
    "while",
    "async",
    "await",
    "dyn",
    "gen",
    "abstract",
    "become",
    "box",
    "do",
    "final",
    "macro",
    "override",
    "priv",
    "typeof",
    "unsized",
    "virtual",
    "yield",
    "try",
    "std",
    "core",
    "alloc",
    "test",
    "proc_macro",
];

const WINDOWS_RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

const MAX_NAME_CHARS: usize = 40;
const MAX_PATH_CHARS: usize = 200;

/// Dependency keys of the generated workspace (`tracing`, `embed_resource`, ...), as crate names.
/// A project crate of the same name would be a duplicate key in its `Cargo.toml`.
fn template_dependency_names() -> Vec<String> {
    include_str!("../template/Cargo.toml")
        .split("[workspace.dependencies]")
        .nth(1)
        .and_then(|t| t.split("\n[").next())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, _)| k.trim()))
        .filter(|k| !k.is_empty() && !k.contains("{{"))
        .map(|k| k.replace('-', "_"))
        .collect()
}

/// Checks a project name; returns its crate name (lowercase, `-` -> `_`).
pub fn validate_name(name: &str) -> Result<String, String> {
    if name.is_empty() {
        return Err("Enter a name.".into());
    }
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err("Start the name with a letter.".into());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("Use only letters, digits, - and _.".into());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err("Keep the name under 40 characters.".into());
    }
    let crate_name = name.to_ascii_lowercase().replace('-', "_");
    if KEYWORDS.contains(&crate_name.as_str())
        || template_dependency_names().contains(&crate_name)
        || crate_name == "melon"
        || crate_name.starts_with("melon_")
    {
        return Err(format!("“{name}” is reserved. Pick another name."));
    }
    if WINDOWS_RESERVED.contains(&crate_name.as_str()) {
        return Err(format!(
            "“{name}” is not allowed as a folder name on Windows."
        ));
    }
    Ok(crate_name)
}

/// The project folder: `parent/name`, or `parent` itself when `create_folder` is off.
pub fn target_dir(parent: &Path, name: &str, create_folder: bool) -> PathBuf {
    if create_folder {
        parent.join(name)
    } else {
        parent.to_path_buf()
    }
}

/// Checks the target folder, first failure wins.
pub fn validate_location(target: &Path, engine_root: &Path) -> Result<(), String> {
    check_location(target, engine_root, false)
}

/// Like `validate_location`, but a missing parent is fine (the caller makes it); every other rule applies.
pub fn validate_location_creating_parent(target: &Path, engine_root: &Path) -> Result<(), String> {
    check_location(target, engine_root, true)
}

fn check_location(
    target: &Path,
    engine_root: &Path,
    parent_may_be_missing: bool,
) -> Result<(), String> {
    if !parent_may_be_missing && !target.parent().is_some_and(Path::is_dir) {
        return Err("That folder does not exist.".into());
    }
    let not_empty = match target.read_dir() {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => target.exists(),
    };
    if not_empty {
        return Err(format!(
            "“{}” already exists and is not empty.",
            target.display()
        ));
    }
    if is_inside(target, engine_root) {
        return Err(format!(
            "Do not create projects inside the engine folder ({}).",
            engine_root.display()
        ));
    }
    if target.to_string_lossy().chars().count() > MAX_PATH_CHARS {
        return Err("The path is too long for Windows build tools.".into());
    }
    Ok(())
}

// Lowercased component prefix on every platform; no canonicalize, the target may not exist.
fn is_inside(target: &Path, root: &Path) -> bool {
    let parts = |p: &Path| -> Vec<String> {
        let p = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    parts(target).starts_with(&parts(root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("melon_validate_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn name_err(n: &str) -> String {
        validate_name(n).unwrap_err()
    }

    #[test]
    fn name_ok_and_crate_name() {
        assert_eq!(validate_name("Sky-Jam"), Ok("sky_jam".to_string()));
    }

    #[test]
    fn name_empty() {
        assert_eq!(name_err(""), "Enter a name.");
    }

    #[test]
    fn name_starts_with_letter() {
        assert_eq!(name_err("1abc"), "Start the name with a letter.");
        assert_eq!(name_err("_abc"), "Start the name with a letter.");
    }

    #[test]
    fn name_charset() {
        assert_eq!(name_err("a b"), "Use only letters, digits, - and _.");
        assert_eq!(name_err("aé"), "Use only letters, digits, - and _.");
    }

    #[test]
    fn name_length() {
        assert_eq!(
            name_err(&"a".repeat(41)),
            "Keep the name under 40 characters."
        );
        assert!(validate_name(&"a".repeat(40)).is_ok());
    }

    #[test]
    fn name_reserved() {
        let m = |n: &str| format!("“{n}” is reserved. Pick another name.");
        for n in [
            "fn",
            "Self",
            "try",
            "std",
            "core",
            "alloc",
            "test",
            "proc_macro",
            "melon",
            "melon_x",
            "Melon-Y",
        ] {
            assert_eq!(name_err(n), m(n), "{n}");
        }
    }

    #[test]
    fn name_clashing_with_template_dependency_is_reserved() {
        for n in ["tracing", "embed_resource", "Embed-Resource"] {
            assert_eq!(
                name_err(n),
                format!("“{n}” is reserved. Pick another name.")
            );
        }
    }

    #[test]
    fn name_windows_reserved() {
        for n in ["nul", "CON", "Com1", "lpt9"] {
            assert_eq!(
                name_err(n),
                format!("“{n}” is not allowed as a folder name on Windows.")
            );
        }
        assert!(validate_name("com0").is_ok());
    }

    #[test]
    fn target_dir_modes() {
        let p = Path::new("x");
        assert_eq!(target_dir(p, "a", true), p.join("a"));
        assert_eq!(target_dir(p, "a", false), p);
    }

    #[test]
    fn location_parent_missing() {
        let d = tmp("parent");
        let t = d.join("nope").join("proj");
        assert_eq!(
            validate_location(&t, &d.join("eng")),
            Err("That folder does not exist.".into())
        );
    }

    #[test]
    fn location_empty_and_missing_ok() {
        let d = tmp("empty");
        let eng = d.join("eng");
        let e = d.join("e");
        fs::create_dir(&e).unwrap();
        assert_eq!(validate_location(&e, &eng), Ok(()));
        assert_eq!(validate_location(&d.join("new"), &eng), Ok(()));
    }

    #[test]
    fn location_not_empty() {
        let d = tmp("full");
        let e = d.join("e");
        fs::create_dir(&e).unwrap();
        fs::write(e.join("f"), "x").unwrap();
        assert_eq!(
            validate_location(&e, &d.join("eng")),
            Err(format!(
                "“{}” already exists and is not empty.",
                e.display()
            ))
        );
        let f = d.join("file");
        fs::write(&f, "x").unwrap();
        assert!(validate_location(&f, &d.join("eng")).is_err());
    }

    #[test]
    fn location_inside_engine() {
        let d = tmp("engine");
        let t = d.join("Sub");
        let msg = format!(
            "Do not create projects inside the engine folder ({}).",
            d.display()
        );
        assert_eq!(validate_location(&t, &d), Err(msg));
        let upper = PathBuf::from(d.to_string_lossy().to_uppercase());
        assert_eq!(
            validate_location(&t, &upper),
            Err(format!(
                "Do not create projects inside the engine folder ({}).",
                upper.display()
            ))
        );
        assert_eq!(validate_location(&d.join("a"), &d.join("ab")), Ok(()));
    }

    #[test]
    fn location_too_long() {
        let d = tmp("long");
        let base = d.to_string_lossy().chars().count() + 1;
        let t = d.join("a".repeat(201 - base));
        assert_eq!(t.to_string_lossy().chars().count(), 201);
        assert_eq!(
            validate_location(&t, &d.join("eng")),
            Err("The path is too long for Windows build tools.".into())
        );
        let ok = d.join("a".repeat(200 - base));
        assert_eq!(validate_location(&ok, &d.join("eng")), Ok(()));
    }
}
