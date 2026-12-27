//! Live dashboard state. Input and refresh are independent of terminal I/O.
use super::{
    Dashboard, Group, Row, State, chat, chat::Chat, export, keys::Key, order, render, width,
};
use crate::state::RunStatus;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum Action {
    None,
    Quit,
    Open(Box<Row>),
    /// Stop these runs, in order. The owner confirmed them in one answer.
    Stop(Vec<Row>),
    /// Hand the terminal to `adlc-next resume` for this stopped run.
    Resume(Box<Row>),
    /// Archive these finished runs, in order.
    Delete(Vec<Row>),
    /// Send `text` to the OpenCode session of each run. `skipped` names the runs left out.
    Message {
        rows: Vec<Row>,
        text: String,
        skipped: Vec<String>,
    },
    /// Start a new OpenCode session in the main checkout of the repository at `common_dir`
    /// and run `/adlc-next <text>` in it. `key` names the placeholder row.
    NewRequest {
        key: u64,
        common_dir: PathBuf,
        text: String,
    },
    /// Write each run's export to its path. `skipped` names the runs left out.
    Export {
        files: Vec<(Row, PathBuf)>,
        overwrite: bool,
        skipped: Vec<String>,
    },
}

#[derive(Debug)]
enum Mode {
    Normal,
    Search,
    /// `retry` is set after an answer that was neither yes nor no.
    ConfirmStop {
        rows: Vec<Row>,
        retry: bool,
    },
    /// `o` and the second Enter on a row ask before they open the session.
    ConfirmOpen {
        row: Box<Row>,
    },
    /// `d` asks before it deletes these runs and their worktrees and branches.
    ConfirmDelete {
        rows: Vec<Row>,
        retry: bool,
    },
    /// The owner types a message for the OpenCode sessions of `rows`.
    Message {
        rows: Vec<Row>,
        skipped: Vec<String>,
    },
    /// The owner types where the export goes: a file for one run, a folder for many.
    Export {
        rows: Vec<Row>,
        skipped: Vec<String>,
    },
    /// The owner types a new request for the repository at `common_dir`.
    NewRequest {
        repo: String,
        common_dir: PathBuf,
    },
    /// The typed export file exists. `typed` is the text to return to.
    ConfirmOverwrite {
        row: Box<Row>,
        path: PathBuf,
        typed: String,
    },
}

/// A typed answer to a yes or no question, in any case. Anything else asks again.
fn stop_answer(text: &str) -> Option<bool> {
    match text.trim().to_lowercase().as_str() {
        "y" | "yes" => Some(true),
        "n" | "no" => Some(false),
        _ => None,
    }
}

type Id = (PathBuf, String);

/// How long a sent request waits for ADLC to save its run before its row says no run started.
pub const REQUEST_WAIT: u64 = 2 * 60 * 1000;
/// How long the row of a request that started no run stays.
const FAILED_REQUEST_KEPT: u64 = 10 * 60 * 1000;
/// The prefix that the live view adds to a new request.
pub const REQUEST_COMMAND: &str = "/adlc-next ";

/// A request that the live view sent, until ADLC saves its run.
#[derive(Debug, Clone)]
struct Pending {
    key: u64,
    repo: String,
    common_dir: PathBuf,
    text: String,
    /// When the owner sent it, in Unix milliseconds.
    at: u64,
    /// The new session and the folder it runs in, once the server made it.
    session: Option<(String, PathBuf)>,
}

pub struct View {
    pub dashboard: Dashboard,
    /// Whether older finished, stopped and abandoned runs show.
    pub all: bool,
    query: String,
    input: String,
    number: String,
    numbered_rows: Vec<(usize, Id)>,
    /// The current row: the row that the cursor is on.
    current: Option<Id>,
    /// Rows that show their sections below their line.
    expanded: BTreeSet<Id>,
    /// Expanded rows, the most recently expanded first. The first rows load their chat.
    expand_order: Vec<Id>,
    /// Expanded rows whose Chat section shows its last [`chat::MOST`] messages.
    chat_open: BTreeSet<Id>,
    /// Rows the owner selected with Space for one action on many runs.
    selected: BTreeSet<Id>,
    /// OpenCode session names by session id, for the Session column.
    titles: BTreeMap<String, String>,
    /// The last messages of each run's session.
    chats: BTreeMap<Id, Chat>,
    /// The folder of the last export in this view.
    export_folder: Option<PathBuf>,
    home: Option<PathBuf>,
    /// The time stamp of export names; `None` takes the local time.
    stamp: Option<String>,
    /// The frame of the spinner of working rows.
    spinner: usize,
    /// Requests sent from the view that ADLC has not saved yet.
    pending: Vec<Pending>,
    next_pending: u64,
    mode: Mode,
    pub message: String,
}

fn identity(row: &Row) -> Id {
    (row.common_dir.clone(), row.run.clone())
}

