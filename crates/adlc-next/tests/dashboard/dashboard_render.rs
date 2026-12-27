//! Synthetic rendering conformance; terminal policy also runs under a Unix pty.
use crate::support;

use adlc::{
    dashboard::{
        self, Dashboard, Group, Hidden, Progress, Row, STALL_AFTER, Session, State, Step, Times,
        render::{self, Style},
        width,
    },
    state::{RunStatus, WaitingFor},
};

const NOW: u64 = 10_000_000;
const PLAIN: Style = Style {
    color: false,
    bold: false,
    emoji: true,
    cursor_moves: false,
};
const STYLED: Style = Style {
    color: true,
    bold: true,
    emoji: true,
    cursor_moves: true,
};

fn snapshot() -> Dashboard {
    let states = [
        State::Waiting,
        State::Stalled,
        State::Failed,
        State::Working,
        State::Idle,
        State::Done,
    ];
    let runs = states
        .into_iter()
        .enumerate()
        .map(|(i, state)| {
            let total = [3, 7, 12][i % 3];
            let index = if total == 12 { 10 } else { i % total };
            let index = if state == State::Done {
                total - 1
            } else {
                index
            };
            Row {
                eval: false,
                n: i + 1,
                group: state.group(),
                state,
                repo: ["a", "synthetic-repository", "工具"][i % 3].into(),
                common_dir: "/synthetic/.git".into(),
                run: format!("T-{i:026}"),
                branch: Some(["fix/a", "feat/324-support-existing", "topic"][i % 3].into()),
                request: [
                    "Add note",
                    "整理工具 🙋 and more",
                    "A longer synthetic request ⚙️",
                ][i % 3]
                    .into(),
                status: if state == State::Done {
                    RunStatus::Finished
                } else {
                    RunStatus::Open
                },
                waiting_for: WaitingFor::Agent,
                steps: (0..total).map(|_| "build".into()).collect(),
                step: Some(Step {
                    index,
                    label: format!("P{index}"),
                    id: "build".into(),
                }),
                progress: Progress {
                    done: if state == State::Done { total } else { index },
                    total,
                },
                times: Times {
                    // Unknown, so the Started at cell is `--` in every time zone.
                    started: 0,
                    last_event: NOW,
                    step_since: NOW - 60_000,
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
                    holder: "s".into(),
                    open: "s".into(),
                    gone: None,
                    busy: None,
                    ..Session::default()
                },
                folder: None,
                open: None,
                branch_url: None,
                pull_request: None,
                base: None,
                head_sha: None,
                run_part: None,
                placeholder: None,
                health: adlc::dashboard::Health::Ok,
            }
        })
        .collect();
    Dashboard {
        ok: true,
        version: 1,
        now: NOW,
        warnings: vec![],
        repos: vec![],
        groups: [
            ("waiting", 1),
            ("stalled-failed", 2),
            ("active", 2),
            ("done", 1),
            ("abandoned", 0),
        ]
        .into_iter()
        .map(|(id, count)| Group { id, count })
        .collect(),
        hidden: Hidden {
            done: 12,
            stopped: 0,
            abandoned: 3,
        },
        runs,
        load: None,
    }
}

// Strip SGR and OSC 8 links; expand absolute horizontal moves into spaces as a
// terminal would.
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
                    assert!(col > width::display_width(&out), "backward move: {line:?}");
                    out.push_str(&" ".repeat(col - 1 - width::display_width(&out)));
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

// Rows of `snapshot` have no start time, so a shown Run time cell is `--`. Drop it to check the
// cells before it.
fn without_run_time(line: &str, header: &str) -> String {
    let line = line.trim_end();
    if visible(header).0.contains("Run time") {
        let rest = line.strip_suffix("--").unwrap_or_else(|| panic!("{line}"));
        rest.trim_end().to_owned()
    } else {
        line.to_owned()
    }
}

#[test]
fn progress_and_phase_start_at_same_columns() {
    let mut view = snapshot();
    for row in &mut view.runs {
        row.steps = vec!["build".into(); 20];
        row.progress = Progress {
            done: if row.state == State::Done { 20 } else { 1 },
            total: 20,
        };
    }
    let mut long = view.runs[3].clone();
    long.n = 7;
    long.step = Some(Step {
        index: 100,
        label: "P100".into(),
        id: "build".into(),
    });
    long.steps = vec!["build".into(); 200];
    long.progress = Progress {
        done: 100,
        total: 200,
    };
    view.runs.push(long);
    let mut single = view.runs[3].clone();
    single.n = 8;
    single.steps = vec!["build".into()];
    single.progress = Progress { done: 0, total: 1 };
    view.runs.push(single);
    let mut unknown = view.runs[3].clone();
    unknown.n = 9;
    unknown.steps.clear();
    unknown.step = None;
    unknown.progress = Progress { done: 0, total: 0 };
    view.runs.push(unknown);
    view.groups[2].count = 5;
    for cols in [60, 80, 120, 200] {
        for style in [
            PLAIN,
            Style {
                cursor_moves: false,
                ..STYLED
            },
            STYLED,
            Style {
                emoji: false,
                ..PLAIN
            },
            Style {
                emoji: false,
                ..STYLED
            },
        ] {
            let text = render::table(&view, cols, style);
            let header = text.lines().next().unwrap();
            let mut positions = vec![];
            let mut row_moves = vec![];
            for line in text.lines() {
                let (line, mut moves) = visible(line);
                assert!(width::display_width(&line) <= cols, "{cols}: {line}");
                let row = view
                    .runs
                    .iter()
                    .any(|row| line.starts_with(render::state_symbol(row.state, style.emoji)));
                if !row {
                    continue;
                }
                // The Run time cell starts with a move.
                let stripped = without_run_time(&line, header);
                if stripped != line.trim_end() {
                    moves.pop();
                }
                let line = stripped;
                // At these widths each row ends in its clock, then its Run time.
                if line.ends_with("1m") || line.ends_with("--") {
                    let clock =
                        width::display_width(line.trim_end_matches("1m").trim_end_matches("--"));
                    // When the Started at column fits, it takes its ten-cell header and a column gap.
                    let id = if header.contains("Started at") { 11 } else { 0 };
                    let step = clock - id - 12; // Four percentage cells, separator, P100 and a column gap.
                    let at = |col| {
                        line.char_indices()
                            .find(|(byte, _)| width::display_width(&line[..*byte]) == col)
                            .map(|(byte, _)| byte)
                            .unwrap()
                    };
                    let step_text = &line[at(step)..at(clock - id)];
                    let id_text = &line[at(clock - id)..at(clock)];
                    let number: usize = line.split_whitespace().nth(1).unwrap().parse().unwrap();
                    assert!(!line.contains("build"), "{cols}: {line}");
                    assert_eq!(id_text, if id > 0 { "--         " } else { "" }, "{line}");
                    if number == 9 {
                        assert!(step_text.trim().is_empty(), "{line}");
                    } else {
                        let (percent, phase) = match number {
                            1 | 4 => ("  5%", "P0"),
                            2 => ("  5%", "P1"),
                            3 => ("  5%", "P10"),
                            5 => ("  5%", "P4"),
                            6 => ("100%", "P11"),
                            7 => (" 50%", "P100"),
                            8 => ("  0%", "P0"),
                            _ => unreachable!(),
                        };
                        let separator = step_text.chars().nth(5).unwrap();
                        assert_eq!(separator, if style.emoji { '·' } else { '|' }, "{line}");
                        assert_eq!(
                            step_text,
                            format!("{percent} {separator} {phase:<4} "),
                            "{line}"
                        );
                    }
                    assert!(!line.contains(['█', '░']));
                    positions.push((step, clock));
                    if style.cursor_moves {
                        assert!((5..=7).contains(&moves.len()), "{cols}: {moves:?}");
                        assert_eq!(moves[moves.len() - 2 - usize::from(id > 0)] - 1, step);
                        if id > 0 {
                            assert_eq!(moves[moves.len() - 2] - 1, clock - id);
                        }
                        assert_eq!(moves[moves.len() - 1] - 1, clock);
                        row_moves.push(moves);
                    }
                }
            }
            assert_eq!(positions.len(), 9);
            assert!(
                positions.windows(2).all(|p| p[0] == p[1]),
                "{cols} {style:?}: {positions:?}\n{text}"
            );
            assert!(row_moves.windows(2).all(|p| p[0] == p[1]));
            assert!(text.contains("P10"));
            assert!(text.contains("P11"));
            assert!(text.contains("P100"));
        }
    }
}

#[test]
fn percentage_padding_matches_the_widest_displayed_percentage() {
    for (larger, expected) in [
        (9, ["5%", "9%"]),
        (90, [" 5%", "90%"]),
        (100, ["  5%", "100%"]),
    ] {
        let mut view = snapshot();
        view.runs.truncate(3);
        for (row, done) in view.runs.iter_mut().zip([5, larger]) {
            row.progress = Progress { done, total: 100 };
            row.step.as_mut().unwrap().label = "P1".into();
        }
        view.runs[2].progress = Progress {
            done: 100,
            total: 0,
        };
        let mut hidden = view.runs[0].clone();
        hidden.state = State::Done;
        hidden.group = "done";
        hidden.progress = Progress {
            done: 100,
            total: 100,
        };
        view.runs.push(hidden);
        for (group, count) in view.groups.iter_mut().zip([1, 2, 0, 0, 0]) {
            group.count = count;
        }
        for style in [
            PLAIN,
            STYLED,
            Style {
                emoji: false,
                ..PLAIN
            },
            Style {
                emoji: false,
                ..STYLED
            },
        ] {
            let text = render::table(&view, 120, style);
            let lines: Vec<_> = text.lines().map(|line| visible(line).0).collect();
            let header = &lines[0];
            let phase_col = width::display_width(&header[..header.find("Phase").unwrap()]);
            let separator = if style.emoji { '·' } else { '|' };
            let mut label_columns = vec![];
            for (row, percent) in view.runs.iter().zip(expected) {
                let line = lines
                    .iter()
                    .find(|line| line.starts_with(render::state_symbol(row.state, style.emoji)))
                    .unwrap();
                let start = line
                    .char_indices()
                    .find(|(byte, _)| width::display_width(&line[..*byte]) == phase_col)
                    .unwrap()
                    .0;
                assert!(
                    line[start..].starts_with(&format!("{percent} {separator} P1")),
                    "{line}\n{header}"
                );
                label_columns.push(width::display_width(&line[..line.find("P1").unwrap()]));
            }
            assert_eq!(label_columns[0], label_columns[1], "{text}");
        }
    }
}

