//! Deterministic interaction tests; no terminal or clock is needed.
use crate::support;
use adlc_conformance::test_paths::fixture_path;
use adlc_core::{
    dashboard::{
        self, Dashboard, Group, Hidden, Open, Progress, Question, Row, Session, State, Step, Times,
        chat::{self, Chat, Message, Speaker},
        keys::{Decoder, Key},
        live,
        render::{self, Style},
        view::{Action, View},
    },
    state::{RunStatus, WaitingFor},
};
use std::path::PathBuf;

fn row(n: usize, state: State) -> Row {
    Row {
        eval: false,
        n,
        group: state.group(),
        state,
        repo: "example".into(),
        common_dir: PathBuf::from("/example/.git"),
        run: format!("T-{n:026}"),
        branch: Some(format!("topic/{n}")),
        request: format!("Request {n}"),
        status: RunStatus::Open,
        waiting_for: WaitingFor::Agent,
        steps: vec![],
        step: None,
        progress: Progress { done: 0, total: 0 },
        times: Times {
            started: 1,
            last_event: n as u64,
            step_since: 1,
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
        session: Session {
            holder: format!("session-{n}"),
            open: format!("session-{n}"),
            gone: None,
            busy: None,
            ..Session::default()
        },
        folder: Some(PathBuf::from("/example")),
        open: Some(Open {
            command: vec![
                "opencode".into(),
                "--session".into(),
                format!("session-{n}"),
            ],
            cwd: PathBuf::from("/example"),
        }),
        branch_url: None,
        run_part: None,
        placeholder: None,
        health: adlc_core::dashboard::Health::Ok,
    }
}
fn snapshot(rows: Vec<Row>) -> Dashboard {
    let groups = [
        "waiting",
        "stalled-failed",
        "active",
        "stopped",
        "done",
        "abandoned",
    ]
    .into_iter()
    .map(|id| Group {
        id,
        count: rows.iter().filter(|r| r.group == id).count(),
    })
    .collect();
    Dashboard {
        ok: true,
        version: 1,
        now: 100,
        warnings: vec![],
        repos: vec![],
        groups,
        hidden: Hidden::default(),
        runs: rows,
        load: None,
    }
}
fn sample() -> View {
    View::new(
        snapshot(
            (1..=12)
                .map(|n| {
                    row(
                        n,
                        if n <= 2 {
                            State::Waiting
                        } else {
                            State::Working
                        },
                    )
                })
                .collect(),
        ),
        false,
    )
}

// Strip SGR and expand absolute horizontal moves, as in dashboard_render.
fn visible(line: &str) -> (String, Vec<usize>) {
    let mut out = String::new();
    let mut moves = vec![];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        if chars.clone().next() == Some(']') {
            let rest: String = chars.clone().collect();
            let end = rest.find("\x1b\\").expect("OSC ends with ESC \\");
            assert!(rest.starts_with("]8;;"), "only OSC 8 links: {line:?}");
            for _ in 0..rest[..end + 2].chars().count() {
                chars.next();
            }
            continue;
        }
        assert_eq!(chars.next(), Some('['));
        let mut arg = String::new();
        for c in chars.by_ref() {
            if c.is_ascii_alphabetic() {
                if c == 'G' {
                    let col: usize = arg.parse().unwrap();
                    moves.push(col);
                    let current = adlc_core::dashboard::width::display_width(&out);
                    assert!(col > current, "backward move: {line:?}");
                    out.push_str(&" ".repeat(col - 1 - current));
                } else {
                    assert_eq!(c, 'm');
                }
                break;
            }
            arg.push(c);
        }
    }
    (out, moves)
}

/// The first line of the row with number `n`. A row ends in its Session cell, which the
/// fixture sets to `Request {n}`.
fn row_line(screen: &str, n: usize) -> Option<&str> {
    screen.lines().find(|line| names_request(line, n))
}

/// Whether `line` holds the cell `Request {n}`. Session sits before Phase, so the cell is not last.
fn names_request(line: &str, n: usize) -> bool {
    let n = n.to_string();
    let plain = visible(line).0;
    let words: Vec<_> = plain.split_whitespace().collect();
    words.windows(2).any(|pair| pair == ["Request", &n])
}

/// Whether `screen` shows the row with number `n`.
fn shows(screen: &str, n: usize) -> bool {
    row_line(screen, n).is_some()
}

#[test]
fn decoder_handles_split_arrows_utf8_and_escape() {
    let mut d = Decoder::default();
    assert_eq!(d.push(27), None);
    assert_eq!(d.push(b'['), None);
    assert_eq!(d.push(b'B'), Some(Key::Down));
    assert_eq!(d.push(27), None);
    assert_eq!(d.timeout(), Some(Key::Escape));
    assert_eq!(d.push(27), None);
    assert_eq!(d.push(b'['), None);
    assert_eq!(d.push(3), Some(Key::Interrupt));
    assert_eq!(d.push(b'j'), Some(Key::Char('j')));
    for byte in "é".as_bytes().iter().take(1) {
        assert_eq!(d.push(*byte), None);
    }
    assert_eq!(d.push("é".as_bytes()[1]), Some(Key::Char('é')));
}

#[test]
fn decoder_consumes_complete_modified_and_unknown_sequences() {
    let mut decoder = Decoder::default();
    let keys: Vec<_> = b"\x1b[1;5A\x1b[5~j\x1bOB"
        .iter()
        .filter_map(|byte| decoder.push(*byte))
        .collect();
    assert_eq!(keys, [Key::Up, Key::Char('j'), Key::Down]);

    let keys: Vec<_> = b"\x1b[1\x015~k"
        .iter()
        .filter_map(|byte| decoder.push(*byte))
        .collect();
    assert_eq!(keys, [Key::Char('k')]);

    // An overlong CSI is discarded through its final byte, not leaked as keys.
    let keys: Vec<_> = b"\x1b[111111111111111111111;5Aq"
        .iter()
        .filter_map(|byte| decoder.push(*byte))
        .collect();
    assert_eq!(keys, [Key::Char('q')]);
}

#[test]
fn selection_enter_and_multiple_digits_open_the_visible_row() {
    let mut view = sample();
    view.handle(Key::Down);
    assert!(matches!(ask_and_answer(&mut view, Key::Char('o'), 'y'), Action::Open(r) if r.n == 2));
    view.handle(Key::Char('1'));
    view.handle(Key::Char('2'));
    assert!(matches!(enter_and_answer(&mut view, 'y'), Action::Open(r) if r.n == 12));
    view.handle(Key::Char('9'));
    view.handle(Key::Char('9'));
    assert!(matches!(view.handle(Key::Enter), Action::None));
}

#[test]
fn typed_number_keeps_its_original_identity_across_refreshes() {
    let original = row(1, State::Working);
    let other = row(2, State::Working);
    let original_run = original.run.clone();
    let mut view = View::new(snapshot(vec![original.clone(), other.clone()]), false);
    view.handle(Key::Char('1'));
    let inserted = row(3, State::Waiting);
    view.refresh(snapshot(vec![inserted, original.clone(), other.clone()]));
    assert_ne!(
        view.dashboard
            .runs
            .iter()
            .find(|r| r.run == original_run)
            .unwrap()
            .n,
        1
    );
    assert!(matches!(enter_and_answer(&mut view, 'y'), Action::Open(r) if r.run == original_run));

    // A removed run must not be replaced by the new occupant of its number.
    let mut view = View::new(snapshot(vec![original.clone(), other.clone()]), false);
    view.handle(Key::Char('1'));
    view.refresh(snapshot(vec![other]));
    assert!(matches!(view.handle(Key::Enter), Action::None));
    assert!(view.message.contains("No matching row"));

    let mut view = sample();
    let original_run = view.dashboard.runs[11].run.clone();
    view.handle(Key::Char('1'));
    let mut refreshed = view.dashboard.runs.clone();
    refreshed.push(row(13, State::Waiting));
    view.refresh(snapshot(refreshed));
    view.handle(Key::Char('2'));
    assert!(matches!(enter_and_answer(&mut view, 'y'), Action::Open(r) if r.run == original_run));
}

#[test]
fn typed_number_distinguishes_the_same_run_id_in_different_repositories() {
    let original = row(1, State::Working);
    let mut other_repo = original.clone();
    other_repo.common_dir = PathBuf::from("/other/.git");
    other_repo.state = State::Waiting;
    other_repo.group = State::Waiting.group();
    let mut view = View::new(snapshot(vec![original.clone()]), false);
    view.handle(Key::Char('1'));
    view.refresh(snapshot(vec![other_repo, original]));
    assert!(
        matches!(enter_and_answer(&mut view, 'y'), Action::Open(r) if r.common_dir == std::path::Path::new("/example/.git"))
    );
}

#[test]
fn scrolling_pins_waiting_rows_and_shows_the_selection() {
    let mut view = sample();
    for _ in 0..11 {
        view.handle(Key::Char('j'));
    }
    let rows = view.viewport(20);
    assert_eq!(rows[0].n, 1);
    assert_eq!(rows[1].n, 2);
    assert_eq!(rows.last().unwrap().n, 12);
    let drawn = view.draw(
        100,
        20,
        Style::detect(true, false, true, Some("xterm"), Some("C")),
    );
    assert!(drawn.contains("\x1b[7m"));
    assert!(drawn.contains("12 runs"));
    assert!(drawn.lines().count() <= 20);
}

#[test]
fn realigned_percentages_keep_each_wrapped_request_line() {
    let mut view = sample();
    for run in &mut view.dashboard.runs {
        run.folder = None;
        run.request = format!("Request {} with words that wrap over lines ", run.n).repeat(3);
        run.steps = vec!["build".into(); 10];
        run.step = Some(Step {
            index: 1,
            label: "P1".into(),
            id: "build".into(),
        });
        run.progress = Progress {
            done: if run.n == 3 { 10 } else { 1 },
            total: 10,
        };
    }
    // Expanded rows show their full request below their line.
    view.handle(Key::Char('a'));
    for _ in 0..11 {
        view.handle(Key::Char('j'));
    }
    let style = Style::detect(true, false, true, Some("xterm"), Some("C"));
    let drawn = view.draw(100, 20, style);
    let shown: Vec<_> = drawn.lines().map(|line| visible(line).0).collect();
    // Run 3 is in the candidate rows but does not fit, so its 100% does not
    // widen the visible percentages. The second render realigns them.
    assert!(!shown.iter().any(|line| line.contains("100%")), "{drawn}");
    let first = drawn
        .lines()
        .position(|line| line.starts_with("\x1b[7m"))
        .unwrap();
    let selected: Vec<_> = drawn
        .lines()
        .skip(first)
        .take(3)
        .map(|l| visible(l).0)
        .collect();
    assert_eq!(selected.len(), 3, "{drawn}");
    assert!(
        selected[0].contains(" 12 ") && selected[0].contains("10%"),
        "{drawn}"
    );
    assert!(!selected[0].contains("Request 12"), "{drawn}");
    // Details start in the Session column. The label and the first request line share a
    // line; the rest wraps under the value.
    let header = shown
        .iter()
        .find(|line| line.contains("Repository"))
        .unwrap();
    let indent = header.find("Session").unwrap();
    let prefix = " ".repeat(indent);
    let request_prefix = format!("{prefix}Session     ");
    let value = " ".repeat(indent + "Session   ".len() + 2);
    assert!(
        selected[1].starts_with(&format!("{request_prefix}Request 12 with words")),
        "{drawn}"
    );
    assert!(
        !selected[2].contains("example") && !selected[2].contains('%'),
        "{drawn}"
    );
    assert!(
        selected[2].starts_with(&value)
            && selected[2]
                .trim_start()
                .starts_with(|c: char| c.is_alphanumeric()),
        "{drawn}"
    );
    // Every visible row is whole: its first line, then its Session section, and
    // no expanded line without its row above it.
    for (i, line) in shown.iter().enumerate() {
        if line.contains("example") && !line.starts_with(' ') {
            assert!(shown[i + 1].starts_with(&request_prefix), "{drawn}");
        } else if line.starts_with(&prefix) && !line.contains("Repo") {
            let row = shown[..i]
                .iter()
                .rposition(|l| l.contains("example") && !l.starts_with(' '))
                .expect("row line");
            assert!(
                shown[row + 1..i].iter().all(|l| l.starts_with(&prefix)),
                "orphan expanded line: {drawn}"
            );
        }
    }
}

#[test]
fn narrow_scrolling_keeps_wrapped_state_selection_waiting_and_footer_on_screen() {
    let mut rows = vec![row(1, State::Waiting)];
    rows.extend((2..=9).map(|n| row(n, State::Working)));
    let mut view = View::new(snapshot(rows), false);
    for _ in 0..8 {
        view.handle(Key::Down);
    }

    let style = Style {
        color: false,
        bold: false,
        emoji: false,
        cursor_moves: false,
    };
    // The expand mark and its space take two cells. A row needs 10 cells for them, the ASCII
    // state symbol, a space and the least Session, so it wraps at 9.
    let (cols, height) = (9, 10);
    let screen = view.draw(cols, height, style);
    assert!(!screen.contains("ADLC"), "{screen:?}");
    let waiting = screen.lines().find(|line| line.starts_with("> ?")).unwrap();
    let selected = screen
        .lines()
        .find(|line| line.starts_with("\x1b[7m"))
        .unwrap();
    assert!(selected.starts_with("\x1b[7m>\x1b[27m |"), "{screen:?}");
    let footer: Vec<_> = screen.rsplit("\r\n").take(2).collect();
    assert!(footer[0].starts_with("9 runs"), "{screen:?}");
    assert_eq!(footer[1], "", "{screen:?}");
    assert!(matches!(ask_and_answer(&mut view, Key::Char('o'), 'y'), Action::Open(r) if r.n == 9));

    // Count terminal rows, not just newlines: both rows wrap at 9 cells.
    let occupied: usize = screen
        .split("\r\n")
        .map(|line| {
            let plain = line
                .replace("\x1b[7m", "")
                .replace("\x1b[27m", "")
                .replace("\x1b[0m", "");
            adlc_core::dashboard::width::display_width(&plain)
                .max(1)
                .div_ceil(cols)
        })
        .sum();
    assert!(occupied <= height, "{occupied} rows: {screen:?}");
    assert!(adlc_core::dashboard::width::display_width(waiting) > cols);
    assert!(
        adlc_core::dashboard::width::display_width(
            &selected
                .replace("\x1b[7m", "")
                .replace("\x1b[27m", "")
                .replace("\x1b[0m", "")
        ) > cols
    );
}

