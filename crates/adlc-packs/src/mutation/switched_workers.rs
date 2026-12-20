//! Mutants of the switched build in parallel workers (contract, "Mutation: parallel
//! workers").
//!
//! The workers share the one switched build: its copy and its build folder. While they run,
//! the active file holds the value of workers, and each worker gives its own processes its
//! value in a variable. A process that does not find the value counts as a stray, and a run
//! with a stray decides nothing among the other workers. A worker decides only a `killed` or
//! `survived` outcome. Anything else leaves the mutant `pending`, and the sequential loop
//! decides it alone.
use super::*;
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError, RwLock};

pub(crate) struct Batch<'a> {
    pub top: &'a Path,
    pub state: &'a Path,
    /// The folder for the workers' test logs.
    pub logs: &'a Path,
    pub command: &'a str,
    pub related: &'a BTreeMap<String, String>,
    pub packs: &'a [Pack],
    pub deadline: Instant,
    pub timeout: Duration,
    /// The `mutation.workers` setting.
    pub workers: usize,
    /// The cores that the run may use.
    pub cores: usize,
}

struct Shared<'m> {
    mutants: &'m mut [Mutant],
    queue: VecDeque<usize>,
    decided: Vec<usize>,
    stop: bool,
    /// A process did not find its worker's value. Each later mutant runs alone.
    strays: bool,
    error: Option<MutatorError>,
}

fn lock<'a, 'm>(shared: &'a Mutex<Shared<'m>>) -> std::sync::MutexGuard<'a, Shared<'m>> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many workers run, and the cap on the test threads of each: the setting, at most one
/// worker per eligible mutant and per core, and the cores shared among the workers.
pub(crate) fn sizes(setting: usize, eligible: usize, cores: usize) -> (usize, usize) {
    let workers = setting.min(eligible).min(cores).max(1);
    (workers, (cores / workers).max(1))
}

/// Runs the pending mutants of the switched build whose form allows workers. Returns how many
/// it decided. Without two workers and two such mutants, it does nothing.
pub(crate) fn run(
    batch: &Batch<'_>,
    build: &switched::Build,
    mutants: &mut [Mutant],
) -> Result<usize, PackError> {
    let queue = (0..mutants.len())
        .filter(|&index| {
            let mutant = &mutants[index];
            mutant.outcome == "pending"
                && build.plans.contains_key(&mutant.id)
                && build.workers.contains_key(&mutant.id)
        })
        .collect::<VecDeque<_>>();
    let (workers, threads) = sizes(batch.workers, queue.len(), batch.cores);
    if workers < 2 {
        return Ok(0);
    }
    let layout = &build.layout;
    let folder = batch.state.join("switch-workers");
    let _ = fs::remove_dir_all(&folder);
    let _ = fs::remove_file(layout.stray());
    // A test that writes into the shared copy could change the verdict of another worker.
    let Ok(before) = parallel::snapshot(&layout.copy, &[]) else {
        return Ok(0);
    };
    layout.set_active(switched::WORKERS)?;
    let originals = mutants.to_vec();
    let shared = Mutex::new(Shared {
        mutants,
        queue,
        decided: Vec::new(),
        stop: false,
        strays: false,
        error: None,
    });
    // A worker holds this shared while it runs a mutant, and alone while it confirms one.
    let alone = RwLock::new(());
    let joined = std::thread::scope(|scope| {
        let handles = (0..workers)
            .map(|n| {
                let (shared, alone, folder) = (&shared, &alone, &folder);
                // A worker runs for the same call, so it keeps the call's slots.
                scope.spawn(crate::command::slots::carried(move || {
                    crate::trace::recording(|| {
                        worker(batch, build, n, threads, folder, shared, alone);
                    })
                }))
            })
            .collect::<Vec<_>>();
        // Joining each handle turns a worker's panic into an error here, so the scope
        // does not panic.
        handles
            .into_iter()
            .map(std::thread::ScopedJoinHandle::join)
            .collect::<Vec<_>>()
    });
    for (_, trace) in joined.into_iter().flatten() {
        crate::trace::absorb_commands(trace);
    }
    let _ = fs::remove_dir_all(&folder);
    let off = layout.set_active("");
    let shared = shared.into_inner().unwrap_or_else(PoisonError::into_inner);
    if let Some(error) = shared.error {
        return Err(engine_error(error));
    }
    off?;
    let mut decided = shared.decided;
    if parallel::snapshot(&layout.copy, &[]).map_or(true, |after| after != before) {
        for &index in &decided {
            shared.mutants[index] = originals[index].clone();
        }
        decided.clear();
        parallel::save(batch.state, shared.mutants).map_err(engine_error)?;
    }
    Ok(decided.len())
}

