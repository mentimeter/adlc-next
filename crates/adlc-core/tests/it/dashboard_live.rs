//! Deterministic interaction tests; no terminal or clock is needed.
use crate::support;
use adlc_conformance::test_paths::fixture_path;
use adlc_core::{
    dashboard::{
        Dashboard, Group, Hidden, Open, Progress, Row, Session, State, Step, Times,
        keys::{Decoder, Key},
        live,
        render::Style,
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
            waiting_since: None,
            finished: None,
        },
        questions: vec![],
        away_answers: vec![],
        plan_review: None,
        machine_wait: None,
        mutant_leftover: None,
        handover: None,
        session: Session {
            holder: format!("session-{n}"),
            open: format!("session-{n}"),
            gone: None,
            busy: None,
            cost: None,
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
    }
}
fn snapshot(rows: Vec<Row>) -> Dashboard {
    let groups = ["waiting", "stalled-failed", "active", "done", "abandoned"]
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
    assert!(matches!(view.handle(Key::Char('o')), Action::Open(r) if r.n == 2));
    view.handle(Key::Char('1'));
    view.handle(Key::Char('2'));
    assert!(matches!(view.handle(Key::Enter), Action::Open(r) if r.n == 12));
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
    assert!(matches!(view.handle(Key::Enter), Action::Open(r) if r.run == original_run));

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
    assert!(matches!(view.handle(Key::Enter), Action::Open(r) if r.run == original_run));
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
        matches!(view.handle(Key::Enter), Action::Open(r) if r.common_dir == std::path::Path::new("/example/.git"))
    );
}

#[test]
fn typed_number_mapping_resets_after_backspace_or_cancellation() {
    let mut view = View::new(snapshot(vec![row(1, State::Working)]), false);
    view.handle(Key::Char('1'));
    view.handle(Key::Backspace);
    view.refresh(snapshot(vec![
        row(2, State::Waiting),
        row(1, State::Working),
    ]));
    view.handle(Key::Char('1'));
    assert!(
        matches!(view.handle(Key::Enter), Action::Open(r) if r.run == row(2, State::Waiting).run)
    );

    view.handle(Key::Char('1'));
    view.handle(Key::Escape);
    view.refresh(snapshot(vec![row(1, State::Working)]));
    view.handle(Key::Char('1'));
    assert!(
        matches!(view.handle(Key::Enter), Action::Open(r) if r.run == row(1, State::Working).run)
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
    view.handle(Key::Char('E'));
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
        selected[0].contains("topic/12") && selected[0].contains("10%"),
        "{drawn}"
    );
    for line in &selected[1..] {
        assert!(!line.contains("topic/12") && !line.contains('%'), "{drawn}");
        assert!(
            line.starts_with("  ") && line.trim_start().starts_with(|c: char| c.is_alphanumeric()),
            "{drawn}"
        );
    }
    assert!(
        selected[1].starts_with("  Request 12 with words"),
        "{drawn}"
    );
    // Every visible row is whole: its first line, then its two request lines.
    for (i, line) in shown.iter().enumerate() {
        let part = line.starts_with("  Request")
            || (line.starts_with("  ") && line.contains("wrap over lines"));
        if line.contains("topic/") {
            assert!(shown[i + 1].starts_with("  Request"), "{drawn}");
            assert!(
                shown[i + 2].starts_with("  ") && !shown[i + 2].contains("topic/"),
                "{drawn}"
            );
        } else if part {
            let row = shown[..i]
                .iter()
                .rposition(|l| l.contains("topic/"))
                .expect("row line");
            assert!(i - row <= 2, "orphan request line: {drawn}");
        }
    }
}

