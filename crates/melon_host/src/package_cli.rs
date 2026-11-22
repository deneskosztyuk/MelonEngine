//! `--package <out> [--no-build]` of a project's editor binary: build the
//! project's player and write `<out>/<GameName>/` with the executable and
//! `game.pak` (the same steps as the editor's File > Build).

use std::path::Path;
use std::process::ExitCode;

use melon_core::package::{build_player, package_game};
use melon_core::project::ProjectFile;
use melon_core::{LoadOutcome, PlayerSettings};

use crate::PackageArgs;

pub fn package_cli(root: &Path, args: &PackageArgs) -> ExitCode {
    let project = match ProjectFile::load(root) {
        Ok(project) => project,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    match run(root, args, &project) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("package failed: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(root: &Path, args: &PackageArgs, project: &ProjectFile) -> anyhow::Result<()> {
    let (settings, outcome) = PlayerSettings::load(&root.join("config/player.ron"));
    if let LoadOutcome::Broken(message) = outcome {
        anyhow::bail!("config/player.ron is broken ({message}): fix it or delete it");
    }
    let player = project.player_crate();
    let exe = if args.build {
        build_player(
            root,
            &player,
            &mut |line| eprintln!("{line}"),
            &std::sync::atomic::AtomicBool::new(false),
        )?
    } else {
        root.join("target/package/release")
            .join(format!("{player}{}", std::env::consts::EXE_SUFFIX))
    };
    std::fs::create_dir_all(&args.out)?;
    let report = package_game(root, &exe, &std::path::absolute(&args.out)?, &settings)?;
    println!(
        "packaged {} ({} files in game.pak)\nrun: {}",
        report.dir.display(),
        report.files,
        report.exe.display()
    );
    Ok(())
}