/// `#1, #2, #4`.
fn numbers(rows: &[Row]) -> String {
    rows.iter()
        .map(|row| format!("#{}", row.n))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether the dashboard can stop `row`: it is open and has saved state.
fn can_stop(row: &Row) -> bool {
    row.status == RunStatus::Open && row.state != State::Starting
}

/// Whether `m` can send to `row`: an open OpenCode run that does not wait for the owner,
/// with a known session.
fn message_skip(row: &Row) -> Option<String> {
    let n = row.n;
    if row.harness == Some(crate::claude_code::HARNESS) {
        Some(format!("#{n} runs in Claude Code"))
    } else if row.status != RunStatus::Open || row.state == State::Starting {
        Some(format!("#{n} is not open"))
    } else if row.state == State::Waiting {
        Some(format!("#{n} waits for your answer, so open it with o"))
    } else if row.session.gone == Some(true) || !super::opencode::plain_id(&row.session.open) {
        Some(format!("#{n} has no session to reach"))
    } else {
        None
    }
}

impl View {
    pub fn new(dashboard: Dashboard, all: bool) -> Self {
        let current = dashboard.runs.first().map(identity);
        Self {
            dashboard,
            all,
            query: String::new(),
            input: String::new(),
            number: String::new(),
            numbered_rows: Vec::new(),
            current,
            expanded: BTreeSet::new(),
            expand_order: Vec::new(),
            chat_open: BTreeSet::new(),
            selected: BTreeSet::new(),
            titles: BTreeMap::new(),
            chats: BTreeMap::new(),
            export_folder: None,
            home: export::home(),
            stamp: None,
            spinner: 0,
            pending: Vec::new(),
            next_pending: 1,
            mode: Mode::Normal,
            message: String::new(),
        }
    }

    /// Use `home` for `~` in export paths, and `stamp` in export names. For tests.
    /// Show frame `frame` of the spinner of working rows. Returns whether a visible row
    /// spins, so the caller knows whether to redraw.
    pub fn set_spinner(&mut self, frame: usize) -> bool {
        self.spinner = frame;
        self.visible().iter().any(|row| row.state == State::Working)
    }

    pub fn set_export_base(&mut self, home: Option<PathBuf>, stamp: Option<String>) {
        self.home = home;
        self.stamp = stamp;
    }

    /// Replace the known session names, keyed by `session.open`.
    pub fn set_titles(&mut self, titles: BTreeMap<String, String>) {
        self.titles = titles;
    }

    /// Keep the last messages of `row`'s session.
    pub fn set_chat(&mut self, row: &Row, chat: Chat) {
        self.chats.insert(identity(row), chat);
    }

    pub fn chat(&self, row: &Row) -> Option<&Chat> {
        self.chats.get(&identity(row))
    }

    /// The expanded visible rows that load their chat: at most [`chat::MOST_ROWS`], the most
    /// recently expanded first.
    pub fn chat_rows(&self) -> Vec<Row> {
        let visible = self.visible();
        self.expand_order
            .iter()
            .filter_map(|id| visible.iter().find(|row| identity(row) == *id))
            .take(chat::MOST_ROWS)
            .map(|row| (*row).clone())
            .collect()
    }

    /// The session name of `row`, when the OpenCode server or the Claude Code transcript gave one.
    pub fn title<'a>(&'a self, row: &'a Row) -> Option<&'a str> {
        self.titles
            .get(&row.session.open)
            .or(row.session.title.as_ref())
            .map(String::as_str)
    }

    pub fn is_expanded(&self, row: &Row) -> bool {
        self.expanded.contains(&identity(row))
    }

    pub fn is_selected(&self, row: &Row) -> bool {
        self.selected.contains(&identity(row))
    }

    /// Whether the view asks a question or takes typed text.
    pub fn is_asking(&self) -> bool {
        !matches!(self.mode, Mode::Normal)
    }

    /// Why an action has no run to act on: no current row, or every selected run is hidden.
    fn no_target(&self, verb: &str, key: char) -> String {
        if self.selected.is_empty() {
            format!("No run to {verb}. Move to a row and press {key}.")
        } else {
            "No selected run is visible. Change the filter with /, or select a visible run.".into()
        }
    }

    /// The runs that an action acts on: the visible selected runs, or else the current run.
    fn targets(&self) -> Vec<Row> {
        if self.selected.is_empty() {
            self.current().into_iter().cloned().collect()
        } else {
            self.visible()
                .into_iter()
                .filter(|row| self.is_selected(row))
                .cloned()
                .collect()
        }
    }

    pub fn refresh(&mut self, mut dashboard: Dashboard) {
        let previous: Vec<_> = self.dashboard.runs.iter().map(Row::key).collect();
        dashboard.runs = order(&previous, dashboard.runs);
        // A heavy-load warning stays until the load falls below the lower threshold.
        let was_heavy = self
            .dashboard
            .warnings
            .iter()
            .any(|w| w.code == super::HEAVY_LOAD_CODE);
        let heavy = super::heavy_load(dashboard.load, was_heavy);
        dashboard
            .warnings
            .retain(|w| w.code != super::HEAVY_LOAD_CODE);
        if heavy {
            dashboard
                .warnings
                .push(super::heavy_load_warning(dashboard.load));
        }
        self.dashboard = dashboard;
        self.place_pending();
        let present: BTreeSet<_> = self.dashboard.runs.iter().map(identity).collect();
        self.expanded.retain(|id| present.contains(id));
        self.expand_order.retain(|id| present.contains(id));
        self.chat_open.retain(|id| present.contains(id));
        self.selected.retain(|id| present.contains(id));
        self.chats.retain(|id, _| present.contains(id));
        self.ensure_current();
        if let Mode::ConfirmStop { rows, .. } = &mut self.mode {
            // Ask about the runs as they are now. Drop the runs that can no longer be stopped.
            let asked = rows.len();
            *rows = rows
                .iter()
                .filter_map(|row| {
                    self.dashboard
                        .runs
                        .iter()
                        .find(|r| identity(r) == identity(row) && r.status == RunStatus::Open)
                        .cloned()
                })
                .collect();
            if rows.is_empty() {
                self.mode = Mode::Normal;
                self.input.clear();
                self.message = if asked == 1 {
                    "The run is no longer open, so nothing was stopped.".into()
                } else {
                    "The selected runs are no longer open, so nothing was stopped.".into()
                };
            }
        }
    }

    /// Record the result of sending request `key`: the new session and its folder, or why it
    /// failed. A failed request leaves no row.
    pub fn request_sent(&mut self, key: u64, result: Result<(String, PathBuf), String>) {
        match result {
            Ok(session) => {
                if let Some(pending) = self.pending.iter_mut().find(|p| p.key == key) {
                    pending.session = Some(session);
                }
                self.message = "Sent the request. It shows as a run once ADLC starts it.".into();
            }
            Err(error) => {
                self.pending.retain(|p| p.key != key);
                self.message = format!(
                    "Did not start the request: {}.",
                    error.trim_end_matches('.')
                );
            }
        }
        self.place_pending();
    }

    /// Put a row for each request that ADLC has not saved yet among the runs. A request
    /// leaves when a run's session is its session, or a while after it started no run.
    fn place_pending(&mut self) {
        let now = self.dashboard.now;
        let runs = &self.dashboard.runs;
        self.pending.retain(|pending| {
            let saved = pending.session.as_ref().is_some_and(|(id, _)| {
                runs.iter().any(|row| {
                    row.placeholder.is_none()
                        && (row.session.open == *id
                            || row.session.holder == *id
                            || row.session.watch.contains(id))
                })
            });
            !saved && now.saturating_sub(pending.at) < REQUEST_WAIT + FAILED_REQUEST_KEPT
        });
        let previous: Vec<_> = self.dashboard.runs.iter().map(Row::key).collect();
        let mut runs: Vec<Row> = std::mem::take(&mut self.dashboard.runs)
            .into_iter()
            .filter(|row| row.placeholder.is_none())
            .collect();
        runs.extend(self.pending.iter().map(|pending| pending_row(pending, now)));
        self.dashboard.runs = order(&previous, runs);
        self.ensure_current();
    }

    pub fn visible(&self) -> Vec<&Row> {
        let query = self.query.to_lowercase();
        self.dashboard
            .runs
            .iter()
            .filter(|row| {
                query.is_empty()
                    || row.repo.to_lowercase().contains(&query)
                    || row
                        .branch
                        .as_deref()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&query)
                    || row.request.to_lowercase().contains(&query)
                    || self
                        .title(row)
                        .is_some_and(|title| title.to_lowercase().contains(&query))
            })
            .collect()
    }

    fn ensure_current(&mut self) {
        let rows = self.visible();
        if !rows.iter().any(|row| Some(identity(row)) == self.current) {
            self.current = rows.first().map(|row| identity(row));
        }
    }

    /// The row that the cursor is on.
    pub fn current(&self) -> Option<&Row> {
        self.visible()
            .into_iter()
            .find(|row| Some(identity(row)) == self.current)
    }

    fn clear_number(&mut self) {
        self.number.clear();
        self.numbered_rows.clear();
    }

    fn filtered(&self) -> bool {
        !self.query.is_empty()
    }

    /// Move the cursor one visible row down or up.
    fn step_current(&mut self, down: bool) {
        let rows = self.visible();
        if !rows.is_empty() {
            let index = rows
                .iter()
                .position(|row| Some(identity(row)) == self.current)
                .unwrap_or(0);
            let next = if down {
                (index + 1).min(rows.len() - 1)
            } else {
                index.saturating_sub(1)
            };
            self.current = Some(identity(rows[next]));
        }
        self.clear_number();
    }

    fn expand(&mut self, id: Id) {
        self.expand_order.retain(|other| *other != id);
        self.expand_order.insert(0, id.clone());
        self.expanded.insert(id);
    }

    /// The visible runs that `a` expands: the active group, and the cursor's section when it
    /// is Stalled and failed or Stopped.
    fn expand_ids(&self) -> Vec<Id> {
        let cursor_group = self.current().map(|row| row.state.group());
        self.visible()
            .into_iter()
            .filter(|row| {
                let group = row.state.group();
                group == "active"
                    || (Some(group) == cursor_group
                        && matches!(group, "stalled-failed" | "stopped"))
            })
            .map(identity)
            .collect()
    }

    fn collapse(&mut self, id: &Id) {
        self.expanded.remove(id);
        self.expand_order.retain(|other| other != id);
        self.chat_open.remove(id);
    }

    /// Right expands the current row, then opens its Chat section. Left closes the Chat
    /// section, then collapses the row. `None` expands or collapses the row.
    fn expand_current(&mut self, right: Option<bool>) {
        if let Some(id) = self.current.clone() {
            let expanded = self.expanded.contains(&id);
            match right {
                Some(true) if expanded => {
                    self.chat_open.insert(id);
                }
                Some(true) => self.expand(id),
                Some(false) if self.chat_open.remove(&id) => {}
                Some(false) => self.collapse(&id),
                None if expanded => self.collapse(&id),
                None => self.expand(id),
            }
        }
        self.clear_number();
    }

    fn edit_input(&mut self, key: &Key) {
        match key {
            Key::Backspace => {
                self.input.pop();
            }
            Key::Char(ch) if !ch.is_control() && self.input.len() < 4096 => {
                self.input.push(*ch);
            }
            _ => {}
        }
    }

    /// Ask where the export of the target runs goes.
    fn start_export(&mut self) {
        let targets = self.targets();
        let (rows, skipped): (Vec<Row>, Vec<Row>) =
            targets.into_iter().partition(export::exportable);
        let skipped: Vec<String> = skipped
            .iter()
            .map(|row| format!("#{} has no session", row.n))
            .collect();
        if rows.is_empty() {
            self.message = match skipped.as_slice() {
                [] => self.no_target("export", 's'),
                _ => format!("Nothing to export: {}.", skipped.join(", ")),
            };
            return;
        }
        let folder = self
            .export_folder
            .clone()
            .or_else(|| self.home.clone())
            .unwrap_or_else(|| PathBuf::from("/"));
        self.input = if let [row] = rows.as_slice() {
            let name = self.export_name(row);
            export::shown_path(&export::free_path(&folder, &name), self.home.as_deref())
        } else {
            export::folder_text(&folder, self.home.as_deref())
        };
        self.mode = Mode::Export { rows, skipped };
    }

    fn export_name(&self, row: &Row) -> String {
        let stamp = self.stamp.clone().unwrap_or_else(export::stamp_now);
        export::file_name(self.title(row), &row.run, &stamp)
    }

    /// Check the typed export path. Return the action, or keep the prompt open with a reason.
    fn submit_export(&mut self, rows: Vec<Row>, skipped: Vec<String>) -> Action {
        let typed = self.input.clone();
        let Some(path) = export::typed_path(&typed, self.home.as_deref()) else {
            self.message = "Type a path.".into();
            self.mode = Mode::Export { rows, skipped };
            return Action::None;
        };
        let shown = |path: &Path| export::shown_path(path, self.home.as_deref());
        if rows.len() > 1 {
            if !path.is_dir() {
                self.message = format!("{} is not a folder. Type another.", shown(&path));
                self.mode = Mode::Export { rows, skipped };
                return Action::None;
            }
            let mut files: Vec<(Row, PathBuf)> = Vec::new();
            for row in rows {
                let name = self.export_name(&row);
                let mut target = export::free_path(&path, &name);
                // Two runs with one name in one minute take the next free names.
                while files.iter().any(|(_, other)| *other == target) {
                    let stem = target
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    target = export::free_path(&path, &format!("{stem}-2.json"));
                }
                files.push((row, target));
            }
            self.export_folder = Some(path);
            self.input.clear();
            return Action::Export {
                files,
                overwrite: false,
                skipped,
            };
        }
        let row = rows.into_iter().next().expect("one run");
        let path = if path.is_dir() {
            export::free_path(&path, &self.export_name(&row))
        } else {
            path
        };
        let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
        if !folder.is_dir() {
            self.message = format!(
                "The folder {} does not exist. Type another path.",
                shown(&folder)
            );
            self.mode = Mode::Export {
                rows: vec![row],
                skipped,
            };
            return Action::None;
        }
        if std::fs::symlink_metadata(&path).is_ok() {
            self.mode = Mode::ConfirmOverwrite {
                row: Box::new(row),
                path,
                typed,
            };
            self.input.clear();
            return Action::None;
        }
        self.export_folder = Some(folder);
        self.input.clear();
        Action::Export {
            files: vec![(row, path)],
            overwrite: false,
            skipped,
        }
    }

    pub fn handle(&mut self, key: Key) -> Action {
        if key == Key::Interrupt {
            return Action::Quit;
        }
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => {}
            Mode::Search => {
                match key {
                    Key::Escape => {
                        self.input.clear();
                        self.query.clear();
                    }
                    Key::Enter => self.input.clear(),
                    // The arrow keys move and expand while the owner types. Letter keys stay text.
                    Key::Up | Key::Down => {
                        self.step_current(key == Key::Down);
                        self.mode = Mode::Search;
                    }
                    Key::Left | Key::Right => {
                        self.expand_current(Some(key == Key::Right));
                        self.mode = Mode::Search;
                    }
                    _ => {
                        self.edit_input(&key);
                        self.query = self.input.clone();
                        self.mode = Mode::Search;
                    }
                }
                self.ensure_current();
                return Action::None;
            }
            Mode::ConfirmStop { rows, retry } => {
                self.message.clear();
                match key {
                    Key::Escape => self.input.clear(),
                    Key::Enter => match stop_answer(&std::mem::take(&mut self.input)) {
                        Some(true) => {
                            self.selected.clear();
                            return Action::Stop(rows);
                        }
                        Some(false) => {
                            self.message = match rows.as_slice() {
                                [row] => format!(
                                    "Kept the run on {}.",
                                    row.branch.as_deref().unwrap_or("(detached)")
                                ),
                                _ => format!("Kept {} runs.", rows.len()),
                            };
                        }
                        None => self.mode = Mode::ConfirmStop { rows, retry: true },
                    },
                    _ => {
                        self.edit_input(&key);
                        self.mode = Mode::ConfirmStop { rows, retry };
                    }
                }
                return Action::None;
            }
            Mode::ConfirmOpen { row } => {
                self.message.clear();
                match key {
                    Key::Enter | Key::Char('y' | 'Y') => return Action::Open(row),
                    Key::Escape | Key::Char('n' | 'N') => {
                        self.message = format!("Did not open run #{}.", row.n);
                    }
                    _ => self.mode = Mode::ConfirmOpen { row },
                }
                return Action::None;
            }
            Mode::ConfirmDelete { rows, retry } => {
                self.message.clear();
                match key {
                    Key::Escape => {
                        self.input.clear();
                        self.message = "Deleted nothing.".into();
                    }
                    Key::Enter => match stop_answer(&std::mem::take(&mut self.input)) {
                        Some(true) => {
                            for row in &rows {
                                self.selected.remove(&identity(row));
                            }
                            return Action::Delete(rows);
                        }
                        Some(false) => {
                            self.message = match rows.as_slice() {
                                [row] => format!("Kept run #{}.", row.n),
                                _ => format!("Kept {} runs.", rows.len()),
                            };
                        }
                        None => self.mode = Mode::ConfirmDelete { rows, retry: true },
                    },
                    _ => {
                        self.edit_input(&key);
                        self.mode = Mode::ConfirmDelete { rows, retry };
                    }
                }
                return Action::None;
            }
            Mode::Message { rows, skipped } => {
                self.message.clear();
                match key {
                    Key::Escape => {
                        self.input.clear();
                        self.message = "Sent no message.".into();
                    }
                    Key::Enter => {
                        let text = std::mem::take(&mut self.input).trim().to_owned();
                        if text.is_empty() {
                            self.message = "Type a message, or press Esc.".into();
                            self.mode = Mode::Message { rows, skipped };
                        } else {
                            self.selected.clear();
                            return Action::Message {
                                rows,
                                text,
                                skipped,
                            };
                        }
                    }
                    _ => {
                        self.edit_input(&key);
                        self.mode = Mode::Message { rows, skipped };
                    }
                }
                return Action::None;
            }
            Mode::Export { rows, skipped } => {
                self.message.clear();
                match key {
                    Key::Escape => {
                        self.input.clear();
                        self.message = "Exported nothing.".into();
                    }
                    Key::Enter => return self.submit_export(rows, skipped),
                    _ => {
                        self.edit_input(&key);
                        self.mode = Mode::Export { rows, skipped };
                    }
                }
                return Action::None;
            }
            Mode::NewRequest { repo, common_dir } => {
                self.message.clear();
                match key {
                    Key::Escape => {
                        self.input.clear();
                        self.message = "Started no request.".into();
                    }
                    Key::Enter => {
                        let text = std::mem::take(&mut self.input).trim().to_owned();
                        if text.is_empty() {
                            self.message = "Type the request, or press Esc.".into();
                            self.mode = Mode::NewRequest { repo, common_dir };
                            return Action::None;
                        }
                        let key = self.next_pending;
                        self.next_pending += 1;
                        self.pending.push(Pending {
                            key,
                            repo,
                            common_dir: common_dir.clone(),
                            text: text.clone(),
                            at: self.dashboard.now,
                            session: None,
                        });
                        self.place_pending();
                        return Action::NewRequest {
                            key,
                            common_dir,
                            text,
                        };
                    }
                    _ => {
                        self.edit_input(&key);
                        self.mode = Mode::NewRequest { repo, common_dir };
                    }
                }
                return Action::None;
            }
            Mode::ConfirmOverwrite { row, path, typed } => {
                self.message.clear();
                if matches!(key, Key::Char('y' | 'Y')) {
                    self.export_folder = path.parent().map(Path::to_path_buf);
                    return Action::Export {
                        files: vec![(*row, path)],
                        overwrite: true,
                        skipped: vec![],
                    };
                }
                self.message = "Kept the file. Type another name.".into();
                self.input = typed;
                self.mode = Mode::Export {
                    rows: vec![*row],
                    skipped: vec![],
                };
                return Action::None;
            }
        }
        self.message.clear();
        match key {
            Key::Char('q') => return Action::Quit,
            Key::Down | Key::Char('j') | Key::Up | Key::Char('k') => {
                self.step_current(matches!(key, Key::Down | Key::Char('j')));
            }
            Key::Char(ch) if ch.is_ascii_digit() && self.number.len() < 20 => {
                if self.number.is_empty() {
                    self.numbered_rows = self
                        .visible()
                        .iter()
                        .filter(|row| row.placeholder.is_none())
                        .map(|row| (row.n, identity(row)))
                        .collect();
                }
                self.number.push(ch);
            }
            Key::Backspace => {
                self.number.pop();
                if self.number.is_empty() {
                    self.numbered_rows.clear();
                }
            }
            Key::Right | Key::Left | Key::Char('e') => {
                self.expand_current(match key {
                    Key::Right => Some(true),
                    Key::Left => Some(false),
                    _ => None,
                });
            }
            Key::Char('a') => {
                // Expand the active runs and the cursor's Stalled/Stopped section when any is
                // collapsed, else collapse them all.
                let ids = self.expand_ids();
                if ids.is_empty() {
                    self.message = "No Working, Stalled and failed, or Stopped runs to expand. Press e or Right to expand the current row.".into();
                } else if ids.iter().all(|id| self.expanded.contains(id)) {
                    let visible: Vec<_> = self.visible().into_iter().map(identity).collect();
                    for id in &visible {
                        self.collapse(id);
                    }
                } else {
                    for id in ids.into_iter().rev() {
                        if !self.expanded.contains(&id) {
                            self.expand(id);
                        }
                    }
                }
                self.clear_number();
            }
            Key::Char('A') => {
                self.all = !self.all;
                self.clear_number();
                self.ensure_current();
            }
            Key::Enter | Key::Char('o') => {
                let number = std::mem::take(&mut self.number);
                let numbered_rows = std::mem::take(&mut self.numbered_rows);
                let row = if number.is_empty() {
                    // Enter on a collapsed row expands it.
                    if key == Key::Enter
                        && let Some(id) = self
                            .current()
                            .map(identity)
                            .filter(|id| !self.expanded.contains(id))
                    {
                        self.expand(id);
                        return Action::None;
                    }
                    self.current()
                } else {
                    number
                        .parse::<usize>()
                        .ok()
                        .and_then(|n| {
                            numbered_rows
                                .iter()
                                .find(|(row_number, _)| *row_number == n)
                        })
                        .and_then(|(_, wanted)| {
                            self.visible()
                                .into_iter()
                                .find(|row| identity(row) == *wanted)
                        })
                };
                match row {
                    Some(row) if row.open.is_none() => {
                        self.message =
                            format!("Run #{} has no session that this computer can open.", row.n);
                    }
                    // Ask first, so a double press does not open a session by chance.
                    Some(row) => {
                        self.mode = Mode::ConfirmOpen {
                            row: Box::new(row.clone()),
                        };
                    }
                    None => self.message = "No matching row. Move to a row and press o.".into(),
                }
            }
            Key::Char('s') => {
                self.start_export();
                self.clear_number();
            }
            Key::Char('m') => {
                let (rows, skipped): (Vec<Row>, Vec<String>) = self.targets().into_iter().fold(
                    (vec![], vec![]),
                    |(mut rows, mut skipped), row| {
                        match message_skip(&row) {
                            Some(reason) => skipped.push(reason),
                            None => rows.push(row),
                        }
                        (rows, skipped)
                    },
                );
                if rows.is_empty() {
                    self.message = match skipped.as_slice() {
                        [] => self.no_target("message", 'm'),
                        _ => format!("No message to send: {}.", skipped.join(", ")),
                    };
                } else {
                    self.input.clear();
                    self.mode = Mode::Message { rows, skipped };
                }
                self.clear_number();
            }
            Key::Char('n') => {
                match self.current() {
                    Some(row) => {
                        self.mode = Mode::NewRequest {
                            repo: row.repo.clone(),
                            common_dir: row.common_dir.clone(),
                        };
                        self.input.clear();
                    }
                    None => {
                        self.message =
                            "Move to a run first: the new request runs in its repository.".into();
                    }
                }
                self.clear_number();
            }
            Key::Char('/') => {
                self.mode = Mode::Search;
                self.input = self.query.clone();
                self.clear_number();
            }
            Key::Char(' ') => {
                if let Some(id) = self.current.clone() {
                    if !self.selected.remove(&id) {
                        self.selected.insert(id);
                    }
                    let rows = self.visible();
                    if let Some(index) = rows
                        .iter()
                        .position(|row| Some(identity(row)) == self.current)
                        && let Some(next) = rows.get(index + 1)
                    {
                        self.current = Some(identity(next));
                    }
                }
                self.clear_number();
            }
            Key::Char('x') => {
                let targets = self.targets();
                let stop: Vec<Row> = targets
                    .iter()
                    .filter(|row| can_stop(row))
                    .cloned()
                    .collect();
                if stop.is_empty() {
                    self.message = match targets.as_slice() {
                        [] => self.no_target("stop", 'x'),
                        [row] => match (row.state, row.status) {
                            (State::Starting, _) => format!(
                                "Run #{} is still starting and has no saved state, so there is nothing to stop yet. Wait until it shows another state.",
                                row.n
                            ),
                            (_, RunStatus::Stopped) => {
                                format!("Run #{} is already stopped. Resume it with r.", row.n)
                            }
                            _ => format!(
                                "Run #{} is finished, so there is nothing to stop. Delete it with d.",
                                row.n
                            ),
                        },
                        _ => "No selected run is open, so there is nothing to stop.".into(),
                    };
                } else {
                    self.mode = Mode::ConfirmStop {
                        rows: stop,
                        retry: false,
                    };
                    self.input.clear();
                }
                self.clear_number();
            }
            Key::Char('r') => {
                let targets = self.targets();
                let stopped: Vec<&Row> = targets
                    .iter()
                    .filter(|row| row.status == RunStatus::Stopped)
                    .collect();
                match (stopped.as_slice(), targets.as_slice()) {
                    ([row], _) if row.folder.is_none() => {
                        self.message = format!(
                            "Run #{} has no checkout of its branch on this computer. Check out {} and run adlc-next resume there.",
                            row.n,
                            row.branch.as_deref().unwrap_or("its branch")
                        );
                    }
                    ([row], _) => return Action::Resume(Box::new((*row).clone())),
                    ([], [row]) if row.status == RunStatus::Open => {
                        self.message =
                            format!("Run #{} is open, so there is nothing to resume.", row.n);
                    }
                    ([], [row]) => {
                        self.message =
                            format!("Run #{} is finished, so there is nothing to resume.", row.n);
                    }
                    ([], _) => {
                        self.message =
                            "No selected run is stopped, so there is nothing to resume.".into();
                    }
                    _ => {
                        self.message =
                            "Resume one run at a time: move to it, clear the selection with Esc, and press r.".into();
                    }
                }
                self.clear_number();
            }
            Key::Char('d') => {
                let targets = self.targets();
                let delete: Vec<Row> = targets
                    .iter()
                    .filter(|row| row.placeholder.is_none())
                    .cloned()
                    .collect();
                if delete.is_empty() {
                    self.message = match targets.as_slice() {
                        [] => self.no_target("delete", 'd'),
                        _ => "No saved run to delete. Wait for the request to start first.".into(),
                    };
                } else {
                    self.mode = Mode::ConfirmDelete {
                        rows: delete,
                        retry: false,
                    };
                    self.input.clear();
                }
                self.clear_number();
            }
            Key::Escape => {
                if self.number.is_empty() && !self.selected.is_empty() {
                    self.selected.clear();
                } else if self.number.is_empty() {
                    self.query.clear();
                    self.ensure_current();
                }
                self.clear_number();
            }
            _ => {}
        }
        Action::None
    }

    /// Select the viewport by rows, keeping waiting runs visible when possible.
    pub fn viewport(&self, height: usize) -> Vec<Row> {
        self.viewport_with_reserve(height, 0)
    }

    fn viewport_with_reserve(&self, height: usize, reserve: usize) -> Vec<Row> {
        let rows = self.visible();
        // Seven lines can fit two rows, their title and column header, the
        // hidden-runs line and the controls. draw() accounts for wrapped height.
        let minimum = if height >= 7 { 2 } else { 1 };
        let groups = self
            .dashboard
            .groups
            .iter()
            .filter(|group| rows.iter().any(|row| row.group == group.id))
            .count();
        // Each group takes a blank line, its title and a column header. The controls take a
        // blank line and one key line, or three key lines on a tall screen.
        let controls = if height >= KEY_ROWS_FROM { 4 } else { 2 };
        let budget = height
            .saturating_sub(3 * groups + controls + reserve)
            .max(minimum);
        let waiting = rows
            .iter()
            .take_while(|r| r.state == State::Waiting)
            .count();
        let selected = rows
            .iter()
            .position(|r| Some(identity(r)) == self.current)
            .unwrap_or(0);
        if rows.len() <= budget {
            return rows.into_iter().cloned().collect();
        }
        let pinned = waiting.min(if selected >= waiting {
            budget.saturating_sub(1)
        } else {
            budget
        });
        let wait_start = if selected < waiting {
            selected
                .saturating_add(1)
                .saturating_sub(pinned)
                .min(waiting.saturating_sub(pinned))
        } else {
            0
        };
        let mut result: Vec<Row> = rows[wait_start..wait_start + pinned]
            .iter()
            .map(|r| (*r).clone())
            .collect();
        let remaining = budget - pinned;
        if remaining > 0 && waiting < rows.len() {
            let start = if selected >= waiting {
                selected
                    .saturating_add(1)
                    .saturating_sub(remaining)
                    .max(waiting)
            } else {
                waiting
            };
            result.extend(
                rows[start..(start + remaining).min(rows.len())]
                    .iter()
                    .map(|r| (*r).clone()),
            );
        }
        result
    }

    pub fn draw(&mut self, cols: usize, height: usize, style: render::Style) -> String {
        self.draw_inner(cols, height, style, true)
    }

    fn draw_inner(
        &mut self,
        cols: usize,
        height: usize,
        style: render::Style,
        try_heading: bool,
    ) -> String {
        let visible_count = self.visible().len();
        let chat_rows: BTreeSet<Id> = self.chat_rows().iter().map(identity).collect();
        let without_heading = self.viewport(height);
        let try_heading = try_heading && cols >= 4 && height >= 7;
        let rows = if try_heading {
            // The viewport already reserves a blank line before its first group.
            let rows = self.viewport_with_reserve(height, 1);
            if rows
                .iter()
                .filter(|row| row.state == State::Waiting)
                .count()
                < without_heading
                    .iter()
                    .filter(|row| row.state == State::Waiting)
                    .count()
            {
                without_heading
            } else {
                rows
            }
        } else {
            without_heading
        };
        let groups = self
            .dashboard
            .groups
            .iter()
            .map(|g| Group {
                id: g.id,
                count: if rows.iter().any(|r| r.group == g.id) {
                    self.visible().iter().filter(|r| r.group == g.id).count()
                } else {
                    0
                },
            })
            .collect();
        let ellipsis = if style.emoji { '…' } else { '~' };
        // A reason from the last key comes before the question that stays open.
        let reason = if self.message.is_empty() {
            String::new()
        } else {
            format!("{} ", self.message)
        };
        let prompt = match &self.mode {
            Mode::Search => format!("Search: {}", self.input),
            Mode::ConfirmOpen { row } => {
                let head = format!("Open #{} ", row.n);
                let target = width::clean(&format!(
                    "in {} on {}",
                    row.repo,
                    row.branch.as_deref().unwrap_or("(detached)")
                ));
                let tail = "? [Y/n]";
                let room =
                    cols.saturating_sub(width::display_width(&head) + width::display_width(tail));
                format!("{head}{}{tail}", width::cut_middle(&target, room))
            }
            Mode::ConfirmStop { rows, retry } => {
                // Shorten the runs' names, never the typed answer.
                let again = if *retry {
                    "Type y or n, then press Enter. "
                } else {
                    ""
                };
                let (head, target) = match rows.as_slice() {
                    [row] => (
                        format!("{again}Stop #{} ", row.n),
                        format!(
                            "in {} on {}",
                            row.repo,
                            row.branch.as_deref().unwrap_or("(detached)")
                        ),
                    ),
                    _ => (
                        format!("{again}Stop {} selected runs ", rows.len()),
                        format!("({})", numbers(rows)),
                    ),
                };
                let tail = format!("? y/n: {}", width::clean(&self.input));
                let target = width::clean(&target);
                let room =
                    cols.saturating_sub(width::display_width(&head) + width::display_width(&tail));
                format!("{head}{}{tail}", width::cut_middle(&target, room))
            }
            Mode::ConfirmDelete { rows, retry } => {
                let again = if *retry {
                    "Type y or n, then press Enter. "
                } else {
                    ""
                };
                let (head, target) = match rows.as_slice() {
                    [row] => (
                        format!("{again}Delete #{} ", row.n),
                        format!(
                            "in {} on {}; removes its worktree, branch and run folder",
                            row.repo,
                            row.branch.as_deref().unwrap_or("(detached)")
                        ),
                    ),
                    _ => (
                        format!("{again}Delete {} selected runs ", rows.len()),
                        format!(
                            "({}); removes their worktrees, branches and run folders",
                            numbers(rows)
                        ),
                    ),
                };
                let tail = format!("? y/n: {}", width::clean(&self.input));
                let target = width::clean(&target);
                let room =
                    cols.saturating_sub(width::display_width(&head) + width::display_width(&tail));
                format!("{head}{}{tail}", width::cut_middle(&target, room))
            }
            Mode::Message { rows, .. } => {
                let mark = if style.emoji { "💬 " } else { "" };
                let head = match rows.as_slice() {
                    [row] => format!("{reason}{mark}Message run #{}: ", row.n),
                    _ => format!(
                        "{reason}{mark}Message {} runs ({}): ",
                        rows.len(),
                        numbers(rows)
                    ),
                };
                format!("{head}{}", width::clean(&self.input))
            }
            Mode::Export { rows, .. } => {
                let mark = if style.emoji { "📤 " } else { "" };
                let head = match rows.as_slice() {
                    [row] => format!("{reason}{mark}Export run #{} to: ", row.n),
                    _ => format!("{reason}{mark}Export {} runs to folder: ", rows.len()),
                };
                format!("{head}{}", width::clean(&self.input))
            }
            Mode::NewRequest { repo, .. } => {
                let mark = if style.emoji { "🆕 " } else { "" };
                format!(
                    "{reason}{mark}New request in {}: {REQUEST_COMMAND}{}",
                    width::clean(repo),
                    width::clean(&self.input)
                )
            }
            Mode::ConfirmOverwrite { path, .. } => format!(
                "File exists. Overwrite {}? [y/N]",
                width::clean(&export::shown_path(path, self.home.as_deref()))
            ),
            Mode::Normal if !self.number.is_empty() => format!("Open row: {}", self.number),
            Mode::Normal if !self.message.is_empty() => self.message.clone(),
            Mode::Normal if !self.dashboard.warnings.is_empty() => {
                let warning = &self.dashboard.warnings[0];
                if warning.code == super::HEAVY_LOAD_CODE {
                    let mark = if style.emoji { "⚠️" } else { "Warning:" };
                    format!("{mark} {}", warning.message)
                } else {
                    format!("Warning: {} {}", warning.message, warning.next)
                }
            }
            Mode::Normal if !self.query.is_empty() => format!("Filter: \"{}\"", self.query),
            Mode::Normal => String::new(),
        };
        let asking = self.is_asking();
        // The key lines: the count, then the View keys, then the ADLC keys. A short screen
        // puts them on one line.
        let key_lines = if height >= KEY_ROWS_FROM { 3 } else { 1 };
        // A blank line always comes before the keys. A shown prompt gets a blank
        // line above it too, when the screen has room.
        let spaced = !prompt.is_empty() && height >= 5 + key_lines - 1;
        let controls = if spaced {
            3 + key_lines
        } else if height >= 2 + key_lines {
            1 + key_lines
        } else if height >= 3 {
            2
        } else if asking {
            height.min(1)
        } else {
            height.saturating_sub(1)
        };
        // Three key lines need a blank line above them.
        let key_lines = if controls > 3 { key_lines } else { 1 };
        // An expanded row keeps its line, group title and column header on screen.
        let extra = render::Extra {
            expanded: &self.expanded,
            marked: &self.selected,
            titles: &self.titles,
            max_lines: height.saturating_sub(controls + 3).max(1),
            chats: &self.chats,
            chat_open: &self.chat_open,
            chat_rows: &chat_rows,
            now: self.dashboard.now,
            spinner: self.spinner,
        };
        let old_rows = std::mem::replace(&mut self.dashboard.runs, rows);
        let old_groups = std::mem::replace(&mut self.dashboard.groups, groups);
        let warnings = std::mem::take(&mut self.dashboard.warnings);
        let selected = self
            .current
            .as_ref()
            .map(|(path, run)| (path.as_path(), run.as_str()));
        let table = render::table_selected(&self.dashboard, cols, style, selected, None, &extra);
        let candidate_rows = std::mem::replace(&mut self.dashboard.runs, old_rows);
        let candidate_groups = std::mem::replace(&mut self.dashboard.groups, old_groups);
        self.dashboard.warnings = warnings;

        #[derive(Clone)]
        struct Line {
            text: String,
            row: Option<usize>,
            /// Which line of its row this is; further lines hold an expanded row's content.
            part: usize,
        }
        let mut row_offsets = table.rows.iter().enumerate().peekable();
        let mut offset = 0;
        let mut current: Option<(usize, usize)> = None;
        let mut lines: Vec<Line> = table
            .text
            .split_inclusive('\n')
            .map(|segment| {
                let (row, part) = if row_offsets
                    .peek()
                    .is_some_and(|(_, row)| row.offset == offset)
                {
                    let index = row_offsets.next().map(|(index, _)| index);
                    current = index.map(|index| (index, 0));
                    (index, 0)
                } else if let Some((index, part)) =
                    current.filter(|(index, part)| part + 1 < table.rows[*index].lines)
                {
                    current = Some((index, part + 1));
                    (Some(index), part + 1)
                } else {
                    current = None;
                    (None, 0)
                };
                offset += segment.len();
                let text = segment
                    .strip_suffix('\n')
                    .map(|line| line.strip_suffix('\r').unwrap_or(line))
                    .unwrap_or(segment);
                Line {
                    text: text.into(),
                    row,
                    part,
                }
            })
            .collect();
        // The table's own footer is replaced with the live controls. Account for
        // group headings and wrapped rows, not just the number of runs.
        lines.pop();
        // The live table starts with the first group's title and column header,
        // and every group repeats that same header line.
        let header = lines.get(1).map(|line| line.text.clone());
        let is_header = |line: &Line| Some(&line.text) == header.as_ref();
        let budget = height.saturating_sub(controls);
        let selected_line = lines.iter().position(|line| {
            line.part == 0 && line.row.is_some_and(|row| table.rows[row].selected)
        });
        let heading = try_heading
            && selected_line.is_none_or(|index| {
                let waiting = |line: &Line| line.row.is_some_and(|row| table.rows[row].waiting);
                let first = lines.iter().position(waiting).unwrap_or(index).min(index);
                let last = lines.iter().rposition(waiting).unwrap_or(index).max(index);
                let start = (1..first)
                    .rev()
                    .find(|&line| is_header(&lines[line]))
                    .map_or(first, |header| header - 1);
                lines[start..=last]
                    .iter()
                    .map(|line| line_height(&line.text, cols))
                    .sum::<usize>()
                    <= budget.saturating_sub(2)
            });
        if try_heading && !heading {
            return self.draw_inner(cols, height, style, false);
        }
        let budget = budget.saturating_sub(if heading { 2 } else { 0 });
        if let Some(index) = selected_line {
            // Keep the selected row's expanded content with its first line.
            let end = index + table.rows[lines[index].row.expect("selected row")].lines - 1;
            let row_height: usize = lines[index..=end]
                .iter()
                .map(|line| line_height(&line.text, cols))
                .sum();
            if row_height > budget {
                lines.clear();
            } else {
                let mut start = index;
                let mut used = row_height;
                while start > 0 && used + line_height(&lines[start - 1].text, cols) <= budget {
                    start -= 1;
                    used += line_height(&lines[start].text, cols);
                }
                // Never start inside a row: drop the rest of a cut wrapped row.
                while start < index && lines[start].part > 0 {
                    start += 1;
                }
                // When the cut hides the selected row's group title, show the
                // title and its column header above the first visible row.
                let group_header = (1..=index).rev().find(|&i| is_header(&lines[i]));
                match group_header {
                    Some(at) if start >= at => {
                        let sticky = line_height(&lines[at - 1].text, cols)
                            + line_height(&lines[at].text, cols);
                        let mut from = start.max(at + 1);
                        let mut used: usize = lines[from..=end]
                            .iter()
                            .map(|line| line_height(&line.text, cols))
                            .sum();
                        while from < index && (used + sticky > budget || lines[from].part > 0) {
                            used -= line_height(&lines[from].text, cols);
                            from += 1;
                        }
                        if used + sticky <= budget {
                            let mut kept = vec![lines[at - 1].clone(), lines[at].clone()];
                            kept.extend(lines.drain(from..));
                            lines = kept;
                        } else {
                            lines.drain(..start);
                        }
                    }
                    _ => {
                        lines.drain(..start);
                    }
                }
            }
        } else if self.current().is_some() {
            lines.clear();
        }
        if lines.is_empty()
            && budget > 0
            && let Some(row) = self.current()
        {
            // A row wider than the whole viewport cannot be shown in full. Do
            // not present a clipped branch as a usable branch name.
            let summary = format!("#{} row too wide; use --once", row.n);
            let mark = if style.emoji { '…' } else { '~' };
            let expanded = self.is_expanded(row);
            let caret = match (expanded, style.emoji) {
                (false, true) => '▸',
                (true, true) => '▾',
                (false, false) => '>',
                (true, false) => 'v',
            };
            let number = row.n.to_string();
            let text = if cols == 0 {
                String::new()
            } else if cols < number.len() + 4 {
                format!(
                    "\x1b[7m{caret}\x1b[27m{}",
                    width::cut_end_with(&number, cols - 1, mark)
                )
            } else {
                format!(
                    "\x1b[7m{caret}\x1b[27m {}",
                    width::cut_end_with(&width::clean(&summary), cols - 2, mark)
                )
            };
            lines.push(Line {
                text,
                row: None,
                part: 0,
            });
        }
        let mut used = 0;
        let fitting = lines
            .iter()
            .take_while(|line| {
                used += line_height(&line.text, cols);
                used <= budget
            })
            .count();
        if fitting < lines.len() {
            // Never end on a group title or column header without a row below it.
            let next_is_header = is_header(&lines[fitting]);
            lines.truncate(fitting);
            // Never end inside a row: drop a wrapped row that lost its last lines.
            if lines.last().is_some_and(|line| {
                line.row
                    .is_some_and(|row| line.part + 1 < table.rows[row].lines)
            }) {
                while lines.last().is_some_and(|line| line.part > 0) {
                    lines.pop();
                }
                lines.pop();
            }
            if lines.last().is_some_and(is_header) {
                lines.pop();
                lines.pop();
            } else if next_is_header {
                lines.pop();
            }
            while lines.last().is_some_and(|line| line.text.is_empty()) {
                lines.pop();
            }
        }
        if heading && lines.first().is_some_and(|line| line.row.is_some()) {
            return self.draw_inner(cols, height, style, false);
        }
        // Keep the candidate layout, but align percentages only to retained rows.
        // Row indices are stable across the two renders, even when groups scroll.
        let candidate_digits = table.digits;
        let visible_digits = lines
            .iter()
            .filter_map(|line| line.row.and_then(|index| table.rows[index].digits))
            .max()
            .unwrap_or(1);
        if visible_digits != candidate_digits {
            let old_rows = std::mem::replace(&mut self.dashboard.runs, candidate_rows);
            let old_groups = std::mem::replace(&mut self.dashboard.groups, candidate_groups);
            let warnings = std::mem::take(&mut self.dashboard.warnings);
            let selected = self
                .current
                .as_ref()
                .map(|(path, run)| (path.as_path(), run.as_str()));
            let extra = render::Extra {
                expanded: &self.expanded,
                marked: &self.selected,
                titles: &self.titles,
                max_lines: height.saturating_sub(controls + 3).max(1),
                chats: &self.chats,
                chat_open: &self.chat_open,
                chat_rows: &chat_rows,
                now: self.dashboard.now,
                spinner: self.spinner,
            };
            let adjusted = render::table_selected(
                &self.dashboard,
                cols,
                style,
                selected,
                Some(visible_digits),
                &extra,
            );
            self.dashboard.runs = old_rows;
            self.dashboard.groups = old_groups;
            self.dashboard.warnings = warnings;
            for line in &mut lines {
                if let Some(index) = line.row
                    && let Some(text) = adjusted.text[adjusted.rows[index].offset..]
                        .split('\n')
                        .nth(line.part)
                {
                    line.text = text.to_owned();
                }
            }
        }
        let mut lines: Vec<String> = lines.into_iter().map(|line| line.text).collect();
        if heading {
            lines.insert(0, String::new());
            // The compass needs two cells and a space; a narrower screen keeps the plain title.
            let title = if style.emoji && cols >= 7 {
                "🧭 ADLC"
            } else {
                "ADLC"
            };
            lines.insert(
                0,
                if style.bold {
                    format!("\x1b[1m{title}\x1b[0m")
                } else {
                    title.into()
                },
            );
        }
        if spaced {
            lines.push(String::new());
        }
        if controls > key_lines {
            let line = width::cut_end_with(&width::clean(&prompt), cols, ellipsis);
            lines.push(place_warning_mark(
                self.dim_command(line, style),
                cols,
                style,
            ));
        }
        if spaced {
            lines.push(String::new());
        }
        if controls == 1 && asking {
            let line = width::cut_end_with(&width::clean(&prompt), cols, ellipsis);
            lines.push(self.dim_command(line, style));
        } else if controls > 0 {
            let count = self.count_text(visible_count, style);
            let (view, adlc) = self.key_items();
            if key_lines == 3 {
                lines.push(width::cut_end_with(&width::clean(&count), cols, ellipsis));
                lines.extend(key_rows(
                    &[
                        (Some("View"), view.as_slice()),
                        (Some("ADLC"), adlc.as_slice()),
                    ],
                    cols,
                    style,
                ));
            } else {
                // One line: the count, the View keys, then the ADLC keys that apply.
                let mut items = view;
                items.extend(adlc.into_iter().filter(|item| item.on));
                let row = key_row(
                    None,
                    &items,
                    cols.saturating_sub(width::display_width(&count) + 3),
                    style,
                );
                lines.push(if row.is_empty() {
                    width::cut_end_with(&count, cols, ellipsis)
                } else {
                    format!("{count} | {row}")
                });
            }
        }
        lines.join("\r\n")
    }
}