/// The longest finished time of a mutant that the switched build decided in this result.
fn longest(mutants: &[Mutant]) -> Option<Duration> {
    mutants
        .iter()
        .filter(|m| m.outcome != "pending" && !m.carried && m.timeout_ms > 0)
        .filter(|m| {
            matches!(
                m.path,
                Some(adlc_mutator::DecidedBy::Switch | adlc_mutator::DecidedBy::SwitchWhole)
            )
        })
        .map(|m| Duration::from_millis(u64::try_from(m.ms).unwrap_or(u64::MAX)))
        .max()
}

/// The next mutant for a worker, under the time rule of the sequential loop for switched
/// mutants.
fn next(batch: &Batch<'_>, shared: &Mutex<Shared<'_>>) -> Option<(usize, Mutant, bool)> {
    let mut shared = lock(shared);
    if shared.stop {
        return None;
    }
    let index = *shared.queue.front()?;
    let left = time_left(batch.deadline);
    if left.is_zero()
        || (!shared.decided.is_empty() && longest(shared.mutants).is_some_and(|ms| left < ms))
    {
        shared.stop = true;
        return None;
    }
    shared.queue.pop_front();
    Some((index, shared.mutants[index].clone(), shared.strays))
}

/// The size of the file of stray processes.
fn strays(build: &switched::Build) -> u64 {
    fs::metadata(build.layout.stray()).map_or(0, |meta| meta.len())
}

fn worker(
    batch: &Batch<'_>,
    build: &switched::Build,
    n: usize,
    threads: usize,
    folder: &Path,
    shared: &Mutex<Shared<'_>>,
    alone: &RwLock<()>,
) {
    let together = || alone.read().unwrap_or_else(PoisonError::into_inner);
    let by_itself = || alone.write().unwrap_or_else(PoisonError::into_inner);
    let state = folder.join(n.to_string());
    let mut own = build.clone();
    own.worker = Some(build.channel(None));
    let mut runner = CommandRunner {
        switched: Some(own),
        top: batch.top,
        command: batch.command,
        related: batch.related.clone(),
        packs: batch.packs,
        log: Some(batch.logs.join(format!("worker-{n}/test.log"))),
        setup_error: None,
        killing_file: None,
        syntax_check: None,
        rechecks: incremental::Rechecks {
            limit: batch.timeout,
            deadline: Some(batch.deadline),
            ..Default::default()
        },
        decided_by: None,
        killing_test: None,
        stopped_at: None,
        classic: Classic::default(),
        passed_tests: BTreeMap::new(),
    };
    let one = One {
        batch,
        build,
        state: &state,
        threads,
    };
    while let Some((index, pending, strays_seen)) = next(batch, shared) {
        let alone_run = |runner: &mut CommandRunner<'_>| {
            let _alone = by_itself();
            one.run(runner, pending.clone(), true)
        };
        let ran = if strays_seen {
            alone_run(&mut runner)
        } else {
            let first = {
                let _shared = together();
                let before = strays(build);
                one.run(&mut runner, pending.clone(), false)
                    .map(|mutant| (mutant, strays(build) == before))
            };
            match first {
                None => None,
                // A process of this run, or of another worker's run, found no worker's value.
                // Then only a run alone decides.
                Some((_, false)) => {
                    lock(shared).strays = true;
                    alone_run(&mut runner)
                }
                // The load of the other workers can fail a test, so a kill counts only when
                // the same run gives it again alone.
                Some((first, true)) if first.outcome == "killed" => {
                    alone_run(&mut runner).map(|again| {
                        if again.outcome == "killed" {
                            again
                        } else {
                            pending.clone()
                        }
                    })
                }
                Some((first, true)) => Some(first),
            }
        };
        let Some(mutant) = ran else {
            return;
        };
        if ["killed", "survived"].contains(&mutant.outcome.as_str()) {
            let mut shared = lock(shared);
            shared.mutants[index] = mutant;
            shared.decided.push(index);
            if let Err(error) = parallel::save(batch.state, shared.mutants) {
                shared.error = Some(error);
                shared.stop = true;
                return;
            }
        }
    }
}

