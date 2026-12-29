use crate::support;
use adlc_conformance::fixture::Scratch;
use adlc_mutator::{MutatorError, RunResult, Runner, SyntaxCheck, TestFile};
use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};
/// Moves the manual clock forward, or sleeps when no manual clock is installed.
fn spend(time: Duration) {
    if let Some(clock) = adlc_base::clock::current() {
        clock.advance(time);
    } else {
        std::thread::sleep(time);
    }
}

struct Fake {
    file: PathBuf,
    expected: Vec<Vec<u8>>,
    seen: usize,
    last: SystemTime,
    result: RunResult,
    panic: bool,
    timeouts: Vec<Duration>,
    exhaust_deadline: Option<Instant>,
    killing_file: Option<TestFile>,
    syntax_check: Option<SyntaxCheck>,
}
impl Runner for Fake {
    fn take_syntax_check(&mut self) -> Option<SyntaxCheck> {
        self.syntax_check.clone()
    }
    fn take_killing_file(&mut self) -> Option<TestFile> {
        self.killing_file.clone()
    }
    fn run(&mut self, timeout: Duration) -> Result<RunResult, MutatorError> {
        use sha2::{Digest, Sha256};
        self.timeouts.push(timeout);
        assert_eq!(std::fs::read(&self.file).unwrap(), self.expected[self.seen]);
        let journal: serde_json::Value = serde_json::from_slice(
            &std::fs::read(
                self.file
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .join("state/restore.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            journal["mutantSha256"],
            adlc_base::lower_hex(&Sha256::digest(&self.expected[self.seen]))
        );
        let modified = std::fs::metadata(&self.file).unwrap().modified().unwrap();
        assert!(modified > self.last);
        self.last = modified;
        self.seen += 1;
        assert!(!self.panic, "synthetic runner panic");
        if let Some(deadline) = self.exhaust_deadline {
            spend(deadline.saturating_duration_since(adlc_base::clock::now()));
        }
        Ok(self.result)
    }
}
fn setup(label: &str) -> (Scratch, Vec<adlc_mutator::Mutant>, Vec<u8>, Fake) {
    let scratch = adlc_conformance::target_scratch!(label);
    let file = scratch.path.join("src/lib.rs");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let input = support::input();
    std::fs::write(&file, &input.bytes).unwrap();
    let source = input.bytes.clone();
    let mutants = support::load().generate(vec![input]).unwrap().mutants;
    let runner = Fake {
        file,
        expected: mutants.iter().map(|m| m.apply(&source)).collect(),
        seen: 0,
        last: SystemTime::UNIX_EPOCH,
        result: RunResult::Failed,
        panic: false,
        timeouts: Vec::new(),
        exhaust_deadline: None,
        killing_file: None,
        syntax_check: None,
    };
    (scratch, mutants, source, runner)
}
#[test]
fn ordered_runs_restore_bytes_increase_timestamps_and_resume() {
    let (s, mut mutants, source, mut runner) = setup("run-loop");
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    assert!(mutants.len() > 1);
    let deadline = adlc_base::clock::now() + Duration::from_secs(2);
    runner.exhaust_deadline = Some(deadline);
    adlc_mutator::run(
        &s.path,
        &s.path.join("state"),
        &mut mutants,
        deadline,
        Duration::from_secs(1),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.seen, 1);
    assert_eq!(
        runner.timeouts,
        [Duration::from_secs(1)],
        "a mutant with enough budget gets its full timeout"
    );
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    assert_eq!(mutants[0].outcome, "killed");
    assert!(mutants[1..].iter().all(|m| m.outcome == "pending"));
    runner.result = RunResult::TimedOut;
    runner.exhaust_deadline = None;
    runner.last = std::fs::metadata(&runner.file).unwrap().modified().unwrap();
    let resumed_at = adlc_base::clock::system_now();
    adlc_mutator::run(
        &s.path,
        &s.path.join("state"),
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(3600),
        Duration::from_secs(1),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.seen, mutants.len());
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    assert!(mutants[1..].iter().all(|m| m.outcome == "timeout"));
    assert!(
        std::fs::metadata(&runner.file).unwrap().modified().unwrap()
            <= adlc_base::clock::system_now()
    );
    assert!(
        std::fs::metadata(&runner.file).unwrap().modified().unwrap()
            >= resumed_at - Duration::from_secs(2)
    );
    assert!(!s.path.join("state/restore.json").exists());
}
#[test]
fn panic_restores_and_crash_journal_recovers() {
    let (s, mut mutants, source, mut runner) = setup("run-panic");
    runner.panic = true;
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| adlc_mutator::run(
            &s.path,
            &s.path.join("state"),
            &mut mutants,
            adlc_base::clock::now() + Duration::from_secs(3600),
            Duration::from_secs(1),
            &mut runner
        )))
        .is_err()
    );
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    let state = s.path.join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("restore.bin"), &source).unwrap();
    use sha2::{Digest, Sha256};
    std::fs::write(state.join("restore.json"), serde_json::json!({"file":"src/lib.rs","originalSha256":adlc_base::lower_hex(&Sha256::digest(&source)),"mutantSha256":adlc_base::lower_hex(&Sha256::digest(b"interrupted mutant"))}).to_string()).unwrap();
    std::fs::write(&runner.file, "interrupted mutant").unwrap();
    adlc_mutator::recover(&s.path, &state).unwrap();
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    assert!(!state.join("restore.json").exists());
}

