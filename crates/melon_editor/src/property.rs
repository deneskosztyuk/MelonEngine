//! The Inspector's shared property layer: rows (label, revert arrow, tooltip,
//! right-click menu), foldable sections, category bars, the filter and the
//! value clipboard. Every Inspector surface draws through it.

use egui::{Align, Id, Layout, Sense, Ui, vec2};
use melon_core::bevy_reflect::serde::{TypedReflectDeserializer, TypedReflectSerializer};
use melon_core::bevy_reflect::{PartialReflect, ReflectRef, TypeRegistry};
use serde::de::DeserializeSeed;

use crate::content_view::id_label;
use crate::theme;

/// Longest tooltip, in characters.
const TOOLTIP_CHARS: usize = 200;

/// Words kept upper-case by `sentence_case`.
const ACRONYMS: [&str; 13] = [
    "ao", "gi", "ssao", "ssgi", "ddgi", "lod", "hdr", "ibl", "msaa", "fov", "uv", "id", "rgb",
];

/// `inner_angle` -> "Inner angle"; whole-word acronyms stay upper-case
/// (`gi_intensity` -> "GI intensity").
pub fn sentence_case(field: &str) -> String {
    let words: Vec<String> = field
        .split('_')
        .map(|w| match w {
            w if ACRONYMS.contains(&w) => w.to_uppercase(),
            w => w.to_string(),
        })
        .collect();
    let text = words.join(" ");
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// `SpotLight` -> "Spot Light".
pub fn title_case(type_name: &str) -> String {
    let chars: Vec<char> = type_name.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if i > 0 && c.is_uppercase() {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            if prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower) {
                out.push(' ');
            }
        }
        out.push(c);
    }
    out
}

/// Case-insensitive: the label or property path contains the filter, or the
/// filter is a subsequence of the label. An empty filter matches.
pub fn matches_filter(filter: &str, label: &str, path: &str) -> bool {
    let filter = filter.trim().to_lowercase();
    if filter.is_empty() {
        return true;
    }
    let label = label.to_lowercase();
    if label.contains(&filter) || path.to_lowercase().contains(&filter) {
        return true;
    }
    let mut rest = label.chars();
    filter
        .chars()
        .filter(|c| !c.is_whitespace())
        .all(|c| rest.any(|l| l == c))
}

/// Does the value differ from its default? A comparison that cannot be made
/// counts as unchanged.
pub fn differs(value: &dyn PartialReflect, default: &dyn PartialReflect) -> bool {
    value.reflect_partial_eq(default) == Some(false)
}

/// Leaf fields of a struct or tuple struct that differ from the default.
pub fn count_changes(value: &dyn PartialReflect, default: &dyn PartialReflect) -> usize {
    match (value.reflect_ref(), default.reflect_ref()) {
        (ReflectRef::Struct(v), ReflectRef::Struct(d)) => (0..v.field_len())
            .filter_map(|i| Some(count_changes(v.field_at(i)?, d.field_at(i)?)))
            .sum(),
        (ReflectRef::TupleStruct(v), ReflectRef::TupleStruct(d)) => (0..v.field_len())
            .filter_map(|i| Some(count_changes(v.field(i)?, d.field(i)?)))
            .sum(),
        _ => usize::from(differs(value, default)),
    }
}

/// The copied value: its type path and RON.
#[derive(Clone)]
pub struct Clipboard {
    pub type_path: String,
    pub ron: String,
}

fn clipboard_id() -> Id {
    Id::new("inspector_clipboard")
}

fn type_path_of(value: &dyn PartialReflect) -> String {
    value
        .get_represented_type_info()
        .map_or_else(|| value.reflect_type_path(), |i| i.type_path())
        .to_string()
}

/// Copy the value (RON) to the in-app buffer and the OS clipboard.
pub fn copy_value(ctx: &egui::Context, value: &dyn PartialReflect, registry: &TypeRegistry) {
    let Ok(ron) = ron::ser::to_string(&TypedReflectSerializer::new(value, registry)) else {
        return;
    };
    ctx.copy_text(ron.clone());
    let clip = Clipboard {
        type_path: type_path_of(value),
        ron,
    };
    ctx.data_mut(|d| d.insert_temp(clipboard_id(), clip));
}