#[test]
fn a_selected_wrapped_request_keeps_all_its_lines_on_screen() {
    let mut view = sample();
    for row in &mut view.dashboard.runs {
        row.folder = None;
        // Eight lines at the full width of 100 cells.
        row.request = "Synthetic words for a long request ".repeat(20);
    }
    for _ in 0..11 {
        view.handle(Key::Char('j'));
    }
    view.handle(Key::Right);
    let style = Style::detect(true, false, true, Some("xterm"), Some("C"));
    for height in [8, 12, 20] {
        let drawn = view.draw(100, height, style);
        let lines: Vec<_> = drawn.lines().collect();
        assert!(lines.len() <= height, "{height}: {drawn}");
        let first = lines
            .iter()
            .position(|line| line.starts_with("\x1b[7m"))
            .unwrap();
        // A tall row shows the lines that fit beside its group title, header
        // and the two control lines, and ends with the shortening mark.
        let room = height - 5;
        let selected: Vec<_> = lines[first..].iter().take(1 + room.min(8)).collect();
        assert!(
            selected[1..]
                .iter()
                .all(|line| { line.starts_with("  ") && !line.contains("\x1b[7m") }),
            "{height}: {drawn}"
        );
        assert_eq!(selected.len(), 1 + room.min(8), "{height}: {drawn}");
        assert!(visible(selected[0]).0.contains("topic/12"), "{drawn}");
        let last = visible(selected.last().unwrap()).0;
        assert_eq!(
            last.trim_end().ends_with('~'),
            room < 8,
            "{height}: {drawn}"
        );
        assert!(drawn.contains("12 runs"), "{drawn}");
    }
}

#[test]
fn narrow_scrolling_keeps_wrapped_state_selection_waiting_and_footer_on_screen() {
    let mut waiting = row(1, State::Waiting);
    waiting.branch = Some("feature/waiting".into());
    let mut rows = vec![waiting];
    rows.extend((2..=9).map(|n| row(n, State::Working)));
    rows.last_mut().unwrap().branch = Some("feature/selected".into());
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
    // The expand mark and its space take two cells.
    let (cols, height) = (12, 14);
    let screen = view.draw(cols, height, style);
    assert!(!screen.contains("ADLC"), "{screen:?}");
    let waiting = screen.lines().find(|line| line.starts_with("> ?")).unwrap();
    assert!(waiting.contains("feature/waiting"), "{screen:?}");
    let selected = screen
        .lines()
        .find(|line| line.starts_with("\x1b[7m"))
        .unwrap();
    assert!(selected.starts_with("\x1b[7m>\x1b[27m *"), "{screen:?}");
    assert!(selected.contains("feature/selected"), "{screen:?}");
    let footer: Vec<_> = screen.rsplit("\r\n").take(2).collect();
    assert!(footer[0].starts_with("9 runs"), "{screen:?}");
    assert_eq!(footer[1], "", "{screen:?}");
    assert!(matches!(view.handle(Key::Char('o')), Action::Open(r) if r.n == 9));

    // Count terminal rows, not just newlines: both branches wrap at 12 cells.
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
fn styled_wrapping_rows_keep_selection_waiting_footer_and_screen_height() {
    let mut waiting = row(1, State::Waiting);
    waiting.branch = Some("feature/waiting".into());
    let mut rows = vec![waiting];
    rows.extend((2..=9).map(|n| row(n, State::Working)));
    rows.last_mut().unwrap().branch = Some("feature/selected".into());
    for emoji in [false, true] {
        for cursor_moves in [false, true] {
            let style = Style {
                color: true,
                bold: true,
                emoji,
                cursor_moves,
            };
            let mut view = View::new(snapshot(rows.clone()), false);
            for _ in 0..8 {
                view.handle(Key::Down);
            }
            // The expand mark and its space take two cells.
            let (cols, height) = (12, 14);
            let screen = view.draw(cols, height, style);
            let lines: Vec<_> = screen.split("\r\n").collect();
            let waiting = lines
                .iter()
                .find(|line| {
                    visible(line)
                        .0
                        .starts_with(if emoji { "▸ 🙋" } else { "> ?" })
                })
                .unwrap();
            let selected = lines
                .iter()
                .find(|line| line.starts_with("\x1b[7m"))
                .unwrap();
            let waiting_plain = visible(waiting).0;
            let selected_plain = visible(selected).0;
            assert!(waiting_plain.contains("feature/waiting"), "{screen:?}");
            assert!(
                selected_plain.starts_with(if emoji { "▸ ⚙️" } else { "> *" })
                    && selected_plain.contains("feature/selected"),
                "{screen:?}"
            );
            assert_eq!(visible(lines[lines.len() - 2]).0, "", "{screen:?}");
            assert!(
                visible(lines.last().unwrap()).0.starts_with("9 runs"),
                "{screen:?}"
            );
            assert!(matches!(view.handle(Key::Char('o')), Action::Open(r) if r.n == 9));
            assert!(adlc_core::dashboard::width::display_width(&waiting_plain) > cols);
            assert!(adlc_core::dashboard::width::display_width(&selected_plain) > cols);
            if cursor_moves {
                let column = *visible(waiting)
                    .1
                    .first()
                    .expect("waiting branch cursor move");
                for (line, symbol, branch) in [
                    (*waiting, if emoji { "🙋" } else { "?" }, "feature/waiting"),
                    (
                        *selected,
                        if emoji { "⚙️" } else { "*" },
                        "feature/selected",
                    ),
                ] {
                    let start = line.find(symbol).unwrap() + symbol.len();
                    let end = line.find(branch).unwrap();
                    assert!(
                        line[start..end].contains(&format!("\x1b[{column}G")),
                        "{line:?}"
                    );
                }
            }
            let mut occupied = 0;
            for line in lines {
                let (plain, moves) = visible(line);
                assert!(moves.iter().all(|column| *column <= cols), "{line:?}");
                occupied += adlc_core::dashboard::width::display_width(&plain)
                    .max(1)
                    .div_ceil(cols);
            }
            assert!(occupied <= height, "{occupied} rows: {screen:?}");
        }
    }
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
                highlighted.is_some_and(|line| line.contains(&format!("topic/{selected}"))),
                "height {height}, row {selected}: {screen:?}"
            );
            assert!(screen.lines().count() <= height);
            view.handle(Key::Down);
        }
    }
}