#[test]
fn selected_row_is_drawn_on_small_screens_across_groups() {
    let rows = vec![
        row(1, State::Waiting),
        row(2, State::Stalled),
        row(3, State::Working),
        row(4, State::Done),
        row(5, State::Abandoned),
    ];
    let style = Style::detect(true, false, true, Some("xterm"), Some("C"));
    for height in 1..=15 {
        let mut view = View::new(snapshot(rows.clone()), true);
        for selected in 1..=5 {
            let screen = view.draw(100, height, style);
            let highlighted = screen.lines().find(|line| line.contains("\x1b[7m"));
            assert!(
                highlighted.is_some_and(|line| row_line(line, selected).is_some()),
                "height {height}, row {selected}: {screen:?}"
            );
            assert!(screen.lines().count() <= height);
            view.handle(Key::Down);
        }
    }
}

#[test]
fn selected_caret_does_not_highlight_a_coloured_cell() {
    let mut selected = row(1, State::Working);
    selected.session.gone = Some(true);
    let mut view = View::new(snapshot(vec![selected]), false);
    let style = Style::detect(true, false, true, Some("xterm"), Some("C"));
    if style.color {
        let screen = view.draw(100, 20, style);
        let line = screen
            .lines()
            .find(|line| line.starts_with("\x1b[7m"))
            .unwrap();
        assert!(line.starts_with("\x1b[7m>\x1b[27m"), "{line:?}");
        assert!(line.contains("\x1b[31msession gone\x1b[0m"), "{line:?}");
        assert_eq!(line.matches("\x1b[7m").count(), 1, "{line:?}");
    }
}

#[test]
fn tiny_oversized_row_keeps_the_caret_and_number_when_they_fit() {
    let mut selected = row(12, State::Working);
    selected.request = "long-".repeat(20);
    let mut view = View::new(snapshot(vec![selected]), false);
    let style = Style::detect(true, false, true, Some("xterm"), Some("C"));
    for cols in 3..=5 {
        let screen = view.draw(cols, 1, style);
        assert!(screen.contains("\x1b[7m>\x1b[27m12"), "{cols}: {screen:?}");
    }
    view.handle(Key::Right);
    let screen = view.draw(3, 1, style);
    assert!(screen.contains("\x1b[7mv\x1b[27m12"), "{screen:?}");
}

#[test]
fn percentage_padding_ignores_rows_clipped_off_screen() {
    fn phase_text(lines: &[String]) -> &str {
        let header = lines.iter().find(|line| line.contains("Phase")).unwrap();
        let phase_col =
            adlc_core::dashboard::width::display_width(&header[..header.find("Phase").unwrap()]);
        let selected = lines.iter().find(|line| names_request(line, 1)).unwrap();
        let start = selected
            .char_indices()
            .find(|(byte, _)| {
                adlc_core::dashboard::width::display_width(&selected[..*byte]) == phase_col
            })
            .unwrap()
            .0;
        &selected[start..]
    }

    let mut waiting = row(1, State::Waiting);
    let mut working = row(2, State::Working);
    for (run, done) in [(&mut waiting, 5), (&mut working, 100)] {
        run.steps = vec!["build".into()];
        run.progress = Progress { done, total: 100 };
        run.step = Some(Step {
            index: 0,
            label: "P1".into(),
            id: "build".into(),
        });
    }
    for style in [
        plain_style(),
        Style::detect(true, false, true, Some("xterm"), Some("C")),
    ] {
        let mut view = View::new(snapshot(vec![waiting.clone(), working.clone()]), false);
        for (height, expected) in [(9, "5%"), (14, "  5%"), (9, "5%")] {
            let screen = view.draw(120, height, style);
            let lines: Vec<_> = screen.lines().map(|line| visible(line).0).collect();
            let separator = if style.emoji { '·' } else { '|' };
            assert!(
                phase_text(&lines).starts_with(&format!("{expected} {separator} P1")),
                "{screen:?}"
            );
            assert_eq!(shows(&screen, 2), height == 14, "{screen:?}");
        }
        view.handle(Key::Down);
        let screen = view.draw(120, 9, style);
        assert!(shows(&screen, 2), "{screen:?}");
        assert!(shows(&screen, 1), "{screen:?}");
        let lines: Vec<_> = screen.lines().map(|line| visible(line).0).collect();
        assert!(phase_text(&lines).starts_with("  5%"), "{screen:?}");
        view.handle(Key::Up);
        let screen = view.draw(120, 9, style);
        let lines: Vec<_> = screen.lines().map(|line| visible(line).0).collect();
        assert!(phase_text(&lines).starts_with("5%"), "{screen:?}");
    }
}

#[test]
fn heading_is_bold_and_followed_by_a_blank_line() {
    for style in [
        plain_style(),
        Style::detect(true, false, true, Some("xterm"), Some("C")),
        Style::detect(true, true, true, Some("xterm"), Some("C")),
        Style::detect(true, false, false, Some("xterm"), Some("en_US.UTF-8")),
    ] {
        let mut view = sample();
        let screen = view.draw(120, 30, style);
        let lines: Vec<_> = screen.split("\r\n").collect();
        let title = if style.emoji { "🧭 ADLC" } else { "ADLC" };
        assert_eq!(
            lines[0],
            if style.bold {
                format!("\x1b[1m{title}\x1b[0m")
            } else {
                title.to_owned()
            }
        );
        assert_eq!(lines[1], "");
        assert!(
            visible(lines[2]).0.starts_with("Waiting for you"),
            "{screen:?}"
        );

        for _ in 0..10 {
            view.handle(Key::Down);
        }
        // Two waiting rows, the current row and three key lines leave room for the heading.
        let screen = view.draw(120, 14, style);
        let lines: Vec<_> = screen.split("\r\n").collect();
        assert_eq!(visible(lines[0]).0, title, "{screen:?}");
        assert_eq!(lines[1], "", "{screen:?}");
        assert!(shows(&screen, 1), "{screen:?}");
        assert!(shows(&screen, 2), "{screen:?}");
        assert!(shows(&screen, 11), "{screen:?}");
        assert!(!shows(&screen, 3), "{screen:?}");
        assert!(lines.len() <= 14, "{screen:?}");
    }
}

#[test]
fn heading_does_not_displace_the_run_or_controls_on_tiny_screens() {
    let mut view = sample();
    for height in 1..=6 {
        let screen = view.draw(120, height, plain_style());
        assert!(!screen.contains("ADLC"), "{height}: {screen:?}");
        assert!(shows(&screen, 1), "{height}: {screen:?}");
        assert!(
            screen.split("\r\n").count() <= height,
            "{height}: {screen:?}"
        );
    }
    for cols in 1..=3 {
        let screen = view.draw(cols, 30, plain_style());
        assert!(!screen.contains("ADLC"), "{cols}: {screen:?}");
        let occupied: usize = screen
            .split("\r\n")
            .map(|line| {
                adlc_core::dashboard::width::display_width(&visible(line).0)
                    .max(1)
                    .div_ceil(cols)
            })
            .sum();
        assert!(occupied <= 30, "{cols}: {screen:?}");
    }
    assert!(view.draw(4, 30, plain_style()).starts_with("ADLC\r\n\r\n"));
}

#[test]
fn heading_yields_when_waiting_rows_need_their_group_header() {
    let rows = (1..=5).map(|n| row(n, State::Waiting)).collect();
    let mut view = View::new(snapshot(rows), false);
    for _ in 0..4 {
        view.handle(Key::Down);
    }
    let screen = view.draw(120, 10, plain_style());
    assert!(!screen.contains("ADLC"), "{screen:?}");
    assert!(screen.contains("Waiting for you (5)"), "{screen:?}");
    assert!(screen.contains("Session"), "{screen:?}");
    for n in 1..=5 {
        assert!(shows(&screen, n), "{screen:?}");
    }
    assert!(screen.contains("5 runs |"), "{screen:?}");
}

#[test]
fn footer_ends_with_prompt_and_keys_without_a_timestamp() {
    let mut view = sample();
    let style = Style::detect(false, true, true, None, None);
    view.message = "Example result".into();
    let screen = view.draw(120, 30, style);
    let lines: Vec<_> = screen.split("\r\n").collect();
    // A shown prompt has a blank line above and below it. The count, the View keys and the
    // ADLC keys follow, each on its own line.
    let tail: Vec<_> = lines[lines.len() - 6..]
        .iter()
        .map(|line| visible(line).0)
        .collect();
    assert_eq!(
        tail,
        [
            "",
            "Example result",
            "",
            "12 runs",
            "View  o open | s export | / find | space select | a expand | q quit",
            // Keys that do not apply are left out without dim text: run 1 waits for its owner.
            "ADLC  x stop | d delete | n new",
        ],
        "{screen:?}"
    );
    // With emoji on a capable terminal, an absolute move places each key after its emoji:
    // terminals differ in how wide they draw some of them, such as ☑️.
    let style = Style {
        emoji: true,
        cursor_moves: true,
        ..plain_style()
    };
    let lines: Vec<_> = view
        .draw(200, 30, style)
        .split("\r\n")
        .map(str::to_owned)
        .collect();
    assert_eq!(
        lines[lines.len() - 2],
        "View  📂\x1b[10Go open | 📤\x1b[22Gs export | 🔎\x1b[36G/ find | ☑️\x1b[48Gspace select | 📖\x1b[66Ga expand | 👋\x1b[80Gq quit"
    );
    assert_eq!(
        lines[lines.len() - 1],
        "ADLC  ⏹️\x1b[10Gx stop | 🗑️\x1b[22Gd delete | 🆕\x1b[36Gn new"
    );
    assert!(!screen.contains("Last updated"), "{screen:?}");
    assert!(!screen.contains("up/down"), "{screen:?}");
}

#[test]
fn footer_on_one_to_three_rows_keeps_the_existing_priority() {
    let mut view = sample();
    view.message = "Example result".into();
    // A short screen puts the count and the keys that apply on one line.
    let keys = "12 runs | o open | s export | / find | space select | a expand | q quit | x stop | d delete | n new";
    for height in 1..=3 {
        let screen = view.draw(120, height, plain_style());
        let lines: Vec<_> = screen.split("\r\n").collect();
        assert_eq!(lines.len(), height, "{height}: {screen:?}");
        assert!(lines[0].starts_with("\x1b[7m"), "{height}: {screen:?}");
        if height >= 2 {
            assert_eq!(lines[height - 1], keys, "{height}: {screen:?}");
        }
        if height == 3 {
            assert_eq!(lines[1], "Example result", "{screen:?}");
        }
    }
}

#[test]
fn filters_search_all_and_quit() {
    let mut view = sample();
    view.handle(Key::Char('/'));
    for ch in "topic/2".chars() {
        view.handle(Key::Char(ch));
    }
    view.handle(Key::Enter);
    assert_eq!(view.visible().len(), 1);
    assert_eq!(view.current().unwrap().n, 2);
    view.handle(Key::Char('A'));
    assert!(view.all);
    assert_eq!(view.visible().len(), 1);
    view.handle(Key::Escape);
    assert_eq!(view.visible().len(), 12);
    assert!(matches!(view.handle(Key::Char('q')), Action::Quit));
    assert!(matches!(view.handle(Key::Interrupt), Action::Quit));
}

fn type_text(view: &mut View, text: &str) -> Vec<Action> {
    text.chars().map(|ch| view.handle(Key::Char(ch))).collect()
}

/// Press `key` on the current or numbered row, then answer the open question with one key.
fn ask_and_answer(view: &mut View, key: Key, answer: char) -> Action {
    assert!(matches!(view.handle(key), Action::None));
    view.handle(Key::Char(answer))
}

/// Press Enter on the current or numbered row, then answer the open question with one key.
fn enter_and_answer(view: &mut View, answer: char) -> Action {
    ask_and_answer(view, Key::Enter, answer)
}

fn plain_style() -> Style {
    Style {
        color: false,
        bold: false,
        emoji: false,
        cursor_moves: false,
    }
}

#[test]
fn stop_asks_below_the_table_and_names_the_selected_run() {
    let mut view = sample();
    view.handle(Key::Down);
    assert!(matches!(view.handle(Key::Char('x')), Action::None));
    let screen = view.draw(100, 30, plain_style());
    // A blank line, the question, a blank line, then the count and the two key lines.
    let lines: Vec<_> = screen.split("\r\n").collect();
    assert!(
        lines[lines.len() - 5].starts_with("Stop #2 in example on topic/2? y/n:"),
        "{screen:?}"
    );
    assert_eq!(lines[lines.len() - 4], "", "{screen:?}");
    assert_eq!(lines[lines.len() - 6], "", "{screen:?}");
    type_text(&mut view, "y");
    assert!(
        matches!(view.handle(Key::Enter), Action::Stop(r) if matches!(r.as_slice(), [r] if r.n == 2))
    );
    assert_eq!(view.dashboard.runs.len(), 12);
}

#[test]
fn stop_answers_ignore_case_and_accept_words() {
    for (answer, stops) in [
        ("y", true),
        ("Y", true),
        ("yes", true),
        ("YeS", true),
        ("n", false),
        ("N", false),
        ("no", false),
        ("NO", false),
    ] {
        let mut view = sample();
        view.handle(Key::Char('x'));
        assert!(
            type_text(&mut view, answer)
                .iter()
                .all(|a| matches!(a, Action::None))
        );
        let action = view.handle(Key::Enter);
        assert_eq!(matches!(action, Action::Stop(_)), stops, "{answer}");
        if !stops {
            assert!(
                matches!(view.handle(Key::Char('q')), Action::Quit),
                "{answer}"
            );
        }
    }
}

#[test]
fn other_stop_answers_ask_again_and_escape_cancels() {
    let mut view = sample();
    view.handle(Key::Char('x'));
    type_text(&mut view, "stop");
    assert!(matches!(view.handle(Key::Enter), Action::None));
    let screen = view.draw(100, 30, plain_style());
    assert!(
        screen.contains("Type y or n, then press Enter. Stop #1"),
        "{screen:?}"
    );
    // Still asking: q is part of the answer, not a quit.
    assert!(matches!(view.handle(Key::Char('q')), Action::None));
    view.handle(Key::Escape);
    let screen = view.draw(100, 30, plain_style());
    assert!(!screen.contains("Stop #1"), "{screen:?}");
    assert!(matches!(view.handle(Key::Char('q')), Action::Quit));
}