/// The row of a request that ADLC has not saved yet.
fn pending_row(pending: &Pending, now: u64) -> Row {
    let failed = now.saturating_sub(pending.at) >= REQUEST_WAIT;
    let (open_id, folder) = pending.session.clone().unzip();
    let placeholder = match (&pending.session, failed) {
        (_, true) => "no run started; o opens the session",
        (None, false) => "sending…",
        (Some(_), false) => "waiting for ADLC…",
    };
    Row {
        eval: false,
        n: 0,
        group: if failed { "stalled-failed" } else { "active" },
        state: if failed {
            State::Failed
        } else {
            State::Starting
        },
        repo: pending.repo.clone(),
        common_dir: pending.common_dir.clone(),
        run: format!("request-{}", pending.key),
        branch: None,
        request: pending.text.clone(),
        status: RunStatus::Open,
        waiting_for: crate::state::WaitingFor::Agent,
        steps: vec![],
        step: None,
        progress: super::Progress { done: 0, total: 0 },
        times: super::Times {
            started: pending.at,
            last_event: pending.at,
            step_since: 0,
            step_owner_wait: 0,
            waiting_since: None,
            finished: None,
            stopped: None,
        },
        questions: vec![],
        away_answers: vec![],
        plan_review: None,
        running_check: None,
        mutant_leftover: None,
        handover: None,
        harness: Some("opencode"),
        session: super::Session {
            open: open_id.clone().unwrap_or_default(),
            holder: open_id.clone().unwrap_or_default(),
            ..super::Session::default()
        },
        open: open_id.zip(folder.clone()).map(|(id, cwd)| super::Open {
            command: vec!["opencode".into(), "--session".into(), id],
            cwd,
        }),
        folder,
        branch_url: None,
        pull_request: None,
        base: None,
        head_sha: None,
        run_part: None,
        placeholder: Some(placeholder.into()),
        health: super::Health::Ok,
    }
}

