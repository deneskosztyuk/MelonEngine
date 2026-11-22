//! Generic editor for reflected values: one widget per reflected field kind.

use melon_core::bevy_reflect::{
    PartialReflect, ReflectMut, ReflectRef, TypeInfo, TypeRegistry,
    enums::{DynamicEnum, DynamicVariant, Enum, VariantInfo},
    list::List,
    std_traits::ReflectDefault,
    structs::DynamicStruct,
    tuple::DynamicTuple,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use melon_core::glam::{EulerRot, Quat, Vec2, Vec3, Vec4};

use melon_core::{EditHint, ReflectVariantDefaults};

use crate::content::{self, AssetDrag};
use crate::content_view::id_label;
use crate::property::{Cx, count_changes, property_row, section, sentence_case};
use crate::spin_slider::SpinSlider;
use crate::{inspector_value, theme};

const FLOAT_SPEED: f64 = 0.01;

/// How one top-level field of a component is drawn instead of its default
/// editor (by field name). The caller builds these per component type.
pub struct FieldWidget {
    /// Row label; the field name when `None`.
    pub label: Option<std::borrow::Cow<'static, str>>,
    pub kind: WidgetKind,
}

pub enum WidgetKind {
    /// A `String` picked from a list. A value not in it shows as missing.
    Choice(Vec<String>),
    /// A `String` asset path: a picker of the files under `<root>/assets`
    /// with one of the extensions, and a drop target for Content Browser drags.
    Asset {
        root: PathBuf,
        extensions: &'static [&'static str],
    },
    /// A `u32` bit mask of collision layers: a dropdown with one checkbox per
    /// layer (labelled by the given names, `Layer N` when empty).
    Layers(Vec<String>),
    /// An `f32` slider.
    Slider { min: f32, max: f32 },
    /// A `Vec<MaterialSlot>`: one picker per mesh part (`.mat` files under
    /// `<root>/assets`), each a drop target for Content Browser drags.
    Materials { root: PathBuf },
    /// An `f32` angle stored in radians, shown and edited in degrees.
    Degrees { min: f32, max: f32 },
    /// A linear `Vec3` colour edited with a colour picker.
    Color,
    /// A linear `Vec3` colour that may exceed 1: a colour button on the
    /// colour divided by its largest channel plus an intensity drag value
    /// (that channel).
    HdrColor,
    /// A `melon_core::AssetRef`: `Asset`'s picker and drop target on its
    /// path; a change also sets the GUID from the file's `.meta`.
    AssetRef {
        root: PathBuf,
        extensions: &'static [&'static str],
    },
}

/// An angle stored in radians as a number in degrees. The stored value
/// is only touched when the user edits it, so drawing never drifts it.
pub(crate) fn degrees_field(
    ui: &mut egui::Ui,
    id: egui::Id,
    radians: &mut f32,
    min: f32,
    max: f32,
) -> bool {
    let mut degrees = f64::from(radians.to_degrees());
    let slider = SpinSlider::new(&mut degrees)
        .range(f64::from(min), f64::from(max))
        .speed(0.5)
        .decimals(1)
        .suffix("\u{b0}");
    let changed = slider.show(ui, id).changed();
    if changed {
        *radians = (degrees as f32).to_radians();
    }
    changed
}

/// An HDR colour as (colour with largest channel 1, intensity); black is
/// white at intensity 0.
fn hdr_split(v: Vec3) -> (Vec3, f32) {
    let max = v.max_element();
    if max > 0.0 {
        (v / max, max)
    } else {
        (Vec3::ONE, 0.0)
    }
}

/// A picked colour at the given intensity: the pick is renormalised to a
/// largest channel of 1 (its picker value would otherwise shrink the
/// intensity every frame); a black pick keeps the previous colour.
fn hdr_pick(pick: Vec3, previous: Vec3, intensity: f32) -> Vec3 {
    // Picking a colour on black brings it to intensity 1.
    let k = if intensity > 0.0 { intensity } else { 1.0 };
    let max = pick.max_element();
    let colour = if max > 0.0 { pick / max } else { previous };
    colour * k
}

/// Colour button + intensity number for a linear `Vec3` of any brightness.
/// Only an edit rewrites the value, so drawing never drifts it.
fn hdr_color_field(ui: &mut egui::Ui, id: egui::Id, v: &mut Vec3) -> bool {
    let (colour, intensity) = hdr_split(*v);
    let mut intensity = f64::from(intensity);
    let mut rgb = colour.to_array();
    let mut changed = false;
    ui.horizontal(|ui| {
        if ui.color_edit_button_rgb(&mut rgb).changed() {
            *v = hdr_pick(Vec3::from_array(rgb), colour, intensity as f32);
            changed = true;
        }
        let slider = SpinSlider::new(&mut intensity)
            .range(0.0, 100.0)
            .speed(0.01)
            .decimals(2);
        if slider.show(ui, id.with("intensity")).changed() {
            *v = colour * intensity as f32;
            changed = true;
        }
    });
    changed
}

/// A picker of the files under `<root>/assets` with one of `extensions`,
/// and a drop target for Content Browser drags. An empty path shows `None`,
/// a path that is not a file is flagged missing.
pub(crate) fn asset_field(
    ui: &mut egui::Ui,
    id: egui::Id,
    v: &mut String,
    root: &Path,
    extensions: &[&str],
) -> bool {
    let mut changed = false;
    let missing = !v.is_empty() && !root.join(&*v).is_file();
    let text = if missing {
        format!("{v} (missing)")
    } else {
        choice_label(v, std::slice::from_ref(v))
    };
    let combo = egui::ComboBox::from_id_salt(id)
        .wrap_mode(egui::TextWrapMode::Truncate)
        .selected_text(text)
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            // Listed only while the dropdown is open.
            if ui.selectable_label(v.is_empty(), "None").clicked() {
                v.clear();
                changed = true;
            }
            for path in content::asset_list(root, extensions) {
                if ui
                    .selectable_label(*v == path, &path)
                    .on_hover_text(&path)
                    .clicked()
                {
                    *v = path;
                    changed = true;
                }
            }
        });
    // A file dragged from the Content Browser replaces it.
    let drop = ui.interact(combo.response.rect, id.with("drop"), egui::Sense::hover());
    if let Some(drag) = drop.dnd_release_payload::<AssetDrag>()
        && let Some(path) = dropped_asset(root, &drag.path, extensions)
    {
        *v = path;
        changed = true;
    }
    changed
}

pub type FieldWidgets = HashMap<&'static str, FieldWidget>;

/// Dropdown text: the value, flagged when it is not one of `choices`.
fn choice_label(value: &str, choices: &[String]) -> String {
    if value.is_empty() {
        "None".to_string()
    } else if choices.iter().any(|c| c == value) {
        value.to_string()
    } else {
        format!("{value} (missing)")
    }
}

