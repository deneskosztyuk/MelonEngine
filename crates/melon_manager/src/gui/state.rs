//! The manager window's state and every list action, free of drawing code.

use std::path::{Path, PathBuf};

use crate::store::{ProjectList, Row, Sort, read_row, visible};

/// Rows moved by PageUp / PageDown.
const PAGE: usize = 10;

pub enum View {
    List,
}

pub enum Action {
    Select(PathBuf),
    Open,
    OpenFolder,
    Remove,
    ToggleFavourite,
    SetSort(Sort),
    Refresh,
    Key(egui::Key, egui::Modifiers),
}

pub struct ManagerState {
    pub list: ProjectList,
    pub rows: Vec<Row>,
    pub selected: Option<PathBuf>,
    pub filter: String,
    pub status: Option<String>,
    pub view: View,
    /// Set by Ctrl+F (and at start); the view focuses the filter field and clears it.
    pub focus_filter: bool,
    /// The view says whether a text field has focus, so Delete / Home / End edit text.
    pub typing: bool,
    /// Set when a key moved the selection; the view scrolls to it and clears it.
    pub reveal_selected: bool,
    pub engine_root: PathBuf,
    projects_file: PathBuf,
}

impl ManagerState {
    pub fn new(projects_file: PathBuf, engine_root: PathBuf) -> Self {
        let (list, status) = ProjectList::load(&projects_file);
        let mut state = Self {
            list,
            rows: Vec::new(),
            selected: None,
            filter: String::new(),
            status,
            view: View::List,
            focus_filter: true,
            typing: false,
            reveal_selected: false,
            engine_root,
            projects_file,
        };
        state.refresh();
        state
    }

    /// Row indexes in display order (filter, favourites first, sort).
    pub fn visible(&self) -> Vec<usize> {
        visible(&self.rows, &self.filter, self.list.sort)
    }

    pub fn selected_row(&self) -> Option<&Row> {
        let sel = self.selected.as_ref()?;
        self.rows.iter().find(|r| &r.entry.path == sel)
    }

    fn refresh(&mut self) {
        self.rows = self
            .list
            .entries
            .iter()
            .map(|e| read_row(e, &self.engine_root))
            .collect();
        if self.selected_row().is_none() {
            self.selected = None;
        }
    }

    /// Saves the list, then re-reads the rows. A failed save goes to the status line.
    fn changed(&mut self) {
        if let Err(e) = self.list.save(&self.projects_file) {
            self.status = Some(format!("Cannot save the project list: {e}"));
        }
        self.refresh();
    }

    /// The filter can hide the selected row; it must not stay selected unseen.
    pub fn drop_hidden_selection(&mut self) {
        if let Some(sel) = &self.selected
            && !self
                .visible()
                .iter()
                .any(|&i| &self.rows[i].entry.path == sel)
        {
            self.selected = None;
        }
    }

    pub fn apply(&mut self, action: Action) {
        self.drop_hidden_selection();
        if !matches!(action, Action::Refresh | Action::Key(..)) {
            self.status = None;
        }
        match action {
            Action::Select(path) => self.selected = Some(path),
            Action::Open => {
                if self.selected_row().is_some_and(|r| r.missing) {
                    self.status = Some("Folder not found".into());
                }
                // A present project opens through the build view (not built yet).
            }
            Action::OpenFolder => {
                let Some(row) = self.selected_row() else {
                    return;
                };
                if row.missing {
                    self.status = Some("Folder not found".into());
                } else if let Err(e) = open_folder(&row.entry.path) {
                    self.status = Some(format!("Cannot open the folder: {e}"));
                }
            }
            Action::Remove => {
                let Some(row) = self.selected_row() else {
                    return;
                };
                let (path, name) = (row.entry.path.clone(), row.name.clone());
                self.list.remove(&path);
                self.selected = None;
                self.changed();
                // A save error from `changed` stays on the status line.
                if self.status.is_none() {
                    self.status = Some(format!(
                        "Removed {name} from the list. Files were not deleted."
                    ));
                }
            }
            Action::ToggleFavourite => {
                let Some(path) = self.selected.clone() else {
                    return;
                };
                if let Some(e) = self.list.entries.iter_mut().find(|e| e.path == path) {
                    e.favourite = !e.favourite;
                    self.changed();
                }
            }
            Action::SetSort(sort) => {
                self.list.sort = sort;
                self.changed();
            }
            Action::Refresh => self.refresh(),
            Action::Key(key, mods) => self.key(key, mods),
        }
    }