/// The least screen height that shows the count, the View keys and the ADLC keys on lines
/// of their own. A shorter screen puts them on one line.
pub const KEY_ROWS_FROM: usize = 12;

/// One key of the key lines.
#[derive(Debug, Clone)]
pub struct KeyItem {
    pub emoji: &'static str,
    pub key: &'static str,
    pub name: String,
    /// Whether the key acts on the current or selected runs. A key that does not is dimmed.
    pub on: bool,
}

fn key_item(emoji: &'static str, key: &'static str, name: &str, on: bool) -> KeyItem {
    KeyItem {
        emoji,
        key,
        name: name.into(),
        on,
    }
}

/// The mark of a warning line followed by an absolute move to the text, on a capable terminal.
/// Terminals differ in how wide they draw `⚠️`, so a space alone can leave the text against it.
fn place_warning_mark(line: String, cols: usize, style: render::Style) -> String {
    const MARK: &str = "⚠️ ";
    match line.strip_prefix(MARK) {
        Some(rest) if style.cursor_moves && cols > 3 => format!("⚠️\x1b[4G{rest}"),
        _ => line,
    }
}

/// One key line: an optional label, then the keys, separated by ` | `. A key that does not
/// apply is dimmed and keeps its place, or is left out where the terminal shows no dim text.
/// A line too wide for `cols` drops the key names, then is cut at the end.
pub fn key_row(
    label: Option<&str>,
    items: &[KeyItem],
    cols: usize,
    style: render::Style,
) -> String {
    key_rows(&[(label, items)], cols, style)
        .pop()
        .unwrap_or_default()
}