/// Is the in-app buffer a value of this type?
pub fn can_paste(ctx: &egui::Context, type_path: &str) -> bool {
    ctx.data(|d| d.get_temp::<Clipboard>(clipboard_id()))
        .is_some_and(|c| c.type_path == type_path)
}

/// Apply the copied value to `target` when it is of the same type.
pub fn paste_value(
    ctx: &egui::Context,
    target: &mut dyn PartialReflect,
    registry: &TypeRegistry,
) -> bool {
    let Some(clip) = ctx.data(|d| d.get_temp::<Clipboard>(clipboard_id())) else {
        return false;
    };
    if clip.type_path != type_path_of(target) {
        return false;
    }
    let Some(registration) = registry.get_with_type_path(&clip.type_path) else {
        return false;
    };
    let Ok(mut de) = ron::Deserializer::from_str(&clip.ron) else {
        return false;
    };
    let Ok(value) = TypedReflectDeserializer::new(registration, registry).deserialize(&mut de)
    else {
        return false;
    };
    target.try_apply(value.as_ref()).is_ok()
}

/// The registry of the asset cards' plain values (numbers, bools, strings,
/// colour arrays), which are not components, so `copy_value` / `paste_value`
/// can serialise them.
pub fn card_registry() -> &'static TypeRegistry {
    static REGISTRY: std::sync::OnceLock<TypeRegistry> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = TypeRegistry::default();
        registry.register::<[f32; 3]>();
        registry.register::<[f32; 4]>();
        registry
    })
}

/// What a property surface draws with. `path` is the property path of the
/// row about to be drawn (`SpotLight.outer_angle`): callers extend it around
/// each `property_row`. `rows` counts the rows that matched the filter.
pub struct Cx<'a> {
    pub registry: &'a TypeRegistry,
    pub filter: &'a str,
    pub path: String,
    pub fold_key: Id,
    /// Nesting depth of sections (tints them).
    pub depth: usize,
    /// Rows drawn (or, in a dry pass, that would be drawn).
    pub rows: usize,
    /// A filter pass that only counts rows: `property_row` and sections draw
    /// nothing, so a section can tell whether any row of it matches.
    pub dry: bool,
}

impl<'a> Cx<'a> {
    pub fn new(registry: &'a TypeRegistry, filter: &'a str, path: &str, fold_key: Id) -> Self {
        Self {
            registry,
            filter,
            path: path.to_string(),
            fold_key,
            depth: 0,
            rows: 0,
            dry: false,
        }
    }
}

fn tooltip(doc: &str) -> String {
    let doc = doc.trim();
    if doc.chars().count() > TOOLTIP_CHARS {
        let cut: String = doc.chars().take(TOOLTIP_CHARS).collect();
        format!("{cut}\u{2026}")
    } else {
        doc.to_string()
    }
}

