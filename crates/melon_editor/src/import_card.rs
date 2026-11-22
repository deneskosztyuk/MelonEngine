//! The Inspector's "Import Settings" card of a selected model file: edits
//! wait in egui memory until Apply writes them into the model's `.meta` (the
//! model then reloads), Revert drops them.

use std::path::Path;

use melon_core::{EditHint, ImportSettings};

use crate::inspect::{bool_row, float_row};
use crate::property::{Cx, card_registry, section};

/// Where the card keeps the edits of `path` until Apply or Revert.
pub(crate) fn memory_id(path: &Path) -> egui::Id {
    egui::Id::new(("import_edit", path))
}

/// Id of the Apply button's response (for tests).
pub(crate) fn apply_id(path: &Path) -> egui::Id {
    egui::Id::new(("import_apply", path))
}

/// Id of the Revert button's response (for tests).
pub(crate) fn revert_id(path: &Path) -> egui::Id {
    egui::Id::new(("import_revert", path))
}

/// Files the settings apply to (FBX; glTF does not read them yet).
pub(crate) fn has_settings(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("fbx"))
}

/// The row's fixed id; also sets the property path (`ImportSettings.<name>`).
fn at(cx: &mut Cx, name: &str) -> egui::Id {
    cx.path = format!("ImportSettings.{name}");
    egui::Id::new(("import_row", name))
}

/// Draw the card of the model file `path`.
pub(crate) fn show(ui: &mut egui::Ui, path: &Path) {
    const SCALE: EditHint = EditHint {
        min: 0.0001,
        max: 100_000.0,
        speed: 0.01,
        suffix: "",
        decimals: 4,
    };
    let memory = memory_id(path);
    let saved = ImportSettings::read(path);
    let mut edited: ImportSettings = ui.data(|d| d.get_temp(memory)).unwrap_or(saved);
    let default = ImportSettings::default();
    let (mut apply, mut revert) = (false, false);
    let fold_key = egui::Id::new(("import_card", path));
    let mut cx = Cx::new(card_registry(), "", "ImportSettings", fold_key);
    let changes = [
        edited.scale != default.scale,
        edited.use_file_units != default.use_file_units,
        edited.forward_flip != default.forward_flip,
        edited.normal_y_flip != default.normal_y_flip,
    ]
    .into_iter()
    .filter(|&c| c)
    .count();
    section(
        ui,
        &mut cx,
        egui::Id::new(("import_section", path)),
        "Import Settings",
        changes,
        None,
        |ui, cx| {
            let id = at(cx, "scale");
            let doc = "Multiplies the model after the unit conversion";
            float_row(
                ui,
                cx,
                id,
                "Scale",
                Some(doc),
                &mut edited.scale,
                default.scale,
                &SCALE,
            );
            let id = at(cx, "use_file_units");
            let doc = "Off: the file's numbers are metres";
            let units = &mut edited.use_file_units;
            bool_row(
                ui,
                cx,
                id,
                "Use file units",
                Some(doc),
                units,
                default.use_file_units,
            );
            let id = at(cx, "forward_flip");
            let doc = "Turn the model 180 degrees about Y";
            let flip = &mut edited.forward_flip;
            bool_row(
                ui,
                cx,
                id,
                "Forward flip",
                Some(doc),
                flip,
                default.forward_flip,
            );
            let id = at(cx, "normal_y_flip");
            let doc = "Invert the green channel of normal maps (DirectX)";
            let flip = &mut edited.normal_y_flip;
            bool_row(
                ui,
                cx,
                id,
                "Normal Y flip",
                Some(doc),
                flip,
                default.normal_y_flip,
            );
            let dirty = edited != saved;
            ui.horizontal(|ui| {
                let button = ui.add_enabled(dirty, egui::Button::new("Apply"));
                ui.interact(button.rect, apply_id(path), egui::Sense::hover());
                apply = button.clicked();
                let button = ui.add_enabled(dirty, egui::Button::new("Revert"));
                ui.interact(button.rect, revert_id(path), egui::Sense::hover());
                revert = button.clicked();
            });
            false
        },
    );
    let mut applied = false;
    if apply {
        match edited.write(path) {
            Ok(()) => {
                applied = true;
                tracing::info!("import settings of {} applied", path.display());
            }
            Err(error) => tracing::error!(
                "could not save the import settings of {}: {error:#}",
                path.display()
            ),
        }
    }
    if applied || revert || edited == saved {
        ui.data_mut(|d| d.remove::<ImportSettings>(memory));
    } else {
        ui.data_mut(|d| d.insert_temp(memory, edited));
    }
}