/// Key lines built together. A column takes the width of its widest key in any line, so each
/// key of a later line sits under the key above it. All lines drop the key names together on
/// a narrow screen.
fn key_rows(rows: &[(Option<&str>, &[KeyItem])], cols: usize, style: render::Style) -> Vec<String> {
    let dim = style.bold || style.color;
    let shown: Vec<Vec<&KeyItem>> = rows
        .iter()
        .map(|(_, items)| items.iter().filter(|item| item.on || dim).collect())
        .collect();
    let item_text = |item: &KeyItem, names: bool| {
        let mut text = String::new();
        if style.emoji {
            text.push_str(item.emoji);
            text.push(' ');
        }
        text.push_str(item.key);
        if names {
            text.push(' ');
            text.push_str(&item.name);
        }
        text
    };
    let label_plain = |label: Option<&str>| {
        label
            .map(|label| format!("{label:<4}  "))
            .unwrap_or_default()
    };
    let plain_row = |index: usize, names: bool| {
        format!(
            "{}{}",
            label_plain(rows[index].0),
            shown[index]
                .iter()
                .map(|item| width::clean(&item_text(item, names)))
                .collect::<Vec<_>>()
                .join(" | ")
        )
    };
    let names = (0..rows.len()).all(|i| width::display_width(&plain_row(i, true)) <= cols);
    let ellipsis = if style.emoji { '…' } else { '~' };
    if !names && (0..rows.len()).any(|i| width::display_width(&plain_row(i, false)) > cols) {
        return (0..rows.len())
            .map(|i| width::cut_end_with(&plain_row(i, false), cols, ellipsis))
            .collect();
    }
    let column_count = shown.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0; column_count];
    for items in &shown {
        for (column, item) in items.iter().enumerate() {
            widths[column] =
                widths[column].max(width::display_width(&width::clean(&item_text(item, names))));
        }
    }
    rows.iter()
        .enumerate()
        .map(|(index, (raw_label, _))| {
            let label_text = label_plain(*raw_label);
            let label = raw_label
                .map(|label| {
                    format!(
                        "{}{}",
                        style.strong(label),
                        " ".repeat(6 - label.len().min(4))
                    )
                })
                .unwrap_or_default();
            // Terminals differ in how wide they draw some emoji, such as `☑️`. So on a capable
            // terminal an absolute move places the text after each emoji. `at` is the column of
            // the next key.
            let mut at = width::display_width(&label_text) + 1;
            let keys = shown[index]
                .iter()
                .enumerate()
                .map(|(column, item)| {
                    let plain = width::clean(&item_text(item, names));
                    let width = widths[column];
                    let item_width = width::display_width(&plain);
                    let text = match plain.strip_prefix(&format!("{} ", item.emoji)) {
                        Some(rest) if style.emoji && style.cursor_moves && at + 3 <= cols => {
                            format!("{}\x1b[{}G{rest}", item.emoji, at + 3)
                        }
                        _ => plain,
                    };
                    let padding = if column + 1 < shown[index].len() {
                        " ".repeat(width.saturating_sub(item_width))
                    } else {
                        String::new()
                    };
                    at += width + " | ".len();
                    if item.on {
                        format!("{text}{padding}")
                    } else {
                        format!("\x1b[2m{text}\x1b[0m{padding}")
                    }
                })
                .collect::<Vec<_>>()
                .join(" | ");
            format!("{label}{keys}")
        })
        .collect()
}