/// Dropdown text of a layer mask: `Nothing`, `Everything` or the layer names.
fn layers_summary(mask: u32, names: &[String]) -> String {
    match mask {
        0 => "Nothing".to_string(),
        u32::MAX => "Everything".to_string(),
        _ => (0..32)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| layer_label(names, i))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn layer_label(names: &[String], i: usize) -> String {
    match names.get(i) {
        Some(name) if !name.trim().is_empty() => name.clone(),
        _ => format!("Layer {i}"),
    }
}

/// The project-relative path of a dragged file when it has a wanted extension.
fn dropped_asset(root: &Path, dragged: &Path, extensions: &[&str]) -> Option<String> {
    let rel = melon_core::assets::project_relative(root, dragged)?;
    content::has_extension(&rel, extensions).then_some(rel)
}

/// Put the `.mat` file `dragged` on slot `index` (or add a slot for
/// `None`); false when it is not a project material.
fn drop_material(
    root: &Path,
    slots: &mut Vec<melon_core::MaterialSlot>,
    index: Option<usize>,
    dragged: &Path,
) -> bool {
    let Some(rel) = dropped_asset(root, dragged, &["mat"]) else {
        return false;
    };
    let slot = crate::material_assign::slot_for(root, &rel);
    match index {
        Some(i) if i < slots.len() => slots[i] = slot,
        _ => slots.push(slot),
    }
    true
}

/// The editor for a field with a `FieldWidget`; `None` when the value is not
/// of the type the widget edits (the default editor draws it then).
fn widget_ui(
    ui: &mut egui::Ui,
    id: egui::Id,
    value: &mut dyn PartialReflect,
    widget: &WidgetKind,
) -> Option<bool> {
    match widget {
        WidgetKind::Slider { min, max } => {
            let v = value.try_downcast_mut::<f32>()?;
            let mut x = f64::from(*v);
            let slider = SpinSlider::new(&mut x)
                .range(f64::from(*min), f64::from(*max))
                .speed(f64::from((*max - *min) / 200.0));
            let changed = slider.show(ui, id.with("spin")).changed();
            if changed {
                *v = x as f32;
            }
            Some(changed)
        }
        WidgetKind::Layers(names) => {
            let v = value.try_downcast_mut::<u32>()?;
            let mut changed = false;
            egui::ComboBox::from_id_salt(id.with("combo"))
                .wrap_mode(egui::TextWrapMode::Truncate)
                .selected_text(layers_summary(*v, names))
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show_ui(ui, |ui| {
                    for i in 0..32usize {
                        let mut on = *v & (1 << i) != 0;
                        let check = ui.checkbox(&mut on, layer_label(names, i));
                        // Fixed id over the checkbox (widget ids are positional).
                        ui.interact(check.rect, id.with("layer").with(i), egui::Sense::hover());
                        if check.changed() {
                            *v ^= 1 << i;
                            changed = true;
                        }
                    }
                });
            Some(changed)
        }
        WidgetKind::Choice(choices) => {
            let v = value.try_downcast_mut::<String>()?;
            let mut changed = false;
            egui::ComboBox::from_id_salt(id)
                .wrap_mode(egui::TextWrapMode::Truncate)
                .selected_text(choice_label(v, choices))
                .show_ui(ui, |ui| {
                    for choice in choices {
                        if ui.selectable_label(v == choice, choice).clicked() && v != choice {
                            v.clone_from(choice);
                            changed = true;
                        }
                    }
                });
            Some(changed)
        }
        WidgetKind::Materials { root } => {
            let slots = value.try_downcast_mut::<Vec<melon_core::MaterialSlot>>()?;
            let mut changed = false;
            for i in 0..slots.len() {
                ui.horizontal(|ui| {
                    ui.label(format!("Part {i}"));
                    let current = slots[i].path.clone();
                    let text = if current.is_empty() {
                        "Keep glTF material".to_string()
                    } else {
                        current.clone()
                    };
                    let combo = egui::ComboBox::from_id_salt(id.with(i))
                        .wrap_mode(egui::TextWrapMode::Truncate)
                        .selected_text(text)
                        .width(ui.available_width())
                        .truncate()
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(current.is_empty(), "Keep glTF material")
                                .clicked()
                            {
                                slots[i] = melon_core::MaterialSlot::default();
                                changed = true;
                            }
                            for path in content::asset_list(root, &["mat"]) {
                                if ui.selectable_label(current == path, &path).clicked() {
                                    slots[i] = crate::material_assign::slot_for(root, &path);
                                    changed = true;
                                }
                            }
                        });
                    let drop = ui.interact(
                        combo.response.rect,
                        id.with(("drop", i)),
                        egui::Sense::hover(),
                    );
                    if let Some(drag) = drop.dnd_release_payload::<AssetDrag>() {
                        changed |= drop_material(root, slots, Some(i), &drag.path);
                    }
                });
            }
            let add = ui.button("Add part");
            if add.clicked() {
                slots.push(melon_core::MaterialSlot::default());
                changed = true;
            }
            // A material dropped on the button adds a part with it.
            if let Some(drag) = ui
                .interact(add.rect, id.with("add_drop"), egui::Sense::hover())
                .dnd_release_payload::<AssetDrag>()
            {
                changed |= drop_material(root, slots, None, &drag.path);
            }
            Some(changed)
        }
        WidgetKind::Asset { root, extensions } => {
            let v = value.try_downcast_mut::<String>()?;
            Some(asset_field(ui, id, v, root, extensions))
        }
        WidgetKind::AssetRef { root, extensions } => {
            let v = value.try_downcast_mut::<melon_core::AssetRef>()?;
            let mut path = v.path.clone();
            let changed = asset_field(ui, id, &mut path, root, extensions);
            if changed {
                let guid = crate::material_assign::slot_for(root, &path).guid;
                *v = melon_core::AssetRef { guid, path };
            }
            Some(changed)
        }
        WidgetKind::Degrees { min, max } => {
            let v = value.try_downcast_mut::<f32>()?;
            Some(degrees_field(ui, id.with("spin"), v, *min, *max))
        }
        WidgetKind::HdrColor => {
            let v = value.try_downcast_mut::<Vec3>()?;
            Some(hdr_color_field(ui, id, v))
        }
        WidgetKind::Color => {
            let v = value.try_downcast_mut::<Vec3>()?;
            let mut rgb = v.to_array();
            let changed = ui.color_edit_button_rgb(&mut rgb).changed();
            if changed {
                *v = Vec3::from_array(rgb);
            }
            Some(changed)
        }
    }
}

/// Edit `value` in place. A struct or tuple struct draws one property row per
/// field (`property_row`: label from the field name in sentence case, the
/// field's doc comment as tooltip, a revert arrow against `default`); each
/// row's editor gets the id `id.with(field_name)` (nested fields
/// `id.with(field).with(sub_field)`). A nested struct is a `section` whose
/// header has the fixed id `id.with(field).with("header")`. `cx.registry`
/// supplies default values for new `Option` contents and list elements.
/// `cx.path` is the property path of `value`. True when the user changed
/// something.
pub fn reflect_ui(
    ui: &mut egui::Ui,
    cx: &mut Cx,
    id: egui::Id,
    value: &mut dyn PartialReflect,
    default: Option<&dyn PartialReflect>,
) -> bool {
    reflect_ui_with(ui, cx, id, value, default, &FieldWidgets::new())
}

/// `reflect_ui`, with `widgets` replacing the editors of named top-level fields.
pub fn reflect_ui_with(
    ui: &mut egui::Ui,
    cx: &mut Cx,
    id: egui::Id,
    value: &mut dyn PartialReflect,
    default: Option<&dyn PartialReflect>,
    widgets: &FieldWidgets,
) -> bool {
    match value.reflect_ref() {
        ReflectRef::Struct(_) | ReflectRef::TupleStruct(_) => {
            fields_ui(ui, cx, id, value, default, widgets)
        }
        _ => value_ui(ui, id, value, cx.registry, None),
    }
}

/// Field `i` of a struct or tuple struct default.
fn default_field(default: Option<&dyn PartialReflect>, i: usize) -> Option<&dyn PartialReflect> {
    match default?.reflect_ref() {
        ReflectRef::Struct(s) => s.field_at(i),
        ReflectRef::TupleStruct(s) => s.field(i),
        _ => None,
    }
}

/// Doc comment and `EditHint` of field `i`.
fn field_meta(value: &dyn PartialReflect, i: usize) -> (Option<&'static str>, Option<EditHint>) {
    let hint =
        |a: &melon_core::bevy_reflect::attributes::CustomAttributes| a.get::<EditHint>().copied();
    match value.get_represented_type_info() {
        Some(TypeInfo::Struct(s)) => s
            .field_at(i)
            .map(|f| (f.docs(), hint(f.custom_attributes()))),
        Some(TypeInfo::TupleStruct(s)) => s
            .field_at(i)
            .map(|f| (f.docs(), hint(f.custom_attributes()))),
        _ => None,
    }
    .unwrap_or_default()
}

/// A glam vector or quaternion (reflected through a remote wrapper): one
/// editor, not a section.
fn is_glam(v: &dyn PartialReflect) -> bool {
    v.try_downcast_ref::<Vec2>().is_some()
        || v.try_downcast_ref::<Vec3>().is_some()
        || v.try_downcast_ref::<Vec4>().is_some()
        || v.try_downcast_ref::<Quat>().is_some()
}

/// An enum (not an `Option`) with at least one variant that carries fields.
fn is_payload_enum(v: &dyn PartialReflect) -> bool {
    !v.reflect_type_path().starts_with("core::option::Option<")
        && matches!(v.get_represented_type_info(), Some(TypeInfo::Enum(info))
            if info.iter().any(|v| !matches!(v, VariantInfo::Unit(_))))
}

fn is_plain_struct(v: &dyn PartialReflect) -> bool {
    matches!(
        v.reflect_ref(),
        ReflectRef::Struct(_) | ReflectRef::TupleStruct(_)
    ) && !is_glam(v)
}

