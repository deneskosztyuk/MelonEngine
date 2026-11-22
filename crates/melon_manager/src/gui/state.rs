//! The manager window's state and every list action, free of drawing code.

use std::path::{Path, PathBuf};

use melon_core::project::ProjectFile;

use super::build_view::{BuildView, Transition};
use super::new_dialog::{NewDialog, default_parent};
use crate::launch::{Launch, Phase, Target};
use crate::store::{ProjectList, Row, Sort, read_row, visible};
use crate::template::{NewProject, create_project};

/// Rows moved by PageUp / PageDown.
const PAGE: usize = 10;

pub enum View {
    List,
    /// The live build of `ManagerState::launch`.
    Build,
    /// The log of a finished `ManagerState::launch`.
    Failure,
}

/// Starts cargo for a project folder, its crate name and what to run.
pub type SpawnFn = fn(&Path, &str, Target) -> Result<Launch, String>;

fn real_spawn(path: &Path, crate_name: &str, target: Target) -> Result<Launch, String> {
    let cargo = melon_core::package::find_cargo()
        .map_err(|e| format!("Cannot start cargo: {e:#}. Is Rust installed?"))?;
    let exe = std::env::current_exe().map_err(|e| format!("Cannot start cargo: {e}"))?;
    Launch::spawn(path, crate_name, target, &cargo, &exe)
}

/// What a folder picker running on its own thread is for.
pub enum PickKind {
    Import,
    Locate(PathBuf),
    Browse,
}

struct Pick {
    kind: PickKind,
    rx: std::sync::mpsc::Receiver<Option<PathBuf>>,
}

pub enum Action {
    NewProject,
    Import,
    Locate,
    BrowseParent,
    Create,
    CancelDialog,
    Select(PathBuf),
    Open,
    Run,
    /// Stops the build or the running game.
    Cancel,
    Retry,
    Back,
    ShowLog,
    Reopen,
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
    pub dialog: Option<NewDialog>,
    /// The editor or player being built or run; one at a time.
    pub launch: Option<BuildView>,
    /// An editor that closed with an error (code), shown as a banner on the list.
    pub crash: Option<(BuildView, i32)>,
    /// The window waits on the editor: `gui` hides it.
    pub hidden: bool,
    pub(crate) spawn: SpawnFn,
    pick: Option<Pick>,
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
            dialog: None,
            launch: None,
            crash: None,
            hidden: false,
            spawn: real_spawn,
            pick: None,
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

    /// Adopts `projects.ron` as it is on disk (the CLI or another manager may have changed it),
    /// keeping the GUI-owned sort. Call before every change that is then saved. A broken file or
    /// a read-only list is left alone.
    fn reload_list(&mut self) {
        if self.list.read_only {
            return;
        }
        let (mut disk, warning) = ProjectList::load(&self.projects_file);
        if warning.is_none() {
            disk.sort = self.list.sort;
            self.list = disk;
            self.refresh();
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

    /// Runs a folder picker on a thread (the UI never blocks); `poll_pick` collects it.
    fn start_pick(&mut self, kind: PickKind, start: Option<PathBuf>) {
        let title = match kind {
            PickKind::Import => Some("Import project"),
            PickKind::Locate(_) => Some("Locate project"),
            PickKind::Browse => None,
        };
        if self.pick.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new();
            if let Some(title) = title {
                dialog = dialog.set_title(title);
            }
            if let Some(dir) = start.filter(|d| d.is_dir()) {
                dialog = dialog.set_directory(dir);
            }
            let _ = tx.send(dialog.pick_folder());
        });
        self.pick = Some(Pick { kind, rx });
    }

