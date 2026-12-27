//! Fixed-column dashboard rendering. Callers choose styling; tests need no pty.
use super::{Dashboard, Row, STALL_AFTER, State, width};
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
    /// State, number, repo, request, phase, started, in step, run time.
    pub cells: [usize; 8],
}

/// The Started at header, and so the column's least width.
const STARTED_MIN: usize = "Started at".len();
/// The Run time header, and so the column's least width.
const RUN_TIME_MIN: usize = "Run time".len();
/// The least width of the Request column. It never shrinks below this.
const REQUEST_MIN: usize = 6;
/// A long request wraps onto at most this many lines of its row.
pub const REQUEST_LINES: usize = 3;

pub fn layout(cols: usize) -> Widths {
    layout_with(
        cols,
        [
            2,
            if cols >= 60 { 3 } else { 2 },
            0,
            REQUEST_MIN,
            9,
            STARTED_MIN,
            12,
            RUN_TIME_MIN,
        ],
    )
}

fn occupied(cells: &[usize]) -> usize {
    cells.iter().sum::<usize>() + cells.iter().filter(|w| **w > 0).count().saturating_sub(1)
}

fn layout_with(cols: usize, base: [usize; 8]) -> Widths {
    layout_with_repo(cols, base, 0)
}

fn layout_with_repo(cols: usize, mut base: [usize; 8], repo_width: usize) -> Widths {
    let cols = cols.min(MAX_COLUMNS);
    base[1] = base[1].max(3);
    base[3] = base[3].max(REQUEST_MIN);
    base[4] = base[4].max(5);
    base[5] = base[5].max(STARTED_MIN);
    base[6] = base[6].max(7);
    base[7] = base[7].max(RUN_TIME_MIN);
    Widths {
        cells: fit(base, cols, repo_width),
    }
}