/// One property row per field of a struct or tuple struct.
fn fields_ui(
    ui: &mut egui::Ui,
    cx: &mut Cx,
    id: egui::Id,
    value: &mut dyn PartialReflect,
    default: Option<&dyn PartialReflect>,
    widgets: &FieldWidgets,
) -> bool {
    let names: Vec<String> = match value.reflect_ref() {
        ReflectRef::Struct(s) => (0..s.field_len())
            .map(|i| s.name_at(i).unwrap_or_default().to_string())
            .collect(),
        ReflectRef::TupleStruct(s) => (0..s.field_len()).map(|i| i.to_string()).collect(),
        _ => Vec::new(),
    };
    let mut changed = false;
    for (i, name) in names.into_iter().enumerate() {
        let (docs, hint) = field_meta(value, i);
        let sub_default = default_field(default, i);
        let field = match value.reflect_mut() {
            ReflectMut::Struct(s) => s.field_at_mut(i),
            ReflectMut::TupleStruct(s) => s.field_mut(i),
            _ => None,
        };
        let Some(field) = field else { continue };
        let widget = widgets.get(name.as_str());
        let label = widget
            .and_then(|w| w.label.as_deref())
            .map_or_else(|| sentence_case(&name), str::to_string);
        let row = id.with(name.as_str());
        let path_len = cx.path.len();
        cx.path.push('.');
        cx.path.push_str(&name);
        changed |= if widget.is_none() && is_plain_struct(field) {
            let changes = sub_default.map_or(0, |d| count_changes(field, d));
            section(ui, cx, row, &label, changes, None, |ui, cx| {
                fields_ui(ui, cx, row, &mut *field, sub_default, &FieldWidgets::new())
            })
        } else if widget.is_none() && is_payload_enum(field) {
            payload_enum_rows(ui, cx, row, &label, docs, field, sub_default)
        } else if let Some(shown) = widget
            .is_none()
            .then(|| option_section(ui, cx, row, &label, &mut *field, sub_default))
            .flatten()
        {
            shown
        } else {
            row_ui(ui, cx, row, &label, docs, field, sub_default, widget, hint)
        };
        cx.path.truncate(path_len);
    }
    changed
}

#[allow(clippy::too_many_arguments)]
fn row_ui(
    ui: &mut egui::Ui,
    cx: &mut Cx,
    row: egui::Id,
    label: &str,
    docs: Option<&str>,
    field: &mut dyn PartialReflect,
    default: Option<&dyn PartialReflect>,
    widget: Option<&FieldWidget>,
    hint: Option<EditHint>,
) -> bool {
    let registry = cx.registry;
    property_row(ui, cx, row, label, docs, field, default, |ui, field| {
        widget
            .and_then(|w| widget_ui(ui, row, field, &w.kind))
            .unwrap_or_else(|| value_ui(ui, row, field, registry, hint.as_ref()))
    })
}

/// An `Option` of a struct with a default: a section with an "On" checkbox.
/// `None` when `value` is not such an option.
fn option_section(
    ui: &mut egui::Ui,
    cx: &mut Cx,
    id: egui::Id,
    label: &str,
    value: &mut dyn PartialReflect,
    default: Option<&dyn PartialReflect>,
) -> Option<bool> {
    if !value
        .reflect_type_path()
        .starts_with("core::option::Option<")
    {
        return None;
    }
    let registry = cx.registry;
    let ReflectMut::Enum(e) = value.reflect_mut() else {
        return None;
    };
    let inner = match e.get_represented_enum_info()?.variant("Some")? {
        VariantInfo::Tuple(t) => t.field_at(0)?.type_id(),
        _ => return None,
    };
    let registration = registry.get(inner)?;
    let info = registration.type_info();
    let ident = info.type_path_table().ident().unwrap_or_default();
    if !matches!(info, TypeInfo::Struct(_) | TypeInfo::TupleStruct(_))
        || matches!(
            ident.trim_end_matches("Reflect"),
            "Vec2" | "Vec3" | "Vec4" | "Quat"
        )
    {
        return None;
    }
    let make = registry.get_type_data::<ReflectDefault>(inner)?;
    let inner_default = match default.map(|d| d.reflect_ref()) {
        Some(ReflectRef::Enum(d)) if d.variant_name() == "Some" => d.field_at(0),
        _ => None,
    };
    let was = e.variant_name() == "Some";
    let mut on = was;
    let changes = match (e.field_at(0), inner_default) {
        (Some(v), Some(d)) if was => count_changes(v, d),
        _ => 0,
    };
    let mut changed = section(ui, cx, id, label, changes, Some(&mut on), |ui, cx| {
        let Some(inner) = e.field_at_mut(0) else {
            return false;
        };
        fields_ui(ui, cx, id, inner, inner_default, &FieldWidgets::new())
    });
    if on != was {
        let new = if on {
            let mut tuple = DynamicTuple::default();
            tuple.insert_boxed(make.default().into_partial_reflect());
            DynamicEnum::new("Some", DynamicVariant::Tuple(tuple))
        } else {
            DynamicEnum::new("None", ())
        };
        changed = e.try_apply(&new).is_ok();
    }
    Some(changed)
}

/// A number as a `SpinSlider` (the hint gives range, speed, suffix, decimals).
fn spin(
    ui: &mut egui::Ui,
    id: egui::Id,
    x: &mut f64,
    hint: Option<&EditHint>,
    integer: bool,
    bounds: (f64, f64),
) -> bool {
    let mut slider = SpinSlider::new(x)
        .integer(integer)
        .speed(if integer { 0.1 } else { FLOAT_SPEED })
        .range(bounds.0, bounds.1);
    if let Some(h) = hint {
        // A hint with an f32 extreme means "unbounded": no slider line.
        let min = if h.min <= f32::MIN {
            f64::NEG_INFINITY
        } else {
            f64::from(h.min)
        };
        let max = if h.max >= f32::MAX {
            f64::INFINITY
        } else {
            f64::from(h.max)
        };
        slider = slider
            .range(min, max)
            .speed(f64::from(h.speed))
            .decimals(h.decimals)
            .suffix(h.suffix);
    }
    slider.show(ui, id.with("spin")).changed()
}

/// A property row for an `f32` of an asset card (`id.with("spin")` is the field).
#[allow(clippy::too_many_arguments)]
pub(crate) fn float_row(
    ui: &mut egui::Ui,
    cx: &mut Cx,
    id: egui::Id,
    label: &str,
    doc: Option<&str>,
    value: &mut f32,
    default: f32,
    hint: &EditHint,
) -> bool {
    property_row(ui, cx, id, label, doc, value, Some(&default), |ui, v| {
        v.try_downcast_mut::<f32>()
            .is_some_and(|v| number_f32(ui, id, v, Some(hint)))
    })
}

/// A property row for a `bool` of an asset card (checkbox "On").
pub(crate) fn bool_row(
    ui: &mut egui::Ui,
    cx: &mut Cx,
    id: egui::Id,
    label: &str,
    doc: Option<&str>,
    value: &mut bool,
    default: bool,
) -> bool {
    property_row(ui, cx, id, label, doc, value, Some(&default), |ui, v| {
        v.try_downcast_mut::<bool>()
            .is_some_and(|v| ui.checkbox(v, "On").changed())
    })
}

fn number_f32(ui: &mut egui::Ui, id: egui::Id, v: &mut f32, hint: Option<&EditHint>) -> bool {
    let mut x = f64::from(*v);
    let any = (f64::NEG_INFINITY, f64::INFINITY);
    let changed = spin(ui, id, &mut x, hint, false, any);
    if changed {
        *v = x as f32;
    }
    changed
}