#[test]
fn budget_cut_timeout_stays_pending_and_is_retried_until_it_survives() {
    struct NeedsTime {
        calls: usize,
    }
    impl Runner for NeedsTime {
        fn run(&mut self, timeout: Duration) -> Result<RunResult, MutatorError> {
            self.calls += 1;
            Ok(if self.calls > 1 && timeout < Duration::from_secs(7200) {
                RunResult::TimedOut
            } else {
                RunResult::Passed
            })
        }
    }
    let (s, mut mutants, source, runner) = setup("budget-cut");
    mutants.truncate(3);
    let state = s.path.join("state");
    adlc_mutator::save(&state, &serde_json::json!({"mutants":mutants})).unwrap();
    let mut needs_time = NeedsTime { calls: 0 };
    adlc_mutator::run(
        &s.path,
        &state,
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(3600),
        Duration::from_secs(7200),
        &mut needs_time,
    )
    .unwrap();
    assert_eq!(
        needs_time.calls, 2,
        "finish one mutant, then stop at the budget-cut mutant"
    );
    assert_eq!(mutants[0].outcome, "survived");
    assert!(
        mutants[1..].iter().all(|m| m.outcome == "pending"),
        "after one completed mutant, a budget timeout is not a completed outcome"
    );
    let result: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state.join("result.json")).unwrap()).unwrap();
    assert_eq!(result["mutants"][0]["outcome"], "survived");
    assert!(
        result["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .skip(1)
            .all(|m| m["outcome"] == "pending")
    );
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    assert!(!state.join("restore.json").exists());
    adlc_mutator::run(
        &s.path,
        &state,
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(10800),
        Duration::from_secs(7200),
        &mut needs_time,
    )
    .unwrap();
    assert_eq!(
        needs_time.calls, 4,
        "retry the interrupted mutant as well as the next one"
    );
    assert!(mutants.iter().all(|m| m.outcome == "survived"));
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
}

#[test]
fn no_mutant_runs_past_the_hard_deadline_even_with_a_longer_full_limit() {
    struct Hanging {
        calls: usize,
    }
    impl Runner for Hanging {
        fn run(&mut self, timeout: Duration) -> Result<RunResult, MutatorError> {
            self.calls += 1;
            assert!(timeout > Duration::ZERO && timeout <= Duration::from_secs(1));
            Ok(RunResult::TimedOut)
        }
    }
    let (s, mut mutants, source, mut passing) = setup("first-hanging-mutant");
    mutants.truncate(3);
    let state = s.path.join("state");
    adlc_mutator::save(&state, &serde_json::json!({"mutants":mutants})).unwrap();
    let mut hanging = Hanging { calls: 0 };
    for budget in [Duration::ZERO, Duration::from_secs(1)] {
        adlc_mutator::run(
            &s.path,
            &state,
            &mut mutants,
            adlc_base::clock::now() + budget,
            Duration::from_secs(5),
            &mut hanging,
        )
        .unwrap();
        assert_eq!(hanging.calls, usize::from(!budget.is_zero()));
        assert!(
            mutants.iter().all(|m| m.outcome == "pending"),
            "a cut first mutant must not count as a full-limit timeout"
        );
        let result: serde_json::Value =
            serde_json::from_slice(&std::fs::read(state.join("result.json")).unwrap()).unwrap();
        assert!(
            result["mutants"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["outcome"] == "pending")
        );
        assert_eq!(std::fs::read(&passing.file).unwrap(), source);
        assert!(!state.join("restore.json").exists());
    }
    passing.result = RunResult::Passed;
    adlc_mutator::run(
        &s.path,
        &state,
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(3600),
        Duration::from_secs(5),
        &mut passing,
    )
    .unwrap();
    assert_eq!(
        passing.seen, 3,
        "resume all mutants without accepting a cut timeout as caught"
    );
    assert!(mutants.iter().all(|m| m.outcome == "survived"));
    assert_eq!(std::fs::read(&passing.file).unwrap(), source);
}

