use super::*;
use serde_json::json;

fn sample() -> RunState {
    serde_json::from_value(json!({"run":"T-00000000000000000000000001","request":"Synthetic note","branch":"topic","session":"s","open":0,"status":"open","flail":{},"waiting_for":"agent","questions":[],"answers":[]})).unwrap()
}

#[test]
fn remaining_question_wait_does_not_move_with_refused_done() {
    let mut st = sample();
    st.waiting_for = WaitingFor::Owner;
    st.questions.push(crate::state::Question {
        id: "B".into(),
        text: "Which?".into(),
        options: vec![],
        recommended: None,
        reason: None,
        ..Default::default()
    });
    let entries = vec![
        json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true,"questions":[{"id":"A"},{"id":"B"}]}}),
        json!({"ts":20,"request":{"op":"answer","question":"A"},"reply":{"ok":true,"questions":[{"id":"B"}]}}),
    ];
    let before = derive::LogFacts::from_entries(&st, &entries).waiting_since;
    assert_eq!(before, Some(20));
    let mut entries = entries;
    for ts in [30, 40] {
        entries.push(json!({"ts":ts,"request":{"op":"done"},"reply":{"ok":false}}));
        assert_eq!(
            derive::LogFacts::from_entries(&st, &entries).waiting_since,
            before
        );
    }
}

#[test]
fn question_saved_by_refused_call_has_a_fixed_wait_fallback() {
    let mut st = sample();
    st.waiting_for = WaitingFor::Owner;
    st.questions.push(crate::state::Question {
        id: "not-run-build".into(),
        text: "Why not?".into(),
        options: vec![],
        recommended: None,
        reason: None,
        ..Default::default()
    });
    let mut entries = vec![
        json!({"ts":10,"request":{"op":"start"},"reply":{"ok":true}}),
        json!({"ts":20,"request":{"op":"done"},"reply":{"ok":false,"refusal":{"code":"dirty-tree"}}}),
    ];
    let before = derive::LogFacts::from_entries(&st, &entries).waiting_since;
    entries.push(json!({"ts":30,"request":{"op":"done"},"reply":{"ok":false}}));
    assert_eq!(
        derive::LogFacts::from_entries(&st, &entries).waiting_since,
        before
    );
}

#[test]
fn line_height_skips_hyperlink_escapes() {
    let url = "https://example.test/acme/widgets/issues/123";
    let plain = format!("\x1b[28G{url}");
    let linked = format!("\x1b[28G\x1b]8;;{url}\x1b\\{url}\x1b]8;;\x1b\\");
    for cols in [40, 71, 72, 100] {
        assert_eq!(
            view::line_height(&linked, cols),
            view::line_height(&plain, cols),
            "{cols}"
        );
    }
    assert_eq!(view::line_height(&linked, 71), 1);
    assert_eq!(view::line_height(&linked, 70), 2);
    // BEL also ends an OSC sequence.
    assert_eq!(view::line_height(&format!("\x1b]8;;{url}\x07ab"), 2), 1);
}

