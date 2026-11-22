//! Generates a new game project: its own cargo workspace (game, editor and
//! player crates depending on the engine by path) plus the project content.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use melon_core::bevy_ecs::world::World;
use melon_core::project::ProjectFile;
use melon_core::{
    AssetRef, AssetServer, Core, Handle, Model, Name, PlayerSettings, PointLight, Transform,
    WorldEnvironment, scene,
};
use melon_editor::{asset_db, asset_ops};

use crate::validate::{target_dir, validate_location, validate_name};

pub struct NewProject {
    pub name: String,
    pub parent: PathBuf,
    pub create_folder: bool,
    pub git: bool,
}

#[derive(Debug)]
pub struct Created {
    pub root: PathBuf,
    pub git_warning: Option<String>,
}

const ICON_RC: &str = include_str!("../template/editor/icon.rc");

/// Start of the error text of a disk failure (the CLI exits 2 for it, 1 for a validation error).
pub const IO_FAILURE: &str = "Could not create the project:";

/// Writes the project into `<parent>/.<crate>.creating`, then moves it to its
/// place; any failure removes the temp folder.
pub fn create_project(req: &NewProject, engine_root: &Path) -> Result<Created, String> {
    let crate_name = validate_name(&req.name)?;
    let target = target_dir(&req.parent, &req.name, req.create_folder);
    validate_location(&target, engine_root)?;

    let temp = req.parent.join(format!(".{crate_name}.creating"));
    let _ = std::fs::remove_dir_all(&temp);
    let result =
        generate(&temp, &req.name, &crate_name, engine_root).and_then(|()| install(&temp, &target));
    let _ = std::fs::remove_dir_all(&temp);
    result.map_err(|e| format!("{IO_FAILURE} {e:#}"))?;
    let git_warning = if req.git { init_git(&target) } else { None };
    Ok(Created {
        root: target,
        git_warning,
    })
}