/// Keep the Repo header when it fits alongside the state symbol and the least
/// Request. The state symbol is never shortened or dropped.
fn fit(mut cells: [usize; 8], cols: usize, repo_width: usize) -> [usize; 8] {
    let repo_min = "Repo".len();
    let request_min = cells[3];
    let reserve_repo = if occupied(&[cells[0], repo_min, request_min]) <= cols {
        repo_min + 1
    } else {
        0
    };
    // Run time goes first, then Started at, In step, Phase and `#`.
    for index in [7, 5, 6, 4, 1] {
        if occupied(&cells) + reserve_repo > cols {
            cells[index] = 0;
        }
    }
    // Each of Repo and Request needs one separator when it has width. A long repository
    // name takes spare width before Request does.
    cells[2] = cols
        .saturating_sub(occupied(&cells) + 1)
        .min(repo_width.max(12));
    // Request takes the rest, after Repo has its share.
    cells[3] = 0;
    cells[3] = cols.saturating_sub(occupied(&cells) + 1).max(request_min);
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

/// Where expanded content starts when the Session column cannot hold it.
const SECTION_INDENT: usize = 6;
/// The least room that expanded content keeps beside its labels.
const MIN_CONTENT: usize = 24;
/// Section labels are padded to this width, so the contents line up.
const LABEL_WIDTH: usize = "Session id".len();
/// The ANSI colour of the owner's messages in Chat: blue.
const YOU_COLOUR: &str = "34";
/// The ANSI colour of the agent's messages in Chat: magenta.
const AGENT_COLOUR: &str = "35";

/// The left column of an expanded row: the section's emoji and its dimmed label, or blanks
/// under the first line. Returns the text and its width.
///
/// Terminals differ in how wide they draw some emoji, such as `🏷️`. So on a capable terminal
/// absolute cursor moves place the label and the content, as they place the table's columns.
fn label_cell(
    emoji: &str,
    label: &str,
    first: bool,
    cols: usize,
    style: Style,
    indent: usize,
) -> (String, usize) {
    let emoji_cells = if style.emoji { 3 } else { 0 };
    let cells = indent + emoji_cells + LABEL_WIDTH + 2;
    if !first {
        return (" ".repeat(cells), cells);
    }
    // No move goes beyond the terminal edge.
    let moves = style.cursor_moves && cells < cols;
    let mut text = " ".repeat(indent);
    if style.emoji {
        // Each section emoji takes two cells and a space.
        text.push_str(emoji);
        if moves {
            text.push_str(&format!("\x1b[{}G", indent + emoji_cells + 1));
        } else {
            text.push(' ');
        }
    }
    let padded = format!("{label:<LABEL_WIDTH$}");
    text.push_str(&style.paint(&padded, "2", style.bold || style.color));
    if moves && style.emoji {
        text.push_str(&format!("\x1b[{}G", cells + 1));
    } else {
        text.push_str("  ");
    }
    (text, cells)
}

/// One section of an expanded row: `value` wraps in the right column under itself and is
/// never cut. `target` links every part of the value.
fn section(
    emoji: &str,
    label: &str,
    value: &str,
    target: Option<&str>,
    cols: usize,
    style: Style,
    indent: usize,
) -> Vec<String> {
    let (_, cells) = label_cell(emoji, label, false, cols, style, indent);
    let room = cols.saturating_sub(cells).max(1);
    width::wrap(value, room, usize::MAX, style.ellipsis())
        .into_iter()
        .enumerate()
        .map(|(i, part)| {
            let (left, _) = label_cell(emoji, label, i == 0, cols, style, indent);
            format!("{left}{}", osc8(&part, target))
        })
        .collect()
}

/// The Chat section of an expanded row: speaker, age and message columns. `None` lines when
/// the row has no session.
fn chat_lines(
    row: &Row,
    extra: &Extra<'_>,
    open: bool,
    cols: usize,
    style: Style,
    indent: usize,
) -> Vec<String> {
    use super::chat::{self, Speaker};
    let id = (row.common_dir.clone(), row.run.clone());
    let dim = |text: &str| style.paint(text, "2", style.bold || style.color);
    let Some(found) = extra.chats.get(&id) else {
        let (left, _) = label_cell("💬", "Chat", true, cols, style, indent);
        let note = if extra.chat_rows.contains(&id) {
            format!("loading{}", style.ellipsis())
        } else {
            "not loaded: only the 10 latest expanded rows load their chat".into()
        };
        return vec![format!("{left}{}", dim(&note))];
    };
    if found.messages.is_empty() {
        let (left, _) = label_cell("💬", "Chat", true, cols, style, indent);
        return vec![format!("{left}{}", dim("no messages yet"))];
    }
    let (count, most) = if open {
        (chat::MOST, chat::SHOWN_OPEN)
    } else {
        (chat::FEW, chat::SHOWN)
    };
    let more = found.messages.len() > chat::FEW;
    let label = match (more, open, style.emoji) {
        (false, _, _) => "Chat".to_owned(),
        (true, false, true) => "Chat ▸".into(),
        (true, true, true) => "Chat ▾".into(),
        (true, false, false) => "Chat >".into(),
        (true, true, false) => "Chat v".into(),
    };
    let messages = found.last(count);
    let ages: Vec<String> = messages
        .iter()
        .map(|m| {
            if m.at == 0 {
                String::new()
            } else {
                ago(extra.now, m.at)
            }
        })
        .collect();
    let widest_age = ages
        .iter()
        .map(|age| width::display_width(age))
        .max()
        .unwrap_or(0);
    let age_width = if widest_age == 0 {
        0
    } else {
        widest_age.max("59m ago".len())
    };
    let speaker_width = if messages.iter().any(|m| m.speaker == Speaker::Agent) {
        "Agent".len()
    } else {
        "You".len()
    };
    let mut lines = Vec::new();
    for (i, (message, age)) in messages.iter().zip(&ages).enumerate() {
        let (left, cells) = label_cell("💬", &label, i == 0, cols, style, indent);
        let (name, colour) = match message.speaker {
            Speaker::You => ("You", YOU_COLOUR),
            Speaker::Agent => ("Agent", AGENT_COLOUR),
        };
        let speaker = style.paint(&format!("{name:<speaker_width$}"), colour, style.color);
        let column = cells + speaker_width + 2 + age_width + 2;
        let text = match message.speaker {
            Speaker::You => chat::cut_end(&message.text, most, style.ellipsis()),
            Speaker::Agent => chat::cut_middle(&message.text, most, style.ellipsis()),
        };
        let parts = width::wrap(
            &text,
            cols.saturating_sub(column).max(1),
            usize::MAX,
            style.ellipsis(),
        );
        for (j, part) in parts.iter().enumerate() {
            if j == 0 {
                lines.push(format!(
                    "{left}{speaker}  {}  {part}",
                    dim(&format!("{age:<age_width$}"))
                ));
            } else {
                lines.push(format!("{:column$}{part}", ""));
            }
        }
        let length = message.text.chars().count();
        if message.speaker == Speaker::Agent && length > most {
            lines.push(format!(
                "{:column$}{}",
                "",
                dim(&format!("{length} characters"))
            ));
        }
    }
    lines
}

/// The name and colour of the harness that started a run, when it is known.
fn harness_label(harness: Option<&str>) -> Option<(&'static str, &'static str)> {
    match harness {
        Some(crate::claude_code::HARNESS) => Some(("Claude", "35")),
        Some("opencode") => Some(("OpenCode", "36")),
        _ => None,
    }
}

/// The lines of the Session id item, with the harness name after the id.
fn session_id_lines(
    emoji: &str,
    value: &str,
    harness: Option<&str>,
    cols: usize,
    style: Style,
    indent: usize,
) -> Vec<String> {
    let label = "Session id";
    let (_, cells) = label_cell(emoji, label, false, cols, style, indent);
    let room = cols.saturating_sub(cells).max(1);
    let parts = width::wrap(value, room, usize::MAX, style.ellipsis());
    let mut lines: Vec<String> = parts
        .iter()
        .enumerate()
        .map(|(i, part)| {
            let (left, _) = label_cell(emoji, label, i == 0, cols, style, indent);
            format!("{left}{part}")
        })
        .collect();
    let Some((name, colour)) = harness_label(harness) else {
        return lines;
    };
    let suffix_plain = format!(" ({name})");
    let suffix = format!(" ({})", style.coloured(name, colour));
    let fits = parts.last().is_some_and(|last| {
        width::display_width(last) + width::display_width(&suffix_plain) <= room
    });
    if fits {
        if let Some(last) = lines.last_mut() {
            last.push_str(&suffix);
        }
    } else {
        let (left, _) = label_cell(emoji, label, false, cols, style, indent);
        lines.push(format!("{left}{suffix}"));
    }
    lines
}

/// The Status section of an expanded row: the state, phase, run time and time in step.
fn status_lines(row: &Row, cols: usize, style: Style, now: u64, indent: usize) -> Vec<String> {
    if row.placeholder.is_some() {
        return vec![];
    }
    let symbol = state_symbol(row.state, style.emoji);
    let run_time = run_time_cell(row, now);
    let text = if row.state == State::Done {
        format!("{symbol} Status: {} ({run_time})", row.state.name())
    } else {
        let Some(phase) = row
            .step
            .as_ref()
            .map(|step| width::clean(&step.label))
            .filter(|label| !label.trim().is_empty())
        else {
            return vec![];
        };
        let (clock, _) = clock_cell(row, now);
        let mut text = format!(
            "{symbol} Status: {} in {phase} ({run_time})",
            row.state.name()
        );
        if clock != "--" && clock != "session gone" {
            text.push_str(&format!(", in step for {clock}"));
        }
        text
    };
    let room = cols.saturating_sub(indent).max(1);
    let prefix = " ".repeat(indent);
    width::wrap(&text, room, usize::MAX, style.ellipsis())
        .into_iter()
        .map(|line| format!("{prefix}{line}"))
        .collect()
}

/// The lines below an expanded live row. Each section has its emoji and label on the left
/// and its content on the right, in this order:
///
/// - Title: the full session name, when known.
/// - Session: the request, cut at 150 characters.
/// - Status: the state, phase, run time and time in step.
/// - Asks: the open questions, one line each.
/// - Chat: the last messages of the session (see [`chat_lines`]).
/// - Session id, Branch and Folder: where the run is.
///
/// Together they take at most `max_lines` lines. Sections that do not fit are left out: the
/// extra Chat messages first, then Chat, Title, Asks, the location rows and Status. The request
/// then takes the lines that are left.
fn expanded_lines(
    row: &Row,
    cols: usize,
    style: Style,
    extra: &Extra<'_>,
    indent: usize,
) -> Vec<String> {
    let cursor = style.cursor_moves;
    let max_lines = extra.max_lines;
    let id = (row.common_dir.clone(), row.run.clone());
    let mut title = Vec::new();
    if let Some(name) = extra
        .titles
        .get(&row.session.open)
        .or(row.session.title.as_ref())
        .map(|name| super::chat::clean(name))
        .filter(|name| !name.is_empty())
    {
        title = section("🏷️", "Title", &name, None, cols, style, indent);
    }
    let mut questions = Vec::new();
    if row.status == crate::state::RunStatus::Open {
        let (_, cells) = label_cell("", "", false, cols, style, indent);
        let room = cols.saturating_sub(cells).max(1);
        for (i, question) in row.questions.iter().enumerate() {
            let (left, _) = label_cell("❓", "Asks", i == 0, cols, style, indent);
            let text = super::chat::clean(&question.text);
            questions.push(format!(
                "{left}{}",
                width::cut_end_with(&text, room, style.ellipsis())
            ));
        }
    }
    let status = status_lines(row, cols, style, extra.now, indent);
    let has_session = !row.session.open.trim().is_empty();
    let open = extra.chat_open.contains(&id);
    let chat_full = if has_session {
        chat_lines(row, extra, open, cols, style, indent)
    } else {
        vec![]
    };
    let chat_few = if has_session && open {
        chat_lines(row, extra, false, cols, style, indent)
    } else {
        chat_full.clone()
    };
    let mut place = Vec::new();
    let mut first_place = true;
    let session = width::clean(&row.session.open);
    if !session.trim().is_empty() {
        // Only the first location row shows the pin.
        let emoji = if first_place { "📍" } else { "  " };
        first_place = false;
        place.extend(session_id_lines(
            emoji,
            &session,
            row.harness,
            cols,
            style,
            indent,
        ));
    }
    let mut add_place = |label: &str, value: &str, target: Option<&str>| {
        // Only the first location row shows the pin.
        let emoji = if first_place { "📍" } else { "  " };
        first_place = false;
        place.extend(section(emoji, label, value, target, cols, style, indent));
    };
    if let Some(url) = &row.branch_url {
        let target = Some(url.as_str()).filter(|_| cursor);
        add_place("Branch", url, target);
    }
    if let Some(folder) = row.folder.as_deref() {
        let target = file_url(folder).filter(|_| cursor);
        let text = width::clean(&folder.to_string_lossy());
        add_place("Folder", &text, target.as_deref());
    }
    // Sections after the request in the order they are shown, and how soon each gives way.
    let mut sections: Vec<(Vec<String>, usize)> =
        vec![(status, 0), (questions, 2), (chat_full, 5), (place, 1)];
    let used = |title: &[String], sections: &[(Vec<String>, usize)]| {
        title.len() + sections.iter().map(|(lines, _)| lines.len()).sum::<usize>()
    };
    let mut fallback = Some(chat_few);
    loop {
        sections.retain(|(lines, _)| !lines.is_empty());
        if used(&title, &sections) < max_lines {
            break;
        }
        // The extra Chat messages give way first, then Chat, Title, Asks, Where and Status.
        let worst = sections
            .iter()
            .map(|(_, rank)| *rank)
            .chain((!title.is_empty()).then_some(3))
            .max();
        match worst {
            Some(5) => {
                let at = sections
                    .iter()
                    .position(|(_, rank)| *rank == 5)
                    .expect("chat");
                match fallback
                    .take()
                    .filter(|few| few.len() < sections[at].0.len())
                {
                    Some(few) => sections[at] = (few, 4),
                    None => sections[at].1 = 4,
                }
            }
            Some(3) if sections.iter().all(|(_, rank)| *rank < 4) => title.clear(),
            Some(rank) => {
                let at = sections
                    .iter()
                    .position(|(_, other)| *other == rank)
                    .expect("ranked section");
                sections.remove(at);
            }
            None => break,
        }
    }
    let request_room = max_lines.saturating_sub(used(&title, &sections)).max(1);
    let request = super::chat::cut_end(
        &super::chat::clean(&row.request),
        super::chat::SHOWN,
        style.ellipsis(),
    );
    let (_, cells) = label_cell("", "", false, cols, style, indent);
    let request = width::wrap_pieces(
        &request,
        cols.saturating_sub(cells).max(1),
        request_room,
        style.ellipsis(),
    );
    let mut lines = title;
    for (i, pieces) in request.iter().enumerate() {
        let (left, _) = label_cell("📝", "Session", i == 0, cols, style, indent);
        lines.push(format!("{left}{}", request_text(pieces, style)));
    }
    for (content, _) in sections {
        lines.extend(content);
    }
    lines
}

/// The terminal tab title of the live view. A waiting, failed or stalled run puts its state
/// symbol and the number of runs in that state first. Otherwise the title is `ADLC dashboard`.
pub fn tab_title(runs: &[Row], style: Style) -> String {
    const URGENT: [State; 3] = [State::Waiting, State::Failed, State::Stalled];
    let urgent = URGENT
        .into_iter()
        .find(|state| runs.iter().any(|row| row.state == *state));
    match urgent {
        Some(state) => {
            let count = runs.iter().filter(|row| row.state == state).count();
            let symbol = state_symbol(state, style.emoji);
            format!("{symbol} {count} {} ADLC dashboard", style.separator())
        }
        None => "ADLC dashboard".into(),
    }
}

/// One run's record in a terminal tab status report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabChild {
    pub id: String,
    pub state: &'static str,
    pub title: String,
}

