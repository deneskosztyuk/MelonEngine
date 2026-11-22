#[cfg(feature = "hot-reload")]
fn game() -> melon_host::GameSource {
    melon_host::GameSource::HotReload {
        dll_name: "{{crate}}".into(),
    }
}

#[cfg(not(feature = "hot-reload"))]
fn game() -> melon_host::GameSource {
    melon_host::GameSource::Static(&{{crate}}::GamePlugin)
}

fn main() -> std::process::ExitCode {
    melon_host::editor_main(game())
}