#[test]
fn a_no_answer_says_the_run_was_kept() {
    let mut view = sample();
    view.handle(Key::Char('x'));
    type_text(&mut view, "n");
    view.handle(Key::Enter);
    let screen = view.draw(100, 30, plain_style());
    assert!(screen.contains("Kept the run on topic/1."), "{screen:?}");
}

#[test]
fn stop_question_follows_the_run_and_ends_when_it_closes() {
    let mut view = sample();
    view.handle(Key::Down);
    view.handle(Key::Char('x'));
    // The row above leaves, so the run is renumbered: the question follows it.
    let mut runs: Vec<_> = view.dashboard.runs.clone();
    runs.remove(0);
    view.refresh(snapshot(runs));
    let screen = view.draw(100, 30, plain_style());
    assert!(
        screen.contains("Stop #1 in example on topic/2?"),
        "{screen:?}"
    );
    type_text(&mut view, "y");
    assert!(matches!(
        view.handle(Key::Enter),
        Action::Stop(r) if matches!(
            r.as_slice(),
            [r] if r.n == 1 && r.branch.as_deref() == Some("topic/2")
        )
    ));

    for closed in [true, false] {
        let mut view = sample();
        view.handle(Key::Char('x'));
        let mut runs: Vec<_> = view.dashboard.runs.clone();
        if closed {
            runs[0].status = RunStatus::Finished;
        } else {
            runs.remove(0);
        }
        view.refresh(snapshot(runs));
        let screen = view.draw(100, 30, plain_style());
        assert!(!screen.contains("Stop #1"), "{screen:?}");
        assert!(
            screen.contains("The run is no longer open, so nothing was stopped."),
            "{screen:?}"
        );
        type_text(&mut view, "y");
        assert!(!matches!(view.handle(Key::Enter), Action::Stop(_)));
    }
}

#[test]
fn selected_runs_stop_together_with_one_question() {
    fn stopped(action: Action) -> Vec<usize> {
        match action {
            Action::Stop(rows) => rows.iter().map(|row| row.n).collect(),
            _ => vec![],
        }
    }
    // The prompt, when one is shown, and the count line above the two key lines.
    fn last_lines(view: &mut View) -> (String, String) {
        let screen = view.draw(140, 30, plain_style());
        let lines: Vec<_> = screen.split("\r\n").map(str::to_owned).collect();
        (
            lines[lines.len() - 5].clone(),
            lines[lines.len() - 3].clone(),
        )
    }

    // Space selects and moves down; a second Space on the same row clears it.
    let mut view = sample();
    view.handle(Key::Char(' '));
    assert_eq!(view.current().unwrap().n, 2);
    view.handle(Key::Up);
    view.handle(Key::Char(' '));
    assert!(!view.is_selected(&view.dashboard.runs[0].clone()));

    // Each style shows its own selection mark next to the expand mark.
    for (emoji, wanted) in [(false, ">+"), (true, "▸✓")] {
        let mut view = sample();
        view.handle(Key::Char(' '));
        let style = Style {
            emoji,
            ..plain_style()
        };
        let screen = view.draw(140, 30, style);
        let line = row_line(&screen, 1).unwrap();
        let (plain, _) = visible(line);
        assert!(plain.starts_with(wanted), "{plain:?}");
        let other = row_line(&screen, 3).unwrap();
        assert!(!visible(other).0.starts_with(wanted), "{other:?}");
    }

    // Many selected runs: one question, the count line counts them, and yes stops them in order.
    let mut view = sample();
    for key in [Key::Down, Key::Char(' '), Key::Down, Key::Char(' ')] {
        view.handle(key);
    }
    let (_, footer) = last_lines(&mut view);
    assert_eq!(footer, "12 runs, 2 selected | Esc clears");
    // The keys count the selected runs they act on: run 2 waits for its owner, so m skips it.
    let screen = view.draw(140, 30, plain_style());
    assert!(
        screen.ends_with(
            "\r\nView  o open      | s export 2 | / find     | space select | a expand | q quit\r\nADLC  m message 1 | x stop 2   | d delete 2 | n new"
        ),
        "{screen:?}"
    );
    view.handle(Key::Char('x'));
    let (prompt, _) = last_lines(&mut view);
    assert!(
        prompt.starts_with("Stop 2 selected runs (#2, #4)? y/n:"),
        "{prompt:?}"
    );
    type_text(&mut view, "y");
    assert_eq!(stopped(view.handle(Key::Enter)), [2, 4]);
    let (_, footer) = last_lines(&mut view);
    assert!(!footer.contains("selected"), "{footer:?}");

    // No keeps the selection and says how many runs were kept.
    let mut view = sample();
    for key in [Key::Char(' '), Key::Char(' '), Key::Char('x')] {
        view.handle(key);
    }
    type_text(&mut view, "n");
    view.handle(Key::Enter);
    let (prompt, footer) = last_lines(&mut view);
    assert_eq!(prompt, "Kept 2 runs.");
    assert!(footer.starts_with("12 runs, 2 selected"), "{footer:?}");

    // Only visible, open selected runs are stopped; one target asks the single-run question.
    let mut view = sample();
    for key in [Key::Char(' '), Key::Char(' '), Key::Char(' ')] {
        view.handle(key);
    }
    let mut runs = view.dashboard.runs.clone();
    runs[2].status = RunStatus::Finished;
    view.refresh(snapshot(runs));
    view.handle(Key::Char('x'));
    let (prompt, _) = last_lines(&mut view);
    assert!(
        prompt.starts_with("Stop 2 selected runs (#1, #2)?"),
        "{prompt:?}"
    );
    view.handle(Key::Escape);
    view.handle(Key::Char('/'));
    type_text(&mut view, "topic/2");
    view.handle(Key::Enter);
    view.handle(Key::Char('x'));
    let (prompt, _) = last_lines(&mut view);
    assert!(
        prompt.starts_with("Stop #2 in example on topic/2?"),
        "{prompt:?}"
    );
    type_text(&mut view, "y");
    assert_eq!(stopped(view.handle(Key::Enter)), [2]);

    // Selected runs that the filter hides leave nothing to stop.
    let mut view = sample();
    view.handle(Key::Char(' '));
    view.handle(Key::Char('/'));
    type_text(&mut view, "topic/5");
    view.handle(Key::Enter);
    view.handle(Key::Char('x'));
    let (prompt, _) = last_lines(&mut view);
    assert!(
        prompt.starts_with("No selected run is visible. Change the filter with /"),
        "{prompt:?}"
    );

    // A selected run that leaves the list is no longer selected; the question drops closed runs.
    let mut view = sample();
    for key in [Key::Char(' '), Key::Char(' '), Key::Char('x')] {
        view.handle(key);
    }
    let mut runs = view.dashboard.runs.clone();
    runs[0].status = RunStatus::Finished;
    view.refresh(snapshot(runs));
    let (prompt, _) = last_lines(&mut view);
    assert!(prompt.starts_with("Stop #2 in example"), "{prompt:?}");
    view.handle(Key::Escape);
    let mut runs = view.dashboard.runs.clone();
    runs.remove(0);
    view.refresh(snapshot(runs));
    let (_, footer) = last_lines(&mut view);
    assert!(footer.starts_with("11 runs, 1 selected"), "{footer:?}");
    let mut runs = view.dashboard.runs.clone();
    runs[0].status = RunStatus::Finished;
    view.refresh(snapshot(runs));
    view.handle(Key::Char('x'));
    let mut runs = view.dashboard.runs.clone();
    runs.remove(0);
    view.refresh(snapshot(runs));
    let (_, footer) = last_lines(&mut view);
    assert!(!footer.contains("selected"), "{footer:?}");

    // Escape clears a typed number first, then the selection, then the filter.
    let mut view = sample();
    view.handle(Key::Char(' '));
    view.handle(Key::Char('/'));
    type_text(&mut view, "topic/1");
    view.handle(Key::Enter);
    view.handle(Key::Char('3'));
    view.handle(Key::Escape);
    let (_, footer) = last_lines(&mut view);
    assert_eq!(footer, "4 of 12 runs, 1 selected | Esc clears");
    view.handle(Key::Escape);
    let (_, footer) = last_lines(&mut view);
    assert_eq!(footer, "4 of 12 runs | Esc clears");
    view.handle(Key::Escape);
    let (_, footer) = last_lines(&mut view);
    assert_eq!(footer, "12 runs");

    // In search, Space is text, not a selection.
    let mut view = sample();
    view.handle(Key::Char('/'));
    type_text(&mut view, "Request 1");
    assert!(view.visible().iter().all(|row| !view.is_selected(row)));
}

#[test]
fn adlc_keys_act_only_on_runs_they_fit_and_say_why_not() {
    let run = |n, state: State, status| {
        let mut run = row(n, state);
        run.status = status;
        run
    };
    let starting = run(1, State::Starting, RunStatus::Open);
    let open = run(1, State::Working, RunStatus::Open);
    let finished = run(1, State::Done, RunStatus::Finished);
    let stopped = run(1, State::Stopped, RunStatus::Stopped);
    let no_folder = Row {
        folder: None,
        ..stopped.clone()
    };
    // A key that does not fit the current run says why and asks nothing.
    for (row, key, wanted) in [
        (
            &starting,
            'x',
            "Run #1 is still starting and has no saved state, so there is nothing to stop yet.",
        ),
        (
            &finished,
            'x',
            "Run #1 is finished, so there is nothing to stop. Delete it with d.",
        ),
        (
            &stopped,
            'x',
            "Run #1 is already stopped. Resume it with r.",
        ),
        (&open, 'r', "Run #1 is open, so there is nothing to resume."),
        (
            &finished,
            'r',
            "Run #1 is finished, so there is nothing to resume.",
        ),
        (
            &no_folder,
            'r',
            "Run #1 has no checkout of its branch on this computer.",
        ),
    ] {
        let mut view = View::new(snapshot(vec![row.clone()]), true);
        assert!(matches!(view.handle(Key::Char(key)), Action::None), "{key}");
        assert!(view.message.starts_with(wanted), "{key}: {}", view.message);
        assert!(!view.is_asking(), "{key}");
    }

    // d asks before it deletes. It works on a finished run and on an open one.
    let mut view = View::new(snapshot(vec![finished.clone()]), true);
    let screen = view.draw(200, 30, plain_style());
    assert!(screen.ends_with("\r\nADLC  d delete | n new"), "{screen:?}");
    assert!(matches!(view.handle(Key::Char('d')), Action::None));
    assert!(view.is_asking());
    let screen = view.draw(200, 30, plain_style());
    assert!(
        screen.contains(
            "Delete #1 in example on topic/1; removes its worktree, branch and run folder? y/n:"
        ),
        "{screen:?}"
    );
    type_text(&mut view, "y");
    assert!(
        matches!(view.handle(Key::Enter), Action::Delete(rows) if matches!(rows.as_slice(), [r] if r.n == 1))
    );
    let mut view = View::new(snapshot(vec![stopped.clone()]), true);
    let screen = view.draw(200, 30, plain_style());
    assert!(
        screen.ends_with("\r\nADLC  r resume | d delete | n new"),
        "{screen:?}"
    );
    assert!(matches!(view.handle(Key::Char('r')), Action::Resume(r) if r.n == 1));
    let mut view = View::new(snapshot(vec![open.clone()]), true);
    assert!(matches!(view.handle(Key::Char('d')), Action::None));
    assert!(view.is_asking());

    // With selected runs, each key acts on the selected runs it fits and counts them.
    let rows = vec![
        run(1, State::Done, RunStatus::Finished),
        run(2, State::Done, RunStatus::Finished),
        run(3, State::Stopped, RunStatus::Stopped),
        run(4, State::Stopped, RunStatus::Stopped),
        run(5, State::Working, RunStatus::Open),
    ];
    let mut view = View::new(snapshot(rows), true);
    for _ in 0..5 {
        view.handle(Key::Char(' '));
    }
    let screen = view.draw(200, 30, plain_style());
    assert!(
        screen.ends_with(
            "\r\nView  o open      | s export 5 | / find     | space select | a expand | q quit\r\nADLC  m message 1 | x stop 1   | d delete 5 | n new"
        ),
        "{screen:?}"
    );
    // Resume takes one run at a time: a terminal that shows dim text dims the key.
    let bold = Style {
        bold: true,
        ..plain_style()
    };
    let screen = view.draw(200, 30, bold);
    assert!(screen.contains("\x1b[2mr resume 2\x1b[0m"), "{screen:?}");
    view.handle(Key::Char('r'));
    assert!(
        view.message.starts_with("Resume one run at a time"),
        "{}",
        view.message
    );
    // Delete asks first. No keeps the selection. Yes deletes every selected run.
    assert!(matches!(view.handle(Key::Char('d')), Action::None));
    let screen = view.draw(200, 30, plain_style());
    assert!(
        screen.contains(
            "Delete 5 selected runs (#1, #2, #3, #4, #5); removes their worktrees, branches and run folders? y/n:"
        ),
        "{screen:?}"
    );
    type_text(&mut view, "n");
    assert!(matches!(view.handle(Key::Enter), Action::None));
    assert_eq!(view.message, "Kept 5 runs.");
    assert_eq!(
        view.visible()
            .iter()
            .filter(|row| view.is_selected(row))
            .count(),
        5
    );
    assert!(matches!(view.handle(Key::Char('d')), Action::None));
    type_text(&mut view, "y");
    let deleted = match view.handle(Key::Enter) {
        Action::Delete(rows) => rows.iter().map(|row| row.n).collect::<Vec<_>>(),
        _ => vec![],
    };
    assert_eq!(deleted, [1, 2, 3, 4, 5]);
    // The deleted runs are no longer selected, so x asks about the one open run.
    view.handle(Key::Char('x'));
    let screen = view.draw(200, 30, plain_style());
    assert!(
        screen.contains("Stop #5 in example on topic/5? y/n:"),
        "{screen:?}"
    );
}

#[test]
fn questions_replace_the_footer_on_tiny_screens() {
    for height in [1, 2] {
        let mut view = sample();
        view.handle(Key::Char('x'));
        let screen = view.draw(100, height, plain_style());
        let lines: Vec<_> = screen.split("\r\n").collect();
        assert_eq!(lines.len(), height, "{height}: {screen:?}");
        assert!(
            lines.last().unwrap().starts_with("Stop #1"),
            "{height}: {screen:?}"
        );
        assert!(!screen.contains("Enter to open"), "{height}: {screen:?}");
        if height == 2 {
            assert!(lines[0].starts_with("\x1b[7m"), "{screen:?}");
        }
        view.handle(Key::Escape);
        view.handle(Key::Char('/'));
        let screen = view.draw(100, height, plain_style());
        assert!(
            screen.split("\r\n").last().unwrap().starts_with("Search:"),
            "{height}: {screen:?}"
        );
    }
}

