//! Inspector card for a selected `.mat` file: edits the factors, alpha mode
//! and textures (pickers, drops from the Content Browser) and colours
//! (colour pickers). The file is saved when a drag or picker ends, not on
//! every tick (the renderer hot-reloads it). Asset edits are not undoable.

use std::path::Path;

use melon_core::{AlphaMode, AssetServer, EditHint, MaterialAsset, TextureRef};

use crate::inspect::{bool_row, float_row};
use crate::property::{Cx, card_registry, property_row};

/// Texture files a material can use.
const TEXTURE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "tga", "bmp"];

const fn hint(min: f32, max: f32, speed: f32) -> EditHint {
    EditHint {
        min,
        max,
        speed,
        suffix: "",
        decimals: 3,
    }
}

/// The row's fixed id; also sets the property path (`Material.<name>`).
fn at(cx: &mut Cx, name: &str) -> egui::Id {
    cx.path = format!("Material.{name}");
    egui::Id::new(("material_row", name))
}

/// A texture slot: a picker over the project's textures that also takes a
/// texture dragged from the Content Browser; None clears it. Without a
/// server (no project folder) a path text box.
fn texture_field(
    ui: &mut egui::Ui,
    cx: &mut Cx,
    name: &str,
    label: &str,
    slot: &mut Option<TextureRef>,
    server: Option<&AssetServer>,
) -> bool {
    let id = at(cx, name);
    let mut text = slot.as_ref().map(|t| t.path.clone()).unwrap_or_default();
    let changed = property_row(
        ui,
        cx,
        id,
        label,
        None,
        &mut text,
        Some(&String::new()),
        |ui, v| {
            let Some(text) = v.try_downcast_mut::<String>() else {
                return false;
            };
            match server {
                Some(server) => crate::inspect::asset_field(
                    ui,
                    egui::Id::new(("material_texture", label)),
                    text,
                    server.root(),
                    &TEXTURE_EXTENSIONS,
                ),
                None => ui
                    .add(egui::TextEdit::singleline(text).hint_text("assets/textures/..."))
                    .changed(),
            }
        },
    );
    if changed {
        *slot = (!text.is_empty()).then(|| match server {
            Some(server) => TextureRef::for_path(server, &text),
            None => TextureRef {
                guid: None,
                path: text,
            },
        });
    }
    changed
}

/// Edits wait in memory while a pointer button is down (a drag, an open
/// colour picker) and the file is written once it is up.
pub(crate) fn should_write(dirty: bool, pointer_down: bool) -> bool {
    dirty && !pointer_down
}

fn mode_name(mode: &AlphaMode) -> &'static str {
    match mode {
        AlphaMode::Opaque => "Opaque",
        AlphaMode::Mask { .. } => "Mask",
        AlphaMode::Blend => "Blend",
    }
}

/// The card's rows for `asset`; true when something changed.
pub fn rows(
    ui: &mut egui::Ui,
    cx: &mut Cx,
    asset: &mut MaterialAsset,
    server: Option<&AssetServer>,
) -> bool {
    let default = MaterialAsset::default();
    let mut changed = false;
    let id = at(cx, "base_color");
    changed |= property_row(
        ui,
        cx,
        id,
        "Base colour",
        None,
        &mut asset.base_color,
        Some(&default.base_color),
        |ui, v| {
            v.try_downcast_mut::<[f32; 4]>()
                .is_some_and(|c| ui.color_edit_button_rgba_unmultiplied(c).changed())
        },
    );
    changed |= texture_field(
        ui,
        cx,
        "base_color_texture",
        "Base texture",
        &mut asset.base_color_texture,
        server,
    );
    let id = at(cx, "metallic");
    let unit = hint(0.0, 1.0, 0.01);
    changed |= float_row(
        ui,
        cx,
        id,
        "Metallic",
        None,
        &mut asset.metallic,
        default.metallic,
        &unit,
    );
    let id = at(cx, "roughness");
    changed |= float_row(
        ui,
        cx,
        id,
        "Roughness",
        None,
        &mut asset.roughness,
        default.roughness,
        &unit,
    );
    changed |= texture_field(
        ui,
        cx,
        "metallic_roughness_texture",
        "Metal / rough tex",
        &mut asset.metallic_roughness_texture,
        server,
    );
    changed |= texture_field(
        ui,
        cx,
        "normal_texture",
        "Normal texture",
        &mut asset.normal_texture,
        server,
    );
    let id = at(cx, "normal_scale");
    let scale = hint(0.0, 4.0, 0.01);
    changed |= float_row(
        ui,
        cx,
        id,
        "Normal scale",
        None,
        &mut asset.normal_scale,
        default.normal_scale,
        &scale,
    );
    let id = at(cx, "emissive");
    changed |= property_row(
        ui,
        cx,
        id,
        "Emissive",
        None,
        &mut asset.emissive,
        Some(&default.emissive),
        |ui, v| {
            v.try_downcast_mut::<[f32; 3]>()
                .is_some_and(|c| ui.color_edit_button_rgb(c).changed())
        },
    );
    changed |= texture_field(
        ui,
        cx,
        "emissive_texture",
        "Emissive texture",
        &mut asset.emissive_texture,
        server,
    );
    let id = at(cx, "emissive_strength");
    let strength = hint(0.0, 100.0, 0.05);
    changed |= float_row(
        ui,
        cx,
        id,
        "Emissive strength",
        None,
        &mut asset.emissive_strength,
        default.emissive_strength,
        &strength,
    );
    // The mode is edited as its name; a Revert maps the name back.
    let id = at(cx, "alpha_mode");
    let mut name = mode_name(&asset.alpha_mode).to_string();
    let reverted = property_row(
        ui,
        cx,
        id,
        "Alpha mode",
        None,
        &mut name,
        Some(&mode_name(&default.alpha_mode).to_string()),
        |ui, v| {
            let Some(name) = v.try_downcast_mut::<String>() else {
                return false;
            };
            let mut picked = false;
            egui::ComboBox::from_id_salt("material_alpha_mode")
                .wrap_mode(egui::TextWrapMode::Truncate)
                .selected_text(name.as_str())
                .show_ui(ui, |ui| {
                    for mode in ["Opaque", "Mask", "Blend"] {
                        if ui.selectable_label(*name == mode, mode).clicked() && *name != mode {
                            *name = mode.to_string();
                            picked = true;
                        }
                    }
                });
            picked
        },
    );
    if reverted {
        asset.alpha_mode = match name.as_str() {
            "Mask" => AlphaMode::Mask { cutoff: 0.5 },
            "Blend" => AlphaMode::Blend,
            _ => AlphaMode::Opaque,
        };
        changed = true;
    }
    if let AlphaMode::Mask { cutoff } = &mut asset.alpha_mode {
        let id = at(cx, "alpha_cutoff");
        changed |= float_row(ui, cx, id, "Alpha cutoff", None, cutoff, 0.5, &unit);
    }
    let id = at(cx, "double_sided");
    changed |= bool_row(
        ui,
        cx,
        id,
        "Double sided",
        None,
        &mut asset.double_sided,
        default.double_sided,
    );
    changed
}

