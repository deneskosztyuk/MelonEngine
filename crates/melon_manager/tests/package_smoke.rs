//! End to end: build the player of a generated project, package it, run the
//! packaged game for 30 frames and check it loads its startup scene and exits 0.
//! Needs a GPU and a full release build (minutes the first time), so it is
//! ignored by default: `cargo test -p melon_manager --test package_smoke -- --ignored`.

mod common;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use melon_core::PlayerSettings;
use melon_core::package::{build_player, package_game};

/// A generated project and its release player. The player build lands in the
/// project's own `target/package` (`build_player` fixes it), so the project is
/// removed with the guard; all three checks share one build.
fn built() -> (common::Cleanup, PathBuf, PathBuf) {
    let (cleanup, root) = common::generate("smoke", "SmokeGame");
    let exe = build_player(
        &root,
        "smokegame_player",
        &mut |line| eprintln!("{line}"),
        &AtomicBool::new(false),
    )
    .expect("player builds");
    (cleanup, root, exe)
}

#[test]
#[ignore = "needs a GPU and a full release build; run with --ignored"]
fn packaged_game_runs_and_bad_settings_are_survived() {
    let (_cleanup, root, exe) = built();
    packaged_game_starts_loads_its_scene_and_exits_cleanly(&root, &exe);
    missing_startup_scene_logs_an_error_and_runs_an_empty_world(&exe);
    invalid_window_size_falls_back_to_defaults_and_still_starts(&exe);
}

fn packaged_game_starts_loads_its_scene_and_exits_cleanly(root: &Path, exe: &Path) {
    let (settings, _) = PlayerSettings::load(&root.join("config/player.ron"));
    let out = root.join("out");
    let _ = std::fs::remove_dir_all(&out);

    let report = package_game(root, exe, &out, &settings).unwrap();
    assert!(report.dir.join("game.pak").is_file());

    // Run it from another folder, so nothing leans on the working directory.
    let mut child = Command::new(&report.exe)
        .args(["--frames", "30"])
        .current_dir(std::env::temp_dir())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the packaged game starts");
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(120) {
            child.kill().ok();
            panic!("the packaged game did not exit within 120 s");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let mut log = String::new();
    child.stdout.take().unwrap().read_to_string(&mut log).ok();
    assert!(status.success(), "exit {status}; log:\n{log}");
    assert!(
        log.contains("loaded scene assets/scenes/main.ron"),
        "log:\n{log}"
    );
    assert!(log.contains("rendered 30 frames"), "log:\n{log}");
}

/// Package a project whose `config/player.ron` is `player_ron` and run it.
fn run_packaged(exe: &Path, name: &str, player_ron: &str) -> (std::process::ExitStatus, String) {
    let root = std::env::temp_dir().join(format!("melon_smoke_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("config")).unwrap();
    std::fs::write(root.join("config/player.ron"), player_ron).unwrap();
    let settings = PlayerSettings {
        game_name: name.into(),
        ..Default::default()
    };
    let report = package_game(&root, exe, &root.join("out"), &settings).unwrap();
    let output = Command::new(&report.exe)
        .args(["--frames", "5"])
        .current_dir(std::env::temp_dir())
        .output()
        .expect("the packaged game starts");
    let _ = std::fs::remove_dir_all(&root);
    (
        output.status,
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

fn missing_startup_scene_logs_an_error_and_runs_an_empty_world(exe: &Path) {
    let (status, log) = run_packaged(
        exe,
        "NoScene",
        r#"(startup_scene: "assets/scenes/nope.ron")"#,
    );
    assert!(
        status.success(),
        "exit {status}; log:
{log}"
    );
    assert!(
        log.contains("scene request assets/scenes/nope.ron failed"),
        "log:
{log}"
    );
    assert!(
        log.contains("rendered 5 frames"),
        "log:
{log}"
    );
}

fn invalid_window_size_falls_back_to_defaults_and_still_starts(exe: &Path) {
    let (status, log) = run_packaged(exe, "BadWindow", "(window_size: (0, 0))");
    assert!(
        status.success(),
        "exit {status}; log:
{log}"
    );
    assert!(
        log.contains("player.ron"),
        "the broken settings are reported; log:
{log}"
    );
    assert!(
        log.contains("rendered 5 frames"),
        "log:
{log}"
    );
}