#[test]
fn progress_floors_clamps_and_leaves_zero_total_blank() {
    let mut view = snapshot();
    view.runs[1].progress = Progress {
        done: 13,
        total: 12,
    };
    view.runs[3].progress = Progress {
        done: usize::MAX / 2,
        total: usize::MAX,
    };
    view.runs[4].progress = Progress { done: 3, total: 0 };
    for style in [
        PLAIN,
        Style {
            cursor_moves: false,
            ..STYLED
        },
        STYLED,
        Style {
            emoji: false,
            ..PLAIN
        },
        Style {
            emoji: false,
            ..STYLED
        },
    ] {
        let text = render::table(&view, 120, style);
        let lines: Vec<_> = text.lines().map(|line| visible(line).0).collect();
        let separator = if style.emoji { '·' } else { '|' };
        for (state, expected) in [
            (State::Waiting, Some(("  0%", "P0"))),
            (State::Stalled, Some(("100%", "P1"))),
            (State::Failed, Some((" 83%", "P10"))),
            (State::Working, Some((" 49%", "P0"))),
            (State::Idle, None),
            (State::Done, Some(("100%", "P11"))),
        ] {
            let row = lines
                .iter()
                .find(|line| line.starts_with(render::state_symbol(state, style.emoji)))
                .unwrap();
            let row = &without_run_time(row, &lines[0]);
            let clock = width::display_width(row.trim_end_matches("1m").trim_end_matches("--"));
            let at = |col| {
                row.char_indices()
                    .find(|(byte, _)| width::display_width(&row[..*byte]) == col)
                    .map(|(byte, _)| byte)
                    .unwrap()
            };
            // The longest visible phase is P11, so the phase cell is ten cells wide.
            // The Started at cell holds `--`, padding to its header and a column gap.
            let cell = &row[at(clock - 22)..at(clock - 11)];
            let started = &row[at(clock - 11)..at(clock)];
            assert_eq!(started, "--         ", "{row}");
            if let Some((percent, phase)) = expected {
                assert_eq!(cell, format!("{percent} {separator} {phase:<3} "), "{row}");
            } else {
                assert!(cell.trim().is_empty(), "{row}");
            }
        }
    }
}

#[test]
fn width_emoji_two_zero_width_marks_zero() {
    for text in ["🙋", "⚙️", "✅", "❌", "🧊", "⏸️", "界", "Ａ"] {
        assert_eq!(width::display_width(text), 2, "{text}");
    }
    assert_eq!(width::display_width("\u{301}\u{200d}\u{fe0e}\u{fe0f}"), 0);
    assert_eq!(width::display_width("e\u{301}"), 1);
    assert_eq!(width::display_width("👩\u{200d}💻"), 2);
    // VS16 requests emoji presentation only for an emoji-capable base.
    assert_eq!(width::display_width("a\u{fe0f}"), 1);
    assert_eq!(width::display_width("©\u{fe0f}"), 2);
}

#[test]
fn cut_end_with_ellipsis() {
    assert_eq!(width::cut_end("abcdef", 4), "abc…");
    assert_eq!(width::cut_end("界界界", 4), "界…");
    assert_eq!(width::cut_end("e\u{301}abc", 2), "e\u{301}…");
    assert_eq!(width::cut_end("⚙️abc", 3), "⚙️…");
    assert_eq!(width::cut_end("abc", 0), "");
    assert_eq!(width::cut_end("abc", 1), "…");
    assert_eq!(width::cut_end("abc", 3), "abc");
}

#[test]
fn cut_branch_middle() {
    assert_eq!(
        width::cut_middle("feat/324-support-existing", 18),
        "feat/324-…existing"
    );
    assert_eq!(width::cut_middle("e\u{301}bcdef", 4), "e\u{301}b…f");
    for cols in 0..25 {
        assert!(width::display_width(&width::cut_middle("feat/工具-⚙️-existing", cols)) <= cols);
    }
}

#[test]
fn ascii_one_symbol() {
    for (state, symbol) in [
        (State::Waiting, "?"),
        (State::Stalled, "~"),
        (State::Failed, "!"),
        (State::Working, "*"),
        (State::Idle, "-"),
        (State::Done, "+"),
        (State::Stopped, "="),
        (State::Abandoned, "z"),
    ] {
        assert_eq!(render::state_symbol(state, false), symbol);
        assert_eq!(width::display_width(symbol), 1);
    }
    // Use ASCII source text so any emoji in the output came from the renderer.
    let mut view = snapshot();
    for row in &mut view.runs {
        row.repo = "repository".into();
        row.branch = Some("topic".into());
        row.request = "Synthetic request".into();
    }
    let text = render::table(
        &view,
        80,
        Style {
            emoji: false,
            ..PLAIN
        },
    );
    assert!(!text.contains(['█', '░', '🙋', '⚙', '✅', '❌', '🧊', '⏸']));
    for symbol in ["?", "~", "!", "*", "-", "+"] {
        assert!(
            text.lines().any(|line| line.starts_with(symbol)),
            "{symbol}: {text}"
        );
    }
}

#[test]
fn tab_title_shows_the_most_urgent_state() {
    use State::*;
    let ascii = Style {
        emoji: false,
        ..PLAIN
    };
    for (states, emoji, plain) in [
        (&[][..], "ADLC dashboard", "ADLC dashboard"),
        (&[Done, Abandoned][..], "ADLC dashboard", "ADLC dashboard"),
        (
            &[Idle, Working, Done][..],
            "ADLC dashboard",
            "ADLC dashboard",
        ),
        (
            &[Working, Stalled][..],
            "🧊 1 · ADLC dashboard",
            "~ 1 | ADLC dashboard",
        ),
        (
            &[Stalled, Failed, Failed][..],
            "❌ 2 · ADLC dashboard",
            "! 2 | ADLC dashboard",
        ),
        (
            &[Failed, Waiting, Waiting][..],
            "🙋 2 · ADLC dashboard",
            "? 2 | ADLC dashboard",
        ),
    ] {
        let template = snapshot().runs.remove(0);
        let runs: Vec<Row> = states
            .iter()
            .map(|state| Row {
                state: *state,
                group: state.group(),
                ..template.clone()
            })
            .collect();
        assert_eq!(render::tab_title(&runs, PLAIN), emoji, "{states:?}");
        assert_eq!(render::tab_title(&runs, ascii), plain, "{states:?}");
    }
}

fn tab_row(state: State, run: &str, started: u64, last_event: u64) -> Row {
    let mut row = snapshot().runs.remove(0);
    row.state = state;
    row.group = state.group();
    row.run = run.into();
    row.request = "Add note".into();
    row.status = match state {
        State::Done => RunStatus::Finished,
        State::Stopped => RunStatus::Stopped,
        _ => RunStatus::Open,
    };
    row.times.started = started;
    row.times.last_event = last_event;
    row
}

#[test]
fn tab_report_picks_the_first_group() {
    use State::*;
    // (states, root state, kind, label)
    for (states, state, kind, label) in [
        (&[][..], "clear", None, None),
        (&[Done, Abandoned, Stopped][..], "clear", None, None),
        (&[Idle][..], "idle", None, Some("1 idle")),
        (&[Idle, Idle][..], "idle", None, Some("2 idle")),
        (&[Working][..], "working", None, Some("1 working")),
        (
            &[Starting, Working, Working][..],
            "working",
            None,
            Some("3 working"),
        ),
        (&[Failed][..], "error", None, Some("1 failed")),
        (&[Failed, Failed][..], "error", None, Some("2 failed")),
        (&[Stalled][..], "error", None, Some("1 stalled")),
        (&[Stalled, Stalled][..], "error", None, Some("2 stalled")),
        (
            &[Failed, Stalled][..],
            "error",
            None,
            Some("1 failed, 1 stalled"),
        ),
        (
            &[Stalled, Failed, Failed][..],
            "error",
            None,
            Some("2 failed, 1 stalled"),
        ),
        (&[Working, Failed][..], "error", None, Some("1 failed")),
        (
            &[Waiting][..],
            "blocked",
            Some("question"),
            Some("1 waits for you"),
        ),
        (
            &[Waiting, Waiting][..],
            "blocked",
            Some("question"),
            Some("2 wait for you"),
        ),
        (
            &[Working, Idle, Failed, Waiting, Waiting][..],
            "blocked",
            Some("question"),
            Some("2 wait for you"),
        ),
        (
            &[Done, Working, Idle][..],
            "working",
            None,
            Some("1 working"),
        ),
        (&[Done, Idle, Idle][..], "idle", None, Some("2 idle")),
    ] {
        let rows: Vec<Row> = states
            .iter()
            .enumerate()
            .map(|(i, state)| tab_row(*state, &format!("T-{i:026}"), 0, NOW))
            .collect();
        let report = render::tab_report(&rows, 0);
        assert_eq!(report.state, state, "{states:?}");
        assert_eq!(report.kind, kind, "{states:?}");
        assert_eq!(report.label.as_deref(), label, "{states:?}");
    }

    // Each open run has one child, in row order, and closed runs have none.
    let mut rows = vec![
        tab_row(Waiting, "T-wait", 0, NOW),
        tab_row(Working, "T-work", 0, NOW),
        tab_row(Idle, "T-idle", 0, NOW),
        tab_row(Done, "T-done", 0, NOW),
    ];
    rows[1].request = "Fix bug".into();
    let report = render::tab_report(&rows, 0);
    assert_eq!(report.state, "blocked");
    let children: Vec<(&str, &str, &str)> = report
        .children
        .iter()
        .map(|child| (child.id.as_str(), child.state, child.title.as_str()))
        .collect();
    assert_eq!(
        children,
        vec![
            ("T-wait", "blocked", "Add note"),
            ("T-work", "working", "Fix bug"),
            ("T-idle", "idle", "Add note"),
        ]
    );
}

