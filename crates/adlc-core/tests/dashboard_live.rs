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

#[test]
fn stop_action_names_the_selected_run_without_changing_it() {
    let mut view = sample();
    view.handle(Key::Down);
    assert!(matches!(view.handle(Key::Char('x')), Action::Stop(r) if r.n == 2));
    assert_eq!(view.dashboard.runs.len(), 12);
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
    for control in ['\u{202e}', '\u{2066}', '\u{2028}', '\n'] {
        let mut path = row(1, State::Working);
        path.open.as_mut().unwrap().cwd = PathBuf::from(format!("/example/{control}name"));
        assert!(live::open_command(&path).is_none());

        let mut argument = row(1, State::Working);
        argument
            .open
            .as_mut()
            .unwrap()
            .command
            .push(format!("arg{control}value"));
        assert!(live::open_command(&argument).is_none());
    }
    let mut safe = row(1, State::Working);
    safe.open.as_mut().unwrap().command.push("café 🦀".into());
    assert!(live::open_command(&safe).unwrap().contains("'café 🦀'"));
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
