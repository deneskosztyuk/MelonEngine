# AGENTS.md

Guide for coding agents working on MelonEngine, a Rust 3D game engine.
Current state and planned work: `docs/ROADMAP.md`.

`Fyrox/` (gitignored) is a local clone of the Fyrox engine, kept as a
reference only: read it to see how Fyrox solves a problem. Never edit it,
build it, add it to the workspace or depend on it, and never copy its code
in verbatim.

## Layout

| Path | Role |
|---|---|
| `crates/melon_core` | ECS bootstrap (`Core` = bevy_ecs `World` + `Schedule`), components, resources, input, fly camera, scenes (`scene.rs`), asset pack (`pack.rs`), player settings (`player.rs`), packaging (`package.rs`), the `.env` asset (`environment_asset.rs`) and `WorldEnvironment` with its system (`world_environment.rs`). No GPU or window code. |
| `crates/melon_render` | wgpu renderer: pipelines, meshes, textures, glTF loading, offscreen viewport target. `extract(world)` → `FrameData`; `Renderer::render_scene` (owns the `ModelCache` and `MaterialCache`) records the sun cascade passes and the point / spot shadow atlas pass, depth/normal prepass, SSAO passes, the GI mode's passes (`gi/`: DDGI voxel and probe passes or SSGI), the cloud march (`clouds.rs`, reads the depth prepass), 3D pass into HDR target (the sky composites the clouds), bloom passes, tonemap pass; `ui_pass` for the editor. |
| `crates/melon_physics` | rapier3d wrapper (`PhysicsWorld` resource): component sync (`sync.rs`), scene queries (`queries.rs`), character controller, mesh collider triangles. See "Physics" below. |
| `crates/melon_audio` | kira playback: `Director` (decisions, tested with a mock `Backend`), `KiraBackend` (device, bus tracks), `spatial` (attenuation, pan), `AudioEngine` (host calls `update` once per frame). The game-facing types are in `melon_core::audio`. |
| `crates/melon_editor` | egui editor (ADR-0001): dock layout (`layout.rs`, `EditorTab`), theme tokens (`theme.rs`), console (`console.rs`, fed by `tracing`), content browser (`content.rs` state and logic, `content_view.rs` drawing), Content Drawer (`drawer.rs`), asset `.meta` files (`asset_db.rs`), file operations (`asset_ops.rs`), viewport logic (`viewport.rs`), gizmo math (`gizmo.rs`), play/pause/stop (`play.rs`), scene wrappers that add physics (`scene.rs`; the scene code itself is `melon_core::scene`), undo history (`history.rs`), the `.env` Inspector card (`environment_card.rs`), Project Settings window (`project_settings.rs`, with `quality_settings.rs`, `audio_settings.rs`, `player_settings.rs`), File > Build (`build_window.rs`). |
| `crates/melon_test_game` | The in-engine test game: `GamePlugin` as an `rlib` + `dylib`, hot-reloaded in dev builds. |
| `crates/melon_test_editor` | Editor exe for the test game (`main.rs` picks `GameSource`: hot-reload dll or static plugin), embeds the icon (`build.rs`, `icon.rc`). Its empty `lib.rs` makes `just game` build the game dylib. The shape copied into generated projects' `<crate>_editor`. |
| `crates/melon_manager` | Project Manager (`melon_manager`): the "MelonEngine Projects" window and the CLI (`cli.rs`). `store.rs` (`projects.ron`, rows), `validate.rs`, `template.rs` (new project), `launch.rs` (cargo child with log), `gui/` (`state.rs` = every list action, UI-free and tested; `list_view.rs` draws; `new_dialog.rs` = New project dialog; `mod.rs` = winit + wgpu surface + `EditorOverlay::run_ui`). Embeds the icon (`build.rs`, `icon.rc`). |
| `crates/melon_host` | Library (`editor_main`, `run_player`, `GameSource`): winit event loop, input mapping, frame order (core update, editor, extract, render_scene, ui pass); with `--no-default-features` it is the player (`player.rs`, no `melon_editor` linked). No render pass code. |
| `assets` | Only what the engine itself needs: `branding/`, `shaders/`, `models/cube.glb` and `models/review/`. The Sich demo (scenes, environments, models, `config/`) lives in its own project repo, `../sich` (made with `melon_manager new`). |
| `assets/models` | glTF models. `cube.glb` loads at startup. `review/` holds the snapshot scene's material test models (`grey_cube`, `material_spheres`, `normal_panel`, `emissive_cube`, `red_panel`, `green_panel`), written by `cargo run -p melon_render --example gen_review_assets` from the repo root; commit them when regenerated. |
| `assets/shaders` | WGSL shaders, compiled in with `wgpu::include_wgsl!` (no runtime reload). Shared pieces are prepended with `concat!(include_str!(..))` (WGSL has no include): `mesh.wgsl` = `gi_common` + `ddgi_common` + `gi_ddgi` + `gi_ssgi` + `mesh`; `ddgi_update.wgsl` = `gi_common` + `ddgi_common` + it; `ssgi.wgsl` = `gi_common` + it. `clouds.wgsl` (own pipeline, the march) and `clouds_noise.wgsl` (compute, run once by `Clouds::build_noise`); `sky.wgsl` reads the cloud target (group 1). |

Dependency direction: `core` <- `render`, `physics`, `audio`; `render`, `physics` <- `editor`; `editor`, `audio` <- `host`.
`melon_test_game` depends only on `melon_core`. Keep it that way.

## Commands

```powershell
just gate        # fmt-check + clippy -D warnings + check, also of the player build. Run before every commit.
just test        # gate, then cargo test --workspace
just dev-run     # debug build with melon_test_game live reload
just game        # rebuild only melon_test_game; a running dev-run reloads it
just fast-run    # release run, no gate, no hot reload
just snapshot    # render the review scene offscreen to target/review/snapshot.png
```

First build is slow (wgpu, rapier, egui). Run long builds in the background.

## Logs

A running editor writes every line the Console captures (INFO and above) to
`.melon/logs/editor.log`, truncated at each start and written line by line:
`HH:MM:SS.mmm LEVEL target: message` (time since start; continuation lines
of a multi-line message are indented by four spaces). Read it to see what the
user sees in the Console. The terminal output still follows `RUST_LOG`.

## Conventions

- Edition 2024. Add dependencies to `[workspace.dependencies]` in the root
  `Cargo.toml`, then reference them with `.workspace = true`.
- Every crate uses `[lints] workspace = true`. Clippy warnings fail the gate.
- `unsafe_code` is denied. Two exceptions, each with `#[allow(unsafe_code)]`:
  `#[unsafe(no_mangle)]` on the plugin entry points in `melon_test_game`, and the
  host's `game_loader` module (loading the game dylib), with a safety comment
  on each `unsafe` block.
- Tests live in `#[cfg(test)] mod tests` at the bottom of each file. ECS
  systems are tested by building a `World`, running a one-system `Schedule`,
  and asserting on components.
- Use `tracing` for logs and `#[instrument]` on setup and heavy functions.
- Commit messages use Conventional Commits (`feat:`, `fix:`, `chore:`).

## Gotchas

- **Game plugin.** `melon_test_game::GamePlugin::build` registers the game's
  systems and resources; the host never names a game function. Dev builds
  (`hot-reload` feature) load `melon_test_game.dll` from beside the host exe,
  check `melon_game_abi()` against `melon_core::abi_fingerprint()` and call
  `melon_game_build`; `just game` rebuilds it (`cargo build -p melon_test_editor --lib`;
  `cargo build -p melon_test_game` alone resolves other features and fails the
  check) and the running host reloads the whole plugin (old libraries stay
  loaded). The dylib needs Rust's `std` dll, so start dev builds through
  cargo (`cargo run` puts it on `PATH`). Game state lives in
  resources added with `init_resource` (`insert_resource` replaces the value
  on every reload). Changing the fields of any game component **or
  resource** type needs a restart. Only a size/align change of a resource
  registered in `build` is detected (the plugin stops with an error); any
  other field change is not, so always restart. `build` must be
  idempotent: only `add_systems`, `init_resource`, `insert_resource`.
  Spawning entities, observers or component hooks from `build` repeats on
  every reload (a second hook registration panics). `cargo test` / `just test`
  while a dev-run is open rewrites `target/debug/melon_test_game.dll` with other
  features; the running host refuses that reload (fingerprint error). Run
  `just game` again. Plugin systems of a stage run after the engine's of
  that stage (see Physics for the fixed-step stages). Release builds call
  `core.add_plugin(&GamePlugin)`.
- **Audio.** Types the game uses live in `melon_core::audio`: `AudioSource`
  (clip path, linear volume 0..1, pitch, looping, `play_on_start`, spatial,
  min/max distance, bus) and `AudioListener` (both registered components;
  without a listener the `Camera` listens), `AudioSettings` (buses, `Master`
  first; `config/audio.ron`, edited in Edit ▸ Project Settings ▸ Audio,
  pending until Apply; `gain(bus)` = bus x master, mute = 0) and
  `AudioRequests` (game systems push `play_one_shot[_at]`, `play`, `pause`,
  `stop`, `set_volume`; drained once per frame; game requests are dropped
  unless `Playing`). `melon_audio::Director` reads them: nothing plays in
  `Editing`; `play_on_start` sources start once per Play session; Pause
  pauses and Stop stops every game sound; the editor preview
  (`preview_play`, Content Browser button, `Ui` bus, `AudioPreview` says what
  plays) works in every state and is left alone by Pause / Stop. Clips are
  `AssetServer::load::<AudioClip>` (`.wav .ogg .mp3 .flac`, hot reload
  restarts a playing source). Under 5 s decodes to memory (cached per file
  version), longer streams from disk (`spatial::STREAM_THRESHOLD`).
  Attenuation is `min/d` shifted to reach 0 at `max`; pan is the listener's
  right vector dotted with the direction to the source. No output device:
  one warning, silent run. Tests use a mock `Backend` or
  `KiraBackend::silent()`; never open a device in a test. Adding a bus field
  needs `#[serde(default)]`-style compatibility, as for quality files.
  Live edits: a source whose clip, `looping` or `bus` changes restarts;
  removing or renaming a bus drops its track (`Backend::retain_buses`) and
  restarts its voices on Master (an unknown bus plays on Master). Inspector:
  `AudioSource` fields use `inspect::FieldWidget` (bus dropdown, clip picker
  with Content Browser drop, volume slider); other components can add theirs
  in `Editor::field_widgets`.
  Manual check (no device in tests): add an Audio Source (looping, spatial,
  clip from `assets/`) to a cube and press Play: it sounds, and walking the
  camera past pans it left/right and fades it with distance. Select a clip
  in the Content Browser and press Preview (works while Editing). Mute Sfx
  in Project Settings ▸ Audio and Apply: it goes silent. Pause pauses it,
  Stop silences it, and nothing sounds in edit mode.
- **Stages.** Register systems with `core.add_systems(Stage, ...)`:
  `FixedUpdate` (1/60 s, 0..N times per frame, not while paused, followed in
  each fixed step by `PhysicsStep` and `FixedPostUpdate`), `Update`
  (once per frame, read `Time::delta_seconds`), `PostUpdate`. `PreUpdate`
  runs first each frame and fills `Actions`.