#[test]
fn escape_then_a_quick_key_is_two_keys() {
    let mut decoder = Decoder::default();
    assert_eq!(decoder.push(27), None);
    assert_eq!(decoder.push(b'/'), Some(Key::Escape));
    assert_eq!(decoder.queued(), Some(Key::Char('/')));
    assert_eq!(decoder.queued(), None);
    // Escape, Escape: the second can still start a sequence.
    assert_eq!(decoder.push(27), None);
    assert_eq!(decoder.push(27), Some(Key::Escape));
    assert_eq!(decoder.queued(), None);
    assert_eq!(decoder.push(b'['), None);
    assert_eq!(decoder.push(b'A'), Some(Key::Up));
}

#[test]
fn scrolled_groups_keep_their_title_and_header_and_never_end_on_one() {
    let mut view = sample();
    // Select the last working row so the view scrolls past the group title.
    for _ in 0..11 {
        view.handle(Key::Down);
    }
    let header = |line: &str| line.contains("Repo") && line.contains("In step");
    for height in 7..=16 {
        let screen = view.draw(100, height, plain_style());
        let lines: Vec<_> = screen.split("\r\n").collect();
        assert!(lines.len() <= height, "{height}: {screen:?}");
        let selected = lines.iter().position(|l| names_request(l, 12)).unwrap();
        let above = &lines[..selected];
        let title = above
            .iter()
            .rposition(|l| l.starts_with("Working and idle"));
        assert!(title.is_some(), "{height}: {screen:?}");
        assert!(header(lines[title.unwrap() + 1]), "{height}: {screen:?}");
        let table = &lines[..lines.len() - 2];
        let last = table.iter().rposition(|l| !l.is_empty()).unwrap();
        assert!(
            !header(table[last]) && !table[last].ends_with(')'),
            "{height}: {screen:?}"
        );
    }
    // From the top, a cut never leaves the second group's title or header last.
    let mut view = sample();
    for height in 7..=16 {
        let screen = view.draw(100, height, plain_style());
        let lines: Vec<_> = screen.split("\r\n").collect();
        let table = &lines[..lines.len() - 2];
        let last = table.iter().rposition(|l| !l.is_empty()).unwrap();
        assert!(
            !header(table[last]) && !table[last].ends_with(')'),
            "{height}: {screen:?}"
        );
    }
}

#[test]
fn search_filters_as_you_type_and_escape_clears_every_filter() {
    let mut view = sample();
    view.handle(Key::Char('/'));
    type_text(&mut view, "topic/1");
    assert_eq!(view.visible().len(), 4);
    view.handle(Key::Char('2'));
    assert_eq!(view.visible().len(), 1);
    view.handle(Key::Backspace);
    assert_eq!(view.visible().len(), 4);
    view.handle(Key::Enter);
    assert_eq!(view.visible().len(), 4);
    let screen = view.draw(200, 30, plain_style());
    assert!(screen.contains("Filter: \"topic/1\""), "{screen:?}");
    assert!(screen.contains("4 of 12 runs | Esc clears"), "{screen:?}");
    view.handle(Key::Escape);
    assert_eq!(view.visible().len(), 12);
    let screen = view.draw(200, 30, plain_style());
    assert!(!screen.contains("Esc clears"), "{screen:?}");
    assert!(!screen.contains("Filter:"), "{screen:?}");

    // Escape while searching also clears the typed filter.
    view.handle(Key::Char('/'));
    type_text(&mut view, "topic/2");
    assert_eq!(view.visible().len(), 1);
    view.handle(Key::Escape);
    assert_eq!(view.visible().len(), 12);

    // While typing a filter, the arrow keys still select and expand or collapse. Letters stay
    // text, so `j`, `k` and `e` do not act as keys. The filter matches the branch, which the
    // table does not show.
    let mut view = sample();
    view.handle(Key::Char('/'));
    type_text(&mut view, "topic/1");
    let numbers = |view: &View| view.visible().iter().map(|r| r.n).collect::<Vec<_>>();
    assert_eq!(numbers(&view), [1, 10, 11, 12]);
    assert_eq!(view.current().map(|r| r.n), Some(1));
    for (key, selected) in [
        (Key::Down, 10),
        (Key::Down, 11),
        (Key::Up, 10),
        (Key::Up, 1),
        (Key::Up, 1),
    ] {
        view.handle(key);
        assert_eq!(view.current().map(|r| r.n), Some(selected));
    }
    view.handle(Key::Down);
    view.handle(Key::Right);
    assert!(view.is_expanded(view.current().unwrap()));
    view.handle(Key::Left);
    assert!(!view.is_expanded(view.current().unwrap()));
    // The search is still open: the prompt shows it, and typing still edits it.
    let screen = view.draw(120, 30, plain_style());
    assert!(screen.contains("Search: topic/1"), "{screen:?}");
    for letter in ['j', 'k', 'e'] {
        view.handle(Key::Char(letter));
    }
    assert_eq!(view.visible().len(), 0);
    for _ in 0..3 {
        view.handle(Key::Backspace);
    }
    assert_eq!(numbers(&view), [1, 10, 11, 12]);
    assert!(!view.is_expanded(view.current().unwrap()));
    // Enter keeps the filter and ends typing, and the same keys then act as keys.
    view.handle(Key::Enter);
    assert_eq!(view.current().map(|r| r.n), Some(1));
    view.handle(Key::Char('j'));
    assert_eq!(view.current().map(|r| r.n), Some(10));
    view.handle(Key::Char('e'));
    assert!(view.is_expanded(view.current().unwrap()));
}

#[test]
fn every_group_repeats_the_column_header_with_dim_headers_and_bold_titles() {
    let rows = vec![row(1, State::Waiting), row(2, State::Stalled)];
    let mut view = View::new(snapshot(rows), false);
    let screen = view.draw(100, 30, plain_style());
    let lines: Vec<_> = screen.split("\r\n").collect();
    let header = |line: &str| line.contains("Repo") && line.contains("In step");
    assert_eq!(lines[0], "ADLC", "{screen:?}");
    assert_eq!(lines[1], "", "{screen:?}");
    assert_eq!(lines[2], "Waiting for you (1)", "{screen:?}");
    for title in ["Waiting for you (1)", "Stalled and failed (1)"] {
        let at = lines.iter().position(|l| *l == title).unwrap();
        assert!(header(lines[at + 1]), "{title}: {screen:?}");
    }
    assert_eq!(lines.iter().filter(|l| header(l)).count(), 2);

    let styled = Style {
        color: true,
        bold: true,
        emoji: false,
        cursor_moves: false,
    };
    let screen = view.draw(100, 30, styled);
    assert!(
        screen.contains("\x1b[1mWaiting for you (1)\x1b[0m"),
        "{screen:?}"
    );
    assert!(screen.contains("\x1b[2mRepository\x1b[0m"), "{screen:?}");
    assert!(!screen.contains("\x1b[1mRepo"), "{screen:?}");
}

#[test]
fn refresh_keeps_order_and_selection_when_timestamps_change() {
    let mut view = sample();
    view.handle(Key::Down);
    let old: Vec<_> = view.dashboard.runs.iter().map(|r| r.run.clone()).collect();
    let mut changed = view.dashboard.runs.clone();
    for r in &mut changed {
        r.times.last_event = 1000 - r.n as u64;
    }
    changed.reverse();
    view.refresh(snapshot(changed));
    assert_eq!(
        view.dashboard
            .runs
            .iter()
            .map(|r| r.run.clone())
            .collect::<Vec<_>>(),
        old
    );
    assert_eq!(view.current().unwrap().n, 2);
}

#[test]
fn non_terminal_open_is_a_quoted_command_and_dumb_term_is_not_live() {
    let mut r = row(1, State::Working);
    r.open.as_mut().unwrap().cwd = PathBuf::from("/example/it's here");
    let command = live::open_command(&r).unwrap();
    assert!(command.contains(if cfg!(windows) { "it''s" } else { "'\\''" }));
    assert!(command.contains("'opencode' '--session' 'session-1'"));
    assert!(!live::available(false, true, Some("xterm")));
    assert!(!live::available(true, true, Some("dumb")));
    assert_eq!(live::available(true, true, Some("xterm")), cfg!(unix));
}

#[test]
fn open_command_rejects_text_that_terminal_cleaning_would_change() {
    for control in [
        '\u{061c}', '\u{200e}', '\u{200f}', '\u{202e}', '\u{2066}', '\u{2028}', '\n',
    ] {
        let mut path = row(1, State::Working);
        path.open.as_mut().unwrap().cwd = PathBuf::from(format!("/example/{control}name"));
        assert!(live::open_command(&path).is_none());

        let mut argument = row(1, State::Working);
        argument.open.as_mut().unwrap().command[2] = format!("session{control}value");
        assert!(live::open_command(&argument).is_none());
    }
    let mut safe = row(1, State::Working);
    safe.open.as_mut().unwrap().command[2] = "café 🦀".into();
    assert!(live::open_command(&safe).unwrap().contains("'café 🦀'"));
}

#[test]
fn open_command_rejects_invalid_session_commands() {
    let too_long = "s".repeat(513);
    // Even if validation regresses, an absent working directory prevents launching a program.
    let base = adlc_conformance::target_scratch!("dashboard-invalid-open");
    let missing = base.join("missing");
    assert!(!missing.exists());
    for args in [
        vec!["different-program", "--session", "session-1"],
        vec!["opencode", "--other", "session-1"],
        vec!["opencode", "--session", "session-1", "extra"],
        vec!["opencode", "--session"],
        vec!["opencode", "--session", ""],
        vec!["opencode", "--session", "-invalid"],
        vec!["opencode", "--session", "bad\nvalue"],
        vec!["opencode", "--session", "session\u{202e}value"],
        vec!["opencode", "--session", "session\u{200f}value"],
        vec!["opencode", "--session", too_long.as_str()],
        // A Claude Code session id is a plain id of 128 characters at most.
        vec!["claude", "--session", "session-1"],
        vec!["claude", "--resume", "-invalid"],
        vec!["claude", "--resume", "café"],
        vec!["claude", "--resume", "s:agent"],
        vec!["claude", "--resume", &too_long[..129]],
    ] {
        let mut candidate = row(1, State::Working);
        let open = candidate.open.as_mut().unwrap();
        open.command = args.iter().map(|s| (*s).to_owned()).collect();
        open.cwd = missing.clone();
        assert!(live::open_command(&candidate).is_none(), "{args:?}");
        let error = live::open_session(&candidate).unwrap_err();
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::InvalidInput,
            "{args:?}: {error}"
        );
    }
    for args in [
        vec!["opencode".to_string(), "--session".into(), "s".repeat(512)],
        vec!["claude".into(), "--resume".into(), "s".repeat(128)],
        vec![
            "claude".into(),
            "--resume".into(),
            "0b9f1c2e-1d2a-4c55-9a77-6f3c2a1b0e9d".into(),
        ],
    ] {
        let mut accepted = row(1, State::Working);
        accepted.open.as_mut().unwrap().command = args.clone();
        let command = live::open_command(&accepted);
        assert!(
            command.is_some_and(|c| c.contains(&format!("'{}' '{}'", args[0], args[1]))),
            "{args:?}"
        );
    }
}

#[test]
fn cli_open_on_a_pipe_prints_the_command_without_executing_it() {
    let path = support::scratch_repo("dashboard-live-open");
    let repo = adlc_core::git::discover(&path).unwrap();
    let run = "T-00000000000000000000000001";
    let st: adlc_core::state::RunState = serde_json::from_value(serde_json::json!({
        "run": run, "request": "Synthetic request", "branch": repo.branch,
        "session": "example-session", "open": 0, "status": "open", "flail": {},
        "waiting_for": "agent", "questions": [], "answers": []
    }))
    .unwrap();
    let dir = adlc_core::state::run_dir(&repo.common_dir, run);
    std::fs::create_dir_all(&dir).unwrap();
    adlc_core::state::save_atomic(&dir, &st).unwrap();
    std::fs::write(
        dir.join("log.jsonl"),
        format!(
            "{}\n",
            serde_json::json!({
                "ts": u64::MAX, "request": {"op":"start"}, "reply": {"ok":true, "step":"plan"}
            })
        ),
    )
    .unwrap();
    let out = support::command()
        .current_dir(&path)
        .args(["dashboard", "--open", "1"])
        .env("ADLC_NEXT_REPOS", "")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("'opencode' '--session' 'example-session'"),
        "{text}"
    );
    assert!(!text.contains('\u{1b}'));
}

#[test]
fn expand_keys_decode_right_and_left_arrows() {
    let mut decoder = Decoder::default();
    let keys: Vec<_> = b"\x1b[C\x1b[D\x1bOC\x1bOD"
        .iter()
        .filter_map(|byte| decoder.push(*byte))
        .collect();
    assert_eq!(keys, [Key::Right, Key::Left, Key::Right, Key::Left]);
}

#[test]
fn row_marks_show_whether_a_row_is_expanded() {
    let mut view = View::new(snapshot(vec![row(1, State::Working)]), false);
    let screen = view.draw(120, 20, plain_style());
    assert!(screen.contains("\x1b[7m>\x1b[27m |"), "{screen:?}");
    let header = screen.lines().find(|l| l.contains("Session")).unwrap();
    assert!(
        !header.contains("Request") && !header.contains("Branch"),
        "{screen:?}"
    );
    view.handle(Key::Right);
    let screen = view.draw(120, 20, plain_style());
    assert!(screen.contains("\x1b[7mv\x1b[27m |"), "{screen:?}");

    let emoji = Style {
        emoji: true,
        ..plain_style()
    };
    let screen = view.draw(120, 20, emoji);
    assert!(screen.contains("\x1b[7m▾\x1b[27m ⠋"), "{screen:?}");
    view.handle(Key::Left);
    let screen = view.draw(120, 20, emoji);
    assert!(screen.contains("\x1b[7m▸\x1b[27m ⠋"), "{screen:?}");
}