    fn key(&mut self, key: egui::Key, mods: egui::Modifiers) {
        use egui::Key::*;
        let ctrl = mods.command;
        match key {
            F if ctrl => self.focus_filter = true,
            Enter if !ctrl => self.apply(Action::Open),
            Delete if !self.typing => self.apply(Action::Remove),
            D if ctrl => self.apply(Action::ToggleFavourite),
            Escape => self.filter.clear(),
            ArrowUp => self.step(-1),
            ArrowDown => self.step(1),
            PageUp => self.step(-(PAGE as isize)),
            PageDown => self.step(PAGE as isize),
            Home if !self.typing => self.step(isize::MIN),
            End if !self.typing => self.step(isize::MAX),
            _ => {}
        }
    }

    /// Moves the selection `by` rows in display order, clamped; with no visible
    /// selection, down starts at the first row and up at the last.
    fn step(&mut self, by: isize) {
        let order = self.visible();
        if order.is_empty() {
            return;
        }
        let at = self
            .selected
            .as_ref()
            .and_then(|s| order.iter().position(|&i| &self.rows[i].entry.path == s));
        let last = order.len() - 1;
        let to = match at {
            Some(at) => at.saturating_add_signed(by).min(last),
            None if by < 0 => last,
            None => 0,
        };
        self.selected = Some(self.rows[order[to]].entry.path.clone());
        self.reveal_selected = true;
    }
}

fn open_folder(path: &Path) -> std::io::Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program).arg(path).spawn()?;
    Ok(())
}

/// "Never", "Just now", "5 minutes ago", ... for the row's last line.
pub fn relative_time(last_opened: Option<u64>, now: u64) -> String {
    let Some(then) = last_opened else {
        return "Never".into();
    };
    let secs = now.saturating_sub(then);
    let plural = |n: u64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match secs {
        0..60 => "Just now".into(),
        60..3600 => plural(secs / 60, "minute"),
        3600..86_400 => plural(secs / 3600, "hour"),
        86_400..2_592_000 => plural(secs / 86_400, "day"),
        2_592_000..31_536_000 => plural(secs / 2_592_000, "month"),
        _ => plural(secs / 31_536_000, "year"),
    }
}

