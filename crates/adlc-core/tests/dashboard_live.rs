//! Deterministic interaction tests; no terminal or clock is needed.
mod support;
use adlc_core::{
    dashboard::{
        Dashboard, Group, Hidden, Open, Progress, Row, Session, State, Times,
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
    assert!(matches!(view.handle(Key::Enter), Action::Open(r) if r.n == 2));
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
fn a_selected_wrapped_request_keeps_all_its_lines_on_screen() {
    let mut view = sample();
    for row in &mut view.dashboard.runs {
        row.request = "Synthetic words for a long request ".repeat(8);
    }
    for _ in 0..11 {
        view.handle(Key::Char('j'));
    }
    let style = Style::detect(true, false, true, Some("xterm"), Some("C"));
    for height in [8, 12, 20] {
        let drawn = view.draw(100, height, style);
        let lines: Vec<_> = drawn.lines().collect();
        assert!(lines.len() <= height, "{height}: {drawn}");
        let first = lines
            .iter()
            .position(|line| line.starts_with("\x1b[7m"))
            .unwrap();
        let selected: Vec<_> = lines[first..]
            .iter()
            .take_while(|line| line.starts_with("\x1b[7m"))
            .collect();
        assert_eq!(selected.len(), 3, "{height}: {drawn}");
        assert!(visible(selected[0]).0.contains("topic/12"), "{drawn}");
        assert!(visible(selected[2]).0.trim_end().ends_with('~'), "{drawn}");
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
    let (cols, height) = (10, 14);
    let screen = view.draw(cols, height, style);
    let waiting = screen.lines().find(|line| line.starts_with('?')).unwrap();
    assert!(waiting.contains("feature/waiting"), "{screen:?}");
    let selected = screen
        .lines()
        .find(|line| line.starts_with("\x1b[7m"))
        .unwrap();
    assert!(selected.starts_with("\x1b[7m*"), "{screen:?}");
    assert!(selected.contains("feature/selected"), "{screen:?}");
    let footer: Vec<_> = screen.lines().rev().take(2).collect();
    assert!(footer[1].starts_with("9 runs"), "{screen:?}");
    assert!(footer[0].starts_with("Last"), "{screen:?}");
    assert!(matches!(view.handle(Key::Enter), Action::Open(r) if r.n == 9));

    // Count terminal rows, not just newlines: both branches wrap at 10 cells.
    let occupied: usize = screen
        .split("\r\n")
        .map(|line| {
            let plain = line.replace("\x1b[7m", "").replace("\x1b[0m", "");
            adlc_core::dashboard::width::display_width(&plain)
                .max(1)
                .div_ceil(cols)
        })
        .sum();
    assert!(occupied <= height, "{occupied} rows: {screen:?}");
    assert!(adlc_core::dashboard::width::display_width(waiting) > cols);
    assert!(
        adlc_core::dashboard::width::display_width(
            &selected.replace("\x1b[7m", "").replace("\x1b[0m", "")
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
            let (cols, height) = (10, 14);
            let screen = view.draw(cols, height, style);
            let lines: Vec<_> = screen.split("\r\n").collect();
            let waiting = lines
                .iter()
                .find(|line| visible(line).0.starts_with(if emoji { "🙋" } else { "?" }))
                .unwrap();
            let selected = lines
                .iter()
                .find(|line| line.starts_with("\x1b[7m"))
                .unwrap();
            let waiting_plain = visible(waiting).0;
            let selected_plain = visible(selected).0;
            assert!(waiting_plain.contains("feature/waiting"), "{screen:?}");
            assert!(
                selected_plain.starts_with(if emoji { "⚙️" } else { "*" })
                    && selected_plain.contains("feature/selected"),
                "{screen:?}"
            );
            assert!(
                visible(lines[lines.len() - 2]).0.starts_with("9 runs"),
                "{screen:?}"
            );
            assert!(
                visible(lines.last().unwrap()).0.starts_with("Last"),
                "{screen:?}"
            );
            assert!(matches!(view.handle(Key::Enter), Action::Open(r) if r.n == 9));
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
            let highlighted = screen.lines().find(|line| line.starts_with("\x1b[7m"));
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
fn selected_row_stays_highlighted_after_a_coloured_cell() {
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
        assert!(
            line.contains("\x1b[31msession gone\x1b[0m\x1b[7m"),
            "{line:?}"
        );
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
        screen.lines().any(|line| line.starts_with("\x1b[7m#1 ")),
        "{screen:?}"
    );
    assert!(screen.lines().count() <= 2);
}

#[test]
fn footer_lists_keys_then_last_updated() {
    let mut view = sample();
    let style = Style::detect(false, true, true, None, None);
    view.now = Some(view.dashboard.now + 5 * 60 * 1000 + 59_000);
    let screen = view.draw(120, 30, style);
    let lines: Vec<_> = screen.split("\r\n").collect();
    assert_eq!(
        lines[lines.len() - 2],
        "12 runs | Enter to open | w wait | / find | a all | x stop | q quit"
    );
    assert_eq!(lines[lines.len() - 1], "Last updated: 5 minutes");
    assert!(!screen.contains("up/down"), "{screen:?}");
    view.now = None;
    assert!(
        view.draw(120, 30, style)
            .ends_with("Last updated: 0 seconds")
    );
    assert!(view.draw(120, 3, style).lines().count() <= 3);
    assert!(!view.draw(120, 3, style).contains("Last updated"));
}

#[test]
fn age_text_uses_whole_units() {
    use adlc_core::dashboard::view::age_text;
    for (ms, text) in [
        (0, "0 seconds"),
        (1_000, "1 second"),
        (30_999, "30 seconds"),
        (60_000, "1 minute"),
        (5 * 60_000, "5 minutes"),
        (3_600_000, "1 hour"),
        (2 * 3_600_000 + 59 * 60_000, "2 hours"),
        (86_400_000, "1 day"),
        (3 * 86_400_000, "3 days"),
    ] {
        assert_eq!(age_text(ms), text);
    }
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
        lines[lines.len() - 3].starts_with("Stop #2 in example on topic/2? y/n:"),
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
    let prompt = lines[lines.len() - 3];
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
        assert!(lines.len() <= height, "{height}: {screen:?}");
        assert!(
            lines.last().unwrap().starts_with("Stop #1"),
            "{height}: {screen:?}"
        );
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
    assert_eq!(lines[0], "Waiting for you (1)", "{screen:?}");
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
    let missing = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dashboard-invalid-open-missing");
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