#[test]
fn each_survivor_is_reported_when_it_is_decided_before_the_pass_ends() {
    let (s, mut mutants, _, mut runner) = setup("reported-survivors");
    mutants.truncate(2);
    runner.result = RunResult::Passed;
    let state = s.path.join("state");
    // For each reported mutant: its id, and the outcomes that `result.json` held at that moment.
    let mut reported = Vec::new();
    adlc_mutator::run_reporting(
        &s.path,
        &state,
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(3600),
        Duration::from_secs(1),
        &mut runner,
        &mut |mutant| {
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(state.join("result.json")).unwrap()).unwrap();
            let outcomes = saved["mutants"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["outcome"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>();
            reported.push((mutant.id.clone(), mutant.outcome.clone(), outcomes));
        },
    )
    .unwrap();
    assert_eq!(
        reported,
        [
            (
                mutants[0].id.clone(),
                "survived".to_owned(),
                vec!["survived".to_owned(), "pending".to_owned()]
            ),
            (
                mutants[1].id.clone(),
                "survived".to_owned(),
                vec!["survived".to_owned(), "survived".to_owned()]
            ),
        ],
        "the first survivor is reported while the second mutant is still pending"
    );
}
#[test]
fn a_cut_mutant_is_not_reported() {
    let (s, mut mutants, _, mut runner) = setup("reported-cut");
    mutants.truncate(1);
    runner.result = RunResult::Cut;
    let mut reported = 0;
    adlc_mutator::run_reporting(
        &s.path,
        &s.path.join("state"),
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(3600),
        Duration::from_secs(1),
        &mut runner,
        &mut |_| reported += 1,
    )
    .unwrap();
    assert_eq!(mutants[0].outcome, "pending");
    assert_eq!(reported, 0);
}
#[test]
fn unviable_is_not_killed() {
    let (s, mut mutants, _, mut runner) = setup("unviable");
    mutants.truncate(1);
    runner.result = RunResult::Unviable;
    adlc_mutator::run(
        &s.path,
        &s.path.join("state"),
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(3600),
        Duration::from_secs(1),
        &mut runner,
    )
    .unwrap();
    assert_eq!(mutants[0].outcome, "unviable");
}

#[test]
fn killing_file_is_recorded_only_for_a_kill() {
    let file = TestFile {
        file: "tests/strong.test.ts".into(),
        project: Some("unit".into()),
    };
    for (result, outcome, recorded) in [
        (RunResult::Failed, "killed", true),
        (RunResult::Passed, "survived", false),
        (RunResult::Unviable, "unviable", false),
        (RunResult::TimedOut, "timeout", false),
    ] {
        let (s, mut mutants, _, mut runner) = setup(&format!("killing-file-{outcome}"));
        mutants.truncate(1);
        runner.result = result;
        runner.killing_file = Some(file.clone());
        adlc_mutator::run(
            &s.path,
            &s.path.join("state"),
            &mut mutants,
            adlc_base::clock::now() + Duration::from_secs(3600),
            Duration::from_secs(1),
            &mut runner,
        )
        .unwrap();
        assert_eq!(mutants[0].outcome, outcome);
        assert_eq!(
            mutants[0].killing_file,
            recorded.then(|| file.clone()),
            "{outcome}"
        );
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(s.path.join("state/result.json")).unwrap())
                .unwrap();
        let expected = if recorded {
            serde_json::json!({"file":"tests/strong.test.ts","project":"unit"})
        } else {
            serde_json::Value::Null
        };
        assert_eq!(saved["mutants"][0]["killingFile"], expected, "{outcome}");
    }
}

#[test]
fn recover_preserves_edits_and_clears_an_already_restored_journal() {
    use sha2::{Digest, Sha256};
    let (s, _, source, runner) = setup("recover-edits");
    let state = s.path.join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("restore.bin"), &source).unwrap();
    std::fs::write(state.join("restore.json"), serde_json::json!({"file":"src/lib.rs","originalSha256":adlc_base::lower_hex(&Sha256::digest(&source)),"mutantSha256":adlc_base::lower_hex(&Sha256::digest(b"mutant"))}).to_string()).unwrap();
    std::fs::write(&runner.file, "a later edit").unwrap();
    let error = adlc_mutator::recover(&s.path, &state).unwrap_err();
    assert!(!error.next.is_empty());
    assert_eq!(std::fs::read(&runner.file).unwrap(), b"a later edit");
    assert!(state.join("restore.json").exists());
    std::fs::write(&runner.file, &source).unwrap();
    let before = std::fs::metadata(&runner.file).unwrap().modified().unwrap();
    adlc_mutator::recover(&s.path, &state).unwrap();
    assert_eq!(
        std::fs::metadata(&runner.file).unwrap().modified().unwrap(),
        before
    );
    assert!(!state.join("restore.json").exists());
    assert!(!state.join("restore.bin").exists());
}

