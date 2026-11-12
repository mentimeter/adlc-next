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
    delay: bool,
}
impl Runner for Fake {
    fn run(&mut self, _: Duration) -> Result<RunResult, MutatorError> {
        assert_eq!(std::fs::read(&self.file).unwrap(), self.expected[self.seen]);
        let modified = std::fs::metadata(&self.file).unwrap().modified().unwrap();
        assert!(modified > self.last);
        self.last = modified;
        self.seen += 1;
        assert!(!self.panic, "synthetic runner panic");
        if self.delay {
            std::thread::sleep(Duration::from_millis(30));
        }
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
        delay: false,
    };
    (scratch, mutants, source, runner)
}
#[test]
fn ordered_runs_restore_bytes_increase_timestamps_and_resume() {
    let (s, mut mutants, source, mut runner) = setup("run-loop");
    runner.delay = true;
    adlc_mutator::run(
        &s.path,
        &s.path.join("state"),
        &mut mutants,
        Instant::now() + Duration::from_millis(20),
        Duration::from_secs(1),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.seen, 1);
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    assert_eq!(mutants[0].outcome, "killed");
    assert!(mutants[1..].iter().all(|m| m.outcome == "pending"));
    runner.delay = false;
    runner.result = RunResult::TimedOut;
    adlc_mutator::run(
        &s.path,
        &s.path.join("state"),
        &mut mutants,
        Instant::now() + Duration::from_secs(20),
        Duration::from_secs(1),
        &mut runner,
    )
    .unwrap();
    assert_eq!(runner.seen, mutants.len());
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    assert!(mutants[1..].iter().all(|m| m.outcome == "timeout"));
    assert!(std::fs::metadata(&runner.file).unwrap().modified().unwrap() > runner.last);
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
            Instant::now() + Duration::from_secs(20),
            Duration::from_secs(1),
            &mut runner
        )))
        .is_err()
    );
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    let state = s.path.join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("restore.bin"), &source).unwrap();
    std::fs::write(state.join("restore.json"), r#"{"file":"src/lib.rs"}"#).unwrap();
    std::fs::write(&runner.file, "interrupted mutant").unwrap();
    adlc_mutator::recover(&s.path, &state).unwrap();
    assert_eq!(std::fs::read(&runner.file).unwrap(), source);
    assert!(!state.join("restore.json").exists());
}