#[test]
fn tab_report_ends_a_new_failure() {
    use State::*;
    let now = NOW;
    // (name, rows, seen_at, root state, label)
    for (name, rows, seen_at, state, label) in [
        (
            "a failed run is new",
            vec![tab_row(Failed, "T-a", 0, now)],
            now - 1,
            "error",
            "1 failed",
        ),
        (
            "a key press at the failure time ends it",
            vec![tab_row(Failed, "T-a", 0, now)],
            now,
            "idle",
            "1 idle",
        ),
        (
            "a key press after the failure ends it",
            vec![tab_row(Failed, "T-a", 0, now)],
            now + 5,
            "idle",
            "1 idle",
        ),
        (
            "a later run start ends it",
            vec![
                tab_row(Failed, "T-a", 0, now),
                tab_row(Done, "T-b", now + 1, now + 1),
            ],
            0,
            "idle",
            "1 idle",
        ),
        (
            "a run started at the failure time ends it",
            vec![
                tab_row(Failed, "T-a", 0, now),
                tab_row(Done, "T-b", now, now),
            ],
            0,
            "idle",
            "1 idle",
        ),
        (
            "a stalled run is new at last event plus STALL_AFTER",
            vec![tab_row(Stalled, "T-a", 0, now - STALL_AFTER)],
            now - 1,
            "error",
            "1 stalled",
        ),
        (
            "a key press at the stalled failure time ends it",
            vec![tab_row(Stalled, "T-a", 0, now - STALL_AFTER)],
            now,
            "idle",
            "1 idle",
        ),
        (
            "a stalled run is new before STALL_AFTER",
            vec![tab_row(Stalled, "T-a", 0, now - STALL_AFTER + 1)],
            now,
            "error",
            "1 stalled",
        ),
        (
            "a later start ends a stalled failure",
            vec![
                tab_row(Stalled, "T-a", 0, now - STALL_AFTER),
                tab_row(Done, "T-b", now + 1, now + 1),
            ],
            0,
            "idle",
            "1 idle",
        ),
        (
            "a key press ends only failures it saw",
            vec![
                tab_row(Failed, "T-a", 0, now - 10),
                tab_row(Stalled, "T-b", 0, now - STALL_AFTER),
            ],
            now - 5,
            "error",
            "1 stalled",
        ),
        (
            "a later start ends only failures before it",
            vec![
                tab_row(Failed, "T-a", 0, now),
                tab_row(Done, "T-b", now + 1, now + 1),
                tab_row(Failed, "T-c", 0, now + 2),
            ],
            0,
            "error",
            "1 failed",
        ),
        (
            "a seen failure counts in the idle group",
            vec![
                tab_row(Failed, "T-a", 0, now - 10),
                tab_row(Idle, "T-b", 0, now),
            ],
            now - 5,
            "idle",
            "2 idle",
        ),
    ] {
        let report = render::tab_report(&rows, seen_at);
        assert_eq!(report.state, state, "{name}");
        assert_eq!(report.label.as_deref(), Some(label), "{name}");
    }

    // A later starting run makes the tab working, and the seen failure shows as idle in its
    // own status. A new failure keeps error in its own status.
    let rows = vec![
        tab_row(Failed, "T-failed", 0, now),
        tab_row(Starting, "T-starting", now + 1, now + 1),
    ];
    let report = render::tab_report(&rows, 0);
    assert_eq!(
        report
            .children
            .iter()
            .map(|child| (child.id.as_str(), child.state))
            .collect::<Vec<_>>(),
        vec![("T-failed", "idle"), ("T-starting", "working")]
    );
    let rows = vec![
        tab_row(Failed, "T-failed", 0, now),
        tab_row(Idle, "T-idle", 0, now),
    ];
    let report = render::tab_report(&rows, now - 1);
    assert_eq!(report.state, "error");
    assert_eq!(
        report
            .children
            .iter()
            .map(|child| (child.id.as_str(), child.state))
            .collect::<Vec<_>>(),
        vec![("T-failed", "error"), ("T-idle", "idle")]
    );
}

#[test]
fn tab_escapes() {
    use State::*;
    let now = NOW;
    let mut wait = tab_row(Waiting, "T-wait", 0, now);
    wait.request = "Add note".into();
    let mut work = tab_row(Working, "T-work", 0, now);
    work.request = "Fix bug".into();
    let both = render::tab_report(&[wait.clone(), work.clone()], 0);
    let first = render::tab_escapes(None, &both);
    assert_eq!(
        first,
        concat!(
            "\x1b]7501;state=blocked:id=T-wait:title=QWRkIG5vdGU=\x1b\\",
            "\x1b]7501;state=working:id=T-work:title=Rml4IGJ1Zw==\x1b\\",
            "\x1b]7501;state=blocked:kind=question:app=adlc:msg=MSB3YWl0cyBmb3IgeW91\x1b\\",
            "\x1b]9;4;3\x07",
        )
    );
    let child1 = first.find("state=blocked:id=T-wait").unwrap();
    let child2 = first.find("state=working:id=T-work").unwrap();
    let root = first.find("app=adlc:msg=").unwrap();
    let spinner = first.find("\x1b]9;4;3\x07").unwrap();
    assert!(
        child1 < child2 && child2 < root && root < spinner,
        "{first:?}"
    );

    // Nothing changed: write nothing.
    assert_eq!(render::tab_escapes(Some(&both), &both), "");

    // One run leaves while the spinner stays on: clear it, write the rest, no spinner again.
    let only_work = render::tab_report(&[work.clone()], 0);
    assert_eq!(
        render::tab_escapes(Some(&both), &only_work),
        concat!(
            "\x1b]7501;state=clear:id=T-wait\x1b\\",
            "\x1b]7501;state=working:id=T-work:title=Rml4IGJ1Zw==\x1b\\",
            "\x1b]7501;state=working:app=adlc:msg=MSB3b3JraW5n\x1b\\",
        )
    );

    // The spinner turns off when no run waits or works.
    let mut idle = work.clone();
    idle.state = State::Idle;
    idle.group = idle.state.group();
    let idle_report = render::tab_report(&[idle.clone()], 0);
    assert_eq!(
        render::tab_escapes(Some(&only_work), &idle_report),
        concat!(
            "\x1b]7501;state=idle:id=T-work:title=Rml4IGJ1Zw==\x1b\\",
            "\x1b]7501;state=idle:app=adlc:msg=MSBpZGxl\x1b\\",
            "\x1b]9;4;0\x07",
        )
    );
    // The spinner turns on again when a run works.
    assert_eq!(
        render::tab_escapes(Some(&idle_report), &only_work),
        concat!(
            "\x1b]7501;state=working:id=T-work:title=Rml4IGJ1Zw==\x1b\\",
            "\x1b]7501;state=working:app=adlc:msg=MSB3b3JraW5n\x1b\\",
            "\x1b]9;4;3\x07",
        )
    );
    // The first report sets the spinner off when no run waits or works.
    assert_eq!(
        render::tab_escapes(None, &idle_report),
        concat!(
            "\x1b]7501;state=idle:id=T-work:title=Rml4IGJ1Zw==\x1b\\",
            "\x1b]7501;state=idle:app=adlc:msg=MSBpZGxl\x1b\\",
            "\x1b]9;4;0\x07",
        )
    );
    // An idle change keeps the spinner off.
    let mut idle2 = idle.clone();
    idle2.run = "T-idle".into();
    let two_idle = render::tab_report(&[idle, idle2], 0);
    assert_eq!(
        render::tab_escapes(Some(&idle_report), &two_idle),
        concat!(
            "\x1b]7501;state=idle:id=T-work:title=Rml4IGJ1Zw==\x1b\\",
            "\x1b]7501;state=idle:id=T-idle:title=Rml4IGJ1Zw==\x1b\\",
            "\x1b]7501;state=idle:app=adlc:msg=MiBpZGxl\x1b\\",
        )
    );
    // A failed run sends no spinner.
    let failed = tab_row(Failed, "T-failed", 0, now);
    let error = render::tab_report(std::slice::from_ref(&failed), 0);
    assert_eq!(
        render::tab_escapes(Some(&idle_report), &error),
        concat!(
            "\x1b]7501;state=clear:id=T-work\x1b\\",
            "\x1b]7501;state=error:id=T-failed:title=QWRkIG5vdGU=\x1b\\",
            "\x1b]7501;state=error:app=adlc:msg=MSBmYWlsZWQ=\x1b\\",
        )
    );
    // A working run keeps the spinner on while another run fails, on the first report and
    // when the failure appears next to the work.
    let work_failed = render::tab_report(&[failed, work], 0);
    assert_eq!(work_failed.state, "error");
    let spinning = concat!(
        "\x1b]7501;state=error:id=T-failed:title=QWRkIG5vdGU=\x1b\\",
        "\x1b]7501;state=working:id=T-work:title=Rml4IGJ1Zw==\x1b\\",
        "\x1b]7501;state=error:app=adlc:msg=MSBmYWlsZWQ=\x1b\\",
        "\x1b]9;4;3\x07",
    );
    assert_eq!(render::tab_escapes(None, &work_failed), spinning);
    assert_eq!(render::tab_escapes(Some(&error), &work_failed), spinning);
    // A clear report clears each run that left, then the root and the spinner.
    let clear = render::tab_report(&[], 0);
    assert_eq!(
        render::tab_escapes(Some(&both), &clear),
        concat!(
            "\x1b]7501;state=clear:id=T-wait\x1b\\",
            "\x1b]7501;state=clear:id=T-work\x1b\\",
            "\x1b]7501;state=clear\x1b\\",
            "\x1b]9;4;0\x07",
        )
    );
    // Quitting clears the status and the spinner.
    assert_eq!(
        render::tab_clear(),
        "\x1b]7501;state=clear\x1b\\\x1b]9;4;0\x07"
    );
}

/// The Claude Code session that [`colour_only_ignores_the_session_variables_of_the_test_process`]
/// names. The colour test records it in its repository, as a session-start hook of an outer
/// Claude Code session would.
const OUTER_SESSION: &str = "synthetic-outer-session";

