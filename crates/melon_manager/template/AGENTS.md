# AGENTS.md

Guide for coding agents working on {{name}}, a MelonEngine game project.
The engine lives at `{{engine}}`; its `AGENTS.md` and `docs/` describe the
engine itself (rendering, physics, audio, scenes, assets).

## Layout

| Path | Role |
|---|---|
| `melon.project.ron` | Project marker: `(format: 1, name: "{{name}}", crate_name: "{{crate}}")` |
| `crates/{{crate}}` | Game logic: `GamePlugin`, rlib + dylib, hot-reloaded in dev builds. Depends only on `melon_core`. |
| `crates/{{crate}}_editor` | Editor binary (`hot-reload` feature by default) |
| `crates/{{crate}}_player` | Player binary: no editor, game linked statically |
| `assets/` | Models, textures, scenes (`assets/scenes/main.ron`), environments. Every file has a `.meta` sidecar with its GUID: commit it, and move or rename an asset only together with its `.meta`. |
| `config/` | `player.ron` and other settings; missing files take defaults |

File > Close Project (Ctrl+Shift+W) in the editor closes it and returns to the
project manager.

Engine crates are path dependencies on `{{engine}}`: edit the engine there and
the next `just dev-run` rebuilds it. Run cargo per package
(`-p {{crate}}_editor`, `-p {{crate}}_player --no-default-features`), not
`--workspace`. The editor binary takes `--project <dir>` (default: the current
directory) and `--package <out> [--no-build]`; the player's root is the exe
folder when `game.pak` lies beside it, else the current directory. The editor
writes its log to `.melon/logs/editor.log`; `File > Build` writes `Builds/`.

## Commands

```powershell
just dev-run     # debug editor with live reload of the game
just game        # rebuild only the game; a running dev-run reloads it
just run         # release editor, game linked statically
just play        # run the game without the editor
just package <out>  # write <out>/<GameName>/ (exe + game.pak)
just gate        # fmt-check + clippy -D warnings + check, per package
just test        # tests of the game crate
```

## Game plugin and hot reload

- `GamePlugin::build` registers the game's systems and resources; the host
  never names a game function. Dev builds load `{{crate}}.dll` from beside
  the editor exe, check `melon_game_abi()` against
  `melon_core::abi_fingerprint()` and call `melon_game_build`.
- `just game` rebuilds it (`cargo build -p {{crate}}_editor --lib`);
  `cargo build -p {{crate}}` alone resolves other features and the host
  refuses that library. Start dev builds through cargo.
- Game state lives in resources added with `init_resource` (`insert_resource`
  replaces the value on every reload). Changing the fields of any game
  component or resource type needs a restart.
- `build` must be idempotent: only `add_systems`, `init_resource`,
  `insert_resource`. Spawning entities, observers or component hooks from
  `build` repeats on every reload.
- `cargo test` while a dev-run is open rewrites the game dll with other
  features; the running host refuses that reload. Run `just game` again.
- Systems in `Update` need `.run_if(Playing)`; fixed-step systems go in
  `FixedUpdate`.

## Conventions

- Edition 2024; `[lints] workspace = true` in every crate; clippy warnings
  fail the gate; no `unsafe` except the two `#[allow(unsafe_code)]` entry
  points in the game crate.
- Tests live in `#[cfg(test)] mod tests` at the bottom of each file.
- Use `tracing` for logs.
- Commit messages use Conventional Commits (`feat:`, `fix:`, `chore:`).
