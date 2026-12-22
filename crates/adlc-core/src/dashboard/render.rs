//! Fixed-column dashboard rendering. Callers choose styling; tests need no pty.
use super::{Dashboard, Row, State, width};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub const TIME_YELLOW_AFTER: u64 = 45 * 60 * 1000;
pub const TIME_RED_AFTER: u64 = 75 * 60 * 1000;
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

    /// Bold text, when the terminal shows bold.
    pub(crate) fn strong(self, text: &str) -> String {
        self.paint(text, "1", self.bold)
    }

    /// Text in the ANSI colour `code`, when colour is on.
    pub(crate) fn coloured(self, text: &str, code: &str) -> String {
        self.paint(text, code, self.color)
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

    fn separator(self) -> char {
        if self.emoji { '·' } else { '|' }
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
    /// State, number, repo, branch, request, phase, started, in step, run time, cost.
    pub cells: [usize; 10],
}

const REQUEST_MIN: usize = "Request".len();
/// The Started at header, and so the column's least width.
const STARTED_MIN: usize = "Started at".len();
/// The Run time header, and so the column's least width.
const RUN_TIME_MIN: usize = "Run time".len();
/// A long request wraps onto at most this many lines of its row.
pub const REQUEST_LINES: usize = 3;

pub fn layout(cols: usize) -> Widths {
    layout_with(
        cols,
        [
            2,
            if cols >= 60 { 3 } else { 2 },
            0,
            6,
            0,
            9,
            STARTED_MIN,
            12,
            RUN_TIME_MIN,
            4,
        ],
    )
}

fn occupied(cells: &[usize]) -> usize {
    cells.iter().sum::<usize>() + cells.iter().filter(|w| **w > 0).count().saturating_sub(1)
}

fn layout_with(cols: usize, mut base: [usize; 10]) -> Widths {
    let cols = cols.min(MAX_COLUMNS);
    base[1] = base[1].max(3);
    base[3] = base[3].max(6);
    base[5] = base[5].max(5);
    base[6] = base[6].max(STARTED_MIN);
    base[7] = base[7].max(7);
    base[8] = base[8].max(RUN_TIME_MIN);
    base[9] = base[9].max(4);
    let mut cells = fit(base, cols);
    // Cost is optional, so it gives way before Request drops below its header width.
    if cells[4] < REQUEST_MIN {
        let mut without_cost = base;
        without_cost[9] = 0;
        cells = fit(without_cost, cols);
    }
    Widths { cells }
}

/// Keep the Repo header when it fits alongside state and Branch. State and
/// Branch are never shortened or dropped.
fn fit(mut cells: [usize; 10], cols: usize) -> [usize; 10] {
    let repo_min = "Repo".len();
    let reserve_repo = if occupied(&[cells[0], repo_min, cells[3]]) <= cols {
        repo_min + 1
    } else {
        0
    };
    // Run time goes first, then Started at, In step, Phase and `#`.
    for index in [8, 6, 7, 5, 1] {
        if occupied(&cells) + reserve_repo > cols {
            cells[index] = 0;
        }
    }
    // Each of Repo and Request needs one separator when it has width.
    cells[2] = cols.saturating_sub(occupied(&cells) + 1).min(12);
    cells[4] = cols.saturating_sub(occupied(&cells) + 1);
    cells
}

/// The text of one wrapped request line. On a capable terminal, each URL part
/// is an OSC 8 hyperlink to the whole URL.
fn request_text(line: &[width::Piece], style: Style) -> String {
    line.iter()
        .map(|piece| match &piece.link {
            Some((target, inside)) if style.cursor_moves => {
                let (linked, rest) = piece.text.split_at(*inside);
                format!("\x1b]8;;{target}\x1b\\{linked}\x1b]8;;\x1b\\{rest}")
            }
            _ => piece.text.clone(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A `file://` URL for an absolute path, with every byte other than unreserved
/// characters and `/` percent-encoded. `None` when the path is not plain text.
///
/// On Windows, a drive path `C:\a b` gives `file:///C:/a%20b` and a UNC path
/// `\\server\share\a` gives `file://server/share/a`, without the verbatim
/// `\\?\` prefix.
fn file_url(path: &Path) -> Option<String> {
    if !path.is_absolute() {
        return None;
    }
    let path = crate::git::plain_path(path.to_path_buf());
    file_url_of(path.to_str()?, cfg!(windows))
}

/// [`file_url`] of the text of an absolute path. `windows` selects the Windows
/// path forms, so both forms can be tested on every platform.
fn file_url_of(text: &str, windows: bool) -> Option<String> {
    if text.chars().any(char::is_control) {
        return None;
    }
    let (mut url, rest) = if !windows {
        (
            String::from("file://"),
            text.starts_with('/').then_some(text)?,
        )
    } else if let Some(unc) = text.strip_prefix(r"\\").or_else(|| text.strip_prefix("//")) {
        // `\\server\share\rest`: the server is the URL's host.
        let (server, rest) = unc.split_once(['\\', '/'])?;
        let host = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
        if server.is_empty() || server == "." || !server.chars().all(host) {
            return None;
        }
        (format!("file://{server}/"), rest)
    } else {
        // `C:\rest`: the drive is the first segment of the URL's path.
        let mut chars = text.chars();
        let drive = chars.next().filter(char::is_ascii_alphabetic)?;
        let rest = chars.as_str().strip_prefix(':')?;
        let rest = rest.strip_prefix('\\').or_else(|| rest.strip_prefix('/'))?;
        (format!("file:///{drive}:/"), rest)
    };
    for byte in rest.bytes() {
        if windows && byte == b'\\' {
            url.push('/');
        } else if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            url.push(byte as char);
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    Some(url)
}

/// A `file://` OSC 8 link around `text` when the terminal can show one.
fn osc8(text: &str, target: Option<&str>) -> String {
    match target {
        Some(target) => format!("\x1b]8;;{target}\x1b\\{text}\x1b]8;;\x1b\\"),
        None => text.into(),
    }
}

/// Where expanded content starts: section titles, then their contents.
const SECTION_INDENT: usize = 4;
const ITEM_INDENT: usize = 6;
/// Item labels are padded to this width, so values line up.
const LABEL_WIDTH: usize = "Session ".len();

/// One labelled item of an expanded row. A long value wraps under itself and is
/// never cut. `target` links every part of the value.
fn item(label: &str, value: &str, target: Option<&str>, cols: usize, style: Style) -> Vec<String> {
    let nested = if style.emoji { '◦' } else { '-' };
    let value_column = ITEM_INDENT + 2 + LABEL_WIDTH;
    let room = cols.saturating_sub(value_column).max(1);
    width::wrap(value, room, usize::MAX, style.ellipsis())
        .into_iter()
        .enumerate()
        .map(|(i, part)| {
            let part = osc8(&part, target);
            if i == 0 {
                format!("{:ITEM_INDENT$}{nested} {label:<LABEL_WIDTH$}{part}", "")
            } else {
                format!("{:value_column$}{part}", "")
            }
        })
        .collect()
}

/// A section title of an expanded row, dimmed like the column headers.
fn section_title(title: &str, style: Style) -> String {
    format!(
        "{:SECTION_INDENT$}{}",
        "",
        style.paint(title, "2", style.bold || style.color)
    )
}

/// The lines below an expanded live row, in sections: Request with the full
/// request, Questions with the open questions, Progress with the step and the
/// full start time, and Where with the folder, the branch page and the session. Together
/// they take at most `max_lines` lines. Sections that do not fit are left out,
/// Progress first, then Questions, then Where. The request then takes the lines
/// that are left, and a URL is never cut short.
fn expanded_lines(row: &Row, cols: usize, style: Style, max_lines: usize) -> Vec<String> {
    let cursor = style.cursor_moves;
    let mut questions = Vec::new();
    if row.status == crate::state::RunStatus::Open {
        let nested = if style.emoji { '◦' } else { '-' };
        let room = cols.saturating_sub(ITEM_INDENT + 2).max(1);
        for question in &row.questions {
            let text = width::clean(&question.text)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            questions.push(format!(
                "{:ITEM_INDENT$}{nested} {}",
                "",
                width::cut_end_with(&text, room, style.ellipsis())
            ));
        }
    }
    let mut progress = Vec::new();
    if known_step(row)
        && let Some(step) = &row.step
    {
        // No step total: it can grow until the plan is approved.
        let value = format!(
            "{} {} {} {} step {}",
            width::clean(&step.label),
            style.separator(),
            width::clean(&step.id),
            style.separator(),
            (step.index + 1).min(row.progress.total),
        );
        progress.extend(item("Step", &value, None, cols, style));
    }
    if row.times.started != 0
        && let Ok(seconds) = i64::try_from(row.times.started / 1000)
    {
        // The column shows the short form; here the date and zone are spelled out.
        let started = crate::build_info::local_time(seconds, local_zone());
        progress.extend(item("Started", &started, None, cols, style));
    }
    let mut place = Vec::new();
    if let Some(folder) = row.folder.as_deref() {
        let target = file_url(folder).filter(|_| cursor);
        let text = width::clean(&folder.to_string_lossy());
        place.extend(item("Folder", &text, target.as_deref(), cols, style));
    }
    if let Some(url) = &row.branch_url {
        let target = Some(url.as_str()).filter(|_| cursor);
        place.extend(item("Branch", url, target, cols, style));
    }
    let session = width::clean(&row.session.open);
    if !session.trim().is_empty() {
        place.extend(item("Session", &session, None, cols, style));
    }
    if let Some(tokens) = row.session.tokens {
        place.extend(item("Tokens", &tokens_text(tokens), None, cols, style));
    }
    // Sections in the order they are shown, and how soon each gives way.
    let mut sections: Vec<(&str, Vec<String>, usize)> = vec![
        ("Questions", questions, 2),
        ("Progress", progress, 3),
        ("Where", place, 1),
    ];
    sections.retain(|(_, lines, _)| !lines.is_empty());
    let titled = max_lines >= 2;
    let request_least = 1 + usize::from(titled);
    let used = |sections: &[(&str, Vec<String>, usize)]| {
        sections
            .iter()
            .map(|(_, lines, _)| 1 + lines.len())
            .sum::<usize>()
    };
    while !sections.is_empty() && used(&sections) + request_least > max_lines {
        let last = sections
            .iter()
            .enumerate()
            .max_by_key(|(_, (_, _, rank))| *rank)
            .map(|(index, _)| index)
            .unwrap_or_default();
        sections.remove(last);
    }
    let request_room = max_lines
        .saturating_sub(used(&sections) + usize::from(titled))
        .max(1);
    let indent = if titled { ITEM_INDENT } else { 2 };
    let request = width::wrap_pieces(
        &width::clean(&row.request),
        cols.saturating_sub(indent).max(1),
        request_room,
        style.ellipsis(),
    );
    let mut lines = Vec::new();
    if titled {
        lines.push(section_title("Request", style));
    }
    lines.extend(
        request
            .iter()
            .map(|pieces| format!("{:indent$}{}", "", request_text(pieces, style))),
    );
    for (title, content, _) in sections {
        lines.push(section_title(title, style));
        lines.extend(content);
    }
    lines
}

/// A token count with thousands grouped, such as `1,234,567`.
pub fn tokens_text(tokens: u64) -> String {
    let digits = tokens.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The terminal tab title of the live view. A waiting, failed or stalled run puts its state
/// symbol and the number of runs in that state first. Otherwise the title is `🧭 adlc`,
/// or `adlc` without emoji.
pub fn tab_title(runs: &[Row], style: Style) -> String {
    const URGENT: [State; 3] = [State::Waiting, State::Failed, State::Stalled];
    let urgent = URGENT
        .into_iter()
        .find(|state| runs.iter().any(|row| row.state == *state));
    match urgent {
        Some(state) => {
            let count = runs.iter().filter(|row| row.state == state).count();
            let symbol = state_symbol(state, style.emoji);
            format!("{symbol} {count} {} adlc", style.separator())
        }
        None if style.emoji => "🧭 adlc".into(),
        None => "adlc".into(),
    }
}

pub fn state_symbol(state: State, emoji: bool) -> &'static str {
    match (state, emoji) {
        (State::Waiting, true) => "🙋",
        (State::Stalled, true) => "🧊",
        (State::Failed, true) => "❌",
        (State::Starting, true) => "🚀",
        (State::Working, true) => "⚙️",
        (State::Idle, true) => "⏸️",
        (State::Done, true) => "✅",
        (State::Abandoned, true) => "💤",
        (State::Waiting, false) => "?",
        (State::Stalled, false) => "~",
        (State::Failed, false) => "!",
        (State::Starting, false) => ">",
        (State::Working, false) => "*",
        (State::Idle, false) => "-",
        (State::Done, false) => "+",
        (State::Abandoned, false) => "z",
    }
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

fn clock_cell(row: &Row, now: u64) -> (String, u64) {
    let done = row.state == State::Done;
    let age = row
        .times
        .finished
        .filter(|_| done)
        .unwrap_or(now)
        .saturating_sub(row.times.step_since);
    let clock = if row.session.gone == Some(true) {
        "session gone".into()
    } else if row.times.step_since == 0 || (done && row.times.finished.is_none()) {
        "--".into()
    } else {
        elapsed(age)
    };
    (clock, age)
}

/// The run's age: from `started` to now for an open run, and to `finished` for a done run.
/// `--` when `started` is unknown, or when a done run has no finish time.
fn run_time_cell(row: &Row, now: u64) -> String {
    let end = if row.state == State::Done {
        row.times.finished
    } else {
        Some(now)
    };
    match end {
        Some(end) if row.times.started != 0 => elapsed(end.saturating_sub(row.times.started)),
        _ => "--".into(),
    }
}

/// US dollars with thousands separators and cents, such as `$1,200.43`, then `+` when the
/// amount is a lower bound (see [`crate::lower_bound`]). Unknown, negative, non-finite or
/// implausibly large amounts show `N/A`.
pub fn cost_cell(cost: Option<f64>, complete: bool) -> String {
    cost.and_then(|cost| crate::lower_bound::usd(cost, complete))
        .unwrap_or_else(|| "N/A".into())
}

fn known_step(row: &Row) -> bool {
    row.step.is_some() && !row.steps.is_empty() && row.progress.total > 0
}

fn percentage(row: &Row) -> Option<u128> {
    if !known_step(row) {
        return None;
    }
    let done = row.progress.done.min(row.progress.total) as u128;
    let total = row.progress.total as u128;
    if done >= total {
        return Some(100);
    }
    // The estimate weighs each step by its typical time and adds the part of the open step, so
    // the percentage moves while the step runs. Without one, the completed steps count alone.
    Some(match row.run_part {
        Some(part) => (u128::from(part.min(999)) * 100 / 1000).min(99),
        None => done * 100 / total,
    })
}

fn percentage_digits(view: &Dashboard) -> usize {
    view.runs
        .iter()
        .filter(|row| {
            view.groups
                .iter()
                .any(|group| group.count > 0 && group.id == row.group)
        })
        .filter_map(percentage)
        .max()
        .map_or(1, |percent| percent.to_string().len())
}

fn phase_cell(row: &Row, style: Style, digits: usize) -> String {
    if row.status == crate::state::RunStatus::Stopped {
        return "stopped".into();
    }
    let Some(percent) = percentage(row) else {
        return String::new();
    };
    let label = row.step.as_ref().map_or("", |step| step.label.as_str());
    format!(
        "{percent:>digits$}% {} {}",
        style.separator(),
        width::clean(label)
    )
}

/// The system time zone, read once.
fn local_zone() -> &'static jiff::tz::TimeZone {
    static ZONE: std::sync::OnceLock<jiff::tz::TimeZone> = std::sync::OnceLock::new();
    ZONE.get_or_init(crate::build_info::local_zone)
}

/// When a run started, in the local time zone: see [`started_in`].
pub fn started_cell(started: u64, now: u64) -> String {
    started_in(started, now, local_zone())
}

/// When a run started, in `zone`: `14:05` on the day of `now`, `Dec 15 14:05`
/// earlier in the same year, else `2025-12-15`. `--` when it is unknown.
pub fn started_in(started: u64, now: u64, zone: &jiff::tz::TimeZone) -> String {
    let at = |ms: u64| {
        let time = jiff::Timestamp::from_millisecond(i64::try_from(ms).ok()?).ok()?;
        Some(zone.to_offset_info(time).offset().to_datetime(time))
    };
    let (Some(started), Some(now)) = (at(started).filter(|_| started != 0), at(now)) else {
        return "--".into();
    };
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let clock = format!("{:02}:{:02}", started.hour(), started.minute());
    if started.date() == now.date() {
        clock
    } else if started.year() == now.year() {
        let month = MONTHS[usize::try_from(started.month() - 1).unwrap_or_default()];
        format!("{month} {} {clock}", started.day())
    } else {
        format!(
            "{:04}-{:02}-{:02}",
            started.year(),
            started.month(),
            started.day()
        )
    }
}

// ANSI is added after cutting/padding, never included in width calculations.
/// The live view shows Session after the time columns, before Cost. Every other index
/// keeps its place.
const LIVE_ORDER: [usize; 10] = [0, 1, 2, 3, 5, 6, 7, 8, 4, 9];

/// `items` in display order: the live order in the live view, else as given.
fn ordered<T: Clone>(items: &[T], live: bool) -> Vec<T> {
    if live {
        LIVE_ORDER
            .iter()
            .map(|&index| items[index].clone())
            .collect()
    } else {
        items.to_vec()
    }
}

fn fields(
    values: &[String],
    widths: &[usize],
    codes: &[Option<&str>],
    links: &[Option<&str>],
    style: Style,
    cols: usize,
) -> String {
    let mut result = String::new();
    let mut col = 1;
    let mut can_move = true;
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
            if style.cursor_moves && can_move && col <= cols {
                result.push_str(&format!("\x1b[{col}G"));
            } else {
                result.push(' ');
                can_move = false;
            }
        }
        let text = width::cut_end_with(value, *w, style.ellipsis());
        let text = if i == last { text.trim_end() } else { &text };
        let padding = w.saturating_sub(width::display_width(text));
        let painted = match code {
            Some(code) => style.paint(text, code, true),
            None => text.to_owned(),
        };
        // A link is an OSC 8 hyperlink, so the terminal does not guess one.
        match links.get(i).copied().flatten() {
            Some(target) if style.cursor_moves && !text.trim().is_empty() => {
                result.push_str(&osc8(&painted, Some(target)));
            }
            _ => result.push_str(&painted),
        }
        if i != last {
            result.push_str(&" ".repeat(padding));
        }
        col += w + 1;
    }
    result
}

pub fn table(view: &Dashboard, cols: usize, style: Style) -> String {
    table_inner(view, cols, style, false, None)
}

/// Piped rows include a copyable command when the session and worktree are known.
pub fn table_with_open_commands(view: &Dashboard, cols: usize, style: Style) -> String {
    table_inner(view, cols, style, true, None)
}

pub(crate) struct SelectedRow {
    pub offset: usize,
    /// How many lines the row takes; a long request wraps onto more lines.
    pub lines: usize,
    pub digits: Option<usize>,
    pub waiting: bool,
    pub selected: bool,
}

pub(crate) struct SelectedTable {
    pub text: String,
    pub rows: Vec<SelectedRow>,
    pub digits: usize,
}

/// What the live view adds to its rows: expanded rows and session names.
pub(crate) struct Extra<'a> {
    pub expanded: &'a BTreeSet<(PathBuf, String)>,
    /// Rows marked for one action on many runs.
    pub marked: &'a BTreeSet<(PathBuf, String)>,
    /// Session names by session id.
    pub titles: &'a BTreeMap<String, String>,
    /// The most lines an expanded row adds below its own line.
    pub max_lines: usize,
}

struct LiveOptions<'a> {
    selected: Option<(&'a Path, &'a str)>,
    digits: Option<usize>,
    rows: &'a mut Vec<SelectedRow>,
    extra: &'a Extra<'a>,
}

/// The live table: rows marked by identity, independently of which columns fit,
/// and the column header repeated under each group title.
pub(crate) fn table_selected(
    view: &Dashboard,
    cols: usize,
    style: Style,
    selected: Option<(&Path, &str)>,
    digits: Option<usize>,
    extra: &Extra<'_>,
) -> SelectedTable {
    let mut rows = Vec::new();
    let text = table_inner(
        view,
        cols,
        style,
        false,
        Some(LiveOptions {
            selected,
            digits,
            rows: &mut rows,
            extra,
        }),
    );
    SelectedTable {
        text,
        rows,
        digits: percentage_digits(view),
    }
}

fn table_inner(
    view: &Dashboard,
    cols: usize,
    style: Style,
    open_commands: bool,
    mut live_options: Option<LiveOptions<'_>>,
) -> String {
    let live = live_options.is_some();
    let selected = live_options.as_ref().and_then(|options| options.selected);
    let extra = live_options.as_ref().map(|options| options.extra);
    let cols = cols.min(MAX_COLUMNS);
    let digits = percentage_digits(view);
    let display_digits = live_options
        .as_ref()
        .and_then(|options| options.digits)
        .unwrap_or(digits);
    let phase = view
        .runs
        .iter()
        .map(|row| width::display_width(&phase_cell(row, style, digits)))
        .max()
        .unwrap_or(0)
        .max(
            if view
                .runs
                .iter()
                .any(|row| row.status == crate::state::RunStatus::Stopped)
            {
                "stopped".len()
            } else {
                0
            },
        );
    let started = view
        .runs
        .iter()
        .map(|row| width::display_width(&started_cell(row.times.started, view.now)))
        .max()
        .unwrap_or(0);
    let number = view
        .runs
        .iter()
        .map(|r| r.n.to_string().len())
        .chain([view.runs.len().to_string().len()])
        .max()
        .unwrap_or(1);
    let branch = view
        .runs
        .iter()
        .map(|row| {
            width::display_width(&width::clean(row.branch.as_deref().unwrap_or("(detached)")))
        })
        .max()
        .unwrap_or(6);
    // Rows of nonempty groups, the rows that the table shows.
    let selected_rows = || {
        view.runs.iter().filter(|row| {
            view.groups
                .iter()
                .any(|group| group.count > 0 && group.id == row.group)
        })
    };
    let clock = selected_rows()
        .map(|row| width::display_width(&clock_cell(row, view.now).0))
        .max()
        .unwrap_or(0);
    let run_time = selected_rows()
        .map(|row| width::display_width(&run_time_cell(row, view.now)))
        .max()
        .unwrap_or(0);
    let cost = view
        .runs
        .iter()
        .map(|row| width::display_width(&cost_cell(row.session.cost, !row.session.cost_partial)))
        .max()
        .unwrap_or(4)
        .max(4);
    // The live view puts the expand mark and a space before the state symbol.
    let state = if style.emoji { 2 } else { 1 } + if live { 2 } else { 0 };
    let widths = layout_with(
        cols,
        [
            state, number, 0, branch, 0, phase, started, clock, run_time, cost,
        ],
    )
    .cells;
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
    let titles: Vec<String> = [
        "",
        "#",
        // The full title when it fits; narrow layouts keep the four-cell short form.
        if widths[2] >= "Repository".len() {
            "Repository"
        } else {
            "Repo"
        },
        "Branch",
        if live { "Session" } else { "Request" },
        "Phase",
        "Started at",
        "In step",
        "Run time",
    ]
    .iter()
    .map(|s| (*s).into())
    .chain([format!("{:>cost$}", "Cost")])
    .collect();
    let mut header_widths = widths;
    if occupied(&header_widths) > cols {
        let state_and_gap = header_widths[0] + 1;
        if cols >= state_and_gap + width::display_width("Branch") {
            header_widths[3] = header_widths[3].min(cols - state_and_gap);
        } else {
            header_widths[0] = 0;
            header_widths[3] = header_widths[3].min(cols);
        }
    }
    let header_code = if live {
        (style.bold || style.color).then_some("2")
    } else {
        style.bold.then_some("1")
    };
    let header = fields(
        &ordered(&titles, live),
        &ordered(&header_widths, live),
        &vec![header_code; titles.len()],
        &[],
        style,
        cols,
    );
    if !live {
        output.push_str(&header);
        output.push('\n');
    }
    let mut first_group = true;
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
        // The live view has no header above its first group to separate.
        if !(live && first_group) {
            output.push('\n');
        }
        first_group = false;
        if live && group.id != "abandoned" {
            output.push_str(&style.paint(&title, "1", style.bold));
        } else {
            output.push_str(&style.paint(&title, "2", style.bold || style.color));
        }
        output.push('\n');
        if live {
            output.push_str(&header);
            output.push('\n');
        }
        for row in view.runs.iter().filter(|r| r.group == group.id) {
            let done = row.state == State::Done;
            let (clock, age) = clock_cell(row, view.now);
            let gone = row.session.gone == Some(true);
            let expanded = extra.is_some_and(|extra| {
                extra
                    .expanded
                    .contains(&(row.common_dir.clone(), row.run.clone()))
            });
            // The live view shows the session name on one line in place of the
            // wrapped request. The request shows in full when the row expands.
            let mut request = if row.status == crate::state::RunStatus::Stopped
                && widths[5] == 0
                && widths[4] >= "stopped".len()
            {
                vec![vec![width::Piece {
                    text: "stopped".into(),
                    url: false,
                    link: None,
                }]]
            } else if let Some(extra) = extra {
                let name = extra
                    .titles
                    .get(&row.session.open)
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or(&row.request);
                vec![vec![width::Piece {
                    text: width::clean(name)
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" "),
                    url: false,
                    link: None,
                }]]
            } else {
                width::wrap_pieces(
                    &width::clean(&row.request),
                    widths[4],
                    REQUEST_LINES,
                    style.ellipsis(),
                )
            }
            .into_iter();
            let request_first = request.next().unwrap_or_default();
            let request_plain = request_text(
                &request_first,
                Style {
                    cursor_moves: false,
                    ..style
                },
            );
            let symbol = state_symbol(row.state, style.emoji);
            let values = vec![
                if live {
                    let mark = match (expanded, style.emoji) {
                        (false, true) => '▸',
                        (true, true) => '▾',
                        (false, false) => '>',
                        (true, false) => 'v',
                    };
                    let marked = extra.is_some_and(|extra| {
                        extra
                            .marked
                            .contains(&(row.common_dir.clone(), row.run.clone()))
                    });
                    let tick = match (marked, style.emoji) {
                        (false, _) => ' ',
                        (true, true) => '✓',
                        (true, false) => '+',
                    };
                    format!("{mark}{tick}{symbol}")
                } else {
                    symbol.into()
                },
                row.n.to_string(),
                width::cut_end_with(&width::clean(&row.repo), widths[2], style.ellipsis()),
                width::clean(row.branch.as_deref().unwrap_or("(detached)")),
                request_plain.clone(),
                phase_cell(row, style, display_digits),
                started_cell(row.times.started, view.now),
                clock,
                run_time_cell(row, view.now),
                format!(
                    "{:>cost$}",
                    cost_cell(row.session.cost, !row.session.cost_partial)
                ),
            ];
            let mut codes = [None; 10];
            if style.color && !done {
                codes[7] = if gone || (row.times.step_since != 0 && age >= TIME_RED_AFTER) {
                    Some("31")
                } else if row.times.step_since != 0 && age >= TIME_YELLOW_AFTER {
                    Some("33")
                } else {
                    None
                };
            }
            let dim = row.state == State::Abandoned && (style.bold || style.color);
            let mut links = [None; 10];
            links[3] = row.branch_url.as_deref();
            let line = fields(
                &ordered(&values, live),
                &ordered(&widths, live),
                &ordered(&codes, live),
                &ordered(&links, live),
                style,
                cols,
            );
            if line.is_empty() {
                continue;
            }
            let highlighted = selected
                .is_some_and(|(path, run)| row.common_dir.as_path() == path && row.run == run);
            if let Some(options) = &mut live_options {
                options.rows.push(SelectedRow {
                    offset: output.len(),
                    lines: 0,
                    digits: percentage(row).map(|percent| percent.to_string().len()),
                    waiting: row.state == State::Waiting,
                    selected: highlighted,
                });
            }
            // Link the URL parts of the first line after fields() has measured it.
            let line = match line.find(&request_plain) {
                Some(at) if !live && !request_plain.is_empty() => format!(
                    "{}{}{}",
                    &line[..at],
                    request_text(&request_first, style),
                    &line[at + request_plain.len()..]
                ),
                _ => line,
            };
            // Further request lines sit in the Request column, under the first.
            let column = 1 + widths[..4]
                .iter()
                .map(|w| w + usize::from(*w > 0))
                .sum::<usize>();
            let mut more = request
                .filter(|pieces| widths[4] > 0 && !pieces.is_empty())
                .map(|pieces| {
                    let text = request_text(&pieces, style);
                    if style.cursor_moves {
                        format!("\x1b[{column}G{text}")
                    } else {
                        format!("{}{text}", " ".repeat(column - 1))
                    }
                })
                .collect::<Vec<_>>();
            if let Some(extra) = extra.filter(|_| expanded) {
                more = expanded_lines(row, cols, style, extra.max_lines);
            }
            if let Some(row) = live_options.as_mut().and_then(|o| o.rows.last_mut()) {
                row.lines = 1 + more.len();
            }
            for (part, line) in std::iter::once(line).chain(more).enumerate() {
                if dim {
                    output.push_str("\x1b[2m");
                }
                if highlighted && part == 0 {
                    let mark_end = line.chars().next().map_or(0, char::len_utf8);
                    output.push_str("\x1b[7m");
                    output.push_str(&line[..mark_end]);
                    output.push_str("\x1b[27m");
                    output.push_str(&line[mark_end..]);
                } else {
                    output.push_str(&line);
                }
                if dim {
                    output.push_str("\x1b[0m");
                }
                output.push('\n');
            }
            if open_commands && let Some(command) = super::live::open_command(row) {
                output.push_str(&format!("  #{} Open: {command}\n", row.n));
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unix_path_gives_a_file_url_with_encoded_bytes() {
        assert_eq!(
            file_url_of("/work/tree with space/ä", false).as_deref(),
            Some("file:///work/tree%20with%20space/%C3%A4")
        );
        for text in ["work/tree", "C:\\work", "/a\nb"] {
            assert_eq!(file_url_of(text, false), None, "{text:?}");
        }
    }

    #[test]
    fn a_windows_drive_or_unc_path_gives_a_file_url() {
        for (text, url) in [
            (
                r"C:\work\tree with space",
                "file:///C:/work/tree%20with%20space",
            ),
            ("D:/a/adlc-next", "file:///D:/a/adlc-next"),
            (r"\\host\share\a b", "file://host/share/a%20b"),
        ] {
            assert_eq!(file_url_of(text, true).as_deref(), Some(url), "{text}");
        }
        for text in [
            r"\\?\Volume{synthetic}\a",
            r"\\.\pipe\a",
            r"\\\share",
            "C:work",
            "/work/tree",
            "C:\\a\tb",
        ] {
            assert_eq!(file_url_of(text, true), None, "{text:?}");
        }
    }

    #[test]
    fn started_shows_the_clock_today_the_day_this_year_and_the_date_before() {
        // 2026-12-16 12:00 UTC.
        const NOW: u64 = 1_797_422_400_000;
        const HOUR: u64 = 60 * 60 * 1000;
        let utc = jiff::tz::TimeZone::UTC;
        let plus_two = jiff::tz::TimeZone::fixed(jiff::tz::offset(2));
        for (started, now, zone, expected) in [
            (NOW - HOUR, NOW, &utc, "11:00"),
            (NOW - 12 * HOUR, NOW, &utc, "00:00"),
            (NOW - 12 * HOUR - 60_000, NOW, &utc, "Dec 15 23:59"),
            // The zone decides the day: 23:59 UTC is the next day at +2.
            (NOW - 12 * HOUR - 60_000, NOW, &plus_two, "01:59"),
            (NOW - 300 * 24 * HOUR, NOW, &utc, "Feb 19 12:00"),
            (NOW - 365 * 24 * HOUR, NOW, &utc, "2025-12-16"),
            (0, NOW, &utc, "--"),
            (u64::MAX, NOW, &utc, "--"),
        ] {
            assert_eq!(started_in(started, now, zone), expected, "{started}");
        }
    }

    #[test]
    fn a_branch_url_encodes_every_byte_but_unreserved_and_slash() {
        for (branch, url) in [
            ("feat/x", "https://github.com/acme/app/tree/feat/x"),
            (
                "a b#c%ä",
                "https://github.com/acme/app/tree/a%20b%23c%25%C3%A4",
            ),
        ] {
            assert_eq!(super::super::branch_url("acme/app", branch), url);
        }
    }

    #[test]
    fn a_relative_path_has_no_file_url() {
        assert_eq!(file_url(Path::new("work/tree")), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_verbatim_windows_path_links_in_its_plain_form() {
        assert_eq!(
            file_url(Path::new(r"\\?\C:\work\a")).as_deref(),
            Some("file:///C:/work/a")
        );
    }
}