#[test]
fn colour_only_on_terminal_and_no_color() {
    for terminal in [false, true] {
        for no_color in [false, true] {
            let style = Style::detect(
                terminal,
                no_color,
                false,
                Some("xterm-256color"),
                Some("en_US.UTF-8"),
            );
            assert_eq!(style.color, terminal && !no_color && !cfg!(windows));
            assert_eq!(style.bold, terminal && !cfg!(windows));
            assert_eq!(style.cursor_moves, terminal && !cfg!(windows));
        }
    }
    for (ascii, term, locale) in [
        (true, "xterm", "C.UTF-8"),
        (false, "dumb", "C.UTF-8"),
        (false, "xterm", "C"),
    ] {
        assert!(!Style::detect(true, false, ascii, Some(term), Some(locale)).emoji);
    }
    let path = support::scratch_repo("render-pipe");
    // A session-start record of an outer session. A core that sees that session id without the
    // harness marker refuses, so the record shows that no session id reaches ADLC.
    let records = adlc::launch_env::records_dir(&path.join(".git"));
    std::fs::create_dir_all(&records).unwrap();
    let name: String = OUTER_SESSION.bytes().map(|b| format!("{b:02x}")).collect();
    std::fs::write(records.join(format!("{name}.json")), "{}").unwrap();
    let run = "T-00000000000000000000000001";
    let dir = path.join(".git/adlc-next/runs").join(run);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("state.json"),
        serde_json::json!({"run":run,"request":"Synthetic pipe check","branch":"topic","session":"synthetic","open":0,"status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]}).to_string(),
    ).unwrap();
    std::fs::write(
        dir.join("step-table.json"),
        r#"{"steps":["build","review"]}"#,
    )
    .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    // This row is stalled for 34 minutes, with 75 minutes of active step time, so it has a red
    // elapsed time on a terminal. Test real row output, not just a header, with and without
    // NO_COLOR in the subprocess environment.
    std::fs::write(
        dir.join("log.jsonl"),
        format!(
            "{}\n{}\n",
            serde_json::json!({"ts":now - 109 * 60_000 - 15_000,"request":{"op":"start"},"reply":{"ok":true,"step":"build"}}),
            serde_json::json!({"ts":now - 34 * 60_000,"request":{"op":"next"},"reply":{"ok":true,"step":"build"}}),
        ),
    ).unwrap();
    for no_color in [false, true] {
        let mut cmd = support::command();
        cmd.current_dir(&path)
            .args(["dashboard", "--once"])
            .env("TERM", "xterm-256color")
            .env("LC_ALL", "C.UTF-8")
            .env("COLUMNS", "60")
            .env("HOME", &path)
            .env("USERPROFILE", &path)
            .env("XDG_STATE_HOME", path.join("state"))
            .env("ADLC_NEXT_REPOS", "");
        if no_color {
            cmd.env("NO_COLOR", "1");
        } else {
            cmd.env_remove("NO_COLOR");
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(!out.stdout.contains(&27));
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("Phase") && text.contains("Started at"));
        assert!(text.contains("P4 Build"));
        assert!(text.contains("1h 15m"), "{text}");
        assert!(text.lines().all(|line| width::display_width(line) <= 60));
    }
    #[cfg(unix)]
    {
        use std::process::Command;
        let probe = Command::new("script").arg("--version").output();
        if let Err(error) = &probe
            && error.kind() == std::io::ErrorKind::NotFound
        {
            adlc_conformance::test_env::skip(
                "dashboard pty colour check",
                "the program `script`",
                "Install script (util-linux).",
            );
            return;
        }
        probe.unwrap();
        for value in [None, Some("1"), Some("")] {
            // `script` gives ADLC its whole environment, so it starts with an empty one.
            let mut command = adlc_conformance::core::clean_command("script");
            if cfg!(target_os = "macos") {
                command.args(["-q", "/dev/null", support::BIN, "dashboard", "--once"]);
            } else {
                let binary = format!("'{}' dashboard --once", support::BIN.replace('\'', "'\\''"));
                command.args(["-q", "-e", "-c", &binary, "/dev/null"]);
            }
            command
                .current_dir(&path)
                .env("TERM", "xterm-256color")
                .env("LC_ALL", "C.UTF-8")
                .env("COLUMNS", "80")
                .env("HOME", &path)
                .env("USERPROFILE", &path)
                .env("XDG_STATE_HOME", path.join("state"));
            if let Some(value) = value {
                command.env("NO_COLOR", value);
            }
            let out = command.output().unwrap();
            assert!(out.status.success(), "{out:?}");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(
                text.contains("P4 Build") && text.contains("Started at"),
                "{text:?}"
            );
            assert_eq!(
                text.contains("\x1b[31m"),
                value != Some("1"),
                "NO_COLOR={value:?}: {text:?}"
            );
        }
    }
}

/// An agent session sets harness and session variables, and can add git config with
/// `GIT_CONFIG_COUNT`. A test process started in such a session must not hand them to the cores
/// that the colour test starts. Each case runs the colour test in a child test process that has
/// one of them, or all of them, set.
#[test]
fn colour_only_ignores_the_session_variables_of_the_test_process() {
    const TEST: &str = "colour_only_on_terminal_and_no_color";
    let scratch = support::scratch_repo("render-pipe-outer-env");
    // An injected global ignore that covers the run documents: a core that reads it refuses to start.
    let ignore = scratch.join("outer-ignore");
    std::fs::write(&ignore, ".adlc/\n").unwrap();
    let ignore = ignore.to_str().unwrap();
    let git_config = [
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "core.excludesFile"),
        ("GIT_CONFIG_VALUE_0", ignore),
    ];
    let all = [
        ("CLAUDECODE", "1"),
        ("CLAUDE_CODE_SESSION_ID", OUTER_SESSION),
        ("ADLC_NEXT_HARNESS", "claude-code"),
        ("ADLC_NEXT_SESSION", OUTER_SESSION),
        git_config[0],
        git_config[1],
        git_config[2],
    ];
    let cases: [&[(&str, &str)]; 6] = [
        &[("CLAUDECODE", "1")],
        &[("CLAUDE_CODE_SESSION_ID", OUTER_SESSION)],
        &[("ADLC_NEXT_HARNESS", "claude-code")],
        &[("ADLC_NEXT_SESSION", OUTER_SESSION)],
        &git_config,
        &all,
    ];
    for case in cases {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                format!("dashboard_render::{TEST}").as_str(),
                "--nocapture",
            ])
            .envs(case.iter().copied())
            .output()
            .unwrap();
        assert!(out.status.success(), "{case:?}: {out:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("1 passed"),
            "{case:?}: the colour test did not run: {stdout}"
        );
    }
}

#[test]
fn time_in_step_yellow_then_red() {
    let mut view = snapshot();
    // The step's age, the run's start and the colour. Only In step is coloured: an old run
    // with a young step has no colour.
    for (age, started, code) in [
        (45 * 60_000 - 1, 0, None),
        (45 * 60_000, 0, Some("33")),
        (75 * 60_000 - 1, 0, Some("33")),
        (75 * 60_000, 0, Some("31")),
        (60_000, NOW - 80 * 60_000, None),
        (45 * 60_000, NOW - 80 * 60_000, Some("33")),
    ] {
        for row in &mut view.runs {
            row.times.step_since = NOW - age;
            row.times.started = started;
        }
        let text = render::table(&view, 100, STYLED);
        assert!(
            visible(text.lines().next().unwrap()).0.contains("Run time"),
            "{text}"
        );
        assert_eq!(text.contains("\x1b[33m"), code == Some("33"));
        assert_eq!(text.contains("\x1b[31m"), code == Some("31"));
    }
}

#[test]
fn session_gone_red() {
    let mut view = snapshot();
    view.runs[0].session.gone = Some(true);
    assert!(render::table(&view, 80, STYLED).contains("\x1b[31msession gone\x1b[0m"));
    assert!(render::table(&view, 80, PLAIN).contains("session gone"));
}

#[test]
fn group_lines_dimmed_with_counts() {
    let mut view = snapshot();
    let text = render::table(&view, 100, STYLED);
    for label in [
        "Waiting for you (1)",
        "Stalled and failed (2)",
        "Working and idle (2)",
        "Done (1)",
    ] {
        assert!(text.contains(&format!("\x1b[2m{label}\x1b[0m")), "{text:?}");
    }
    assert!(!text.contains("Abandoned (0)"));
    assert!(text.contains("Hidden: 12 done, 3 abandoned"));
    view.runs[0].state = State::Abandoned;
    view.runs[0].group = "abandoned";
    view.groups[0].count = 0;
    view.groups[4].count = 1;
    let text = render::table(&view, 100, STYLED);
    assert!(text.contains("\x1b[2mAbandoned (1)\x1b[0m"));
    assert!(text.lines().any(|l| l.starts_with("\x1b[2m💤")));
}

#[test]
fn headers_bold_capitalised() {
    for style in [PLAIN, STYLED] {
        let text = render::table(&snapshot(), 100, style);
        let header = text.lines().next().unwrap();
        let (plain, _) = visible(header);
        for title in [
            "#",
            "Repo",
            "Request",
            "Phase",
            "Started at",
            "In step",
            "Run time",
        ] {
            assert!(plain.contains(title), "{plain}");
        }
        assert!(!plain.contains("Branch"), "{plain}");
        assert_eq!(header.contains("\x1b[1m"), style.bold);
    }
}

#[test]
fn narrow_width_never_overflows() {
    let mut view = snapshot();
    view.runs[0].request = "Synthetic\nrequest\x1b[31m\t界".into();
    for cols in [1, 8, 20, 40] {
        for style in [PLAIN, STYLED] {
            for line in render::table(&view, cols, style).lines() {
                let (plain, moves) = visible(line);
                // A row is wider than the terminal only when the state symbol and the least
                // Request cannot fit.
                if width::display_width(&plain) > cols {
                    assert!(cols < 2 + 1 + 6, "{cols}: {line:?}");
                }
                assert!(moves.iter().all(|c| *c <= cols));
            }
        }
    }
}

#[test]
fn cli_ascii_flag_and_help() {
    let path = support::scratch_repo("render-ascii");
    let out = support::command()
        .current_dir(&path)
        .args(["dash", "--once", "--ascii"])
        .env("HOME", &path)
        .env("USERPROFILE", &path)
        .env("ADLC_NEXT_REPOS", "")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let out = support::command().arg("--help").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("[--ascii]"));
}

#[test]
fn plain_sample_at_100_columns() {
    // Also supplies a reproducible example for the slice's handoff.
    println!("{}", render::table(&snapshot(), 100, PLAIN));
    assert_eq!(
        dashboard::plain(&snapshot()),
        render::table(&snapshot(), 80, PLAIN)
    );
}

#[test]
fn huge_width_is_bounded_before_allocating() {
    // Check the small layout first: a red test must not allocate an enormous table.
    for cols in [10_000_000, usize::MAX] {
        let layout = render::layout(cols);
        assert!(layout.cells.iter().sum::<usize>() <= 1000);
        let text = render::table(&snapshot(), cols, PLAIN);
        assert!(text.len() < 30_000);
        assert!(text.lines().all(|line| width::display_width(line) <= 1000));
    }
}

