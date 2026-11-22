//! The build / run view: one launch of a project's editor or player, its
//! log, and how its phases move the manager window.

use std::collections::VecDeque;
use std::path::PathBuf;

use egui::{Button, ProgressBar, RichText, ScrollArea, Spinner, TextStyle, Ui};
use melon_editor::theme::{colors, sizes};

use super::state::Action;
use crate::launch::{Launch, Phase, Target, first_error, parse_progress};

/// Lines of the log the failure view shows.
const FAILURE_LINES: usize = 40;

pub struct BuildView {
    pub launch: Launch,
    pub target: Target,
    pub name: String,
    pub path: PathBuf,
    pub crate_name: String,
    pub follow: bool,
    pub phase: Phase,
    hidden: bool,
}

pub enum Transition {
    Stay,
    HideWindow,
    /// Back to the list, with a status line.
    ShowList(Option<String>),
    ShowCrash {
        code: i32,
    },
    ShowFailure,
}

impl BuildView {
    pub fn new(
        launch: Launch,
        target: Target,
        name: String,
        path: PathBuf,
        crate_name: String,
    ) -> Self {
        Self {
            launch,
            target,
            name,
            path,
            crate_name,
            follow: true,
            phase: Phase::Building { done: 0, total: 0 },
            hidden: false,
        }
    }

    /// Polls the launch and says what the window should do about it.
    pub fn next(&mut self) -> Transition {
        let was_running = self.phase == Phase::Running;
        self.phase = self.launch.poll().clone();
        match (&self.phase, self.target) {
            (Phase::Running, Target::Editor) if !self.hidden => {
                self.hidden = true;
                Transition::HideWindow
            }
            (Phase::Exited { code: 0, ran: true }, _) => Transition::ShowList(None),
            (Phase::Exited { code, ran: true }, Target::Editor) => {
                Transition::ShowCrash { code: *code }
            }
            // A crashed player has no banner (its copy is about the editor): show its log.
            (Phase::Exited { .. }, _) => Transition::ShowFailure,
            (Phase::Cancelled, Target::Player) if was_running => {
                Transition::ShowList(Some(format!("Stopped {}", self.name)))
            }
            (Phase::Cancelled, _) => Transition::ShowList(Some("Open cancelled".into())),
            _ => Transition::Stay,
        }
    }

    pub fn is_finished(&self) -> bool {
        matches!(self.phase, Phase::Exited { .. } | Phase::Cancelled)
    }

    /// "The editor for X closed unexpectedly (code n)." or the game's twin.
    pub fn closed_text(&self, code: i32) -> String {
        match self.target {
            Target::Editor => format!(
                "The editor for {} closed unexpectedly (code {code}).",
                self.name
            ),
            Target::Player => format!("The game {} closed unexpectedly (code {code}).", self.name),
        }
    }

    /// The log as shown: cargo's progress redraws dropped, colour codes stripped.
    pub fn displayed(&self) -> Vec<String> {
        self.launch
            .lines()
            .iter()
            .filter(|l| parse_progress(l).is_none())
            .map(|l| strip_ansi(l))
            .collect()
    }

    /// The whole kept log, colour codes stripped, for the clipboard.
    fn full_log(&self) -> String {
        let lines: Vec<String> = self.launch.lines().iter().map(|l| strip_ansi(l)).collect();
        lines.join("\n")
    }
}