/// One property: label column, then `editor` (its response rect carries the
/// fixed id `id`). A revert arrow (`id.with("revert")`) follows the label
/// when `default` differs; right-clicking the label opens Copy Value
/// (`id.with("menu_copy")`), Paste Value (`menu_paste`), Copy Property Path
/// (`menu_path`) and Revert (`menu_revert`). Draws nothing (false) when the
/// filter misses. True when the value changed.
#[allow(clippy::too_many_arguments)]
pub fn property_row(
    ui: &mut Ui,
    cx: &mut Cx,
    id: Id,
    label: &str,
    doc: Option<&str>,
    value: &mut dyn PartialReflect,
    default: Option<&dyn PartialReflect>,
    editor: impl FnOnce(&mut Ui, &mut dyn PartialReflect) -> bool,
) -> bool {
    if !matches_filter(cx.filter, label, &cx.path) {
        return false;
    }
    cx.rows += 1;
    if cx.dry {
        return false;
    }
    let mut changed = false;
    let label_width = ui.available_width() * theme::sizes::LABEL_FRACTION;
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            vec2(label_width, theme::sizes::ROW_HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| {
                // The allocation shrinks to its content: pin it to the column.
                ui.set_min_width(label_width);
                let revertable = default.filter(|d| differs(value, *d));
                // Right to left: the arrow's slot first, the label gets the rest.
                let text = ui
                    .with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.allocate_ui_with_layout(
                            vec2(theme::sizes::REVERT_SLOT, theme::sizes::ROW_HEIGHT),
                            Layout::right_to_left(Align::Center),
                            |ui| {
                                let Some(default) = revertable else { return };
                                let arrow =
                                    egui::RichText::new("\u{21ba}").color(theme::colors::REVERT);
                                let revert = id_label(ui, id.with("revert"), arrow, false)
                                    .on_hover_text("Revert to default");
                                if revert.clicked() && value.try_apply(default).is_ok() {
                                    changed = true;
                                }
                            },
                        );
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(label).truncate().sense(Sense::click()))
                        })
                        .inner
                    })
                    .inner;
                let text = match doc.filter(|d| !d.trim().is_empty()) {
                    Some(doc) => text.on_hover_text(tooltip(doc)),
                    None => text,
                };
                text.context_menu(|ui| {
                    let ctx = ui.ctx().clone();
                    if id_label(ui, id.with("menu_copy"), "Copy Value", false).clicked() {
                        copy_value(&ctx, value, cx.registry);
                        ui.close();
                    }
                    let can = can_paste(&ctx, &type_path_of(value));
                    let paste = ui
                        .add_enabled_ui(can, |ui| {
                            id_label(ui, id.with("menu_paste"), "Paste Value", false)
                        })
                        .inner;
                    if paste.clicked() && paste_value(&ctx, value, cx.registry) {
                        changed = true;
                        ui.close();
                    }
                    if id_label(ui, id.with("menu_path"), "Copy Property Path", false).clicked() {
                        ctx.copy_text(cx.path.clone());
                        ui.close();
                    }
                    let revert = ui
                        .add_enabled_ui(revertable.is_some(), |ui| {
                            id_label(ui, id.with("menu_revert"), "Revert", false)
                        })
                        .inner;
                    if let (true, Some(default)) = (revert.clicked(), revertable)
                        && value.try_apply(default).is_ok()
                    {
                        changed = true;
                        ui.close();
                    }
                });
            },
        );
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            let editor = ui.scope(|ui| editor(ui, value));
            // Fixed id over the editor (widget ids are positional).
            ui.interact(editor.response.rect, id, Sense::hover());
            changed |= editor.inner;
        });
    });
    changed
}

/// Arrow, then the clickable title; true when either was clicked. Call
/// inside a `ui.horizontal`. Fixed ids `id.with("header")`, `id.with("arrow")`.
fn fold_header(ui: &mut Ui, id: Id, title: &str, open: bool, color: egui::Color32) -> bool {
    let (_, rect) = ui.allocate_space(vec2(12.0, theme::sizes::ROW_HEIGHT));
    let arrow = ui.interact(rect, id.with("arrow"), Sense::click());
    let c = rect.center();
    let (a, b) = (3.5, 2.5);
    let points = if open {
        vec![c + vec2(-a, -b), c + vec2(a, -b), c + vec2(0.0, b + 1.0)]
    } else {
        vec![c + vec2(-b, -a), c + vec2(-b, a), c + vec2(b + 1.0, 0.0)]
    };
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        color,
        egui::Stroke::NONE,
    ));
    let text = id_label(
        ui,
        id.with("header"),
        egui::RichText::new(title).color(color),
        false,
    );
    arrow.clicked() || text.clicked()
}

fn changes_text(changes: usize) -> String {
    if changes == 1 {
        "(1 change)".to_string()
    } else {
        format!("({changes} changes)")
    }
}

/// A filter dry run of `body`: does any row of it match?
fn any_row_matches(
    ui: &mut Ui,
    cx: &mut Cx,
    body: &mut impl FnMut(&mut Ui, &mut Cx) -> bool,
) -> bool {
    let rows = cx.rows;
    cx.dry = true;
    body(ui, cx);
    cx.dry = false;
    let any = cx.rows > rows;
    cx.rows = rows;
    any
}

