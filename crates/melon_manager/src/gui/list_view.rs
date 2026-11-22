//! Draws the project list and turns clicks and keys into `Action`s.

use egui::{Align, Align2, Button, CornerRadius, Layout, RichText, Sense, Stroke, TextStyle, Ui};
use melon_editor::theme::{colors, sizes};

use super::build_view;
use super::new_dialog;
use super::state::{Action, ManagerState, View, middle_truncate, relative_time};
use crate::store::{EngineState, Row, Sort};

/// Share of a row's width the name and path column may use.
const LEFT_SHARE: f32 = 0.6;

/// Width of the empty state's two buttons, to centre them.
const EMPTY_BUTTONS_WIDTH: f32 = 190.0;

const NEW_TIP: &str = "Create a new game project (Ctrl+N)";
const IMPORT_TIP: &str = "Add an existing project folder (Ctrl+I)";
const LOCATE_TIP: &str = "Point to the project's new folder";
const OPEN_TIP: &str = "Open the selected project in the editor (Enter)";
const RUN_TIP: &str = "Build and start the game without the editor (Ctrl+Enter)";
const REMOVE_TIP: &str = "Remove from this list. Files stay on disk (Del)";

pub fn show(ui: &mut Ui, state: &mut ManagerState) {
    let keys: Vec<(egui::Key, egui::Modifiers)> = ui.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => Some((*key, *modifiers)),
                _ => None,
            })
            .collect()
    });
    let mut actions = Vec::new();

    if !matches!(state.view, View::List) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(colors::SURFACE)
                    .inner_margin(sizes::SPACING),
            )
            .show(ui, |ui| match (&state.view, state.launch.as_mut()) {
                (View::Build, Some(b)) => build_view::show_build(ui, b, &mut actions),
                (_, Some(b)) => build_view::show_failure(ui, b, &mut actions),
                _ => {}
            });
        for action in actions {
            state.apply(action);
        }
        return;
    }

    egui::Panel::top("toolbar")
        .exact_size(sizes::TOOLBAR_HEIGHT)
        .frame(
            egui::Frame::new()
                .fill(colors::CHROME_RAISED)
                .inner_margin(egui::vec2(sizes::SPACING, sizes::SPACING)),
        )
        .show(ui, |ui| toolbar(ui, state, &mut actions));
    egui::Panel::bottom("status_bar")
        .exact_size(sizes::STATUS_HEIGHT)
        .frame(
            egui::Frame::new()
                .fill(colors::CHROME)
                .inner_margin(egui::vec2(sizes::SPACING, 2.0)),
        )
        .show(ui, |ui| status_bar(ui, state));
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(colors::SURFACE)
                .inner_margin(sizes::SPACING),
        )
        .show(ui, |ui| {
            if let Some((b, code)) = &state.crash {
                build_view::crash_banner(ui, b, *code, &mut actions);
            }
            if let Some(b) = state.launch.as_ref().filter(|b| !b.is_finished()) {
                build_view::running_strip(ui, b, &mut actions);
            }
            strip(ui, state, &mut actions);
            state.drop_hidden_selection();
            list(ui, state, &mut actions);
        });

    new_dialog::show(ui, state, &mut actions);
    if state.poll_pick() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }

    for action in actions {
        state.apply(action);
    }
    for (key, mods) in keys {
        state.apply(Action::Key(key, mods));
    }
}