fn value_ui(
    ui: &mut egui::Ui,
    id: egui::Id,
    value: &mut dyn PartialReflect,
    registry: &TypeRegistry,
    hint: Option<&EditHint>,
) -> bool {
    macro_rules! int {
        ($($t:ty),*) => {$(
            if let Some(v) = value.try_downcast_mut::<$t>() {
                let mut x = *v as f64;
                let bounds = (<$t>::MIN as f64, <$t>::MAX as f64);
                let changed = spin(ui, id, &mut x, hint, true, bounds);
                if changed {
                    *v = x as $t;
                }
                return changed;
            }
        )*};
    }
    int!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);
    if let Some(v) = value.try_downcast_mut::<f32>() {
        return number_f32(ui, id, v, hint);
    }
    if let Some(v) = value.try_downcast_mut::<f64>() {
        let any = (f64::NEG_INFINITY, f64::INFINITY);
        return spin(ui, id, v, hint, false, any);
    }
    if let Some(v) = value.try_downcast_mut::<bool>() {
        return ui.checkbox(v, "On").changed();
    }
    if let Some(v) = value.try_downcast_mut::<String>() {
        let width = ui.available_width();
        return ui
            .add(egui::TextEdit::singleline(v).desired_width(width))
            .changed();
    }
    // Remote-reflected glam fields report the wrapper's type path
    // (`Vec3Reflect`) but downcast to the glam type itself.
    if let Some(v) = value.try_downcast_mut::<Vec2>() {
        let mut a = v.to_array();
        let changed = vector_ui(ui, id, &mut a, hint, None);
        if changed {
            *v = Vec2::from_array(a);
        }
        return changed;
    }
    if let Some(v) = value.try_downcast_mut::<Vec3>() {
        let mut a = v.to_array();
        let changed = vector_ui(ui, id, &mut a, hint, None);
        if changed {
            *v = Vec3::from_array(a);
        }
        return changed;
    }
    if let Some(v) = value.try_downcast_mut::<Vec4>() {
        let mut a = v.to_array();
        let changed = vector_ui(ui, id, &mut a, hint, None);
        if changed {
            *v = Vec4::from_array(a);
        }
        return changed;
    }
    if let Some(q) = value.try_downcast_mut::<Quat>() {
        return rotation_ui(ui, id, q);
    }
    if value
        .reflect_type_path()
        .starts_with("core::option::Option<")
        && let ReflectMut::Enum(e) = value.reflect_mut()
    {
        return option_ui(ui, id, e, registry);
    }
    if let ReflectMut::Enum(e) = value.reflect_mut()
        && let Some(info) = e
            .get_represented_enum_info()
            .filter(|info| info.iter().all(|v| matches!(v, VariantInfo::Unit(_))))
    {
        return unit_enum_ui(ui, id, e, info.variant_names());
    }
    if let ReflectMut::Enum(e) = value.reflect_mut()
        && e.get_represented_enum_info().is_some()
    {
        return payload_enum_ui(ui, id, e, registry);
    }
    if matches!(
        value.reflect_ref(),
        ReflectRef::Struct(_) | ReflectRef::TupleStruct(_)
    ) {
        // A struct inside a list or an enum payload: a section without
        // defaults or filter.
        let mut cx = Cx::new(registry, "", "", id);
        let title = value.reflect_short_type_path().to_string();
        return section(ui, &mut cx, id, &title, 0, None, |ui, cx| {
            fields_ui(ui, cx, id, &mut *value, None, &FieldWidgets::new())
        });
    }
    if let ReflectMut::List(list) = value.reflect_mut() {
        return list_ui(ui, id, list, registry);
    }
    inspector_value(ui, format!("{value:?}"));
    false
}

const AXES: [(&str, egui::Color32); 4] = [
    ("X", theme::colors::AXIS_X),
    ("Y", theme::colors::AXIS_Y),
    ("Z", theme::colors::AXIS_Z),
    ("W", theme::colors::TEXT_MUTED),
];

/// X / Y / Z / W numbers on one row (up to 4), the axis letters coloured;
/// axis `i` is a `SpinSlider` with the id `id.with(i).with("spin")`. With
/// `linked` (a chain toggle, `id.with("chain")`) on, editing one axis scales
/// the others by the same ratio (an axis at 0 stays 0). True if one changed.
pub fn vector_ui(
    ui: &mut egui::Ui,
    id: egui::Id,
    axes: &mut [f32],
    hint: Option<&EditHint>,
    linked: Option<&mut bool>,
) -> bool {
    let n = axes.len().min(AXES.len());
    let mut before = [0.0f32; 4];
    before[..n].copy_from_slice(&axes[..n]);
    let mut edited = None;
    ui.horizontal(|ui| {
        let spacing = ui.spacing().item_spacing.x;
        let chain = if linked.is_some() {
            theme::sizes::INPUT_HEIGHT + spacing
        } else {
            0.0
        };
        let width = ((ui.available_width() - chain - n as f32 * (10.0 + 2.0 * spacing)) / n as f32)
            .max(0.0);
        for (i, (letter, color)) in AXES.into_iter().take(n).enumerate() {
            ui.label(egui::RichText::new(letter).color(color).strong());
            ui.allocate_ui(egui::vec2(width, theme::sizes::INPUT_HEIGHT), |ui| {
                let mut x = f64::from(axes[i]);
                let any = (f64::NEG_INFINITY, f64::INFINITY);
                if spin(ui, id.with(i), &mut x, hint, false, any) {
                    axes[i] = x as f32;
                    edited = Some(i);
                }
            });
        }
        let Some(link) = linked else { return };
        let on = *link;
        if let (true, Some(i)) = (on, edited)
            && before[i] != 0.0
        {
            let ratio = axes[i] / before[i];
            for j in (0..n).filter(|&j| j != i) {
                axes[j] = before[j] * ratio;
            }
        }
        let toggle =
            id_label(ui, id.with("chain"), "\u{26d3}", on).on_hover_text("Scale all axes together");
        if toggle.clicked() {
            *link = !on;
        }
    });
    edited.is_some()
}

/// Euler degrees (YXZ), shown as X / Y / Z. The quaternion is rebuilt only
/// when an angle was edited, so drawing never drifts it. The angles shown
/// are kept in egui memory (`id.with("euler")`) with the quaternion they
/// made and used while the quaternion is bit-equal to it, so scrubbing past
/// 90 degrees does not flip the axes; any other quaternion (gizmo, undo,
/// physics) is converted afresh.
pub fn rotation_ui(ui: &mut egui::Ui, id: egui::Id, q: &mut Quat) -> bool {
    let cache_id = id.with("euler");
    let cached: Option<(Quat, Vec3)> = ui.data(|d| d.get_temp(cache_id));
    let bits = |q: &Quat| q.to_array().map(f32::to_bits);
    let shown = match cached {
        Some((c, euler)) if bits(&c) == bits(q) => euler,
        _ => {
            let (y, x, z) = q.to_euler(EulerRot::YXZ);
            Vec3::new(x, y, z).map(f32::to_degrees)
        }
    };
    let hint = EditHint {
        min: f32::MIN,
        max: f32::MAX,
        speed: 0.5,
        suffix: "\u{b0}",
        decimals: 1,
    };
    let mut a = shown.to_array();
    if !vector_ui(ui, id, &mut a, Some(&hint), None) {
        return false;
    }
    let [x, y, z] = a.map(f32::to_radians);
    *q = Quat::from_euler(EulerRot::YXZ, y, x, z);
    ui.data_mut(|d| d.insert_temp(cache_id, (*q, Vec3::from_array(a))));
    true
}

/// Combo box of variant names; options have fixed ids `id.with(variant)`.
fn unit_enum_ui(ui: &mut egui::Ui, id: egui::Id, e: &mut dyn Enum, names: &[&str]) -> bool {
    let current = e.variant_name().to_string();
    let mut picked = None;
    egui::ComboBox::from_id_salt(id.with("combo"))
        .wrap_mode(egui::TextWrapMode::Truncate)
        .selected_text(&current)
        .show_ui(ui, |ui| {
            for &name in names {
                if id_label(ui, id.with(name), name, name == current).clicked() && name != current {
                    picked = Some(name);
                }
            }
        });
    picked.is_some_and(|name| e.try_apply(&DynamicEnum::new(name, ())).is_ok())
}