/// The terminal tab status of the live view: the root state, its label and one child for
/// each open run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabReport {
    pub state: &'static str,
    pub kind: Option<&'static str>,
    pub label: Option<String>,
    pub children: Vec<TabChild>,
}

fn tab_open(state: State) -> bool {
    !matches!(state, State::Done | State::Stopped | State::Abandoned)
}

fn tab_rank(state: &str) -> u8 {
    match state {
        "blocked" => 4,
        "error" => 3,
        "done" => 2,
        "working" => 1,
        _ => 0,
    }
}

/// The terminal tab status for `rows`. A failure is new when its time is later than
/// `seen_at` and later than the start of every row.
pub fn tab_report(rows: &[Row], seen_at: u64) -> TabReport {
    let latest_started = rows.iter().map(|row| row.times.started).max().unwrap_or(0);
    let failure_is_new = |row: &Row| {
        let at = if row.state == State::Stalled {
            row.times.last_event.saturating_add(STALL_AFTER)
        } else {
            row.times.last_event
        };
        matches!(row.state, State::Failed | State::Stalled) && at > seen_at && at > latest_started
    };
    let own_state = |row: &Row| -> &'static str {
        match row.state {
            State::Waiting => "blocked",
            State::Failed | State::Stalled if failure_is_new(row) => "error",
            State::Failed | State::Stalled => "idle",
            State::Starting | State::Working => "working",
            State::Idle => "idle",
            State::Done | State::Stopped | State::Abandoned => "idle",
        }
    };
    let open: Vec<&Row> = rows.iter().filter(|row| tab_open(row.state)).collect();
    let waiting = open
        .iter()
        .filter(|row| row.state == State::Waiting)
        .count();
    let failed = open
        .iter()
        .filter(|row| row.state == State::Failed && failure_is_new(row))
        .count();
    let stalled = open
        .iter()
        .filter(|row| row.state == State::Stalled && failure_is_new(row))
        .count();
    let working = open
        .iter()
        .filter(|row| matches!(row.state, State::Starting | State::Working))
        .count();
    let idle = open.iter().filter(|row| own_state(row) == "idle").count();
    let (state, kind, label) = if waiting > 0 {
        let label = if waiting == 1 {
            "1 waits for you".to_string()
        } else {
            format!("{waiting} wait for you")
        };
        ("blocked", Some("question"), Some(label))
    } else if failed + stalled > 0 {
        let mut parts = Vec::new();
        if failed > 0 {
            parts.push(format!("{failed} failed"));
        }
        if stalled > 0 {
            parts.push(format!("{stalled} stalled"));
        }
        ("error", None, Some(parts.join(", ")))
    } else if working > 0 {
        ("working", None, Some(format!("{working} working")))
    } else if idle > 0 {
        ("idle", None, Some(format!("{idle} idle")))
    } else {
        ("clear", None, None)
    };
    let children = open
        .iter()
        .map(|row| {
            let own = own_state(row);
            let child = if tab_rank(own) > tab_rank(state) {
                state
            } else {
                own
            };
            let title = super::chat::clean(&row.request);
            TabChild {
                id: row.run.clone(),
                state: child,
                title: tab_title_text(&title),
            }
        })
        .collect();
    TabReport {
        state,
        kind,
        label,
        children,
    }
}