#[test]
fn expired_budget_leaves_a_possible_survivor_pending_without_running_it() {
    let (s, mut mutants, source, mut runner) = setup("expired-budget-survivor");
    mutants.truncate(2);
    runner.result = RunResult::Passed;
    adlc_mutator::run(
        &s.path,
        &s.path.join("state"),
        &mut mutants,
        adlc_base::clock::now(),
        Duration::from_secs(5),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.seen, 0);
    assert!(runner.timeouts.is_empty());
    assert!(mutants.iter().all(|m| m.outcome == "pending"));
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
}

#[test]
fn a_cut_first_mutant_stays_pending_and_the_next_call_finishes_it() {
    let (s, mut mutants, source, mut runner) = setup("cut-first-resume");
    // A manual clock holds the one second of the first call, so slow setup cannot spend it.
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    mutants.truncate(1);
    let state = s.path.join("state");
    adlc_mutator::save(
        &state,
        &serde_json::json!({"baselineMs":461109,"mutants":mutants}),
    )
    .unwrap();
    runner.result = RunResult::TimedOut;
    adlc_mutator::run(
        &s.path,
        &state,
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(1),
        Duration::from_secs(7200),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.seen, 1);
    assert!(runner.timeouts[0] <= Duration::from_secs(1));
    assert_eq!(mutants[0].outcome, "pending");
    assert!(mutants[0].timeout_ms > 0 && mutants[0].timeout_ms <= 1000);
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state.join("result.json")).unwrap()).unwrap();
    assert_eq!(saved["baselineMs"], 461109);
    assert_eq!(saved["mutants"][0]["outcome"], "pending");
    assert_eq!(
        saved["mutants"][0]["timeoutMs"],
        serde_json::json!(mutants[0].timeout_ms)
    );
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    assert!(!state.join("restore.json").exists());
    runner.result = RunResult::Passed;
    runner.expected = vec![runner.expected[0].clone(); 2];
    runner.last = std::fs::metadata(&runner.file).unwrap().modified().unwrap();
    adlc_mutator::run(
        &s.path,
        &state,
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(3600),
        Duration::from_secs(5),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.seen, 2);
    assert_eq!(runner.timeouts[1], Duration::from_secs(5));
    assert_eq!(mutants[0].outcome, "survived");
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    assert!(!state.join("restore.json").exists());
}