#[test]
fn width_and_no_color_environment_policy() {
    const CHILD: &str = "ADLC_TEST_RENDER_ENV";
    if std::env::var_os(CHILD).is_some() {
        assert_eq!(render::terminal_columns(false), 1000);
        let style = Style::from_env(true, false);
        let disabled = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        assert_eq!(style.color, !disabled && !cfg!(windows));
        assert_eq!(style.cursor_moves, !cfg!(windows));
        assert_eq!(style.bold, !cfg!(windows));
        return;
    }
    for value in [None, Some(""), Some("1")] {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "dashboard_render::width_and_no_color_environment_policy",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("COLUMNS", "99999999999")
            .env("TERM", "xterm")
            .env("LC_ALL", "C.UTF-8");
        if let Some(value) = value {
            command.env("NO_COLOR", value);
        } else {
            command.env_remove("NO_COLOR");
        }
        let out = command.output().unwrap();
        assert!(out.status.success(), "{value:?}: {out:?}");
        adlc_conformance::test_env::assert_ran_one_test(&out);
    }
}

#[test]
fn ascii_truncation_adds_only_ascii() {
    let mut view = snapshot();
    for row in &mut view.runs {
        row.repo = "long-synthetic-repository".into();
        row.branch = Some("feat/long-synthetic-branch-name".into());
        row.request = "A long synthetic request for truncation".into();
        row.step.as_mut().unwrap().id = "long-synthetic-step-name".into();
    }
    for cols in [1, 8, 20, 40, 60, 80] {
        let text = render::table(
            &view,
            cols,
            Style {
                emoji: false,
                ..PLAIN
            },
        );
        assert!(text.is_ascii(), "{cols}: {text}");
        if cols == 80 {
            assert!(text.lines().any(|line| line.contains('~')), "{text}");
        }
        for line in text.lines() {
            // Only the state symbol and the least Request can exceed a very narrow terminal.
            if width::display_width(line) > cols {
                assert!(cols < 1 + 1 + 6, "{cols}: {line}");
            }
        }
    }
}

#[test]
fn unknown_schedule_has_blank_step_cell() {
    let mut view = snapshot();
    for row in &mut view.runs {
        row.steps.clear();
        row.step = None;
        row.progress = Progress { done: 0, total: 0 };
    }
    for style in [
        PLAIN,
        STYLED,
        Style {
            emoji: false,
            ..PLAIN
        },
        Style {
            emoji: false,
            ..STYLED
        },
    ] {
        let text = render::table(&view, 120, style);
        assert!(!text.contains("unknown step"));
        let rows: Vec<_> = text
            .lines()
            .filter(|line| {
                let plain = visible(line).0;
                plain.ends_with("1m") || plain.ends_with("--")
            })
            .collect();
        assert_eq!(rows.len(), 6);
        for row in rows {
            let (line, moves) = visible(row);
            assert!(!line.contains("N/A"), "{line}");
            if style.cursor_moves {
                // One move for each column after the state symbol, Run time included.
                assert_eq!(moves.len(), 7);
            } else {
                assert!(moves.is_empty());
            }
            assert!(!line.contains(['█', '░', '%', '·', '|']));
            assert!(!line.contains(" P"));
            assert!(!line.contains("build") && !line.contains("failed") && !line.contains("done"));
        }
    }
}

#[test]
fn joined_emoji_and_modifiers_are_indivisible() {
    for text in ["🇸🇪", "👍🏽", "👩‍💻", "👩🏽‍💻", "🏳️‍🌈"] {
        assert_eq!(width::display_width(text), 2, "{text}");
        assert_eq!(width::cut_end(&format!("{text}abc"), 3), format!("{text}…"));
        assert_eq!(width::cut_end(&format!("{text}abc"), 2), "…");
        assert_eq!(width::cut_middle(&format!("abc{text}"), 3), "a…");
        assert_eq!(width::cut_middle(&format!("abc{text}"), 4), "ab…");
        assert_eq!(
            width::cut_middle(&format!("abc{text}"), 5),
            format!("abc{text}")
        );
    }
    assert_eq!(width::display_width("🇸🇪🇦"), 4);
    assert_eq!(width::display_width("🏽"), 2);
}

#[test]
fn east_asian_extensions_and_zero_width_jamo() {
    for c in [
        '\u{a960}',
        '\u{a97f}',
        '\u{16fe0}',
        '\u{16fe4}',
        '\u{17000}',
        '\u{18cff}',
        '\u{18d00}',
        '\u{1aff0}',
        '\u{1b2ff}',
        '\u{1faff}',
        '\u{30000}',
    ] {
        assert_eq!(width::display_width(&c.to_string()), 2, "{c:?}");
    }
    for c in ['\u{1160}', '\u{11ff}', '\u{feff}'] {
        assert_eq!(width::display_width(&c.to_string()), 0, "{c:?}");
    }
}

#[test]
fn skin_tones_need_a_modifier_base() {
    for c in '\u{1f3fb}'..='\u{1f3ff}' {
        assert_eq!(width::display_width(&c.to_string()), 2);
        assert_eq!(width::display_width(&format!("a{c}")), 3);
        assert_eq!(width::display_width(&c.to_string().repeat(4)), 8);
        assert_eq!(width::display_width(&format!("👍{c}")), 2);
        assert_eq!(width::display_width(&format!("☝{c}")), 2);
        assert_eq!(width::display_width(&format!("a‍☝{c}")), 3);
        assert_eq!(width::display_width(&format!("a‍{c}")), 3);
        assert_eq!(width::display_width(&format!("👩‍{c}")), 4);
        assert_eq!(width::display_width(&format!("👩{c}‍💻")), 2);
        assert_eq!(width::display_width(&format!("🧊{c}")), 4);
        assert_eq!(width::display_width(&format!("🇦{c}")), 4);
        assert_eq!(width::display_width(&format!("👍{c}{c}")), 4);
        assert_eq!(width::cut_end(&format!("a{c}xyz"), 3), "a…");
    }
}

#[test]
fn mixed_zwj_sides_add_their_widths() {
    for (text, cells) in [
        ("a‍👩", 3),
        ("👩‍a", 3),
        ("a‍👩‍💻", 3),
        ("👩‍a‍👩", 5),
        ("a‍⚙️", 3),
        ("a‍⚙️‍👩", 3),
    ] {
        assert_eq!(width::display_width(text), cells, "{text:?}");
        assert_eq!(
            width::cut_end(&format!("{text}abc"), cells + 1),
            format!("{text}…")
        );
        assert_eq!(width::cut_end(&format!("{text}abc"), cells), "…");
    }
}

// Deliberately independent of the production width and unit parser. The payloads
// below contain no valid emoji joins, flag pairs or combining marks. Every wide
// scalar is counted separately; only known zero-width controls and the table's
// single-cell bar/ellipsis glyphs need exceptions.
fn conservative_cells(text: &str) -> usize {
    text.chars()
        .map(|c| match c {
            '\u{200d}' | '\u{fe0e}' | '\u{fe0f}' => 0,
            '█' | '░' | '…' => 1,
            c if c as u32 >= 0x1100 => 2,
            _ => 1,
        })
        .sum()
}

#[test]
fn adversarial_requests_never_overflow_independent_counter() {
    for payload in ["🏽", "a🏽", "a‍👩", "👩‍a", "🇦x"] {
        let mut view = snapshot();
        for row in &mut view.runs {
            row.request = payload.repeat(40);
        }
        for cols in 20..=120 {
            for style in [
                PLAIN,
                Style {
                    emoji: false,
                    ..PLAIN
                },
            ] {
                let text = render::table(&view, cols, style);
                for line in text.lines() {
                    assert!(
                        conservative_cells(line) <= cols
                            || (line.contains("feat/324-support-existing")
                                && (if style.emoji { 3 } else { 2 })
                                    + conservative_cells("feat/324-support-existing")
                                    > cols),
                        "{payload:?} at {cols}: {line:?} ({} cells)",
                        conservative_cells(line)
                    );
                }
            }
        }
    }
}

#[test]
fn narrow_header_clock_and_status_stay_aligned() {
    let view = snapshot();
    for cols in 8..60 {
        let text = render::table(&view, cols, STYLED);
        let header_moves = visible(text.lines().next().unwrap()).1;
        for line in text.lines().filter(|line| {
            let plain = visible(line).0;
            plain.ends_with("1m") || plain.ends_with("--")
        }) {
            let (plain, moves) = visible(line);
            assert!(
                width::display_width(&plain) <= cols
                    || (plain.contains("feat/324-support-existing")
                        && 3 + width::display_width("feat/324-support-existing") > cols)
            );
            assert_eq!(header_moves.last(), moves.last(), "{cols}: {text:?}");
        }
    }
    for cols in [20, 30] {
        let text = render::table(&view, cols, PLAIN);
        assert!(
            text.lines()
                .any(|line| line.starts_with("Stalled and failed")),
            "{cols}: {text}"
        );
        assert!(
            text.lines().any(|line| line.starts_with("Done (")),
            "{cols}: {text}"
        );
    }
    for cols in [40, 50] {
        let text = render::table(&view, cols, PLAIN);
        assert!(
            text.lines().any(|line| line.starts_with('✅')),
            "{cols}: {text}"
        );
        assert!(
            text.lines().any(|line| line.starts_with('❌')),
            "{cols}: {text}"
        );
    }
}

#[test]
fn row_numbers_and_long_labels_are_never_cut() {
    let mut view = snapshot();
    view.runs[0].n = 12345;
    view.runs[0].step.as_mut().unwrap().label = "P100".into();
    for cols in [20, 40, 60, 80, 120] {
        let text = render::table(&view, cols, PLAIN);
        let row = text.lines().find(|line| line.contains("12345")).unwrap();
        for part in row.split_whitespace() {
            if part.starts_with('1') && part != "1m" {
                assert_eq!(part, "12345", "{cols}: {row}");
            }
            if part.starts_with('P') {
                assert_eq!(part, "P100", "{cols}: {row}");
            }
        }
        if cols >= 60 {
            assert!(text.contains("12345"), "{cols}: {text}");
            assert!(text.contains("P100"), "{cols}: {text}");
        }
        for line in text.lines() {
            assert!(width::display_width(line) <= cols, "{cols}: {line}");
        }
    }
}

#[test]
fn the_table_has_no_branch_column_and_request_takes_the_space() {
    let mut view = snapshot();
    view.runs[0].branch = Some("feature/a-very-long-synthetic-branch-name".into());
    for cols in [8, 20, 40, 80, 120] {
        for style in [PLAIN, STYLED] {
            let text = render::table(&view, cols, style);
            assert!(!text.contains("feature/a-very-long"), "{cols}: {text}");
            assert!(!text.contains("Branch"), "{cols}: {text}");
        }
    }
    // A request longer than its lines wraps, then is cut at the end.
    let mut view = snapshot();
    view.runs[0].request = "x".repeat(400);
    let text = render::table(&view, 139, PLAIN);
    let lines: Vec<_> = text.lines().collect();
    let first = lines
        .iter()
        .position(|line| line.starts_with('🙋'))
        .unwrap();
    let request: Vec<_> = lines[first..first + render::REQUEST_LINES]
        .iter()
        .map(|line| {
            line.split_whitespace()
                .find(|part| part.starts_with('x'))
                .unwrap()
        })
        .collect();
    assert!(width::display_width(request[0]) >= 44, "{text}");
    assert!(request.last().unwrap().ends_with('…'), "{text}");
    assert!(
        !lines[first + render::REQUEST_LINES].contains('x'),
        "{text}"
    );
}

