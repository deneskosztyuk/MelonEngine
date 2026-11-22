# Inspector UX (Godot-style)

## Intent

Make the Inspector feel like Godot 4's: one consistent, polished row style
everywhere, smart number fields, revert arrows, a filter, right-click menus.
Reference: the user's Godot screenshots (script / Node3D / Node category bars,
WorldEnvironment with an expanded Environment, camera scripts with sliders).
Scope picked by the user: "Feel + menus" (below). Approach picked: A, one
shared property layer that every card draws through.

## Goals

1. **One property layer** (`crates/melon_editor/src/inspector/` or similar):
   `property_row` = label column + editor column + revert arrow + right-click
   menu + tooltip + filter match. Every Inspector surface draws through it:
   reflected components (`reflect_ui`), Transform, the `.env` card, the `.mat`
   card, the import-settings card, the read-only asset card.
2. **Labels**: field names in sentence case (`inner_angle` -> "Inner angle"),
   one shared function (today only `environment_card::title` does it).
   `FieldWidget::label` still overrides.
3. **`SpinSlider` number widget** replacing `DragValue` in the Inspector
   (Godot `EditorSpinSlider`):
   - press + horizontal drag scrubs (small dead zone first); Shift = x0.1
     speed; Ctrl = round to integers; Esc or right mouse during a drag
     restores the value from drag start;
   - click without drag = inline text edit with all text selected; Enter or
     focus loss commits, Esc cancels, Tab moves to the next field; the text
     is evaluated as arithmetic (`+ - * /`, parentheses, unary minus,
     decimals; invalid text = no change); Up/Down while typing = +-step;
   - a thin slider line with a grabber under the value when the field has
     both `min` and `max`; integers get small up/down arrows (+-1);
   - suffix (`m`, `°`, `m/s`) drawn dimmed after the number.
4. **Hints everywhere**: `reflect_ui` reads `#[reflect(@EditHint { .. })]`
   on any reflected struct field (today only the `.env` card does). Add hints
   to the engine's registered components where a unit or range is obvious
   (light range m, intensity, spot angles °, audio volume 0..1, min/max
   distance m, collider extents m, friction/restitution, character slope °,
   etc.). Fields without a hint keep a sensible default (float speed 0.01, 3
   decimals; ints speed 0.1).
5. **Revert arrow** after the label, shown only when the value differs from
   its default: the field of the owner type's `ReflectDefault` instance
   (component, `EnvironmentAsset`, `MaterialAsset`, `ImportSettings`).
   Transform defaults are identity. Click = one undo step (entities) / one
   file write (asset cards). No arrow when the owner has no default.
6. **Category bar per component**: full-width styled header (theme tokens),
   component name in title case, fold arrow, a right-click / ⋮ menu: Reset
   to default, Copy values, Paste values, Remove (not for Transform). Nested
   structs and `.env` sections become foldable sub-sections (indented, tinted
   background, title in sentence case, not the Rust type path).
7. **"(N changes)"** on a folded section or category: count of fields that
   differ from default inside it ("(1 change)" / "(N changes)").
8. **Checkable sections**: an `Option<Struct>` field draws as a section with
   an "On" checkbox in its header; unchecked = folded and cannot unfold.
9. **Bool** = checkbox labelled "On" (Godot). Enums keep the combo.
10. **Vectors**: x/y/z on one row, coloured axis letters (existing
    `AXIS_X/Y/Z`), each a `SpinSlider`; Scale gets a chain toggle (linked =
    editing one axis scales the others by the same ratio; zero axes are left
    alone; state in egui memory per entity, default unlinked). One vector
    editor for Transform and reflected `Vec2/3/4`.