/// Shortens `s` to at most `max` characters by replacing its middle with "...".
pub fn middle_truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max || max < 4 {
        return s.to_owned();
    }
    let keep = max - 3;
    let (head, tail) = (keep.div_ceil(2), keep / 2);
    let mut out: String = chars[..head].iter().collect();
    out.push_str("...");
    out.extend(&chars[chars.len() - tail..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use melon_core::project::ProjectFile;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("melon_gui_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A state over `names` (each a real project folder), plus the projects file.
    fn state(tag: &str, names: &[&str]) -> (ManagerState, PathBuf) {
        let base = temp(tag);
        let mut list = ProjectList::default();
        for n in names {
            let dir = base.join(n);
            std::fs::create_dir_all(&dir).unwrap();
            ProjectFile::new(n, "x").save(&dir).unwrap();
            list.add(dir).unwrap();
        }
        let file = base.join("projects.ron");
        list.save(&file).unwrap();
        (ManagerState::new(file.clone(), base.clone()), file)
    }

    fn path_of(s: &ManagerState, name: &str) -> PathBuf {
        s.rows
            .iter()
            .find(|r| r.name == name)
            .unwrap()
            .entry
            .path
            .clone()
    }

    fn key(s: &mut ManagerState, k: egui::Key) {
        s.apply(Action::Key(k, egui::Modifiers::NONE));
    }

    #[test]
    fn remove_keeps_files_and_sets_status() {
        let (mut s, file) = state("remove", &["Alpha", "Beta"]);
        let alpha = path_of(&s, "Alpha");
        s.apply(Action::Select(alpha.clone()));
        s.apply(Action::Remove);
        assert!(alpha.join("melon.project.ron").exists());
        assert_eq!(
            s.status.as_deref(),
            Some("Removed Alpha from the list. Files were not deleted.")
        );
        assert_eq!(s.rows.len(), 1);
        assert_eq!(s.selected, None);
        assert_eq!(ProjectList::load(&file).0.entries.len(), 1);
    }

    #[test]
    fn favourite_toggles_and_saves() {
        let (mut s, file) = state("fav", &["Alpha"]);
        let alpha = path_of(&s, "Alpha");
        s.apply(Action::Select(alpha));
        s.apply(Action::ToggleFavourite);
        assert!(s.rows[0].entry.favourite);
        assert!(ProjectList::load(&file).0.entries[0].favourite);
        s.apply(Action::Key(egui::Key::D, egui::Modifiers::COMMAND));
        assert!(!ProjectList::load(&file).0.entries[0].favourite);
    }

    #[test]
    fn arrow_keys_move_selection_in_visible_order() {
        // Display order: favourite first, then by name.
        let (mut s, _) = state("arrows", &["Cc", "Aa", "Bb"]);
        s.list.sort = Sort::Name;
        let cc = path_of(&s, "Cc");
        s.apply(Action::Select(cc));
        s.apply(Action::ToggleFavourite);
        let order = |s: &ManagerState| -> Vec<String> {
            s.visible()
                .iter()
                .map(|&i| s.rows[i].name.clone())
                .collect()
        };
        assert_eq!(order(&s), ["Cc", "Aa", "Bb"]);
        s.selected = None;
        key(&mut s, egui::Key::ArrowDown);
        assert_eq!(s.selected_row().unwrap().name, "Cc");
        key(&mut s, egui::Key::ArrowDown);
        assert_eq!(s.selected_row().unwrap().name, "Aa");
        key(&mut s, egui::Key::End);
        assert_eq!(s.selected_row().unwrap().name, "Bb");
        key(&mut s, egui::Key::ArrowDown);
        assert_eq!(s.selected_row().unwrap().name, "Bb");
        key(&mut s, egui::Key::PageUp);
        assert_eq!(s.selected_row().unwrap().name, "Cc");
        key(&mut s, egui::Key::ArrowUp);
        assert_eq!(s.selected_row().unwrap().name, "Cc");
    }

    #[test]
    fn enter_on_missing_row_refuses() {
        let (mut s, _) = state("missing", &["Alpha"]);
        let alpha = path_of(&s, "Alpha");
        std::fs::remove_dir_all(&alpha).unwrap();
        s.apply(Action::Refresh);
        s.apply(Action::Select(alpha));
        key(&mut s, egui::Key::Enter);
        assert_eq!(s.status.as_deref(), Some("Folder not found"));
        assert!(matches!(s.view, View::List));
    }

    #[test]
    fn focus_refresh_marks_deleted_project_missing() {
        let (mut s, _) = state("refresh", &["Alpha"]);
        assert!(!s.rows[0].missing);
        std::fs::remove_dir_all(&s.rows[0].entry.path).unwrap();
        s.apply(Action::Refresh);
        assert!(s.rows[0].missing);
    }

    #[test]
    fn delete_ignores_selection_hidden_by_filter() {
        let (mut s, _) = state("hidden", &["Alpha", "Beta"]);
        let alpha = path_of(&s, "Alpha");
        s.apply(Action::Select(alpha));
        s.filter = "beta".into();
        key(&mut s, egui::Key::Delete);
        assert_eq!(s.list.entries.len(), 2);
        assert_eq!(s.selected, None);
    }

    #[test]
    fn sort_choice_persists() {
        let (mut s, file) = state("sort", &["Alpha"]);
        s.apply(Action::SetSort(Sort::Name));
        assert_eq!(ProjectList::load(&file).0.sort, Sort::Name);
        let again = ManagerState::new(file, s.engine_root.clone());
        assert_eq!(again.list.sort, Sort::Name);
    }

    #[test]
    fn esc_clears_filter_first() {
        let (mut s, _) = state("esc", &["Alpha", "Beta"]);
        let alpha = path_of(&s, "Alpha");
        s.apply(Action::Select(alpha.clone()));
        s.filter = "alp".into();
        key(&mut s, egui::Key::Escape);
        assert_eq!(s.filter, "");
        assert_eq!(s.selected, Some(alpha));
    }

    #[test]
    fn save_failure_reaches_status() {
        let (mut s, _) = state("save_fail", &["Alpha"]);
        s.list.read_only = true;
        s.apply(Action::SetSort(Sort::Name));
        assert!(s.status.as_deref().unwrap().starts_with("Cannot save"));
    }

    #[test]
    fn text_helpers() {
        assert_eq!(relative_time(None, 5), "Never");
        assert_eq!(relative_time(Some(100), 130), "Just now");
        assert_eq!(relative_time(Some(0), 3 * 3600), "3 hours ago");
        assert_eq!(relative_time(Some(0), 86_400), "1 day ago");
        assert_eq!(middle_truncate("abcdefghij", 10), "abcdefghij");
        assert_eq!(middle_truncate("abcdefghij", 8), "abc...ij");
    }
}