/// Removes `ESC [ ... <final byte>` sequences.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // The `[` after ESC is not the final byte; parameters are 0x20..=0x3f.
            if chars.clone().next() == Some('[') {
                chars.next();
            }
            for n in chars.by_ref() {
                if ('\x40'..='\x7e').contains(&n) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn elapsed_text(b: &BuildView) -> String {
    let s = b.launch.elapsed().as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

fn log(ui: &mut Ui, lines: &[String], follow: bool, error_at: Option<usize>) {
    let row = ui.text_style_height(&TextStyle::Monospace);
    egui::Frame::new()
        .fill(colors::CHROME)
        .stroke(egui::Stroke::new(1.0, colors::BORDER))
        .inner_margin(sizes::SPACING)
        .show(ui, |ui| {
            ScrollArea::vertical()
                .auto_shrink(false)
                .stick_to_bottom(follow)
                .show_rows(ui, row, lines.len(), |ui, range| {
                    for i in range {
                        let mut text = RichText::new(&lines[i]).monospace();
                        if error_at == Some(i) {
                            text = text.color(colors::ERROR);
                        }
                        ui.add(egui::Label::new(text).truncate());
                    }
                });
        });
}

/// The build screen: header, hint, progress, Cancel and the live log.
pub fn show_build(ui: &mut Ui, b: &mut BuildView, actions: &mut Vec<Action>) {
    let header = match b.target {
        Target::Editor => format!("Opening {}", b.name),
        Target::Player => format!("Building {} player", b.name),
    };
    ui.horizontal(|ui| {
        ui.heading(header);
        ui.label(RichText::new(elapsed_text(b)).color(colors::TEXT_MUTED));
    });
    ui.label(
        RichText::new("First build takes a few minutes (graphics, physics and UI libraries).")
            .color(colors::TEXT_MUTED),
    );
    ui.add_space(sizes::SPACING);
    ui.horizontal(|ui| {
        match b.phase {
            Phase::Building { done, total } if total > 0 => {
                ui.add(
                    ProgressBar::new(done as f32 / total as f32)
                        .desired_width(ui.available_width() - 200.0)
                        .text(format!("Building… {done} of {total} crates")),
                );
            }
            Phase::Running => {
                ui.add(Spinner::new());
                ui.label("Starting editor…");
            }
            _ => {
                ui.add(Spinner::new());
                ui.label("Building…");
            }
        }
        if ui
            .button("Cancel")
            .on_hover_text("Stop the build")
            .clicked()
        {
            actions.push(Action::Cancel);
        }
    });
    ui.checkbox(&mut b.follow, "Follow log");
    log(ui, &b.displayed(), b.follow, None);
}

/// The failure screen: the last lines with the first error marked, and the way out.
pub fn show_failure(ui: &mut Ui, b: &BuildView, actions: &mut Vec<Action>) {
    let title = match b.phase {
        Phase::Exited { code, ran: true } => b.closed_text(code),
        _ => "Build failed".to_owned(),
    };
    ui.heading(RichText::new(title).color(colors::ERROR));
    let shown: VecDeque<String> = b.displayed().into();
    let start = shown.len().saturating_sub(FAILURE_LINES);
    let error_at = first_error(&shown);
    ui.add_space(sizes::SPACING);
    let tail: Vec<String> = shown.iter().skip(start).cloned().collect();
    let error_in_tail = error_at.and_then(|i| i.checked_sub(start));
    ui.allocate_ui(
        egui::vec2(
            ui.available_width(),
            (ui.available_height() - sizes::INPUT_HEIGHT - 4.0 * sizes::SPACING).max(0.0),
        ),
        |ui| log(ui, &tail, false, error_in_tail),
    );
    ui.add_space(sizes::SPACING);
    ui.horizontal(|ui| {
        if ui.add(Button::new("Retry").fill(colors::ACCENT)).clicked() {
            actions.push(Action::Retry);
        }
        if ui
            .button("Copy log")
            .on_hover_text("Copy the whole log to the clipboard")
            .clicked()
        {
            ui.ctx().copy_text(b.full_log());
        }
        if ui.button("Open Folder").clicked() {
            actions.push(Action::OpenFolder);
        }
        if ui
            .button("Back")
            .on_hover_text("Return to the project list")
            .clicked()
        {
            actions.push(Action::Back);
        }
    });
}

/// The banner on the list after an editor crash.
pub fn crash_banner(ui: &mut Ui, b: &BuildView, code: i32, actions: &mut Vec<Action>) {
    egui::Frame::new()
        .fill(colors::SURFACE_RAISED)
        .stroke(egui::Stroke::new(1.0, colors::ERROR))
        .inner_margin(sizes::SPACING)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(b.closed_text(code)).color(colors::ERROR_TEXT));
                if ui
                    .add(Button::new("Reopen").fill(colors::ACCENT))
                    .on_hover_text("Open the project in the editor again")
                    .clicked()
                {
                    actions.push(Action::Reopen);
                }
                if ui
                    .button("Show log")
                    .on_hover_text("Show the build log")
                    .clicked()
                {
                    actions.push(Action::ShowLog);
                }
            });
        });
    ui.add_space(sizes::SPACING);
}