#[test]
fn wrap_breaks_after_spaces_then_inside_words_and_cuts_the_last_line() {
    for (text, cols, lines, expected) in [
        ("Add note", 20, 3, vec!["Add note"]),
        (
            "Build the plan in a file",
            10,
            3,
            vec!["Build the", "plan in a", "file"],
        ),
        (
            "one two three four five six",
            9,
            2,
            vec!["one two", "three…"],
        ),
        ("abcdefghijkl", 5, 3, vec!["abcde", "fghij", "kl"]),
        ("abcdefghijklmnopq", 5, 3, vec!["abcde", "fghij", "klmn…"]),
        (
            "Path /very/long/path/name",
            12,
            3,
            vec!["Path", "/very/long/p", "ath/name"],
        ),
        ("工具工具工具", 5, 2, vec!["工具", "工具…"]),
        ("anything long here", 6, 1, vec!["anyth…"]),
        ("  padded  words  ", 7, 3, vec!["padded", "words"]),
    ] {
        assert_eq!(width::wrap(text, cols, lines, '…'), expected, "{text:?}");
    }
    assert_eq!(width::wrap("abc", 0, 3, '…'), [""]);
    // A two-cell character that cannot fit in one cell does not loop.
    assert_eq!(width::wrap("工具", 1, 3, '…'), ["…"]);
}

#[test]
fn wrap_breaks_urls_across_lines_but_never_cuts_them_short() {
    let url = "https://example.test/acme/widgets/issues/123";
    for (text, cols, lines, expected) in [
        // A URL needs a fourth line, so the request takes it.
        (
            format!("See {url} now"),
            20,
            3,
            vec![
                "See",
                "https://example.test",
                "/acme/widgets/issues",
                "/123 now",
            ],
        ),
        // Text after the last URL can still go, with the mark.
        (
            format!("{url} and then a lot more words here"),
            20,
            3,
            vec![
                "https://example.test",
                "/acme/widgets/issues",
                "/123 and then a lot…",
            ],
        ),
        // Text before a URL stays, because the URL needs the lines after it.
        (
            format!("one two three four five six {url}"),
            10,
            2,
            vec![
                "one two",
                "three four",
                "five six",
                "https://ex",
                "ample.test",
                "/acme/widg",
                "ets/issues",
                "/123",
            ],
        ),
        // The mark never shortens a URL: with no room after it, it takes a line.
        (
            format!("{url} x"),
            22,
            2,
            vec!["https://example.test/a", "cme/widgets/issues/123", "…"],
        ),
        (
            "HTTPS://A.TEST/X".to_string(),
            4,
            1,
            vec!["HTTP", "S://", "A.TE", "ST/X"],
        ),
        // A bare scheme or another scheme is a plain word.
        (
            "https:// ftp://a.test/x".to_string(),
            5,
            3,
            vec!["https", "://", "ftp:…"],
        ),
    ] {
        assert_eq!(width::wrap(&text, cols, lines, '…'), expected, "{text:?}");
    }
    // A URL that fits shares its line with the words around it.
    let text = format!("{url} x y");
    assert_eq!(width::wrap(&text, 50, 1, '…'), [text.as_str()]);
}

#[test]
fn request_urls_show_in_full_and_link_on_a_capable_terminal() {
    let url = "https://example.test/acme/widgets/issues/123";
    let mut view = snapshot();
    view.runs.truncate(1);
    view.runs[0].request = format!("Fix the bug in {url}, then close it");
    // At 69 cells, Request keeps nine cells beside Run time.
    for cols in [69, 80, 100] {
        for (style, linked) in [(PLAIN, false), (STYLED, true)] {
            let text = render::table(&view, cols, style);
            let lines: Vec<_> = text.lines().collect();
            let first = lines
                .iter()
                .position(|line| visible(line).0.starts_with('🙋'))
                .unwrap();
            let shown = visible(lines[first]).0;
            let at = shown.find("Fix").unwrap_or_else(|| panic!("{text}"));
            let column = width::display_width(&shown[..at]);
            let mut request = vec![];
            for line in &lines[first..] {
                let shown = visible(line).0;
                if line != &lines[first] && !shown.starts_with(' ') {
                    break;
                }
                // Only spaces precede the Request column on further lines.
                let cells: String = if line == &lines[first] {
                    shown[at..].to_string()
                } else {
                    shown.chars().skip(column).collect()
                };
                request.push(cells.split("  ").next().unwrap().trim().to_string());
                assert!(width::display_width(&shown) <= cols, "{cols}: {shown}");
            }
            let joined = request.join("");
            assert!(joined.contains(&format!("{url},")), "{cols}: {request:?}");
            // A mark for dropped text follows the URL; it never replaces part of it.
            assert!(!joined.contains(&format!("{url}…")), "{request:?}");
            let links = text.matches(&format!("\x1b]8;;{url}\x1b\\")).count();
            assert_eq!(links > 0, linked, "{text:?}");
            assert_eq!(text.matches("\x1b]8;;\x1b\\").count(), links, "{text:?}");
        }
    }
    view.runs[0].request = "See https://example.test/café".into();
    let text = render::table(&view, 80, STYLED);
    assert!(!text.contains("\x1b]8;;"), "{text:?}");
}

#[test]
fn narrow_layout_shortens_request_before_repo_and_keeps_the_least_request() {
    let mut view = snapshot();
    view.runs.truncate(1);
    view.runs[0].repo = "repository12".into();
    view.runs[0].request = "x".repeat(100);
    for (cols, repo_full) in [(80, true), (30, false)] {
        let text = render::table(&view, cols, PLAIN);
        let row = text
            .lines()
            .find(|line| line.starts_with(render::state_symbol(view.runs[0].state, true)))
            .unwrap();
        assert_eq!(row.contains("repository12"), repo_full, "{cols}: {row}");
        // The least Request is five letters and the shortening mark.
        assert!(row.contains("xxxxx"), "{cols}: {row}");
    }
    // A long repository name takes spare width before a short Request does.
    view.runs[0].repo = "judge-id2.example-long".into();
    view.runs[0].request = "Add a note".into();
    for (cols, repo_full) in [(100, true), (40, false)] {
        let text = render::table(&view, cols, PLAIN);
        let row = text
            .lines()
            .find(|line| line.starts_with(render::state_symbol(view.runs[0].state, true)))
            .unwrap();
        assert_eq!(
            row.contains("judge-id2.example-long"),
            repo_full,
            "{cols}: {row}"
        );
        assert!(row.contains("Add"), "{cols}: {row}");
    }
}

#[test]
fn an_added_run_does_not_hide_repo_when_other_columns_can_give_way() {
    let mut view = snapshot();
    view.runs.truncate(2);
    view.groups[1].count = 1;
    view.groups[2].count = 0;
    view.groups[3].count = 0;
    for row in &mut view.runs {
        row.repo = "repo-one".into();
        row.step.as_mut().unwrap().label = "P5 Review".into();
    }
    let mut failed = view.runs[1].clone();
    failed.n = 3;
    failed.state = State::Failed;
    failed.step.as_mut().unwrap().label = "P3 Test".into();

    for style in [
        PLAIN,
        STYLED,
        Style {
            emoji: false,
            ..PLAIN
        },
        Style {
            emoji: false,
            ..STYLED
        },
    ] {
        view.runs.truncate(2);
        view.groups[1].count = 1;
        for added in [false, true] {
            if added {
                view.runs.push(failed.clone());
                view.groups[1].count = 2;
            }
            let text = render::table(&view, 80, style);
            let lines: Vec<_> = text.lines().map(|line| visible(line).0).collect();
            let header = &lines[0];
            assert!(
                header.contains("#") && header.contains("Repo") && header.contains("Request"),
                "{text}"
            );
            let repo_col = width::display_width(&header[..header.find("Repo").unwrap()]);
            for row in &view.runs {
                let line = lines
                    .iter()
                    .find(|line| line.starts_with(render::state_symbol(row.state, style.emoji)))
                    .unwrap();
                let repo = line.find("rep").expect("repository name is visible");
                assert_eq!(
                    width::display_width(&line[..repo]),
                    repo_col,
                    "{line}\n{header}"
                );
                assert!(width::display_width(line) <= 80, "{line}");
            }
        }
    }
}

#[test]
fn repo_header_fits_at_the_smallest_possible_width() {
    for cols in 14..=80 {
        let cells = render::layout(cols).cells;
        assert!(cells[2] >= 4, "{cols}: {cells:?}");
        let occupied = cells.iter().sum::<usize>()
            + cells
                .iter()
                .filter(|width| **width > 0)
                .count()
                .saturating_sub(1);
        assert!(occupied <= cols, "{cols}: {cells:?}");
    }
}

#[test]
fn blank_line_before_nonempty_groups_but_not_footer() {
    let mut view = snapshot();
    view.runs[0].state = State::Abandoned;
    view.runs[0].group = "abandoned";
    view.groups[0].count = 0;
    view.groups[4].count = 1;
    for style in [PLAIN, STYLED] {
        for view in [&snapshot(), &view] {
            let text = render::table(view, 120, style);
            let lines: Vec<_> = text.lines().map(|line| visible(line).0).collect();
            assert!(lines[0].contains("Request"));
            for (i, line) in lines.iter().enumerate() {
                if [
                    "Waiting for you (",
                    "Stalled and failed (",
                    "Working and idle (",
                    "Done (",
                    "Abandoned (",
                ]
                .iter()
                .any(|title| line.starts_with(title))
                {
                    assert!(i > 0 && lines[i - 1].is_empty(), "{text:?}");
                    assert!(!lines[i + 1].is_empty(), "{text:?}");
                }
                if line.starts_with("Hidden:") {
                    assert!(!lines[i - 1].is_empty(), "{text:?}");
                }
            }
            for pair in lines.windows(3) {
                if pair[0].starts_with('🧊') && pair[1].is_empty() && pair[2].starts_with('❌') {
                    panic!("blank line between rows: {text:?}");
                }
            }
            assert_eq!(
                lines.iter().filter(|line| line.is_empty()).count(),
                view.groups.iter().filter(|group| group.count > 0).count()
            );
        }
    }
}