fn tab_title_text(text: &str) -> String {
    const MAX: usize = 192;
    if text.len() <= MAX {
        return text.to_string();
    }
    let mut end = MAX;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// The bytes for the next terminal tab status, from `previous` to `next`. Writes nothing when
/// the report is unchanged, clears runs that left and sends the spinner only when it changes.
pub fn tab_escapes(previous: Option<&TabReport>, next: &TabReport) -> String {
    if previous == Some(next) {
        return String::new();
    }
    use crate::pull_request_step::visual_report::base64;
    let mut out = String::new();
    for child in previous.map_or(&[][..], |report| report.children.as_slice()) {
        if !next.children.iter().any(|kept| kept.id == child.id) {
            out.push_str(&format!("\x1b]7501;state=clear:id={}\x1b\\", child.id));
        }
    }
    for child in &next.children {
        let title = base64(child.title.as_bytes());
        out.push_str(&format!(
            "\x1b]7501;state={}:id={}:title={title}\x1b\\",
            child.state, child.id
        ));
    }
    match next.state {
        "clear" => out.push_str("\x1b]7501;state=clear\x1b\\"),
        "blocked" => {
            let label = base64(next.label.as_deref().unwrap_or("").as_bytes());
            out.push_str(&format!(
                "\x1b]7501;state=blocked:kind={}:app=adlc:msg={label}\x1b\\",
                next.kind.unwrap_or("question")
            ));
        }
        state => {
            let label = base64(next.label.as_deref().unwrap_or("").as_bytes());
            out.push_str(&format!(
                "\x1b]7501;state={state}:app=adlc:msg={label}\x1b\\"
            ));
        }
    }
    let spinning = |report: &TabReport| {
        matches!(report.state, "blocked" | "working")
            || report
                .children
                .iter()
                .any(|child| matches!(child.state, "blocked" | "working"))
    };
    let before = previous.map(spinning);
    let after = Some(spinning(next));
    if before != after {
        if after == Some(true) {
            out.push_str("\x1b]9;4;3\x07");
        } else {
            out.push_str("\x1b]9;4;0\x07");
        }
    }
    out
}

/// The bytes that clear the terminal tab status and spinner on quit.
pub fn tab_clear() -> &'static str {
    "\x1b]7501;state=clear\x1b\\\x1b]9;4;0\x07"
}