#[test]
fn the_open_step_fills_with_its_active_time_and_never_closes_itself() {
    let min = 60 * 1000;
    let times = |step_since, last_event, owner_wait, waiting_since| Times {
        started: 1,
        last_event,
        step_since,
        step_owner_wait: owner_wait,
        waiting_since,
        finished: None,
        stopped: None,
    };
    // (state, step_since, last_event, owner wait, waiting since, now, typical, part)
    for (state, since, last, wait, waiting, now, typical, part) in [
        (State::Working, 1, 1, 0, None, 1, None, 0),
        (State::Working, 1, 1, 0, None, 1 + 5 * min, None, 450),
        (State::Working, 1, 1, 0, None, 1 + 10 * min, None, 900),
        (State::Waiting, 1, 1, 0, None, 1 + 30 * min, None, 966),
        (
            State::Working,
            1,
            1,
            0,
            None,
            1 + 2 * min,
            Some(2 * min),
            900,
        ),
        (State::Working, 1, 1, 0, None, 1 + 3 * min, Some(min), 966),
        (State::Working, 1, 1, 0, None, u64::MAX, Some(1), 998),
        (State::Working, 1, 1, 0, None, 1 + 5 * min, Some(0), 450),
        (State::Working, 0, 1, 0, None, 1 + 5 * min, None, 0),
        (
            State::Stalled,
            1,
            1 + 10 * min,
            0,
            None,
            1 + 99 * min,
            None,
            900,
        ),
        (
            State::Failed,
            1,
            1 + 10 * min,
            0,
            None,
            1 + 99 * min,
            None,
            900,
        ),
        (
            State::Idle,
            1,
            1 + 10 * min,
            0,
            None,
            1 + 14 * min,
            None,
            900,
        ),
        // A wait for the owner stops the clock at its start.
        (
            State::Waiting,
            1,
            1,
            0,
            Some(1 + 4 * min),
            1 + 30 * min,
            None,
            360,
        ),
        // An ended wait for the owner is not active time.
        (State::Working, 1, 1, 3 * min, None, 1 + 5 * min, None, 180),
    ] {
        let elapsed = step_elapsed(state, &times(since, last, wait, waiting), now);
        assert_eq!(
            step_part(elapsed, typical),
            part,
            "{state:?} since {since} last {last} wait {wait} waiting {waiting:?} now {now} typical {typical:?}"
        );
    }
    // The log gives the ended owner waits of the open step only.
    let mut st = sample();
    st.questions.clear();
    let line = |ts: u64, step: &str, waiting: &str| json!({"ts": ts, "request": {"op": "next"}, "reply": {"ok": true, "step": step, "waitingFor": waiting}});
    // (name, log, owner wait of the open step)
    for (name, entries, wait) in [
        ("no wait", vec![line(10, "build", "agent")], 0),
        (
            "an ended wait",
            vec![
                line(10, "build", "agent"),
                line(20, "build", "owner"),
                line(50, "build", "agent"),
            ],
            30,
        ),
        (
            "a wait of an earlier step",
            vec![
                line(10, "plan", "owner"),
                line(50, "plan", "agent"),
                line(60, "build", "agent"),
            ],
            0,
        ),
        (
            "a wait that ends with the next step",
            vec![
                line(10, "plan", "agent"),
                line(20, "plan", "owner"),
                line(50, "build", "agent"),
            ],
            0,
        ),
    ] {
        let facts = derive::LogFacts::from_entries(&st, &entries);
        assert_eq!(facts.step_owner_wait, wait, "{name}");
    }
}