- **Input.** Game code reads `Actions` (`pressed` / `just_pressed` /
  `just_released` / `axis` by action name), not raw keys; names and bindings
  live in `InputMap` (`config/input.ron`, edited in Edit ▸ Project Settings).
  The host feeds `Input` only while `GameInputGate` is true (the editor writes
  it from `InputFocus`: `Game` while playing, Esc gives it back to `Editor`).
  While the game has focus the editor UI gets pointer events only if the
  game's `Cursor` is `Free` (so Stop and the panels stay clickable); a
  locked or confined cursor keeps them for the game, and Esc releases it.
  `RawPresses` sees every press whatever the focus and is cleared after the
  editor UI (rebinding capture).
- **Render quality vs look.** `RenderQuality` (`melon_core::quality`) is
  what the GPU spends time on: GI mode, AO and bloom on/off, shadow map
  size, MSAA, present mode. `Environment` is the look only (sky, fog,
  strengths, radii; no on/off switches). Presets are data
  (`RenderQuality::preset`, `matching_preset`; presets set `clouds` too, see "Volumetric clouds"; `Default` = High = the
  renderer's settings before quality settings; the image has changed since:
  IBL, mips, alpha to coverage). Saved as
  `config/quality.ron` (loaded by the host), named profiles as
  `config/quality_profiles/<name>.ron`; edited in Edit ▸ Project Settings ▸
  Quality, pending until Apply. `extract` copies it into
  `FrameData::quality`. Live, per frame: `gi_mode`, `ssgi_resolution`, `ao`, `bloom` (a pass
  runs only if the quality turns it on AND its `Environment` strength is
  above 0), plus `max_lights`, `shadowed_lights` and `shadow_distance`
  (used when the frame is built). Rebuilt in `render_scene` before the frame
  that uses them: `shadow_map_size` and `cascades` (`set_shadow_map_size`,
  `set_cascades`: shadow texture array, frame bind
  group, DDGI voxel groups; size clamped 256..device limit),
  `local_shadow_size` (the point / spot atlas, `set_local_shadow_atlas`) and `msaa`
  (`set_msaa`: falls back to the largest supported count not above it,
  `msaa_counts`, 2x needs `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES`; the
  target's MSAA colour, depth and overlay textures are recreated in place,
  the display image and egui's handle stay). The 3D pass pipelines (mesh
  per GI mode, sky, world lines) and the overlay shape pipelines are cached
  per sample count (`MsaaPipelines`, `msaa_slot`), built on first use and
  kept, so switching back is instant. At 1 sample the 3D pass draws
  straight into the resolved HDR texture (`HdrTarget::resolve_target`
  `None`). `present` is applied by the host (`Renderer::set_present`).
  A view's SSGI textures exist only while it runs SSGI, at
  `ssgi_resolution` (live; `match_gi_view` creates, recreates on a
  resolution change, which resets the history, or drops them and
  rebuilds its group 3); DDGI
  world resources stay allocated (bound in every group 3).
- **GPU timings (`timings.rs`).** When the adapter has `TIMESTAMP_QUERY` +
  `TIMESTAMP_QUERY_INSIDE_ENCODERS` (requested only then), `render_scene`
  writes encoder timestamps between its stages (start, shadows, prepass +
  SSAO, GI, clouds, 3D pass + resolve, bloom, end), resolves them into one of 3
  readback buffers mapped with `map_buffer_on_submit` (never waited on;
  read at the start of a later `render_scene`; no free buffer = untimed
  frame) and averages per pass over 1 s windows. `Renderer::timings()`
  gives `RenderTimings` (`clouds` included; `None` = pass off, did not run or unsupported); the host
  inserts it each frame with `budget_ms` = 1000 / monitor refresh, and the
  Quality panel reads it. `total` includes tonemap and overlay. The prepass
  counts as GI when it runs for SSGI alone. Every encoder that recorded a
  `render_scene` must be submitted (or its readback slot stays busy).
- **Frame pacing (`melon_host/src/pacing.rs`).** Raw device events are off
  (`DeviceEvents::Never`) and turn on (`WhenFocused`) only while
  `GameInputGate` is open: mouse look is their only user, and while the
  editor has input they were ~3,000 wake-ups/s that dropped frames on
  right-drag. `RenderQuality::present` picks the mode (`Renderer::set_present`,
  checked by the host before each frame): `Vsync` = `Fifo`, `MailboxCapped`
  = `Mailbox` when offered, else `Fifo` (`MELON_PRESENT=fifo` forces FIFO,
  a debug A/B switch). Mailbox does not wait for vblank, so the host caps
  frames at the monitor refresh rate (60 Hz if unknown;
  `pacing::frame_cap`, on only with Mailbox): the loop stays `Poll` and
  `draw_frame` first sleeps (`std::thread::sleep`, a high-resolution
  waitable timer on Windows) until the deadline (previous deadline +
  period, no drift; a hitch restarts the grid; at most one period). Do not
  go back to `ControlFlow::WaitUntil`: it missed deadlines by ~100 ms while
  input events streamed in (drag). Frames are drawn from `about_to_wait`
  and, once a period late (`pacing::frame_overdue`), from inside any
  window or device event callback: winit calls `about_to_wait` only when
  the message queue is empty, and a moving 1000 Hz mouse (each real
  `WM_MOUSEMOVE` takes ~1 ms in Windows on the dev machine) kept it busy,
  holding frames back 100-400 ms. Drawing only from `RedrawRequested`
  (`WM_PAINT`, sent only to an idle queue) starved the same way.
  On Windows `Renderer::new` tries DX12 first, then the default backends
  (`backend_order`): AMD's Windows Vulkan driver offers no Mailbox, so
  Vulkan meant FIFO stalls. DX12 offers Mailbox (flip model, no tearing).
  `MELON_BACKEND=vulkan|dx12|auto` overrides it (dev switch; unknown = auto).
  wgpu's own `WGPU_*` variables apply too (`new_without_display_handle_from_env`),
  e.g. `WGPU_DX12_PRESENTATION_SYSTEM=visual` (DirectComposition swapchain).
  The "renderer ready" line names the backend and present mode. Every
  shader also goes through naga to HLSL: run the tests under both backends
  when you touch WGSL.
- **Diagnosing stutter.** `$env:MELON_FRAME_STATS=1` makes the host print one
  stderr line every 2 s: FPS, average and worst frame interval, the worst
  frame's stages (update, acquire, editor, render, submit), its `events`
  (time inside winit callbacks other than `RedrawRequested`), `sleep` (the
  measured frame cap sleep, at most one period unless the OS oversleeps)
  and `other` (the rest: outside every callback, in winit and the OS),
  then `gpu` (the averaged `RenderTimings::total`; above the budget means
  GPU-bound) and window/device events per frame. Off, it reads no clock.
  A frame over 50 ms also prints a `stall` line: every winit callback of
  that interval (name, start in ms since the frame began, time inside in
  parentheses) plus `frame end`, `new_events` and `about_to_wait` marks,
  so the gap holding the stall shows.
  Redirect stderr to a file (`2> stats.txt`): a pipe filter can block it. Nothing in the engine runs on
  a 0.5 s beat except the asset poll, one `fs::metadata` per file-backed
  asset (built-ins skipped).
- **Never replace `core.world` after the first frame.** bevy systems are bound
  to the first `World` they run on and panic on another one. To reset a
  scene, despawn its entities (`load_scene` despawns entities with a
  `Transform`). Never call `World::clear_entities()`: in bevy 0.19 resources
  are entities, so it deletes them too.
- **Inspector (property layer).** Every Inspector surface draws through
  `property.rs`: `property_row` (label column 40%, revert arrow
  `id.with("revert")` when the value differs from the owner's default, label
  tooltip from the field's `///` doc, right-click menu `menu_copy` /
  `menu_paste` / `menu_path` / `menu_revert`), `section` (foldable, "(N
  changes)" when folded, `Option<Struct>` = "On" checkbox, header
  `id.with("header")`) and `category_bar` (a component: ⋮ menu `id.with("menu")`
  with Reset / Copy / Paste values / Remove). Callers push the field name onto
  `Cx::path` around each row; `section` / `category_bar` bodies are `FnMut`
  (a dry pass counts matching rows while filtering: draw only through rows
  and sections there). Defaults come from `ReflectDefault` of the owner
  (`reflect_partial_eq`; `None` = unchanged). Fold state is egui memory under
  `Cx::fold_key` (entity `EditorId`), open by default. The Filter Properties
  field (`"inspector_filter"`, text kept across selections) matches label or
  path, force-opens sections and hides non-matching ones. Clipboard: in-app
  buffer (type path + RON) plus `copy_text`; Paste needs the same type path.
  Numbers are `spin_slider::SpinSlider` (fixed id `id.with("spin")`): scrub
  with a 3 px dead zone, Shift x0.1, Ctrl rounds, Esc / right click restores;
  a click types (`TextEdit`, arithmetic through `eval_expr`, invalid / NaN /
  inf text = no change). It sets egui's drag id while scrubbing and uses a
  real `TextEdit` while typing, so `History::track` (holds while a drag or
  text focus is live) records one step per gesture; keep it so. A field gets
  unit, range and speed from `#[reflect(@EditHint { .. })]` on any reflected
  struct field (not enum payload fields); no hint = speed 0.01, 3 decimals
  (ints 0.1); `WidgetKind` only for pickers. Rotation is Euler degrees in
  YXZ everywhere (`inspect::rotation_ui`; the shown angles are cached in
  egui memory `id.with("euler")` while the quaternion is unchanged, so a
  scrub past 90 degrees does not flip). Vectors: `inspect::vector_ui` (Scale
  has the `id.with("chain")` toggle; a zero axis is left alone). Header: name
  field `"inspector_name"` (`History::rename`; an empty name keeps the old
  one and warns in the status bar; typing is dropped when the selection
  changes), `"inspector_no_match"` is the empty-filter line. Asset cards
  (`.env`, `.mat`, import settings, the read-only Asset card) use the same
  rows with `property::card_registry()` for copy / paste; they are not
  undoable. Glyphs must exist in egui's default fonts (a test checks:
  no `↩`, `⋮` or `🔗`). Add doc comments to new component fields (a test
  requires them).
  The Inspector pane is at least `sizes::INSPECTOR_MIN_WIDTH` (280 px) wide:
  `layout::clamp_inspector_width` moves its split after the dock is drawn.
- **Inspector enum editing (`inspect.rs`, `reflect_ui`).** A unit enum is a
  combo (`id.with("combo")`, options `id.with(variant)`). An enum with payload
  variants gets a variant combo (click id `id.with("variant")`, options
  `id.with(variant)`) and then only the active variant's fields, each
  `id.with(field)`; picking another variant builds it from default field
  values (`ReflectDefault` of each field type, zero for glam vectors; a
  field type without a default makes the switch fail). `Option<Struct>`
  is a checkable section, other `Option`s keep a checkbox editor. Any new reflected enum with payloads needs no editor code.
- **Editor panels.** A new panel is a variant of `layout::EditorTab` (title,
  `ALL`) plus a match arm in `EditorTabs::ui`. Colours and sizes come from
  `theme::colors` / `theme::sizes`, not literals. Log with `tracing`; INFO and
  above shows in the Console panel. Menu items and buttons need a working
  action: no placeholder controls.
- **Overlay shapes.** Solid editor shapes (gizmo now; icons and debug shapes
  later) are `melon_render::OverlayDraw`s passed to `render_scene(.., overlay)`:
  drawn after tonemapping in exact sRGB colours, `OnTop` or `SceneTested`.
  The gizmo builds its draws and picks handles in `melon_editor::gizmo`
  (`gizmo_draws`, `pick_handle`, `drag_*`).
