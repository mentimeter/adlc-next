//! Fixed-column dashboard rendering. Callers choose styling; tests need no pty.
use super::{Dashboard, Row, State, width};
use std::{
    env,
    process::{Command, Stdio},
};

pub const TIME_YELLOW_AFTER: u64 = 20 * 60 * 1000;
pub const TIME_RED_AFTER: u64 = 60 * 60 * 1000;
pub const MAX_COLUMNS: usize = 1000;

#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub color: bool,
    pub bold: bool,
    pub emoji: bool,
    pub cursor_moves: bool,
}

impl Style {
    /// Explicit inputs keep terminal policy testable without changing global env.
    pub fn detect(
        terminal: bool,
        no_color: bool,
        ascii: bool,
        term: Option<&str>,
        locale: Option<&str>,
    ) -> Self {
        // Windows console VT processing is not enabled by this command.
        let capable = terminal && term != Some("dumb") && !cfg!(windows);
        let utf8 = locale.is_some_and(|l| {
            let l = l.to_ascii_lowercase();
            l.contains("utf-8") || l.contains("utf8")
        });
        Self {
            color: capable && !no_color,
            bold: capable,
            emoji: !ascii && term != Some("dumb") && utf8,
            cursor_moves: capable,
        }
    }

    pub fn from_env(terminal: bool, ascii: bool) -> Self {
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .find_map(|key| env::var(key).ok().filter(|s| !s.is_empty()));
        Self::detect(
            terminal,
            env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
            ascii,
            env::var("TERM").ok().as_deref(),
            locale.as_deref(),
        )
    }

    fn paint(self, text: &str, code: &str, enabled: bool) -> String {
        if enabled && !text.is_empty() {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.into()
        }
    }

    fn ellipsis(self) -> char {
        if self.emoji { '…' } else { '~' }
    }
}

/// COLUMNS also gives deterministic pipe output. Query tput only on a terminal.
pub fn terminal_columns(terminal: bool) -> usize {
    fn parse(s: &str) -> Option<usize> {
        let s = s.trim();
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n = s.parse::<u128>().unwrap_or(u128::MAX);
        (n > 0).then_some(n.min(MAX_COLUMNS as u128) as usize)
    }
    if let Some(cols) = env::var("COLUMNS").ok().and_then(|s| parse(&s)) {
        return cols;
    }
    if terminal
        && let Ok(out) = Command::new("tput")
            .arg("cols")
            .stdin(Stdio::null())
            // ncurses falls back to fd 2 for the size when stdout is captured.
            // A read-only tty supports that query without printing tput errors.
            .stderr(
                std::fs::File::open("/dev/tty")
                    .map(Stdio::from)
                    .unwrap_or_else(|_| Stdio::null()),
            )
            .output()
        && out.status.success()
        && let Some(cols) = parse(&String::from_utf8_lossy(&out.stdout))
    {
        return cols;
    }
    80
}

#[derive(Debug, Clone)]
pub struct Widths {
    /// State, number, repo, branch, request, bar, P label, step, elapsed.
    pub cells: [usize; 9],
}

pub fn layout(cols: usize) -> Widths {
    layout_with(cols, 3, if cols >= 60 { 3 } else { 2 })
}

fn occupied(cells: &[usize]) -> usize {
    cells.iter().sum::<usize>() + cells.iter().filter(|w| **w > 0).count().saturating_sub(1)
}

fn layout_with(cols: usize, label: usize, number: usize) -> Widths {
    let cols = cols.min(MAX_COLUMNS);
    let mut cells = if cols >= 60 {
        let extra = cols - 60;
        let repo = extra / 8;
        let branch = extra / 5;
        let request = extra / 3;
        let bar = (extra / 10).min(15);
        [
            2,
            3,
            4 + repo,
            6 + branch,
            5 + request,
            5 + bar,
            3,
            12 + extra - repo - branch - request - bar,
            12,
        ]
    } else {
        [2, 2, 2, 3, 2, 3, 3, 9, 6]
    };
    // Below 60, grow the compact layout towards the normal one; below 40,
    // sacrifice text columns first. Even a one-cell terminal stays bounded.
    if (40..60).contains(&cols) {
        for n in 0..cols - 40 {
            cells[[8, 7, 4, 3, 2, 5, 1][n % 7]] += 1;
        }
    }
    cells[1] = cells[1].max(number);
    cells[6] = cells[6].max(label);
    // Preserve terminal status words before sacrificing complete label/number
    // columns. An identifier is either shown in full or omitted, never cut.
    for (index, minimum) in [(4, 0), (2, 0), (3, 0), (7, 6), (8, 0), (5, 0), (7, 4)] {
        while occupied(&cells) > cols && cells[index] > minimum {
            cells[index] -= 1;
        }
    }
    for index in [6, 1, 0, 7] {
        if occupied(&cells) > cols {
            cells[index] = 0;
        }
    }
    Widths { cells }
}

