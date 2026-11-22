//! Live dashboard state. Input and refresh are independent of terminal I/O.
use super::{Dashboard, Group, Row, State, keys::Key, order, render, width};
use crate::state::RunStatus;

#[derive(Debug)]
pub enum Action {
    None,
    Quit,
    Open(Box<Row>),
    Stop(Box<Row>),
}

#[derive(Debug)]
enum Mode {
    Normal,
    Search,
    /// `retry` is set after an answer that was neither yes nor no.
    ConfirmStop {
        row: Box<Row>,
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
    numbered_rows: Vec<(usize, (std::path::PathBuf, String))>,
    selected: Option<(std::path::PathBuf, String)>,
    mode: Mode,
    pub message: String,
    /// The clock for "Last updated", in Unix milliseconds. Without it, the
    /// snapshot's own time is used, so the age reads zero.
    pub now: Option<u64>,
}

/// A whole-unit age such as `30 seconds`, `5 minutes`, `2 hours` or `3 days`.
pub fn age_text(ms: u64) -> String {
    let secs = ms / 1000;
    let (n, unit) = match secs {
        0..60 => (secs, "second"),
        60..3600 => (secs / 60, "minute"),
        3600..86400 => (secs / 3600, "hour"),
        _ => (secs / 86400, "day"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

fn identity(row: &Row) -> (std::path::PathBuf, String) {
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
            mode: Mode::Normal,
            message: String::new(),
            now: None,
        }
    }

    pub fn refresh(&mut self, mut dashboard: Dashboard) {
        let previous: Vec<_> = self.dashboard.runs.iter().map(Row::key).collect();
        dashboard.runs = order(&previous, dashboard.runs);
        self.dashboard = dashboard;
        self.ensure_selection();
        if let Mode::ConfirmStop { row, .. } = &mut self.mode {
            // Ask about the run as it is now, or stop asking once it can no longer be stopped.
            match self
                .dashboard
                .runs
                .iter()
                .find(|r| identity(r) == identity(row))
            {
                Some(current) if current.status == RunStatus::Open => **row = current.clone(),
                _ => {
                    self.mode = Mode::Normal;
                    self.input.clear();
                    self.message = "The run is no longer open, so nothing was stopped.".into();
                }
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
                        || row.request.to_lowercase().contains(&query))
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
                    _ => {
                        self.edit_input(&key);
                        self.query = self.input.clone();
                        self.mode = Mode::Search;
                    }
                }
                self.ensure_selection();
                return Action::None;
            }
            Mode::ConfirmStop { row, retry } => {
                self.message.clear();
                match key {
                    Key::Escape => self.input.clear(),
                    Key::Enter => match stop_answer(&std::mem::take(&mut self.input)) {
                        Some(true) => return Action::Stop(row),
                        Some(false) => {
                            self.message = format!(
                                "Kept the run on {}.",
                                row.branch.as_deref().unwrap_or("(detached)")
                            );
                        }
                        None => self.mode = Mode::ConfirmStop { row, retry: true },
                    },
                    _ => {
                        self.edit_input(&key);
                        self.mode = Mode::ConfirmStop { row, retry };
                    }
                }
                return Action::None;
            }
        }
        self.message.clear();
        match key {
            Key::Char('q') => return Action::Quit,
            Key::Down | Key::Char('j') | Key::Up | Key::Char('k') => {
                let rows = self.visible();
                if !rows.is_empty() {
                    let index = rows
                        .iter()
                        .position(|row| Some(identity(row)) == self.selected)
                        .unwrap_or(0);
                    let next = if matches!(key, Key::Down | Key::Char('j')) {
                        (index + 1).min(rows.len() - 1)
                    } else {
                        index.saturating_sub(1)
                    };
                    self.selected = Some(identity(rows[next]));
                }
                self.clear_number();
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
            Key::Enter => {
                let number = std::mem::take(&mut self.number);
                let numbered_rows = std::mem::take(&mut self.numbered_rows);
                let row = if number.is_empty() {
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
                self.message = "No matching row. Select a row and press Enter.".into();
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
            Key::Char('x') => {
                if let Some(row) = self.selected() {
                    if row.status == RunStatus::Open {
                        self.mode = Mode::ConfirmStop {
                            row: Box::new(row.clone()),
                            retry: false,
                        };
                        self.input.clear();
                    } else {
                        self.message =
                            format!("Run #{} is not open, so there is nothing to stop.", row.n);
                    }
                }
                self.clear_number();
            }
            Key::Escape => {
                if self.number.is_empty() {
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
        let budget = height.saturating_sub(3 * groups + 3).max(minimum);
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
        let visible_count = self.visible().len();
        let rows = self.viewport(height);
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
        let old_rows = std::mem::replace(&mut self.dashboard.runs, rows);
        let old_groups = std::mem::replace(&mut self.dashboard.groups, groups);
        let warnings = std::mem::take(&mut self.dashboard.warnings);
        let selected = self
            .selected
            .as_ref()
            .map(|(path, run)| (path.as_path(), run.as_str()));
        let table = render::table_selected(&self.dashboard, cols, style, selected);
        self.dashboard.runs = old_rows;
        self.dashboard.groups = old_groups;
        self.dashboard.warnings = warnings;
        let mut lines: Vec<String> = table.lines().map(str::to_owned).collect();
        // The table's own footer is replaced with the live controls. Account for
        // group headings and wrapped rows, not just the number of runs.
        lines.pop();
        // The live table starts with the first group's title and column header,
        // and every group repeats that same header line.
        let header = lines.get(1).cloned();
        let is_header = |line: &String| Some(line) == header.as_ref();
        let asking = !matches!(self.mode, Mode::Normal);
        let controls = if height >= 4 {
            3
        } else if height == 3 {
            2
        } else if asking {
            height.min(1)
        } else {
            height.saturating_sub(1)
        };
        let budget = height.saturating_sub(controls);
        let selected_line = lines.iter().position(|line| line.starts_with("\x1b[7m"));
        if let Some(index) = selected_line {
            // A wrapped request gives the selected row more highlighted lines.
            let end = index
                + lines[index + 1..]
                    .iter()
                    .take_while(|line| line.starts_with("\x1b[7m"))
                    .count();
            let row_height: usize = lines[index..=end]
                .iter()
                .map(|line| line_height(line, cols))
                .sum();
            if row_height > budget {
                lines.clear();
            } else {
                let mut start = index;
                let mut used = row_height;
                while start > 0 && used + line_height(&lines[start - 1], cols) <= budget {
                    start -= 1;
                    used += line_height(&lines[start], cols);
                }
                // When the cut hides the selected row's group title, show the
                // title and its column header above the first visible row.
                let group_header = (1..=index).rev().find(|&i| is_header(&lines[i]));
                match group_header {
                    Some(at) if start >= at => {
                        let sticky =
                            line_height(&lines[at - 1], cols) + line_height(&lines[at], cols);
                        let mut from = start.max(at + 1);
                        let mut used: usize =
                            lines[from..=end].iter().map(|l| line_height(l, cols)).sum();
                        while used + sticky > budget && from < index {
                            used -= line_height(&lines[from], cols);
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
            lines.push(format!(
                "\x1b[7m{}\x1b[0m",
                width::cut_end_with(&width::clean(&summary), cols, mark)
            ));
        }
        let mut used = 0;
        let fitting = lines
            .iter()
            .take_while(|line| {
                used += line_height(line, cols);
                used <= budget
            })
            .count();
        if fitting < lines.len() {
            // Never end on a group title or column header without a row below it.
            let next_is_header = is_header(&lines[fitting]);
            lines.truncate(fitting);
            if lines.last().is_some_and(is_header) {
                lines.pop();
                lines.pop();
            } else if next_is_header {
                lines.pop();
            }
            while lines.last().is_some_and(String::is_empty) {
                lines.pop();
            }
        }
        let prompt = match &self.mode {
            Mode::Search => format!("Search: {}", self.input),
            Mode::ConfirmStop { row, retry } => {
                // Shorten the run's name, never the typed answer.
                let head = format!(
                    "{}Stop #{} ",
                    if *retry {
                        "Type y or n, then press Enter. "
                    } else {
                        ""
                    },
                    row.n
                );
                let tail = format!("? y/n: {}", width::clean(&self.input));
                let target = width::clean(&format!(
                    "in {} on {}",
                    row.repo,
                    row.branch.as_deref().unwrap_or("(detached)")
                ));
                let room =
                    cols.saturating_sub(width::display_width(&head) + width::display_width(&tail));
                format!("{head}{}{tail}", width::cut_middle(&target, room))
            }
            Mode::Normal if !self.number.is_empty() => format!("Open row: {}", self.number),
            Mode::Normal if !self.message.is_empty() => self.message.clone(),
            Mode::Normal if !self.dashboard.warnings.is_empty() => {
                format!(
                    "Warning: {} {}",
                    self.dashboard.warnings[0].message, self.dashboard.warnings[0].next
                )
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
        let ellipsis = if style.emoji { '…' } else { '~' };
        if controls >= 2 {
            lines.push(width::cut_end_with(&width::clean(&prompt), cols, ellipsis));
        }
        if controls > 0 {
            let footer = if controls == 1 && asking {
                prompt
            } else if self.filtered() {
                format!(
                    "{visible_count} of {} runs | Enter to open | w wait | / find | Esc clear | a all | x stop | q quit",
                    self.dashboard.runs.len()
                )
            } else {
                format!(
                    "{visible_count} runs | Enter to open | w wait | / find | a all | x stop | q quit"
                )
            };
            lines.push(width::cut_end_with(&width::clean(&footer), cols, ellipsis));
        }
        if controls == 3 {
            let age = self
                .now
                .unwrap_or(self.dashboard.now)
                .saturating_sub(self.dashboard.now);
            let updated = format!("Last updated: {}", age_text(age));
            lines.push(width::cut_end_with(&updated, cols, ellipsis));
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