fn toolbar(ui: &mut Ui, state: &ManagerState, actions: &mut Vec<Action>) {
    let selected = state.selected.is_some();
    let free = selected && !state.busy();
    ui.horizontal(|ui| {
        if ui
            .add(Button::new("New Project").fill(colors::ACCENT))
            .on_hover_text(NEW_TIP)
            .clicked()
        {
            actions.push(Action::NewProject);
        }
        if ui.button("Import").on_hover_text(IMPORT_TIP).clicked() {
            actions.push(Action::Import);
        }
        ui.separator();
        let mut button = |ui: &mut Ui, label: &str, tip: &str, enabled: bool, action: Action| {
            let r = ui.add_enabled(enabled, Button::new(label));
            if r.on_hover_text(tip).on_disabled_hover_text(tip).clicked() {
                actions.push(action);
            }
        };
        button(ui, "Open", OPEN_TIP, free, Action::Open);
        button(ui, "Run Game", RUN_TIP, free, Action::Run);
        button(
            ui,
            "Open Folder",
            "Show the project folder in Explorer",
            selected,
            Action::OpenFolder,
        );
        ui.separator();
        button(ui, "Remove from list", REMOVE_TIP, selected, Action::Remove);
    });
}

fn strip(ui: &mut Ui, state: &mut ManagerState, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        let sort_width = sizes::QUALITY_DROPDOWN;
        let filter = ui.add(
            egui::TextEdit::singleline(&mut state.filter)
                .hint_text("Filter projects")
                .desired_width(ui.available_width() - sort_width - 2.0 * sizes::SPACING),
        );
        if state.focus_filter {
            filter.request_focus();
            state.focus_filter = false;
        }
        state.typing = filter.has_focus();
        filter.on_hover_text("Filter projects (Ctrl+F)");
        let label = match state.list.sort {
            Sort::LastOpened => "Last opened",
            Sort::Name => "Name",
        };
        egui::ComboBox::from_id_salt("sort")
            .selected_text(label)
            .width(sort_width)
            .show_ui(ui, |ui| {
                for (sort, name) in [(Sort::LastOpened, "Last opened"), (Sort::Name, "Name")] {
                    if ui.selectable_label(state.list.sort == sort, name).clicked() {
                        actions.push(Action::SetSort(sort));
                    }
                }
            });
    });
}

fn list(ui: &mut Ui, state: &mut ManagerState, actions: &mut Vec<Action>) {
    let order = state.visible();
    if order.is_empty() {
        empty_state(ui, state, actions);
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let busy = state.busy();
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            for (index, &i) in order.iter().enumerate() {
                let r = &state.rows[i];
                let selected = state.selected.as_ref() == Some(&r.entry.path);
                let reveal = selected && state.reveal_selected;
                let running = state.running_path() == Some(r.entry.path.as_path());
                row(
                    ui,
                    r,
                    (index, selected, reveal),
                    (running, busy),
                    now,
                    actions,
                );
            }
        });
    state.reveal_selected = false;
}

fn empty_state(ui: &mut Ui, state: &mut ManagerState, actions: &mut Vec<Action>) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() / 3.0);
        if state.rows.is_empty() {
            ui.heading("No projects yet");
            ui.label(
                RichText::new("Create a new game, or add one you already have.")
                    .color(colors::TEXT_MUTED),
            );
            ui.add_space(sizes::SPACING);
            ui.horizontal(|ui| {
                // Centre the two buttons: the row is as wide as its content.
                ui.add_space((ui.available_width() - EMPTY_BUTTONS_WIDTH).max(0.0) / 2.0);
                if ui
                    .add(Button::new("New Project").fill(colors::ACCENT))
                    .on_hover_text(NEW_TIP)
                    .clicked()
                {
                    actions.push(Action::NewProject);
                }
                if ui.button("Import").on_hover_text(IMPORT_TIP).clicked() {
                    actions.push(Action::Import);
                }
            });
            ui.add_space(sizes::SPACING);
            ui.label(
                RichText::new("Projects are folders with a melon.project.ron file.")
                    .small()
                    .color(colors::TEXT_MUTED),
            );
        } else {
            ui.label(format!("No projects match “{}”.", state.filter));
            if ui.button("Clear filter").clicked() {
                state.filter.clear();
            }
        }
    });
}

