# Inspector UX (Godot-style) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Godot-like Inspector: one shared property row (revert, menu, tooltip, filter), a `SpinSlider` number widget, category bars, YXZ degree rotation, used by every Inspector surface.

**Architecture:** Two new modules in `melon_editor`: `spin_slider.rs` (the number widget) and `property.rs` (row, section, category bar, filter, change count, clipboard, label casing). `inspect.rs::reflect_ui_with` draws through them with a context struct that carries registry, filter, path and the owner's default value. `lib.rs` (entity Inspector), `environment_card.rs`, `material_card.rs`, `import_card.rs` migrate onto them.

**Tech Stack:** Rust 2024, egui 0.35, bevy_reflect 0.19 (+ `documentation` feature), glam.

**Spec:** `docs/superpowers/specs/2026-11-21-inspector-ux-design.md` (read it; its "Calls" section is binding).

## Global Constraints

- Build prefix for every cargo / just command: `CARGO_TARGET_DIR=C:/Projects/MelonEngine-agent-target CARGO_BUILD_JOBS=12 RUSTC_WRAPPER=sccache lowprio <cmd>`; foreground only, no background jobs.
- Colours / sizes only from `theme::colors` / `theme::sizes` (add tokens there, with a token test like the existing ones).
- One drag gesture = one undo step: `History::track` holds while `ctx.dragged_id().is_some()` or a text field has focus. `SpinSlider` sets egui's drag id while scrubbing and uses a real `TextEdit` while typing. Cancelled drag = no step.
- Widgets that tests click keep fixed ids (`ui.interact(rect, id, ..)`); row editor id stays `id.with(field_name)`, nested `id.with(field).with(sub)`.
- No change to saved data / scene format. `melon_core` stays editor-free.
- `just gate` clean before each commit; tests: `cargo test -p melon_editor` (and `-p melon_core` when touched). Never weaken an existing assertion; update ids only where a widget changed.
- Commits: Conventional Commits, no co-author or tool credit lines.

## Review Focus

1. Typed `1/0`, `nan`, `inf` or an empty string -> no change (never a NaN in a component). Test in Task 1.
2. Int arrows / scrub at `i32::MAX` / `u32::MIN` -> clamps, no overflow panic. Test in Task 1.
3. Selection changes while a field is being typed (click another entity) -> the edit lands on the entity it started on or is dropped, never on the new one. Test in Task 4.
4. Filter that matches nothing -> header and filter stay, a muted "No matching properties" line, no empty cards. Test in Task 4.
5. Rename to empty / whitespace -> name unchanged, status message from `History::rename`'s `Err`, no undo step. Test in Task 4.

---

### Task 1: `SpinSlider` number widget

**Files:**
- Create: `crates/melon_editor/src/spin_slider.rs` (+ `mod spin_slider;` in `lib.rs`)
- Test: same file, `#[cfg(test)] mod tests` (headless `egui::Context`, as `inspect.rs` tests do)

**Interfaces:**
- Produces:
  - `pub struct SpinSlider<'a>`; `SpinSlider::new(value: &'a mut f64) -> Self`; builders `.range(min: f64, max: f64)`, `.speed(f64)`, `.decimals(usize)`, `.suffix(&'a str)`, `.integer(bool)`; `pub fn show(self, ui: &mut egui::Ui, id: egui::Id) -> egui::Response` (`changed()` true on any committed or live change).
  - `pub fn eval_expr(text: &str) -> Option<f64>`: `+ - * /`, parentheses, unary minus, decimals (`.` or `,`); `None` for invalid or non-finite results.
  - `pub fn shows_slider(min: f64, max: f64) -> bool`: true only for finite min < max.
- Behaviour (spec goal 3): drag dead zone ~3 px then scrub `delta_x * speed`, Shift x0.1, Ctrl rounds to integers; Esc or secondary click during drag restores the drag-start value (consume the Esc key event); click without drag -> `TextEdit` with all text selected, Enter / focus loss commits `eval_expr`, Esc cancels, Up/Down +-step (`speed` for floats, 1 for ints); slider line + grabber under the value when `shows_slider`; ints draw up/down arrows (+-1); suffix drawn in `TEXT_MUTED` after the number; result clamped to range and, for `integer`, to `i32` bounds.

