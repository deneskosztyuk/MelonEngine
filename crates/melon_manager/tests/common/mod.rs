#![allow(dead_code)] // each test binary uses a part

use std::path::{Path, PathBuf};

use melon_manager::cli::engine_root;
use melon_manager::template::{NewProject, create_project};

/// Generates a project under a parent folder whose name has a space and an
/// accent (the paths real users have). Returns (parent, project root).
pub fn generate(tag: &str, name: &str) -> (PathBuf, PathBuf) {
    let parent = std::env::temp_dir().join(format!("melon é {tag} {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    std::fs::create_dir_all(&parent).unwrap();
    let req = NewProject {
        name: name.into(),
        parent: parent.clone(),
        create_folder: true,
        git: false,
    };
    let made = create_project(&req, &engine_root()).expect("project is generated");
    (parent, made.root)
}

pub fn target_dir() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../target/project-test"
    ))
}