/// The live view's frames for a working run, in order. Braille dots are one cell wide on every
/// terminal, so the columns do not move.
pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// The frames in ASCII mode.
pub const ASCII_SPINNER: [&str; 4] = ["|", "/", "-", "\\"];

/// Frame `frame` of the spinner, counted from zero and repeated.
pub fn spinner_frame(frame: usize, emoji: bool) -> &'static str {
    if emoji {
        SPINNER[frame % SPINNER.len()]
    } else {
        ASCII_SPINNER[frame % ASCII_SPINNER.len()]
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
        (State::Stopped, true) => "⏹️",
        (State::Done, true) => "✅",
        (State::Abandoned, true) => "💤",
        (State::Waiting, false) => "?",
        (State::Stalled, false) => "~",
        (State::Failed, false) => "!",
        (State::Starting, false) => ">",
        (State::Working, false) => "*",
        (State::Idle, false) => "-",
        (State::Stopped, false) => "=",
        (State::Done, false) => "+",
        (State::Abandoned, false) => "z",
    }
}

/// How long ago `at` was at `now`, such as `12m ago` or `3h 4m ago`.
pub fn ago(now: u64, at: u64) -> String {
    format!("{} ago", elapsed(now.saturating_sub(at)))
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

pub(crate) fn clock_cell(row: &Row, now: u64) -> (String, u64) {
    let done = row.state == State::Done;
    let age = if done {
        row.times
            .finished
            .filter(|_| done)
            .unwrap_or(now)
            .saturating_sub(row.times.step_since)
    } else {
        super::step_elapsed(row.state, &row.times, now)
    };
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
pub(crate) fn run_time_cell(row: &Row, now: u64) -> String {
    let end = match row.state {
        State::Done => row.times.finished,
        State::Stopped => Some(row.times.stopped.unwrap_or(row.times.last_event)),
        _ => Some(now),
    };
    match end {
        Some(end) if row.times.started != 0 => elapsed(end.saturating_sub(row.times.started)),
        _ => "--".into(),
    }
}

fn known_step(row: &Row) -> bool {
    row.step.is_some() && !row.steps.is_empty() && row.progress.total > 0
}

pub(crate) fn percentage(row: &Row) -> Option<u128> {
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
    if let Some(placeholder) = &row.placeholder {
        return width::clean(placeholder).replace('…', &style.ellipsis().to_string());
    }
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
    /// The last messages of each run's session.
    pub chats: &'a BTreeMap<(PathBuf, String), super::chat::Chat>,
    /// Rows whose Chat section shows its last messages in full.
    pub chat_open: &'a BTreeSet<(PathBuf, String)>,
    /// Rows that load their chat.
    pub chat_rows: &'a BTreeSet<(PathBuf, String)>,
    /// Unix milliseconds, for the age of a message.
    pub now: u64,
    /// The frame of the spinner that working rows show in place of their state symbol.
    pub spinner: usize,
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
    let repo = selected_rows()
        .map(|row| width::display_width(&width::clean(&row.repo)))
        .max()
        .unwrap_or(0);
    // The live view puts the expand mark and a space before the state symbol.
    let state = if style.emoji { 2 } else { 1 } + if live { 2 } else { 0 };
    let widths = layout_with_repo(
        cols,
        [
            state,
            number,
            0,
            REQUEST_MIN,
            phase,
            started,
            clock,
            run_time,
        ],
        repo,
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
        if live { "Session" } else { "Request" },
        "Phase",
        "Started at",
        "In step",
        "Run time",
    ]
    .iter()
    .map(|s| (*s).into())
    .collect();
    let header_code = if live {
        (style.bold || style.color).then_some("2")
    } else {
        style.bold.then_some("1")
    };
    let header = fields(
        &titles,
        &widths,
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
            "stopped" => "Stopped",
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
        let group_rows: Vec<&Row> = view.runs.iter().filter(|r| r.group == group.id).collect();
        for (row_index, row) in group_rows.iter().enumerate() {
            let row = *row;
            let has_next_in_group = row_index + 1 < group_rows.len();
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
                && widths[4] == 0
                && widths[3] >= "stopped".len()
            {
                vec![vec![width::Piece {
                    text: "stopped".into(),
                    url: false,
                    link: None,
                }]]
            } else if expanded {
                vec![vec![]]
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
                    widths[3],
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
            let symbol = match extra {
                Some(extra) if row.state == State::Working => {
                    spinner_frame(extra.spinner, style.emoji)
                }
                _ => state_symbol(row.state, style.emoji),
            };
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
                if row.placeholder.is_some() {
                    String::new()
                } else {
                    row.n.to_string()
                },
                width::cut_end_with(&width::clean(&row.repo), widths[2], style.ellipsis()),
                request_plain.clone(),
                phase_cell(row, style, display_digits),
                started_cell(row.times.started, view.now),
                clock,
                run_time_cell(row, view.now),
            ];
            let mut codes = [None; 8];
            if style.color && !done {
                codes[6] = if gone || (row.times.step_since != 0 && age >= TIME_RED_AFTER) {
                    Some("31")
                } else if row.times.step_since != 0 && age >= TIME_YELLOW_AFTER {
                    Some("33")
                } else {
                    None
                };
            }
            let dim = row.state == State::Abandoned && (style.bold || style.color);
            let line = fields(&values, &widths, &codes, &[], style, cols);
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
            // Further request lines sit in the Session column, under the first.
            let column = 1 + widths[..3]
                .iter()
                .map(|w| w + usize::from(*w > 0))
                .sum::<usize>();
            let mut more = request
                .filter(|pieces| widths[3] > 0 && !pieces.is_empty())
                .map(|pieces| {
                    let text = request_text(&pieces, style);
                    // No move goes beyond the terminal edge.
                    if style.cursor_moves && column <= cols {
                        format!("\x1b[{column}G{text}")
                    } else {
                        format!("{}{text}", " ".repeat(column - 1))
                    }
                })
                .collect::<Vec<_>>();
            if let Some(extra) = extra.filter(|_| expanded) {
                let session_indent = column.saturating_sub(1);
                let emoji_cells = if style.emoji { 3 } else { 0 };
                let details_cells = session_indent + emoji_cells + LABEL_WIDTH + 2;
                let indent = if widths[3] == 0 || cols.saturating_sub(details_cells) < MIN_CONTENT {
                    SECTION_INDENT
                } else {
                    session_indent
                };
                more = expanded_lines(row, cols, style, extra, indent);
                if has_next_in_group {
                    more.push(String::new());
                }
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
    // The stopped count shows only when a stopped run is hidden.
    let stopped = match view.hidden.stopped {
        0 => String::new(),
        n => format!("{n} stopped, "),
    };
    let footer = format!(
        "Hidden: {} done, {stopped}{} abandoned | {} runs",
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