11. **Rotation**: degrees with the `°` suffix, Euler order **YXZ** everywhere
    (Transform used XYZ, reflected `Quat` used YXZ: the same rotation showed
    different numbers; Godot's default is YXZ). While a rotation is being
    edited, the displayed Euler angles are kept (cached per entity + field)
    and re-derived from the quaternion only when it changed elsewhere (gizmo,
    undo, physics), so scrubbing past +-90° does not flip axes.
12. **Header**: entity name as an editable text field (commit on Enter /
    focus loss through `History::rename`), plus a Filter Properties field
    below it.
13. **Filter**: case-insensitive; a row matches if its label or property
    path contains the text or the text is a subsequence of the label. While
    filtering, all sections force-open and sections with no match are hidden.
    Empty filter = normal view. Filter text is per Inspector, kept across
    selection changes.
14. **Right-click on a row**: Copy Value, Paste Value (disabled when the
    clipboard does not parse as the field's type), Copy Property Path
    (`Light.intensity`, `SpotLight.outer_angle`, `Transform.position.x`
    style), Revert (when revertable). Copy writes RON through the reflect
    serializer, Paste parses it with the field's registered type.
15. **Tooltips**: hovering a label shows the field's `///` doc comment
    (bevy_reflect `documentation` feature on in the workspace), trimmed to
    ~200 chars. No doc = no tooltip. Add doc comments where missing on the
    engine's registered component fields.
16. **Fold state per entity**: keyed by the entity's `EditorId` + section path
    (today keyed by type path, so shared across entities); egui memory only.

## Non-goals

Multi-selection editing; a resource picker menu (New / Load / Make Unique /
Show in FileSystem); favourites; scroll position per object; Add Metadata;
persisting fold state to disk; a draggable label/value split; component
icons (no icon set exists; the bar shows the name only); undo for asset
cards (`.env`, `.mat` stay "write on release", not undoable, as today).

## Anti-goals

- One drag gesture must stay one undo step (`History::track`: holds while
  `ctx.dragged_id()` is set or a text field has focus). `SpinSlider` must
  set egui's drag id while scrubbing and use a real `TextEdit` while typing;
  a cancelled drag (Esc/RMB) records no step.
- No change to saved data or scene format; display only (except the new
  `EditHint` attributes and doc comments, which are not serialised).
- No placeholder controls: every menu item works.
- No per-frame allocation that grows with the scene (filter and change
  counts are per visible row).

## Constraints

- egui 0.35, bevy_reflect 0.19. Colours and sizes from `theme::colors` /
  `theme::sizes` (add tokens; no literals).
- Ids: widgets that tests click use fixed ids (`ui.interact(rect, id, ..)`),
  as in `inspect.rs` today; keep `read_response(id)` style tests working.
- `melon_core` stays GPU- and editor-free; `EditHint` stays there.
- `just gate` clean; `cargo test -p melon_editor` and `-p melon_core` pass.

## Approaches

- **A (picked): one shared property layer.** All cards migrate; the three
  header styles and two vector editors become one each. Touches many files;
  undo must keep working.
- B: polish only `reflect_ui`; Transform / `.env` / `.mat` keep their own
  code. Smaller, but two styles side by side and the duplication stays.

## Verification

- Headless egui tests (existing `Harness` / `InspectorHarness` style): scrub
  changes value; Shift scrub moves ~10x less; Esc during drag restores and
  records no undo step; click-to-type with `2*3+1` commits 7; invalid text
  leaves the value; slider line only with min+max; int arrows step 1;
  revert arrow absent at default, present after a change, click restores and
  makes one undo step; "(N changes)" counts; filter hides non-matching rows
  and force-opens sections; Copy/Paste Value round-trips a Vec3 and a
  float, Paste of wrong type is disabled; scale chain keeps ratios; rotation
  shows the same numbers in Transform and a reflected Quat (YXZ); a scrub
  through 100° pitch does not flip; label sentence case; rename commits one
  step; fold state differs per entity.
- Existing Inspector, history, environment-card and material-card tests
  pass (update ids where widgets changed, never weaken assertions).
- Manual (user, dev build): look against the Godot screenshots; drag numbers
  with Shift/Ctrl/Esc; filter; right-click menus; one undo per drag.
- AGENTS.md: replace the scattered Inspector notes with one "Inspector"
  gotcha (property layer, SpinSlider rules, hints, revert defaults, ids).

## Calls (orchestrator, after the builder check)

- **Settings windows** (Physics / Player / Audio / Quality) do not use
  `reflect_ui` (checked: only `lib.rs` and `environment_card.rs` call it), so
  they are out of scope and keep their look.
- **Default comparison** is reflect-level: `PartialReflect::reflect_partial_eq`
  of the field against the same field of the owner's default instance, so
  lists, payload enums and `Option`s get the revert arrow, the change count
  and Copy/Paste like any field. A field whose comparison returns `None`
  counts as unchanged and shows no arrow.
- **Category menu**: Reset disabled when the type has no `ReflectDefault`;
  Paste Values enabled only when the copied value has the same type path;
  Remove hidden for Transform only (as the `×` today).
- **Clipboard**: Copy writes an in-app buffer (type path + RON) and the OS
  clipboard (egui `copy_text`); Paste reads the in-app buffer only (egui has
  no synchronous clipboard read), so "disabled" is decided without OS calls.
- **Rotation cache**: egui memory per (entity, field) holds `(quat, euler)`;
  kept while the current quaternion is bit-equal to the stored one (the
  editor wrote it), re-derived otherwise (gizmo, undo, physics, load).
- **`documentation` feature** of `bevy_reflect` is turned on in the root
  `Cargo.toml`. `abi_fingerprint` hashes type ids, sizes and aligns only, so
  hot reload is unaffected beyond the usual restart after a rebuild.
- **Esc**: `SpinSlider` consumes Esc while dragging or typing (before the
  game-input Esc and other shortcuts see it).

## Left to the builder

Module split and names; exact theme token values and spacing (aim for the
screenshots: ~40% label column, 26 px rows); the arithmetic parser shape;
which components get which hints and doc comments beyond those listed; how
the category bar's menu is opened (right-click and a ⋮ button both fine).