pub fn state_symbol(state: State, emoji: bool) -> &'static str {
    match (state, emoji) {
        (State::Waiting, true) => "🙋",
        (State::Stalled, true) => "🧊",
        (State::Failed, true) => "❌",
        (State::Working, true) => "⚙️",
        (State::Idle, true) => "⏸️",
        (State::Done, true) => "✅",
        (State::Abandoned, true) => "💤",
        (State::Waiting, false) => "?",
        (State::Stalled, false) => "~",
        (State::Failed, false) => "!",
        (State::Working, false) => "*",
        (State::Idle, false) => "-",
        (State::Done, false) => "+",
        (State::Abandoned, false) => "z",
    }
}

pub fn bar(done: usize, total: usize, cols: usize, ascii: bool) -> String {
    let fill = if total == 0 {
        0
    } else {
        ((done.min(total) as u128 * cols as u128 + total as u128 / 2) / total as u128) as usize
    };
    let (full, empty) = if ascii { ("#", "-") } else { ("█", "░") };
    format!("{}{}", full.repeat(fill), empty.repeat(cols - fill))
}

fn elapsed(age: u64) -> String {
    let secs = age / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86400 {
        format!("{}h {}m", secs / 3600, secs % 3600 / 60)
    } else {
        format!("{}d {}h", secs / 86400, secs % 86400 / 3600)
    }
}

fn known_step(row: &Row) -> bool {
    row.step.is_some() && !row.steps.is_empty() && row.progress.total > 0
}

fn step_text(row: &Row, cols: usize, style: Style) -> String {
    if row.state == State::Done {
        return width::cut_end_with("done", cols, style.ellipsis());
    }
    if !known_step(row) || (row.state == State::Failed && cols < 8) {
        return width::cut_end_with(
            if row.state == State::Failed {
                "failed"
            } else {
                ""
            },
            cols,
            style.ellipsis(),
        );
    }
    let name = row.step.as_ref().map_or("", |s| s.id.as_str());
    if row.state == State::Failed && cols >= 7 {
        let name = width::cut_end_with(&width::clean(name), cols - 7, style.ellipsis());
        format!("{name} failed")
    } else {
        width::cut_end_with(&width::clean(name), cols, style.ellipsis())
    }
}

// ANSI is added after cutting/padding, never included in width calculations.
fn fields(values: &[String], widths: &[usize], codes: &[Option<&str>], style: Style) -> String {
    let mut result = String::new();
    let mut col = 1;
    let Some(last) = values
        .iter()
        .zip(widths)
        .rposition(|(value, w)| *w > 0 && !value.trim().is_empty())
    else {
        return result;
    };
    for (i, ((value, w), code)) in values
        .iter()
        .zip(widths)
        .zip(codes)
        .enumerate()
        .take(last + 1)
    {
        if *w == 0 {
            continue;
        }
        if col > 1 {
            if style.cursor_moves {
                result.push_str(&format!("\x1b[{col}G"));
            } else {
                result.push(' ');
            }
        }
        let text = width::cut_end_with(value, *w, style.ellipsis());
        let text = if i == last { text.trim_end() } else { &text };
        let padding = w.saturating_sub(width::display_width(text));
        if let Some(code) = code {
            result.push_str(&style.paint(text, code, true));
        } else {
            result.push_str(text);
        }
        if i != last {
            result.push_str(&" ".repeat(padding));
        }
        col += w + 1;
    }
    result
}

