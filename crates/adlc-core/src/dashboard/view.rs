//! Live dashboard state. Input and refresh are independent of terminal I/O.
use super::{Dashboard, Group, Row, State, keys::Key, order, render, width};
use crate::state::RunStatus;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

#[derive(Debug)]
pub enum Action {
    None,
    Quit,
    Open(Box<Row>),
    /// Stop these runs, in order. The owner confirmed them in one answer.
    Stop(Vec<Row>),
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
}

/// A typed answer to the stop question, in any case. Anything else asks again.
fn stop_answer(text: &str) -> Option<bool> {
    match text.trim().to_lowercase().as_str() {
        "y" | "yes" => Some(true),
        "n" | "no" => Some(false),
        _ => None,
    }
}

pub struct View {
    pub dashboard: Dashboard,
    pub all: bool,
    waiting_only: bool,
    query: String,
    input: String,
    number: String,
    numbered_rows: Vec<(usize, (PathBuf, String))>,
    selected: Option<(PathBuf, String)>,
    /// Rows that show their full request and folder below their line.
    expanded: BTreeSet<(PathBuf, String)>,
    /// Rows the owner marked for one action on many runs.
    marked: BTreeSet<(PathBuf, String)>,
    /// OpenCode session names by session id, for the Session column.
    titles: BTreeMap<String, String>,
    mode: Mode,
    pub message: String,
}

fn identity(row: &Row) -> (PathBuf, String) {
    (row.common_dir.clone(), row.run.clone())
}

impl View {
    pub fn new(dashboard: Dashboard, all: bool) -> Self {
        let selected = dashboard.runs.first().map(identity);
        Self {
            dashboard,
            all,
            waiting_only: false,
            query: String::new(),
            input: String::new(),
            number: String::new(),
            numbered_rows: Vec::new(),
            selected,
            expanded: BTreeSet::new(),
            marked: BTreeSet::new(),
            titles: BTreeMap::new(),
            mode: Mode::Normal,
            message: String::new(),
        }
    }