impl View {
    /// The keys of the View line and of the ADLC line, in order.
    pub fn key_items(&self) -> (Vec<KeyItem>, Vec<KeyItem>) {
        let current = self.current();
        let targets = self.targets();
        let counted = |name: &str, count: usize| {
            if self.selected.is_empty() {
                name.to_owned()
            } else {
                format!("{name} {count}")
            }
        };
        let expandable = self.expand_ids();
        let all_expanded =
            !expandable.is_empty() && expandable.iter().all(|id| self.expanded.contains(id));
        let exportable = targets.iter().filter(|row| export::exportable(row)).count();
        let view = vec![
            key_item(
                "📂",
                "o",
                "open",
                current.is_some_and(|row| row.open.is_some()),
            ),
            key_item("📤", "s", &counted("export", exportable), exportable > 0),
            key_item("🔎", "/", "find", true),
            key_item("☑️", "space", "select", current.is_some()),
            if all_expanded {
                key_item("📕", "a", "collapse", true)
            } else {
                key_item("📖", "a", "expand", !expandable.is_empty())
            },
            key_item("👋", "q", "quit", true),
        ];
        let message = targets
            .iter()
            .filter(|row| message_skip(row).is_none())
            .count();
        let stop = targets.iter().filter(|row| can_stop(row)).count();
        let resume = targets
            .iter()
            .filter(|row| row.status == RunStatus::Stopped)
            .count();
        let delete = targets
            .iter()
            .filter(|row| row.placeholder.is_none())
            .count();
        let adlc = vec![
            key_item("💬", "m", &counted("message", message), message > 0),
            key_item("⏹️", "x", &counted("stop", stop), stop > 0),
            key_item("▶️", "r", &counted("resume", resume), resume == 1),
            key_item("🗑️", "d", &counted("delete", delete), delete > 0),
            key_item("🆕", "n", "new", current.is_some()),
        ];
        (view, adlc)
    }

