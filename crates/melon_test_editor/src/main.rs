#[cfg(feature = "hot-reload")]
fn game() -> melon_host::GameSource {
    melon_host::GameSource::HotReload {
        dll_name: "melon_test_game".into(),
    }
}

#[cfg(not(feature = "hot-reload"))]
fn game() -> melon_host::GameSource {
    melon_host::GameSource::Static(&melon_test_game::GamePlugin)
}

fn main() -> std::process::ExitCode {
    melon_host::editor_main(game())
}