/// Variant dropdown (the combo carries the fixed id `id.with("variant")`,
/// options `id.with(variant)`). `Some(changed)` when a variant was picked
/// and applied: the values `ReflectVariantDefaults` supplies, else default
/// field values.
fn variant_combo(
    ui: &mut egui::Ui,
    id: egui::Id,
    e: &mut dyn Enum,
    registry: &TypeRegistry,
) -> Option<bool> {
    let info = e.get_represented_enum_info()?;
    let current = e.variant_name().to_string();
    let mut picked = None;
    ui.vertical(|ui| {
        let combo = egui::ComboBox::from_id_salt(id.with("combo"))
            .wrap_mode(egui::TextWrapMode::Truncate)
            .selected_text(&current)
            .show_ui(ui, |ui| {
                for name in info.variant_names() {
                    if id_label(ui, id.with(*name), *name, *name == current).clicked()
                        && *name != current
                    {
                        picked = Some(*name);
                    }
                }
            });
        ui.interact(
            combo.response.rect,
            id.with("variant"),
            egui::Sense::hover(),
        );
    });
    let name = picked?;
    let variant = info.variant(name)?;
    let supplied = registry
        .get_type_data::<ReflectVariantDefaults>(info.type_id())
        .and_then(|d| d.variant_default(name));
    Some(match supplied {
        Some(value) => e.try_apply(&*value).is_ok(),
        None => e
            .try_apply(&DynamicEnum::new(name, default_variant(variant, registry)))
            .is_ok(),
    })
}

/// The active variant's fields, one property row each (id `id.with(field)`).
fn payload_rows(ui: &mut egui::Ui, cx: &mut Cx, id: egui::Id, e: &mut dyn Enum) -> bool {
    let registry = cx.registry;
    let Some(info) = e.get_represented_enum_info() else {
        return false;
    };
    let current = e.variant_name().to_string();
    let mut changed = false;
    for i in 0..e.field_len() {
        let name = e.name_at(i).map_or_else(|| i.to_string(), str::to_string);
        let Some(field) = e.field_at_mut(i) else {
            continue;
        };
        let meta = match info.variant(&current) {
            Some(VariantInfo::Struct(v)) => v.field(&name),
            _ => None,
        };
        let hint = meta.and_then(|f| f.custom_attributes().get::<EditHint>().copied());
        let docs = meta.and_then(|f| f.docs());
        let row = id.with(name.as_str());
        let path_len = cx.path.len();
        cx.path.push('.');
        cx.path.push_str(&name);
        changed |= property_row(ui, cx, row, &name, docs, field, None, |ui, field| {
            value_ui(ui, row, field, registry, hint.as_ref())
        });
        cx.path.truncate(path_len);
    }
    changed
}

/// Variant dropdown, then the active variant's fields, as a nested block
/// (an enum edited as one value, e.g. in a list).
fn payload_enum_ui(
    ui: &mut egui::Ui,
    id: egui::Id,
    e: &mut dyn Enum,
    registry: &TypeRegistry,
) -> bool {
    if let Some(changed) = variant_combo(ui, id, e, registry) {
        return changed;
    }
    let mut cx = Cx::new(registry, "", "", id);
    payload_rows(ui, &mut cx, id, e)
}

/// An enum with payload variants as a card row: its variant dropdown, then
/// the fields as rows of the same card (same label column).
fn payload_enum_rows(
    ui: &mut egui::Ui,
    cx: &mut Cx,
    row: egui::Id,
    label: &str,
    docs: Option<&str>,
    field: &mut dyn PartialReflect,
    default: Option<&dyn PartialReflect>,
) -> bool {
    let registry = cx.registry;
    let mut picked = None;
    let mut changed = property_row(ui, cx, row, label, docs, field, default, |ui, f| {
        let ReflectMut::Enum(e) = f.reflect_mut() else {
            return false;
        };
        picked = variant_combo(ui, row, e, registry);
        picked.unwrap_or(false)
    });
    if picked.is_none()
        && let ReflectMut::Enum(e) = field.reflect_mut()
    {
        changed |= payload_rows(ui, cx, row, e);
    }
    changed
}

/// A variant's payload with every field at its type's default.
fn default_variant(variant: &VariantInfo, registry: &TypeRegistry) -> DynamicVariant {
    let default = |tid, path| default_value(registry, tid, path);
    match variant {
        VariantInfo::Unit(_) => DynamicVariant::Unit,
        VariantInfo::Tuple(t) => {
            let mut tuple = DynamicTuple::default();
            for f in t.iter() {
                if let Some(v) = default(f.type_id(), f.type_path()) {
                    tuple.insert_boxed(v);
                }
            }
            DynamicVariant::Tuple(tuple)
        }
        VariantInfo::Struct(s) => {
            let mut dynamic = DynamicStruct::default();
            for f in s.iter() {
                if let Some(v) = default(f.type_id(), f.type_path()) {
                    dynamic.insert_boxed(f.name(), v);
                }
            }
            DynamicVariant::Struct(dynamic)
        }
    }
}

/// `Default::default()` of a registered type. glam vectors are not
/// reflected themselves (remote wrappers), so they become the zero struct
/// the wrapper reads.
fn default_value(
    registry: &TypeRegistry,
    t: std::any::TypeId,
    path: &str,
) -> Option<Box<dyn PartialReflect>> {
    if let Some(d) = registry.get_type_data::<ReflectDefault>(t) {
        return Some(d.default().into_partial_reflect());
    }
    let name = path.rsplit("::").next().unwrap_or(path);
    let axes: &[&str] = if name.starts_with("Vec2") {
        &["x", "y"]
    } else if name.starts_with("Vec3") {
        &["x", "y", "z"]
    } else if name.starts_with("Vec4") {
        &["x", "y", "z", "w"]
    } else {
        return None;
    };
    let mut s = DynamicStruct::default();
    for axis in axes {
        s.insert(*axis, 0.0f32);
    }
    Some(Box::new(s))
}

/// Checkbox for Some / None, then the inner editor. Enabling inserts the
/// inner type's default; without one the checkbox is disabled while None.
fn option_ui(ui: &mut egui::Ui, id: egui::Id, e: &mut dyn Enum, registry: &TypeRegistry) -> bool {
    let inner = e
        .get_represented_enum_info()
        .and_then(|info| info.variant("Some"))
        .and_then(|variant| match variant {
            VariantInfo::Tuple(t) => t.field_at(0).map(|f| f.type_id()),
            _ => None,
        });
    let default = inner.and_then(|t| registry.get_type_data::<ReflectDefault>(t));
    let mut on = e.variant_name() == "Some";
    let mut changed = false;
    ui.horizontal(|ui| {
        let toggle = ui
            .add_enabled(
                on || default.is_some(),
                egui::Checkbox::without_text(&mut on),
            )
            .on_disabled_hover_text("The value type has no default value");
        if toggle.changed() {
            let new = match (on, default) {
                (true, Some(default)) => {
                    let mut tuple = DynamicTuple::default();
                    tuple.insert_boxed(default.default().into_partial_reflect());
                    DynamicEnum::new("Some", DynamicVariant::Tuple(tuple))
                }
                _ => DynamicEnum::new("None", ()),
            };
            changed = e.try_apply(&new).is_ok();
        } else if let Some(field) = e.field_at_mut(0) {
            changed = value_ui(ui, id.with("some"), field, registry, None);
        }
    });
    changed
}