    /// `line` with the new request's command prefix dimmed: the owner does not type it.
    fn dim_command(&self, line: String, style: render::Style) -> String {
        if !matches!(self.mode, Mode::NewRequest { .. }) || !(style.bold || style.color) {
            return line;
        }
        let marker = format!(": {REQUEST_COMMAND}");
        match line.find(&marker) {
            Some(at) => {
                let start = at + 2;
                let end = start + REQUEST_COMMAND.len();
                format!(
                    "{}\x1b[2m{}\x1b[0m{}",
                    &line[..start],
                    &line[start..end],
                    &line[end..]
                )
            }
            None => line,
        }
    }

    /// The count line: the shown runs, the selected runs and the hidden older runs toggle.
    fn count_text(&self, visible_count: usize, style: render::Style) -> String {
        let mut text = if self.filtered() {
            format!("{visible_count} of {} runs", self.dashboard.runs.len())
        } else {
            format!("{visible_count} runs")
        };
        if !self.selected.is_empty() {
            text.push_str(&format!(", {} selected", self.selected.len()));
        }
        let separator = if style.emoji { '·' } else { '|' };
        if self.all {
            text.push_str(&format!(" {separator} A hides older runs"));
        }
        if self.filtered() || !self.selected.is_empty() {
            text.push_str(&format!(" {separator} Esc clears"));
        }
        text
    }
}

// Count wrapped terminal rows, including the renderer's absolute column moves.
pub(super) fn line_height(line: &str, cols: usize) -> usize {
    let mut column = 0usize;
    let mut max_column = 0usize;
    let mut text = String::new();
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            text.push(ch);
            continue;
        }
        column += width::display_width(&text);
        max_column = max_column.max(column);
        text.clear();
        let introducer = chars.next();
        if introducer == Some(']') {
            // An OSC sequence, such as a hyperlink, ends with BEL or ESC \.
            while let Some(c) = chars.next() {
                if c == '\x07' || (c == '\x1b' && chars.next() == Some('\\')) {
                    break;
                }
            }
            continue;
        }
        if introducer == Some('[') {
            let mut parameter = String::new();
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    if c == 'G' {
                        column = parameter.parse::<usize>().unwrap_or(1).saturating_sub(1);
                    }
                    break;
                }
                parameter.push(c);
            }
        }
    }
    max_column = max_column.max(column + width::display_width(&text));
    max_column.max(1).div_ceil(cols.max(1))
}
