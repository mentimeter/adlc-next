//! Rendering conformance uses synthetic snapshots and explicit styling, not a pty.
mod support;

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

// Strip SGR; expand absolute horizontal moves into spaces as a terminal would.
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

#[test]
fn bars_start_at_same_column() {
    let view = snapshot();
    for cols in [60, 80, 120, 200] {
        for style in [
            PLAIN,
            Style {
                cursor_moves: false,
                ..STYLED
            },
            STYLED,
        ] {
            let text = render::table(&view, cols, style);
            let mut positions = vec![];
            let mut row_moves = vec![];
            for line in text.lines() {
                let (line, moves) = visible(line);
                assert!(width::display_width(&line) <= cols, "{cols}: {line}");
                if let Some(bar) = line.find(['█', '░']) {
                    let p = line[bar..].find(" P").unwrap() + bar + 1;
                    let step = p + 4; // ASCII P label is padded to three cells, then a space.
                    assert!(line[step..].starts_with("build") || line[step..].starts_with("done"));
                    positions.push((
                        width::display_width(&line[..bar]),
                        width::display_width(&line[..p]),
                        width::display_width(&line[..step]),
                    ));
                    if style.cursor_moves {
                        assert_eq!(moves.len(), 8);
                        assert_eq!(moves[4] - 1, positions.last().unwrap().0);
                        assert_eq!(moves[5] - 1, positions.last().unwrap().1);
                        assert_eq!(moves[6] - 1, positions.last().unwrap().2);
                        row_moves.push(moves);
                    }
                }
            }
            assert_eq!(positions.len(), 6);
            assert!(positions.windows(2).all(|p| p[0] == p[1]));
            assert!(row_moves.windows(2).all(|p| p[0] == p[1]));
            assert!(text.contains("P10"));
            assert!(text.contains("P11"));
        }
    }
}

#[test]
fn width_emoji_two_zero_width_marks_zero() {
    for text in ["🙋", "⚙️", "✅", "❌", "🧊", "⏸️", "界", "Ａ", "a\u{fe0f}"] {
        assert_eq!(width::display_width(text), 2, "{text}");
    }
    assert_eq!(width::display_width("\u{301}\u{200d}\u{fe0e}\u{fe0f}"), 0);
    assert_eq!(width::display_width("e\u{301}"), 1);
    assert_eq!(width::display_width("👩\u{200d}💻"), 4);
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
    assert!(render::table(&snapshot(), 80, PLAIN).contains("P0  build"));
    assert!(render::table(&snapshot(), 80, PLAIN).contains("P10 build failed"));
}

#[test]
fn bar_scales_to_step_count() {
    assert_eq!(render::bar(1, 3, 6, false), "██░░░░");
    assert_eq!(render::bar(3, 7, 7, false), "███░░░░");
    assert_eq!(render::bar(10, 12, 6, false), "█████░");
    assert_eq!(render::bar(12, 12, 6, false), "██████");
    assert_eq!(render::bar(0, 0, 6, false), "░░░░░░");
    assert_eq!(render::bar(1, 3, 6, true), "##----");
}

#[test]
fn done_and_failed_progress_text() {
    let text = render::table(&snapshot(), 100, PLAIN);
    assert!(text.contains("P11 done"));
    assert!(text.contains("P10 build failed"));
    assert!(!text.contains("10/12"));
    let lines: Vec<_> = text
        .lines()
        .filter(|l| l.contains("P11") || l.contains("P10"))
        .collect();
    assert!(lines[0].contains('░'));
    assert!(!lines[1].contains('░'));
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
    let text = render::table(
        &snapshot(),
        80,
        Style {
            emoji: false,
            ..PLAIN
        },
    );
    assert!(!text.contains(['█', '░', '🙋', '⚙', '✅', '❌', '🧊', '⏸']));
}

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
            assert_eq!(style.color, terminal && !no_color);
            assert_eq!(style.bold, terminal);
            assert_eq!(style.cursor_moves, terminal);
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
        assert!(text.contains("Progress"));
        assert!(text.contains("P0  build"));
        assert!(text.contains("1h 5m"));
        assert!(text.lines().all(|line| width::display_width(line) <= 60));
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
        let text = render::table(&snapshot(), 80, style);
        let header = text.lines().next().unwrap();
        let (plain, _) = visible(header);
        for title in ["#", "Repo", "Branch", "Request", "Progress", "In step"] {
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
                assert!(width::display_width(&plain) <= cols, "{cols}: {line:?}");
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