- **Viewport.** `melon_editor/src/viewport.rs` holds the UI-library-independent
  viewport logic (`EditorCamera`, `pick`, grid/selection lines). UI glue only
  fills a `ViewportInput` and shows the `ViewportTarget` image; the scene
  always renders into `ViewportTarget` (HDR at `RenderQuality::msaa` samples, then tonemap). egui must
  sample it through `ViewportTarget::ui_view()` (non-sRGB), or it darkens.
- **Close Project (`return_path.rs`).** File > Close Project (Ctrl+Shift+W,
  not while typing; enabled in every state) stops Play, asks "Close
  project?" (`confirm_close`), then `PendingOperation::Exit` makes
  `run_pending_operation` save the layout and return `true`. Every editor
  exit (that, Exit, window X) ends in the host's `return_to_manager`, once,
  after the event loop: `return_action(MELON_MANAGER_EXE, config_dir()/
  manager_path.txt)` = `Exit` (env set: the manager waits and reappears),
  `Spawn(exe)` (editor started by hand: detached, never waited on, cwd = the
  exe's folder) or a warning (no env, file missing / blank / exe missing).
  Player builds have none of it.
- **Edit mode.** The engine starts in `SimulationState::Editing`: no fixed
  steps, no game systems. Play / Pause / Stop live in `melon_editor::play`
  (F5 / F6 / Shift+F5).
  Game systems in `Update` need
  `.run_if(Playing)`. `melon_test_editor --play` starts playing. The editor camera owns
  `Camera`; there is no fly-camera system.
  At start the editor opens the project's last scene (`.melon/last_scene.txt`,
  project-relative path, rewritten whenever the open scene changes), else
  `PlayerSettings::startup_scene`, else the default scene (Ctrl+S is Save As).
- **Interpolation.** Add `PreviousTransform` to entities moved in
  `FixedUpdate` so they render smoothly. Dynamic physics bodies get it
  automatically. Do not add it to entities moved in `Update`.
- **Instancing (group 1).** Group 1 of the mesh, prepass and shadow
  pipelines is a read-only storage buffer of `InstanceData` (model and
  normal matrix), read at `@builtin(instance_index)`. `render_scene` culls
  each entity's world AABB (model bounds under its matrix) against the
  camera frustum (prepass, 3D) and the shadow box (shadow pass), groups the
  survivors by model handle (contiguous records, input order kept) and
  issues one `draw_indexed` per (model, part) with that instance range.
  `update_instances` rewrites all records each frame; the buffer doubles
  when it runs out (bind group rebuilt). No entity cap. `render_scene`
  returns `RenderStats` (draws, instances, culled).
- **Deleting entities.** Call `melon_core::hierarchy::mark_for_delete` (marks
  the subtree `PendingDelete`); `cleanup_deleted_system` removes the rapier
  bodies and despawns. Do not despawn physics entities directly (a stray
  despawn is swept by `sync_components`, but joints and events lag a step).
  Editor code calls `History::delete` instead (it marks the subtree and
  records the undo step); `mark_for_delete` stays for game and engine code.