/// Forward slashes: valid inside a TOML basic string on every platform.
fn forward(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn write(root: &Path, rel: &str, text: &str) -> Result<()> {
    let file = root.join(rel);
    std::fs::create_dir_all(file.parent().expect("relative file has a parent"))?;
    std::fs::write(&file, text).with_context(|| format!("writing {}", file.display()))
}

fn generate(root: &Path, name: &str, krate: &str, engine_root: &Path) -> Result<()> {
    let engine = forward(engine_root);
    let files = [
        (
            "Cargo.toml".to_owned(),
            include_str!("../template/Cargo.toml"),
        ),
        (
            "AGENTS.md".to_owned(),
            include_str!("../template/AGENTS.md"),
        ),
        ("justfile".to_owned(), include_str!("../template/justfile")),
        (
            ".gitignore".to_owned(),
            include_str!("../template/gitignore"),
        ),
        (
            format!("crates/{krate}/Cargo.toml"),
            include_str!("../template/game/Cargo.toml"),
        ),
        (
            format!("crates/{krate}/src/lib.rs"),
            include_str!("../template/game/lib.rs"),
        ),
        (
            format!("crates/{krate}_editor/Cargo.toml"),
            include_str!("../template/editor/Cargo.toml"),
        ),
        (
            format!("crates/{krate}_editor/src/main.rs"),
            include_str!("../template/editor/main.rs"),
        ),
        (
            format!("crates/{krate}_editor/src/lib.rs"),
            include_str!("../template/editor/lib.rs"),
        ),
        (
            format!("crates/{krate}_editor/build.rs"),
            include_str!("../template/editor/build.rs"),
        ),
        (format!("crates/{krate}_editor/icon.rc"), ICON_RC),
        (
            format!("crates/{krate}_player/Cargo.toml"),
            include_str!("../template/player/Cargo.toml"),
        ),
        (
            format!("crates/{krate}_player/src/main.rs"),
            include_str!("../template/player/main.rs"),
        ),
        (
            format!("crates/{krate}_player/build.rs"),
            include_str!("../template/player/build.rs"),
        ),
        (format!("crates/{krate}_player/icon.rc"), ICON_RC),
    ];
    for (rel, text) in &files {
        let text = text
            .replace("{{crate}}", krate)
            .replace("{{name}}", name)
            .replace("{{engine}}", &engine);
        write(root, rel, &text)?;
    }

    let ico = engine_root.join("assets/branding/melon-engine.ico");
    for bin in ["editor", "player"] {
        let to = root.join(format!("crates/{krate}_{bin}/melon-engine.ico"));
        std::fs::copy(&ico, &to).with_context(|| format!("copying {}", ico.display()))?;
    }
    let lock = engine_root.join("Cargo.lock");
    if lock.is_file() {
        std::fs::copy(&lock, root.join("Cargo.lock")).context("copying Cargo.lock")?;
    }

    ProjectFile::new(name, krate).save(root)?;
    PlayerSettings {
        game_name: name.to_owned(),
        startup_scene: "assets/scenes/main.ron".to_owned(),
        ..PlayerSettings::default()
    }
    .save(&root.join("config/player.ron"), false)?;
    write_content(root)
}

/// The default environment, the starting scene and every `.meta`.
fn write_content(root: &Path) -> Result<()> {
    let mut world = Core::new().world;
    world.insert_resource(AssetServer::new(root.to_path_buf()));
    asset_ops::ensure_default_environment(&mut world.resource_mut::<AssetServer>(), root)?;
    spawn_main_scene(&mut world);
    std::fs::create_dir_all(root.join("assets/scenes"))?;
    scene::save_scene(&mut world, &root.join("assets/scenes/main.ron"))?;
    asset_db::reconcile(&mut world.resource_mut::<AssetServer>());
    Ok(())
}

/// The camera is a resource, not a scene entity, so the fourth entity is a light.
fn spawn_main_scene(world: &mut World) {
    let reference = AssetRef::for_path(
        world.resource::<AssetServer>(),
        asset_ops::DEFAULT_ENVIRONMENT,
    );
    let cube: Handle<Model> = world.resource_mut::<AssetServer>().load("builtin:cube");
    world.spawn((
        Name("World Environment".into()),
        Transform::default(),
        WorldEnvironment {
            environment: reference,
        },
    ));
    let mut ground = Transform::from_translation([0.0, -0.25, 0.0].into());
    ground.scale = [20.0, 0.5, 20.0].into();
    world.spawn((Name("Ground".into()), ground, cube));
    world.spawn((
        Name("Cube".into()),
        Transform::from_translation([0.0, 0.5, 0.0].into()),
        cube,
    ));
    world.spawn((
        Name("Point Light".into()),
        Transform::from_translation([0.0, 3.0, 0.0].into()),
        PointLight::default(),
    ));
}

/// Renames the temp folder to `target`, or, when `target` exists (empty),
/// moves the entries into it one by one and undoes that on failure.
fn install(temp: &Path, target: &Path) -> Result<()> {
    if !target.exists() {
        return std::fs::rename(temp, target).context("moving the project into place");
    }
    let mut moved = Vec::new();
    for entry in std::fs::read_dir(temp)? {
        let entry = entry?;
        let to = target.join(entry.file_name());
        if let Err(e) = std::fs::rename(entry.path(), &to) {
            for done in moved {
                let _ = std::fs::remove_dir_all(&done).or_else(|_| std::fs::remove_file(&done));
            }
            return Err(e).context("moving the project into place");
        }
        moved.push(to);
    }
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> Option<std::process::Output> {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
}

/// Whether `git` runs; the New project dialog warns when it does not.
pub fn git_available() -> bool {
    git(Path::new("."), &["--version"]).is_some()
}

/// Never changes git config; no commit without a configured `user.name`.
fn init_git(dir: &Path) -> Option<String> {
    if git(dir, &["--version"]).is_none() {
        return Some("git was not found. The project is created without a repository.".into());
    }
    if git(dir, &["init"]).is_none() {
        return Some("git init failed. The project is created without a repository.".into());
    }
    let has_user =
        git(dir, &["config", "user.name"]).is_some_and(|o| !o.stdout.trim_ascii().is_empty());
    if has_user
        && (git(dir, &["add", "-A"]).is_none()
            || git(dir, &["commit", "-m", "chore: new MelonEngine project"]).is_none())
    {
        return Some("The first git commit failed. The repository is empty.".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use melon_core::project::PROJECT_FILE;

    const ENGINE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("melon_tpl_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A stand-in engine folder: a lock file and the icon.
    fn fake_engine(base: &Path, folder: &str) -> PathBuf {
        let engine = base.join(folder);
        std::fs::create_dir_all(engine.join("assets/branding")).unwrap();
        std::fs::write(engine.join("assets/branding/melon-engine.ico"), b"ico").unwrap();
        std::fs::write(engine.join("Cargo.lock"), b"# lock\n").unwrap();
        engine
    }

    fn req(parent: &Path, name: &str) -> NewProject {
        NewProject {
            name: name.into(),
            parent: parent.into(),
            create_folder: true,
            git: false,
        }
    }

    /// Every generated text file but the justfile (its own `{{out}}`) is filled in.
    fn assert_no_placeholders(dir: &Path) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                assert_no_placeholders(&path);
            } else if let Ok(text) = std::fs::read_to_string(&path)
                && path.file_name().is_some_and(|n| n != "justfile")
            {
                assert!(!text.contains("{{"), "placeholder in {}", path.display());
            }
        }
    }

    #[test]
    fn creates_expected_files() {
        let base = temp("files");
        let engine = fake_engine(&base, "engine");
        let made = create_project(&req(&base, "Sky-Jam"), &engine).unwrap();
        assert_eq!(made.root, base.join("Sky-Jam"));
        for rel in [
            "Cargo.toml",
            "Cargo.lock",
            "AGENTS.md",
            "justfile",
            ".gitignore",
            "melon.project.ron",
            "config/player.ron",
            "assets/environments/default.env",
            "assets/environments/default.env.meta",
            "assets/scenes/main.ron",
            "assets/scenes/main.ron.meta",
            "crates/sky_jam/Cargo.toml",
            "crates/sky_jam/src/lib.rs",
            "crates/sky_jam_editor/Cargo.toml",
            "crates/sky_jam_editor/src/main.rs",
            "crates/sky_jam_editor/src/lib.rs",
            "crates/sky_jam_editor/build.rs",
            "crates/sky_jam_editor/icon.rc",
            "crates/sky_jam_editor/melon-engine.ico",
            "crates/sky_jam_player/Cargo.toml",
            "crates/sky_jam_player/src/main.rs",
            "crates/sky_jam_player/build.rs",
            "crates/sky_jam_player/icon.rc",
            "crates/sky_jam_player/melon-engine.ico",
        ] {
            assert!(made.root.join(rel).is_file(), "missing {rel}");
        }
        let file = ProjectFile::load(&made.root).unwrap();
        assert_eq!(file.crate_name, "sky_jam");
        assert_eq!(file.name, "Sky-Jam");
        assert!(made.root.join(PROJECT_FILE).is_file());
        assert!(made.git_warning.is_none());
        assert_no_placeholders(&made.root);
    }

    #[test]
    fn cargo_toml_has_forward_slash_engine_paths() {
        let base = temp("slashes");
        let engine = fake_engine(&base, "Eng ine/Mélon");
        let made = create_project(&req(&base, "demo"), &engine).unwrap();
        let toml = std::fs::read_to_string(made.root.join("Cargo.toml")).unwrap();
        let expected = format!("path = \"{}/crates/melon_core\"", forward(&engine));
        assert!(toml.contains(&expected), "{toml}");
        assert!(!toml.contains('\\'));
    }

    #[test]
    fn generates_under_space_and_non_ascii_parent() {
        let base = temp("nonascii");
        let engine = fake_engine(&base, "engine");
        let parent = base.join("Dénes Games");
        std::fs::create_dir_all(&parent).unwrap();
        let made = create_project(&req(&parent, "demo"), &engine).unwrap();
        assert!(made.root.join("assets/scenes/main.ron").is_file());
        assert!(!parent.join(".demo.creating").exists());
    }

    #[test]
    fn scene_loads() {
        let base = temp("scene");
        let engine = fake_engine(&base, "engine");
        let made = create_project(&req(&base, "demo"), &engine).unwrap();
        let server = AssetServer::new(made.root.clone());
        let data = scene::read_scene_asset(&server, "assets/scenes/main.ron").unwrap();
        assert_eq!(data.entities.len(), 4);
        assert_eq!(data.version, scene::SCENE_VERSION);
    }

    #[test]
    fn player_ron_points_at_main_scene() {
        let base = temp("player");
        let engine = fake_engine(&base, "engine");
        let made = create_project(&req(&base, "Sky-Jam"), &engine).unwrap();
        let (settings, _) = PlayerSettings::load(&made.root.join("config/player.ron"));
        assert_eq!(settings.game_name, "Sky-Jam");
        assert_eq!(settings.startup_scene, "assets/scenes/main.ron");
    }

    #[test]
    fn failure_leaves_nothing() {
        let base = temp("fail");
        let engine = fake_engine(&base, "engine");
        // Name collision: the target holds a file.
        std::fs::create_dir_all(base.join("demo")).unwrap();
        std::fs::write(base.join("demo/x"), b"x").unwrap();
        assert!(create_project(&req(&base, "demo"), &engine).is_err());
        assert!(!base.join(".demo.creating").exists());
        // A failure while generating (no icon in the engine) leaves no target either.
        std::fs::remove_file(engine.join("assets/branding/melon-engine.ico")).unwrap();
        let err = create_project(&req(&base, "other"), &engine).unwrap_err();
        assert!(err.starts_with("Could not create the project: "), "{err}");
        assert!(!base.join("other").exists());
        assert!(!base.join(".other.creating").exists());
    }

    #[test]
    fn no_folder_mode_fills_empty_dir() {
        let base = temp("nofolder");
        let engine = fake_engine(&base, "engine");
        let parent = base.join("mine");
        std::fs::create_dir_all(&parent).unwrap();
        let mut r = req(&parent, "demo");
        r.create_folder = false;
        let made = create_project(&r, &engine).unwrap();
        assert_eq!(made.root, parent);
        assert!(parent.join("melon.project.ron").is_file());
        assert!(parent.join("crates/demo/src/lib.rs").is_file());
        assert!(!parent.join(".demo.creating").exists());
    }

    #[test]
    fn git_init_when_available() {
        if git(Path::new("."), &["--version"]).is_none() {
            return;
        }
        let base = temp("git");
        let engine = fake_engine(&base, "engine");
        let mut r = req(&base, "demo");
        r.git = true;
        let made = create_project(&r, &engine).unwrap();
        assert!(made.root.join(".git").exists());
    }

    #[test]
    fn template_versions_match_engine() {
        let base = temp("versions");
        let engine = fake_engine(&base, "engine");
        let made = create_project(&req(&base, "demo"), &engine).unwrap();
        let generated = std::fs::read_to_string(made.root.join("Cargo.toml")).unwrap();
        let real = std::fs::read_to_string(Path::new(ENGINE).join("Cargo.toml")).unwrap();
        let section = generated
            .split("[workspace.dependencies]")
            .nth(1)
            .unwrap()
            .split("\n[")
            .next()
            .unwrap();
        let external: Vec<&str> = section
            .lines()
            .filter(|l| l.contains(" = ") && !l.contains("path ="))
            .collect();
        assert!(!external.is_empty());
        for line in external {
            assert!(
                real.lines().any(|l| l == line),
                "engine Cargo.toml has no line `{line}`"
            );
        }
        for table in ["[workspace.lints.clippy]", "[workspace.lints.rust]"] {
            let rules = |text: &str| -> Vec<String> {
                text.split(table)
                    .nth(1)
                    .unwrap()
                    .lines()
                    .filter(|l| l.contains(" = {"))
                    .map(str::to_owned)
                    .collect()
            };
            assert_eq!(rules(&generated)[..1], rules(&real)[..1], "{table}");
        }
    }
}
