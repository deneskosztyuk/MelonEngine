use melon_core::project::{MANAGER_PATH_FILE, config_dir};
use melon_manager::cli::{Command, USAGE, engine_root, parse, run};

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match parse(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return std::process::ExitCode::from(1);
        }
    };
    // The editor finds the manager through this file.
    if let Ok(exe) = std::env::current_exe() {
        let dir = config_dir();
        let wrote = std::fs::create_dir_all(&dir).and_then(|()| {
            std::fs::write(
                dir.join(MANAGER_PATH_FILE),
                exe.to_string_lossy().as_bytes(),
            )
        });
        if let Err(e) = wrote {
            eprintln!("Warning: cannot write {MANAGER_PATH_FILE}: {e}");
        }
    }
    if cli.command == Command::Gui {
        let file = cli
            .projects_file
            .unwrap_or_else(|| config_dir().join("projects.ron"));
        return std::process::ExitCode::from(melon_manager::gui::run(file, engine_root()));
    }
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    std::process::ExitCode::from(run(cli, &engine_root(), &mut out, &mut err))
}