/// A foldable, indented sub-section tinted by depth. Folded with changes it
/// shows "(N changes)". `enabled` adds an "On" checkbox (`id.with("on")`):
/// unchecked = folded and cannot unfold. Fold state lives in egui memory
/// under `cx.fold_key.with(id)` (open by default); a non-empty filter opens
/// every section and hides those without a matching row. In a dry pass
/// `body` must draw only through `property_row` / `section`.
pub fn section(
    ui: &mut Ui,
    cx: &mut Cx,
    id: Id,
    title: &str,
    changes: usize,
    enabled: Option<&mut bool>,
    mut body: impl FnMut(&mut Ui, &mut Cx) -> bool,
) -> bool {
    let on = enabled.as_deref().copied().unwrap_or(true);
    if cx.dry {
        return on && {
            body(ui, cx);
            false
        };
    }
    let filtering = !cx.filter.is_empty();
    if filtering && !any_row_matches(ui, cx, &mut body) {
        return false;
    }
    let open_id = cx.fold_key.with(id);
    let stored = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(true);
    let open = on && (stored || filtering);
    let mut changed = false;
    let fill = theme::colors::SECTION_FILLS[cx.depth.min(2)];
    egui::Frame::new()
        .fill(fill)
        .corner_radius(theme::sizes::RADIUS)
        .inner_margin(theme::sizes::SPACING / 2.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if fold_header(ui, id, title, open, theme::colors::TEXT) && on {
                    ui.data_mut(|d| d.insert_temp(open_id, !stored));
                }
                if !open && changes > 0 {
                    ui.label(
                        egui::RichText::new(changes_text(changes))
                            .color(theme::colors::CHANGE_COUNT),
                    );
                }
                if let Some(enabled) = enabled {
                    let check = ui.checkbox(enabled, "On");
                    ui.interact(check.rect, id.with("on"), Sense::hover());
                    if check.changed() {
                        changed = true;
                        ui.data_mut(|d| d.insert_temp(open_id, *enabled));
                    }
                }
            });
            if open {
                ui.scope(|ui| {
                    ui.spacing_mut().indent = theme::sizes::INDENT;
                    ui.indent(id.with("indent"), |ui| {
                        cx.depth += 1;
                        changed |= body(ui, cx);
                        cx.depth -= 1;
                    });
                });
            }
        });
    changed
}