#[test]
fn recovery_refuses_a_truncated_original_without_touching_the_mutant() {
    use sha2::{Digest, Sha256};
    let (s, _, source, runner) = setup("recover-truncated");
    let state = s.path.join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("restore.bin"), &source[..source.len() / 2]).unwrap();
    std::fs::write(
        state.join("restore.json"),
        serde_json::json!({
            "file":"src/lib.rs",
            "originalSha256":adlc_base::lower_hex(&Sha256::digest(&source)),
            "mutantSha256":adlc_base::lower_hex(&Sha256::digest(b"mutant"))
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(&runner.file, b"mutant").unwrap();
    let error = adlc_mutator::recover(&s.path, &state).unwrap_err();
    assert!(error.message.contains("restore.bin"), "{error:?}");
    assert!(!error.next.is_empty());
    assert_eq!(std::fs::read(&runner.file).unwrap(), b"mutant");
    assert!(state.join("restore.json").exists());
}

#[test]
fn mutation_and_restore_replace_whole_files_instead_of_overwriting_them() {
    use std::io::Read;
    struct Observer {
        path: PathBuf,
        original: Vec<u8>,
        original_handle: std::fs::File,
        mutant_handle: Option<std::fs::File>,
    }
    impl Runner for Observer {
        fn run(&mut self, _: Duration) -> Result<RunResult, MutatorError> {
            let mut bytes = Vec::new();
            self.original_handle.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, self.original, "the old file must remain intact");
            self.mutant_handle = Some(std::fs::File::open(&self.path).unwrap());
            Ok(RunResult::Failed)
        }
    }
    let (s, mut mutants, source, runner) = setup("atomic-source");
    mutants.truncate(1);
    let expected = mutants[0].apply(&source);
    let mut observer = Observer {
        original_handle: std::fs::File::open(&runner.file).unwrap(),
        path: runner.file,
        original: source.clone(),
        mutant_handle: None,
    };
    adlc_mutator::run(
        &s.path,
        &s.path.join("state"),
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(3600),
        Duration::from_secs(1),
        &mut observer,
    )
    .unwrap();
    let mut bytes = Vec::new();
    observer
        .mutant_handle
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(
        bytes, expected,
        "restoring must not overwrite the mutant file"
    );
    assert_eq!(std::fs::read(observer.path).unwrap(), source);
}

#[test]
fn run_maps_checkout_line_endings_without_changing_restored_bytes() {
    for crlf_input in [true, false] {
        let (s, _, _, mut runner) = setup("checkout-line-endings");
        let mut input = support::input();
        let lf = String::from_utf8(input.bytes)
            .unwrap()
            .replace("\r\n", "\n");
        let crlf = lf.replace('\n', "\r\n");
        input.bytes = if crlf_input {
            crlf.as_bytes()
        } else {
            lf.as_bytes()
        }
        .to_vec();
        let mut mutants = support::load().generate(vec![input]).unwrap().mutants;
        let target = if crlf_input {
            lf.as_bytes()
        } else {
            crlf.as_bytes()
        };
        std::fs::write(&runner.file, target).unwrap();
        let mut target_input = support::input();
        target_input.bytes = target.to_vec();
        let expected = support::load()
            .generate(vec![target_input])
            .unwrap()
            .mutants;
        runner.expected = expected.iter().map(|m| m.apply(target)).collect();
        adlc_mutator::run(
            &s.path,
            &s.path.join("state"),
            &mut mutants,
            adlc_base::clock::now() + Duration::from_secs(3600),
            Duration::from_secs(1),
            &mut runner,
        )
        .unwrap();
        assert_eq!(runner.seen, mutants.len());
        assert_eq!(std::fs::read(&runner.file).unwrap(), target);
    }
}

#[test]
fn recovery_and_run_remove_the_recorded_source_temporary() {
    struct Interrupted;
    impl Runner for Interrupted {
        fn run(&mut self, _: Duration) -> Result<RunResult, MutatorError> {
            unreachable!("there are no pending mutants")
        }
    }
    // Seed the on-disk state left between creating a source temporary and rename.
    for resume in [false, true] {
        use sha2::{Digest, Sha256};
        let (s, _, source, runner) = setup("recover-source-temporary");
        let state = s.path.join("state");
        std::fs::create_dir_all(&state).unwrap();
        let name = ".adlc-mutation-123-456.tmp";
        let temporary = runner.file.parent().unwrap().join(name);
        std::fs::write(&temporary, b"partial replacement").unwrap();
        std::fs::write(state.join("restore.bin"), &source).unwrap();
        if resume {
            std::fs::write(&runner.file, b"mutant").unwrap();
        }
        std::fs::write(
            state.join("restore.json"),
            serde_json::json!({
                "file":"src/lib.rs", "temporary":name,
                "originalSha256":adlc_base::lower_hex(&Sha256::digest(&source)),
                "mutantSha256":adlc_base::lower_hex(&Sha256::digest(b"mutant"))
            })
            .to_string(),
        )
        .unwrap();
        if resume {
            adlc_mutator::run(
                &s.path,
                &state,
                &mut [],
                adlc_base::clock::now(),
                Duration::from_secs(1),
                &mut Interrupted,
            )
            .unwrap();
        } else {
            adlc_mutator::recover(&s.path, &state).unwrap();
        }
        assert!(
            !temporary.exists(),
            "recovery must remove the recorded temporary"
        );
        assert_eq!(std::fs::read(&runner.file).unwrap(), source);
        assert!(!state.join("restore.json").exists());
    }
}

#[test]
fn recovery_normalizes_a_future_timestamp_after_an_interrupted_restore() {
    use sha2::{Digest, Sha256};
    let (s, _, source, runner) = setup("recover-future-time");
    let state = s.path.join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("restore.bin"), &source).unwrap();
    std::fs::write(
        state.join("restore.json"),
        serde_json::json!({
            "file":"src/lib.rs",
            "originalSha256":adlc_base::lower_hex(&Sha256::digest(&source)),
            "mutantSha256":adlc_base::lower_hex(&Sha256::digest(b"mutant"))
        })
        .to_string(),
    )
    .unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&runner.file)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
    let before = SystemTime::now();
    adlc_mutator::recover(&s.path, &state).unwrap();
    let modified = std::fs::metadata(&runner.file).unwrap().modified().unwrap();
    assert!(
        modified <= SystemTime::now(),
        "recovery must not leave a future timestamp"
    );
    assert!(modified >= before - Duration::from_secs(2));
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    assert!(!state.join("restore.json").exists());
}