/// What a worker needs to run one mutant.
struct One<'b> {
    batch: &'b Batch<'b>,
    build: &'b switched::Build,
    state: &'b Path,
    threads: usize,
}

impl One<'_> {
    /// One mutant on the switched build, among the other workers or alone. `None` when the
    /// run stopped with an error; such a worker runs no more mutants.
    fn run(&self, runner: &mut CommandRunner<'_>, mutant: Mutant, alone: bool) -> Option<Mutant> {
        let cap = self.build.workers.get(&mutant.id).cloned().flatten();
        let worker = runner
            .switched
            .as_mut()
            .and_then(|build| build.worker.as_mut())
            .expect("worker channel");
        worker.alone = alone;
        worker.threads = cap.map(|name| (name, self.threads.to_string()));
        let mut one = [mutant];
        let ran = adlc_mutator::run(
            self.batch.top,
            self.state,
            &mut one,
            self.batch.deadline,
            self.batch.timeout,
            &mut SwitchOnly(runner),
        );
        // The other workers read their own value again.
        let reset = !alone || self.build.layout.set_active(switched::WORKERS).is_ok();
        let [mutant] = one;
        (ran.is_ok() && reset).then_some(mutant)
    }
}

/// The runner of a worker: it decides a mutant only on the switched build. A mutant that the
/// classic path would decide stays `pending`, so a worker never writes into the source.
struct SwitchOnly<'r, 'a>(&'r mut CommandRunner<'a>);

impl Runner for SwitchOnly<'_, '_> {
    fn run(&mut self, _: Duration) -> Result<RunResult, MutatorError> {
        Err(MutatorError::new(
            "A worker of the switched build cannot run the classic path.",
        ))
    }
    fn test_command(&self, file: &str) -> Option<(&str, TestSelection)> {
        self.0.test_command(file)
    }
    fn run_mutant(&mut self, _: &Mutant, timeout: Duration) -> Result<RunResult, MutatorError> {
        self.run(timeout)
    }
    fn take_killing_file(&mut self) -> Option<adlc_mutator::TestFile> {
        self.0.take_killing_file()
    }
    fn take_command(&mut self) -> Option<(String, TestSelection)> {
        self.0.take_command()
    }
    fn take_stopped_at(&mut self) -> Option<String> {
        self.0.take_stopped_at()
    }
    fn first(&self, _: &Mutant) -> bool {
        true
    }
    fn switches(&self, _: &Mutant) -> bool {
        true
    }
    fn run_switched(
        &mut self,
        mutant: &Mutant,
        timeout: Duration,
    ) -> Result<Option<RunResult>, MutatorError> {
        // `None` means the classic path. A cut keeps the mutant pending.
        Ok(Some(
            self.0
                .switched_run(mutant, timeout)?
                .unwrap_or(RunResult::Cut),
        ))
    }
    fn take_path(&mut self) -> Option<(adlc_mutator::DecidedBy, Option<adlc_mutator::Reach>)> {
        self.0.take_path()
    }
    fn time_left(&mut self, deadline: Instant) -> Duration {
        time_left(deadline)
    }
}