    /// Handles a finished picker. True while one is still open.
    pub fn poll_pick(&mut self) -> bool {
        let Some(pick) = self.pick.take() else {
            return false;
        };
        match pick.rx.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.pick = Some(pick);
                return true;
            }
            // Cancelled, or the dialog thread died.
            Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            Ok(Some(folder)) => match pick.kind {
                PickKind::Import => self.import_folder(folder),
                PickKind::Locate(old) => self.locate_folder(&old, folder),
                PickKind::Browse => {
                    if let Some(d) = &mut self.dialog {
                        d.parent = folder;
                        d.update_preview(&self.engine_root);
                    }
                }
            },
        }
        false
    }

    /// Adds the project in `folder`; the status line says why not.
    pub fn import_folder(&mut self, folder: PathBuf) {
        let file = match ProjectFile::load(&folder) {
            Ok(f) => f,
            Err(e) => {
                self.status = Some(e.to_string());
                return;
            }
        };
        self.reload_list();
        if let Err(e) = self.list.add(folder) {
            self.status = Some(e);
            return;
        }
        self.show_new_entry();
        self.status = None;
        self.changed();
        if self.status.is_none() {
            self.status = Some(format!("Added {}", file.name));
        }
    }

    /// Points the entry at `old` to `folder`, which must hold a project file.
    pub fn locate_folder(&mut self, old: &Path, folder: PathBuf) {
        let file = match ProjectFile::load(&folder) {
            Ok(f) => f,
            Err(e) => {
                self.status = Some(e.to_string());
                return;
            }
        };
        self.reload_list();
        let mut other = self.list.clone();
        other.remove(old);
        if let Err(e) = other.add(folder) {
            self.status = Some(e);
            return;
        }
        let new = other.entries.pop().expect("add pushed an entry").path;
        if let Some(e) = self.list.entries.iter_mut().find(|e| e.path == old) {
            e.path = new.clone();
        }
        self.selected = Some(new);
        self.status = None;
        self.changed();
        if self.status.is_none() {
            self.status = Some(format!("Located {}", file.name));
        }
    }

    /// Selects the entry just added, and clears a filter that would hide it.
    fn show_new_entry(&mut self) {
        self.selected = self.list.entries.last().map(|e| e.path.clone());
        self.filter.clear();
        self.reveal_selected = true;
    }

    fn create(&mut self) {
        let Some(d) = self.dialog.as_mut() else {
            return;
        };
        d.update_preview(&self.engine_root);
        if d.preview.is_err() {
            return;
        }
        if d.parent == d.default_parent
            && !d.parent.exists()
            && let Err(e) = std::fs::create_dir_all(&d.parent)
        {
            d.error = Some(format!("Could not create the folder: {e}"));
            return;
        }
        let req = NewProject {
            name: d.name.clone(),
            parent: d.parent.clone(),
            create_folder: d.create_folder,
            git: true,
        };
        let (name, parent) = (d.name.clone(), d.parent.clone());
        let open = d.open_when_created;
        let made = match create_project(&req, &self.engine_root) {
            Ok(m) => m,
            Err(e) => {
                d.error = Some(e);
                return;
            }
        };
        self.dialog = None;
        self.reload_list();
        if let Err(e) = self.list.add(made.root) {
            self.status = Some(e);
            return;
        }
        self.list.default_parent = Some(parent);
        self.show_new_entry();
        self.status = None;
        self.changed();
        // A save error from `changed` stays on the status line.
        if self.status.is_none() {
            self.status = Some(match made.git_warning {
                Some(w) => format!("Created {name}. {w}"),
                None => format!("Created {name}"),
            });
        }
        if open {
            self.start(Target::Editor);
        }
    }

    /// True while a launch is building or running.
    pub fn busy(&self) -> bool {
        self.launch.as_ref().is_some_and(|b| !b.is_finished())
    }

    /// The project folder whose editor or player is running (its row says so).
    pub fn running_path(&self) -> Option<&Path> {
        self.launch
            .as_ref()
            .filter(|b| !b.is_finished())
            .map(|b| b.path.as_path())
    }

    /// Opens the selected project; the status line says why not.
    fn start(&mut self, target: Target) {
        if self.busy() {
            return;
        }
        let Some(row) = self.selected_row() else {
            return;
        };
        if row.missing {
            self.status = Some("Folder not found".into());
            return;
        }
        let (path, name) = (row.entry.path.clone(), row.name.clone());
        match ProjectFile::load(&path) {
            Ok(f) => self.spawn_launch(path, name, f.crate_name, target),
            Err(e) => self.status = Some(e.to_string()),
        }
    }

    fn spawn_launch(&mut self, path: PathBuf, name: String, crate_name: String, target: Target) {
        match (self.spawn)(&path, &crate_name, target) {
            Ok(launch) => {
                self.crash = None;
                self.selected = Some(path.clone());
                self.launch = Some(BuildView::new(launch, target, name, path, crate_name));
                self.view = View::Build;
            }
            Err(e) => self.status = Some(e),
        }
    }

    /// Starts the same launch again (Retry, Reopen).
    fn relaunch(&mut self, b: BuildView) {
        self.spawn_launch(b.path, b.name, b.crate_name, b.target);
    }

    /// Polls the launch and moves the view and window; call every frame.
    pub fn tick(&mut self) {
        if matches!(self.view, View::Failure) {
            return;
        }
        let Some(b) = self.launch.as_mut() else {
            return;
        };
        let transition = b.next();
        if matches!(transition, Transition::HideWindow) {
            self.hidden = true;
            return;
        }
        if matches!(transition, Transition::Stay) {
            // A running game keeps the manager on the list, under its strip.
            if b.target == Target::Player && b.phase == Phase::Running {
                self.view = View::List;
            }
            return;
        }
        self.hidden = false;
        let b = self.launch.take().expect("checked above");
        match transition {
            Transition::ShowList(status) => {
                self.view = View::List;
                if matches!(b.phase, Phase::Exited { .. }) {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs());
                    self.reload_list();
                    self.list.touch(&b.path, now);
                    self.changed();
                }
                self.status = status.or(self.status.take());
            }
            Transition::ShowCrash { code } => {
                self.view = View::List;
                self.crash = Some((b, code));
            }
            _ => {
                self.view = View::Failure;
                self.status = Some("Build failed".into());
                self.launch = Some(b);
            }
        }
    }

    /// Cancels a running launch (the window is closing).
    pub fn shutdown(&mut self) {
        if let Some(b) = &mut self.launch {
            b.launch.cancel();
        }
    }

    pub fn apply(&mut self, action: Action) {
        self.drop_hidden_selection();
        if !matches!(action, Action::Refresh | Action::Key(..)) {
            self.status = None;
        }
        match action {
            Action::NewProject => {
                let parent = default_parent(self.list.default_parent.as_deref());
                self.dialog = Some(NewDialog::new(parent, &self.engine_root));
            }
            Action::Import => self.start_pick(PickKind::Import, None),
            Action::Locate => {
                if let Some(row) = self.selected_row().filter(|r| r.missing) {
                    let old = row.entry.path.clone();
                    let start = old.parent().map(Path::to_path_buf);
                    self.start_pick(PickKind::Locate(old), start);
                }
            }
            Action::BrowseParent => {
                let start = self.dialog.as_ref().map(|d| d.parent.clone());
                self.start_pick(PickKind::Browse, start);
            }
            Action::Create => self.create(),
            Action::CancelDialog => self.dialog = None,
            Action::Select(path) => self.selected = Some(path),
            Action::Open => self.start(Target::Editor),
            Action::Run => self.start(Target::Player),
            Action::Cancel => {
                if let Some(b) = &mut self.launch {
                    b.launch.cancel();
                }
            }
            Action::Retry => {
                if let Some(b) = self.launch.take() {
                    self.view = View::List;
                    self.relaunch(b);
                }
            }
            Action::Back => {
                self.launch = None;
                self.view = View::List;
            }
            Action::ShowLog => {
                if let Some((b, _)) = self.crash.take() {
                    self.launch = Some(b);
                    self.view = View::Failure;
                }
            }
            Action::Reopen => {
                if let Some((b, _)) = self.crash.take() {
                    self.relaunch(b);
                }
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
                self.reload_list();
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
                self.reload_list();
                let Some(path) = self.selected.clone() else {
                    return;
                };
                if let Some(e) = self.list.entries.iter_mut().find(|e| e.path == path) {
                    e.favourite = !e.favourite;
                    self.changed();
                }
            }
            Action::SetSort(sort) => {
                self.reload_list();
                self.list.sort = sort;
                self.changed();
            }
            Action::Refresh => {
                self.reload_list();
                self.refresh();
            }
            Action::Key(key, mods) => self.key(key, mods),
        }
    }

    fn key(&mut self, key: egui::Key, mods: egui::Modifiers) {
        use egui::Key::*;
        let ctrl = mods.command;
        if matches!(self.view, View::Failure) {
            if key == Escape {
                self.apply(Action::Back);
            }
            return;
        }
        if !matches!(self.view, View::List) {
            return;
        }
        if self.dialog.is_some() {
            match key {
                Escape => self.dialog = None,
                Enter => self.create(),
                _ => {}
            }
            return;
        }
        match key {
            N if ctrl => self.apply(Action::NewProject),
            I if ctrl => self.apply(Action::Import),
            F if ctrl => self.focus_filter = true,
            Enter if ctrl => self.apply(Action::Run),
            Enter => self.apply(Action::Open),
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

    /// A CLI-style add straight to the file, behind the state's back.
    fn cli_add(file: &Path, name: &str) {
        let dir = file.parent().unwrap().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        ProjectFile::new(name, "x").save(&dir).unwrap();
        let (mut list, _) = ProjectList::load(file);
        list.add(dir).unwrap();
        list.save(file).unwrap();
    }

    #[test]
    fn favourite_keeps_entries_added_by_the_cli() {
        let (mut s, file) = state("lost_fav", &["Alpha"]);
        cli_add(&file, "Beta");
        let alpha = path_of(&s, "Alpha");
        s.apply(Action::Select(alpha));
        s.apply(Action::ToggleFavourite);
        let saved = ProjectList::load(&file).0;
        assert_eq!(saved.entries.len(), 2);
        assert!(saved.entries[0].favourite);
    }

    #[test]
    fn touch_after_launch_keeps_entries_added_by_the_cli() {
        let (mut s, file) = launched(
            "lost_touch",
            Target::Editor,
            vec![Phase::Running, Phase::Exited { code: 0, ran: true }],
        );
        cli_add(&file, "Beta");
        s.tick();
        s.tick();
        let saved = ProjectList::load(&file).0;
        assert_eq!(saved.entries.len(), 2);
        assert!(saved.entries[0].last_opened.is_some());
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

    /// A state with an empty list, a real engine root and an empty parent folder.
    fn fresh(tag: &str) -> (ManagerState, PathBuf, PathBuf) {
        let base = temp(tag);
        let parent = base.join("games");
        std::fs::create_dir_all(&parent).unwrap();
        let file = base.join("projects.ron");
        (
            ManagerState::new(file.clone(), crate::cli::engine_root()),
            parent,
            file,
        )
    }

    #[test]
    fn create_disabled_while_invalid() {
        let (mut s, parent, _) = fresh("invalid");
        s.apply(Action::NewProject);
        let d = s.dialog.as_mut().unwrap();
        d.parent = parent.clone();
        d.name = "1bad".into();
        d.update_preview(&s.engine_root);
        assert!(s.dialog.as_ref().unwrap().preview.is_err());
        s.apply(Action::Create);
        assert!(s.dialog.is_some());
        assert!(s.list.entries.is_empty());
        assert_eq!(parent.read_dir().unwrap().count(), 0);
    }

    #[test]
    fn create_adds_selects_and_remembers_parent() {
        let (mut s, parent, file) = fresh("create");
        s.apply(Action::NewProject);
        let d = s.dialog.as_mut().unwrap();
        d.parent = parent.clone();
        d.name = "Hello".into();
        key(&mut s, egui::Key::Enter);
        assert!(s.dialog.is_none(), "{:?}", s.dialog.map(|d| d.error));
        assert!(parent.join("Hello/melon.project.ron").exists());
        assert_eq!(s.selected_row().unwrap().name, "Hello");
        assert!(s.status.as_deref().unwrap().starts_with("Created Hello"));
        let saved = ProjectList::load(&file).0;
        assert_eq!(saved.entries.len(), 1);
        assert_eq!(saved.default_parent, Some(parent));
    }

    #[test]
    fn enter_create_replaces_leftover_status() {
        let (mut s, parent, _) = fresh("stale");
        s.status = Some("Removed Old from the list. Files were not deleted.".into());
        s.apply(Action::NewProject);
        let d = s.dialog.as_mut().unwrap();
        d.parent = parent;
        d.name = "Hello".into();
        s.status = Some("stale".into());
        key(&mut s, egui::Key::Enter);
        assert!(s.status.as_deref().unwrap().starts_with("Created Hello"));
    }

    #[test]
    fn escape_closes_dialog_before_clearing_filter() {
        let (mut s, _, _) = fresh("esc_dialog");
        s.filter = "x".into();
        s.apply(Action::NewProject);
        key(&mut s, egui::Key::Escape);
        assert!(s.dialog.is_none());
        assert_eq!(s.filter, "x");
    }

    #[test]
    fn import_rejects_folder_without_marker() {
        let (mut s, parent, _) = fresh("import_bad");
        s.import_folder(parent);
        assert_eq!(
            s.status.as_deref(),
            Some("That folder has no melon.project.ron.")
        );
        assert!(s.list.entries.is_empty());
    }

    #[test]
    fn import_adds_and_selects() {
        let (mut s, parent, file) = fresh("import_ok");
        let dir = parent.join("Alpha");
        std::fs::create_dir_all(&dir).unwrap();
        ProjectFile::new("Alpha", "alpha").save(&dir).unwrap();
        s.import_folder(dir);
        assert_eq!(s.selected_row().unwrap().name, "Alpha");
        assert_eq!(ProjectList::load(&file).0.entries.len(), 1);
        s.import_folder(parent.join("Alpha"));
        assert_eq!(
            s.status.as_deref(),
            Some("That project is already in the list.")
        );
    }

    #[test]
    fn locate_updates_path() {
        let (mut s, _) = state("locate", &["Alpha"]);
        let old = path_of(&s, "Alpha");
        let moved = old.with_file_name("Moved");
        std::fs::rename(&old, &moved).unwrap();
        s.apply(Action::Refresh);
        assert!(s.rows[0].missing);
        s.locate_folder(&old, moved.clone());
        assert!(!s.rows[0].missing);
        assert_eq!(s.list.entries.len(), 1);
        assert_eq!(s.selected, Some(s.list.entries[0].path.clone()));
        assert_eq!(s.list.entries[0].path, std::path::absolute(&moved).unwrap());
        // A folder without the marker is refused and the entry stays.
        let empty = old.with_file_name("Empty");
        std::fs::create_dir_all(&empty).unwrap();
        s.locate_folder(&moved, empty);
        assert_eq!(s.list.entries[0].path, std::path::absolute(&moved).unwrap());
        assert!(
            s.status
                .as_deref()
                .unwrap()
                .starts_with("That folder has no")
        );
    }

    /// Opens Alpha with a launch that walks through `phases`.
    fn launched(tag: &str, target: Target, phases: Vec<Phase>) -> (ManagerState, PathBuf) {
        let (mut s, file) = state(tag, &["Alpha"]);
        let alpha = path_of(&s, "Alpha");
        s.selected = Some(alpha.clone());
        s.launch = Some(BuildView::new(
            Launch::fake(phases),
            target,
            "Alpha".into(),
            alpha,
            "x".into(),
        ));
        s.view = View::Build;
        (s, file)
    }

    #[test]
    fn clean_exit_returns_to_list_and_touches() {
        let (mut s, file) = launched(
            "clean",
            Target::Editor,
            vec![Phase::Running, Phase::Exited { code: 0, ran: true }],
        );
        s.tick();
        assert!(s.hidden);
        s.tick();
        assert!(!s.hidden && s.launch.is_none());
        assert!(matches!(s.view, View::List));
        assert!(s.rows[0].entry.last_opened.is_some());
        assert!(ProjectList::load(&file).0.entries[0].last_opened.is_some());
    }

    #[test]
    fn crash_shows_banner_and_reopen_starts_again() {
        let (mut s, _) = launched(
            "crash",
            Target::Editor,
            vec![Phase::Exited { code: 3, ran: true }],
        );
        s.tick();
        assert!(matches!(s.view, View::List));
        assert_eq!(s.crash.as_ref().map(|c| c.1), Some(3));
        s.spawn = |_, _, _| Ok(Launch::fake(vec![]));
        s.apply(Action::Reopen);
        assert!(s.crash.is_none() && s.busy());
        assert!(matches!(s.view, View::Build));
    }

    #[test]
    fn failure_view_keeps_the_launch_until_back() {
        let (mut s, _) = launched(
            "failure",
            Target::Editor,
            vec![Phase::Exited {
                code: 101,
                ran: false,
            }],
        );
        s.tick();
        s.tick();
        assert!(matches!(s.view, View::Failure) && s.launch.is_some());
        s.apply(Action::Back);
        assert!(matches!(s.view, View::List) && s.launch.is_none());
    }

    #[test]
    fn escape_on_failure_view_goes_back() {
        let (mut s, _) = launched(
            "failure_esc",
            Target::Editor,
            vec![Phase::Exited {
                code: 101,
                ran: false,
            }],
        );
        s.tick();
        s.tick();
        assert!(matches!(s.view, View::Failure));
        key(&mut s, egui::Key::Escape);
        assert!(matches!(s.view, View::List) && s.launch.is_none());
    }

    #[test]
    fn cancel_returns_to_list_with_status() {
        let (mut s, _) = launched("cancel", Target::Editor, vec![]);
        s.apply(Action::Cancel);
        s.tick();
        assert!(s.launch.is_none() && matches!(s.view, View::List));
        assert_eq!(s.status.as_deref(), Some("Open cancelled"));
    }

    #[test]
    fn player_running_keeps_list_visible_and_row_running() {
        let (mut s, _) = launched("player", Target::Player, vec![Phase::Running]);
        s.tick();
        assert!(!s.hidden && matches!(s.view, View::List));
        assert_eq!(s.running_path(), Some(path_of(&s, "Alpha").as_path()));
        assert!(s.busy());
        // Only one launch at a time.
        s.apply(Action::Run);
        assert!(s.launch.as_ref().unwrap().target == Target::Player);
    }

    #[test]
    fn open_when_created_starts_a_launch() {
        let (mut s, parent, _) = fresh("open_created");
        s.spawn = |_, crate_name, target| {
            assert_eq!((crate_name, target), ("hello", Target::Editor));
            Ok(Launch::fake(vec![]))
        };
        s.apply(Action::NewProject);
        let d = s.dialog.as_mut().unwrap();
        assert!(d.open_when_created);
        d.parent = parent;
        d.name = "Hello".into();
        s.apply(Action::Create);
        assert!(matches!(s.view, View::Build));
        assert_eq!(s.launch.as_ref().unwrap().name, "Hello");
    }

    #[test]
    fn create_without_open_stays_on_list() {
        let (mut s, parent, _) = fresh("no_open");
        s.spawn = |_, _, _| panic!("must not start");
        s.apply(Action::NewProject);
        let d = s.dialog.as_mut().unwrap();
        d.parent = parent;
        d.name = "Hello".into();
        d.open_when_created = false;
        s.apply(Action::Create);
        assert!(s.launch.is_none());
    }

    #[test]
    fn spawn_error_reaches_status() {
        let (mut s, _) = state("spawn_err", &["Alpha"]);
        let alpha = path_of(&s, "Alpha");
        s.apply(Action::Select(alpha));
        s.spawn = |_, _, _| Err("Cannot start cargo: nope. Is Rust installed?".into());
        s.apply(Action::Open);
        assert!(s.launch.is_none());
        assert!(
            s.status
                .as_deref()
                .unwrap()
                .starts_with("Cannot start cargo")
        );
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