#[test]
fn run_records_the_source_temporary_before_calling_the_runner() {
    struct InspectJournal {
        state: PathBuf,
        source: PathBuf,
        seen: bool,
    }
    impl Runner for InspectJournal {
        fn run(&mut self, _: Duration) -> Result<RunResult, MutatorError> {
            let journal: serde_json::Value =
                serde_json::from_slice(&std::fs::read(self.state.join("restore.json")).unwrap())
                    .unwrap();
            let name = journal["temporary"]
                .as_str()
                .expect("journal records source temporary");
            assert!(name.starts_with(".adlc-mutation-") && name.ends_with(".tmp"));
            let temporary = self.source.parent().unwrap().join(name);
            assert!(!temporary.exists(), "temporary was renamed onto the source");
            self.seen = true;
            Ok(RunResult::Passed)
        }
    }
    let (s, mut mutants, source, runner) = setup("journal-source-temporary");
    mutants.truncate(1);
    let mut inspector = InspectJournal {
        state: s.path.join("state"),
        source: runner.file,
        seen: false,
    };
    adlc_mutator::run(
        &s.path,
        &inspector.state.clone(),
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(3600),
        Duration::from_secs(1),
        &mut inspector,
    )
    .unwrap();
    assert!(inspector.seen);
    assert_eq!(std::fs::read(&inspector.source).unwrap(), source);
    assert!(!inspector.state.join("restore.json").exists());
}

#[test]
fn pending_classifies_a_journal_without_changing_any_file() {
    use adlc_mutator::{Leftover, Pending};
    use sha2::{Digest, Sha256};
    let (s, _, source, runner) = setup("pending-classifies");
    let state = s.path.join("state");
    assert_eq!(adlc_mutator::pending(&s.path, &state).unwrap(), None);
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("restore.bin"), &source).unwrap();
    let journal = serde_json::json!({
        "file":"src/lib.rs",
        "originalSha256":adlc_base::lower_hex(&Sha256::digest(&source)),
        "mutantSha256":adlc_base::lower_hex(&Sha256::digest(b"mutant"))
    })
    .to_string();
    std::fs::write(state.join("restore.json"), &journal).unwrap();
    for (current, leftover) in [
        (&b"mutant"[..], Leftover::Mutant),
        (&source[..], Leftover::Restored),
        (&b"a later edit"[..], Leftover::Changed),
    ] {
        std::fs::write(&runner.file, current).unwrap();
        assert_eq!(
            adlc_mutator::pending(&s.path, &state).unwrap(),
            Some(Pending {
                file: "src/lib.rs".into(),
                leftover
            })
        );
        assert_eq!(std::fs::read(&runner.file).unwrap(), current);
        assert_eq!(std::fs::read(state.join("restore.bin")).unwrap(), source);
        assert_eq!(
            std::fs::read_to_string(state.join("restore.json")).unwrap(),
            journal
        );
    }
    std::fs::write(state.join("restore.bin"), b"damaged").unwrap();
    assert_eq!(
        adlc_mutator::pending(&s.path, &state)
            .unwrap()
            .unwrap()
            .leftover,
        Leftover::BadBackup
    );
}

#[test]
fn syntax_check_is_recorded_for_each_mutant_that_ran() {
    for (result, outcome, check, expected) in [
        (
            RunResult::Passed,
            "survived",
            None,
            serde_json::json!({"status":"not-run"}),
        ),
        (
            RunResult::Failed,
            "killed",
            Some(SyntaxCheck::pass()),
            serde_json::json!({"status":"pass"}),
        ),
        (
            RunResult::Unviable,
            "unviable",
            Some(SyntaxCheck::fail("error: expected `;`")),
            serde_json::json!({"status":"fail","reason":"error: expected `;`"}),
        ),
    ] {
        let (s, mut mutants, _, mut runner) = setup(&format!("syntax-check-{outcome}"));
        mutants.truncate(1);
        runner.result = result;
        runner.syntax_check = check;
        adlc_mutator::run(
            &s.path,
            &s.path.join("state"),
            &mut mutants,
            adlc_base::clock::now() + Duration::from_secs(3600),
            Duration::from_secs(1),
            &mut runner,
        )
        .unwrap();
        assert_eq!(mutants[0].outcome, outcome);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(s.path.join("state/result.json")).unwrap())
                .unwrap();
        assert_eq!(saved["mutants"][0]["syntaxCheck"], expected, "{outcome}");
    }
}