- [ ] **Step 1: Write failing tests**: `scrub_moves_value_by_speed`, `shift_scrub_is_ten_times_finer`, `ctrl_scrub_rounds`, `escape_during_drag_restores_start_value`, `drag_sets_egui_dragged_id` (mid-drag `ctx.dragged_id() == Some(id)`), `click_types_expression` (`2*3+1` -> 7.0), `invalid_or_non_finite_text_keeps_value` (`abc`, `1/0`, `nan`, `""`), `up_down_while_typing_steps`, `int_arrows_step_one_and_clamp_at_i32_max`, `value_clamped_to_range`, `slider_only_with_finite_range` (`shows_slider(0,1)` true; `(f64::NEG_INFINITY, 1)`, `(1,1)` false), `eval_expr_cases` (`-(2+3)*2` -> -10, `1,5+1` -> 2.5).
- [ ] **Step 2: Run** `cargo test -p melon_editor spin_slider` -> FAIL (not defined).
- [ ] **Step 3: Implement** per Interfaces.
- [ ] **Step 4: Run** the same -> PASS; `just gate` clean.
- [ ] **Step 5: Commit** `feat(editor): SpinSlider number widget (Godot-style scrub, typed expressions)`

### Task 2: Property layer (`property.rs`) + theme tokens

**Files:**
- Create: `crates/melon_editor/src/property.rs`
- Modify: `crates/melon_editor/src/theme.rs` (tokens: category bar fill/text, section fill per depth (2-3), revert icon colour, change-count text, `LABEL_FRACTION` = 0.4, `INDENT`), `crates/melon_core/Cargo.toml`/root `Cargo.toml` (`bevy_reflect` feature `documentation`)
- Test: in `property.rs`, `theme.rs`

**Interfaces:**
- Produces:
  - `pub fn sentence_case(field: &str) -> String` (`inner_angle` -> "Inner angle", `0` -> "0"); `pub fn title_case(type_name: &str) -> String` (`SpotLight` -> "Spot Light", `AudioSource` -> "Audio Source").
  - `pub fn matches_filter(filter: &str, label: &str, path: &str) -> bool` (spec goal 13; empty filter matches).
  - `pub fn differs(value: &dyn PartialReflect, default: &dyn PartialReflect) -> bool` (`reflect_partial_eq == Some(false)`); `pub fn count_changes(value: &dyn PartialReflect, default: &dyn PartialReflect) -> usize` (struct / tuple struct: recurse fields; leaf: `differs` as 0/1).
  - `pub struct Clipboard { pub type_path: String, pub ron: String }`; `pub fn copy_value(ctx: &egui::Context, value: &dyn PartialReflect, registry: &TypeRegistry)` (egui temp data id `"inspector_clipboard"` + `ctx.copy_text`); `pub fn can_paste(ctx, type_path: &str) -> bool`; `pub fn paste_value(ctx, target: &mut dyn PartialReflect, registry) -> bool`.
  - `pub struct Cx<'a> { pub registry: &'a TypeRegistry, pub filter: &'a str, pub path: String, pub fold_key: egui::Id }`.
  - `pub fn property_row(ui, cx: &mut Cx, id: egui::Id, label: &str, doc: Option<&str>, value: &mut dyn PartialReflect, default: Option<&dyn PartialReflect>, editor: impl FnOnce(&mut egui::Ui, &mut dyn PartialReflect) -> bool) -> bool`: label column (`LABEL_FRACTION` of width), revert arrow after the label when `default` differs (fixed id `id.with("revert")`; click applies the default), tooltip = doc trimmed to 200 chars, right-click menu (Copy Value, Paste Value enabled by `can_paste`, Copy Property Path = `cx.path` + label path, Revert), skipped entirely (returns false, draws nothing) when `!matches_filter`.
  - `pub fn section(ui, cx: &mut Cx, id: egui::Id, title: &str, changes: usize, enabled: Option<&mut bool>, body: impl FnOnce(&mut egui::Ui, &mut Cx) -> bool) -> bool`: foldable, indented, depth-tinted; header shows "(1 change)" / "(N changes)" when folded and `changes > 0`; `enabled` = "On" checkbox, unchecked folds and blocks unfold; fold state in egui memory keyed by `cx.fold_key.with(id)`; force-open while `cx.filter` is non-empty.
  - `pub fn category_bar(ui, cx: &mut Cx, id: egui::Id, title: &str, changes: usize, menu: impl FnOnce(&mut egui::Ui), body: impl FnOnce(&mut egui::Ui, &mut Cx) -> bool) -> bool`: full-width styled bar, fold arrow, right-click and a ⋮ button open `menu`.