/// One row per element with a remove button (`id.with(index).with("remove")`),
/// then an add button (`id.with("add")`) that pushes the element type's
/// default; disabled when it has none.
fn list_ui(ui: &mut egui::Ui, id: egui::Id, list: &mut dyn List, registry: &TypeRegistry) -> bool {
    let default = list
        .get_represented_list_info()
        .and_then(|info| registry.get_type_data::<ReflectDefault>(info.item_ty().id()));
    let mut changed = false;
    let mut remove = None;
    ui.vertical(|ui| {
        for i in 0..list.len() {
            let item = id.with(i);
            ui.horizontal(|ui| {
                if let Some(element) = list.get_mut(i) {
                    // Leave room for the remove button.
                    let width = (ui.available_width() - 2.0 * theme::sizes::INPUT_HEIGHT).max(0.0);
                    ui.allocate_ui(egui::vec2(width, theme::sizes::INPUT_HEIGHT), |ui| {
                        changed |= value_ui(ui, item, element, registry, None);
                    });
                }
                if id_label(ui, item.with("remove"), "\u{d7}", false)
                    .on_hover_text("Remove")
                    .clicked()
                {
                    remove = Some(i);
                }
            });
        }
        let add = ui
            .add_enabled_ui(default.is_some(), |ui| {
                id_label(ui, id.with("add"), "+", false)
            })
            .inner
            .on_hover_text("Add element")
            .on_disabled_hover_text("The element type has no default value");
        if let (true, Some(default)) = (add.clicked(), default) {
            list.push(default.default().into_partial_reflect());
            changed = true;
        }
    });
    if let Some(i) = remove {
        list.remove(i);
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use melon_core::bevy_reflect::{self, Reflect, std_traits::ReflectDefault};
    use melon_core::glam::{EulerRot, Quat, Vec3};
    use melon_core::{QuatReflect, ReflectVariantDefaults, VariantDefaults, Vec3Reflect};

    #[derive(Reflect, Debug, Clone, PartialEq, Default)]
    #[reflect(Default)]
    enum Mode {
        #[default]
        Walk,
        Run,
        Fly,
    }

    #[derive(Reflect, Debug, Clone, PartialEq, Default)]
    #[reflect(Default)]
    struct Inner {
        weight: f32,
    }
    #[derive(Reflect, Debug, Clone, PartialEq)]
    #[reflect(VariantDefaults)]
    enum Shape {
        Ball {
            radius: f32,
        },
        Cube {
            side: f32,
            #[reflect(remote = Vec3Reflect)]
            offset: Vec3,
        },
        Point,
    }

    impl VariantDefaults for Shape {
        fn variant_default(name: &str) -> Option<Self> {
            match name {
                "Cube" => Some(Self::Cube {
                    side: 2.0,
                    offset: Vec3::new(0.0, 1.0, 0.0),
                }),
                _ => None,
            }
        }
    }

    #[derive(Reflect, Debug, Clone, PartialEq)]
    struct Sample {
        /// How fast it goes.
        #[reflect(@EditHint { min: 0.0, max: 100.0, speed: 0.05, suffix: "m", decimals: 2 })]
        speed: f32,
        max_speed: f32,
        on: bool,
        label: String,
        #[reflect(remote = Vec3Reflect)]
        pos: Vec3,
        #[reflect(remote = QuatReflect)]
        rot: Quat,
        mode: Mode,
        inner: Inner,
        limit: Option<f32>,
        list: Vec<f32>,
        shape: Shape,
        mask: u32,
        extra: Option<Inner>,
    }

    #[test]
    fn choice_label_flags_unknown_values() {
        let choices = ["Master".to_string(), "Sfx".to_string()];
        assert_eq!(choice_label("Sfx", &choices), "Sfx");
        assert_eq!(choice_label("Gone", &choices), "Gone (missing)");
        assert_eq!(choice_label("", &choices), "None");
    }

    #[test]
    fn dropped_asset_needs_project_path_and_extension() {
        let root = Path::new("/p");
        let ext = ["ogg", "wav"];
        assert_eq!(
            dropped_asset(root, Path::new("/p/assets/a/B.OGG"), &ext).as_deref(),
            Some("assets/a/B.OGG")
        );
        assert_eq!(
            dropped_asset(root, Path::new("/p/assets/a.glb"), &ext),
            None
        );
        assert_eq!(dropped_asset(root, Path::new("/q/a.wav"), &ext), None);
    }

    #[test]
    fn material_slots_take_a_dropped_material_and_a_picked_one() {
        use melon_core::MaterialSlot;
        let root = Path::new("/p");
        let mut slots = vec![MaterialSlot::default(), MaterialSlot::default()];
        // Dropping on slot 1 sets only that slot.
        assert!(drop_material(
            root,
            &mut slots,
            Some(1),
            Path::new("/p/assets/m.mat")
        ));
        assert_eq!(slots[0].path, "");
        assert_eq!(slots[1].path, "assets/m.mat");
        // Not a material, or outside the project: refused.
        assert!(!drop_material(
            root,
            &mut slots,
            Some(0),
            Path::new("/p/assets/a.glb")
        ));
        assert!(!drop_material(
            root,
            &mut slots,
            Some(0),
            Path::new("/q/m.mat")
        ));
        // Dropping on the empty list adds one slot.
        let mut none = Vec::new();
        assert!(drop_material(
            root,
            &mut none,
            None,
            Path::new("/p/assets/n.mat")
        ));
        assert_eq!(none.len(), 1);
    }

    #[test]
    fn material_slots_widget_draws_its_rows() {
        use melon_core::MaterialSlot;
        let ctx = egui::Context::default();
        let mut slots = vec![MaterialSlot {
            guid: String::new(),
            path: "assets/m.mat".into(),
        }];
        let widget = WidgetKind::Materials {
            root: PathBuf::from("/p"),
        };
        let mut shown = String::new();
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let changed = widget_ui(ui, egui::Id::new("slots"), &mut slots, &widget);
            assert_eq!(changed, Some(false));
        });
        for clipped in &out.shapes {
            shown.push_str(&format!("{:?}", clipped.shape));
        }
        assert!(
            shown.contains("assets/m.mat") && shown.contains("Add part"),
            "{shown}"
        );
    }

    #[test]
    fn asset_ref_widget_fills_path_and_guid_on_a_drop() {
        let root = std::env::temp_dir().join(format!("melon_assetref_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("assets")).unwrap();
        let mut server = melon_core::AssetServer::new(root.clone());
        let file = root.join("assets/a.env");
        std::fs::write(&file, melon_core::EnvironmentAsset::default().to_ron()).unwrap();
        crate::asset_db::reconcile(&mut server);
        let guid = server.guid_of("assets/a.env").unwrap().to_string();
        let widget = WidgetKind::AssetRef {
            root: root.clone(),
            extensions: &["env"],
        };
        let ctx = egui::Context::default();
        let mut value = melon_core::AssetRef::default();
        let frame = |events: Vec<egui::Event>, value: &mut melon_core::AssetRef| {
            let mut changed = None;
            let _ = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| changed = widget_ui(ui, egui::Id::new("ref"), value, &widget),
            );
            changed
        };
        frame(vec![], &mut value);
        let pos = ctx
            .read_response(egui::Id::new("ref").with("drop"))
            .expect("drop target drawn")
            .rect
            .center();
        frame(vec![egui::Event::PointerMoved(pos)], &mut value);
        egui::DragAndDrop::set_payload(
            &ctx,
            AssetDrag {
                path: file,
                model: None,
            },
        );
        let release = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        };
        let changed = frame(vec![egui::Event::PointerMoved(pos), release], &mut value);
        assert_eq!(changed, Some(true));
        assert_eq!(value.path, "assets/a.env");
        assert_eq!(value.guid, guid);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn slider_widget_edits_a_float_field() {
        let h = Harness::new();
        let mut v = sample();
        let widgets = FieldWidgets::from([(
            "speed",
            FieldWidget {
                label: Some("Speed (linear)".into()),
                kind: WidgetKind::Slider { min: 0.0, max: 1.0 },
            },
        )]);
        let registry = &h.registry;
        let mut texts = String::new();
        let out = h.ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut cx = Cx::new(registry, "", "Sample", root());
            reflect_ui_with(ui, &mut cx, root(), &mut v, None, &widgets);
        });
        for clipped in &out.shapes {
            texts.push_str(&format!("{:?}", clipped.shape));
        }
        assert!(texts.contains("Speed (linear)"), "label override drawn");
    }

    #[test]
    fn degrees_widget_edits_radians_and_never_drifts_them() {
        let mut h = Harness::new();
        h.widgets.insert(
            "speed",
            FieldWidget {
                label: None,
                kind: WidgetKind::Degrees {
                    min: 0.0,
                    max: 90.0,
                },
            },
        );
        let mut value = sample();
        value.speed = std::f32::consts::FRAC_PI_2;
        // Drawing alone leaves the stored radians bit for bit.
        for _ in 0..3 {
            assert!(!h.frame(&mut value, vec![]));
        }
        assert_eq!(value.speed.to_bits(), std::f32::consts::FRAC_PI_2.to_bits());
        // Dragging the value 10 points to the left lowers it by 5 degrees.
        let pos = h.center(root().with("speed"));
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let left = pos - egui::vec2(10.0, 0.0);
        let mut changed = false;
        for events in [
            vec![egui::Event::PointerMoved(pos)],
            vec![button(true)],
            vec![egui::Event::PointerMoved(left)],
            vec![egui::Event::PointerButton {
                pos: left,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![],
        ] {
            changed |= h.frame(&mut value, events);
        }
        assert!(changed);
        let degrees = value.speed.to_degrees();
        assert!((degrees - 85.0).abs() < 1.5, "{degrees}");
    }

    #[test]
    fn hdr_colour_survives_drawing_and_an_intensity_edit() {
        let mut h = Harness::new();
        h.widgets.insert(
            "pos",
            FieldWidget {
                label: None,
                kind: WidgetKind::HdrColor,
            },
        );
        let mut value = sample();
        value.pos = Vec3::new(1.35, 0.68, 0.32);
        for _ in 0..3 {
            assert!(!h.frame(&mut value, vec![]));
        }
        assert_eq!(value.pos, Vec3::new(1.35, 0.68, 0.32), "not clamped");
        let (colour, intensity) = hdr_split(value.pos);
        assert_eq!(intensity, 1.35);
        assert_eq!(colour.max_element(), 1.0);
        let doubled = colour * 2.0 * intensity;
        assert!(
            (doubled - value.pos * 2.0).length() < 1e-5,
            "all channels scale"
        );
        assert_eq!(hdr_split(Vec3::ZERO), (Vec3::ONE, 0.0));
    }

    #[test]
    fn hdr_picker_edits_keep_the_intensity() {
        // A picker value below 1 (dark pick) must not shrink the intensity.
        let mut v = Vec3::new(2.0, 1.0, 0.5);
        for _ in 0..60 {
            let (colour, intensity) = hdr_split(v);
            // The picker reports its own colour at value 0.3 each frame.
            v = hdr_pick(colour * 0.3, colour, intensity);
        }
        assert!((v - Vec3::new(2.0, 1.0, 0.5)).length() < 1e-4, "{v}");
        // A new hue keeps the intensity.
        let (c, i) = hdr_split(v);
        let w = hdr_pick(Vec3::new(0.1, 0.2, 0.4), c, i);
        assert!((w.max_element() - 2.0).abs() < 1e-5);
        assert_eq!(w / 2.0, Vec3::new(0.25, 0.5, 1.0));
        // Black pick keeps the colour.
        assert_eq!(hdr_pick(Vec3::ZERO, c, i), v);
    }

    #[test]
    fn colour_widget_leaves_an_unedited_colour_alone() {
        let mut h = Harness::new();
        h.widgets.insert(
            "pos",
            FieldWidget {
                label: None,
                kind: WidgetKind::Color,
            },
        );
        let mut value = sample();
        let before = value.pos;
        assert!(!h.frame(&mut value, vec![]));
        assert_eq!(value.pos, before);
        assert!(h.ctx.read_response(root().with("pos")).is_some());
    }

    const FIELDS: [&str; 11] = [
        "speed",
        "max_speed",
        "on",
        "label",
        "pos",
        "rot",
        "mode",
        "limit",
        "list",
        "shape",
        "mask",
    ];

    fn sample() -> Sample {
        Sample {
            speed: 2.0,
            max_speed: 3.0,
            on: true,
            label: "hi".to_string(),
            pos: Vec3::new(1.0, 2.0, 3.0),
            rot: Quat::from_euler(
                EulerRot::YXZ,
                30f32.to_radians(),
                45f32.to_radians(),
                10f32.to_radians(),
            ),
            mode: Mode::Walk,
            inner: Inner { weight: 1.5 },
            limit: Some(4.0),
            list: vec![1.0],
            shape: Shape::Ball { radius: 1.0 },
            mask: 0b101,
            extra: None,
        }
    }

    fn root() -> egui::Id {
        egui::Id::new("sample")
    }

    struct Harness {
        ctx: egui::Context,
        registry: TypeRegistry,
        time: f64,
        widgets: FieldWidgets,
        default: Option<Sample>,
        shown: String,
    }

    impl Harness {
        fn new() -> Self {
            let mut registry = TypeRegistry::new();
            registry.register::<Sample>();
            Self {
                ctx: egui::Context::default(),
                registry,
                time: 0.0,
                widgets: FieldWidgets::new(),
                default: None,
                shown: String::new(),
            }
        }

        fn frame(&mut self, value: &mut Sample, events: Vec<egui::Event>) -> bool {
            self.time += 0.05;
            let input = egui::RawInput {
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut changed = false;
            let (registry, widgets) = (&self.registry, &self.widgets);
            let default = self.default.as_ref().map(|d| d as &dyn PartialReflect);
            let out = self.ctx.run_ui(input, |ui| {
                let mut cx = Cx::new(registry, "", "Sample", root());
                changed = reflect_ui_with(ui, &mut cx, root(), value, default, widgets);
            });
            self.shown = out
                .shapes
                .iter()
                .map(|s| format!("{:?}", s.shape))
                .collect();
            changed
        }

        fn center(&self, id: egui::Id) -> egui::Pos2 {
            self.ctx
                .read_response(id)
                .unwrap_or_else(|| panic!("no widget with id {id:?}"))
                .rect
                .center()
        }

        /// Move, press, release, then one quiet frame. True if any frame changed the value.
        fn click(&mut self, value: &mut Sample, id: egui::Id) -> bool {
            let pos = self.center(id);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let mut changed = false;
            for events in [
                vec![egui::Event::PointerMoved(pos)],
                vec![button(true)],
                vec![button(false)],
                vec![],
            ] {
                changed |= self.frame(value, events);
            }
            changed
        }
    }

    #[test]
    fn every_field_kind_gets_an_editor() {
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        for name in FIELDS {
            assert!(
                h.ctx.read_response(root().with(name)).is_some(),
                "no editor for {name}"
            );
        }
        // A nested struct is a section: its header carries the id.
        assert!(
            h.ctx
                .read_response(root().with("inner").with("header"))
                .is_some()
        );
        assert!(
            h.ctx
                .read_response(root().with("inner").with("weight"))
                .is_some()
        );
    }

    #[test]
    fn editing_one_field_changes_only_that_field() {
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        let start = h.center(root().with("speed"));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let end = start + egui::vec2(40.0, 0.0);
        let mut changed = false;
        for events in [
            vec![egui::Event::PointerMoved(start)],
            vec![button(start, true)],
            vec![egui::Event::PointerMoved(start + egui::vec2(10.0, 0.0))],
            vec![egui::Event::PointerMoved(end)],
            vec![button(end, false)],
        ] {
            changed |= h.frame(&mut value, events);
        }
        assert!(changed);
        assert!(value.speed > 2.0, "speed {}", value.speed);
        let mut expected = sample();
        expected.speed = value.speed;
        assert_eq!(value, expected);
    }

    #[test]
    fn untouched_quat_editor_reports_no_change() {
        let mut h = Harness::new();
        let mut value = sample();
        let before = value.rot.to_array().map(f32::to_bits);
        for _ in 0..10 {
            assert!(!h.frame(&mut value, vec![]));
        }
        assert_eq!(value.rot.to_array().map(f32::to_bits), before);
    }

    #[test]
    fn enum_combo_sets_the_variant() {
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        assert!(!h.click(&mut value, root().with("mode")));
        assert!(h.click(&mut value, root().with("mode").with("Run")));
        assert_eq!(value.mode, Mode::Run);
        let mut expected = sample();
        expected.mode = Mode::Run;
        assert_eq!(value, expected);
    }

    #[test]
    fn payload_enum_shows_only_the_active_variant_fields() {
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        let shape = root().with("shape");
        assert!(h.ctx.read_response(shape.with("radius")).is_some());
        assert!(h.ctx.read_response(shape.with("side")).is_none());
    }

    #[test]
    fn switching_a_payload_variant_inserts_default_fields() {
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        let shape = root().with("shape");
        h.click(&mut value, shape.with("variant"));
        assert!(h.click(&mut value, shape.with("Cube")));
        assert_eq!(
            value.shape,
            Shape::Cube {
                side: 2.0,
                offset: Vec3::new(0.0, 1.0, 0.0)
            }
        );
        assert!(h.ctx.read_response(shape.with("side")).is_some());
        assert!(h.ctx.read_response(shape.with("offset")).is_some());
        assert!(h.ctx.read_response(shape.with("radius")).is_none());
        h.click(&mut value, shape.with("variant"));
        assert!(h.click(&mut value, shape.with("Point")));
        assert_eq!(value.shape, Shape::Point);
    }

    #[test]
    fn editing_a_payload_field_changes_only_it() {
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        let radius = root().with("shape").with("radius");
        let pos = h.center(radius);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut changed = false;
        for events in [
            vec![egui::Event::PointerMoved(pos)],
            vec![button(true)],
            vec![egui::Event::PointerMoved(pos + egui::vec2(30.0, 0.0))],
            vec![button(false)],
        ] {
            changed |= h.frame(&mut value, events);
        }
        assert!(changed);
        assert!(matches!(value.shape, Shape::Ball { radius } if radius > 1.0));
    }

    fn layer_names() -> Vec<String> {
        (0..32)
            .map(|i| match i {
                0 => "Default".to_string(),
                2 => "Enemies".to_string(),
                _ => String::new(),
            })
            .collect()
    }

    #[test]
    fn layer_mask_widget_shows_named_checkboxes_and_keeps_raw_bits() {
        let mut h = Harness::new();
        h.widgets.insert(
            "mask",
            FieldWidget {
                label: None,
                kind: WidgetKind::Layers(layer_names()),
            },
        );
        let mut value = sample();
        h.frame(&mut value, vec![]);
        let mask = root().with("mask");
        // Open the dropdown: bits 0 (Default) and 2 (Enemies) are on.
        h.click(&mut value, mask);
        let layer = |i: usize| mask.with("layer").with(i);
        assert!(
            h.ctx.read_response(layer(2)).is_some(),
            "a checkbox per layer"
        );
        assert!(h.ctx.read_response(layer(31)).is_some());
        // Turning layer 1 on sets only that bit.
        assert!(h.click(&mut value, layer(1)));
        assert_eq!(value.mask, 0b111);
        assert!(h.click(&mut value, layer(0)));
        assert_eq!(value.mask, 0b110);
        assert_eq!(value.speed, 2.0, "nothing else changed");
    }

    #[test]
    fn layer_summary_names_the_layers() {
        let names = layer_names();
        assert_eq!(layers_summary(0b101, &names), "Default, Enemies");
        assert_eq!(layers_summary(0, &names), "Nothing");
        assert_eq!(layers_summary(u32::MAX, &names), "Everything");
        assert_eq!(layers_summary(0b1010, &names), "Layer 1, Layer 3");
    }

    #[test]
    fn list_add_and_remove() {
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        assert!(h.click(&mut value, root().with("list").with("add")));
        assert_eq!(value.list, [1.0, 0.0]);
        assert!(h.click(&mut value, root().with("list").with(0usize).with("remove")));
        assert_eq!(value.list, [0.0]);
    }

    #[test]
    fn labels_are_sentence_case() {
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        assert!(h.shown.contains("Max speed"), "{}", h.shown);
        assert!(!h.shown.contains("max_speed"));
    }

    #[test]
    fn edit_hint_gives_suffix_and_slider() {
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        assert!(h.shown.contains("2m"), "suffix from the hint: {}", h.shown);
        // Drawing leaves a stored value outside the hint's range alone.
        value.speed = 500.0;
        assert!(!h.frame(&mut value, vec![]));
        assert_eq!(value.speed, 500.0);
        // A typed value beyond the range clamps.
        h.click(&mut value, root().with("speed").with("spin"));
        h.frame(&mut value, vec![]);
        h.frame(&mut value, vec![egui::Event::Text("700".into())]);
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        h.frame(&mut value, vec![enter]);
        h.frame(&mut value, vec![]);
        assert_eq!(value.speed, 100.0);
    }

    #[test]
    fn doc_comment_is_tooltip() {
        let value = sample();
        let (docs, hint) = field_meta(&value, 0);
        assert_eq!(docs, Some(" How fast it goes."));
        assert_eq!(hint.map(|h| h.suffix), Some("m"));
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        // Hover the label column of the speed row for a while.
        let editor = h.center(root().with("speed"));
        let pos = egui::pos2(10.0, editor.y);
        h.frame(&mut value, vec![egui::Event::PointerMoved(pos)]);
        for _ in 0..30 {
            h.frame(&mut value, vec![]);
        }
        assert!(h.shown.contains("How fast it goes."), "{}", h.shown);
    }

    #[test]
    fn bool_shows_on() {
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        assert!(h.shown.contains("\"On\""), "{}", h.shown);
    }

    #[test]
    fn nested_struct_is_section() {
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        let header = root().with("inner").with("header");
        assert!(h.ctx.read_response(header).is_some());
        h.click(&mut value, header);
        h.frame(&mut value, vec![]);
        assert!(
            h.ctx
                .read_response(root().with("inner").with("weight"))
                .is_none(),
            "folded"
        );
    }

    #[test]
    fn option_struct_is_checkable_section() {
        let mut h = Harness::new();
        let mut value = sample();
        h.frame(&mut value, vec![]);
        let weight = root().with("extra").with("weight");
        assert!(
            h.ctx
                .read_response(root().with("extra").with("header"))
                .is_some()
        );
        assert!(h.ctx.read_response(weight).is_none(), "None has no fields");
        assert!(h.click(&mut value, root().with("extra").with("on")));
        assert_eq!(value.extra, Some(Inner::default()));
        h.frame(&mut value, vec![]);
        assert!(h.ctx.read_response(weight).is_some());
        assert!(h.click(&mut value, root().with("extra").with("on")));
        assert_eq!(value.extra, None);
    }

    #[test]
    fn revert_on_reflected_field_restores_default() {
        let mut h = Harness::new();
        let mut default = sample();
        default.speed = 5.0;
        h.default = Some(default);
        let mut value = sample();
        h.frame(&mut value, vec![]);
        h.frame(&mut value, vec![]);
        let revert = root().with("speed").with("revert");
        assert!(h.ctx.read_response(revert).is_some());
        assert!(
            h.ctx
                .read_response(root().with("max_speed").with("revert"))
                .is_none(),
            "only the changed field"
        );
        assert!(h.click(&mut value, revert));
        assert_eq!(value.speed, 5.0);
    }

    #[test]
    fn quat_shows_yxz_degrees() {
        let mut h = Harness::new();
        let mut value = sample();
        value.rot = Quat::from_euler(
            EulerRot::YXZ,
            30f32.to_radians(),
            20f32.to_radians(),
            10f32.to_radians(),
        );
        h.frame(&mut value, vec![]);
        // X = pitch (20), Y = yaw (30), Z = roll (10), in that order.
        let at = |s: &str| {
            h.shown
                .find(s)
                .unwrap_or_else(|| panic!("{s} in {}", h.shown))
        };
        assert!(at("20\u{b0}") < at("30\u{b0}") && at("30\u{b0}") < at("10\u{b0}"));
    }

    #[test]
    fn scrub_through_100_degrees_pitch_does_not_flip() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("rot");
        let mut q = Quat::from_euler(
            EulerRot::YXZ,
            20f32.to_radians(),
            80f32.to_radians(),
            10f32.to_radians(),
        );
        let mut time = 0.0;
        let mut frame = |q: &mut Quat, events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput {
                time: Some(time),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                rotation_ui(ui, id, q);
            });
        };
        frame(&mut q, vec![]);
        let x = id.with(0usize).with("spin");
        let start = ctx.read_response(x).unwrap().rect.center();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut q, vec![egui::Event::PointerMoved(start)]);
        frame(&mut q, vec![button(start, true)]);
        let mut pos = start;
        for _ in 0..5 {
            pos.x += 8.0;
            frame(&mut q, vec![egui::Event::PointerMoved(pos)]);
        }
        frame(&mut q, vec![button(pos, false)]);
        for _ in 0..3 {
            frame(&mut q, vec![]);
        }
        // +40 px at 0.5 degrees per point: 80 -> 100.
        let (_, shown): (Quat, Vec3) = ctx.data(|d| d.get_temp(id.with("euler"))).unwrap();
        assert!(
            (shown - Vec3::new(100.0, 20.0, 10.0)).abs().max_element() < 0.01,
            "{shown}"
        );
    }

    #[test]
    fn linked_vector_leaves_a_zero_axis_alone() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("vec");
        let mut axes = [1.0f32, 0.0, 4.0];
        let mut time = 0.0;
        let mut frame = |axes: &mut [f32; 3], events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput {
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut linked = true;
            let _ = ctx.run_ui(input, |ui| {
                vector_ui(ui, id, axes, None, Some(&mut linked));
            });
        };
        frame(&mut axes, vec![]);
        let pos = ctx
            .read_response(id.with(0usize).with("spin"))
            .unwrap()
            .rect
            .center();
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let key = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        for events in [
            vec![egui::Event::PointerMoved(pos)],
            vec![button(true)],
            vec![button(false)],
            vec![],
            vec![egui::Event::Text("2".into())],
            vec![key],
            vec![],
        ] {
            frame(&mut axes, events);
        }
        assert_eq!(axes, [2.0, 0.0, 8.0]);
    }
}