- **Physics (`melon_physics`).** Game data is in `melon_core::physics`
  (usable from `melon_test_game`): `RigidBody` (kind, mass, damping, gravity
  scale, per-axis rotation lock, ccd), `Collider` (`shape`: `Box {
  half_extents }` / `Sphere { radius }` / `Capsule { half_height, radius }` /
  `Mesh`; friction, restitution, `sensor`, `membership` / `filter` bit
  masks), `CharacterController`, `Joint` (`kind`: `Fixed` / `Hinge { axis,
  limited, min, max }` / `Ball { limited, cone_limit }` / `Slider { axis,
  limited, min, max }`, plus `anchor`, `parent_anchor`, `auto_anchor`); all
  registered, so scenes and the Inspector need no special code. A collider
  without a body is static; a collider on a child attaches to the nearest
  ancestor body (a body's mass is shared by its solid colliders). Shapes
  and joint anchors follow the entity's world scale. Adding a `Collider`
  in the Inspector fits its box to the model bounds (else 0.5).
  Rapier objects are internal: `melon_physics::sync_components` (system
  `sync_components_system`, first in `PhysicsStep` and in `PostUpdate`, so
  edit mode and Inspector edits are covered; scene load and the Inspector
  call it directly) looks only at what changed: entities with a changed
  `Transform`, physics component, `ChildOf` or model, everything below them
  (their world poses moved) and mesh colliders whose model file version
  changed. Each is compared with what it last built
  (`RigidBodyComponent` / `ColliderComponent` / `JointComponent` hold the
  handles and the built copy) and created, updated in place (body parameters
  keep velocity), rebuilt (collider shape, owner, scale, mesh version) or
  removed. Removals come through component `on_remove` hooks that queue the
  handles in `PhysicsWorld`, so despawned entities cost nothing to find. An
  idle scene does no rebuild work (`PhysicsWorld::stats` counts builds and
  examined entities; a test pins it). Pose comparisons use a tolerance
  relative to the distance from the origin. Never insert the handle
  components yourself. Fixed and kinematic bodies follow their `Transform`
  (kinematic via the next-position API, so they push); dynamic bodies write
  theirs. Mesh colliders read positions and indices of the entity's glTF
  (`x.glb#meshN` unbaked, a whole file with node transforms; `builtin:cube`
  is a unit box); a missing or broken model warns and builds no collider
  until its file version or handle changes. A mesh collider on a dynamic or
  kinematic body warns once per build and takes mass and inertia from its
  bounding box (rapier gives a triangle mesh none unless it is closed).
  Stages: each fixed step runs `FixedUpdate` (game systems, previous
  transforms), then `PhysicsStep` (sync, velocity writes, requests,
  characters, rapier step, write back), then `FixedPostUpdate` (read events,
  poses, `grounded`). A `melon_test_game` system in `FixedUpdate` therefore runs
  before the step of the same fixed step: that is where to call
  `CharacterController::move_by`, write `Velocity` or queue
  `PhysicsRequests`. Plugin systems cannot be ordered against engine
  systems of the same stage (separate schedules), hence the stages.
  Game control of dynamic bodies: `Velocity { linear, angular }` is added to
  every dynamic body, written after each step, and a value the game changes
  goes into the body before the next one. `ResMut<PhysicsRequests>`:
  `apply_impulse`, `apply_torque_impulse`, `apply_force` / `apply_torque`
  (one step only) and `teleport(entity, position, rotation)`: the way to move
  a dynamic body, whose `Transform` belongs to physics (a plain write is
  overwritten by the next step). Requests for an entity without a body are
  dropped. Queries: `Res<PhysicsQueries>` (`raycast`, `raycast_all`,
  `sphere_cast`, `overlap_sphere`, `overlap_box` with `QueryFilter { layers,
  exclude, sensors, hit_inside }`) read the live colliders and broad phase
  (shared behind a lock, no copy; a new collider shows once a step has run).
  A ray that starts inside a collider skips it unless `hit_inside`. Events:
  `Messages<CollisionEvent>` (`Started` / `Ended` for solids,
  `TriggerEntered` / `TriggerExited` for sensors; both entities; read with
  `MessageReader` in `FixedPostUpdate`). Pairs with a fixed or kinematic
  collider are detected for sensors, kinematic bodies and characters (every
  pair, static with static too, only for a `CharacterController` collider),
  so a kinematic or body-less character entering a static trigger fires; a
  static sensor over a static floor does not. Removing a touching collider
  (component removal, despawn, `PendingDelete`) emits `Ended` /
  `TriggerExited` for its active pairs. Play and Stop clear the event queue.
  Character: `CharacterController::move_by` (world-space delta, include
  gravity) before the step; the character moves the `Transform` with
  rapier's `KinematicCharacterController` (offset, max slope in degrees,
  autostep height, snap distance) and writes `grounded` / `applied`. It sees
  the live colliders; a capsule's round bottom climbs a ledge only with a
  large enough move per step (about 0.1 m). Joints connect the entity's body
  to its nearest ancestor body, or a fixed world body (then `parent_anchor`
  is a world position). With `auto_anchor` (default) `anchor` is the pivot
  on this body and the ancestor side is worked out so the pair keeps its
  current pose when the joint is made (hinge limits count from that pose);
  without it both anchors are used as given. Hinge and slider axes and the
  ball cone are in the pair's relative frame (the axis is local to this
  body). A `Joint` on an entity without a `RigidBody` warns once and does
  nothing. Ball `cone_limit` (when `limited`) bounds the Y and Z swing,
  twist is free. `PreviousTransform` is added to dynamic bodies and removed
  again when the body stops being dynamic (an entity the game gave one keeps
  it). Layers and gravity: `melon_core::PhysicsSettings`
  (`config/physics.ron`, Project Settings ▸ Physics, pending until Apply,
  gravity applied live) holds 32 layer names; a collider's `membership` /
  `filter` show them as checkboxes (`WidgetKind::Layers`) and are saved as
  raw bits. The Scene view draws outlines of the selected entity's colliders
  (and its descendants'): green for solid ones, another colour for sensors
  (`theme::colors::COLLIDER_SENSOR`); a mesh collider is drawn as its model
  bounds, not its triangles.
- **Hierarchy.** Parents use bevy's `ChildOf` / `Children`. `Transform` is
  local to the parent; for world poses use `melon_core::hierarchy`
  (`world_matrix`, `set_world_transform`, `set_parent_keep_world`,
  `render_matrices`) or `GlobalTransform` (written in `PostUpdate` and before
  physics sync). Fixed bodies follow their parent; dynamic bodies don't.
  Root order is `melon_core::hierarchy::RootOrder` (the Hierarchy lists
  roots through `root_order`; `move_root` reorders).
- **Assets.** Reference files through `AssetServer::load::<Model>(path)` →
  `Handle<Model>`; paths are project-relative with forward slashes
  (`assets/models/x.glb`), plus `builtin:cube`; `x.glb#mesh2` draws one glTF
  mesh unbaked (used by unpacked models). Never store handle ids in
  files. `melon_render::ModelCache` turns handles into GPU models; changed
  files hot-reload (poll every 0.5 s); a broken file keeps the last good model.
- **FBX (`melon_render/src/fbx.rs`, ufbx, safe API only).** `.fbx` loads
  wherever `.glb` / `.gltf` does: `models.rs` (`Source`) dispatches on the
  extension; `extract_materials` too. `fbx::import(name, bytes, settings,
  sources)` builds CPU parts (`FbxPart`, mesh space) plus materials and
  textures; `load_fbx` / `load_fbx_meshes` upload them through the same
  `push_mesh` and material bind groups as glTF (`MaterialUniform::from_asset`,
  `Surface::from_asset` turn a `MaterialAsset` into the GPU values, `.mat`
  files use them too). The meshes of a file share one `FbxUpload`: one
  material bind group per material, each texture decoded once (bytes dropped
  after), vertices moved, not cloned. Units and axes: ufbx converts to
  metres, right-handed, Y up (`target_unit_meters` 1,
  `SpaceConversion::ModifyGeometry`, geometry transforms baked, pivots
  adjusted), so a centimetre Z-up file matches its metre Y-up twin; `#mesh<N>`
  is the Nth FBX mesh in mesh space. Mirrored nodes flip winding and tangent
  sign like glTF; a zero-scale node draws nothing (warned once). V is flipped
  (FBX's V runs up); missing normals are generated, missing tangents come
  from `generate_tangents`. Animation is not imported (`ignore_animation`,
  skin data is kept): the animation area turns it back on.
  **Materials** use ufbx's PBR mapping (Phong / Lambert too). Colour factors
  are read as linear (Blender, Tripo); a Maya / Max file whose colour
  pickers are sRGB looks too bright, and a DirectX normal map looks inverted:
  use the import settings below. Where a texture is bound, its colour factor
  is white (Blender writes 0.8 diffuse and black emission for unlinked
  sockets); the base colour, emissive and normal slots come from diffuse /
  emission / normal map (or `Bump`). A texture on metalness and roughness
  both binds only when it is one file (read as glTF's packed layout) and the
  material is not in glossiness mode; any other metalness, roughness or
  glossiness texture is warned about once and not used. Opacity: a
  transparency factor below 0.999 without a texture = Blend; an opacity /
  transparency texture, or a base texture with see-through texels = Mask
  (cutoff 0.5; the base texture's alpha is what cuts, an opacity texture
  alone is not sampled). A material without values is a rough dielectric.
  **Texture search** (case-insensitive, Unity-style, `fbx::find_texture`):
  embedded content; the stored relative path; the stored file name in the
  FBX's folder; a `Textures` folder in the FBX's folder and in each parent up
  to `assets/`; then any file of that name in the project through
  `AssetServer::file_paths` (first match, warns if ambiguous). Absolute paths
  from other machines reduce to the file name. Reads go through
  `AssetServer::read` (disk in dev, the pack in a game). A missing texture
  warns once per (model, texture) (`ModelCache::warned`) naming the model,
  the stored path and every place searched, then binds the default; a decode
  failure names the formats (png, jpeg, tga, bmp, hdr). The texture files a
  model read are recorded with their versions: changing one reloads every
  model that uses it. **Import settings** are optional fields of the model's
  `.meta` (`(version: 1, guid: "…", import: Some((scale: 1.0,
  use_file_units: true, forward_flip: false, normal_y_flip: false)))`;
  `melon_core::ImportSettings`, read by `AssetServer::import_settings`, shipped
  in `game.pak` when not default; a `.meta` change reloads the model):
  `scale` multiplies after the unit conversion, `use_file_units` off takes the
  file's numbers as metres, `forward_flip` turns the model 180 degrees about
  Y, `normal_y_flip` inverts the green of normal maps (also in Extract
  Materials). FBX only for now (not glTF). The editor shows them as an
  "Import Settings" card in the Inspector for a selected model file (Apply
  writes the `.meta`). `melon_render::model_summary` (nodes + bounds from
  positions and world matrices only, no mesh conversion, import settings
  applied) is parsed once per file version and shared by the Inspector and
  `spawn_model`. Extract Materials copies each texture next to the model by
  its own file name (an embedded one without a name becomes
  `texture_<n>.<ext>`; kept if the same file is already there, else
  `<model>_<name>`, then `_<n>` suffixes: never overwrites a different file;
  same-named materials get `_2`, `_3`). Tests: hand-written ASCII fixtures
  (`fbx::fixture::Cube`), `fbx_material_tests.rs`, the `check_fbx_*` GPU
  checks (disk and pack, hot reload and a corrupt file, FBX renders like glTF,
  shared texture decode, texture-change reload, warn once, `.meta` scale),
  and the ignored `corpus_loads_without_panics` (`MELON_ASSET_CORPUS=<dir>`).
  Manual check: copy `brown horse 3d model_v2.fbx` and its texture file next
  to it into `assets/models`, see its Content Browser thumbnail, drag it into
  the scene (it unpacks into a node tree), compare its size and facing with a
  glTF in the scene (metres, +Y up), run Extract Materials on it and assign
  the `.mat` files.
  Materials on it and assign the `.mat` files.
- **Asset `.meta` files.** Every file under `assets/` has a `<file>.meta`
  sidecar holding its GUID (`(version: 1, guid: "…")`); commit it with the
  asset. Rename or move an asset only together with its `.meta` (in the
  editor, or both files in Explorer), or references to it break. The
  editor's `asset_db::reconcile` writes missing `.meta` files at startup;
  `melon_core` only reads them (`AssetServer::scan_metas`). Editor file
  operations go through `melon_editor::asset_ops` (moves the `.meta`, keeps
  the `AssetServer` paths, then `reconcile`). Scenes live in `assets/scenes`.
- **Thumbnails.** `Renderer::render_thumbnail` records and submits its own
  command buffer; the host calls it only after `end_frame`. Shared uniforms
  are written with `queue.write_buffer`, which applies at the next submit, so
  a thumbnail recorded into the frame's encoder would give the Scene view
  the thumbnail's camera. One per frame, driven by
  `Editor::thumbnail_request` / `thumbnail_done`.
  A thumbnail is an auxiliary view (`record_view(.., View::Auxiliary)`):
  GI shaded as Off without `Gi::update` (no DDGI voxelising or probe
  update, `updates` and SSGI history untouched), the current shadow map
  size and sample count (its `FrameData::quality` sizes are ignored, so no
  rebuild), no GPU timestamps. It also leaves the sky texture, the IBL
  (`ibl_frozen`: it draws with the IBL the last main view built, and its
  default light never rebuilds it) and the local shadow atlas alone (it
  has no local lights), so a thumbnail reallocates nothing
  (`SceneRenderer::ibl_rebuilds` / `shadow_rebuilds` count rebuilds). Its
  target follows the current sample count
  (`match_msaa`, that target only). GPU checks
  `thumbnail_does_not_disturb_the_next_scene_frame` (DDGI on) and
  `thumbnail_keeps_shadow_map_and_msaa` (which also counts the rebuilds).
- **One main `render_scene` per submit (hard rule).** The camera, light,
  environment, SSAO and GI uniforms and the instance buffer are shared and
  written with `queue.write_buffer`, which applies at the next submit: two
  views recorded into one submission both draw with the last view's data.
  Auxiliary views (thumbnails) go in their own submission after the
  frame's. A second main view (a Game view next to the Scene view) needs
  per-view uniform and instance buffers first.
- **Undo / redo (`history.rs`).** A step stores the scene-file form
  (`scene::capture_entity`) of the entities it touched, before and after;
  undo writes "before" back, redo "after" (`restore_entity` overwrites an
  entity in place or spawns it; then parents, sibling order, bodies via
  `rebuild_body`). Steps name entities by `EditorId` (uuid component, added
  lazily, saved as `SceneEntity::uid` so ids survive Play / Stop and saves),
  never by `Entity`. Edits to the selected entity (Inspector, Add / Remove
  Component, mesh, gizmo) are found by `History::track` once per frame
  (`Editor::track_history`): it diffs a snapshot taken at rest and records
  one step when the gesture ends (no dragged widget, no focused text field,
  no gizmo drag). Create, delete, reparent, rename, duplicate are explicit
  (`record_created`, `delete`, `reparent`, `rename`, `duplicate`): never
  `mark_for_delete` or `hierarchy_drop` straight from editor UI. Nothing is
  recorded or undone unless `SimulationState::Editing`; cap `MAX_STEPS` =
  200; opening a scene clears it. Shortcuts: Ctrl+Z, Ctrl+Y / Ctrl+Shift+Z,
  Ctrl+D, F2 (not while typing or with the Content Browser focused, which
  owns F2 / Ctrl+D). A new editable thing that is not a registered
  component, `Name`, `Handle<Model>` or the hierarchy is invisible to
  history. Root order is the `melon_core::hierarchy::RootOrder` resource (healed
  by `root_order`, set from file order by `apply_scene`, so the scene
  version is unaffected); steps store a root's index like a child's.
- **Scene format.** RON, `SCENE_VERSION = 6` in `melon_core/src/scene.rs` (`SceneData`, `apply_scene`, `load_scene`, `read_scene_asset`; the editor wraps `apply_scene` / `load_scene` to clear and re-sync `PhysicsWorld`):
  each entity has `name`, `parent` (index into `entities`), `model` (path,
  `#mesh<N>` included), `model_guid` (wins when it resolves, so a scene
  written by hand may give only `model`), optional `uid`
  (the entity's `EditorId`: assigned when missing, regenerated on load if two
  entities share one; `uid` is kept in v6) and `components`, a map from type
  path to the component's RON written through the registry (`Transform` is
  local to the parent). Adding a saved component = `#[derive(Component,
  Reflect)]` + `register_component`; no `SceneEntity` edit. Unknown or
  unreadable components are kept (`KeptComponents`, written back unchanged,
  inserted once their type registers). Version 6 stores bodies as `RigidBody`
  + `Collider` components; version 1-5 `BodyInfo` (world-unit half extents) is
  converted on load to a box collider (extents divided by the entity scale;
  kind `None` = no body). Versions 1-4 still load (old fields
  converted on load). Scene code needs the world's `AppTypeRegistry`: tests
  use `Core::new().world`, not `World::new()`. Bump the version on breaking
  changes and keep reading the old one.
- **Scene changes at runtime.** Game code asks with
  `SceneRequests::load("assets/scenes/level2.ron")` (a `ResMut` in any
  system). `scene_requests_system` (first in `PreUpdate`) reads the file
  through the `AssetServer` (pack or disk), despawns every entity with a
  `Transform` and spawns the new scene; so a request made in frame N lands
  at the start of frame N+1. A broken file is logged and the old scene
  stays. Physics bodies of the old scene go through the component hooks,
  the new ones come from `sync_components_system` in `PostUpdate`. Entities
  with the `KeepOnSceneLoad` marker (and their children) survive a request
  (Unity's DontDestroyOnLoad; not saved in scenes); the editor's Play / Stop
  rebuilds do not keep them. The system runs `.before(update_actions_system)`.
- **Player mode.** The player is `melon_host::run_player(&GamePlugin)`, called
  by a project's `<crate>_player` binary (`just play` in a project). The engine
  repo has no player binary; `cargo check -p melon_host --no-default-features`
  checks the player build. It has no editor, the game plugin is linked
  statically (`core.add_plugin`),
  `Playing` from frame 1, `GameInputGate` open, Esc is the game's, the
  cursor follows the `Cursor` resource (default free and visible; a game
  sets `*cursor = Cursor::locked()` for mouse look; the player applies it when
  it changes and again on focus regain, and frees it while unfocused). Window title, mode and size,
  startup scene come from `config/player.ron` (`PlayerSettings`, edited in
  Edit > Project Settings > Player; vsync is `RenderQuality::present`).
  `--frames N` renders N frames, logs `rendered N frames; exiting` and exits
  0 (1 on a startup error). A game quits with
  `world.resource_mut::<AppExit>().request()` (the player closes at the end of
  the frame; the editor's Play stops Play instead and stays open; the editor
  applies the game's `Cursor` only while the game has input, and its own free
  cursor after Esc / Stop). A missing or broken startup scene logs an error
  and the game runs an empty world (exit 0). The project root is the executable's folder when
  `game.pak` lies beside it, else the current directory. Editor binaries take
  `--project <dir>` (default: the current directory; `--play` starts playing,
  `--package <out> [--no-build]` packages, see Packaging). Features of `melon_host`:
  `editor` (links `melon_editor`), `hot-reload` (implies `editor`); the
  editor with the game linked statically (no hot reload) is
  `melon_test_editor --no-default-features --features editor` (the
  `just run` / `fast-run` recipes; not the player). Keep shared host code (`map_key`,
  `record_button`, `pacing`) free of editor types.
- **Asset pack (`game.pak`, `melon_core::pack`).** Little endian: 32-byte
  header (`MELONPAK`, version u32 = 1, count u32, index offset u64, index
  length u64), each file's bytes padded to 8, then the index (per file:
  path_len u32, UTF-8 project-relative path, has_guid u8, guid 16 bytes,
  offset u64, size u64). No compression. It holds everything under `assets/`
  (not `.meta` sidecars: their GUIDs are in the index; nothing starting with
  `.`) and `config/*.ron`, minus the exclude globs of `PlayerSettings`
  (`*` in a segment, `**` across, `?`). `AssetServer::set_pack` serves
  `read` and the GUID index from the pack and stops hot reload; models
  (`melon_render::models::Source`) and audio (`PlayParams::data`) read bytes
  from it. A packed `.gltf` also reads its external `.bin` / image files
  through the `AssetServer` (`packed_gltf.rs`: URIs are percent-decoded and
  resolved against the model's pack path). Settings loaders
  (`ron_file::load`) read `config/*.ron` from the installed pack
  (`pack::install`) without a disk fallback.
- **Packaging.** A project's editor binary with `--package <out> [--no-build]`
  (`melon_host::package_cli`) and the editor's File > Build run the same
  steps: `build_player` builds the project's player crate (`<crate>_player`,
  from `melon.project.ron`) with `cargo build -p <player_crate> --release
  --no-default-features --target-dir target/package` and `RUSTFLAGS=-C target-feature=+crt-static`,
  then `package_game` writes `<out>/<GameName>/<GameName>.exe` (the built
  `<player_crate>.exe`, renamed) and `game.pak`. Without `melon.project.ron`
  File > Build shows "Building needs melon.project.ron in <root>." (the engine
  repo has none). The separate target dir keeps the changed flags from
  rebuilding the normal release. Nothing else ships: the static C runtime
  needs no VC++ redistributable, and the player asks wgpu for the DX12
  **FXC** shader compiler (`Renderer::new_with_dx12_compiler`; FXC is part of
  Windows) instead of `Auto`, which looks for `dxcompiler.dll` / `dxil.dll`
  (Windows SDK files, redistributable only under their own licence). Set
  `WGPU_DX12_COMPILER` to override. The editor's own DX12 stays on `Auto`.
  Safety: `package_game` refuses an output that is, holds or lies inside
  the project folder, `assets/`, `config/`, `crates/` or `.git/`, and only
  replaces a game folder that holds `game.pak` and `build.manifest` (written
  by a previous build). `build_player` finds cargo via `$CARGO`, PATH, then
  `~/.cargo/bin`; File > Build can cancel (kills cargo and its children),
  remembers the output folder in `.melon/build_output.txt` and offers Open
  Folder / Run. cargo also builds the `melon_test_game` dylib in that build (it
  builds every crate type of a dependency); harmless, not shipped.
  `just test-fxc` runs the renderer GPU tests under FXC (all pass). First
  start of the player under FXC took about 2.5 s to "renderer ready"
  (about 1.0 s with DXC), then 60 frames in 0.5 s.
  End-to-end checks (ignored, need a GPU, minutes): `cargo test -p melon_manager
  --test package_smoke -- --ignored` (generates a project, builds its player,
  packages it, runs it with `--frames 30`) and `--test new_project_builds`
  (generated project builds, hot-reload dylib builds, player runs, its gate
  passes).
- **Project Manager (`melon_manager`).** `just manager` (`cargo run -p melon_manager`)
  opens the window; any subcommand (`list`, `new`, `import`, `remove`, `open`;
  `--projects-file <file>` first) runs without one. List file: `projects.ron` in
  `<config dir>/MelonEngine/` (`%APPDATA%`, else `$XDG_CONFIG_HOME`, else
  `$HOME/.config`), saved atomically; every save error shows in the status bar.
  At every start the exe writes its own path to `<config dir>/MelonEngine/manager_path.txt`
  (the editor's return path, see Close Project). `Launch::spawn` sets
  `MELON_MANAGER_EXE` for the cargo child; the editor then only exits on close and the
  waiting manager reappears. Window: own wgpu
  surface (FIFO, no `melon_render`), egui through `EditorOverlay::run_ui`, redraw
  on events plus egui's repaint requests (`ControlFlow::Wait`; no frame pacing).
  Builds it starts use cores - 2 cargo jobs (at least 1) unless `CARGO_BUILD_JOBS` is set.
  Rows refresh on start and on window focus. All list logic is
  `ManagerState::apply` (tests there); `list_view.rs` only draws and emits
  `Action`s. Sizes `theme::sizes::MANAGER_*`. Manual check: `just manager` with
  a `--projects-file` holding a real project, a favourite and a missing path:
  favourite first, missing row greyed with "Folder not found" and Remove,
  arrows / Home / End / PageUp / PageDown move the selection, Ctrl+F focuses the
  filter, Esc clears it, Ctrl+D toggles the star, Del removes (status "Removed
  <name> from the list. Files were not deleted."), Open Folder opens Explorer.
  The window has New project, Import, Locate, Open (editor, hot reload), Run Game
  (player), a build view with Cancel and a crash banner; `cli.rs` does the same through
  the same `create_project`, `ProjectList` and `Launch`. The GUI reloads `projects.ron`
  before each save and on focus (`reload_list`), so CLI edits made meanwhile survive.
- **Project layout and testing engine changes.** A project (made by `melon_manager new`)
  has `melon.project.ron` (name, crate name), `crates/<crate>` (game plugin),
  `<crate>_editor` and `<crate>_player` (binaries), `assets/`, `config/` and a justfile
  (`dev-run`, `game`, `run`, `play`, `package <out>`, `gate`, `test`); its `Cargo.toml`
  holds path dependencies on this checkout (`{{engine}}` at creation). To test an engine
  change: `melon_manager new <name> --dir <parent>` then `melon_manager open <name>`,
  or `just dev-run` in the project; engine edits rebuild through the path dependency.
  The template is `crates/melon_manager/template/` (its `AGENTS.md` is the project's).
- **Light direction sign.** `Light::direction` is the direction light travels
  (from the light into the scene). Shaders want the opposite; pass
  `Light::to_light()`.
- **Ambient.** A sky/ground hemisphere on `Light` (`sky_color`, `ground_color`, scaled by `ambient`), blended by the world normal's y.
- **Textures and materials (assets).** `Handle<Texture>` (png, jpg, hdr
  files) and `Handle<Material>` (`.mat` RON, `melon_core::MaterialAsset`:
  base colour + texture, metallic, roughness + metallic-roughness texture,
  normal texture + scale, emissive + texture + strength, `AlphaMode`
  `Opaque` / `Mask { cutoff }` / `Blend`, `double_sided`; missing fields
  take glTF defaults; vectors are RON tuples `(r, g, b, a)`). Textures are
  `TextureRef { guid, path }` (GUID wins). `MeshMaterials { parts: Vec<MaterialSlot> }`
  (registered component, `guid` + `path` per part, empty = keep the glTF
  material) assigns materials per mesh part; `extract` resolves it into
  `FrameData::overrides` (index into `models`). `materials.rs`
  `MaterialCache` builds the group 2 bind group per `.mat` (rebuilt when the
  file or one of its textures changes, `builds` counts); a missing texture
  binds the 1x1 default, a broken `.mat` keeps the last good one or the
  model's own material; colour textures are sRGB, the rest linear.
  `LoadedModel::surfaces` holds each glTF material's `Surface { blend,
  double_sided, masked }`. Instances batch by (model, override set id).
  Draw order in the 3D pass: opaque (back faces culled), two-sided, sky, then
  blended draws one instance each, sorted far to near
  (`sort_back_to_front`), no depth write, no shadows (documented limit).
  Texture quality: every texture made by `create_texture_from_bytes` has a
  full CPU mip chain (`mip_chain`, 2x2 box, sRGB averaged in linear light),
  the material sampler is trilinear with 8x anisotropy where the adapter's
  downlevel flags allow it (`material_sampler_descriptor`, `Renderer::new`
  passes the clamp). Blend draws sample the SSAO of the opaque backdrop
  (the prepass has no blended surfaces), so a blended surface gets AO from
  what is behind it.
  Mask: `MaterialUniform::alpha_cutoff` > 0 discards in the main pass at 1
  sample; at MSAA > 1 the main pass draws Mask parts with the `Mask` /
  `MaskTwoSided` variants (shader override `ALPHA_TO_COVERAGE`: no discard,
  a one pixel ramp around the cutoff becomes the sample coverage). The
  voxel pass, prepass and shadow passes keep the cutoff discard. Mask also
  discards in the voxel pass and, through the `vs_mask` / `fs_mask` entry points of
  prepass.wgsl and shadow.wgsl (group 2 = the material), the prepass and
  every shadow pass. Double-sided and blend mesh pipelines are built lazily
  per (sample count, GI mode) (`ensure_variant`, shader override
  `ALPHA_BLEND`). Editor: Create > New Material (folder menu), `.mat`
  Inspector card (`material_card.rs`: texture slots use
  `inspect::asset_field`, the picker + drop target of `WidgetKind::Asset`;
  colour pickers; the edited copy waits in egui memory and the file is
  written when the pointer is released, not per tick); spot light angles
  show in degrees (`WidgetKind::Degrees`), light colours get a picker
  (`WidgetKind::Color`); `.mat` tiles
  get a thumbnail (`Renderer::render_material_thumbnail`: the material on
  `builtin:sphere`, same auxiliary view and own submission as model
  thumbnails; `ThumbnailSubject`); dragging a `.mat` onto an entity in the
  Scene view assigns it to the part under the cursor (`viewport::pick_part`
  uses `AssetServer::part_bounds`, written by the renderer), onto a
  Hierarchy row to every part, or into the `MeshMaterials` Inspector field
  (`WidgetKind::Materials`), each one undo step (`assign_material_step`);
  a glTF model's context menu "Extract Materials" writes `.mat` + png files
  and `.meta`s next to it (`melon_render::extract_materials`,
  `asset_ops::extract_materials`) and assigns them to the selected entity if
  it draws that model.
- **Local lights (`lights.rs`).** `PointLight` / `SpotLight` (core,
  registered; spot shines along local -Z; radiance `color * intensity /
  d^2` windowed to 0 at `range`, spot cone squared smooth). `extract` fills
  `FrameData::lights`. Clustered forward: a 16 x 9 x 24 froxel grid
  (exponential depth slices from the camera near plane, at most 500 m deep),
  built on the CPU per main view (`ClusterGrid`, `build`): each light goes
  in the clusters whose box its sphere touches (`range_of` gives the
  candidate box, `cluster_aabbs` the per-cluster world boxes; sphere vs box
  keeps big lights out of unrelated clusters), lists upload to
  group 3 bindings 9 to 12 (lights, per-cluster (offset, count), indices,
  `ClusterUniform`); `RenderQuality::max_lights` keeps the brightest per
  squared distance. mesh.wgsl `local_light_radiance` loops over the
  fragment's cluster. The per-view groups bind `frame_lights`; the unoccluded
  and voxel groups' lights are an empty set / the frame set. Auxiliary views
  (thumbnails) write an empty set. The shared index list holds
  `INDEX_CAPACITY` entries: the overflow is counted
  (`ClusterData::overflow`, `RenderStats::light_index_overflow`) and warned
  once per change; those last clusters miss lights.
  `RenderStats::lights`, `lights_dropped`. `extract` caches resolved LOD
  and `MeshMaterials` handles in `ResolvedLod` / `ResolvedMaterials`
  components (re-resolved when the source or `AssetServer::index_epoch`
  changes) and writes `LodState` only when the level changes.
  Editor: GameObject > Light, viewport icons (pickable spheres), range sphere
  / cone outline for the selected light (`viewport::light_*`).
- **Image-based ambient (`ibl.rs`).** Diffuse = irradiance as SH9 (CPU,
  `project_diffuse`), specular = the environment prefiltered per roughness
  into 6 mips of a 128 x 64 equirect (`prefilter`) + a 32 x 32 BRDF lookup
  (split sum), all in group 0 bindings 7 to 10, rebuilt on the CPU when
  `SkyParams` (sky colours, `Light` ambient / hemisphere colours) or the HDR
  image change (`refresh_ibl`, called by `update_environment` /
  `update_light`, so direct draws work; the specular texture is rewritten in
  place, never reallocated, so a dragged sky slider costs CPU only). Rough
  surfaces blend the prefiltered sky toward the hemisphere irradiance
  (`smoothstep(0.25, 0.85, roughness)`: the drawn sky is several times
  brighter than the ambient the scene is lit with) and reflections under
  the surface's horizon fade out. Procedural source: diffuse = the
  hemisphere ambient (its irradiance equals the old blend; SH9 within 6%),
  specular = the drawn sky without the sun disc. HDR source:
  `Environment::sky_texture` (any image file, `Handle<Texture>`) times
  `sky_intensity`, drawn as the sky too (sky.wgsl reads mip 0); the
  `Light` hemisphere colours the GI misses (`sky_light`) and GI-off
  fallbacks read are overridden by the image's mean radiance above / below
  the horizon (a two-colour approximation of the HDR for GI).
- **Cascaded sun shadows (`cascades.rs`).** `RenderQuality::cascades` (1 to
  4) and `shadow_distance`. `fit` cuts the camera frustum (practical split,
  lambda 0.75; each cascade starts at 80% of the previous far depth so they
  overlap), fits a sphere-bounded ortho box per slice (radius rounded to
  1/16 m), snaps its centre to the shadow map texel grid in light space (no
  shimmer), and reaches 200 m toward the sun for casters. The shadow map is a
  Depth32Float 2D array, one layer per cascade (`set_cascades`,
  `set_shadow_map_size` recreate it; `shadow_view` is the array view,
  `shadow_layers` render into one layer each); one `render_cascade` pass per
  layer with its own camera buffer (writes apply at submit, so one buffer
  per cascade). Casters are culled per cascade. mesh.wgsl `shadow_factor`
  picks the cascade by view depth (`LightUniform::cascade_far`,
  `cascade_forward`), blends the last 15% into the next and fades the last
  cascade to lit at the shadow distance; `shadow_factor_volume` (GI voxel
  passes) reads the DDGI injection shadow map: one fixed cascade (2048,
  `gi_shadow_matrix`, an ortho box around the volume's bounding sphere,
  rendered from every caster that touches it) with its own light uniform,
  so injection never depends on where the camera looks.
  `update_light(light, matrix)` is the one-cascade form for direct draws
  (covers every depth). Thumbnails use one cascade and do not resize the map.
  `SHADOW_RADIUS` now only sizes the DDGI volume.
- **Point / spot shadows (`local_shadows.rs`).** A light with `cast_shadows`
  gets shadow tiles in one `Depth32Float` atlas (`RenderQuality::
  local_shadow_size`, 4 x 4 stand-in while nothing casts): a spot light one
  perspective tile along its cone, a point light six cube-face tiles (92
  degrees). `lights::build(.., shadow_cap)` puts the nearest
  `shadowed_lights` casters first in the light list (their `spot.w` = first
  tile, `ClusterUniform::dims.w` = how many); `tile_layout` picks the tile
  size (power of two, 128 to 1024) so all views fit; what does not fit
  the atlas (`lights_that_fit`: 64 tiles at 1024, so ten point lights) is
  dropped, farthest first, and drawn unshadowed
  (`RenderStats::shadowed_lights_dropped`, warned once per change). One
  pass
  (`render_local_shadows`) draws each tile with a viewport / scissor and its
  own camera buffer; casters culled per tile, at most `local_shadows::MAX_CASTERS` per tile
  (`RenderStats::local_casters_dropped`). Atlas + tile records are
  group 0 bindings 11 and 12 (also in the DDGI voxel passes' group 0);
  mesh.wgsl `local_shadow` picks the cube face by the dominant axis, 3x3 PCF,
  normal offset by 1.5 texels. DDGI injects only the shadowed lights (fs_voxel
  loops over the first `dims.w` lights with `local_shadow`); unshadowed
  local lights are not injected, so no light through walls. Shadow casters
  off screen that touch the DDGI volume join the shadowed lights through
  `build`'s `volume` argument (they sit in no cluster), so their injection
  does not flicker with the camera. The voxel
  pass lighting group binds the frame light set. `RenderStats::
  shadowed_lights`, `shadow_views`. Alpha-masked casters work, blended ones
  cast nothing.
- **LOD (`melon_core::lod`).** `Lod { levels: Vec<LodLevel { guid, path,
  screen_height }>, hysteresis }`, thresholds descending: level i is used
  from `screen_height` (share of the view height the bounding sphere's
  diameter covers, `screen_height(view_proj, ..)`) down to the next level's
  threshold; below the last one the object is culled. `select_level` holds a
  level until the height is past its threshold by the hysteresis share
  (state in `LodState`, kept by `extract`). The entity's own `Handle<Model>`
  is not drawn while `levels` is non-empty; the chosen level's model is, so
  instancing groups by it. Bounds come from the first level the
  `AssetServer` knows (a unit cube until one has loaded). `MeshMaterials` applies
  to every level (same part indices; parts a level lacks are ignored). Not exposed in the editor beyond the generic
  component Inspector.
- **Materials.** glTF metallic-roughness per primitive (`MaterialUniform`:
  base colour, metallic, roughness, normal scale, emissive). Group 2 of the
  mesh pipeline: 0 base colour (sRGB), 1 sampler, 2 metallic-roughness
  (linear, G = roughness, B = metallic), 3 normal (linear, tangent space),
  4 emissive (sRGB), 5 `MaterialUniform`. Missing textures bind 1x1 white
  (normal: flat), so the factors apply alone and every material has this
  layout; build one with
  `create_material_bind_group`. `LoadedModel::material_bind_groups` has one
  per mesh; `builtin:cube` is the checkerboard on a rough white dielectric.
- **Shading.** Sun: Cook-Torrance (GGX, height-correlated Smith, Schlick).
  Keep every `pow` base non-negative: Fresnel caps its cosine at 1, since
  rounding pushes `dot(h, v)` above 1 when a light is behind the camera
  and a NaN pixel blacks out the frame through bloom
  (`check_light_at_the_camera_shades_no_nan`).
  `Light::color` is scaled so a white Lambert surface facing the sun shows
  `(1 - ambient) * color` (the shader uses radiance `PI * color`); `ambient`
  still splits light between sun and hemisphere, which keeps the pre-PBR
  brightness. Ambient specular is the sky gradient in the mirror direction,
  faded toward the hemisphere as roughness rises. Shadows touch the sun
  term only; emissive is added before fog.
- **Tangents.** `Vertex` is 48 bytes: position, normal, uv, tangent
  (`[f32; 4]`, w = bitangent sign, glTF convention: bitangent =
  cross(normal, tangent) * w). glTF `TANGENT` is read when present, else
  `generate_tangents` builds them from positions and UVs. Node transforms
  are baked into tangents too (w flips under mirroring).
- **Per-view lighting (group 3).** Group 3 of the mesh pipeline holds
  per-view lighting inputs, created per `ViewportTarget` (rebuilt with it on
  resize): binding 0 = SSAO texture (`R8Unorm`, 1 = open, read with
  `textureLoad` at the fragment position); then every GI backend's
  bindings whatever the mode (`gi::Gi::layout_entries` / `entries`):
  1 to 5 DDGI (irradiance atlas, depth-moment atlas, linear clamp
  sampler, `GiUniform`, voxel buffer; world data shared by every view),
  6 to 8 SSGI (the view's output, `SsgiUniform`, output geometry). Each
  view (`ViewLighting`) has the group with its AO and with white AO (AO
  off); `draw_meshes_textured` takes it. `unoccluded_lighting` (white AO,
  SSGI stand-ins) serves `draw_meshes` and tests, `voxel_pass_lighting`
  the voxel passes. Bindings 9 to 12 are the point / spot lights and their
  clusters (`lights::LightBuffers`; per-view groups bind the frame's set,
  `unoccluded_lighting` an empty one). Group 0 (frame) also holds the IBL
  (7 SH uniform, 8 prefiltered environment, 9 sampler, 10 BRDF lookup), the
  point / spot shadow atlas (11) and its tile records (12); binding 2 is the
  cascade shadow map array.
- **SSAO.** Before the 3D pass `render_scene` draws the camera's batches once,
  single-sample, into the view's prepass targets (`Depth32Float` depth,
  `Rgba16Float` world normal + eye distance; `render_prepass`, also run
  for SSGI with AO off), then `ssao.wgsl` `fs_ssao`
  (16 hemisphere samples, range check, 4x4 Bayer rotation) and `fs_blur`
  (4x4 depth-aware box, applies the strength). AO multiplies ambient
  diffuse and specular only, never the sun. `Environment::ao_strength`
  (default 1; 0 skips the passes and matches the pre-SSAO image exactly) and
  `ao_radius` (metres, default 0.5). GPU tests that are not about AO set
  `ao_strength: 0.0`.
- **Emissive.** `MaterialUniform::emissive` is linear HDR radiance:
  `emissiveFactor` times `KHR_materials_emissive_strength` (the gltf
  crate feature is on), so glTF emitters can exceed 1.
- **Bloom.** After the 3D pass, before tonemapping: `render_scene` runs
  `bloom.wgsl` over the resolved HDR image into the view's bloom chain (one
  `Rgba16Float` texture at half resolution with up to `BLOOM_LEVELS` = 6
  mips, `bloom_mip_sizes`; levels under 1 px are dropped, a 1x1 view has
  none). Downsample with 13 taps (Karis average on the first), then 3x3
  tent upsample added (blend One + One) level by level into mip 0. The
  tonemap pass mixes `mix(hdr, mip0 / levels, bloom_intensity)`; no
  threshold, so uniform areas stay as they were. `Environment::bloom_intensity`
  (default 0.08; 0 skips the passes and binds black, the image matches the
  pre-bloom one exactly). Bloom textures live in `ViewportTarget` and are
  rebuilt with it. `tonemap_pass(hdr)` alone never blooms. Tradeoff: k
  lowers local contrast near every edge by about k (guarded at 85% kept
  by `bloom_adds_no_haze_keeps_edges`), so raise emitter brightness, not
  k, for more glow: lights want emissive strength well above 1 (the review
  cube is 12, about 10x a sunlit floor). GPU tests that
  are not about bloom set `bloom_intensity: 0.0`.
- **GI modes (`gi/`).** `RenderQuality::gi_mode` (`Off`, `Ssgi`, `Ddgi`,

  default `Ddgi`) picks the technique per frame; `gi_intensity` scales it
  and 0 means `Off` (`gi::frame_mode`). Switching works frame to frame.
  `gi/mod.rs` is the front: mode dispatch (`Gi::update`, `Gi::render`,
  a `match` per mode), the group 3 entries of every backend, per-view
  resources (`GiView`, in `ViewportTarget`). Each backend owns its
  resources and passes behind the same few calls: `layout_entries`,
  `entries`, `create_view` (SSGI only), `update`, `render`. Shader side,
  mesh.wgsl `indirect_diffuse` / `gi_only` branch on the `GI_MODE`
  override; the mesh pipeline is built once per mode (`mesh_pipeline`,
  `mesh_ssgi_pipeline`, `mesh_ddgi_pipeline`, `gi::shader_mode`), so each
  compiles only its own path and Off (`GI_OFF`, every GI pass skipped)
  matches the renderer without GI exactly. Each backend's uniform holds
  its own `intensity` and `gi_only`. A third backend: `gi/<name>.rs`, a
  `GiMode` variant, its bindings after 8, arms in `Gi::update` /
  `Gi::render` / `shader_mode` / `draw_meshes_textured`, its pipeline
  variant, its shading in `gi_<name>.wgsl` (prepended in `MESH_WGSL`) and
  a branch in `indirect_diffuse`. Misses read `sky_light`
  (`gi_common.wgsl`) in every backend.
- **SSGI (`gi/ssgi.rs`, `ssgi.wgsl`, `gi_ssgi.wgsl`).** After the
  prepass, three fullscreen passes at `RenderQuality::ssgi_resolution`
  (`Half` = 2, `Quarter` = 4 pixels per texel, `ssgi_size`, rounded up;
  `SsgiUniform::scale`): `fs_geometry` copies full pixel scale * i's
  normal and eye distance into the texel, plus an `R16Float` eye distance
  the trace marches (the march is bandwidth-bound: marching the
  full-resolution `Rgba16Float` prepass cost about 2x); `fs_trace`
  shoots 6 cosine-weighted rays (interleaved-gradient noise, new every
  frame) of 12 quadratic steps up to 4 m, stepped in clip space; a
  sample hits when it is 1% to 0.5 m (`THICKNESS`) behind that eye
  distance at the nearest texel, and reads last frame's resolved HDR colour
  where the hit point was last frame (the view's HDR target, read before
  the 3D pass overwrites it, so no copy; `prev_view_proj` per view); a
  miss or a hit off last frame's screen reads `sky_light`. The mean blends
  into the reprojected history (nearest texel; kept if eye distance is
  within 5% and normal within ~25 degrees, up to 32 frames), ping-ponged
  with the texel's normal and eye distance. `fs_denoise`: 5x5 (half) or
  3x3 (quarter; `DENOISE_RADIUS` override, one pipeline each) blur over
  same-surface texels into the output + its geometry. The mesh shader
  (`ssgi_diffuse`) blends the 4 nearest texels that saw its surface
  (bilinear; eye distance within 10%, geometric normal within ~25
  degrees), else the hemisphere, times intensity, AO and
  `1 - metallic`. History resets on a new view (resize), a camera cut
  (`is_camera_cut`: eye jump over 2 m or a turn over 30 degrees) and any
  frame without SSGI on that view; the first frame after a reset is sky
  only; 100 frames are converged (300 differ by at most 2 sRGB steps).
  Limits: screen space only, so light from anything off screen or hidden
  disappears (a wall leaving the view stops bouncing); one frame of lag
  on moving lights; occluders are assumed 0.5 m thick (thin objects can
  shade too much, light leaks behind thick ones); reduced-resolution
  silhouettes and creases fall back to the hemisphere. Cost knobs:
  resolution (quarter is about a quarter of half), rays and steps (fewer
  steps darkened corners measurably; 4 rays cut 30% more but are noisier
  in motion, so both stay). At 2880x1659 on the dev GPU (Radeon 8050S,
  min of runs): GI pass about 1.5 to 2.4 ms at half, 0.35 to 0.55 ms at
  quarter, plus about 0.1 to 0.15 ms of mesh-side upsample in the 3D pass
  (prepass shared with AO). Medium uses quarter, High/Max half.
- **DDGI (`gi/ddgi.rs`, `ddgi_common.wgsl`, `ddgi_update.wgsl`,
  `gi_ddgi.wgsl`).** Per `render_scene` in mode `Ddgi`, after the shadow
  pass:
  (1) voxelise: clear the voxel buffer (3 u32 per voxel, 128x64x128 over
  `GI_ORIGIN` + 40 x 20 x 40 m, 0.3125 m), then draw every instance whose
  AABB touches the volume three times (mesh.wgsl `vs_voxel`/`fs_voxel`,
  orthographic along X, Y, Z, one pixel per voxel, no depth); (2) inject:
  each fragment writes albedo x (sun x shadow map + last frame's probe
  irradiance) + emissive into its voxel, per channel fixed point
  `u32(c * 4096) + 1` with `atomicMax` (0 = empty; the lit face of a
  thin surface wins); (3) trace + (4) blend: `cs_update`, one workgroup
  per probe (16x8x16, 2.5 m, at cell centres), 64 spherical-Fibonacci
  rays turned by a per-frame random rotation, 3D DDA to the first
  occupied voxel (a miss reads the sky light: `ambient * sky_color` above
  the horizon, `ambient * ground_color` below, never the drawn sky, which
  is several times brighter and washed the scene out; cosine-weighted
  this equals the GI-off hemisphere, so open surfaces keep their GI-off
  brightness), then every texel of the
  probe's octahedral tiles (irradiance 8x8, distance mean / mean square
  16x16, each plus a 1-texel border computed in place) blends the rays
  into last frame's value, hysteresis `min(0.97, n / (n + 1))` (a running
  mean for the first updates); the new atlases are copied over the
  sampled ones; (5) shade: mesh.wgsl `gi_irradiance` blends the 8
  surrounding probes (trilinear x backface x Chebyshev, DDGI's
  normal/view bias; Chebyshev allows one voxel of slack, since distances
  end at the hit voxel's near side; plus a voxel march from the point to
  each probe that drops probes behind geometry, skipping the point's own
  voxel and stopping a voxel short of the probe; if every probe is
  blocked the unmarched weights are used) and replaces the hemisphere
  diffuse (times AO and
  `1 - metallic`), fading back to it within one probe spacing outside the
  volume. Ambient specular stays sky-based. Turning DDGI on restarts
  convergence;
  about 30 frames converge. Limits: the volume is fixed at the origin
  (`ponytail` note: follow the camera); its corners stick out of the
  sun's shadow box (no sun shadows there, as for direct light); **walls
  must be at least 0.35 m thick** (a voxel plus the 1 cm inward push per
  face) or both faces share a voxel and the lit one leaks through; the
  binary voxel visibility gives hard edges where one probe dominates (an
  emitter's glow on the floor); each
  `render_scene` call updates the probes once, so several views per frame
  update them several times. Group 3 binding 5 is the voxel buffer
  (read-only, for the visibility march); the voxel passes bind
  `voxel_pass_lighting` with a dummy there, since they write the voxels.
  Debug with the snapshot's `--gi-only` (the indirect diffuse term alone,
  `set_gi_only`, either mode) and `--gi off`.
- **No overlapping slabs.** Boxes that overlap share face planes, which
  z-fight into stripes at oblique views (the first cornell room's wall
  tops inside the ceiling). Let walls end where the next slab starts.
- **Sun shadow setup.** (Per cascade, see "Cascaded sun shadows".) The shadow pass culls no faces (front faces of
  closed meshes store depth; single-sided quads cast from both sides) with
  a small slope-scaled bias (`constant: 1, slope_scale: 1.5`), and
  `shadow_factor` in `mesh.wgsl` offsets the lookup along the geometric
  normal by about 1.5 shadow texels, scaled by the sun's grazing angle.
  Do not go back to front-face culling: it stores a resting object's
  underside, level with the floor, and with the bias light leaks along
  every contact seam (`no_light_leak_at_contact`). Back faces alone without
  the normal offset bring acne on lit faces (`lit_floor_has_no_acne`).
- **World environment.** `melon_core::WorldEnvironment { environment:
  AssetRef }` (registered component, saved in scenes) points at a `.env` file
  (`EnvironmentAsset`, RON, `environment_asset.rs`): sections `sun` (elevation
  / azimuth in degrees, colour), `ambient` (share, sky, ground), `sky` (zenith,
  horizon, `texture` ref, `texture_intensity`), `fog` (density), `ao`
  (strength, radius), `gi` (intensity), `bloom` (intensity), `clouds` (`coverage` 0 = none, clamped 0..1; `density`; `altitude` m of the layer base; `thickness` m; `scale` of the noise tiles; `cloud_type` 0 stratus .. 1 cumulus, default 0.5; `wind_direction` degrees, compass like the sun azimuth; `wind_speed` m/s; default coverage 0). Missing fields
  take today's defaults; colours are linear HDR. `AssetRef { guid, path }`:
  the GUID wins when it resolves; `AssetRef::for_path` fills it. The file is
  read through `AssetServer` (`EnvironmentFile` handle; hot reload by version).
  `world_environment_system` (PostUpdate) writes the winner's asset into
  `Light` and `Environment`, only when a value changes. No carrier, an empty
  ref or a missing file = `Light::default()` / `Environment::default()`. With
  several carriers the first in Hierarchy order wins (bare ones after, by
  entity index) and one warning names it; `PendingDelete` carriers do not
  count; one carrier skips the hierarchy walk. A broken file keeps the last
  good asset, and a failed (handle, version) is not read again until the
  version changes. `EnvironmentPreview(Some((path, asset)))` overrides the
  file for that path (the editor sets it while an edit is pending; it is
  cleared every UI frame). `AssetServer::refresh(path)` is `poll_changes`
  for one file: the card calls it after a save so the next update reads the
  new file. Editor: the `.env` card (`environment_card.rs`, also under a
  `WorldEnvironment` in the Inspector) draws one `property::section` per field by
  reflection (only Sun and Sky start open), labels in sentence case, number fields from
  `#[reflect(@EditHint { min, max, speed, suffix, decimals })]` (a `SpinSlider`;
  `melon_core::EditHint`), `Vec3` fields as `WidgetKind::HdrColor` (colour
  over its largest channel + intensity drag, so values above 1 survive;
  a picked colour is renormalised to largest channel 1 (`hdr_pick`) and only
  the drag changes the intensity: the picker reports a change every frame
  and its own value below 1 once shrank the intensity to ~1e-22;
  `WidgetKind::Color`, used by point / spot light colours, still clamps to
  1). It parses the file once per `AssetServer` version (an error too),
  keeps an unsaved copy in egui memory only while the card is drawn each
  frame, writes when the pointer is up (not undoable), and shows "File
  missing" / "Cannot read" for a bad file. Under an inactive carrier it
  says which one drives the world; an empty ref offers New Environment
  (`assets/environments/New Environment.env`, assigned as an Inspector
  edit). GameObject > World Environment and File > New Scene spawn a
  carrier on `assets/environments/default.env` (written, with its `.meta`,
  first when missing; on failure New Scene keeps the current scene).
- **Environment.** Optional `melon_core::Environment` resource (default when
  absent, not registered in `Core::new`): procedural sky (`zenith_color`,
  `horizon_color`) and exponential distance fog (`fog_density`). The fog
  colour is `horizon_color`. Mesh fog only; world lines and overlay shapes
  are not fogged. `sky_texture: Option<Handle<Texture>>` + `sky_intensity`
  replace the procedural sky with an HDR equirect (see "Image-based
  ambient"); it is never saved (handles are not stored in files).
- **Camera conventions.** Right-handed, DirectX depth (near = 0, far = 1).
  Screen helpers take logical points.
- **Volumetric clouds (`clouds.rs`, `clouds.wgsl`, `clouds_noise.wgsl`).**
  Data: `CloudsSection` of the `.env` (see "World environment") ->
  `Environment::clouds` (`CloudSettings`) -> `FrameData`; wind offset from
  `Time::real_seconds` (f64, runs in every `SimulationState`) via `wind_offset`,
  wrapped by the weather tile; `FrameData::time`. `RenderQuality::clouds`:
  `CloudQuality` Off / Low / Medium / High, live per frame, presets Low -> Low,
  Medium -> Medium, High and Max -> High, old quality files load as the default
  (serde). `cloud_params` (steps / light steps / block): Low 18 / 3 / 8,
  Medium 32 / 3 / 4, High 48 / 4 / 4. Clouds pass cost at 2880x1659 on the dev
  GPU (release, min of 3, sun / roof view of the Sich scene (`../sich/assets/scenes/sich_demo.ron`), slow clock state):
  Low 0.52 / 0.45 ms, Medium 0.59 / 0.71 ms, High 0.70 / 0.87 ms ; after polish pass 2 (min of 3, base in
  parentheses) sun / roof / wide: Low 0.26 (0.30) / 0.34 (0.40) / 0.50 (0.62), Medium
  0.44 (0.50) / 0.58 (0.68) / 0.73 (0.98), High 0.53 (0.62) / 0.69 (0.86) / 0.83 (1.37); caps Low 0.5, Medium 0.8, High 1.0 ms. Off or coverage 0 runs no pass
  (`RenderTimings::clouds` is `None`).
  March: a spherical shell (planet radius 6.36e6 m centred below the origin,
  layer from `altitude` to `altitude + thickness`; camera below, inside and
  above handled, the target is designed for a camera below) marched by
  `march_segment(ro, rd, t_min, t_max, jitter)` (the reusable march: no haze,
  no history). The march is adaptive: coarse steps through empty air, back up
  on the first hit, fine steps inside cloud (uniform steps quantised the first
  hit into row streaks). Density = weather tile (`WEATHER_TILE_M` = 32768 m at
  `scale` 1, slowly warped, extra channels for per-cell type, height and base
  offset, so the sky does not repeat) x base (1024 m) x detail (256 m) noise;
  the height profile blends by `cloud_type` and the weather cell; density
  fades with coverage (a sliver of coverage made hard-walled blocks); fine
  octaves fade with distance; beyond 6 km the cloud top thins toward a deck
  of small cloudlets. Noise is built on the
  GPU once on first use (`noise_builds`). `cloud_light` is the lighting seam
  (the only place `light.` is read; sun radiance `PI * (1 - ambient) * color`
  like the mesh path). Not behind it: ambient shaping, the powder mix,
  extinction and phase constants, far haze (assumes the sky composite
  supplies the sky). A physical sky replaces `cloud_light` and must decide who
  owns these.
  Temporal scheme: half-resolution reconstruction (full resolution cost about
  1.2 ms). Each frame marches one pixel per block x block history pixels
  (Bayer order, `update_slot`; the Halton sub-pixel jitter in the uniform is
  not used by the shader), and every other pixel is reprojected from the
  history through the stored representative distance (`R32Float`, < 0 = no
  data) with the previous camera, read with a Catmull-Rom filter
  (`sample_history`, 5 taps; one plain tap when the read lands on a texel
  centre, i.e. a still camera: a bilinear read blurred the image a little more
  every frame). History is `Rgba16Float` (rgb radiance, a transmittance)
  ping-ponged per `CloudView` at half resolution. A marched pixel's n-th march
  since a reset weighs `max(1 / n, HISTORY_BLEND = 0.15)` (a running mean, then
  an exponential one); its ray-start jitter (`pixel_jitter`, white hash +
  golden-ratio step per round) changes once per block^2 frames. Stability
  (snapshot `--stability`, 1280x720 sky of the Sich scene (`../sich/assets/scenes/sich_demo.ron`), sRGB 0-255 over the
  cloud pixels, still camera, after 8 rounds): mean 0.02-0.05, p99 1, max <= 19
  (before: mean 0.04-0.13, p99 1-2, max 31-37; the per-round jitter with a 0.3
  blend made every pixel step by up to 35 each round; a lower flat blend left
  the first sample's grain, hence the running mean). Tried and dropped: a
  3 x 3 neighbourhood clamp of the fresh march (+0.12 ms, max 19 -> 11), a
  fixed jitter (static grain, no averaging), a wind-delta in the reprojection
  (no gain: 2.7 m of drift per round). A reset
  marches only the normal tile pattern, then `fs_fill` copies each tile's
  marched pixel over the rest (no full march, so no hitch on cuts or slider
  drags; blocky for at most block² frames). Prepass
  `covered()` (36 `textureGather`s) skips texels behind geometry. The history
  resets on a new view (resize: new `ViewportTarget`), a camera cut
  (`is_camera_cut`), a cloud setting change (`look_key`, wind excluded), a sun turn
  over `SUN_RESET_DEGREES` = 2, and any frame without clouds. Wind drift is not
  reprojected.
  Composite: `sky.wgsl` group 1 (bindings 0-2) does `color * a + rgb` after the sun
  disc; `enabled = 0` stand-in group keeps the old image.
  Limits: sky only (nothing over geometry: no depth-limited march; geometry
  skip works only through the prepass, which must run), no cloud shadows, not
  in GI, IBL or reflections (`ibl.rs` builds from sky colours), thumbnails and
  auxiliary views draw none. GPU tests not about clouds keep coverage 0.
  Polish pass 2 (overhead view): the base noise lookup was offset by `weather.ab * 5`
  (a per-cell offset against 1 km tiles): its gradient stretched the base noise ~10x
  and folded it into swirls and fibres seen from below; the offset is `* 0.4` now (no
  fold, tile repeats still hidden). Light-march samples read base density only (detail 0).
  `SHADOW_FLOOR` adds an isotropic `0.05 * exp(-od * 0.06)` to the sun term so shadowed
  billows stay lavender-grey. Cost: `MIN_STEP` 210 m (a short stretch through the layer,
  i.e. looking up, takes fewer samples), transmittance cutoff 0.08 (was 0.03), light march
  redone every 600 m (was 300), Low 18 steps, Medium 3 light steps. Caps now cover the
  sun (look -20,5,9.5), roof (0,8,-20) and wide (0,30,-20) views from eye -2,3,18.
  Polish pass (stability, look): shading is softer than first merged: the
  multiple-scattering octaves weigh 0.65 / 0.4 (were 0.4 / 0.2), the powder
  darkening mix 0.3 (was 0.5), the ambient floor in the cloud's base 0.6 (was
  0.35), the detail erosion 0.22 (was 0.32), and the base noise adds a 500 m
  Perlin octave (period 2 over the 1 km tile) for larger billows between the
  weather blobs and the 256 m ones. Check with `--clouds` / `--cloud-coverage` (snapshot) and the Quality panel's
  cost bar. Later work: cloud albedo / tint, `march_segment` with a depth limit,
  cloud shadows, clouds in the IBL (ROADMAP).
- **Checking rendering.** Agents verify rendering with the snapshot example
  (`cargo run -p melon_render --example snapshot -- <out.png> [overview|low|sun|materials|corner|crowd|cornell|lights|alpha] [--quality low|medium|high|max] [--ao-only] [--no-ao] [--no-shadow] [--no-bloom] [--bloom-only] [--gi off|ssgi|ddgi] [--no-gi] [--gi-only] [--ssgi-res half|quarter] [--size WxH] [--no-lights] [--scene <file.ron> --eye x,y,z --look x,y,z] [--fog <density>] [--pan <deg>] [--hdr-stats] [--no-local-shadows] [--clouds off|low|medium|high] [--cloud-coverage <0..1>] [--wind <m/s>] [--sky-only] [--stability <frames>]`;
  `--clouds` picks `RenderQuality::clouds` (default from `--quality`), `--cloud-coverage` overrides the
  coverage of the scene's environment (clouds need coverage > 0; time runs at 60 fps per timed frame, so wind moves);
  `--wind` sets the cloud wind speed (0 = no drift), `--sky-only` draws no
  models or lights, `--stability N` renders 520 more frames (history
  converged), then N frames and prints mean / p99 / max of the frame-to-frame
  change over the cloud pixels (pixels that differ from the same view without
  clouds); with `--pan` the error against a fresh view converged on each pose
  is printed instead (the reference is a cleaner image than any moving frame);
  `--pan` turns the camera each timed frame (temporal bugs such as SSGI
  history); `--hdr-stats` prints NaN / Inf counts and the largest value of
  the HDR image before bloom (one NaN pixel turns the whole frame black
  through bloom);
  `--scene` renders a scene file through `Core::update` and `extract` (its
  `WorldEnvironment` included) from the given camera; quote a leading minus,
  e.g. `--eye " -26,22,26"`; the Sich demo scene is `--scene ../sich/assets/scenes/sich_demo.ron` (its own repo, with the models);
  `--quality` starts from that `RenderQuality` preset (default high), the
  other flags override it; `--ao-only` saves the SSAO term as a grey
  image; `--no-ao` turns `RenderQuality::ao` off; `--no-shadow` moves scene
  and camera outside the shadow box (no sun shadows, debug only); `--no-bloom`
  turns `RenderQuality::bloom` off, `--bloom-only` sets `bloom_intensity`
  to 1 (the image is the
  bloom alone); `--gi` picks `RenderQuality::gi_mode` (default ddgi; `--no-gi` is
  `--gi off`), `--gi-only` saves that mode's indirect diffuse term alone; `crowd` adds about
  10,000 instances; `cornell` adds an open-front red/green room at
  (-13, 0, -13) seen through its opening; `lights` is the overview with 32
  point / spot lights (every third a spot, 4 flagged as shadow casters),
  `--no-lights` draws it without them (compare the GPU `total` for their cost);
  `alpha` adds an alpha-masked checker and a blended pane (their `.mat` and
  texture files are written to `target/review/`); the 100 timed frames run
  before the capture, so GI has converged (SSGI too: 300 frames differ
  by at most 2 sRGB steps); it prints the mean frame time,
  `RenderStats`, the quality with its MSAA count and the GPU
  `RenderTimings`; GPU and wall times swing about 3x with the laptop
  GPU's clocks, so compare runs back to back),
  never by opening the editor or game window.
- **GPU tests** open a window, so they need a display and adapter. Tests
  that are not about GI set `gi_intensity: 0.0` (and end GI tests on a
  GI-off frame: the mesh pipeline follows the last `render_scene`). GI
  tests render 60 frames (`render_converged`, which also drops cached
  models: handle ids restart with every `AssetServer`); `render_sequence`
  renders one frame per (environment, quality) into one target (mode
  switching); `render_qualities` reads back every frame and fails on a
  wgpu validation error (rebuild checks). Checks that change the shadow
  map size or MSAA end back on the default, since later checks share the
  renderer. Checks that use `.mat` files or lights build their own temp
  project (`material_project`) and reset `r.materials` / `r.model_cache`
  (the renderer's caches are keyed by handle id, which repeats across
  servers); `render_slabs`, `render_lit`, `render_floor_under` and
  `render_with_occluder` are the helpers. A `.mat` in RON writes colours as
  tuples, and a file that fails to parse silently falls back to the glTF
  material: assert `r.materials.builds`.

  SSGI tests need the bouncing surface on screen.