- Filter rule for sections: a section draws only if some row in it matches; implement by drawing body into a sub-ui and dropping it when no row reported a match (or a dry-run pass; builder's choice), as long as the test below holds.

- [ ] **Step 1: Failing tests**: `sentence_and_title_case`, `filter_contains_or_subsequence` (`"intens"` matches "Intensity"; `"spa"` matches "Spot angle" via subsequence; `"zzz"` no), `count_changes_counts_leaves` (struct with 3 fields, 2 changed -> 2), `revert_arrow_only_when_different_and_click_restores`, `row_hidden_when_filter_misses`, `section_folded_shows_change_count` ("(2 changes)" text present), `unchecked_section_cannot_unfold`, `section_force_open_while_filtering`, `copy_paste_round_trips_vec3_and_f32`, `paste_disabled_for_other_type`, `copy_property_path_text` (`SpotLight.outer_angle`).
- [ ] **Step 2: Run** `cargo test -p melon_editor property` -> FAIL.
- [ ] **Step 3: Implement**; turn on `documentation`; tokens + token test.
- [ ] **Step 4: Run** -> PASS; `just gate` (workspace builds with the feature).
- [ ] **Step 5: Commit** `feat(editor): shared Inspector property layer (rows, sections, revert, filter, clipboard)`

### Task 3: `reflect_ui` on the property layer

**Files:**
- Modify: `crates/melon_editor/src/inspect.rs`, callers `crates/melon_editor/src/lib.rs:2414`, `crates/melon_editor/src/environment_card.rs:156`

**Interfaces:**
- Consumes: Task 1 `SpinSlider`, Task 2 `Cx`, `property_row`, `section`, `sentence_case`.
- Produces: `pub fn reflect_ui_with(ui, cx: &mut Cx, id: egui::Id, value: &mut dyn PartialReflect, default: Option<&dyn PartialReflect>, widgets: &FieldWidgets) -> bool` (and `reflect_ui(ui, cx, id, value, default)`); `pub fn vector_ui(ui, id, axes: &mut [f32], hint: Option<&EditHint>, linked: Option<&mut bool>) -> bool` (shared with Task 4); `pub fn rotation_ui(ui, id, q: &mut Quat) -> bool` (YXZ degrees, `°`, cache per id in egui memory: `(Quat, Vec3)` kept while the quat is bit-equal, spec Calls).
- Rules: label = `FieldWidget::label` or `sentence_case`; doc from `NamedField::docs()`; hint from the field's `custom_attributes().get::<EditHint>()`, else `WidgetKind::Drag`/`Degrees`/`Slider`, else defaults (float speed 0.01, 3 decimals; int speed 0.1); bool = checkbox "On"; f32/f64/ints via `SpinSlider`; Vec2/3/4 via `vector_ui`; Quat via `rotation_ui`; nested struct = `section` titled `sentence_case(field)`; `Option<Struct>` = `section` with `enabled`; default sub-values passed down from the owner default. Remove the now-unused `float_drag`/`axes_ui`/`quat_ui`; `environment_card::section_widgets` stops building `Drag` from `EditHint` (now automatic).

- [ ] **Step 1: Failing tests** (update the `Sample` struct with an `#[reflect(@EditHint{..})]` field, a doc comment and a nested struct): `labels_are_sentence_case`, `edit_hint_gives_suffix_and_slider`, `doc_comment_is_tooltip`, `bool_shows_on`, `nested_struct_is_section`, `option_struct_is_checkable_section`, `revert_on_reflected_field_restores_default`, `quat_shows_yxz_degrees` (a Quat from `EulerRot::YXZ, 30°,20°,10°` displays 30/20/10), `scrub_through_100_degrees_pitch_does_not_flip` (scrub X from 80 to 100: displayed X == 100, Y and Z unchanged).
- [ ] **Step 2: Run** `cargo test -p melon_editor inspect` -> new tests FAIL.
- [ ] **Step 3: Implement**; update the two callers (lib.rs passes the component's `ReflectDefault` value as `default`, env card the `EnvironmentAsset::default()` section).
- [ ] **Step 4: Run** `cargo test -p melon_editor` -> all PASS (existing inspect tests updated for new ids only).
- [ ] **Step 5: Commit** `feat(editor): reflected fields use the property layer (hints, docs, revert, YXZ rotation)`

### Task 4: Entity Inspector (header, Transform, category bars)

**Files:**
- Modify: `crates/melon_editor/src/lib.rs` (`build_inspector` 2242+, `component_card`, `inspector_card`, remove `vec3_field` / `resettable_drag_value`), `crates/melon_editor/src/theme.rs` if tokens are needed

**Interfaces:**
- Consumes: Tasks 1-3.
- Behaviour: header = editable name (`TextEdit`, fixed id `"inspector_name"`; Enter / focus loss -> `History::rename`; `Err` -> status message, field resets) + Filter Properties field (fixed id `"inspector_filter"`, text kept across selections in egui memory); Transform = `category_bar("Transform")` with Position (`m`, speed 0.05), Rotation (`rotation_ui`), Scale (`vector_ui` with chain, min 0.001, chain state per entity), revert = identity; Mesh row kept (own "Mesh" section above Transform, same widgets); each component = `category_bar(title_case(short name), count_changes vs default)` with menu Reset to default (disabled without `ReflectDefault`), Copy values, Paste values (same type path only), Remove (not Transform); fold key = `EditorId` of the entity (`Cx::fold_key`); WorldEnvironment card unchanged except it draws inside its category bar.
- Each menu action = one undo step (it is a one-frame change; `track` records it).

- [ ] **Step 1: Failing tests** (`InspectorHarness`): `rename_from_header_is_one_step`, `empty_rename_keeps_name_and_shows_message`, `transform_rotation_matches_reflected_quat_numbers`, `scale_chain_keeps_ratios` (scale (1,2,4), linked, X -> 2 gives (2,4,8); a zero axis stays 0), `reset_component_menu_restores_default_one_step`, `copy_paste_component_values`, `paste_values_disabled_for_other_component`, `fold_state_differs_per_entity`, `filter_hides_non_matching_components`, `filter_no_match_shows_message`, `typing_then_selecting_other_entity_does_not_edit_it`, `drag_is_one_undo_step` (scrub Position.x over 5 frames -> one step), `cancelled_drag_records_no_step`.
- [ ] **Step 2: Run** `cargo test -p melon_editor inspector` -> FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p melon_editor` -> PASS; `just gate`.
- [ ] **Step 5: Commit** `feat(editor): Godot-style entity Inspector (header rename, filter, category bars, Transform)`

### Task 5: Asset cards on the property layer

**Files:**
- Modify: `crates/melon_editor/src/environment_card.rs` (drop `title`, use `sentence_case` and `section`; revert writes through the existing pending/write path), `crates/melon_editor/src/material_card.rs` (rows via `property_row`, `SpinSlider` with ranges: metallic/roughness 0..1, normal scale, emissive strength), `crates/melon_editor/src/import_card.rs` (rows; Apply/Revert buttons stay), `lib.rs::asset_card` (read-only rows through `property_row` with `default: None`, Copy Value works)

**Interfaces:**
- Consumes: Tasks 1-3. No undo (spec non-goal); write timing unchanged ("write on release").

- [ ] **Step 1: Failing tests**: `env_section_shows_change_count`, `env_field_revert_writes_default`, `material_roughness_has_slider`, `import_scale_uses_spin_slider`, `asset_card_rows_copyable`; existing env / material / import tests still pass.
- [ ] **Step 2: Run** `cargo test -p melon_editor card` -> FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p melon_editor` -> PASS; `just gate`.
- [ ] **Step 5: Commit** `feat(editor): asset cards use the property layer`

### Task 6: Hints and docs on engine components

**Files:**
- Modify: registered component types in `crates/melon_core/src/` (`local_lights.rs`, `audio.rs`, `physics.rs`, `lod.rs`, `components.rs`, `world_environment.rs`, others found by the test), `Editor::field_widgets` in `lib.rs` (drop entries that an `EditHint` now covers, e.g. SpotLight `Degrees` only if the hint expresses it; keep pickers)

**Interfaces:**
- Produces: `#[reflect(@EditHint { .. })]` + `///` docs on fields: light `range` m, `intensity`, spot angles ° (radians shown as degrees stays `WidgetKind::Degrees`), audio `volume` 0..1, `pitch`, `min/max_distance` m, collider extents / radius / half_height m, friction 0..1, restitution 0..1, rigid body mass kg, damping, character max slope °, offsets m, LOD `screen_height` 0..1, `hysteresis`.

- [ ] **Step 1: Failing test** in `lib.rs` tests: `every_registered_component_field_has_docs` (walk the registry's registered components; every named field's `docs()` non-empty); `spot_and_point_light_fields_have_units` (`range` suffix "m").
- [ ] **Step 2: Run** -> FAIL.
- [ ] **Step 3: Add hints and docs.**
- [ ] **Step 4: Run** `cargo test -p melon_core -p melon_editor` -> PASS; `just gate`.
- [ ] **Step 5: Commit** `feat(core): units, ranges and docs on component fields`

### Task 7: Docs

**Files:** `AGENTS.md` (one "Inspector" gotcha: property layer, `SpinSlider` rules and the undo constraint, `EditHint` on any field, revert from `ReflectDefault`, YXZ rotation cache, fixed ids, clipboard; remove the now-wrong lines in "Inspector enum editing" / "World environment" that describe the old widgets), `docs/ROADMAP.md` row.

- [ ] **Step 1: Write**; **Step 2:** `just test` once (full) -> PASS; **Step 3: Commit** `docs: Inspector property layer`