pub fn table(view: &Dashboard, cols: usize, style: Style) -> String {
    let cols = cols.min(MAX_COLUMNS);
    // There is no room for columns below eight cells, but still show bounded lines.
    if cols < 8 {
        return format!(
            "{}\n",
            width::cut_end_with(&format!("{} runs", view.runs.len()), cols, style.ellipsis())
        );
    }
    let label = view
        .runs
        .iter()
        .filter(|r| known_step(r))
        .filter_map(|r| r.step.as_ref())
        .map(|s| width::display_width(&width::clean(&s.label)))
        .max()
        .unwrap_or(3)
        .max(3);
    let number = view
        .runs
        .iter()
        .map(|r| r.n.to_string().len())
        .chain([view.runs.len().to_string().len()])
        .max()
        .unwrap_or(1);
    let widths = layout_with(cols, label, number).cells;
    let mut output = String::new();
    for warning in &view.warnings {
        let text = width::clean(&format!(
            "warning: {}: {} {}",
            warning.code, warning.message, warning.next
        ));
        // Wrap rather than discard the next action in a long warning.
        let mut line = String::new();
        for word in text.split_whitespace() {
            if !line.is_empty()
                && width::display_width(&line) + 1 + width::display_width(word) > cols
            {
                output.push_str(&line);
                output.push('\n');
                line.clear();
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&width::cut_end_with(word, cols, style.ellipsis()));
        }
        output.push_str(&line);
        output.push('\n');
    }
    let titles: Vec<String> = ["", "#", "Repo", "Branch", "Request", "Progress", "In step"]
        .iter()
        .map(|s| (*s).into())
        .collect();
    let header_widths = [
        widths[0],
        widths[1],
        widths[2],
        widths[3],
        widths[4],
        occupied(&widths[5..=7]),
        widths[8],
    ];
    let codes = vec![style.bold.then_some("1"); titles.len()];
    output.push_str(&fields(&titles, &header_widths, &codes, style));
    output.push('\n');
    for group in &view.groups {
        if group.count == 0 {
            continue;
        }
        let title = match group.id {
            "waiting" => "Waiting for you",
            "stalled-failed" => "Stalled and failed",
            "active" => "Working and idle",
            "done" => "Done",
            _ => "Abandoned",
        };
        let title = width::cut_end_with(
            &format!("{title} ({})", group.count),
            cols,
            style.ellipsis(),
        );
        output.push_str(&style.paint(&title, "2", style.bold || style.color));
        output.push('\n');
        for row in view.runs.iter().filter(|r| r.group == group.id) {
            let done = row.state == State::Done;
            let age = row
                .times
                .finished
                .filter(|_| done)
                .unwrap_or(view.now)
                .saturating_sub(row.times.step_since);
            let gone = row.session.gone == Some(true);
            let clock = if gone {
                "session gone".into()
            } else if row.times.step_since == 0 || (done && row.times.finished.is_none()) {
                "--".into()
            } else {
                elapsed(age)
            };
            let known = known_step(row);
            let step_label = if known {
                row.step.as_ref().map_or("", |s| s.label.as_str())
            } else {
                ""
            };
            let values = vec![
                state_symbol(row.state, style.emoji).into(),
                row.n.to_string(),
                width::cut_end_with(&width::clean(&row.repo), widths[2], style.ellipsis()),
                width::cut_middle_with(
                    &width::clean(row.branch.as_deref().unwrap_or("(detached)")),
                    widths[3],
                    style.ellipsis(),
                ),
                width::cut_end_with(&width::clean(&row.request), widths[4], style.ellipsis()),
                if !known {
                    bar(0, 0, widths[5], !style.emoji)
                } else if done {
                    bar(1, 1, widths[5], !style.emoji)
                } else {
                    bar(
                        row.progress.done,
                        row.progress.total,
                        widths[5],
                        !style.emoji,
                    )
                },
                width::clean(step_label),
                step_text(row, widths[7], style),
                clock,
            ];
            let mut codes = [None; 9];
            if style.color && !done {
                codes[8] = if gone || (row.times.step_since != 0 && age >= TIME_RED_AFTER) {
                    Some("31")
                } else if row.times.step_since != 0 && age >= TIME_YELLOW_AFTER {
                    Some("33")
                } else {
                    None
                };
            }
            let dim = row.state == State::Abandoned && (style.bold || style.color);
            let line = fields(&values, &widths, &codes, style);
            if line.is_empty() {
                continue;
            }
            if dim {
                output.push_str("\x1b[2m");
            }
            output.push_str(&line);
            if dim {
                output.push_str("\x1b[0m");
            }
            output.push('\n');
        }
    }
    for row in &view.runs {
        if row.away_answers.is_empty() {
            continue;
        }
        let line = format!(
            "#{} Answered while away: {}",
            row.n,
            row.away_answers
                .iter()
                .map(|a| format!("{}: {} (at {})", a.question, a.text, a.at))
                .collect::<Vec<_>>()
                .join("; ")
        );
        output.push_str(&width::cut_end_with(
            &width::clean(&line),
            cols,
            style.ellipsis(),
        ));
        output.push('\n');
    }
    for row in &view.runs {
        if row.status == crate::state::RunStatus::Open
            && let Some(review) = &row.plan_review
            && row.questions.iter().any(|q| review.matches_question(&q.id))
            && let Some(line) = review.footer()
        {
            let line = format!("#{} {line}", row.n);
            output.push_str(&width::cut_end_with(
                &width::clean(&line),
                cols,
                style.ellipsis(),
            ));
            output.push('\n');
        }
    }
    let footer = format!(
        "Hidden: {} done, {} abandoned | {} runs",
        view.hidden.done,
        view.hidden.abandoned,
        view.runs.len()
    );
    output.push_str(&width::cut_end_with(&footer, cols, style.ellipsis()));
    output.push('\n');
    output
}
