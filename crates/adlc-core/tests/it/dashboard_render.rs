//! Synthetic rendering conformance; terminal policy also runs under a Unix pty.
use crate::support;

use adlc_core::{
    dashboard::{
        self, Dashboard, Group, Hidden, Progress, Row, Session, State, Step, Times,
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
                    started: 1,
                    last_event: NOW - 60_000,
                    step_since: NOW - 60_000,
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
                    holder: "s".into(),
                    open: "s".into(),
                    gone: None,
                    busy: None,
                    cost: None,
                },
                folder: None,
                open: None,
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
            abandoned: 3,
        },
        runs,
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

// Rows without a known cost end in `N/A`; drop it to check the cells before it.
fn without_cost(line: &str) -> String {
    let trimmed = line.trim_end();
    trimmed
        .strip_suffix("N/A")
        .map_or(trimmed, str::trim_end)
        .to_owned()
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
            let mut positions = vec![];
            let mut row_moves = vec![];
            for line in text.lines() {
                let (line, mut moves) = visible(line);
                assert!(width::display_width(&line) <= cols, "{cols}: {line}");
                let stripped = without_cost(&line);
                if stripped != line {
                    moves.pop();
                }
                let line = stripped;
                // At these widths each row ends in its clock, then its cost.
                if line.ends_with("1m") || line.ends_with("--") {
                    let clock =
                        width::display_width(line.trim_end_matches("1m").trim_end_matches("--"));
                    // From 80 columns the Step column fits: `build` and a column gap.
                    let id = if cols >= 80 { 6 } else { 0 };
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
                    assert_eq!(
                        line.matches("build").count(),
                        usize::from(id > 0 && number != 9),
                        "{cols}: {line}"
                    );
                    if number == 9 {
                        assert!(step_text.trim().is_empty(), "{line}");
                        assert!(id_text.trim().is_empty(), "{line}");
                    } else {
                        assert_eq!(id_text, if id > 0 { "build " } else { "" }, "{line}");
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
fn step_cells_show_exact_percentages_and_phases() {
    let mut view = snapshot();
    view.runs.truncate(3);
    view.runs[2].state = State::Done;
    view.runs[2].group = State::Done.group();
    view.runs[2].status = RunStatus::Finished;
    for (row, (index, done, total)) in view
        .runs
        .iter_mut()
        .zip([(4, 4, 80), (3, 3, 30), (5, 6, 6)])
    {
        row.steps = vec!["build".into(); total];
        row.step = Some(Step {
            index,
            label: format!("P{index}"),
            id: "build".into(),
        });
        row.progress = Progress { done, total };
    }
    for (group, count) in view.groups.iter_mut().zip([1, 1, 0, 1, 0]) {
        group.count = count;
    }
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
        let mut phase_columns = vec![];
        let mut separators = vec![];
        for (state, percent, phase) in [
            (State::Waiting, "  5%", "P4"),
            (State::Stalled, " 10%", "P3"),
            (State::Done, "100%", "P5"),
        ] {
            let row = lines
                .iter()
                .find(|line| line.starts_with(render::state_symbol(state, style.emoji)))
                .unwrap();
            let phase_byte = row.find(phase).unwrap();
            let phase_column = width::display_width(&row[..phase_byte]);
            let start = row
                .char_indices()
                .find(|(byte, _)| width::display_width(&row[..*byte]) == phase_column - 7)
                .map(|(byte, _)| byte)
                .unwrap();
            let prefix = &row[start..phase_byte];
            let separator = prefix.chars().nth(5).unwrap();
            assert_eq!(separator, if style.emoji { '·' } else { '|' }, "{row}");
            assert_eq!(prefix, format!("{percent} {separator} "), "{row}");
            assert!(!row.contains(['█', '░']));
            assert!(!row.contains("##") && !row.contains("---"), "{row}");
            assert_eq!(row.matches("build").count(), 1, "{row}");
            assert!(
                row[phase_byte..].contains(&format!("{phase} build ")),
                "{row}"
            );
            phase_columns.push(phase_column);
            separators.push(separator);
        }
        assert!(
            phase_columns.windows(2).all(|pair| pair[0] == pair[1]),
            "{text}"
        );
        assert!(
            separators.windows(2).all(|pair| pair[0] == pair[1]),
            "{text}"
        );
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
            let row = &without_cost(row);
            let clock = width::display_width(row.trim_end_matches("1m").trim_end_matches("--"));
            let at = |col| {
                row.char_indices()
                    .find(|(byte, _)| width::display_width(&row[..*byte]) == col)
                    .map(|(byte, _)| byte)
                    .unwrap()
            };
            // The longest visible phase is P11, so the phase cell is ten cells wide.
            // The Step cell holds `build` and a column gap.
            let cell = &row[at(clock - 17)..at(clock - 6)];
            let id = &row[at(clock - 6)..at(clock)];
            if let Some((percent, phase)) = expected {
                assert_eq!(cell, format!("{percent} {separator} {phase:<3} "), "{row}");
                assert_eq!(id, "build ", "{row}");
            } else {
                assert!(cell.trim().is_empty(), "{row}");
                assert!(id.trim().is_empty(), "{row}");
            }
        }
    }
}

#[test]
fn progress_percentage_rounds_down_near_the_next_integer() {
    let mut view = snapshot();
    view.runs[0].progress = Progress { done: 2, total: 3 };
    view.runs[1].progress = Progress {
        done: 199,
        total: 200,
    };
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
        let separator = if style.emoji { '·' } else { '|' };
        for (state, percent) in [(State::Waiting, " 66%"), (State::Stalled, " 99%")] {
            let row = text
                .lines()
                .map(|line| visible(line).0)
                .find(|line| line.starts_with(render::state_symbol(state, style.emoji)))
                .unwrap();
            assert!(row.contains(&format!("{percent} {separator} P")), "{row}");
        }
    }
}

#[test]
fn missing_schedule_or_step_blanks_the_whole_step_cell() {
    let mut view = snapshot();
    view.runs[0].step = None;
    view.runs[0].progress = Progress { done: 1, total: 3 };
    view.runs[1].steps.clear();
    view.runs[1].progress = Progress { done: 1, total: 7 };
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
        for state in [State::Waiting, State::Stalled] {
            let row = text
                .lines()
                .map(|line| visible(line).0)
                .find(|line| line.starts_with(render::state_symbol(state, style.emoji)))
                .unwrap();
            let row = without_cost(&row);
            let clock = width::display_width(row.trim_end_matches("1m"));
            let at = |col| {
                row.char_indices()
                    .find(|(byte, _)| width::display_width(&row[..*byte]) == col)
                    .map(|(byte, _)| byte)
                    .unwrap()
            };
            assert!(row[at(clock - 17)..at(clock)].trim().is_empty(), "{row}");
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
fn p_label_two_then_three_cells() {
    assert_eq!(width::display_width("P9"), 2);
    assert_eq!(width::display_width("P10"), 3);
    let text = render::table(&snapshot(), 80, PLAIN);
    assert!(text.contains("P0"));
    assert!(text.contains("P10"));
    assert_eq!(text.matches("build").count(), snapshot().runs.len());
    let mut view = snapshot();
    view.runs[0].step.as_mut().unwrap().label = "P1000".into();
    assert!(render::table(&view, 80, PLAIN).contains("P1000"));
}

#[test]
fn done_and_failed_progress_text() {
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
        let text = render::table(&snapshot(), 100, style);
        let lines: Vec<_> = text.lines().map(|line| visible(line).0).collect();
        let failed = lines
            .iter()
            .find(|line| line.starts_with(if style.emoji { "❌" } else { "!" }))
            .unwrap();
        let done = lines
            .iter()
            .find(|line| line.starts_with(if style.emoji { "✅" } else { "+" }))
            .unwrap();
        let separator = if style.emoji { '·' } else { '|' };
        assert!(
            failed.contains(&format!(" 83% {separator} P10")),
            "{failed}"
        );
        assert!(done.contains(&format!("100% {separator} P11")), "{done}");
        for line in [failed, done] {
            assert!(!line.contains("failed") && !line.contains("done"), "{line}");
            assert_eq!(line.matches("build").count(), 1, "{line}");
            assert!(!line.contains(['█', '░']));
            assert!(!line.contains("##") && !line.contains("---"));
        }
        assert!(text.contains("Stalled and failed (2)"));
        assert!(text.contains("Done (1)"));
        assert!(!text.contains("10/12"));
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
    // harness marker refuses, so the record shows that no session id reaches the core.
    let records = adlc_core::launch_env::records_dir(&path.join(".git"));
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
    // This row would have a red elapsed time on a terminal. Test real row output,
    // not just a header, with and without NO_COLOR in the subprocess environment.
    std::fs::write(
        dir.join("log.jsonl"),
        format!("{}\n", serde_json::json!({"ts":now - 65 * 60_000,"request":{"op":"start"},"reply":{"ok":true,"step":"build"}})),
    ).unwrap();
    for no_color in [false, true] {
        let mut cmd = support::command();
        cmd.current_dir(&path)
            .args(["dashboard", "--once"])
            .env("TERM", "xterm-256color")
            .env("LC_ALL", "C.UTF-8")
            .env("COLUMNS", "60")
            .env("HOME", &path)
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
        assert!(text.contains("Phase") && text.contains("Step"));
        assert!(text.contains("P4 (Build)"));
        assert!(text.contains("build"));
        assert!(text.contains("1h 5m"));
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
            // `script` gives the core its whole environment, so it starts with an empty one.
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
                .env("XDG_STATE_HOME", path.join("state"));
            if let Some(value) = value {
                command.env("NO_COLOR", value);
            }
            let out = command.output().unwrap();
            assert!(out.status.success(), "{out:?}");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(
                text.contains("P4 (Build)") && text.contains("build"),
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
    for (age, code) in [
        (20 * 60_000 - 1, None),
        (20 * 60_000, Some("33")),
        (60 * 60_000 - 1, Some("33")),
        (60 * 60_000, Some("31")),
    ] {
        for row in &mut view.runs {
            row.times.step_since = NOW - age;
        }
        let text = render::table(&view, 100, STYLED);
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
        for title in ["#", "Repo", "Branch", "Request", "Phase", "Step", "In step"] {
            assert!(plain.contains(title), "{plain}");
        }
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
                // A row wraps only when its state symbol and full branch cannot fit.
                if width::display_width(&plain) > cols {
                    assert!(
                        view.runs.iter().any(|row| {
                            let symbol = render::state_symbol(row.state, style.emoji);
                            row.branch.as_deref().is_some_and(|branch| {
                                plain.starts_with(symbol)
                                    && plain.contains(branch)
                                    && width::display_width(symbol)
                                        + 1
                                        + width::display_width(branch)
                                        > cols
                            })
                        }),
                        "{cols}: {line:?}"
                    );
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
            assert!(
                text.lines()
                    .any(|line| line.starts_with('?') && line.contains('~')),
                "{text}"
            );
        }
        for line in text.lines() {
            if width::display_width(line) > cols {
                assert!(
                    line.contains("feat/long-synthetic-branch-name")
                        && 2 + width::display_width("feat/long-synthetic-branch-name") > cols,
                    "{cols}: {line}"
                );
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
                let plain = without_cost(&visible(line).0);
                plain.ends_with("1m") || plain.ends_with("--")
            })
            .collect();
        assert_eq!(rows.len(), 6);
        for row in rows {
            let (line, moves) = visible(row);
            assert!(line.ends_with("N/A"), "{line}");
            if style.cursor_moves {
                assert_eq!(moves.len(), 8);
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
fn wrapping_branch_header_aligns_with_rows_when_header_fits() {
    let mut view = snapshot();
    for (index, row) in view.runs.iter_mut().enumerate() {
        row.branch = Some(format!("feature/synthetic-wrapping-branch-{index}"));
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
        for cols in [9, 10, 12, 20] {
            let text = render::table(&view, cols, style);
            let header = visible(text.lines().next().unwrap()).0;
            let header_byte = header.find("Branch").expect("full Branch header fits");
            let header_col = width::display_width(&header[..header_byte]);
            for row in &view.runs {
                let symbol = render::state_symbol(row.state, style.emoji);
                let branch = row.branch.as_deref().unwrap();
                let line = text
                    .lines()
                    .find(|line| visible(line).0.starts_with(symbol))
                    .unwrap();
                let plain = visible(line).0;
                let branch_byte = plain.find(branch).expect("full branch is visible");
                assert!(width::display_width(&plain) > cols, "{cols}: {line:?}");
                assert_eq!(
                    width::display_width(&plain[..branch_byte]),
                    header_col,
                    "{cols} {style:?}: {text:?}"
                );
            }
        }
    }
}

#[test]
fn styled_wrapping_branches_use_an_absolute_column_for_each_state() {
    let mut view = snapshot();
    for (index, row) in view.runs.iter_mut().enumerate() {
        row.branch = Some(format!("feature/synthetic-wrapping-branch-{index}"));
    }
    for style in [
        STYLED,
        Style {
            emoji: false,
            ..STYLED
        },
    ] {
        for cols in [9, 10, 20] {
            let text = render::table(&view, cols, style);
            let header = visible(text.lines().next().unwrap()).0;
            let header_byte = header.find("Branch").unwrap();
            let column = width::display_width(&header[..header_byte]) + 1;
            for row in &view.runs {
                let symbol = render::state_symbol(row.state, style.emoji);
                let branch = row.branch.as_deref().unwrap();
                let line = text
                    .lines()
                    .find(|line| visible(line).0.starts_with(symbol))
                    .unwrap();
                let symbol_end = line.find(symbol).unwrap() + symbol.len();
                let branch_start = line.find(branch).unwrap();
                // A move after the symbol fixes the branch even if the terminal
                // gives that symbol a different width from the renderer.
                assert!(
                    line[symbol_end..branch_start].contains(&format!("\x1b[{column}G")),
                    "{cols} {style:?}: {line:?}"
                );
                assert!(column <= cols);
            }
        }
    }
}

#[test]
fn narrow_cursor_moves_never_exceed_terminal_width() {
    let view = snapshot();
    for style in [
        STYLED,
        Style {
            emoji: false,
            ..STYLED
        },
    ] {
        for cols in 1..=30 {
            let text = render::table(&view, cols, style);
            for line in text.lines() {
                let (_, moves) = visible(line);
                assert!(
                    moves.iter().all(|column| *column <= cols),
                    "{cols} {style:?}: {line:?}"
                );
            }
            for row in &view.runs {
                let symbol = render::state_symbol(row.state, style.emoji);
                let branch = row.branch.as_deref().unwrap();
                assert!(
                    text.lines().any(|line| {
                        let plain = visible(line).0;
                        plain.starts_with(symbol) && plain.contains(branch)
                    }),
                    "{cols} {style:?}: {text:?}"
                );
            }
        }
    }
}

#[test]
fn narrow_rows_keep_every_state_symbol_in_emoji_and_ascii() {
    let view = snapshot();
    for cols in 8..60 {
        for style in [
            PLAIN,
            Style {
                emoji: false,
                ..PLAIN
            },
        ] {
            let text = render::table(&view, cols, style);
            for row in &view.runs {
                let symbol = render::state_symbol(row.state, style.emoji);
                assert!(
                    text.lines().any(|line| line.starts_with(symbol)),
                    "{cols} {symbol}: {text}"
                );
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
        let row = text.lines().find(|line| line.contains("fix/a")).unwrap();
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
            assert!(
                width::display_width(line) <= cols
                    || (line.contains("feat/324-support-existing")
                        && 3 + width::display_width("feat/324-support-existing") > cols),
                "{cols}: {line}"
            );
        }
    }
}

#[test]
fn full_branch_and_request_space() {
    let mut view = snapshot();
    view.runs[0].branch = Some("feature/a-very-long-synthetic-branch-name".into());
    for cols in [8, 20, 40, 80, 120] {
        for style in [PLAIN, STYLED] {
            let text = render::table(&view, cols, style);
            assert!(
                text.lines().any(|line| {
                    let plain = visible(line).0;
                    plain.starts_with(render::state_symbol(view.runs[0].state, style.emoji))
                        && plain.contains("feature/a-very-long-synthetic-branch-name")
                }),
                "{cols}: {text}"
            );
        }
    }
    // A request longer than its lines wraps, then is cut at the end.
    let mut view = snapshot();
    view.runs[0].request = "x".repeat(400);
    let text = render::table(&view, 130, PLAIN);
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
fn every_part_of_a_wrapped_url_links_to_the_whole_url() {
    let url = "https://example.test/acme/widgets/issues/123";
    let lines = width::wrap_pieces(&format!("{url}, done"), 20, 3, '…');
    let parts: Vec<_> = lines
        .iter()
        .map(|line| {
            line.iter()
                .map(|piece| (piece.text.as_str(), piece.url, piece.link.clone()))
                .collect::<Vec<_>>()
        })
        .collect();
    let link = |inside| Some((url.to_string(), inside));
    assert_eq!(
        parts,
        [
            vec![("https://example.test", true, link(20))],
            vec![("/acme/widgets/issues", true, link(20))],
            vec![("/123,", true, link(4)), ("done", false, None)],
        ]
    );
    // A target with characters other than printable ASCII is not linked.
    let lines = width::wrap_pieces("https://example.test/café", 40, 3, '…');
    assert!(lines[0][0].url && lines[0][0].link.is_none());
}

#[test]
fn request_urls_show_in_full_and_link_on_a_capable_terminal() {
    let url = "https://example.test/acme/widgets/issues/123";
    let mut view = snapshot();
    view.runs.truncate(1);
    view.runs[0].request = format!("Fix the bug in {url}, then close it");
    for cols in [60, 80, 100] {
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
fn long_requests_wrap_in_the_request_column() {
    let mut view = snapshot();
    view.runs.truncate(1);
    view.runs[0].request =
        "Build the plan in /synthetic/plans/a-very-long-synthetic-plan-name.md and keep every step small"
            .into();
    for style in [PLAIN, STYLED] {
        let text = render::table(&view, 100, style);
        let lines: Vec<_> = text.lines().map(|line| visible(line).0).collect();
        let first = lines
            .iter()
            .position(|line| line.starts_with('🙋'))
            .unwrap();
        let at = lines[first].find("Build the plan").unwrap();
        let column = width::display_width(&lines[first][..at]);
        let more: Vec<_> = lines[first + 1..first + render::REQUEST_LINES].to_vec();
        for line in &more {
            assert_eq!(line.len() - line.trim_start().len(), column, "{text}");
            assert!(width::display_width(line) <= 100, "{line}");
        }
        let joined = std::iter::once(lines[first][at..].split("  ").next().unwrap())
            .chain(more.iter().map(|line| line.trim()))
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            joined.starts_with("Build the plan in /synthetic/plans/"),
            "{joined}"
        );
        assert!(joined.contains("keep"), "{text}");
    }
}

#[test]
fn narrow_layout_shortens_request_before_repo_and_keeps_branch() {
    let mut view = snapshot();
    view.runs.truncate(1);
    view.runs[0].repo = "repository12".into();
    view.runs[0].branch = Some("feature/long-branch".into());
    view.runs[0].request = "x".repeat(100);
    for (cols, repo_full, request_visible) in [(80, true, true), (55, false, false)] {
        let text = render::table(&view, cols, PLAIN);
        let row = text
            .lines()
            .find(|line| line.contains("feature/long-branch"))
            .unwrap();
        assert_eq!(row.contains("repository12"), repo_full, "{cols}: {row}");
        assert_eq!(row.contains('x'), request_visible, "{cols}: {row}");
    }
}

#[test]
fn an_added_run_does_not_hide_repo_when_other_columns_can_give_way() {
    let mut view = snapshot();
    view.runs.truncate(2);
    view.groups[1].count = 1;
    view.groups[2].count = 0;
    view.groups[3].count = 0;
    view.runs[0].branch = Some(format!("feature/{}", "x".repeat(24)));
    for row in &mut view.runs {
        row.repo = "repo-one".into();
        row.step.as_mut().unwrap().label = "P7 (PR)".into();
    }
    let mut failed = view.runs[1].clone();
    failed.n = 3;
    failed.state = State::Failed;
    failed.branch = Some("main".into());
    failed.step.as_mut().unwrap().label = "P3 (Guardrails)".into();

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
                header.contains("#") && header.contains("Repo") && header.contains("Branch"),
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
            assert!(lines[0].contains("Branch"));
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
fn table_rendering_keeps_json_snapshot_fields() {
    let view = snapshot();
    let before = serde_json::to_value(&view).unwrap();
    let _ = render::table(&view, 80, STYLED);
    let after = serde_json::to_value(&view).unwrap();
    assert_eq!(before, after);
    assert_eq!(after["runs"][2]["step"]["id"], "build");
    assert_eq!(after["runs"][2]["progress"]["done"], 10);
    assert_eq!(after["runs"][2]["progress"]["total"], 12);
}

#[test]
fn cost_cell_formats_dollars_or_not_available() {
    for (cost, text) in [
        (Some(0.0), "$0.00"),
        (Some(0.004), "$0.00"),
        (Some(0.005), "$0.01"),
        (Some(12.5), "$12.50"),
        (Some(999.999), "$1,000.00"),
        (Some(1200.43), "$1,200.43"),
        (Some(1_234_567.891), "$1,234,567.89"),
        (None, "N/A"),
        (Some(-1.0), "N/A"),
        (Some(f64::NAN), "N/A"),
        (Some(f64::INFINITY), "N/A"),
        (Some(999_999_999.99), "$999,999,999.99"),
        (Some(1e9), "N/A"),
        (Some(1e16), "N/A"),
    ] {
        assert_eq!(render::cost_cell(cost), text, "{cost:?}");
    }
}

#[test]
fn cost_is_the_last_right_aligned_column() {
    let mut view = snapshot();
    view.runs[0].session.cost = Some(1200.43);
    view.runs[1].session.cost = Some(3.5);
    for style in [PLAIN, STYLED] {
        let text = render::table(&view, 160, style);
        let lines: Vec<_> = text.lines().map(|line| visible(line).0).collect();
        let header = &lines[0];
        assert!(header.ends_with("Cost"), "{header}");
        let right = width::display_width(header);
        for (state, cell) in [
            (State::Waiting, "$1,200.43"),
            (State::Stalled, "$3.50"),
            (State::Failed, "N/A"),
        ] {
            let row = lines
                .iter()
                .find(|line| line.starts_with(render::state_symbol(state, style.emoji)))
                .unwrap();
            assert!(row.ends_with(&format!(" {cell}")), "{row}");
            assert_eq!(width::display_width(row), right, "{row}\n{header}");
        }
    }
}

#[test]
fn cost_gives_way_before_request_drops_below_its_header() {
    let view = snapshot();
    for cols in [80, 84, 85, 120] {
        let text = render::table(&view, cols, PLAIN);
        let header = text.lines().next().unwrap();
        if header.contains("Cost") {
            assert!(header.contains("Request"), "{cols}: {header}");
        }
        assert_eq!(
            header.contains("Cost"),
            text.lines().any(|line| line.ends_with("N/A")),
            "{cols}: {text}"
        );
    }
    assert!(!render::table(&view, 80, PLAIN).contains("Cost"));
    assert!(render::table(&view, 120, PLAIN).contains("Cost"));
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
    let done = text.lines().find(|line| line.contains('✅')).unwrap();
    assert!(without_cost(&visible(done).0).ends_with("--"));
    assert!(!done.contains("\x1b[31m"));
    view.runs[5].times.finished = Some(NOW);
    let text = render::table(&view, 100, STYLED);
    let done = text.lines().find(|line| line.contains('✅')).unwrap();
    assert!(without_cost(&visible(done).0).ends_with("1h 5m"));
    assert!(!done.contains("\x1b[31m"));
    assert!(!done.contains("\x1b[33m"));
    view.runs[5].session.gone = Some(true);
    let text = render::table(&view, 100, STYLED);
    let done = text.lines().find(|line| line.contains('✅')).unwrap();
    assert!(done.contains("session gone"));
    assert!(!done.contains("\x1b[31m"));
}

#[test]
fn dropped_columns_give_their_space_back_to_repo_and_request() {
    let mut view = snapshot();
    view.runs.truncate(1);
    view.runs[0].repo = "repository12".into();
    view.runs[0].request = "x".repeat(100);
    view.runs[0].step.as_mut().unwrap().id = "a-very-long-synthetic-step-name".into();
    let text = render::table(&view, 60, PLAIN);
    let row = text.lines().find(|line| line.starts_with('🙋')).unwrap();
    assert!(!row.contains("a-very-long"), "{row}");
    assert!(
        row.contains("repository12") && row.contains("xxxx"),
        "{row}"
    );
    assert!(width::display_width(row) <= 60, "{row}");
}

#[test]
fn in_step_width_matches_the_displayed_clock() {
    let cases = [
        (State::Waiting, NOW, NOW - 60_000, None, false, "1m"),
        (State::Waiting, NOW, NOW + 60_000, None, false, "0s"),
        (State::Waiting, NOW, 0, None, false, "--"),
        (State::Done, NOW, NOW - 65 * 60_000, None, false, "--"),
        (
            State::Done,
            NOW,
            NOW - 65 * 60_000,
            Some(NOW),
            false,
            "1h 5m",
        ),
        (
            State::Done,
            NOW,
            NOW - 60_000,
            Some(NOW - 120_000),
            false,
            "0s",
        ),
        (State::Waiting, NOW, 0, None, true, "session gone"),
        (State::Done, NOW, 0, None, true, "session gone"),
        (
            State::Waiting,
            u64::MAX,
            1,
            None,
            false,
            "213503982334d 14h",
        ),
        (
            State::Done,
            u64::MAX,
            1,
            Some(u64::MAX),
            false,
            "213503982334d 14h",
        ),
        (
            State::Waiting,
            u64::MAX,
            u64::MAX - 60_000,
            None,
            false,
            "1m",
        ),
    ];
    for (state, now, since, finished, gone, expected) in cases {
        let mut view = snapshot();
        view.now = now;
        view.runs.truncate(1);
        let row = &mut view.runs[0];
        row.state = state;
        row.group = state.group();
        row.branch = Some("feature/full-branch".into());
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
            let clock_col = width::display_width(&header[..header.find("In step").unwrap()]);
            let cost_col = width::display_width(&header[..header.find("Cost").unwrap()]);
            assert_eq!(cost_col - clock_col - 1, expected.len().max(7), "{text}");
            let rows: Vec<_> = lines
                .iter()
                .filter(|(line, _)| line.starts_with(render::state_symbol(state, style.emoji)))
                .collect();
            assert_eq!(rows.len(), 1, "{text}");
            let line = &rows[0].0;
            let start = line.find(expected).unwrap();
            assert_eq!(width::display_width(&line[..start]), clock_col, "{text}");
            assert!(line[start..].starts_with(&format!("{expected} ")), "{text}");
            assert!(line.contains("feature/full-branch"), "{text}");
            assert!(lines.iter().all(|(line, moves)| {
                width::display_width(line) <= 160 && moves.iter().all(|col| *col <= 160)
            }));
        }
    }
}

#[test]
fn in_step_header_reserves_width_without_rows() {
    let mut view = snapshot();
    view.runs.clear();
    for group in &mut view.groups {
        group.count = 0;
    }
    let text = render::table(&view, 120, PLAIN);
    let header = text.lines().next().unwrap();
    let clock = header.find("In step").unwrap();
    let cost = header.find("Cost").unwrap();
    assert_eq!(width::display_width(&header[clock..cost]) - 1, 7);
}

#[test]
fn in_step_uses_the_widest_row_and_stays_bounded_at_narrow_widths() {
    let mut view = snapshot();
    view.now = u64::MAX;
    for row in &mut view.runs {
        row.repo = "repo".into();
        row.branch = Some("feature/full-branch".into());
        row.times.step_since = u64::MAX - 60_000;
    }
    view.runs[1].session.gone = Some(true);
    view.runs[2].times.step_since = 1;
    view.runs[3].times.step_since = u64::MAX;
    view.runs[4].times.step_since = 0;
    view.runs[5].times.finished = Some(u64::MAX);
    let clocks = ["1m", "session gone", "213503982334d 14h", "0s", "--", "1m"];

    for cols in [25, 27, 40, 60, 80, 120, 160, usize::MAX] {
        for style in [
            PLAIN,
            STYLED,
            Style {
                emoji: false,
                ..STYLED
            },
        ] {
            let text = render::table(&view, cols, style);
            let lines: Vec<_> = text.lines().map(visible).collect();
            let header = &lines[0].0;
            if cols >= 27 {
                assert!(header.contains("Repo"), "{cols}: {text}");
            }
            if let (Some(clock), Some(cost)) = (header.find("In step"), header.find("Cost")) {
                assert_eq!(
                    width::display_width(&header[clock..cost]) - 1,
                    "213503982334d 14h".len(),
                    "{cols}: {text}"
                );
            }
            for (row, clock) in view.runs.iter().zip(clocks) {
                let line = &lines
                    .iter()
                    .find(|(line, _)| {
                        line.starts_with(render::state_symbol(row.state, style.emoji))
                    })
                    .unwrap()
                    .0;
                assert!(line.contains("feature/full-branch"), "{cols}: {line}");
                if let Some(header_clock) = header.find("In step") {
                    let clock_col = width::display_width(&header[..header_clock]);
                    let start = line.find(clock).unwrap();
                    assert_eq!(
                        width::display_width(&line[..start]),
                        clock_col,
                        "{cols}: {line}"
                    );
                }
            }
            let limit = cols.min(render::MAX_COLUMNS);
            assert!(
                lines.iter().all(|(line, moves)| {
                    width::display_width(line) <= limit && moves.iter().all(|col| *col <= limit)
                }),
                "{cols}: {text}"
            );
        }
    }
}

/// Two short open runs: the first on step `build`, the second on `second-opinion`.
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
fn narrow_header_starts_with_branch_until_the_state_cell_and_branch_fit() {
    let mut view = short_runs();
    view.runs.truncate(1);
    view.groups.truncate(1);
    // The state cell, a space and `Branch` need 9 cells with emoji and 8 in ASCII.
    for (style, cols, header, row) in [
        (PLAIN, 5, "Bran…", "🙋 feature/x"),
        (PLAIN, 6, "Branch", "🙋 feature/x"),
        (PLAIN, 8, "Branch", "🙋 feature/x"),
        (PLAIN, 9, "   Branch", "🙋 feature/x"),
        (PLAIN, 13, "   Branch", "🙋 feature/x"),
        (ASCII, 5, "Bran~", "? feature/x"),
        (ASCII, 6, "Branch", "? feature/x"),
        (ASCII, 7, "Branch", "? feature/x"),
        (ASCII, 8, "  Branch", "? feature/x"),
        (ASCII, 12, "  Branch", "? feature/x"),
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
fn step_drops_first_until_the_widest_step_id_fits() {
    let one = {
        let mut view = short_runs();
        view.runs.truncate(1);
        view.groups.truncate(1);
        view
    };
    let both = short_runs();
    for (view, style, cols, expected) in [
        (
            &one,
            PLAIN,
            42,
            "   #   Repo      Branch    Phase   In step\n\n\
             Waiting for you (1)\n\
             🙋 1   repo      feature/x 0% · P0 1m\n\
             Hidden: 12 done, 3 abandoned | 1 runs\n",
        ),
        (
            &one,
            PLAIN,
            43,
            "   #   Repo Branch    Phase   Step  In step\n\n\
             Waiting for you (1)\n\
             🙋 1   repo feature/x 0% · P0 build 1m\n\
             Hidden: 12 done, 3 abandoned | 1 runs\n",
        ),
        (
            &one,
            ASCII,
            41,
            "  #   Repo      Branch    Phase   In step\n\n\
             Waiting for you (1)\n\
             ? 1   repo      feature/x 0% | P0 1m\n\
             Hidden: 12 done, 3 abandoned | 1 runs\n",
        ),
        (
            &one,
            ASCII,
            42,
            "  #   Repo Branch    Phase   Step  In step\n\n\
             Waiting for you (1)\n\
             ? 1   repo feature/x 0% | P0 build 1m\n\
             Hidden: 12 done, 3 abandoned | 1 runs\n",
        ),
        // `second-opinion` sets the Step width for both rows, so Step needs nine more cells.
        (
            &both,
            PLAIN,
            52,
            "   #   Repo         Branch    Requ… Phase    In step\n\n\
             Waiting for you (1)\n\
             🙋 1   repo         feature/x Add    0% · P0 1m\n                              note\n\n\
             Stalled and failed (1)\n\
             🧊 2   repo         feature/x Add   14% · P1 1m\n                              note\n\
             Hidden: 12 done, 3 abandoned | 2 runs\n",
        ),
        (
            &both,
            PLAIN,
            53,
            "   #   Repo Branch    Phase    Step           In step\n\n\
             Waiting for you (1)\n\
             🙋 1   repo feature/x  0% · P0 build          1m\n\n\
             Stalled and failed (1)\n\
             🧊 2   repo feature/x 14% · P1 second-opinion 1m\n\
             Hidden: 12 done, 3 abandoned | 2 runs\n",
        ),
        (
            &both,
            ASCII,
            51,
            "  #   Repo         Branch    Requ~ Phase    In step\n\n\
             Waiting for you (1)\n\
             ? 1   repo         feature/x Add    0% | P0 1m\n                             note\n\n\
             Stalled and failed (1)\n\
             ~ 2   repo         feature/x Add   14% | P1 1m\n                             note\n\
             Hidden: 12 done, 3 abandoned | 2 runs\n",
        ),
        (
            &both,
            ASCII,
            52,
            "  #   Repo Branch    Phase    Step           In step\n\n\
             Waiting for you (1)\n\
             ? 1   repo feature/x  0% | P0 build          1m\n\n\
             Stalled and failed (1)\n\
             ~ 2   repo feature/x 14% | P1 second-opinion 1m\n\
             Hidden: 12 done, 3 abandoned | 2 runs\n",
        ),
    ] {
        assert_eq!(
            render::table(view, cols, style),
            expected,
            "{cols} {style:?}"
        );
    }
}
