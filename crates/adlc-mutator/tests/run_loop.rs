mod support;
use adlc_conformance::fixture::Scratch;
use adlc_mutator::{MutatorError, RunResult, Runner};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};
struct Fake {
    file: PathBuf,
    expected: Vec<Vec<u8>>,
    seen: usize,
    last: SystemTime,
    result: RunResult,
    panic: bool,
    timeouts: Vec<Duration>,
}
impl Runner for Fake {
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
            format!("{:x}", Sha256::digest(&self.expected[self.seen]))
        );
        let modified = std::fs::metadata(&self.file).unwrap().modified().unwrap();
        assert!(modified > self.last);
        self.last = modified;
        self.seen += 1;
        assert!(!self.panic, "synthetic runner panic");
        Ok(self.result)
    }
}
fn setup(label: &str) -> (Scratch, Vec<adlc_mutator::Mutant>, Vec<u8>, Fake) {
    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), label).unwrap();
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
    };
    (scratch, mutants, source, runner)
}
#[test]
fn ordered_runs_restore_bytes_increase_timestamps_and_resume() {
    let (s, mut mutants, source, mut runner) = setup("run-loop");
    adlc_mutator::run(
        &s.path,
        &s.path.join("state"),
        &mut mutants,
        Instant::now(),
        Duration::from_secs(1),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.seen, 1);
    assert_eq!(
        runner.timeouts,
        [Duration::from_secs(1)],
        "the first pending mutant gets its full timeout even after the deadline"
    );
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    assert_eq!(mutants[0].outcome, "killed");
    assert!(mutants[1..].iter().all(|m| m.outcome == "pending"));
    runner.result = RunResult::TimedOut;
    runner.last = std::fs::metadata(&runner.file).unwrap().modified().unwrap();
    let resumed_at = SystemTime::now();
    adlc_mutator::run(
        &s.path,
        &s.path.join("state"),
        &mut mutants,
        Instant::now() + Duration::from_secs(3600),
        Duration::from_secs(1),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.seen, mutants.len());
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    assert!(mutants[1..].iter().all(|m| m.outcome == "timeout"));
    assert!(std::fs::metadata(&runner.file).unwrap().modified().unwrap() <= SystemTime::now());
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
            Instant::now(),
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
    std::fs::write(state.join("restore.json"), serde_json::json!({"file":"src/lib.rs","originalSha256":format!("{:x}", Sha256::digest(&source)),"mutantSha256":format!("{:x}", Sha256::digest(b"interrupted mutant"))}).to_string()).unwrap();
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
        Instant::now() + Duration::from_secs(3600),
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
        Instant::now() + Duration::from_secs(10800),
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
fn first_hanging_mutant_times_out_and_each_fresh_call_makes_progress() {
    struct Hanging {
        calls: usize,
    }
    impl Runner for Hanging {
        fn run(&mut self, timeout: Duration) -> Result<RunResult, MutatorError> {
            self.calls += 1;
            assert_eq!(timeout, Duration::from_secs(5));
            Ok(RunResult::TimedOut)
        }
    }
    let (s, mut mutants, source, mut passing) = setup("first-hanging-mutant");
    mutants.truncate(3);
    let state = s.path.join("state");
    adlc_mutator::save(&state, &serde_json::json!({"mutants":mutants})).unwrap();
    let mut hanging = Hanging { calls: 0 };
    for completed in 1..=2 {
        adlc_mutator::run(
            &s.path,
            &state,
            &mut mutants,
            Instant::now(),
            Duration::from_secs(5),
            &mut hanging,
        )
        .unwrap();
        assert_eq!(hanging.calls, completed);
        assert!(
            mutants[..completed].iter().all(|m| m.outcome == "timeout"),
            "the first attempted mutant must finish even when this call's budget is shorter than its timeout"
        );
        assert!(mutants[completed..].iter().all(|m| m.outcome == "pending"));
        let result: serde_json::Value =
            serde_json::from_slice(&std::fs::read(state.join("result.json")).unwrap()).unwrap();
        assert_eq!(result["mutants"][completed - 1]["outcome"], "timeout");
        assert_eq!(result["mutants"][completed - 1]["timeoutMs"], 5000);
        assert_eq!(std::fs::read(&passing.file).unwrap(), source);
        assert!(!state.join("restore.json").exists());
    }
    passing.result = RunResult::Passed;
    passing.seen = 2;
    adlc_mutator::run(
        &s.path,
        &state,
        &mut mutants,
        Instant::now(),
        Duration::from_secs(5),
        &mut passing,
    )
    .unwrap();
    assert_eq!(
        passing.seen, 3,
        "resume without rerunning completed timeouts"
    );
    assert_eq!(mutants[2].outcome, "survived");
    assert_eq!(std::fs::read(&passing.file).unwrap(), source);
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
        Instant::now(),
        Duration::from_secs(1),
        &mut runner,
    )
    .unwrap();
    assert_eq!(mutants[0].outcome, "unviable");
}

#[test]
fn recover_preserves_edits_and_clears_an_already_restored_journal() {
    use sha2::{Digest, Sha256};
    let (s, _, source, runner) = setup("recover-edits");
    let state = s.path.join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("restore.bin"), &source).unwrap();
    std::fs::write(state.join("restore.json"), serde_json::json!({"file":"src/lib.rs","originalSha256":format!("{:x}", Sha256::digest(&source)),"mutantSha256":format!("{:x}", Sha256::digest(b"mutant"))}).to_string()).unwrap();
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
fn expired_budget_does_not_falsely_time_out_a_first_mutant_that_can_survive() {
    let (s, mut mutants, source, mut runner) = setup("expired-budget-survivor");
    mutants.truncate(2);
    runner.result = RunResult::Passed;
    adlc_mutator::run(
        &s.path,
        &s.path.join("state"),
        &mut mutants,
        Instant::now(),
        Duration::from_secs(5),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.seen, 1);
    assert_eq!(runner.timeouts, [Duration::from_secs(5)]);
    assert_eq!(mutants[0].outcome, "survived");
    assert_eq!(mutants[1].outcome, "pending");
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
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
            "originalSha256":format!("{:x}", Sha256::digest(&source)),
            "mutantSha256":format!("{:x}", Sha256::digest(b"mutant"))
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
        Instant::now(),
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
            Instant::now() + Duration::from_secs(3600),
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
                "originalSha256":format!("{:x}", Sha256::digest(&source)),
                "mutantSha256":format!("{:x}", Sha256::digest(b"mutant"))
            })
            .to_string(),
        )
        .unwrap();
        if resume {
            adlc_mutator::run(
                &s.path,
                &state,
                &mut [],
                Instant::now(),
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
            "originalSha256":format!("{:x}", Sha256::digest(&source)),
            "mutantSha256":format!("{:x}", Sha256::digest(b"mutant"))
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
        Instant::now(),
        Duration::from_secs(1),
        &mut inspector,
    )
    .unwrap();
    assert!(inspector.seen);
    assert_eq!(std::fs::read(&inspector.source).unwrap(), source);
    assert!(!inspector.state.join("restore.json").exists());
}