/// The strip above the list while a player runs.
pub fn running_strip(ui: &mut Ui, b: &BuildView, actions: &mut Vec<Action>) {
    egui::Frame::new()
        .fill(colors::SURFACE_RAISED)
        .stroke(egui::Stroke::new(1.0, colors::SUCCESS))
        .inner_margin(sizes::SPACING)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Running: {}", b.name)).color(colors::SUCCESS));
                if ui.button("Stop").on_hover_text("Stop the game").clicked() {
                    actions.push(Action::Cancel);
                }
            });
        });
    ui.add_space(sizes::SPACING);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::{Launch, Phase, Target};

    fn view(target: Target, phases: Vec<Phase>) -> BuildView {
        BuildView::new(
            Launch::fake(phases),
            target,
            "Alpha".into(),
            "/x/Alpha".into(),
            "alpha".into(),
        )
    }

    #[test]
    fn editor_running_hides() {
        let mut b = view(Target::Editor, vec![Phase::Running]);
        assert!(matches!(b.next(), Transition::HideWindow));
        assert!(matches!(b.next(), Transition::Stay));
    }

    #[test]
    fn nonzero_after_running_is_crash() {
        let mut b = view(Target::Editor, vec![Phase::Exited { code: 3, ran: true }]);
        assert!(matches!(b.next(), Transition::ShowCrash { code: 3 }));
    }

    #[test]
    fn exit_before_running_is_build_failure() {
        let mut b = view(
            Target::Editor,
            vec![Phase::Exited {
                code: 101,
                ran: false,
            }],
        );
        assert!(matches!(b.next(), Transition::ShowFailure));
    }

    #[test]
    fn cancel_returns_with_status() {
        let mut b = view(Target::Editor, vec![Phase::Cancelled]);
        match b.next() {
            Transition::ShowList(Some(s)) => assert_eq!(s, "Open cancelled"),
            _ => panic!("expected ShowList"),
        }
    }

    #[test]
    fn closed_text_names_editor_or_game() {
        let e = view(Target::Editor, vec![]);
        let p = view(Target::Player, vec![]);
        assert_eq!(
            e.closed_text(3),
            "The editor for Alpha closed unexpectedly (code 3)."
        );
        assert_eq!(
            p.closed_text(3),
            "The game Alpha closed unexpectedly (code 3)."
        );
    }

    #[test]
    fn stopping_a_running_player_says_stopped() {
        let mut b = view(Target::Player, vec![Phase::Running, Phase::Cancelled]);
        b.next();
        match b.next() {
            Transition::ShowList(Some(s)) => assert_eq!(s, "Stopped Alpha"),
            _ => panic!("expected ShowList"),
        }
        let mut b = view(Target::Player, vec![Phase::Cancelled]);
        match b.next() {
            Transition::ShowList(Some(s)) => assert_eq!(s, "Open cancelled"),
            _ => panic!("expected ShowList"),
        }
    }

    #[test]
    fn player_running_stays_visible() {
        let mut b = view(Target::Player, vec![Phase::Running]);
        assert!(matches!(b.next(), Transition::Stay));
    }

    #[test]
    fn displayed_log_drops_progress_and_ansi() {
        let mut b = view(Target::Editor, vec![]);
        for l in [
            "   Compiling \x1b[1;32mnaga\x1b[0m v0.1",
            "    Building [==>   ] 3/10: naga",
            "error: boom",
        ] {
            b.launch.push_line(l.into());
        }
        assert_eq!(b.displayed(), ["   Compiling naga v0.1", "error: boom"]);
    }
}