#[test]
fn a_mutant_that_the_time_left_cannot_finish_waits_for_the_next_call() {
    struct Measured {
        runs: usize,
        took: Duration,
        timeouts: Vec<Duration>,
    }
    impl Runner for Measured {
        fn run(&mut self, timeout: Duration) -> Result<RunResult, MutatorError> {
            self.runs += 1;
            self.timeouts.push(timeout);
            spend(self.took);
            Ok(RunResult::Failed)
        }
        fn test_command(&self, _file: &str) -> Option<(&str, adlc_mutator::TestSelection)> {
            Some(("synthetic test", adlc_mutator::TestSelection::Selected))
        }
    }
    let (s, mut mutants, source, _) = setup("measured-time-left");
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    assert!(mutants.len() >= 3);
    let state = s.path.join("state");
    let mut runner = Measured {
        runs: 0,
        took: Duration::from_millis(1500),
        timeouts: Vec::new(),
    };
    // The first mutant takes 1.5 s. Then at most 0.5 s are left, so the next one waits.
    adlc_mutator::run(
        &s.path,
        &state,
        &mut mutants,
        adlc_base::clock::now() + Duration::from_millis(2000),
        Duration::from_secs(60),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.runs, 1);
    assert_eq!(mutants[0].outcome, "killed");
    assert!(
        mutants[1..]
            .iter()
            .all(|m| m.outcome == "pending" && m.ms == 0)
    );
    assert_eq!(std::fs::read(s.path.join("src/lib.rs")).unwrap(), source);
    // The first mutant of a call always starts, also with less time than the measured time.
    runner.took = Duration::ZERO;
    adlc_mutator::run(
        &s.path,
        &state,
        &mut mutants,
        adlc_base::clock::now() + Duration::from_millis(1000),
        Duration::from_secs(60),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.runs, 2);
    assert_eq!(mutants[1].outcome, "killed");
    assert!(runner.timeouts[1] <= Duration::from_millis(1000));
    // With time for each, every mutant runs.
    adlc_mutator::run(
        &s.path,
        &state,
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(60),
        Duration::from_secs(60),
        &mut runner,
    )
    .unwrap();
    assert!(mutants.iter().all(|m| m.outcome == "killed"));
}

#[test]
fn a_switched_mutant_is_decided_without_a_write_to_the_source() {
    use adlc_mutator::{DecidedBy, Mutant, Reach};
    // The first mutant is decided on the switched build. The second is not, so it runs the
    // classic way. The third is cut, so it stays pending and ends the call.
    struct Switched {
        file: PathBuf,
        state: PathBuf,
        source: Vec<u8>,
        modified: SystemTime,
        asked: usize,
        classic: Vec<Vec<u8>>,
    }
    impl Runner for Switched {
        fn run(&mut self, _: Duration) -> Result<RunResult, MutatorError> {
            self.classic.push(std::fs::read(&self.file).unwrap());
            Ok(RunResult::Failed)
        }
        fn switches(&self, _: &Mutant) -> bool {
            true
        }
        fn run_switched(
            &mut self,
            _: &Mutant,
            _: Duration,
        ) -> Result<Option<RunResult>, MutatorError> {
            // The source holds its own bytes and time, and no restore journal exists.
            assert_eq!(std::fs::read(&self.file).unwrap(), self.source);
            assert!(!self.state.join("restore.json").exists());
            if self.asked == 0 {
                assert_eq!(
                    std::fs::metadata(&self.file).unwrap().modified().unwrap(),
                    self.modified
                );
            }
            self.asked += 1;
            Ok(match self.asked {
                1 => Some(RunResult::Passed),
                2 => None,
                _ => Some(RunResult::Cut),
            })
        }
        fn take_path(&mut self) -> Option<(DecidedBy, Option<Reach>)> {
            Some(match self.asked {
                1 => (
                    DecidedBy::Switch,
                    Some(Reach {
                        units: 2,
                        tests: None,
                        complete: true,
                        command: Some("run two".into()),
                    }),
                ),
                _ => (DecidedBy::Classic, None),
            })
        }
    }
    let (scratch, mut mutants, source, fake) = setup("mutator-switched");
    let mut runner = Switched {
        modified: std::fs::metadata(&fake.file).unwrap().modified().unwrap(),
        file: fake.file,
        state: scratch.path.join("state"),
        source: source.clone(),
        asked: 0,
        classic: Vec::new(),
    };
    let second = mutants[1].apply(&source);
    adlc_mutator::run(
        &scratch.path,
        &scratch.path.join("state"),
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(60),
        Duration::from_secs(60),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.asked, 3);
    // Only the second mutant was written into the source.
    assert_eq!(runner.classic, [second]);
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(scratch.path.join("state/result.json")).unwrap())
            .unwrap();
    let saved = saved["mutants"].as_array().unwrap();
    assert_eq!(saved[0]["outcome"], "survived");
    assert_eq!(saved[0]["path"], "switch");
    assert_eq!(
        saved[0]["reach"],
        serde_json::json!({"units":2,"complete":true,"command":"run two"})
    );
    assert_eq!(saved[0]["syntaxCheck"]["status"], "not-run");
    assert_eq!(saved[1]["outcome"], "killed");
    assert_eq!(saved[1]["path"], "classic");
    assert!(saved[1].get("reach").is_none());
    assert_eq!(saved[2]["outcome"], "pending");
    assert!(saved[2].get("path").is_none());
    assert!(
        saved[3..]
            .iter()
            .all(|m| m["outcome"] == "pending" && m["timeoutMs"] == 0)
    );
}

