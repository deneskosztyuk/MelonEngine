//! End to end: a generated project builds, its game dylib builds for hot
//! reload, its player runs and its own gate passes. Needs a GPU and a full
//! build of the engine (minutes the first time), so it is ignored:
//! `cargo test -p melon_manager --test new_project_builds -- --ignored`.
//!
//! The editor's ABI check (host against game dylib) is not repeated here: it
//! runs inside the editor, and `GameLoader` is private to `melon_host`. This
//! test checks that the `--lib` build, which the editor reloads, succeeds and
//! leaves the dylib beside the editor exe.

mod common;

use std::path::Path;
use std::process::Command;

fn cargo(root: &Path, args: &[&str]) -> std::process::Output {
    let cargo = melon_core::package::find_cargo().expect("cargo is found");
    let output = Command::new(cargo)
        .args(args)
        .current_dir(root)
        .env("CARGO_TARGET_DIR", common::target_dir())
        .output()
        .expect("cargo starts");
    assert!(
        output.status.success(),
        "cargo {args:?} failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
#[ignore = "needs a GPU and a full engine build; run with --ignored"]
fn generated_project_builds_hot_reloads_runs_and_passes_its_gate() {
    let (parent, root) = common::generate("builds", "Demo");
    let editor = "demo_editor";

    cargo(&root, &["build", "-p", editor]);
    cargo(&root, &["build", "-p", editor, "--lib"]);
    let dll = format!(
        "{}demo{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    assert!(
        common::target_dir().join("debug").join(&dll).is_file(),
        "{dll} beside the editor exe"
    );

    let run = cargo(&root, &["run", "-p", "demo_player", "--", "--frames", "30"]);
    let log = String::from_utf8_lossy(&run.stdout);
    assert!(log.contains("rendered 30 frames"), "log:\n{log}");

    // The generated justfile's gate, per package.
    cargo(&root, &["fmt", "--all", "--check"]);
    cargo(
        &root,
        &[
            "clippy",
            "-p",
            "demo",
            "-p",
            editor,
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    );
    cargo(
        &root,
        &[
            "clippy",
            "-p",
            editor,
            "--no-default-features",
            "--features",
            "editor",
            "--",
            "-D",
            "warnings",
        ],
    );
    cargo(
        &root,
        &[
            "clippy",
            "-p",
            "demo_player",
            "--no-default-features",
            "--",
            "-D",
            "warnings",
        ],
    );
    let _ = std::fs::remove_dir_all(parent);
}