#[test]
fn run_time_is_the_last_column() {
    let view = snapshot();
    for style in [PLAIN, STYLED] {
        let text = render::table(&view, 160, style);
        let lines: Vec<_> = text.lines().map(|line| visible(line).0).collect();
        let header = &lines[0];
        assert!(header.trim_end().ends_with("Run time"), "{header}");
        assert!(!text.contains("Cost"), "{text}");
        let mut rows = 0;
        for line in &lines[1..] {
            if !view
                .runs
                .iter()
                .any(|row| line.starts_with(render::state_symbol(row.state, style.emoji)))
            {
                continue;
            }
            rows += 1;
            assert!(!line.contains('$') && !line.contains("N/A"), "{line}");
            assert!(line.trim_end().ends_with("--"), "{line}");
            assert!(
                width::display_width(line.trim_end()) <= width::display_width(header.trim_end()),
                "{line}"
            );
        }
        assert_eq!(rows, 6, "{text}");
    }
}

#[test]
fn finished_time_is_not_urgent_and_output_has_no_trailing_padding() {
    let mut view = snapshot();
    for row in &mut view.runs {
        row.times.step_since = NOW - 65 * 60_000;
    }
    let text = render::table(&view, 100, STYLED);
    assert!(!text.contains("\x1b[1m\x1b[0m"));
    for line in text.lines() {
        let plain = visible(line).0;
        assert_eq!(plain.trim_end(), plain);
    }
    let header = text.lines().next().unwrap();
    let done = text.lines().find(|line| line.contains('✅')).unwrap();
    assert!(without_run_time(&visible(done).0, header).ends_with("--"));
    assert!(!done.contains("\x1b[31m"));
    view.runs[5].times.finished = Some(NOW);
    let text = render::table(&view, 100, STYLED);
    let done = text.lines().find(|line| line.contains('✅')).unwrap();
    assert!(without_run_time(&visible(done).0, header).ends_with("1h 5m"));
    assert!(!done.contains("\x1b[31m"));
    assert!(!done.contains("\x1b[33m"));
    view.runs[5].session.gone = Some(true);
    let text = render::table(&view, 100, STYLED);
    let done = text.lines().find(|line| line.contains('✅')).unwrap();
    assert!(done.contains("session gone"));
    assert!(!done.contains("\x1b[31m"));
}

#[test]
fn stopped_run_time_stops_at_the_stop_time() {
    const MINUTE: u64 = 60_000;
    let mut view = snapshot();
    view.now = NOW + 30 * MINUTE;
    view.runs.truncate(1);
    let row = &mut view.runs[0];
    row.state = State::Stopped;
    row.group = State::Stopped.group();
    row.status = RunStatus::Stopped;
    row.times.started = NOW - 60 * MINUTE;
    row.times.last_event = NOW - 35 * MINUTE;
    row.times.stopped = Some(NOW - 35 * MINUTE);
    row.times.step_since = NOW - 50 * MINUTE;
    view.groups = [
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
        count: usize::from(id == State::Stopped.group()),
    })
    .collect();
    let text = render::table(&view, 160, PLAIN);
    let symbol = render::state_symbol(State::Stopped, true);
    let line = text
        .lines()
        .map(|line| visible(line).0)
        .find(|line| line.starts_with(symbol))
        .unwrap();
    assert!(line.trim_end().ends_with("25m"), "{text}");
    // The clock does not move after the stop, however much time passes.
    view.now = NOW + 120 * MINUTE;
    let text = render::table(&view, 160, PLAIN);
    let line = text
        .lines()
        .map(|line| visible(line).0)
        .find(|line| line.starts_with(symbol))
        .unwrap();
    assert!(line.trim_end().ends_with("25m"), "{text}");
}

#[test]
fn in_step_and_run_time_widths_match_the_displayed_clocks() {
    const MINUTE: u64 = 60_000;
    // The state, `now`, stepSince, finished, session gone and In step, then started and Run time.
    let cases = [
        (
            State::Waiting,
            NOW,
            NOW - MINUTE,
            None,
            false,
            "1m",
            0,
            "--",
        ),
        (
            State::Waiting,
            NOW,
            NOW + MINUTE,
            None,
            false,
            "0s",
            0,
            "--",
        ),
        (State::Waiting, NOW, 0, None, false, "--", 0, "--"),
        (
            State::Done,
            NOW,
            NOW - 65 * MINUTE,
            None,
            false,
            "--",
            0,
            "--",
        ),
        (
            State::Done,
            NOW,
            NOW - 65 * MINUTE,
            Some(NOW),
            false,
            "1h 5m",
            0,
            "--",
        ),
        (
            State::Done,
            NOW,
            NOW - MINUTE,
            Some(NOW - 2 * MINUTE),
            false,
            "0s",
            0,
            "--",
        ),
        (State::Waiting, NOW, 0, None, true, "session gone", 0, "--"),
        (State::Done, NOW, 0, None, true, "session gone", 0, "--"),
        (
            State::Waiting,
            u64::MAX,
            1,
            None,
            false,
            "213503982334d 14h",
            1,
            "213503982334d 14h",
        ),
        (
            State::Done,
            u64::MAX,
            1,
            Some(u64::MAX),
            false,
            "213503982334d 14h",
            0,
            "--",
        ),
        (
            State::Waiting,
            u64::MAX,
            u64::MAX - MINUTE,
            None,
            false,
            "1m",
            0,
            "--",
        ),
        // Run time is the run's age: an open run counts to now, a done run to its finish.
        (
            State::Working,
            NOW,
            NOW - 19 * MINUTE,
            None,
            false,
            "19m",
            NOW - 34 * MINUTE,
            "34m",
        ),
        (
            State::Waiting,
            NOW,
            NOW - 30_000,
            None,
            false,
            "30s",
            NOW - 45_000,
            "45s",
        ),
        (
            State::Done,
            NOW,
            NOW - 20 * MINUTE,
            Some(NOW - 5 * MINUTE),
            false,
            "15m",
            NOW - 95 * MINUTE,
            "1h 30m",
        ),
        (
            State::Done,
            NOW,
            NOW - 20 * MINUTE,
            None,
            false,
            "--",
            NOW - 95 * MINUTE,
            "--",
        ),
        // A gone session changes In step only.
        (
            State::Idle,
            NOW,
            NOW - MINUTE,
            None,
            true,
            "session gone",
            NOW - 2 * MINUTE,
            "2m",
        ),
    ];
    // The text between two display columns, without its trailing spaces.
    let cell = |line: &str, from: usize, to: usize| {
        let at = |col: usize| {
            line.char_indices()
                .map(|(byte, _)| byte)
                .chain([line.len()])
                .find(|byte| width::display_width(&line[..*byte]) >= col)
                .unwrap_or(line.len())
        };
        line[at(from)..at(to)].trim_end().to_owned()
    };
    for (state, now, since, finished, gone, expected, started, run_time) in cases {
        let mut view = snapshot();
        view.now = now;
        view.runs.truncate(1);
        let row = &mut view.runs[0];
        row.state = state;
        row.group = state.group();
        row.branch = Some("feature/full-branch".into());
        row.times.started = started;
        row.times.step_since = since;
        row.times.finished = finished;
        row.session.gone = Some(gone);
        for group in &mut view.groups {
            group.count = usize::from(group.id == state.group());
        }
        // Neither a missing group nor a zero-count group renders its rows.
        let mut hidden = view.runs[0].clone();
        hidden.group = "unlisted";
        hidden.session.gone = Some(true);
        hidden.times.started = 1;
        view.runs.push(hidden.clone());
        hidden.group = if state == State::Done {
            "waiting"
        } else {
            "done"
        };
        hidden.session.gone = Some(false);
        hidden.times.step_since = 1;
        view.runs.push(hidden);

        for style in [
            PLAIN,
            STYLED,
            Style {
                emoji: false,
                ..PLAIN
            },
            Style {
                emoji: false,
                ..STYLED
            },
        ] {
            let text = render::table(&view, 160, style);
            let lines: Vec<_> = text.lines().map(visible).collect();
            let header = &lines[0].0;
            let col = |title: &str| width::display_width(&header[..header.find(title).unwrap()]);
            let (clock_col, run_col) = (col("In step"), col("Run time"));
            assert_eq!(run_col - clock_col - 1, expected.len().max(7), "{text}");
            assert!(header.trim_end().ends_with("Run time"), "{text}");
            let rows: Vec<_> = lines
                .iter()
                .filter(|(line, _)| line.starts_with(render::state_symbol(state, style.emoji)))
                .collect();
            assert_eq!(rows.len(), 1, "{text}");
            let line = &rows[0].0;
            assert_eq!(cell(line, clock_col, run_col), expected, "{text}");
            assert_eq!(cell(line, run_col, usize::MAX), run_time, "{text}");
            assert!(!line.contains("feature/full-branch"), "{text}");
            assert!(lines.iter().all(|(line, moves)| {
                width::display_width(line) <= 160 && moves.iter().all(|col| *col <= 160)
            }));
        }
    }
}

#[test]
fn in_step_stops_at_the_last_activity_of_a_quiet_run() {
    const MINUTE: u64 = 60_000;
    // (state, last activity ago, step start ago, wait start ago, earlier waits, finished ago, In step)
    let cases = [
        // Working counts to now.
        (State::Working, 9, 10, None, 0, None, "10m"),
        // Starting stops at its last activity too.
        (State::Starting, 4, 10, None, 0, None, "6m"),
        (State::Idle, 20, 60, None, 0, None, "40m"),
        (State::Stalled, 50, 120, None, 0, None, "1h 10m"),
        (State::Failed, 15, 60, None, 0, None, "45m"),
        (State::Stopped, 35, 60, None, 0, None, "25m"),
        (State::Abandoned, 45, 60, None, 0, None, "15m"),
        // Waiting stops at the wait and leaves earlier waits out.
        (State::Waiting, 50, 60, Some(40), 10, None, "10m"),
        // Done uses its finish time.
        (State::Done, 50, 25, None, 0, Some(5), "20m"),
        (State::Done, 50, 25, None, 0, None, "--"),
    ];
    let cell = |line: &str, from: usize, to: usize| {
        let at = |col: usize| {
            line.char_indices()
                .map(|(byte, _)| byte)
                .chain([line.len()])
                .find(|byte| width::display_width(&line[..*byte]) >= col)
                .unwrap_or(line.len())
        };
        line[at(from)..at(to)].trim_end().to_owned()
    };
    for (state, last_ago, since_ago, wait_ago, owner_wait, finished_ago, expected) in cases {
        let mut view = snapshot();
        view.now = NOW;
        view.runs.truncate(1);
        let row = &mut view.runs[0];
        row.state = state;
        row.group = state.group();
        row.times.last_event = NOW - last_ago * MINUTE;
        row.times.step_since = NOW - since_ago * MINUTE;
        row.times.waiting_since = wait_ago.map(|ago| NOW - ago * MINUTE);
        row.times.step_owner_wait = owner_wait * MINUTE;
        row.times.finished = finished_ago.map(|ago| NOW - ago * MINUTE);
        view.groups = [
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
            count: usize::from(id == state.group()),
        })
        .collect();
        let text = render::table(&view, 160, PLAIN);
        let lines: Vec<_> = text.lines().map(visible).collect();
        let header = &lines[0].0;
        let clock_col = width::display_width(&header[..header.find("In step").unwrap()]);
        let run_col = width::display_width(&header[..header.find("Run time").unwrap()]);
        let row_line = lines
            .iter()
            .map(|(line, _)| line)
            .find(|line| line.starts_with(render::state_symbol(state, true)))
            .unwrap();
        assert_eq!(
            cell(row_line, clock_col, run_col),
            expected,
            "{state:?}: {text}"
        );
    }
}