/// Show the card of `path`, saving when an edit ends. The edited copy lives
/// in egui memory meanwhile, so the file is not read back mid-drag. A broken
/// file shows why.
pub fn show(ui: &mut egui::Ui, path: &Path, server: Option<&AssetServer>) {
    let memory = egui::Id::new(("material_edit", path));
    let pending: Option<MaterialAsset> = ui.data(|d| d.get_temp(memory));
    let mut asset = match pending.clone() {
        Some(asset) => asset,
        None => match MaterialAsset::read(path) {
            Ok(asset) => asset,
            Err(error) => {
                ui.colored_label(crate::theme::colors::ERROR, format!("{error:#}"));
                return;
            }
        },
    };
    let mut cx = Cx::new(
        card_registry(),
        "",
        "Material",
        egui::Id::new(("material_card", path)),
    );
    let changed = rows(ui, &mut cx, &mut asset, server);
    let pointer_down = ui.input(|i| i.pointer.any_down());
    if should_write(changed || pending.is_some(), pointer_down) {
        ui.data_mut(|d| d.remove::<MaterialAsset>(memory));
        if let Err(error) = asset.save(path) {
            tracing::error!("could not save {}: {error:#}", path.display());
        }
    } else if changed {
        ui.data_mut(|d| d.insert_temp(memory, asset));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_written_when_the_pointer_is_up_not_while_dragging() {
        assert!(!should_write(true, true), "mid-drag");
        assert!(should_write(true, false), "drag ended");
        assert!(!should_write(false, false), "nothing edited");
    }

    #[test]
    fn a_drag_is_saved_once_when_it_ends() {
        let dir = std::env::temp_dir().join(format!("melon_matcard_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("m.mat");
        MaterialAsset::default().save(&path).unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.05;
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400.0, 900.0),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| show(ui, &path, None),
            );
        };
        frame(vec![]);
        let memory = egui::Id::new(("material_edit", path.as_path()));
        let pending = |ctx: &egui::Context| ctx.data(|d| d.get_temp::<MaterialAsset>(memory));
        // Press and drag at spots down the card until a drag widget edits.
        let mut release = None;
        'scan: for y in (20..400).step_by(6) {
            for x in [150.0f32, 200.0, 250.0] {
                let pos = egui::pos2(x, y as f32);
                let button = |pressed, pos| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                let moved = pos + egui::vec2(8.0, 0.0);
                frame(vec![egui::Event::PointerMoved(pos)]);
                frame(vec![button(true, pos)]);
                frame(vec![egui::Event::PointerMoved(moved)]);
                if pending(&ctx).is_some() {
                    release = Some(button(false, moved));
                    break 'scan;
                }
                frame(vec![button(false, moved)]);
                frame(vec![]);
            }
        }
        let release = release.expect("some drag widget edits the material");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            before,
            "nothing is written during the drag"
        );
        frame(vec![release]);
        frame(vec![]);
        assert_ne!(
            std::fs::read_to_string(&path).unwrap(),
            before,
            "written when the drag ends"
        );
        assert!(pending(&ctx).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn material_roughness_has_slider() {
        // A 0..1 range: a long drag stops at 1 (and the row's field exists).
        let dir = std::env::temp_dir().join(format!("melon_matrange_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("m.mat");
        MaterialAsset {
            roughness: 0.5,
            ..Default::default()
        }
        .save(&path)
        .unwrap();
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput {
                time: Some(time),
                events,
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| show(ui, &path, None));
        };
        frame(vec![]);
        frame(vec![]);
        let field = egui::Id::new(("material_row", "roughness")).with("spin");
        let start = ctx
            .read_response(field)
            .expect("roughness field")
            .rect
            .center();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(start)]);
        frame(vec![button(start, true)]);
        let mut pos = start;
        for _ in 0..5 {
            pos.x += 100.0;
            frame(vec![egui::Event::PointerMoved(pos)]);
        }
        frame(vec![button(pos, false)]);
        frame(vec![]);
        assert_eq!(MaterialAsset::read(&path).unwrap().roughness, 1.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