#[test]
fn the_run_fills_by_the_typical_time_of_its_steps() {
    let min = 60 * 1000;
    let now = 1_000 * min;
    let typical = crate::typical_times::Typical {
        first: BTreeMap::from([
            ("plan".to_string(), min),
            ("build".to_string(), 7 * min),
            ("review".to_string(), 2 * min),
            ("tiny".to_string(), 0),
        ]),
        later: BTreeMap::from([("build".to_string(), min)]),
    };
    let row = |steps: &[&str], open: usize, elapsed: u64, check: Option<Value>| {
        let mut row = unreadable(
            &Repository {
                found: true,
                name: "repo".into(),
                common_dir: PathBuf::from("/nowhere"),
            },
            "T-1".into(),
        );
        row.state = State::Working;
        row.steps = steps.iter().map(|s| s.to_string()).collect();
        row.step = Some(Step {
            index: open,
            label: "P?".into(),
            id: steps[open].into(),
        });
        row.progress = Progress {
            done: open,
            total: steps.len(),
        };
        row.times.step_since = now - elapsed;
        row.times.last_event = now - elapsed;
        row.running_check = check;
        row
    };
    let weights: Vec<String> = ["plan", "build", "review", "build", "tiny", "new"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(
        step_weights(&weights, &typical),
        vec![min, 7 * min, 2 * min, min, STEP_LEAST, STEP_TYPICAL],
        "a later visit, a step without time and an unknown step"
    );
    let three = ["plan", "build", "review"];
    // (name, open step, its active time, running check, part of the run)
    for (name, open, elapsed, check, part) in [
        ("the start", 0, 0, None, Some(0)),
        // plan is whole (1 of 10 min) and build is at 9/10 of its 7 min.
        ("build at its typical time", 1, 7 * min, None, Some(730)),
        ("review at its start", 2, 0, None, Some(800)),
        (
            "a running check with time left",
            1,
            2 * min,
            Some(
                json!({"step": "build", "stepIndex": 1, "estimate": {"ms": 4 * min, "leftMs": 2 * min}}),
            ),
            // build is at half of 9/10 of 2 + 2 min: (1000 + 7 × 450) / 10.
            Some(415),
        ),
        (
            "the mutant pace wins over the estimate",
            1,
            2 * min,
            Some(
                json!({"step": "build", "mutants": {"leftMs": 0}, "estimate": {"leftMs": 9 * min}}),
            ),
            Some(730),
        ),
        (
            "a check of another step counts in no time",
            1,
            7 * min,
            Some(json!({"step": "review", "estimate": {"leftMs": 0}})),
            Some(730),
        ),
        (
            "a check of another visit counts in no time",
            1,
            7 * min,
            Some(json!({"step": "build", "stepIndex": 3, "estimate": {"leftMs": 0}})),
            Some(730),
        ),
    ] {
        assert_eq!(
            run_part(&row(&three, open, elapsed, check), &typical, now),
            part,
            "{name}"
        );
    }
}

#[test]
fn repository_base_problems_name_the_real_reason() {
    let patch = json!({"rounds": {"perCause": 3}});
    let not_clone = crate::testutil::temp_dir("dashboard-base-probe");
    let error = adlc_evidence::default_base(&not_clone).unwrap_err();
    let git_problem = format!("{} {}", error.message.trim(), error.next.trim());
    for (name, state) in [
        ("a folder that is not a clone", "not-clone"),
        ("main and master without HEAD", "ambiguous"),
        ("no origin ref", "missing"),
        ("a broken git link", "broken-link"),
    ] {
        let repo = match state {
            "not-clone" => crate::testutil::temp_dir("dashboard-base-not-clone"),
            _ => {
                let repo = crate::testutil::temp_repo("dashboard-base-origin");
                std::fs::create_dir_all(repo.join(".adlc")).unwrap();
                std::fs::write(
                    repo.join(".adlc/config.json"),
                    r#"{"gate":{"mode":"enforce"}}"#,
                )
                .unwrap();
                crate::testutil::git(&repo, &["add", "-A"]).unwrap();
                crate::testutil::git(&repo, &["commit", "-q", "-m", "Config"]).unwrap();
                if state == "ambiguous" {
                    for reference in ["refs/remotes/origin/main", "refs/remotes/origin/master"] {
                        crate::testutil::git(&repo, &["update-ref", reference, "HEAD"]).unwrap();
                    }
                }
                if state == "broken-link" {
                    std::fs::remove_dir_all(repo.join(".git")).unwrap();
                    std::fs::write(repo.join(".git"), "gitdir: missing\n").unwrap();
                }
                repo
            }
        };
        let top = repo.path.as_path();
        let preview = repo_settings::preview(top, "repo", &patch);
        let view = repo_settings::view(top, "repo");
        assert_eq!(preview["ok"], false, "{name}: {preview}");
        assert_eq!(preview["base"]["ref"], Value::Null, "{name}: {preview}");
        assert_eq!(preview["base"]["commit"], Value::Null, "{name}: {preview}");
        assert_eq!(view["base"], Value::Null, "{name}: {view}");
        let problems: Vec<&str> = preview["problems"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let problem = view["problem"].as_str();
        match state {
            "not-clone" => {
                assert!(
                    problems.contains(&git_problem.as_str()),
                    "{name}: {preview}"
                );
                assert_eq!(problem, Some(git_problem.as_str()), "{name}: {view}");
            }
            "ambiguous" => {
                let line = problems
                    .iter()
                    .find(|line| line.contains("origin/HEAD"))
                    .unwrap_or_else(|| panic!("{name}: {preview}"));
                for part in [
                    "origin/main",
                    "origin/master",
                    "origin/HEAD",
                    "git remote set-head origin --auto",
                ] {
                    assert!(line.contains(part), "{name}: {line}");
                }
                assert_eq!(problem, Some(*line), "{name}: {view}");
            }
            "missing" => {
                assert!(
                    problems.iter().any(|line| {
                        line.contains("no local ref of origin's default branch")
                            && line.contains("git fetch origin")
                    }),
                    "{name}: {preview}"
                );
                assert_eq!(problem, None, "{name}: {view}");
                let gate = view["settings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|setting| setting["key"] == "gate.mode")
                    .unwrap();
                assert_eq!(gate["value"], "enforce", "{name}: {view}");
            }
            "broken-link" => {
                let error = adlc_evidence::default_base(top).unwrap_err();
                let line = format!("{} {}", error.message.trim(), error.next.trim());
                assert!(problems.contains(&line.as_str()), "{name}: {preview}");
                assert_eq!(problem, Some(line.as_str()), "{name}: {view}");
            }
            _ => {}
        }
    }
}