#[test]
fn in_step_colour_follows_the_active_time_of_a_quiet_run() {
    const MINUTE: u64 = 60_000;
    for (since_ago, last_ago, colour) in [
        // Old step start, but only one minute of active time: no colour.
        (60, 59, None),
        // 45 minutes of active time is yellow.
        (120, 75, Some("33")),
    ] {
        let mut view = snapshot();
        view.now = NOW;
        view.runs.truncate(1);
        view.runs[0].state = State::Stalled;
        view.runs[0].group = "stalled-failed";
        view.runs[0].times.step_since = NOW - since_ago * MINUTE;
        view.runs[0].times.last_event = NOW - last_ago * MINUTE;
        view.groups = vec![Group {
            id: "stalled-failed",
            count: 1,
        }];
        let text = render::table(&view, 120, STYLED);
        assert_eq!(text.contains("\x1b[33m"), colour == Some("33"), "{text}");
        assert!(!text.contains("\x1b[31m"), "{text}");
    }
}

/// Two short open runs: the first waiting, the second stalled.
fn short_runs() -> Dashboard {
    let mut view = snapshot();
    view.runs.truncate(2);
    view.groups = vec![
        Group {
            id: "waiting",
            count: 1,
        },
        Group {
            id: "stalled-failed",
            count: 1,
        },
    ];
    for row in &mut view.runs {
        row.repo = "repo".into();
        row.request = "Add note".into();
        row.branch = Some("feature/x".into());
    }
    view.runs[1].step.as_mut().unwrap().id = "second-opinion".into();
    view
}

const ASCII: Style = Style {
    emoji: false,
    ..PLAIN
};

#[test]
fn narrow_header_keeps_the_state_cell_and_cuts_request_last() {
    let mut view = short_runs();
    view.runs.truncate(1);
    view.groups.truncate(1);
    // The state cell, a space and the least Request need 9 cells with emoji and 8 in ASCII.
    for (style, cols, header, row) in [
        (PLAIN, 5, "   Reque…", "🙋 Add"),
        (PLAIN, 9, "   Reque…", "🙋 Add"),
        (ASCII, 5, "  Reque~", "? Add"),
        (ASCII, 8, "  Reque~", "? Add"),
    ] {
        let text = render::table(&view, cols, style);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines[0], header, "{cols} {style:?}: {text:?}");
        let symbol = render::state_symbol(State::Waiting, style.emoji);
        let rows: Vec<_> = lines
            .iter()
            .filter(|line| line.starts_with(symbol))
            .collect();
        assert_eq!(rows, [&row], "{cols} {style:?}: {text:?}");
    }
}

#[test]
fn run_time_then_started_at_drop_first_until_their_headers_fit() {
    let one = {
        let mut view = short_runs();
        view.runs.truncate(1);
        view.groups.truncate(1);
        view
    };
    let both = short_runs();
    // Run time goes before Started at, and each returns when its header and a gap fit. `14%`
    // widens Phase for both rows, so Started at needs one more cell there.
    let cases: [(&_, Style, usize, &[&str]); 16] = [
        (
            &one,
            PLAIN,
            44,
            &[
                "   #   Repository   Request  Phase   In step",
                "",
                "Waiting for you (1)",
                "🙋 1   repo         Add note 0% · P0 1m",
                "Hidden: 12 done, 3 abandoned | 1 runs",
            ],
        ),
        (
            &one,
            PLAIN,
            45,
            &[
                "   #   Repo Reque… Phase   Started at In step",
                "",
                "Waiting for you (1)",
                "🙋 1   repo Add    0% · P0 --         1m",
                "            note",
                "Hidden: 12 done, 3 abandoned | 1 runs",
            ],
        ),
        (
            &one,
            PLAIN,
            53,
            &[
                "   #   Repository   Reque… Phase   Started at In step",
                "",
                "Waiting for you (1)",
                "🙋 1   repo         Add    0% · P0 --         1m",
                "                    note",
                "Hidden: 12 done, 3 abandoned | 1 runs",
            ],
        ),
        (
            &one,
            PLAIN,
            54,
            &[
                "   #   Repo Reque… Phase   Started at In step Run time",
                "",
                "Waiting for you (1)",
                "🙋 1   repo Add    0% · P0 --         1m      --",
                "            note",
                "Hidden: 12 done, 3 abandoned | 1 runs",
            ],
        ),
        (
            &one,
            ASCII,
            43,
            &[
                "  #   Repository   Request  Phase   In step",
                "",
                "Waiting for you (1)",
                "? 1   repo         Add note 0% | P0 1m",
                "Hidden: 12 done, 3 abandoned | 1 runs",
            ],
        ),
        (
            &one,
            ASCII,
            44,
            &[
                "  #   Repo Reque~ Phase   Started at In step",
                "",
                "Waiting for you (1)",
                "? 1   repo Add    0% | P0 --         1m",
                "           note",
                "Hidden: 12 done, 3 abandoned | 1 runs",
            ],
        ),
        (
            &one,
            ASCII,
            52,
            &[
                "  #   Repository   Reque~ Phase   Started at In step",
                "",
                "Waiting for you (1)",
                "? 1   repo         Add    0% | P0 --         1m",
                "                   note",
                "Hidden: 12 done, 3 abandoned | 1 runs",
            ],
        ),
        (
            &one,
            ASCII,
            53,
            &[
                "  #   Repo Reque~ Phase   Started at In step Run time",
                "",
                "Waiting for you (1)",
                "? 1   repo Add    0% | P0 --         1m      --",
                "           note",
                "Hidden: 12 done, 3 abandoned | 1 runs",
            ],
        ),
        (
            &both,
            PLAIN,
            45,
            &[
                "   #   Repository   Request  Phase    In step",
                "",
                "Waiting for you (1)",
                "🙋 1   repo         Add note  0% · P0 1m",
                "",
                "Stalled and failed (1)",
                "🧊 2   repo         Add note 14% · P1 1m",
                "Hidden: 12 done, 3 abandoned | 2 runs",
            ],
        ),
        (
            &both,
            PLAIN,
            46,
            &[
                "   #   Repo Reque… Phase    Started at In step",
                "",
                "Waiting for you (1)",
                "🙋 1   repo Add     0% · P0 --         1m",
                "            note",
                "",
                "Stalled and failed (1)",
                "🧊 2   repo Add    14% · P1 --         1m",
                "            note",
                "Hidden: 12 done, 3 abandoned | 2 runs",
            ],
        ),
        (
            &both,
            PLAIN,
            54,
            &[
                "   #   Repository   Reque… Phase    Started at In step",
                "",
                "Waiting for you (1)",
                "🙋 1   repo         Add     0% · P0 --         1m",
                "                    note",
                "",
                "Stalled and failed (1)",
                "🧊 2   repo         Add    14% · P1 --         1m",
                "                    note",
                "Hidden: 12 done, 3 abandoned | 2 runs",
            ],
        ),
        (
            &both,
            PLAIN,
            55,
            &[
                "   #   Repo Reque… Phase    Started at In step Run time",
                "",
                "Waiting for you (1)",
                "🙋 1   repo Add     0% · P0 --         1m      --",
                "            note",
                "",
                "Stalled and failed (1)",
                "🧊 2   repo Add    14% · P1 --         1m      --",
                "            note",
                "Hidden: 12 done, 3 abandoned | 2 runs",
            ],
        ),
        (
            &both,
            ASCII,
            44,
            &[
                "  #   Repository   Request  Phase    In step",
                "",
                "Waiting for you (1)",
                "? 1   repo         Add note  0% | P0 1m",
                "",
                "Stalled and failed (1)",
                "~ 2   repo         Add note 14% | P1 1m",
                "Hidden: 12 done, 3 abandoned | 2 runs",
            ],
        ),
        (
            &both,
            ASCII,
            45,
            &[
                "  #   Repo Reque~ Phase    Started at In step",
                "",
                "Waiting for you (1)",
                "? 1   repo Add     0% | P0 --         1m",
                "           note",
                "",
                "Stalled and failed (1)",
                "~ 2   repo Add    14% | P1 --         1m",
                "           note",
                "Hidden: 12 done, 3 abandoned | 2 runs",
            ],
        ),
        (
            &both,
            ASCII,
            53,
            &[
                "  #   Repository   Reque~ Phase    Started at In step",
                "",
                "Waiting for you (1)",
                "? 1   repo         Add     0% | P0 --         1m",
                "                   note",
                "",
                "Stalled and failed (1)",
                "~ 2   repo         Add    14% | P1 --         1m",
                "                   note",
                "Hidden: 12 done, 3 abandoned | 2 runs",
            ],
        ),
        (
            &both,
            ASCII,
            54,
            &[
                "  #   Repo Reque~ Phase    Started at In step Run time",
                "",
                "Waiting for you (1)",
                "? 1   repo Add     0% | P0 --         1m      --",
                "           note",
                "",
                "Stalled and failed (1)",
                "~ 2   repo Add    14% | P1 --         1m      --",
                "           note",
                "Hidden: 12 done, 3 abandoned | 2 runs",
            ],
        ),
    ];
    for (view, style, cols, expected) in cases {
        assert_eq!(
            render::table(view, cols, style),
            format!("{}\n", expected.join("\n")),
            "{cols} {style:?}"
        );
    }
}