fn row(
    ui: &mut Ui,
    r: &Row,
    (index, selected, reveal): (usize, bool, bool),
    (running, busy): (bool, bool),
    now: u64,
    actions: &mut Vec<Action>,
) {
    let path = &r.entry.path;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), sizes::MANAGER_ROW),
        Sense::hover(),
    );
    let id = ui.id().with(path);
    let resp = ui.interact(rect, id, Sense::click());
    let radius = CornerRadius::same(sizes::RADIUS);
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, radius, colors::ACCENT_SOFT);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, colors::ACCENT),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() {
        painter.rect_filled(rect, radius, colors::ROW_HOVER);
    } else {
        painter.rect_filled(rect, radius, colors::INSPECTOR_ROWS[index % 2]);
    }
    if reveal {
        resp.scroll_to_me(None);
    }

    let body = TextStyle::Body.resolve(ui.style());
    let small = TextStyle::Small.resolve(ui.style());
    let ink = if r.missing {
        colors::TEXT_DISABLED
    } else {
        colors::TEXT
    };
    let meta = if r.missing {
        colors::TEXT_MUTED
    } else if selected {
        colors::TEXT
    } else {
        colors::TEXT_SECONDARY
    };
    let char_width = painter
        .layout_no_wrap("0".into(), small.clone(), ink)
        .size()
        .x;

    // Star.
    let star = egui::Rect::from_min_size(
        rect.min + egui::vec2(sizes::SPACING, 0.0),
        egui::vec2(sizes::ROW_HEIGHT, rect.height()),
    );
    let star_resp = ui
        .interact(star, id.with("star"), Sense::click())
        .on_hover_text("Favourite (Ctrl+D)");
    ui.painter().text(
        star.center(),
        Align2::CENTER_CENTER,
        "\u{2605}",
        body.clone(),
        if r.entry.favourite {
            colors::WARNING
        } else {
            colors::TEXT_MUTED
        },
    );
    if star_resp.clicked() {
        actions.push(Action::Select(path.clone()));
        actions.push(Action::ToggleFavourite);
    }

    // Locate and Remove of a missing row, at the right edge.
    let mut right = rect.right() - sizes::SPACING;
    if r.missing {
        let buttons = [
            ("Remove from list", REMOVE_TIP, Action::Remove),
            ("Locate", LOCATE_TIP, Action::Locate),
        ];
        for (label, tip, action) in buttons {
            let text_width = ui
                .painter()
                .layout_no_wrap(label.into(), body.clone(), ink)
                .size()
                .x;
            let width = text_width + 2.0 * ui.spacing().button_padding.x;
            let button = egui::Rect::from_center_size(
                egui::pos2(right - width / 2.0, rect.center().y),
                egui::vec2(width, sizes::INPUT_HEIGHT),
            );
            let clicked = ui
                .new_child(egui::UiBuilder::new().max_rect(button))
                .add(Button::new(label))
                .on_hover_text(tip)
                .clicked();
            if clicked {
                actions.push(Action::Select(path.clone()));
                actions.push(action);
            }
            right = button.left() - sizes::SPACING;
        }
    }

    // Left column: name + version, then the path.
    let left = star.right() + sizes::SPACING;
    // Line 1 sits on the row's middle, line 2 hangs from it: both columns are centred.
    let mid = rect.center().y;
    let painter = ui.painter();
    let name = painter.text(
        egui::pos2(left, mid),
        Align2::LEFT_BOTTOM,
        &r.name,
        body,
        ink,
    );
    if let Some(v) = &r.version {
        painter.text(
            egui::pos2(name.right() + sizes::SPACING, name.bottom()),
            Align2::LEFT_BOTTOM,
            v,
            small.clone(),
            meta,
        );
    }
    let left_width = (right - left) * LEFT_SHARE;
    let path_text = path.to_string_lossy();
    painter.text(
        egui::pos2(left, mid),
        Align2::LEFT_TOP,
        middle_truncate(&path_text, (left_width / char_width) as usize),
        small.clone(),
        meta,
    );

    // Right column: last opened, then the state line.
    painter.text(
        egui::pos2(right, mid),
        Align2::RIGHT_BOTTOM,
        relative_time(r.entry.last_opened, now),
        small.clone(),
        colors::TEXT_SECONDARY,
    );
    let right_chars = ((right - left) * (1.0 - LEFT_SHARE) / char_width) as usize;
    let state_line = |text: String, color| {
        painter.text(
            egui::pos2(right, mid),
            Align2::RIGHT_TOP,
            middle_truncate(&text, right_chars),
            small.clone(),
            color,
        );
    };
    if r.missing {
        state_line("Folder not found".into(), colors::WARNING);
    } else if running {
        let galley = painter.layout_no_wrap("Running".into(), small.clone(), colors::SUCCESS);
        let dot = egui::pos2(
            right - galley.size().x - sizes::SPACING,
            mid + galley.size().y / 2.0,
        );
        painter.circle_filled(dot, 3.0, colors::SUCCESS);
        painter.galley(
            egui::pos2(right - galley.size().x, mid),
            galley,
            colors::SUCCESS,
        );
    } else if let Some(e) = &r.error {
        state_line(e.clone(), colors::ERROR_TEXT);
    } else {
        match &r.engine {
            EngineState::NotFound(p) => {
                state_line(
                    format!("Engine not found at {}", p.display()),
                    colors::WARNING,
                );
            }
            EngineState::Other(p) => {
                let galley = painter.layout_no_wrap(
                    "Other engine".into(),
                    small.clone(),
                    colors::TEXT_MUTED,
                );
                let chip = egui::Rect::from_min_max(
                    egui::pos2(right - galley.size().x, mid),
                    egui::pos2(right, mid + galley.size().y),
                )
                .expand2(egui::vec2(sizes::SPACING, 1.0));
                painter.rect_stroke(
                    chip,
                    CornerRadius::same(sizes::RADIUS),
                    Stroke::new(1.0, colors::BORDER_STRONG),
                    egui::StrokeKind::Inside,
                );
                painter.galley(
                    egui::pos2(right - galley.size().x, mid),
                    galley,
                    colors::TEXT_MUTED,
                );
                ui.interact(chip, id.with("engine"), Sense::hover())
                    .on_hover_text(p.display().to_string());
            }
            EngineState::Same | EngineState::Unknown => {}
        }
    }

    if resp.clicked() || resp.secondary_clicked() {
        actions.push(Action::Select(path.clone()));
    }
    if resp.double_clicked() {
        actions.push(Action::Open);
    }
    resp.on_hover_text(path.display().to_string())
        .context_menu(|ui| {
            let fav = if r.entry.favourite {
                "Remove from favourites"
            } else {
                "Add to favourites"
            };
            let mut items = vec![
                ("Open", Action::Open),
                ("Run Game", Action::Run),
                ("Open Folder", Action::OpenFolder),
            ];
            if r.missing {
                items.push(("Locate", Action::Locate));
            }
            items.push((fav, Action::ToggleFavourite));
            items.push(("Remove from list", Action::Remove));
            for (label, action) in items {
                let enabled = !(busy && matches!(action, Action::Open | Action::Run));
                if ui.add_enabled(enabled, Button::new(label)).clicked() {
                    actions.push(Action::Select(path.clone()));
                    actions.push(action);
                    ui.close();
                }
            }
        });
}

fn status_bar(ui: &mut Ui, state: &ManagerState) {
    ui.horizontal_centered(|ui| {
        let n = state.rows.len();
        ui.label(format!("{n} project{}", if n == 1 { "" } else { "s" }));
        if let Some(status) = &state.status {
            ui.separator();
            ui.label(status);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format!(
                    "MelonEngine v{} at {}",
                    env!("CARGO_PKG_VERSION"),
                    state.engine_root.display()
                ))
                .color(colors::TEXT_MUTED),
            );
        });
    });
}
