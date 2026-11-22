//! The "New project" dialog: fields, live validation and drawing.

use std::path::{Path, PathBuf};

use egui::{Button, Modal, RichText, Ui};
use melon_editor::theme::{colors, sizes};

use super::state::{Action, ManagerState};
use crate::validate::{
    target_dir, validate_location, validate_location_creating_parent, validate_name,
};

pub struct NewDialog {
    pub name: String,
    pub parent: PathBuf,
    pub create_folder: bool,
    pub open_when_created: bool,
    /// A failure of Create itself, shown under the preview.
    pub error: Option<String>,
    /// The folder Create would make, or the first rule broken.
    pub preview: Result<PathBuf, String>,
    /// The default parent, which Create makes when it is missing.
    pub default_parent: PathBuf,
    /// `git` was missing when the dialog opened.
    pub git_missing: bool,
    focus_name: bool,
}

/// The remembered parent, else `<USERPROFILE|HOME>/Documents/MelonProjects`.
pub fn default_parent(remembered: Option<&Path>) -> PathBuf {
    remembered.map(Path::to_path_buf).unwrap_or_else(|| {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
        PathBuf::from(home.unwrap_or_default())
            .join("Documents")
            .join("MelonProjects")
    })
}

impl NewDialog {
    pub fn new(parent: PathBuf, engine_root: &Path) -> Self {
        let mut d = Self {
            name: String::new(),
            default_parent: parent.clone(),
            parent,
            create_folder: true,
            open_when_created: true,
            error: None,
            preview: Err(String::new()),
            git_missing: !crate::template::git_available(),
            focus_name: true,
        };
        d.update_preview(engine_root);
        d
    }

    /// Called on every edit.
    pub fn update_preview(&mut self, engine_root: &Path) {
        self.error = None;
        self.preview = validate_name(&self.name).and_then(|_| {
            let target = target_dir(&self.parent, &self.name, self.create_folder);
            // The default folder is made by Create, so only its absence is excused.
            let missing_default = self.parent == self.default_parent && !self.parent.exists();
            let checked = if missing_default {
                validate_location_creating_parent(&target, engine_root)
            } else {
                validate_location(&target, engine_root)
            };
            checked.map(|()| target)
        });
    }
}

pub fn show(ui: &mut Ui, state: &mut ManagerState, actions: &mut Vec<Action>) {
    let engine_root = state.engine_root.clone();
    let Some(d) = state.dialog.as_mut() else {
        return;
    };
    let mut changed = false;
    let mut cancel = false;
    let mut create = false;
    Modal::new(egui::Id::new("new_project")).show(ui.ctx(), |ui| {
        ui.set_width(sizes::DIALOG_NEW);
        ui.heading("New project");
        ui.add_space(sizes::SPACING);
        ui.label("Name");
        let name = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(f32::INFINITY));
        if d.focus_name {
            name.request_focus();
            d.focus_name = false;
        }
        changed |= name.changed();
        ui.add_space(sizes::SPACING);
        ui.label("Location");
        let row = egui::vec2(ui.available_width(), sizes::INPUT_HEIGHT);
        ui.allocate_ui_with_layout(
            row,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if ui.button("Browse…").clicked() {
                    actions.push(Action::BrowseParent);
                }
                ui.add(egui::Label::new(d.parent.display().to_string()).truncate());
            },
        );
        changed |= ui
            .checkbox(&mut d.create_folder, "Create a folder for the project")
            .changed();
        ui.checkbox(&mut d.open_when_created, "Open when created");
        ui.add_space(sizes::SPACING);
        match &d.preview {
            Ok(path) => {
                ui.label(
                    RichText::new(format!("\u{2713} Will create: {}", path.display()))
                        .color(colors::SUCCESS),
                );
            }
            Err(e) if e.is_empty() => {
                ui.label(" ");
            }
            Err(e) => {
                ui.label(RichText::new(format!("\u{2717} {e}")).color(colors::ERROR));
            }
        }
        if let Some(e) = &d.error {
            ui.label(RichText::new(format!("\u{2717} {e}")).color(colors::ERROR));
        }
        if d.git_missing {
            ui.label(
                RichText::new("git was not found. The project is created without a repository.")
                    .color(colors::WARNING),
            );
        }
        ui.add_space(sizes::SPACING);
        ui.horizontal(|ui| {
            let ok = d.preview.is_ok();
            if ui
                .add_enabled(ok, Button::new("Create").fill(colors::ACCENT))
                .clicked()
            {
                create = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
    });
    if changed {
        d.update_preview(&engine_root);
    }
    if create {
        actions.push(Action::Create);
    }
    if cancel {
        actions.push(Action::CancelDialog);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_updates_on_name_edit() {
        let parent = std::env::temp_dir().join(format!("melon_preview_{}", std::process::id()));
        std::fs::create_dir_all(&parent).unwrap();
        let engine = Path::new("/nonexistent_engine_root");
        let mut d = NewDialog::new(parent.clone(), engine);
        assert!(d.preview.is_err());
        d.name = "1bad".into();
        d.update_preview(engine);
        assert!(d.preview.is_err());
        d.name = "ui_preview_x".into();
        d.update_preview(engine);
        assert_eq!(d.preview, Ok(parent.join("ui_preview_x")));
        d.create_folder = false;
        d.update_preview(engine);
        assert_eq!(d.preview, Ok(parent.clone()));
        let _ = std::fs::remove_dir_all(parent);
    }

    #[test]
    fn missing_default_parent_still_checks_other_rules() {
        let base = std::env::temp_dir().join(format!("melon_defmissing_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let parent = base.join("MelonProjects");
        let engine = Path::new("/nonexistent_engine_root");
        let mut d = NewDialog::new(parent.clone(), engine);
        d.name = "Fine".into();
        d.update_preview(engine);
        assert_eq!(d.preview, Ok(parent.join("Fine")));
        d.name = "a".repeat(40);
        d.parent = base.join("x".repeat(200));
        d.default_parent = d.parent.clone();
        d.update_preview(engine);
        assert!(d.preview.is_err(), "{:?}", d.preview);
        // Inside the engine folder: still refused.
        d.parent = base.join("MelonProjects");
        d.default_parent = d.parent.clone();
        d.update_preview(&base);
        assert!(d.preview.is_err(), "{:?}", d.preview);
        let _ = std::fs::remove_dir_all(base);
    }
}