/// A component's full-width bar: fold arrow, `title`, "(N changes)" when
/// folded, and a "\u{2026}" button (`id.with("menu")`) opening `menu`. Fold
/// state as in `section`; the filter hides a bar without a matching row.
pub fn category_bar(
    ui: &mut Ui,
    cx: &mut Cx,
    id: Id,
    title: &str,
    changes: usize,
    menu: impl FnOnce(&mut Ui),
    mut body: impl FnMut(&mut Ui, &mut Cx) -> bool,
) -> bool {
    let filtering = !cx.filter.is_empty();
    if filtering && !any_row_matches(ui, cx, &mut body) {
        return false;
    }
    let open_id = cx.fold_key.with(id);
    let stored = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(true);
    let open = stored || filtering;
    egui::Frame::new()
        .fill(theme::colors::CATEGORY_FILL)
        .corner_radius(theme::sizes::RADIUS)
        .inner_margin(theme::sizes::SPACING / 2.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if fold_header(ui, id, title, open, theme::colors::CATEGORY_TEXT) {
                    ui.data_mut(|d| d.insert_temp(open_id, !stored));
                }
                if !open && changes > 0 {
                    ui.label(
                        egui::RichText::new(changes_text(changes))
                            .color(theme::colors::CHANGE_COUNT),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let button = ui.menu_button("\u{2026}", menu);
                    ui.interact(button.response.rect, id.with("menu"), Sense::hover());
                });
            });
        });
    if open {
        let mut changed = false;
        ui.add_space(theme::sizes::SPACING / 2.0);
        changed |= body(ui, cx);
        return changed;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton};
    use melon_core::bevy_reflect::{self, Reflect};
    use melon_core::glam::Vec3;
    use melon_core::{Vec3Reflect, bevy_reflect::std_traits::ReflectDefault};

    #[derive(Reflect, Clone, Default, Debug, PartialEq)]
    #[reflect(Default)]
    struct Three {
        a: f32,
        b: f32,
        c: f32,
    }

    #[derive(Reflect, Clone, PartialEq, Debug)]
    struct Holder {
        #[reflect(remote = Vec3Reflect)]
        v: Vec3,
    }

    fn registry() -> TypeRegistry {
        let mut r = TypeRegistry::default();
        r.register::<Three>();
        r.register::<Holder>();
        r
    }

    #[test]
    fn sentence_and_title_case() {
        assert_eq!(sentence_case("inner_angle"), "Inner angle");
        assert_eq!(sentence_case("0"), "0");
        assert_eq!(title_case("SpotLight"), "Spot Light");
        assert_eq!(title_case("AudioSource"), "Audio Source");
        assert_eq!(title_case("Transform"), "Transform");
    }

    #[test]
    fn sentence_case_keeps_acronyms() {
        assert_eq!(sentence_case("ao"), "AO");
        assert_eq!(sentence_case("gi"), "GI");
        assert_eq!(sentence_case("gi_intensity"), "GI intensity");
        assert_eq!(sentence_case("sky_hdr_ibl"), "Sky HDR IBL");
        assert_eq!(sentence_case("ssao_radius"), "SSAO radius");
        assert_eq!(sentence_case("fov"), "FOV");
        assert_eq!(sentence_case("idle"), "Idle");
        assert_eq!(sentence_case("grid_size"), "Grid size");
    }

    #[test]
    fn editors_align_in_a_card() {
        let ctx = egui::Context::default();
        let reg = registry();
        let mut values = [1.0f32, 2.0, 3.0];
        let labels = [
            "Scale",
            "Wind direction",
            "A rather long label that must truncate",
        ];
        let run = |values: &mut [f32; 3]| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(260.0, 400.0),
                )),
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                let mut cx = Cx::new(&reg, "", "P", Id::new("fold"));
                for (i, v) in values.iter_mut().enumerate() {
                    // Row 0 matches its default; the others show a revert arrow.
                    let default = if i == 0 { *v } else { 0.0f32 };
                    property_row(
                        ui,
                        &mut cx,
                        Id::new(("row", i)),
                        labels[i],
                        None,
                        v,
                        Some(&default),
                        |ui, _| {
                            ui.add(egui::Slider::new(&mut 0.5f32, 0.0..=1.0));
                            false
                        },
                    );
                }
            });
        };
        for _ in 0..3 {
            run(&mut values);
        }
        let xs: Vec<f32> = (0..3)
            .map(|i| ctx.read_response(Id::new(("row", i))).unwrap().rect.left())
            .collect();
        assert!(
            (xs[0] - xs[1]).abs() < 0.5 && (xs[1] - xs[2]).abs() < 0.5,
            "{xs:?}"
        );
    }

    #[test]
    fn filter_contains_or_subsequence() {
        assert!(matches_filter("intens", "Intensity", "Light.intensity"));
        assert!(matches_filter("spa", "Spot angle", "SpotLight.angle"));
        assert!(matches_filter("INTENS", "Intensity", ""));
        assert!(matches_filter("light.int", "Intensity", "Light.intensity"));
        assert!(!matches_filter("zzz", "Intensity", "Light.intensity"));
        assert!(matches_filter("", "x", ""));
    }

    #[test]
    fn count_changes_counts_leaves() {
        let v = Three {
            a: 1.0,
            b: 0.0,
            c: 2.0,
        };
        assert_eq!(count_changes(&v, &Three::default()), 2);
        assert_eq!(count_changes(&Three::default(), &Three::default()), 0);
    }

    #[test]
    fn count_changes_recurses_into_nested_structs() {
        // Two changed leaves inside one nested struct count 2, not 1.
        let v = Holder {
            v: Vec3::new(1.0, 2.0, 0.0),
        };
        assert_eq!(count_changes(&v, &Holder { v: Vec3::ZERO }), 2);
    }

    /// One property row (a float with a default) or section, headless.
    struct Harness {
        ctx: egui::Context,
        reg: TypeRegistry,
        time: f64,
        filter: String,
        value: f32,
        default: f32,
        enabled: bool,
        body_runs: usize,
        copied: Vec<String>,
    }

    fn row_id() -> Id {
        Id::new("row")
    }

    impl Harness {
        fn new() -> Self {
            let mut h = Self {
                ctx: egui::Context::default(),
                reg: registry(),
                time: 0.0,
                filter: String::new(),
                value: 1.0,
                default: 1.0,
                enabled: true,
                body_runs: 0,
                copied: Vec::new(),
            };
            h.row(vec![]);
            h
        }

        fn run(
            &mut self,
            events: Vec<Event>,
            draw: impl FnOnce(&mut Ui, &mut Cx, &mut f32, f32, &mut bool, &mut usize) -> bool,
        ) -> (bool, String) {
            self.time += 0.05;
            let input = egui::RawInput {
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let (reg, filter) = (&self.reg, self.filter.clone());
            let mut changed = false;
            let (value, default) = (&mut self.value, self.default);
            let (enabled, runs) = (&mut self.enabled, &mut self.body_runs);
            let mut draw = Some(draw);
            let out = self.ctx.run_ui(input, |ui| {
                let Some(draw) = draw.take() else { return };
                let mut cx = Cx::new(reg, &filter, "SpotLight.outer_angle", Id::new("fold"));
                changed = draw(ui, &mut cx, value, default, enabled, runs);
            });
            let mut shown = String::new();
            for clipped in &out.shapes {
                shown.push_str(&format!("{:?}", clipped.shape));
            }
            for command in &out.platform_output.commands {
                if let egui::OutputCommand::CopyText(text) = command {
                    self.copied.push(text.clone());
                }
            }
            (changed, shown)
        }

        fn row(&mut self, events: Vec<Event>) -> (bool, String) {
            self.run(events, |ui, cx, value, default, _, _| {
                property_row(
                    ui,
                    cx,
                    row_id(),
                    "Outer angle",
                    Some("Cone size."),
                    value,
                    Some(&default),
                    |ui, v| {
                        ui.label(format!("{v:?}"));
                        false
                    },
                )
            })
        }

        fn section(&mut self, events: Vec<Event>, changes: usize, checkable: bool) -> String {
            self.run(events, |ui, cx, value, _, enabled, runs| {
                let enabled = checkable.then_some(enabled);
                section(ui, cx, row_id(), "Cone", changes, enabled, |ui, cx| {
                    *runs += 1;
                    property_row(
                        ui,
                        cx,
                        row_id().with("r"),
                        "Angle",
                        None,
                        value,
                        None,
                        |_, _| false,
                    )
                })
            })
            .1
        }

        fn button(pos: egui::Pos2, button: PointerButton, pressed: bool) -> Event {
            Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            }
        }

        fn center(&self, id: Id) -> egui::Pos2 {
            self.ctx
                .read_response(id)
                .unwrap_or_else(|| panic!("no widget {id:?}"))
                .rect
                .center()
        }

        /// Click widget `id`, redrawing with `draw` each frame.
        fn click(&mut self, id: Id, mut draw: impl FnMut(&mut Self, Vec<Event>)) {
            let pos = self.center(id);
            draw(self, vec![Event::PointerMoved(pos)]);
            draw(self, vec![Self::button(pos, PointerButton::Primary, true)]);
            draw(self, vec![Self::button(pos, PointerButton::Primary, false)]);
            draw(self, vec![]);
        }
    }

    #[test]
    fn revert_arrow_only_when_different_and_click_restores() {
        let mut h = Harness::new();
        h.row(vec![]);
        assert!(h.ctx.read_response(row_id().with("revert")).is_none());
        h.value = 5.0;
        h.row(vec![]);
        h.row(vec![]);
        h.click(row_id().with("revert"), |h, e| {
            h.row(e);
        });
        assert_eq!(h.value, 1.0);
        h.row(vec![]);
        h.row(vec![]);
        assert!(h.ctx.read_response(row_id().with("revert")).is_none());
    }

    #[test]
    fn row_hidden_when_filter_misses() {
        let mut h = Harness::new();
        h.filter = "zzz".into();
        h.row(vec![]);
        h.row(vec![]);
        // The shared id of an earlier frame may linger; the editor text must not draw.
        let (_, shown) = h.row(vec![]);
        assert!(!shown.contains("Outer angle"), "{shown}");
        h.filter = "outer".into();
        let (_, shown) = h.row(vec![]);
        assert!(shown.contains("Outer angle"));
    }

    #[test]
    fn section_folded_shows_change_count() {
        let mut h = Harness::new();
        h.section(vec![], 2, false);
        h.section(vec![], 2, false);
        assert!(h.body_runs > 0);
        h.click(row_id().with("header"), |h, e| {
            h.section(e, 2, false);
        });
        let before = h.body_runs;
        let shown = h.section(vec![], 2, false);
        assert_eq!(h.body_runs, before, "folded: body not drawn");
        assert!(shown.contains("(2 changes)"), "{shown}");
        let shown = h.section(vec![], 1, false);
        assert!(shown.contains("(1 change)"));
    }

    #[test]
    fn unchecked_section_cannot_unfold() {
        let mut h = Harness::new();
        h.enabled = false;
        h.section(vec![], 0, true);
        h.section(vec![], 0, true);
        assert_eq!(h.body_runs, 0);
        h.click(row_id().with("header"), |h, e| {
            h.section(e, 0, true);
        });
        assert_eq!(h.body_runs, 0, "still folded after a click");
        h.click(row_id().with("on"), |h, e| {
            h.section(e, 0, true);
        });
        assert!(h.enabled);
        h.section(vec![], 0, true);
        assert!(h.body_runs > 0, "checking opens it");
    }

    #[test]
    fn section_force_open_while_filtering() {
        let mut h = Harness::new();
        h.section(vec![], 0, false);
        h.click(row_id().with("header"), |h, e| {
            h.section(e, 0, false);
        });
        let folded = h.body_runs;
        h.section(vec![], 0, false);
        assert_eq!(h.body_runs, folded);
        h.filter = "angle".into();
        let shown = h.section(vec![], 0, false);
        assert!(shown.contains("Angle"));
        h.filter = "zzz".into();
        let runs = h.body_runs;
        let shown = h.section(vec![], 0, false);
        assert!(
            !shown.contains("Cone"),
            "a section without a match is hidden"
        );
        // Only dry passes ran.
        assert!(h.body_runs > runs);
    }

    #[test]
    fn copy_paste_round_trips_vec3_and_f32() {
        let ctx = egui::Context::default();
        let reg = registry();
        let mut a = 2.5f32;
        copy_value(&ctx, &a, &reg);
        assert!(can_paste(&ctx, "f32"));
        a = 0.0;
        assert!(paste_value(&ctx, &mut a, &reg));
        assert_eq!(a, 2.5);

        let holder = Holder {
            v: Vec3::new(1.0, 2.0, 3.0),
        };
        let mut other = Holder { v: Vec3::ZERO };
        let src = match holder.reflect_ref() {
            ReflectRef::Struct(s) => s.field("v").unwrap(),
            _ => unreachable!(),
        };
        copy_value(&ctx, src, &reg);
        let dst = match other.reflect_mut() {
            bevy_reflect::ReflectMut::Struct(s) => s.field_mut("v").unwrap(),
            _ => unreachable!(),
        };
        assert!(paste_value(&ctx, dst, &reg));
        assert_eq!(other.v, holder.v);
    }

    #[test]
    fn paste_disabled_for_other_type() {
        let ctx = egui::Context::default();
        let reg = registry();
        assert!(!can_paste(&ctx, "f32"), "nothing copied yet");
        copy_value(&ctx, &1.0f32, &reg);
        assert!(!can_paste(&ctx, "bool"));
        let mut flag = true;
        assert!(!paste_value(&ctx, &mut flag, &reg));
        assert!(flag);
    }

    #[test]
    fn copy_property_path_text() {
        let mut h = Harness::new();
        h.row(vec![]);
        // The label text starts at the left edge of the column.
        let pos = egui::pos2(10.0, h.center(row_id()).y);
        h.row(vec![Event::PointerMoved(pos)]);
        h.row(vec![Harness::button(pos, PointerButton::Secondary, true)]);
        h.row(vec![Harness::button(pos, PointerButton::Secondary, false)]);
        h.row(vec![]);
        h.click(row_id().with("menu_path"), |h, e| {
            h.row(e);
        });
        assert_eq!(h.copied, ["SpotLight.outer_angle"]);
    }
}