#[test]
fn selection_highlights_only_the_caret_for_collapsed_and_expanded_rows() {
    for emoji in [false, true] {
        let style = Style {
            emoji,
            ..plain_style()
        };
        let mut view = View::new(
            snapshot(vec![row(1, State::Working), row(2, State::Working)]),
            false,
        );
        for (expanded, mark) in [
            (false, if emoji { '▸' } else { '>' }),
            (true, if emoji { '▾' } else { 'v' }),
        ] {
            if expanded {
                view.handle(Key::Right);
            }
            let screen = view.draw(120, 20, style);
            let lines: Vec<_> = screen.split("\r\n").collect();
            let selected = if expanded {
                // The row's own Session cell is empty. Find its Request section by text, then
                // the row line above it.
                lines
                    .iter()
                    .position(|line| visible(line).0.contains("Request 1"))
                    .unwrap()
                    - 1
            } else {
                lines
                    .iter()
                    .position(|line| names_request(line, 1))
                    .unwrap()
            };
            assert!(
                lines[selected].starts_with(&format!("\x1b[7m{mark}\x1b[27m ")),
                "{screen:?}"
            );
            assert_eq!(screen.matches("\x1b[7m").count(), 1, "{screen:?}");
            assert!(
                !row_line(&screen, 2).unwrap().contains("\x1b[7m"),
                "{screen:?}"
            );
            if expanded {
                // The Session section sits beside its label, below the row line.
                assert!(
                    visible(lines[selected + 1])
                        .0
                        .contains("Session     Request 1"),
                    "{screen:?}"
                );
                assert!(!lines[selected + 1].contains("\x1b[7m"), "{screen:?}");
            }
        }
    }
}