#[test]
fn a_classic_mutant_gets_the_limit_that_before_classic_sets() {
    use adlc_mutator::Mutant;
    // The switched build decides nothing, so each mutant runs the classic way. Before the
    // first one is written, the runner learns its full limit.
    struct Gate {
        file: PathBuf,
        source: Vec<u8>,
        gates: usize,
        go: bool,
        learned: Option<Duration>,
        timeouts: Vec<Duration>,
    }
    impl Runner for Gate {
        fn run(&mut self, timeout: Duration) -> Result<RunResult, MutatorError> {
            self.timeouts.push(timeout);
            Ok(RunResult::TimedOut)
        }
        fn switches(&self, _: &Mutant) -> bool {
            true
        }
        fn run_switched(
            &mut self,
            _: &Mutant,
            _: Duration,
        ) -> Result<Option<RunResult>, MutatorError> {
            Ok(None)
        }
        fn limit(&self, default: Duration) -> Duration {
            self.learned.unwrap_or(default)
        }
        fn before_classic(&mut self, _: Instant) -> Result<bool, MutatorError> {
            // The source holds its original bytes when the gate runs.
            assert_eq!(std::fs::read(&self.file).unwrap(), self.source);
            self.gates += 1;
            if self.go {
                self.learned = Some(Duration::from_secs(90));
            }
            Ok(self.go)
        }
    }
    let (scratch, mut mutants, source, fake) = setup("mutator-before-classic");
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let state = scratch.path.join("state");
    let mut runner = Gate {
        file: fake.file.clone(),
        source: source.clone(),
        gates: 0,
        go: true,
        learned: None,
        timeouts: Vec::new(),
    };
    adlc_mutator::run(
        &scratch.path,
        &state,
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(600),
        Duration::from_secs(60),
        &mut runner,
    )
    .unwrap();
    // Every mutant ran with the learned limit, so a timeout is a full-limit timeout.
    assert_eq!(runner.gates, mutants.len());
    assert!(
        runner
            .timeouts
            .iter()
            .all(|t| *t == Duration::from_secs(90))
    );
    for mutant in &mutants {
        assert_eq!(mutant.outcome, "timeout");
        assert_eq!(mutant.timeout_ms, 90_000);
    }
    // A learned limit below the loop's limit is the full limit too: a timeout with it is
    // caught, not cut. The gate's time is no part of a mutant's time.
    struct Slow(Gate);
    impl Runner for Slow {
        fn run(&mut self, timeout: Duration) -> Result<RunResult, MutatorError> {
            self.0.run(timeout)
        }
        fn switches(&self, _: &Mutant) -> bool {
            true
        }
        fn run_switched(
            &mut self,
            mutant: &Mutant,
            timeout: Duration,
        ) -> Result<Option<RunResult>, MutatorError> {
            self.0.run_switched(mutant, timeout)
        }
        fn limit(&self, default: Duration) -> Duration {
            self.0.learned.unwrap_or(default)
        }
        fn before_classic(&mut self, deadline: Instant) -> Result<bool, MutatorError> {
            if self.0.gates == 0 {
                spend(Duration::from_millis(1500));
            }
            self.0.before_classic(deadline)?;
            self.0.learned = Some(Duration::from_secs(30));
            Ok(true)
        }
    }
    let (scratch, mut mutants, source, fake) = setup("mutator-before-classic-lower");
    let mut runner = Slow(Gate {
        file: fake.file.clone(),
        source: source.clone(),
        gates: 0,
        go: true,
        learned: None,
        timeouts: Vec::new(),
    });
    adlc_mutator::run(
        &scratch.path,
        &scratch.path.join("state"),
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(600),
        Duration::from_secs(60),
        &mut runner,
    )
    .unwrap();
    assert!(
        runner
            .0
            .timeouts
            .iter()
            .all(|t| *t == Duration::from_secs(30))
    );
    for mutant in &mutants {
        assert_eq!(mutant.outcome, "timeout");
        assert_eq!(mutant.timeout_ms, 30_000);
        assert!(mutant.ms < 1500, "{}", mutant.ms);
    }
    // A gate that says no writes no mutant and leaves every mutant pending.
    let (scratch, mut mutants, source, fake) = setup("mutator-before-classic-cut");
    let mut runner = Gate {
        file: fake.file.clone(),
        source: source.clone(),
        gates: 0,
        go: false,
        learned: None,
        timeouts: Vec::new(),
    };
    adlc_mutator::run(
        &scratch.path,
        &scratch.path.join("state"),
        &mut mutants,
        adlc_base::clock::now() + Duration::from_secs(600),
        Duration::from_secs(60),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.gates, 1);
    assert!(runner.timeouts.is_empty());
    assert!(mutants.iter().all(|m| m.outcome == "pending"));
    assert_eq!(std::fs::read(&fake.file).unwrap(), source);
}