    /// Replace the known session names, keyed by `session.open`.
    pub fn set_titles(&mut self, titles: BTreeMap<String, String>) {
        self.titles = titles;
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

    pub fn is_marked(&self, row: &Row) -> bool {
        self.marked.contains(&identity(row))
    }

    /// The runs that `x` asks about: the visible marked runs, or else the selected run.
    fn stop_targets(&self) -> Result<Vec<Row>, String> {
        if self.marked.is_empty() {
            let Some(row) = self.selected() else {
                return Ok(vec![]);
            };
            return if row.state == State::Starting {
                Err(format!(
                    "Run #{} is still starting and has no saved state, so there is nothing to stop yet. Wait until it shows another state.",
                    row.n
                ))
            } else if row.status == RunStatus::Open {
                Ok(vec![row.clone()])
            } else {
                Err(format!(
                    "Run #{} is not open, so there is nothing to stop.",
                    row.n
                ))
            };
        }
        let rows: Vec<Row> = self
            .visible()
            .into_iter()
            .filter(|row| {
                self.is_marked(row) && row.status == RunStatus::Open && row.state != State::Starting
            })
            .cloned()
            .collect();
        if rows.is_empty() {
            Err("No visible marked run is open, so there is nothing to stop. Clear the filter or mark an open run.".into())
        } else {
            Ok(rows)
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
        let present: BTreeSet<_> = self.dashboard.runs.iter().map(identity).collect();
        self.expanded.retain(|id| present.contains(id));
        self.marked.retain(|id| present.contains(id));
        self.ensure_selection();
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
                    "The marked runs are no longer open, so nothing was stopped.".into()
                };
            }
        }
    }

    pub fn visible(&self) -> Vec<&Row> {
        let query = self.query.to_lowercase();
        self.dashboard
            .runs
            .iter()
            .filter(|row| {
                (!self.waiting_only || row.state == State::Waiting)
                    && (query.is_empty()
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
                            .is_some_and(|title| title.to_lowercase().contains(&query)))
            })
            .collect()
    }

    fn ensure_selection(&mut self) {
        let rows = self.visible();
        if !rows.iter().any(|row| Some(identity(row)) == self.selected) {
            self.selected = rows.first().map(|row| identity(row));
        }
    }

    pub fn selected(&self) -> Option<&Row> {
        self.visible()
            .into_iter()
            .find(|row| Some(identity(row)) == self.selected)
    }

    fn clear_number(&mut self) {
        self.number.clear();
        self.numbered_rows.clear();
    }

    fn filtered(&self) -> bool {
        self.waiting_only || !self.query.is_empty()
    }

    /// Move the selection one visible row down or up.
    fn step_selection(&mut self, down: bool) {
        let rows = self.visible();
        if !rows.is_empty() {
            let index = rows
                .iter()
                .position(|row| Some(identity(row)) == self.selected)
                .unwrap_or(0);
            let next = if down {
                (index + 1).min(rows.len() - 1)
            } else {
                index.saturating_sub(1)
            };
            self.selected = Some(identity(rows[next]));
        }
        self.clear_number();
    }

    /// Expand or collapse the selected row. `None` toggles it.
    fn expand_selected(&mut self, expand: Option<bool>) {
        if let Some(id) = self.selected.clone() {
            if expand.unwrap_or_else(|| !self.expanded.contains(&id)) {
                self.expanded.insert(id);
            } else {
                self.expanded.remove(&id);
            }
        }
        self.clear_number();
    }

    fn edit_input(&mut self, key: &Key) {
        match key {
            Key::Backspace => {
                self.input.pop();
            }
            Key::Char(ch) if !ch.is_control() && self.input.len() < 1024 => {
                self.input.push(*ch);
            }
            _ => {}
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
                        self.waiting_only = false;
                    }
                    Key::Enter => self.input.clear(),
                    // The arrow keys move and expand while the owner types. Letter keys stay text.
                    Key::Up | Key::Down => {
                        self.step_selection(key == Key::Down);
                        self.mode = Mode::Search;
                    }
                    Key::Left | Key::Right => {
                        self.expand_selected(Some(key == Key::Right));
                        self.mode = Mode::Search;
                    }
                    _ => {
                        self.edit_input(&key);
                        self.query = self.input.clone();
                        self.mode = Mode::Search;
                    }
                }
                self.ensure_selection();
                return Action::None;
            }
            Mode::ConfirmStop { rows, retry } => {
                self.message.clear();
                match key {
                    Key::Escape => self.input.clear(),
                    Key::Enter => match stop_answer(&std::mem::take(&mut self.input)) {
                        Some(true) => {
                            self.marked.clear();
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
        }
        self.message.clear();
        match key {
            Key::Char('q') => return Action::Quit,
            Key::Down | Key::Char('j') | Key::Up | Key::Char('k') => {
                self.step_selection(matches!(key, Key::Down | Key::Char('j')));
            }
            Key::Char(ch) if ch.is_ascii_digit() && self.number.len() < 20 => {
                if self.number.is_empty() {
                    self.numbered_rows = self
                        .visible()
                        .iter()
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
                self.expand_selected(match key {
                    Key::Right => Some(true),
                    Key::Left => Some(false),
                    _ => None,
                });
            }
            Key::Char('E') => {
                // Expand every visible row when any is collapsed, else collapse them all.
                let ids: Vec<_> = self.visible().into_iter().map(identity).collect();
                if ids.iter().all(|id| self.expanded.contains(id)) {
                    for id in &ids {
                        self.expanded.remove(id);
                    }
                } else {
                    self.expanded.extend(ids);
                }
                self.clear_number();
            }
            Key::Enter | Key::Char('o') => {
                let number = std::mem::take(&mut self.number);
                let numbered_rows = std::mem::take(&mut self.numbered_rows);
                let row = if number.is_empty() {
                    // Enter on a collapsed row expands it; `o` always opens.
                    if key == Key::Enter
                        && let Some(id) = self
                            .selected()
                            .map(identity)
                            .filter(|id| !self.expanded.contains(id))
                    {
                        self.expanded.insert(id);
                        return Action::None;
                    }
                    self.selected()
                } else {
                    number
                        .parse::<usize>()
                        .ok()
                        .and_then(|n| {
                            numbered_rows
                                .iter()
                                .find(|(row_number, _)| *row_number == n)
                        })
                        .and_then(|(_, selected)| {
                            self.visible()
                                .into_iter()
                                .find(|row| identity(row) == *selected)
                        })
                };
                if let Some(row) = row {
                    return Action::Open(Box::new(row.clone()));
                }
                self.message = "No matching row. Select a row and press o.".into();
            }
            Key::Char('w') => {
                self.waiting_only = !self.waiting_only;
                self.clear_number();
                self.ensure_selection();
            }
            Key::Char('a') => {
                self.all = true;
                self.waiting_only = false;
                self.query.clear();
                self.clear_number();
                self.ensure_selection();
            }
            Key::Char('/') => {
                self.mode = Mode::Search;
                self.input = self.query.clone();
                self.clear_number();
            }
            Key::Char(' ') => {
                if let Some(id) = self.selected.clone() {
                    if !self.marked.remove(&id) {
                        self.marked.insert(id);
                    }
                    let rows = self.visible();
                    if let Some(index) = rows
                        .iter()
                        .position(|row| Some(identity(row)) == self.selected)
                        && let Some(next) = rows.get(index + 1)
                    {
                        self.selected = Some(identity(next));
                    }
                }
                self.clear_number();
            }
            Key::Char('x') => {
                match self.stop_targets() {
                    Ok(rows) if rows.is_empty() => {}
                    Ok(rows) => {
                        self.mode = Mode::ConfirmStop { rows, retry: false };
                        self.input.clear();
                    }
                    Err(message) => self.message = message,
                }
                self.clear_number();
            }
            Key::Escape => {
                if self.number.is_empty() && !self.marked.is_empty() {
                    self.marked.clear();
                } else if self.number.is_empty() {
                    self.waiting_only = false;
                    self.query.clear();
                    self.ensure_selection();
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
        // Each group takes a blank line, its title and a column header.
        let budget = height.saturating_sub(3 * groups + 2 + reserve).max(minimum);
        let waiting = rows
            .iter()
            .take_while(|r| r.state == State::Waiting)
            .count();
        let selected = rows
            .iter()
            .position(|r| Some(identity(r)) == self.selected)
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
        let prompt = match &self.mode {
            Mode::Search => format!("Search: {}", self.input),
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
                        format!("{again}Stop {} marked runs ", rows.len()),
                        format!(
                            "({})",
                            rows.iter()
                                .map(|row| format!("#{}", row.n))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    ),
                };
                let tail = format!("? y/n: {}", width::clean(&self.input));
                let target = width::clean(&target);
                let room =
                    cols.saturating_sub(width::display_width(&head) + width::display_width(&tail));
                format!("{head}{}{tail}", width::cut_middle(&target, room))
            }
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
            Mode::Normal => {
                let mut filters = vec![];
                if self.waiting_only {
                    filters.push("waiting".to_owned());
                }
                if !self.query.is_empty() {
                    filters.push(format!("\"{}\"", self.query));
                }
                if filters.is_empty() {
                    String::new()
                } else {
                    format!("Filter: {}", filters.join(", "))
                }
            }
        };
        let asking = !matches!(self.mode, Mode::Normal);
        // A blank line always comes before the keys. A shown prompt gets a blank
        // line above it too, when the screen has room.
        let spaced = !prompt.is_empty() && height >= 5;
        let controls = if spaced {
            4
        } else if height >= 3 {
            2
        } else if asking {
            height.min(1)
        } else {
            height.saturating_sub(1)
        };
        // An expanded row keeps its line, group title and column header on screen.
        let extra = render::Extra {
            expanded: &self.expanded,
            marked: &self.marked,
            titles: &self.titles,
            max_lines: height.saturating_sub(controls + 3).max(1),
        };
        let old_rows = std::mem::replace(&mut self.dashboard.runs, rows);
        let old_groups = std::mem::replace(&mut self.dashboard.groups, groups);
        let warnings = std::mem::take(&mut self.dashboard.warnings);
        let selected = self
            .selected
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
        } else if self.selected().is_some() {
            lines.clear();
        }
        if lines.is_empty()
            && budget > 0
            && let Some(row) = self.selected()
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
                .selected
                .as_ref()
                .map(|(path, run)| (path.as_path(), run.as_str()));
            let extra = render::Extra {
                expanded: &self.expanded,
                marked: &self.marked,
                titles: &self.titles,
                max_lines: height.saturating_sub(controls + 3).max(1),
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
        let ellipsis = if style.emoji { '…' } else { '~' };
        if spaced {
            lines.push(String::new());
        }
        if controls >= 2 {
            lines.push(width::cut_end_with(&width::clean(&prompt), cols, ellipsis));
        }
        if spaced {
            lines.push(String::new());
        }
        if controls > 0 {
            let footer = if controls == 1 && asking {
                prompt
            } else if self.filtered() || !self.marked.is_empty() {
                let count = if self.filtered() {
                    format!("{visible_count} of {} runs", self.dashboard.runs.len())
                } else {
                    format!("{visible_count} runs")
                };
                let marked = if self.marked.is_empty() {
                    String::new()
                } else {
                    format!(", {} marked", self.marked.len())
                };
                format!(
                    "{count}{marked} | o open | w wait | / find | Esc clear | a all | space mark | x stop | q quit"
                )
            } else {
                format!(
                    "{visible_count} runs | o open | w wait | / find | a all | space mark | x stop | q quit"
                )
            };
            lines.push(width::cut_end_with(&width::clean(&footer), cols, ellipsis));
        }
        lines.join("\r\n")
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