#[test]
fn expand_keys_expand_collapse_and_keep_many_rows_open() {
    let mut view = sample();
    // Name rows by their branch number: a refresh can renumber them.
    let expanded = |view: &View| {
        view.dashboard
            .runs
            .iter()
            .filter(|r| view.is_expanded(r))
            .map(|r| {
                r.branch.as_deref().unwrap()["topic/".len()..]
                    .parse::<usize>()
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    view.handle(Key::Right);
    assert_eq!(expanded(&view), [1]);
    // A row stays expanded when the selection moves and on refresh.
    view.handle(Key::Down);
    view.handle(Key::Enter);
    assert_eq!(expanded(&view), [1, 2]);
    view.refresh(snapshot(view.dashboard.runs.clone()));
    assert_eq!(expanded(&view), [1, 2]);
    view.handle(Key::Left);
    assert_eq!(expanded(&view), [1]);
    view.handle(Key::Char('e'));
    assert_eq!(expanded(&view), [1, 2]);
    view.handle(Key::Char('e'));
    assert_eq!(expanded(&view), [1]);
    // `a` expands the active rows while any is collapsed. Once all of them are open, the
    // next press collapses every visible row, including Waiting row 1.
    view.handle(Key::Char('a'));
    assert_eq!(expanded(&view), [1, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    view.handle(Key::Char('a'));
    assert!(expanded(&view).is_empty());
    // `a` acts on the rows the filters show.
    view.handle(Key::Char('/'));
    type_text(&mut view, "Request 1");
    view.handle(Key::Enter);
    view.handle(Key::Char('a'));
    assert_eq!(expanded(&view), [10, 11, 12]);
    // Escape keeps its meaning: it clears the filter, not the expanded rows.
    view.handle(Key::Escape);
    assert_eq!(view.visible().len(), 12);
    assert_eq!(expanded(&view), [10, 11, 12]);
    // A run that leaves the list is forgotten.
    view.refresh(snapshot(view.dashboard.runs[1..].to_vec()));
    assert_eq!(expanded(&view), [10, 11, 12]);
}

#[test]
fn open_key_opens_expanded_or_not_and_enter_expands_first() {
    let mut view = sample();
    // `o` asks first, collapsed or not.
    assert!(matches!(ask_and_answer(&mut view, Key::Char('o'), 'y'), Action::Open(r) if r.n == 1));
    // Enter on a collapsed row expands it. Enter on an expanded row asks.
    assert!(matches!(view.handle(Key::Enter), Action::None));
    // One key answers: Enter, y or Y opens; Escape, n or N cancels.
    for (answer, opens) in [
        (Key::Char('y'), true),
        (Key::Char('Y'), true),
        (Key::Enter, true),
        (Key::Char('n'), false),
        (Key::Char('N'), false),
        (Key::Escape, false),
    ] {
        assert!(matches!(view.handle(Key::Enter), Action::None));
        let action = view.handle(answer.clone());
        assert_eq!(
            matches!(action, Action::Open(ref r) if r.n == 1),
            opens,
            "{answer:?}"
        );
        assert_eq!(
            view.message.contains("Did not open run #1."),
            !opens,
            "{answer:?}: {}",
            view.message
        );
    }
    // The question names the run. Other keys keep it open: q does not quit.
    assert!(matches!(view.handle(Key::Enter), Action::None));
    let screen = view.draw(140, 30, plain_style());
    assert!(
        screen.contains("Open #1 in example on topic/1? [Y/n]"),
        "{screen:?}"
    );
    assert!(matches!(view.handle(Key::Char('q')), Action::None));
    assert!(matches!(view.handle(Key::Char('y')), Action::Open(r) if r.n == 1));
    // A typed number opens that row with Enter or `o`, collapsed or not.
    view.handle(Key::Char('7'));
    assert!(matches!(enter_and_answer(&mut view, 'y'), Action::Open(r) if r.n == 7));
    view.handle(Key::Char('8'));
    assert!(matches!(ask_and_answer(&mut view, Key::Char('o'), 'y'), Action::Open(r) if r.n == 8));
    // A run with no session that this computer can open says so and does not ask.
    let mut closed = row(1, State::Working);
    closed.open = None;
    let mut view = View::new(snapshot(vec![closed]), false);
    assert!(matches!(view.handle(Key::Char('o')), Action::None));
    assert!(
        view.message
            .contains("Run #1 has no session that this computer can open."),
        "{}",
        view.message
    );
    assert!(matches!(view.handle(Key::Char('y')), Action::None));
    let mut view = View::new(snapshot(vec![]), false);
    assert!(matches!(view.handle(Key::Char('o')), Action::None));
    assert!(view.message.contains("press o"), "{}", view.message);
}

#[test]
fn expanded_content_shows_labelled_sections_and_linked_places() {
    let mut first = row(1, State::Working);
    first.request = format!(
        "Fix the thing in {} and see https://example.test/a/very/long/path/{}",
        "/tmp/a b/file.md",
        "x".repeat(60)
    );
    let folder = fixture_path("/work/tree with space");
    first.folder = Some(PathBuf::from(&folder));
    first.steps = vec!["build".into(); 10];
    first.step = Some(Step {
        index: 2,
        label: "P4 Build".into(),
        id: "build".into(),
    });
    first.progress = Progress { done: 2, total: 10 };
    first.questions = vec![Question {
        id: "handover-1".into(),
        text: "Retry\nor stop?".into(),
    }];
    let branch = "https://github.com/acme/widgets/tree/topic/1";
    first.branch_url = Some(branch.into());
    let mut view = View::new(snapshot(vec![first.clone()]), false);
    // Collapsed, the Session column shows the start of the request, cut.
    let screen = view.draw(80, 30, plain_style());
    assert!(!screen.contains("https://"), "{screen:?}");
    assert!(screen.contains("Fix the thing i~"), "{screen:?}");
    view.handle(Key::Enter);
    view.set_titles(
        [(
            "session-1".to_owned(),
            "Fix the thing, the full name".to_owned(),
        )]
        .into_iter()
        .collect(),
    );
    let screen = view.draw(80, 30, plain_style());
    let lines: Vec<_> = screen.split("\r\n").collect();
    let start = lines.iter().position(|l| l.starts_with("\x1b[7m")).unwrap();
    let header = lines.iter().find(|l| l.contains("Repository")).unwrap();
    let indent = header.find("Session").unwrap();
    let prefix = " ".repeat(indent);
    let detail = |label: &str, value: &str| format!("{prefix}{label:<10}  {value}");
    let continuation = " ".repeat(indent + "Session id".len() + 2);
    let url = format!("https://example.test/a/very/long/path/{}", "x".repeat(60));
    // Each section has its label on the left and its content on the right. Long content wraps
    // under the content, never under the label, and is not cut.
    let expanded: Vec<_> = lines[start + 1..start + 12].to_vec();
    assert_eq!(
        expanded,
        [
            detail("Title", "Fix the thing, the full name"),
            detail("Session", "Fix the thing in /tmp/a b/file.md and see"),
            format!("{continuation}{}", &url[..47]),
            format!("{continuation}{}", &url[47..94]),
            format!("{continuation}{}", &url[94..]),
            format!("{prefix}* Status: working in P4 Build (0s), in step for 0s"),
            detail("Asks", "Retry or stop?"),
            detail("Chat", "loading~"),
            detail("Session id", "session-1 (OpenCode)"),
            detail("Branch", branch),
            detail("Folder", &folder),
        ],
        "{screen:?}"
    );

    // On a capable terminal the folder is a file link, the branch links its
    // GitHub page and URLs in the request stay linked.
    let style = Style {
        cursor_moves: true,
        ..plain_style()
    };
    let screen = view.draw(80, 30, style);
    // On Windows, the drive is the first segment of the URL's path: `file:///C:/work/…`.
    let url = format!(
        "file://{}{}",
        if cfg!(windows) { "/" } else { "" },
        fixture_path("/work/tree%20with%20space")
    );
    for expected in [
        format!("\x1b]8;;{url}\x1b\\{folder}"),
        "\x1b]8;;https://example.test/a/very".into(),
        format!("\x1b]8;;{branch}\x1b\\{branch}\x1b]8;;\x1b\\"),
    ] {
        assert!(screen.contains(&expected), "{expected:?}: {screen:?}");
    }
    // The row has no Branch cell, so the page has a single link.
    assert_eq!(
        screen.matches(&format!("\x1b]8;;{branch}")).count(),
        1,
        "{screen:?}"
    );
    // With emoji, each section label has its emoji. Only the first location row has the pin.
    // Terminals draw some emoji, such as 🏷️, one cell wide. So on a capable terminal absolute
    // moves place the label after the emoji and the content in its column. Without moves,
    // spaces place them.
    for moves in [true, false] {
        let emoji = Style {
            emoji: true,
            cursor_moves: moves,
            ..style
        };
        let screen = view.draw(80, 30, emoji);
        let plain_lines: Vec<String> = screen.split("\r\n").map(|line| visible(line).0).collect();
        let header = plain_lines
            .iter()
            .find(|line| line.contains("Repository"))
            .unwrap();
        let indent = header.find("Session").unwrap();
        let prefix = " ".repeat(indent);
        let line = |lead: &str, label: &str, value: &str| {
            if moves {
                format!(
                    "\n{prefix}{lead}\x1b[{}G{label:<10}\x1b[{}G{value}\r\n",
                    indent + 4,
                    indent + 16
                )
            } else {
                format!("\n{prefix}{lead} {label:<10}  {value}\r\n")
            }
        };
        let folder_value = if moves {
            format!("\x1b]8;;{url}\x1b\\{folder}\x1b]8;;\x1b\\")
        } else {
            folder.clone()
        };
        for expected in [
            line("🏷️", "Title", "Fix the thing, the full name"),
            line("❓", "Asks", "Retry or stop?"),
            line("💬", "Chat", "loading…"),
            line("📍", "Session id", "session-1 (OpenCode)"),
            line("  ", "Folder", &folder_value),
        ] {
            assert!(
                screen.contains(&expected),
                "{moves}: {expected:?}: {screen:?}"
            );
        }
        let request = line("📝", "Session", "Fix the thing in /tmp/a b/file.md");
        assert!(
            screen.contains(request.trim_end_matches("\r\n")),
            "{moves}: {screen:?}"
        );
        assert!(
            screen.contains(&format!(
                "\n{prefix}{} Status: working in P4 Build (0s), in step for 0s\r\n",
                "⚙️"
            )),
            "{moves}: {screen:?}"
        );
    }
    // Without a GitHub origin, the section has no branch link.
    let mut view = View::new(
        snapshot(vec![Row {
            branch_url: None,
            run_part: None,
            placeholder: None,
            health: adlc_core::dashboard::Health::Ok,
            ..first.clone()
        }]),
        false,
    );
    view.handle(Key::Right);
    let screen = view.draw(80, 30, style);
    assert!(!screen.contains("github.com"), "{screen:?}");
    assert!(!screen.contains("Branch  "), "{screen:?}");

    // When lines run short, the extra Chat messages give way first, then Chat, Asks, the
    // location rows and Status. Session always keeps its label and a line.
    let short = Row {
        request: "Short".into(),
        ..first.clone()
    };
    let mut view = View::new(snapshot(vec![short]), false);
    view.handle(Key::Right);
    let full = view.draw(80, 30, plain_style());
    let header = full
        .split("\r\n")
        .find(|line| line.contains("Repository"))
        .unwrap();
    let indent = header.find("Session").unwrap();
    let prefix = " ".repeat(indent);
    let request_line = format!("{prefix}Session     Short");
    // Below twelve lines the keys share one line: the row's group title, header and line,
    // plus the blank prompt line and the key line, take five.
    for (height, shown) in [
        (
            11,
            vec![
                "Session",
                "Status",
                "Asks",
                "Session id",
                "Branch",
                "Folder",
            ],
        ),
        (
            10,
            vec!["Session", "Status", "Session id", "Branch", "Folder"],
        ),
        (9, vec!["Session", "Status"]),
        (8, vec!["Session", "Status"]),
    ] {
        let screen = view.draw(80, height, plain_style());
        let labels: Vec<_> = screen
            .split("\r\n")
            .filter_map(|line| line.strip_prefix(&prefix))
            .filter_map(|line| {
                if line.starts_with("* Status:") {
                    Some("Status")
                } else if line.starts_with("Session id") {
                    Some("Session id")
                } else {
                    line.split_whitespace().next()
                }
            })
            .collect();
        assert_eq!(labels, shown, "{height}: {screen:?}");
        assert!(screen.contains(&request_line), "{height}: {screen:?}");
    }

    // A run without a folder has no folder item.
    let mut view = View::new(
        snapshot(vec![Row {
            folder: None,
            ..row(1, State::Working)
        }]),
        false,
    );
    view.handle(Key::Right);
    let screen = view.draw(80, 20, plain_style());
    assert!(screen.contains("Session     Request 1"), "{screen:?}");
    assert!(!screen.contains("Folder"), "{screen:?}");
}

#[test]
fn session_column_shows_the_session_name_and_search_matches_it() {
    let mut view = sample();
    view.set_titles(
        [("session-3".to_owned(), "Dashboard rows".to_owned())]
            .into_iter()
            .collect(),
    );
    let screen = view.draw(120, 30, plain_style());
    let line = screen
        .lines()
        .find(|l| l.contains("Dashboard rows"))
        .unwrap();
    assert!(!line.contains("Request 3"), "{screen:?}");
    // Session comes right after Repository and before Phase, Started at, In step and Run time,
    // in header and row.
    let header = screen.lines().find(|l| l.contains("Session")).unwrap();
    assert!(!header.contains("Branch"), "{header:?}");
    let at = |text: &str, part: &str| {
        text.find(part)
            .unwrap_or_else(|| panic!("{part}: {text:?}"))
    };
    assert!(at(header, "Repo") < at(header, "Session"), "{header:?}");
    for part in ["Phase", "Started at", "In step", "Run time"] {
        assert!(at(header, "Session") < at(header, part), "{header:?}");
    }
    assert!(!header.contains("Cost"), "{header:?}");
    assert!(header.trim_end().ends_with("Run time"), "{header:?}");
    assert_eq!(
        at(line, "Dashboard rows"),
        at(header, "Session"),
        "{screen:?}"
    );
    // Without a name, the row shows the start of its request.
    assert!(shows(&screen, 4), "{screen:?}");
    view.handle(Key::Char('/'));
    for ch in "dashboard".chars() {
        view.handle(Key::Char(ch));
    }
    let shown: Vec<_> = view.visible().iter().map(|r| r.n).collect();
    assert_eq!(shown, [3]);
}

#[test]
fn heavy_load_warning_shows_from_100_percent_and_clears_below_80() {
    let mut view = sample();
    // Each refresh's load for each CPU, and whether the warning shows after it.
    let rows = [
        (Some(0.9), false),
        (Some(1.0), true),
        (Some(0.85), true),
        (None, false),
        (Some(1.6), true),
        (Some(0.79), false),
        (Some(0.95), false),
    ];
    for (n, (load, shown)) in rows.into_iter().enumerate() {
        let mut next = snapshot(view.dashboard.runs.clone());
        next.load = load;
        if load.is_some_and(|load| load >= 1.0) {
            next.warnings.push(dashboard::heavy_load_warning(load));
        }
        view.refresh(next);
        let heavy = view
            .dashboard
            .warnings
            .iter()
            .filter(|w| w.code == "heavy-load")
            .count();
        assert_eq!(heavy, usize::from(shown), "refresh {n} at {load:?}");
    }
}

#[test]
fn heavy_load_footer_reads_as_a_cpu_percentage() {
    let mut view = sample();
    let mut next = snapshot(view.dashboard.runs.clone());
    next.load = Some(1.6);
    next.warnings.push(dashboard::heavy_load_warning(next.load));
    view.refresh(next);
    let emoji = Style {
        emoji: true,
        ..plain_style()
    };
    let moves = Style {
        cursor_moves: true,
        ..emoji
    };
    let text = "Your machine is under heavy load (CPU at 160%). ADLC may be slower than usual.";
    // (style, the line as drawn). Terminals differ in how wide they draw ⚠️, so a capable
    // terminal moves to the text.
    for (style, line) in [
        (emoji, format!("⚠️ {text}")),
        (moves, format!("⚠️\x1b[4G{text}")),
        (plain_style(), format!("Warning: {text}")),
    ] {
        let screen = view.draw(120, 30, style);
        assert!(screen.split("\r\n").any(|l| l == line), "{screen:?}");
    }
}

/// The text of the last agent message in a drawn Chat section: the wrapped lines from its
/// first line, joined. Each line starts at `column`.
fn agent_text(screen: &str, column: usize) -> String {
    let lines: Vec<String> = screen.split("\r\n").map(|line| visible(line).0).collect();
    let start = lines
        .iter()
        .rposition(|line| line.contains("Agent  "))
        .expect("agent line");
    let mut parts = vec![lines[start][column..].to_owned()];
    for line in &lines[start + 1..] {
        let rest = &line[column.min(line.len())..];
        if !line[..column.min(line.len())].trim().is_empty() || rest.contains("characters") {
            break;
        }
        parts.push(rest.to_owned());
    }
    parts.join(" ")
}

#[test]
fn chat_shows_the_last_messages_in_columns() {
    let run = row(1, State::Working);
    let mut dashboard = snapshot(vec![run.clone()]);
    dashboard.now = 3_600_000;
    let at = |minutes: u64| 3_600_000 - minutes * 60_000;
    let long = format!("Start {}end.", "word ".repeat(60));
    let messages = vec![
        Message {
            speaker: Speaker::You,
            at: at(40),
            text: "first question".into(),
        },
        Message {
            speaker: Speaker::Agent,
            at: at(30),
            text: "first answer".into(),
        },
        Message {
            speaker: Speaker::You,
            at: at(12),
            text: "ETA?".into(),
        },
        Message {
            speaker: Speaker::Agent,
            at: at(11),
            text: long.clone(),
        },
    ];
    let mut view = View::new(dashboard, false);
    view.handle(Key::Right);
    assert_eq!(view.chat_rows().len(), 1);
    view.set_chat(
        &run,
        Chat {
            messages: messages.clone(),
        },
    );

    // Closed, Chat shows the last two messages: speaker, age and text in columns. The agent's
    // long message keeps its start and its end, and a line says how long it is.
    let screen = view.draw(100, 30, plain_style());
    let header = screen
        .split("\r\n")
        .map(|line| visible(line).0)
        .find(|line| line.contains("Repository"))
        .unwrap();
    let indent = header.find("Session").unwrap();
    let prefix = " ".repeat(indent);
    let content_col = indent + "Session id".len() + 2;
    let chat = |label: &str, value: &str| format!("{prefix}{label:<10}  {value}");
    assert!(
        screen.contains(&format!(
            "\n{}\r\n{}Agent  11m ago  Start word",
            chat("Chat >", "You    12m ago  ETA?"),
            " ".repeat(content_col)
        )),
        "{screen:?}"
    );
    assert!(!screen.contains("first question"), "{screen:?}");
    let column = content_col + "Agent".len() + 2 + "11m ago".len() + 2;
    assert_eq!(
        agent_text(&screen, column),
        chat::cut_middle(&long, chat::SHOWN, '~')
    );
    assert!(agent_text(&screen, column).ends_with("word end."));
    assert!(
        screen.contains(&format!("\n{:column$}{} characters\r\n", "", long.len())),
        "{screen:?}"
    );

    // Right opens Chat: four messages, and the agent's message shows more of its text.
    view.handle(Key::Right);
    let screen = view.draw(100, 40, plain_style());
    assert!(
        screen.contains(&format!(
            "\n{}\r\n",
            chat("Chat v", "You    40m ago  first question")
        )),
        "{screen:?}"
    );
    assert!(
        screen.contains("Agent  30m ago  first answer"),
        "{screen:?}"
    );
    let column = content_col + "Agent".len() + 2 + "40m ago".len() + 2;
    assert_eq!(
        agent_text(&screen, column),
        chat::cut_middle(&long, chat::SHOWN_OPEN, '~')
    );
    // Left closes Chat, then collapses the row.
    view.handle(Key::Left);
    assert!(view.draw(100, 30, plain_style()).contains("Chat >"));
    view.handle(Key::Left);
    assert!(!view.is_expanded(&run));
}

#[test]
fn m_sends_one_message_to_the_runs_it_can_reach_and_names_the_rest() {
    let mut waiting = row(1, State::Waiting);
    waiting.status = RunStatus::Open;
    let working = row(2, State::Working);
    let claude = Row {
        harness: Some(adlc_core::claude_code::HARNESS),
        ..row(3, State::Working)
    };
    let finished = Row {
        status: RunStatus::Finished,
        ..row(4, State::Done)
    };
    let mut unsafe_id = row(5, State::Working);
    unsafe_id.session.open = "not a plain id".into();
    let rows = vec![waiting, working, claude, finished, unsafe_id];

    // A current run that cannot take a message says why.
    let mut view = View::new(snapshot(rows.clone()), true);
    view.handle(Key::Char('m'));
    assert_eq!(
        view.message,
        "No message to send: #1 waits for your answer, so open it with o."
    );

    // Selected runs: one prompt for the runs it can reach. The rest are named in the result.
    for _ in 0..5 {
        view.handle(Key::Char(' '));
    }
    view.handle(Key::Char('m'));
    let screen = view.draw(120, 30, plain_style());
    assert!(screen.contains("\r\nMessage run #2: \r\n"), "{screen:?}");
    // An empty message is not sent.
    view.handle(Key::Enter);
    let screen = view.draw(120, 30, plain_style());
    assert!(
        screen.contains("\r\nType a message, or press Esc. Message run #2: \r\n"),
        "{screen:?}"
    );
    // Letters are text here: q does not quit.
    assert!(
        type_text(&mut view, "ETA? q")
            .iter()
            .all(|a| matches!(a, Action::None))
    );
    match view.handle(Key::Enter) {
        Action::Message {
            rows,
            text,
            skipped,
        } => {
            assert_eq!(rows.iter().map(|r| r.n).collect::<Vec<_>>(), [2]);
            assert_eq!(text, "ETA? q");
            assert_eq!(
                skipped,
                [
                    "#1 waits for your answer, so open it with o",
                    "#3 runs in Claude Code",
                    "#4 is not open",
                    "#5 has no session to reach",
                ]
            );
        }
        other => panic!("{other:?}"),
    }
    // A sent message clears the selection.
    assert!(view.visible().iter().all(|r| !view.is_selected(r)));

    // Escape sends nothing.
    let mut view = View::new(snapshot(vec![row(2, State::Working)]), true);
    view.handle(Key::Char('m'));
    type_text(&mut view, "never");
    assert!(matches!(view.handle(Key::Escape), Action::None));
    assert_eq!(view.message, "Sent no message.");
}

#[test]
fn s_exports_to_a_prefilled_path_or_a_folder_and_asks_before_it_overwrites() {
    let home = support::scratch_repo("dashboard-export-home");
    let home = home.to_path_buf();
    let stamp = "1224-0930";
    let title = "PR #42 · Add a dark mode toggle to settings";
    let first = row(1, State::Working);
    let second = row(2, State::Working);
    let mut no_session = row(3, State::Working);
    no_session.session.open = String::new();
    let view_with = |rows: Vec<Row>| {
        let mut view = View::new(snapshot(rows), true);
        view.set_export_base(Some(home.clone()), Some(stamp.into()));
        view.set_titles(
            [("session-1".to_owned(), title.to_owned())]
                .into_iter()
                .collect(),
        );
        view
    };
    let name = adlc_core::dashboard::export::file_name(Some(title), &first.run, stamp);
    assert!(name.starts_with("adlc-pr-42-add-a-dark-mode"), "{name}");
    assert!(name.ends_with("-1224-0930.json"), "{name}");

    // One run: the path is prefilled with the home folder and a name from the title.
    let mut view = view_with(vec![first.clone(), second.clone(), no_session.clone()]);
    view.handle(Key::Char('s'));
    let screen = view.draw(140, 30, plain_style());
    assert!(
        screen.contains(&format!("\r\nExport run #1 to: ~/{name}\r\n")),
        "{screen:?}"
    );
    match view.handle(Key::Enter) {
        Action::Export {
            files, overwrite, ..
        } => {
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].0.n, 1);
            assert_eq!(files[0].1, home.join(&name));
            assert!(!overwrite);
        }
        other => panic!("{other:?}"),
    }

    // A file that appears at the typed path needs a yes. Any other key keeps it.
    view.handle(Key::Char('s'));
    std::fs::write(home.join(&name), "{}").unwrap();
    assert!(matches!(view.handle(Key::Enter), Action::None));
    let screen = view.draw(140, 30, plain_style());
    assert!(
        screen.contains(&format!("\r\nFile exists. Overwrite ~/{name}? [y/N]\r\n")),
        "{screen:?}"
    );
    assert!(matches!(view.handle(Key::Char('n')), Action::None));
    let screen = view.draw(140, 30, plain_style());
    assert!(
        screen.contains(&format!(
            "\r\nKept the file. Type another name. Export run #1 to: ~/{name}\r\n"
        )),
        "{screen:?}"
    );
    view.handle(Key::Enter);
    assert!(matches!(
        view.handle(Key::Char('y')),
        Action::Export {
            overwrite: true,
            ..
        }
    ));
    // The next prefilled name does not take the existing file.
    view.handle(Key::Char('s'));
    let screen = view.draw(140, 30, plain_style());
    let stem = name.strip_suffix(".json").unwrap();
    assert!(
        screen.contains(&format!("Export run #1 to: ~/{stem}-2.json\r\n")),
        "{screen:?}"
    );
    view.handle(Key::Escape);
    assert_eq!(view.message, "Exported nothing.");

    // Many runs: the prompt asks for a folder, and each run gets its own name. A run with no
    // session is skipped. A path that is not a folder keeps the prompt open.
    for _ in 0..3 {
        view.handle(Key::Char(' '));
    }
    view.handle(Key::Char('s'));
    let screen = view.draw(140, 30, plain_style());
    assert!(
        screen.contains("\r\nExport 2 runs to folder: ~/\r\n"),
        "{screen:?}"
    );
    type_text(&mut view, "missing");
    assert!(matches!(view.handle(Key::Enter), Action::None));
    let screen = view.draw(140, 30, plain_style());
    assert!(
        screen.contains(
            "~/missing is not a folder. Type another. Export 2 runs to folder: ~/missing"
        ),
        "{screen:?}"
    );
    for _ in 0.."missing".len() {
        view.handle(Key::Backspace);
    }
    match view.handle(Key::Enter) {
        Action::Export { files, skipped, .. } => {
            let names: Vec<_> = files
                .iter()
                .map(|(row, path)| (row.n, path.parent().unwrap().to_path_buf()))
                .collect();
            assert_eq!(names, [(1, home.clone()), (2, home.clone())]);
            assert_ne!(
                files[0].1,
                home.join(&name),
                "an existing file is not reused"
            );
            assert!(
                files[1]
                    .1
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains("t-0000")
            );
            assert_eq!(skipped, ["#3 has no session"]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn n_starts_a_request_in_the_current_repository_and_shows_it_until_the_run_appears() {
    // With no current row, n says what it needs.
    let mut view = View::new(snapshot(vec![]), false);
    view.handle(Key::Char('n'));
    assert_eq!(
        view.message,
        "Move to a run first: the new request runs in its repository."
    );

    let first = row(1, State::Working);
    let mut view = View::new(snapshot(vec![first.clone()]), false);
    view.handle(Key::Char('n'));
    // The command is part of the prompt; a terminal with dim text dims it.
    let screen = view.draw(120, 30, plain_style());
    assert!(
        screen.contains("\r\nNew request in example: /adlc-next \r\n"),
        "{screen:?}"
    );
    let bold = Style {
        bold: true,
        ..plain_style()
    };
    let screen = view.draw(120, 30, bold);
    assert!(
        screen.contains("New request in example: \x1b[2m/adlc-next \x1b[0m"),
        "{screen:?}"
    );
    view.handle(Key::Enter);
    assert_eq!(view.message, "Type the request, or press Esc.");
    type_text(&mut view, "add a button");
    let key = match view.handle(Key::Enter) {
        Action::NewRequest {
            key,
            common_dir,
            text,
        } => {
            assert_eq!(common_dir, first.common_dir);
            assert_eq!(text, "add a button");
            key
        }
        other => panic!("{other:?}"),
    };
    // Until ADLC records the run, a placeholder row shows the request. It takes no number,
    // so the saved runs keep theirs.
    let screen = view.draw(120, 30, plain_style());
    let placeholder = screen
        .lines()
        .find(|line| line.contains("add a button"))
        .expect("placeholder row");
    assert!(placeholder.contains("sending~"), "{screen:?}");
    assert!(
        placeholder.starts_with("> >     example"),
        "{placeholder:?}"
    );
    assert!(
        visible(row_line(&screen, 1).unwrap())
            .0
            .contains("| 1   example"),
        "{screen:?}"
    );
    view.request_sent(key, Ok(("s9".into(), PathBuf::from("/example"))));
    let screen = view.draw(120, 30, plain_style());
    assert!(screen.contains("waiting for ADLC~"), "{screen:?}");
    // The real run replaces the placeholder once its session is known.
    let mut started = row(2, State::Working);
    started.request = "add a button".into();
    started.session.open = "s9".into();
    view.refresh(snapshot(vec![first.clone(), started]));
    let screen = view.draw(120, 30, plain_style());
    assert!(!screen.contains("waiting for ADLC"), "{screen:?}");
    assert_eq!(screen.matches("add a button").count(), 1, "{screen:?}");

    // A request that fails to send leaves no row, and the result says why.
    view.handle(Key::Char('n'));
    type_text(&mut view, "second");
    let key = match view.handle(Key::Enter) {
        Action::NewRequest { key, .. } => key,
        other => panic!("{other:?}"),
    };
    assert!(view.draw(160, 30, plain_style()).contains("second"));
    view.request_sent(key, Err("the OpenCode server did not answer".into()));
    let screen = view.draw(160, 30, plain_style());
    assert!(
        screen.contains("Did not start the request: the OpenCode server did not answer."),
        "{screen:?}"
    );
    assert!(!screen.contains("second"), "{screen:?}");
}

#[test]
fn working_rows_spin_in_the_live_view_and_other_rows_stay_still() {
    let rows = vec![row(1, State::Waiting), row(2, State::Working)];
    let ascii = plain_style();
    let emoji = Style {
        emoji: true,
        ..plain_style()
    };
    let mut view = View::new(snapshot(rows.clone()), false);
    // (frame, the working row's symbol with emoji, in ASCII mode). The frames repeat.
    for (frame, braille, plain) in [
        (0, "⠋", "|"),
        (1, "⠙", "/"),
        (2, "⠹", "-"),
        (3, "⠸", "\\"),
        (4, "⠼", "|"),
        (9, "⠏", "/"),
        (10, "⠋", "-"),
    ] {
        // A visible working row asks for a redraw on each frame.
        assert!(view.set_spinner(frame), "{frame}");
        for (style, symbol, waiting) in [(emoji, braille, "🙋"), (ascii, plain, "?")] {
            let screen = view.draw(120, 30, style);
            // The symbol is the second word, after the expand mark.
            let word = |n| {
                let line = visible(row_line(&screen, n).unwrap()).0;
                line.split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned()
            };
            assert_eq!(word(2), symbol, "{frame}: {screen:?}");
            assert_eq!(word(1), waiting, "{frame}: {screen:?}");
        }
    }
    // With no working row in view, the spinner needs no redraw.
    let mut view = View::new(snapshot(vec![row(1, State::Waiting)]), false);
    assert!(!view.set_spinner(1));
    // Table output keeps the fixed working symbol.
    let text = adlc_core::dashboard::plain(&snapshot(rows));
    assert!(text.contains("⚙️"), "{text}");
}

#[test]
fn key_lines_put_each_key_in_the_column_of_the_key_above() {
    let starts = |line: &str| {
        let plain = visible(line).0;
        let mut starts = vec![adlc_core::dashboard::width::display_width(&plain[..6])];
        let mut from = 6;
        while let Some(at) = plain[from..].find(" | ") {
            let next = from + at + " | ".len();
            starts.push(adlc_core::dashboard::width::display_width(&plain[..next]));
            from = next;
        }
        starts
    };
    let emoji_moves = Style {
        emoji: true,
        cursor_moves: true,
        ..plain_style()
    };
    let dim = Style {
        color: true,
        bold: true,
        emoji: false,
        cursor_moves: false,
    };
    for (style, cols) in [
        (plain_style(), 200),
        (emoji_moves, 200),
        (dim, 200),
        (plain_style(), 40),
    ] {
        for selected in [false, true] {
            let mut view = sample();
            if selected {
                for _ in 0..3 {
                    view.handle(Key::Char(' '));
                }
            }
            let screen = view.draw(cols, 30, style);
            let lines: Vec<_> = screen.split("\r\n").collect();
            let view_line = &visible(lines[lines.len() - 2]).0;
            let adlc_line = &visible(lines[lines.len() - 1]).0;
            let view_starts = starts(lines[lines.len() - 2]);
            let adlc_starts = starts(lines[lines.len() - 1]);
            assert!(!adlc_starts.is_empty(), "{screen:?}");
            for (index, column) in adlc_starts.iter().enumerate() {
                assert_eq!(
                    *column, view_starts[index],
                    "{cols} {style:?} selected={selected}: {view_line:?} {adlc_line:?} {view_starts:?} {adlc_starts:?}: {screen:?}"
                );
            }
            if cols == 40 {
                assert!(!view_line.contains(" open"), "{screen:?}");
                assert!(
                    !adlc_line.contains(" stop") && !adlc_line.contains(" message"),
                    "{screen:?}"
                );
            } else {
                assert!(view_line.contains(" open"), "{screen:?}");
                assert!(
                    adlc_line.contains(" stop") || adlc_line.contains(" message"),
                    "{screen:?}"
                );
            }
        }
    }
}

#[test]
fn an_expanded_run_is_followed_by_a_blank_line_inside_its_group() {
    let rows: Vec<_> = (1..=3).map(|n| row(n, State::Working)).collect();
    for expanded in [Some(0), Some(1), Some(2), None] {
        let mut view = View::new(snapshot(rows.clone()), false);
        if let Some(index) = expanded {
            for _ in 0..index {
                view.handle(Key::Down);
            }
            view.handle(Key::Right);
        }
        let screen = view.draw(100, 30, plain_style());
        let lines: Vec<String> = screen.split("\r\n").map(|line| visible(line).0).collect();
        let rows: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.contains("example") && !line.starts_with(' '))
            .map(|(index, _)| index)
            .collect();
        assert_eq!(rows.len(), 3, "{expanded:?}: {screen:?}");
        match expanded {
            Some(index) if index + 1 < 3 => {
                let next = rows[index + 1];
                assert!(lines[next - 1].is_empty(), "{index}: {screen:?}");
                assert!(!lines[next - 2].is_empty(), "{index}: {screen:?}");
            }
            Some(index) => {
                let row = rows[index];
                let after = lines[row + 1..]
                    .iter()
                    .position(|line| !line.starts_with(' '))
                    .map(|offset| row + 1 + offset)
                    .unwrap();
                assert!(lines[after].is_empty(), "{index}: {screen:?}");
                assert!(!lines[after + 1].is_empty(), "{index}: {screen:?}");
            }
            None => {
                assert_eq!(rows[1], rows[0] + 1, "{screen:?}");
                assert_eq!(rows[2], rows[1] + 1, "{screen:?}");
            }
        }
    }
}

#[test]
fn the_count_line_shows_counts_and_no_older_hidden_hint() {
    let count = |view: &mut View| {
        let screen = view.draw(120, 30, plain_style());
        let lines: Vec<_> = screen.split("\r\n").collect();
        lines[lines.len() - 3].to_owned()
    };
    let view = |all: bool| {
        let mut dashboard = snapshot(
            (1..=12)
                .map(|n| {
                    row(
                        n,
                        if n <= 2 {
                            State::Waiting
                        } else {
                            State::Working
                        },
                    )
                })
                .collect(),
        );
        dashboard.hidden = Hidden {
            done: 90,
            stopped: 6,
            abandoned: 0,
        };
        View::new(dashboard, all)
    };
    let mut plain = view(false);
    let line = count(&mut plain);
    assert_eq!(line, "12 runs");
    assert!(
        !line.contains("older hidden") && !line.contains("96"),
        "{line:?}"
    );

    plain.handle(Key::Char('/'));
    type_text(&mut plain, "topic/1");
    plain.handle(Key::Enter);
    let line = count(&mut plain);
    assert_eq!(line, "4 of 12 runs | Esc clears", "{line:?}");
    assert!(
        !line.contains("older hidden") && !line.contains("96"),
        "{line:?}"
    );

    let mut selected = view(false);
    selected.handle(Key::Char(' '));
    let line = count(&mut selected);
    assert_eq!(line, "12 runs, 1 selected | Esc clears", "{line:?}");
    assert!(
        !line.contains("older hidden") && !line.contains("96"),
        "{line:?}"
    );

    let mut all = view(true);
    let line = count(&mut all);
    assert_eq!(line, "12 runs | A hides older runs", "{line:?}");
    all.handle(Key::Char('A'));
    let line = count(&mut all);
    assert_eq!(line, "12 runs", "{line:?}");
}

#[test]
fn an_expanded_run_shows_its_status_below_the_request() {
    const MINUTE: u64 = 60_000;
    const NOW: u64 = 10_000_000;
    for state in [
        State::Working,
        State::Idle,
        State::Stalled,
        State::Failed,
        State::Stopped,
        State::Waiting,
        State::Done,
    ] {
        for emoji in [false, true] {
            let style = Style {
                emoji,
                ..plain_style()
            };
            let mut run = row(1, state);
            run.status = match state {
                State::Done => RunStatus::Finished,
                State::Stopped => RunStatus::Stopped,
                _ => RunStatus::Open,
            };
            run.request = "Fix this thing".into();
            run.folder = None;
            run.branch = None;
            run.branch_url = None;
            run.steps = vec!["build".into()];
            run.step = Some(Step {
                index: 0,
                label: "P4 Build".into(),
                id: "build".into(),
            });
            run.progress = Progress { done: 0, total: 1 };
            run.times.started = if state == State::Done {
                NOW - 90 * MINUTE
            } else {
                NOW - 125 * MINUTE
            };
            run.times.step_since = NOW - 41 * MINUTE;
            run.times.last_event = NOW;
            run.times.waiting_since = None;
            run.times.finished = (state == State::Done).then_some(NOW);
            run.times.stopped = (state == State::Stopped).then_some(NOW);
            let mut dashboard = snapshot(vec![run]);
            dashboard.now = NOW;
            let mut view = View::new(dashboard, false);
            view.handle(Key::Right);
            let screen = view.draw(120, 40, style);
            let lines: Vec<String> = screen.split("\r\n").map(|line| visible(line).0).collect();
            let request = lines
                .iter()
                .position(|line| line.contains("Fix this thing"))
                .unwrap();
            let symbol = render::state_symbol(state, emoji);
            let expected = if state == State::Done {
                format!("{symbol} Status: done (1h 30m)")
            } else {
                format!(
                    "{symbol} Status: {} in P4 Build (2h 5m), in step for 41m",
                    state.name()
                )
            };
            assert_eq!(
                lines[request + 1].trim_start(),
                expected,
                "{state:?} emoji={emoji}: {screen:?}"
            );
            if state == State::Done {
                assert!(!lines[request + 1].contains("in step for"), "{screen:?}");
            }
        }
    }

    // A gone session leaves out the time in step.
    let mut gone = row(1, State::Working);
    gone.request = "Fix this thing".into();
    gone.steps = vec!["build".into()];
    gone.step = Some(Step {
        index: 0,
        label: "P4 Build".into(),
        id: "build".into(),
    });
    gone.progress = Progress { done: 0, total: 1 };
    gone.times.started = NOW - 125 * MINUTE;
    gone.times.step_since = NOW - 41 * MINUTE;
    gone.times.last_event = NOW;
    gone.session.gone = Some(true);
    let mut dashboard = snapshot(vec![gone]);
    dashboard.now = NOW;
    let mut view = View::new(dashboard, false);
    view.handle(Key::Right);
    let screen = view.draw(120, 40, plain_style());
    assert!(
        screen.contains("* Status: working in P4 Build (2h 5m)\r\n"),
        "{screen:?}"
    );
    assert!(!screen.contains("in step for"), "{screen:?}");

    // A run with no phase, and a request not yet saved, show no Status line.
    let mut no_phase = row(1, State::Working);
    no_phase.request = "Fix this thing".into();
    let mut view = View::new(snapshot(vec![no_phase]), false);
    view.handle(Key::Right);
    assert!(!view.draw(120, 30, plain_style()).contains("Status:"));
    let mut placeholder = row(1, State::Working);
    placeholder.placeholder = Some("sending…".into());
    placeholder.steps = vec!["build".into()];
    placeholder.step = Some(Step {
        index: 0,
        label: "P4 Build".into(),
        id: "build".into(),
    });
    let mut view = View::new(snapshot(vec![placeholder]), false);
    view.handle(Key::Right);
    assert!(!view.draw(120, 30, plain_style()).contains("Status:"));
}

#[test]
fn an_expanded_run_leaves_out_the_tokens_row_and_keeps_its_places() {
    for tokens in [None, Some(1_234_567)] {
        for emoji in [false, true] {
            let mut run = row(1, State::Working);
            run.session.tokens = tokens;
            run.branch_url = Some("https://github.com/acme/widgets/tree/topic/1".into());
            let mut view = View::new(snapshot(vec![run]), false);
            view.handle(Key::Right);
            let style = Style {
                emoji,
                ..plain_style()
            };
            let screen = view.draw(120, 40, style);
            assert!(!screen.contains("Tokens"), "{screen:?}");
            if let Some(tokens) = tokens {
                assert!(!screen.contains(&tokens.to_string()), "{screen:?}");
                assert!(!screen.contains("1,234,567"), "{screen:?}");
            }
            let session_id = screen.find("Session id").unwrap();
            let branch = screen.find("Branch").unwrap();
            let folder = screen.find("Folder").unwrap();
            assert!(session_id < branch && branch < folder, "{screen:?}");
        }
    }
}

#[test]
fn a_expands_active_runs_and_only_the_cursor_section_of_failed_and_stopped() {
    let states = [
        State::Waiting,
        State::Stalled,
        State::Failed,
        State::Starting,
        State::Working,
        State::Idle,
        State::Stopped,
        State::Done,
        State::Abandoned,
    ];
    let rows: Vec<_> = states
        .iter()
        .enumerate()
        .map(|(index, state)| row(index + 1, *state))
        .collect();
    let expanded = |view: &View| {
        view.dashboard
            .runs
            .iter()
            .filter(|run| view.is_expanded(run))
            .map(|run| run.n)
            .collect::<Vec<_>>()
    };
    let a = |view: &View| {
        view.key_items()
            .0
            .into_iter()
            .find(|item| item.key == "a")
            .unwrap()
    };
    for cursor in 1..=9 {
        let mut view = View::new(snapshot(rows.clone()), true);
        for _ in 0..cursor - 1 {
            view.handle(Key::Down);
        }
        assert_eq!(view.current().unwrap().n, cursor);
        let expected: Vec<_> = match cursor {
            2 | 3 => vec![2, 3, 4, 5, 6],
            7 => vec![4, 5, 6, 7],
            _ => vec![4, 5, 6],
        };
        let item = a(&view);
        assert_eq!(item.name, "expand", "{cursor}");
        assert!(item.on, "{cursor}");
        view.handle(Key::Char('a'));
        assert_eq!(
            expanded(&view),
            expected,
            "cursor {cursor}: {}",
            view.message
        );
        let item = a(&view);
        assert_eq!(item.name, "collapse", "cursor {cursor}");
        assert!(item.on, "cursor {cursor}");
        view.handle(Key::Char('a'));
        assert!(expanded(&view).is_empty(), "cursor {cursor}");
        let item = a(&view);
        assert_eq!(item.name, "expand", "cursor {cursor}");
    }

    // Right, e and Enter still open a run that `a` leaves closed.
    let mut view = View::new(snapshot(rows.clone()), true);
    view.handle(Key::Right);
    assert_eq!(expanded(&view), [1]);
    view.handle(Key::Left);
    assert!(expanded(&view).is_empty());
    view.handle(Key::Char('e'));
    assert_eq!(expanded(&view), [1]);
    view.handle(Key::Char('e'));
    assert!(expanded(&view).is_empty());
    view.handle(Key::Enter);
    assert_eq!(expanded(&view), [1]);

    // With no active, Stalled or Stopped run, `a` says which keys still open a row.
    let mut view = View::new(
        snapshot(vec![row(1, State::Waiting), row(2, State::Done)]),
        true,
    );
    view.handle(Key::Char('a'));
    assert!(expanded(&view).is_empty());
    assert!(view.message.contains("Right"), "{}", view.message);
    assert!(view.message.contains("e or Right"), "{}", view.message);
    let item = a(&view);
    assert_eq!(item.name, "expand");
    assert!(!item.on);
}

#[test]
fn an_expanded_run_starts_its_details_in_the_session_column() {
    let mut run = row(1, State::Working);
    run.harness = None;
    run.request = "Fix this thing".into();
    run.questions = vec![Question {
        id: "question-1".into(),
        text: "Which one?".into(),
    }];
    run.steps = vec!["build".into(); 10];
    run.step = Some(Step {
        index: 2,
        label: "P4 Build".into(),
        id: "build".into(),
    });
    run.progress = Progress { done: 2, total: 10 };
    run.branch_url = Some("https://github.com/acme/widgets/tree/topic/1".into());
    run.folder = Some(PathBuf::from("/example"));
    for cols in [140, 80, 48] {
        for emoji in [false, true] {
            for cursor_moves in [false, true] {
                let style = Style {
                    color: false,
                    bold: false,
                    emoji,
                    cursor_moves,
                };
                let mut view = View::new(snapshot(vec![run.clone()]), false);
                view.set_titles(
                    [("session-1".to_owned(), "The full title".to_owned())]
                        .into_iter()
                        .collect(),
                );
                view.handle(Key::Right);
                let screen = view.draw(cols, 40, style);
                let lines: Vec<String> = screen.split("\r\n").map(|line| visible(line).0).collect();
                let header_index = lines
                    .iter()
                    .position(|line| line.contains("Repo") && line.contains("Sessi"))
                    .unwrap_or_else(|| panic!("{cols} {style:?}: {screen:?}"));
                let session_indent = lines[header_index]
                    .find("Sessi")
                    .unwrap_or_else(|| panic!("{cols} {style:?}: {screen:?}"));
                let emoji_cells = if emoji { 3 } else { 0 };
                let details_cells = session_indent + emoji_cells + 10 + 2;
                let expected = if cols.saturating_sub(details_cells) < 24 {
                    6
                } else {
                    session_indent
                };
                if cols == 48 {
                    assert_eq!(expected, 6, "{screen:?}");
                } else {
                    assert_eq!(expected, session_indent, "{screen:?}");
                    assert_ne!(expected, 6, "{screen:?}");
                }
                let prefix = " ".repeat(expected);
                let details: Vec<&String> = lines[header_index + 2..]
                    .iter()
                    .take_while(|line| !line.is_empty())
                    .collect();
                assert!(!details.is_empty(), "{screen:?}");
                assert!(
                    details.iter().all(|line| line.starts_with(&prefix)),
                    "{screen:?}"
                );
                assert!(
                    details.iter().all(|line| !line.contains("Request")),
                    "{screen:?}"
                );
                for label in [
                    "Title",
                    "Status:",
                    "Asks",
                    "Chat",
                    "Session id",
                    "Branch",
                    "Folder",
                ] {
                    assert!(
                        details.iter().any(|line| line.contains(label)),
                        "{cols} {style:?} {label}: {screen:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn an_expanded_run_leaves_its_session_cell_empty() {
    for title in [None, Some("Named session")] {
        for stopped in [false, true] {
            for expanded in [false, true] {
                let mut run = row(
                    1,
                    if stopped {
                        State::Stopped
                    } else {
                        State::Working
                    },
                );
                if stopped {
                    run.status = RunStatus::Stopped;
                    run.times.stopped = Some(100);
                }
                run.steps = vec!["build".into()];
                run.step = Some(Step {
                    index: 0,
                    label: "P4 Build".into(),
                    id: "build".into(),
                });
                run.progress = Progress { done: 0, total: 1 };
                let mut view = View::new(snapshot(vec![run]), false);
                if let Some(title) = title {
                    view.set_titles(
                        [("session-1".to_owned(), title.to_owned())]
                            .into_iter()
                            .collect(),
                    );
                }
                if expanded {
                    view.handle(Key::Right);
                }
                let screen = view.draw(120, 30, plain_style());
                let lines: Vec<String> = screen.split("\r\n").map(|line| visible(line).0).collect();
                let row_index = lines
                    .iter()
                    .position(|line| line.starts_with('>') || line.starts_with('v'))
                    .unwrap();
                let row_line = &lines[row_index];
                assert!(
                    row_line.split_whitespace().any(|word| word == "1"),
                    "{screen:?}"
                );
                assert!(row_line.contains("example"), "{screen:?}");
                if stopped {
                    assert!(row_line.contains("stopped"), "{screen:?}");
                } else {
                    assert!(
                        row_line.contains("0%") && row_line.contains("P4 Build"),
                        "{screen:?}"
                    );
                }
                let session = title.unwrap_or("Request 1");
                if expanded {
                    assert!(!row_line.contains(session), "{screen:?}");
                    assert!(
                        lines[row_index + 1..]
                            .iter()
                            .any(|line| line.contains("Request 1")),
                        "{screen:?}"
                    );
                } else {
                    assert!(row_line.contains(session), "{screen:?}");
                }
            }
        }
    }
}

#[test]
fn the_session_id_row_names_the_harness_and_colours_only_its_name() {
    let coloured = Style {
        color: true,
        bold: false,
        emoji: false,
        cursor_moves: false,
    };
    let plain = plain_style();
    let cases: [(Option<&'static str>, Option<&str>, Option<&str>); 3] = [
        (
            Some(adlc_core::claude_code::HARNESS),
            Some("Claude"),
            Some("35"),
        ),
        (Some("opencode"), Some("OpenCode"), Some("36")),
        (None, None, None),
    ];
    for style in [coloured, plain] {
        for (harness, name, code) in cases {
            let mut run = row(1, State::Working);
            run.harness = harness;
            run.session.open = "8dcd1234".into();
            let mut view = View::new(snapshot(vec![run]), false);
            view.handle(Key::Right);
            let screen = view.draw(120, 30, style);
            let line = screen
                .split("\r\n")
                .find(|line| line.contains("Session id"))
                .unwrap();
            match (name, code) {
                (Some(name), Some(code)) => {
                    if style.color {
                        assert!(
                            line.contains(&format!(
                                "\x1b[0m  8dcd1234 (\x1b[{code}m{name}\x1b[0m)"
                            )),
                            "{harness:?}: {line:?}"
                        );
                        assert!(!line.contains("\x1b[35m8dcd"), "{line:?}");
                        assert!(!line.contains("\x1b[36m8dcd"), "{line:?}");
                    } else {
                        assert!(line.contains(&format!("8dcd1234 ({name})")), "{line:?}");
                        assert!(!line.contains('\x1b'), "{line:?}");
                    }
                }
                _ => {
                    assert!(line.contains("8dcd1234"), "{line:?}");
                    assert!(
                        !line.contains("Claude") && !line.contains("OpenCode"),
                        "{line:?}"
                    );
                    assert!(!line.contains('('), "{line:?}");
                }
            }
        }
    }
}

#[test]
fn chat_ages_keep_a_steady_width() {
    const NOW: u64 = 10_000_000;
    const MINUTE: u64 = 60_000;
    let run = row(1, State::Working);
    let ages = [
        ("5s", 5_000),
        ("59s", 59_000),
        ("1m", MINUTE),
        ("9m", 9 * MINUTE),
        ("12m", 12 * MINUTE),
        ("59m", 59 * MINUTE),
    ];
    let text_column = |view: &mut View, style: Style, text: &str| {
        let screen = view.draw(120, 30, style);
        let lines: Vec<String> = screen.split("\r\n").map(|line| visible(line).0).collect();
        let line = lines
            .iter()
            .find(|line| line.contains(text))
            .unwrap_or_else(|| panic!("missing {text:?}: {screen:?}"));
        let at = line.find(text).unwrap();
        adlc_core::dashboard::width::display_width(&line[..at])
    };
    let set_chat = |view: &mut View, messages: Vec<Message>| {
        view.set_chat(&run, Chat { messages });
    };
    for emoji in [false, true] {
        let style = Style {
            emoji,
            ..plain_style()
        };
        let mut dashboard = snapshot(vec![run.clone()]);
        dashboard.now = NOW;
        let mut view = View::new(dashboard, false);
        view.handle(Key::Right);
        let mut short_one = 0;
        for count in [1, 2] {
            let mut column = None;
            for (_, age) in ages {
                let at = NOW - age;
                let messages = if count == 1 {
                    vec![Message {
                        speaker: Speaker::You,
                        at,
                        text: "hello".into(),
                    }]
                } else {
                    vec![
                        Message {
                            speaker: Speaker::You,
                            at,
                            text: "hello".into(),
                        },
                        Message {
                            speaker: Speaker::Agent,
                            at,
                            text: "second".into(),
                        },
                    ]
                };
                set_chat(&mut view, messages);
                let found = text_column(&mut view, style, "hello");
                if let Some(previous) = column {
                    assert_eq!(
                        found, previous,
                        "emoji={emoji} count={count} age={age}: same column"
                    );
                } else {
                    column = Some(found);
                }
                if count == 1 {
                    short_one = found;
                }
                if count == 2 {
                    assert_eq!(
                        found,
                        text_column(&mut view, style, "second"),
                        "emoji={emoji} age={age}"
                    );
                }
            }
            // A longer age widens the column for that frame only.
            let long_at = NOW - 80 * MINUTE;
            let messages = if count == 1 {
                vec![Message {
                    speaker: Speaker::You,
                    at: long_at,
                    text: "hello".into(),
                }]
            } else {
                vec![
                    Message {
                        speaker: Speaker::You,
                        at: long_at,
                        text: "hello".into(),
                    },
                    Message {
                        speaker: Speaker::Agent,
                        at: long_at,
                        text: "second".into(),
                    },
                ]
            };
            set_chat(&mut view, messages);
            let long_column = text_column(&mut view, style, "hello");
            assert_eq!(
                long_column,
                column.unwrap() + ("1h 20m ago".len() - 7),
                "emoji={emoji} count={count}"
            );
            let reset = if count == 1 {
                vec![Message {
                    speaker: Speaker::You,
                    at: NOW - MINUTE,
                    text: "hello".into(),
                }]
            } else {
                vec![
                    Message {
                        speaker: Speaker::You,
                        at: NOW - MINUTE,
                        text: "hello".into(),
                    },
                    Message {
                        speaker: Speaker::Agent,
                        at: NOW - MINUTE,
                        text: "second".into(),
                    },
                ]
            };
            set_chat(&mut view, reset);
            assert_eq!(
                text_column(&mut view, style, "hello"),
                column.unwrap(),
                "emoji={emoji} count={count}: the short width returns"
            );
        }
        // A message with no time adds no age gap.
        set_chat(
            &mut view,
            vec![Message {
                speaker: Speaker::You,
                at: 0,
                text: "hello".into(),
            }],
        );
        let screen = view.draw(120, 30, style);
        let lines: Vec<String> = screen.split("\r\n").map(|line| visible(line).0).collect();
        let line = lines.iter().find(|line| line.contains("hello")).unwrap();
        assert!(!line.contains(" ago"), "{screen:?}");
        let at = line.find("hello").unwrap();
        let column = adlc_core::dashboard::width::display_width(&line[..at]);
        assert_eq!(column + 7, short_one, "{screen:?}");
    }
}