#[test]
fn selection_is_highlighted_when_number_or_state_columns_are_dropped() {
    let style = Style::detect(true, false, true, Some("xterm"), Some("C"));
    for cols in [7, 10] {
        let mut view = View::new(
            snapshot(vec![row(1, State::Working), row(2, State::Working)]),
            false,
        );
        view.handle(Key::Down);
        let screen = view.draw(cols, 20, style);
        assert!(screen.contains("topic/1"), "{screen:?}");
        let selected = screen
            .lines()
            .find(|line| line.starts_with("\x1b[7m"))
            .unwrap();
        assert!(selected.contains("topic/2"), "{screen:?}");
        assert!(!screen.contains("row too wide"), "{screen:?}");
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
fn an_oversized_branch_does_not_scroll_the_selection_off_screen() {
    let mut selected = row(1, State::Working);
    selected.branch = Some("topic/".to_owned() + &"long-".repeat(20));
    let mut view = View::new(snapshot(vec![selected]), false);
    let style = Style::detect(true, false, true, Some("xterm"), Some("C"));
    let screen = view.draw(20, 2, style);
    assert!(
        screen
            .lines()
            .any(|line| line.starts_with("\x1b[7m>\x1b[27m #1 ")),
        "{screen:?}"
    );
    assert!(screen.lines().count() <= 2);
}

#[test]
fn tiny_oversized_row_keeps_the_caret_and_number_when_they_fit() {
    let mut selected = row(12, State::Working);
    selected.branch = Some("topic/".to_owned() + &"long-".repeat(20));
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
fn repo_stays_visible_when_a_failed_run_changes_the_live_layout() {
    let mut waiting = row(1, State::Waiting);
    waiting.branch = Some(format!("feature/{}", "x".repeat(24)));
    let stalled = row(2, State::Stalled);
    let failed = row(3, State::Failed);
    let mut rows = vec![waiting, stalled, failed];
    for run in &mut rows {
        run.repo = "repo-one".into();
        run.steps = vec!["build".into()];
        run.progress = Progress { done: 0, total: 1 };
        run.step = Some(Step {
            index: 0,
            label: "P7 (PR)".into(),
            id: "build".into(),
        });
    }
    rows[2].step.as_mut().unwrap().label = "P3 (Guardrails)".into();

    for style in [
        plain_style(),
        Style::detect(true, false, true, Some("xterm"), Some("C")),
    ] {
        let mut view = View::new(snapshot(rows.clone()), false);
        for count in [3, 2] {
            if count == 2 {
                view.refresh(snapshot(rows[..2].to_vec()));
            }
            let screen = view.draw(80, 30, style);
            let lines: Vec<_> = screen.lines().map(|line| visible(line).0).collect();
            let headers: Vec<_> = lines
                .iter()
                .filter(|line| line.contains("Branch"))
                .collect();
            assert_eq!(headers.len(), 2, "{screen:?}");
            assert!(
                headers.iter().all(|line| line.contains("Repo")),
                "{screen:?}"
            );
            assert_eq!(
                lines.iter().filter(|line| line.contains("rep")).count(),
                count,
                "{screen:?}"
            );
        }
    }
}

#[test]
fn percentage_padding_ignores_rows_clipped_off_screen() {
    fn phase_text(lines: &[String]) -> &str {
        let header = lines.iter().find(|line| line.contains("Phase")).unwrap();
        let phase_col =
            adlc_core::dashboard::width::display_width(&header[..header.find("Phase").unwrap()]);
        let selected = lines.iter().find(|line| line.contains("topic/1")).unwrap();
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
        for (height, expected) in [(9, "5%"), (12, "  5%"), (9, "5%")] {
            let screen = view.draw(120, height, style);
            let lines: Vec<_> = screen.lines().map(|line| visible(line).0).collect();
            let separator = if style.emoji { '·' } else { '|' };
            assert!(
                phase_text(&lines).starts_with(&format!("{expected} {separator} P1")),
                "{screen:?}"
            );
            assert_eq!(screen.contains("topic/2"), height == 12, "{screen:?}");
        }
        view.handle(Key::Down);
        let screen = view.draw(120, 9, style);
        assert!(screen.contains("topic/2"), "{screen:?}");
        assert!(screen.contains("topic/1"), "{screen:?}");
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
    ] {
        let mut view = sample();
        let screen = view.draw(120, 30, style);
        let lines: Vec<_> = screen.split("\r\n").collect();
        assert_eq!(
            lines[0],
            if style.bold {
                "\x1b[1mADLC\x1b[0m"
            } else {
                "ADLC"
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
        let screen = view.draw(120, 12, style);
        let lines: Vec<_> = screen.split("\r\n").collect();
        assert_eq!(visible(lines[0]).0, "ADLC", "{screen:?}");
        assert_eq!(lines[1], "", "{screen:?}");
        assert!(screen.contains("topic/1 "), "{screen:?}");
        assert!(screen.contains("topic/2 "), "{screen:?}");
        assert!(screen.contains("topic/11"), "{screen:?}");
        assert!(!screen.contains("topic/3 "), "{screen:?}");
        assert!(lines.len() <= 12, "{screen:?}");
    }
}

#[test]
fn heading_does_not_displace_the_run_or_controls_on_tiny_screens() {
    let mut view = sample();
    for height in 1..=6 {
        let screen = view.draw(120, height, plain_style());
        assert!(!screen.contains("ADLC"), "{height}: {screen:?}");
        assert!(screen.contains("topic/1"), "{height}: {screen:?}");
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
    assert!(screen.contains("Branch"), "{screen:?}");
    for n in 1..=5 {
        assert!(screen.contains(&format!("topic/{n}")), "{screen:?}");
    }
    assert!(screen.contains("5 runs |"), "{screen:?}");
}

#[test]
fn heading_yields_to_keep_an_earlier_group_header() {
    let rows = vec![row(1, State::Stalled), row(2, State::Working)];
    let mut view = View::new(snapshot(rows), false);
    view.handle(Key::Down);
    let screen = view.draw(120, 9, plain_style());
    assert!(!screen.contains("ADLC"), "{screen:?}");
    let lines: Vec<_> = screen.split("\r\n").collect();
    for title in ["Stalled and failed (1)", "Working and idle (1)"] {
        let at = lines.iter().position(|line| *line == title).unwrap();
        assert!(lines[at + 1].contains("Branch"), "{screen:?}");
        assert!(lines[at + 2].contains("topic/"), "{screen:?}");
    }
    assert!(screen.contains("2 runs |"), "{screen:?}");
}

#[test]
fn heading_remains_when_the_waiting_rows_and_header_fit() {
    let mut rows: Vec<_> = (1..=5).map(|n| row(n, State::Waiting)).collect();
    rows.push(row(6, State::Working));
    let mut view = View::new(snapshot(rows), false);
    let screen = view.draw(120, 11, plain_style());
    assert!(screen.starts_with("ADLC\r\n\r\n"), "{screen:?}");
    assert!(screen.contains("Waiting for you (5)"), "{screen:?}");
    assert!(screen.contains("Branch"), "{screen:?}");
    for n in 1..=3 {
        assert!(screen.contains(&format!("topic/{n} ")), "{screen:?}");
    }
    assert!(screen.contains("6 runs |"), "{screen:?}");
}

#[test]
fn heading_yields_when_a_wrapped_selection_needs_its_group_header() {
    let mut selected = row(1, State::Working);
    selected.branch = Some("feature/longname".into());
    let mut view = View::new(snapshot(vec![selected]), false);
    let screen = view.draw(10, 7, plain_style());
    assert!(!screen.contains("ADLC"), "{screen:?}");
    assert!(screen.contains("Working"), "{screen:?}");
    assert!(screen.contains("Branch"), "{screen:?}");
    assert!(screen.contains("feature/longname"), "{screen:?}");
}

#[test]
fn heading_is_shown_when_the_dashboard_is_empty() {
    let mut view = View::new(snapshot(vec![]), false);
    let screen = view.draw(120, 10, plain_style());
    assert!(screen.starts_with("ADLC\r\n\r\n"), "{screen:?}");
    assert!(screen.contains("0 runs |"), "{screen:?}");
}

#[test]
fn footer_ends_with_prompt_and_keys_without_a_timestamp() {
    let mut view = sample();
    let style = Style::detect(false, true, true, None, None);
    view.message = "Example result".into();
    let screen = view.draw(120, 30, style);
    let lines: Vec<_> = screen.split("\r\n").collect();
    assert_eq!(lines[lines.len() - 2], "Example result");
    assert_eq!(
        lines[lines.len() - 1],
        "12 runs | o open | w wait | / find | a all | x stop | q quit"
    );
    assert!(!screen.contains("Last updated"), "{screen:?}");
    assert!(!screen.contains("up/down"), "{screen:?}");
}

#[test]
fn footer_on_one_to_three_rows_keeps_the_existing_priority() {
    let mut view = sample();
    view.message = "Example result".into();
    let keys = "12 runs | o open | w wait | / find | a all | x stop | q quit";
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
fn saved_footer_line_allows_an_extra_table_row() {
    let rows = (1..=5).map(|n| row(n, State::Working)).collect();
    let mut view = View::new(snapshot(rows), false);
    let screen = view.draw(120, 10, plain_style());
    let lines: Vec<_> = screen.split("\r\n").collect();
    assert!(lines.len() <= 10, "{screen:?}");
    for n in 1..=4 {
        assert!(screen.contains(&format!("topic/{n}")), "{screen:?}");
    }
    assert!(!screen.contains("topic/5"), "{screen:?}");
    assert_eq!(lines[lines.len() - 2], "", "{screen:?}");
    assert!(lines.last().unwrap().starts_with("5 runs |"), "{screen:?}");
}

#[test]
fn filters_search_all_and_quit() {
    let mut view = sample();
    view.handle(Key::Char('w'));
    assert_eq!(view.visible().len(), 2);
    view.handle(Key::Char('/'));
    for ch in "topic/2".chars() {
        view.handle(Key::Char(ch));
    }
    view.handle(Key::Enter);
    assert_eq!(view.visible().len(), 1);
    assert_eq!(view.selected().unwrap().n, 2);
    view.handle(Key::Char('a'));
    assert!(view.all);
    assert_eq!(view.visible().len(), 12);
    assert!(matches!(view.handle(Key::Char('q')), Action::Quit));
    assert!(matches!(view.handle(Key::Interrupt), Action::Quit));
}

fn type_text(view: &mut View, text: &str) -> Vec<Action> {
    text.chars().map(|ch| view.handle(Key::Char(ch))).collect()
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
    let lines: Vec<_> = screen.split("\r\n").collect();
    assert!(
        lines[lines.len() - 2].starts_with("Stop #2 in example on topic/2? y/n:"),
        "{screen:?}"
    );
    type_text(&mut view, "y");
    assert!(matches!(view.handle(Key::Enter), Action::Stop(r) if r.n == 2));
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
fn stop_question_keeps_the_typed_answer_visible_on_narrow_screens() {
    let mut rows: Vec<_> = (1..=2).map(|n| row(n, State::Waiting)).collect();
    rows[0].branch = Some("feature/a-very-long-synthetic-branch-name-for-stopping".into());
    let mut view = View::new(snapshot(rows), false);
    view.handle(Key::Char('x'));
    type_text(&mut view, "maybe");
    view.handle(Key::Enter);
    type_text(&mut view, "ye");
    let screen = view.draw(60, 30, plain_style());
    let lines: Vec<_> = screen.split("\r\n").collect();
    let prompt = lines[lines.len() - 2];
    assert!(prompt.ends_with("? y/n: ye"), "{prompt:?}");
    assert!(
        prompt.starts_with("Type y or n, then press Enter. Stop #1"),
        "{prompt:?}"
    );
    assert!(prompt.chars().count() <= 60, "{prompt:?}");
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
        Action::Stop(r) if r.n == 1 && r.branch.as_deref() == Some("topic/2")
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
fn stop_is_not_offered_for_a_run_that_is_not_open() {
    let mut rows = vec![row(1, State::Done)];
    rows[0].status = RunStatus::Finished;
    let mut view = View::new(snapshot(rows), true);
    view.handle(Key::Char('x'));
    let screen = view.draw(100, 30, plain_style());
    assert!(!screen.contains("y/n"), "{screen:?}");
    assert!(
        screen.contains("Run #1 is not open, so there is nothing to stop."),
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
        let selected = lines.iter().position(|l| l.contains("topic/12")).unwrap();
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
    view.handle(Key::Char('w'));
    assert_eq!(view.visible().len(), 1);
    let screen = view.draw(200, 30, plain_style());
    assert!(
        screen.contains("Filter: waiting, \"topic/1\""),
        "{screen:?}"
    );
    assert!(screen.contains("1 of 12 runs |"), "{screen:?}");
    assert!(screen.contains("Esc clear"), "{screen:?}");
    view.handle(Key::Escape);
    assert_eq!(view.visible().len(), 12);
    let screen = view.draw(200, 30, plain_style());
    assert!(!screen.contains("Esc clear"), "{screen:?}");
    assert!(!screen.contains("Filter:"), "{screen:?}");

    // Escape while searching also clears the typed and waiting filters.
    view.handle(Key::Char('w'));
    view.handle(Key::Char('/'));
    type_text(&mut view, "topic/2");
    assert_eq!(view.visible().len(), 1);
    view.handle(Key::Escape);
    assert_eq!(view.visible().len(), 12);
}

#[test]
fn heading_keeps_group_titles_and_column_headers() {
    let rows = vec![row(1, State::Waiting), row(2, State::Stalled)];
    let mut view = View::new(snapshot(rows), false);
    let styled = Style {
        color: true,
        bold: true,
        emoji: false,
        cursor_moves: false,
    };
    let screen = view.draw(100, 30, styled);
    assert!(
        screen.starts_with("\x1b[1mADLC\x1b[0m\r\n\r\n"),
        "{screen:?}"
    );
    let lines: Vec<_> = screen.split("\r\n").map(|line| visible(line).0).collect();
    for title in ["Waiting for you (1)", "Stalled and failed (1)"] {
        let at = lines.iter().position(|line| line == title).unwrap();
        assert!(
            lines[at + 1].contains("Repo") && lines[at + 1].contains("In step"),
            "{screen:?}"
        );
        assert!(
            screen.contains(&format!("\x1b[1m{title}\x1b[0m")),
            "{screen:?}"
        );
    }
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("Repo") && line.contains("In step"))
            .count(),
        2
    );
    assert!(screen.contains("\x1b[2mRepo\x1b[0m"), "{screen:?}");
    assert!(!screen.contains("\x1b[1mRepo"), "{screen:?}");
}

#[test]
fn footer_hides_arrows_and_j_k_still_move() {
    let mut view = sample();
    let screen = view.draw(200, 30, plain_style());
    let footer = screen.split("\r\n").last().unwrap();
    assert!(!footer.contains("up/down"), "{footer:?}");
    assert!(!footer.contains("j/k"), "{footer:?}");
    view.handle(Key::Char('j'));
    assert_eq!(view.selected().unwrap().n, 2);
    view.handle(Key::Char('k'));
    assert_eq!(view.selected().unwrap().n, 1);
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
    assert!(screen.contains("\x1b[2mRepo\x1b[0m"), "{screen:?}");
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
    assert_eq!(view.selected().unwrap().n, 2);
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
    let mut accepted = row(1, State::Working);
    accepted.open.as_mut().unwrap().command[2] = "s".repeat(512);
    assert!(live::open_command(&accepted).is_some());
}

#[test]
fn open_session_rejects_unexpected_program_before_launch() {
    let mut candidate = row(1, State::Working);
    candidate.open.as_mut().unwrap().command[0] = "dashboard-synthetic-unavailable-program".into();
    let error = live::open_session(&candidate).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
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
    assert!(screen.contains("\x1b[7m>\x1b[27m *"), "{screen:?}");
    let header = screen.lines().find(|l| l.contains("Branch")).unwrap();
    assert!(
        header.contains("Session") && !header.contains("Request"),
        "{screen:?}"
    );
    view.handle(Key::Right);
    let screen = view.draw(120, 20, plain_style());
    assert!(screen.contains("\x1b[7mv\x1b[27m *"), "{screen:?}");

    let emoji = Style {
        emoji: true,
        ..plain_style()
    };
    let screen = view.draw(120, 20, emoji);
    assert!(screen.contains("\x1b[7m▾\x1b[27m ⚙️"), "{screen:?}");
    view.handle(Key::Left);
    let screen = view.draw(120, 20, emoji);
    assert!(screen.contains("\x1b[7m▸\x1b[27m ⚙️"), "{screen:?}");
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
            let selected = lines
                .iter()
                .position(|line| line.contains("topic/1"))
                .unwrap();
            assert!(
                lines[selected].starts_with(&format!("\x1b[7m{mark}\x1b[27m ")),
                "{screen:?}"
            );
            assert_eq!(screen.matches("\x1b[7m").count(), 1, "{screen:?}");
            assert!(
                !lines
                    .iter()
                    .find(|line| line.contains("topic/2"))
                    .unwrap()
                    .contains("\x1b[7m"),
                "{screen:?}"
            );
            if expanded {
                assert!(lines[selected + 1].contains("Request 1"), "{screen:?}");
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
    // `E` expands all visible rows while any is collapsed, then collapses them.
    view.handle(Key::Char('E'));
    assert_eq!(expanded(&view), (1..=12).collect::<Vec<_>>());
    view.handle(Key::Char('E'));
    assert!(expanded(&view).is_empty());
    // `E` acts on the rows the filters show.
    view.handle(Key::Char('w'));
    view.handle(Key::Char('E'));
    assert_eq!(expanded(&view), [1, 2]);
    // Escape keeps its meaning: it clears the filter, not the expanded rows.
    view.handle(Key::Escape);
    assert_eq!(view.visible().len(), 12);
    assert_eq!(expanded(&view), [1, 2]);
    // A run that leaves the list is forgotten.
    view.refresh(snapshot(view.dashboard.runs[1..].to_vec()));
    assert_eq!(expanded(&view), [2]);
}

#[test]
fn open_key_opens_expanded_or_not_and_enter_expands_first() {
    let mut view = sample();
    assert!(matches!(view.handle(Key::Char('o')), Action::Open(r) if r.n == 1));
    assert!(matches!(view.handle(Key::Enter), Action::None));
    assert!(matches!(view.handle(Key::Enter), Action::Open(r) if r.n == 1));
    assert!(matches!(view.handle(Key::Char('o')), Action::Open(r) if r.n == 1));
    // A typed number opens that row with Enter or `o`, collapsed or not.
    view.handle(Key::Char('7'));
    assert!(matches!(view.handle(Key::Enter), Action::Open(r) if r.n == 7));
    view.handle(Key::Char('8'));
    assert!(matches!(view.handle(Key::Char('o')), Action::Open(r) if r.n == 8));
    let mut view = View::new(snapshot(vec![]), false);
    assert!(matches!(view.handle(Key::Char('o')), Action::None));
    assert!(view.message.contains("press o"), "{}", view.message);
}

#[test]
fn expanded_content_shows_the_full_request_and_a_linked_folder() {
    let mut first = row(1, State::Working);
    first.request = format!(
        "Fix the thing in {} and see https://example.test/a/very/long/path/{}",
        "/tmp/a b/file.md",
        "x".repeat(60)
    );
    let folder = fixture_path("/work/tree with space");
    first.folder = Some(PathBuf::from(&folder));
    let mut view = View::new(snapshot(vec![first]), false);
    // Collapsed, the Session column shows the start of the request, cut.
    let screen = view.draw(60, 20, plain_style());
    assert!(!screen.contains("https://"), "{screen:?}");
    assert!(screen.contains("Fix th~"), "{screen:?}");
    view.handle(Key::Enter);
    let screen = view.draw(60, 20, plain_style());
    let lines: Vec<_> = screen.split("\r\n").collect();
    let start = lines.iter().position(|l| l.contains("topic/1")).unwrap();
    assert!(
        lines[start + 1].starts_with("  Fix the thing in /tmp/a b/file.md"),
        "{screen:?}"
    );
    let joined: String = lines[start + 1..]
        .iter()
        .map(|l| l.replace("\x1b[7m", "").replace("\x1b[0m", ""))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains(&"x".repeat(20)), "{screen:?}");
    assert!(!joined.contains('~'), "{screen:?}");
    assert!(joined.contains(&format!("\n  - {folder}")), "{screen:?}");

    // On a capable terminal the folder is a file link and URLs stay linked.
    let style = Style {
        cursor_moves: true,
        ..plain_style()
    };
    let screen = view.draw(60, 20, style);
    // On Windows, the drive is the first segment of the URL's path: `file:///C:/work/…`.
    let url = format!(
        "file://{}{}",
        if cfg!(windows) { "/" } else { "" },
        fixture_path("/work/tree%20with%20space")
    );
    assert!(
        screen.contains(&format!("\x1b]8;;{url}\x1b\\{folder}")),
        "{screen:?}"
    );
    assert!(
        screen.contains("\x1b]8;;https://example.test/a/very"),
        "{screen:?}"
    );
    let emoji = Style {
        emoji: true,
        ..style
    };
    let screen = view.draw(60, 20, emoji);
    assert!(
        screen.contains("\n  Fix the thing in /tmp/a b/file.md"),
        "{screen:?}"
    );
    assert!(
        screen.contains(&format!("\n  ◦ \x1b]8;;{url}")),
        "{screen:?}"
    );
    assert!(!screen.contains("\n• "), "{screen:?}");

    // A run without a folder has no folder bullet.
    let mut view = View::new(
        snapshot(vec![Row {
            folder: None,
            ..row(1, State::Working)
        }]),
        false,
    );
    view.handle(Key::Right);
    let screen = view.draw(60, 20, plain_style());
    assert!(screen.contains("  Request 1"), "{screen:?}");
    assert!(!screen.contains("  - "), "{screen:?}");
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
    let line = screen.lines().find(|l| l.contains("topic/3")).unwrap();
    assert!(line.contains("Dashboard rows"), "{screen:?}");
    assert!(!line.contains("Request 3"), "{screen:?}");
    // Without a name, the row shows the start of its request.
    let line = screen.lines().find(|l| l.contains("topic/4 ")).unwrap();
    assert!(line.contains("Request 4"), "{screen:?}");
    view.handle(Key::Char('/'));
    for ch in "dashboard".chars() {
        view.handle(Key::Char(ch));
    }
    let shown: Vec<_> = view.visible().iter().map(|r| r.n).collect();
    assert_eq!(shown, [3]);
}
