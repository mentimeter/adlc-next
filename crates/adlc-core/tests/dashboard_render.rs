//! Synthetic rendering conformance; terminal policy also runs under a Unix pty.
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
    let mut view = snapshot();
    let mut long = view.runs[3].clone();
    long.n = 7;
    long.step = Some(Step {
        index: 100,
        label: "P100".into(),
        id: "build".into(),
    });
    long.steps = vec!["build".into(); 101];
    long.progress = Progress {
        done: 100,
        total: 101,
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
                let (line, moves) = visible(line);
                assert!(width::display_width(&line) <= cols, "{cols}: {line}");
                // A row always ends in its clock. ASCII bars may be entirely '-'.
                if line.ends_with("1m") || line.ends_with("--") {
                    let bar = if style.emoji {
                        line.find(['█', '░']).unwrap()
                    } else {
                        line.char_indices()
                            .find(|(byte, _)| {
                                line[*byte..]
                                    .chars()
                                    .take_while(|c| matches!(c, '#' | '-'))
                                    .count()
                                    >= 3
                            })
                            .unwrap()
                            .0
                    };
                    let start = width::display_width(&line[..bar]);
                    let bar_len = line[bar..]
                        .chars()
                        .take_while(|c| {
                            if style.emoji {
                                matches!(c, '█' | '░')
                            } else {
                                matches!(c, '#' | '-')
                            }
                        })
                        .count();
                    let label = start + bar_len + 1;
                    let step = label + 5; // P100 is the widest label, then one separator.
                    let clock =
                        width::display_width(line.trim_end_matches("1m").trim_end_matches("--"));
                    let cells: Vec<_> = line
                        .char_indices()
                        .map(|(byte, _)| (width::display_width(&line[..byte]), byte))
                        .collect();
                    let at = |col| {
                        cells
                            .iter()
                            .find(|(c, _)| *c == col)
                            .map(|(_, b)| *b)
                            .unwrap()
                    };
                    let label_text = &line[at(label)..at(step)];
                    let unknown = line.split_whitespace().nth(1) == Some("9");
                    assert_eq!(label_text.trim().is_empty(), unknown);
                    assert!(unknown || label_text.trim().starts_with('P'));
                    assert!(!label_text.contains(['…', '~']));
                    let name = &line[at(step)..at(clock)];
                    if unknown {
                        assert!(name.trim().is_empty(), "{line}");
                    } else {
                        assert!(
                            name.starts_with("build") || name.starts_with("done"),
                            "{line}"
                        );
                    }
                    positions.push((start, label, step, clock));
                    if style.cursor_moves {
                        assert_eq!(moves.len(), 8);
                        assert_eq!(moves[4] - 1, positions.last().unwrap().0);
                        assert_eq!(moves[5] - 1, positions.last().unwrap().1);
                        assert_eq!(moves[6] - 1, positions.last().unwrap().2);
                        assert_eq!(moves[7] - 1, positions.last().unwrap().3);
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
    #[cfg(unix)]
    {
        use std::process::Command;
        let probe = Command::new("script").arg("--version").output();
        if let Err(error) = &probe
            && error.kind() == std::io::ErrorKind::NotFound
        {
            eprintln!("skipped: dashboard pty colour check needs script installed");
            return;
        }
        probe.unwrap();
        for value in [None, Some("1"), Some("")] {
            let mut command = Command::new("script");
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
                .env("XDG_STATE_HOME", path.join("state"))
                .env("ADLC_NEXT_REPOS", "")
                .env("ADLC_NEXT_SETTINGS", "");
            if let Some(value) = value {
                command.env("NO_COLOR", value);
            } else {
                command.env_remove("NO_COLOR");
            }
            let out = command.output().unwrap();
            assert!(out.status.success(), "{out:?}");
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(text.contains("P0") && text.contains("build"), "{text:?}");
            assert_eq!(
                text.contains("\x1b[31m"),
                value != Some("1"),
                "NO_COLOR={value:?}: {text:?}"
            );
        }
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
                "width_and_no_color_environment_policy",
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
        assert!(text.lines().all(|line| width::display_width(line) <= cols));
    }
}

#[test]
fn unknown_schedule_has_empty_bar_and_blank_label() {
    let mut view = snapshot();
    for row in &mut view.runs {
        row.steps.clear();
        row.step = None;
        row.progress = Progress { done: 0, total: 0 };
    }
    let text = render::table(&view, 120, STYLED);
    assert!(!text.contains("unknown step"));
    for (i, row) in text.lines().filter(|l| l.contains('░')).enumerate() {
        let (line, moves) = visible(row);
        assert!(!line.contains('█'));
        assert_eq!(moves.len(), 8);
        let after_bar = line.rfind('░').unwrap() + '░'.len_utf8();
        let tail = &line[after_bar..];
        assert!(!tail.contains(" P"));
        if i == 2 {
            assert!(tail.contains("failed"));
        }
        if i == 5 {
            assert!(tail.contains("done"));
        }
    }
    assert_eq!(text.lines().filter(|l| l.contains('░')).count(), 6);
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
                        conservative_cells(line) <= cols,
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
        assert!(
            text.lines().all(|line| !visible(line).0.trim().is_empty()),
            "{cols}: {text:?}"
        );
        let header_moves = visible(text.lines().next().unwrap()).1;
        for line in text.lines().filter(|line| {
            line.contains("build") || line.contains("done") || line.contains("failed")
        }) {
            let (plain, moves) = visible(line);
            assert!(width::display_width(&plain) <= cols);
            if plain.ends_with("1m") || plain.ends_with("--") {
                assert_eq!(header_moves.last(), moves.last(), "{cols}: {text:?}");
            }
        }
    }
    for cols in [20, 30, 40] {
        let text = render::table(&view, cols, PLAIN);
        assert!(
            text.lines()
                .any(|line| line.starts_with('✅') && line.contains("done")),
            "{cols}: {text}"
        );
        assert!(
            text.lines()
                .any(|line| line.starts_with('❌') && line.contains("failed")),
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
        assert!(text.contains("12345"), "{cols}: {text}");
        assert!(text.contains("P100"), "{cols}: {text}");
        assert!(text.lines().all(|line| width::display_width(line) <= cols));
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
    let done = text.lines().find(|line| line.contains('✅')).unwrap();
    assert!(visible(done).0.ends_with("--"));
    assert!(!done.contains("\x1b[31m"));
    view.runs[5].times.finished = Some(NOW);
    let text = render::table(&view, 100, STYLED);
    let done = text.lines().find(|line| line.contains('✅')).unwrap();
    assert!(visible(done).0.ends_with("1h 5m"));
    assert!(!done.contains("\x1b[31m"));
    assert!(!done.contains("\x1b[33m"));
    view.runs[5].session.gone = Some(true);
    let text = render::table(&view, 100, STYLED);
    let done = text.lines().find(|line| line.contains('✅')).unwrap();
    assert!(done.contains("session gone"));
    assert!(!done.contains("\x1b[31m"));
}
