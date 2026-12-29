//! Heavy-check slots: a limit on the heavy commands that the runs of one repository run at
//! the same time (contract §7.2, "Heavy checks: slots").
//!
//! The slots are lock files in `<git common dir>/adlc-next/slots/`. A heavy command takes one
//! with a non-blocking exclusive lock before it starts and keeps it until it ends. When every
//! slot is held, it waits. The system releases the lock of a process that ends, so a killed
//! run leaves no held slot.
use super::Kind;
use std::{
    cell::Cell,
    fs::{File, TryLockError},
    path::{Path, PathBuf},
    time::Duration,
};

/// The number of slots, or `off`. Unset, empty or `auto` gives [`auto`].
pub const LIMIT_ENV: &str = "ADLC_NEXT_HEAVY_SLOTS";
/// Each command that runs in a slot carries this variable. A core that starts under it takes
/// no slot, so a nested core never waits for the slot of the command that started it.
pub const HELD_ENV: &str = "ADLC_NEXT_HEAVY_SLOT_HELD";
/// The folder of the slot files, in `adlc-next/` of the git common dir.
pub const DIR: &str = "slots";
/// The most slots that [`LIMIT_ENV`] may set.
pub const MOST: usize = 256;
/// How long a waiting command sleeps before it tries the slots again.
const POLL: Duration = Duration::from_millis(200);

/// The slots of one repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slots {
    /// The folder of the slot files.
    pub dir: PathBuf,
    /// How many commands may hold a slot at the same time.
    pub total: usize,
}

impl Slots {
    /// The slots for the checks of a run in the repository whose git common dir is
    /// `common_dir`, or `None` when the limit is off: in eval mode, in CI, under
    /// [`HELD_ENV`], or by [`LIMIT_ENV`].
    /// `load_per_cpu` is the load of the machine for each CPU when the check starts, as
    /// ADLC records it in its host samples.
    pub fn for_run(common_dir: &Path, eval: bool, load_per_cpu: Option<f64>) -> Option<Self> {
        let ci =
            std::env::var("CI").is_ok_and(|value| !matches!(value.as_str(), "" | "false" | "0"));
        let nested = std::env::var_os(HELD_ENV).is_some_and(|value| !value.is_empty());
        let value = std::env::var(LIMIT_ENV).ok();
        let total = limit(
            value.as_deref(),
            crate::config::cores(),
            eval || ci || nested,
            load_per_cpu,
        )?;
        Some(Self {
            dir: common_dir.join("adlc-next").join(DIR),
            total,
        })
    }
}

/// The default number of slots for `cores` cores: half of them, at least one. It is the same
/// as the automatic number of mutation workers, so one run keeps its own speed and two runs
/// together use no more.
pub fn auto(cores: usize) -> usize {
    (cores / 2).max(1)
}

/// The load for each CPU at which the automatic number of slots is halved. The machine then
/// already runs more than one process for each CPU, such as the checks of other runs or
/// other programs, so fewer heavy commands of this repository start at once.
pub const BUSY_LOAD_PER_CPU: f64 = 1.0;

/// The number of slots that `value` of [`LIMIT_ENV`] sets for `cores` cores, or `None` when
/// the limit is off. `off_mode` is eval mode, CI or a nested core. A value that is not `off`,
/// `0` or a whole number from 1 to [`MOST`] counts as `auto`. The automatic number is halved,
/// to at least 1, when `load_per_cpu` is at least [`BUSY_LOAD_PER_CPU`].
pub fn limit(
    value: Option<&str>,
    cores: usize,
    off_mode: bool,
    load_per_cpu: Option<f64>,
) -> Option<usize> {
    if off_mode {
        return None;
    }
    match value.map(str::trim).unwrap_or("") {
        "off" | "0" => None,
        text => Some(
            text.parse::<usize>()
                .ok()
                .filter(|total| (1..=MOST).contains(total))
                .unwrap_or_else(|| {
                    let total = auto(cores);
                    if load_per_cpu.is_some_and(|load| load >= BUSY_LOAD_PER_CPU) {
                        (total / 2).max(1)
                    } else {
                        total
                    }
                }),
        ),
    }
}

thread_local! {
    /// The slots of the `done` call that this thread works for. Each call keeps its own, so
    /// two calls for two repositories in one process never share them.
    static ACTIVE: std::cell::RefCell<Option<Slots>> = const { std::cell::RefCell::new(None) };
    /// Whether this thread holds a slot now.
    static HOLDING: Cell<bool> = const { Cell::new(false) };
    /// The wait for the slot that this thread holds, until the first command in it claims it.
    static WAITED: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    /// All the time that this thread waited for slots. A caller that times several commands
    /// subtracts the growth of this sum.
    static WAITED_TOTAL: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// Runs `f` with `slots` for the heavy commands that this thread starts. `None` turns the
/// limit off. A thread that the call starts gets the same slots through [`carried`].
pub fn using<T>(slots: Option<Slots>, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Slots>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let earlier = self.0.take();
            ACTIVE.with(|active| *active.borrow_mut() = earlier);
        }
    }
    let _restore = Restore(ACTIVE.with(|active| active.replace(slots)));
    f()
}

/// The slots of this thread's call.
pub(crate) fn current() -> Option<Slots> {
    ACTIVE.with(|active| active.borrow().clone())
}

/// `f` with the slots of this thread's call, for a thread that the call starts.
pub(crate) fn carried<T>(f: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let slots = current();
    adlc_base::clock::carried(move || using(slots, f))
}

/// Whether a command of `kind` is heavy: the test, check, static, baseline and mutant
/// commands. Format, syntax and other commands are light.
pub(crate) fn heavy(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Test | Kind::Check | Kind::Static | Kind::Baseline | Kind::Mutant
    )
}

/// Whether this thread holds a slot now. Its commands then carry [`HELD_ENV`].
pub(crate) fn holding() -> bool {
    HOLDING.with(Cell::get)
}

/// All the time that this thread waited for slots so far.
pub(crate) fn waited_total() -> Duration {
    WAITED_TOTAL.with(Cell::get)
}

/// Counts `step` of waiting for a loaded machine as machine wait of this thread: it is no part of
/// the time of the command that follows.
pub(crate) fn note_wait(step: Duration) {
    WAITED.with(|waited| waited.set(waited.get().saturating_add(step)));
    WAITED_TOTAL.with(|total| total.set(total.get().saturating_add(step)));
}

/// The time since `start` without the slot waits of this thread since then. `waited` is
/// [`waited_total`] at `start`.
pub(crate) fn ran_since(start: std::time::Instant, waited: Duration) -> Duration {
    adlc_base::clock::since(start).saturating_sub(waited_total().saturating_sub(waited))
}

/// How long this thread waited for the slot that it holds, the first time a command asks.
/// Later commands in the same slot, such as the next parts of a chain, get zero.
pub(crate) fn claim_wait() -> Duration {
    WAITED.with(|waited| waited.replace(Duration::ZERO))
}

/// A held slot. Dropping it frees the slot.
pub(crate) struct Held {
    _file: Option<File>,
}

impl Drop for Held {
    fn drop(&mut self) {
        HOLDING.with(|holding| holding.set(false));
        WAITED.with(|waited| waited.set(Duration::ZERO));
    }
}

/// Takes a slot for a command of `kind`, and waits while every slot is held. `waiting` runs
/// once, with the number of slots, when the command starts to wait. `None` when the command
/// is light, when the limit is off, or when this thread already holds a slot.
pub(crate) fn take(kind: Kind, waiting: impl FnOnce(usize)) -> Option<Held> {
    if !heavy(kind) || holding() {
        return None;
    }
    let slots = current()?;
    Some(take_from(&slots, waiting))
}

/// Takes one of `slots`, and waits while every one is held. The limit is best effort: when
/// the folder or a slot file cannot be used, the command runs without a slot.
pub(crate) fn take_from(slots: &Slots, waiting: impl FnOnce(usize)) -> Held {
    let started = adlc_base::clock::now();
    let mut waiting = Some(waiting);
    let held = |file| {
        HOLDING.with(|holding| holding.set(true));
        WAITED.with(|waited| {
            waited.set(
                waited
                    .get()
                    .saturating_add(adlc_base::clock::since(started)),
            );
        });
        WAITED_TOTAL
            .with(|total| total.set(total.get().saturating_add(adlc_base::clock::since(started))));
        Held { _file: file }
    };
    if std::fs::create_dir_all(&slots.dir).is_err() {
        return held(None);
    }
    loop {
        for index in 0..slots.total {
            let Ok(file) = File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(slots.dir.join(format!("slot-{index}")))
            else {
                return held(None);
            };
            match file.try_lock() {
                Ok(()) => return held(Some(file)),
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(_)) => return held(None),
            }
        }
        if let Some(waiting) = waiting.take() {
            waiting(slots.total);
        }
        adlc_base::clock::wait_until(adlc_base::clock::now() + POLL);
    }
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn the_limit_follows_the_setting_and_the_mode() {
        // (setting, cores, eval or CI or nested, slots). The load for each CPU is low.
        let rows: &[(Option<&str>, usize, bool, Option<usize>)] = &[
            (None, 14, false, Some(7)),
            (Some(""), 1, false, Some(1)),
            (Some("auto"), 8, false, Some(4)),
            (Some("3"), 14, false, Some(3)),
            (Some(" 2 "), 14, false, Some(2)),
            (Some("256"), 14, false, Some(256)),
            (Some("257"), 14, false, Some(7)),
            (Some("lots"), 4, false, Some(2)),
            (Some("off"), 14, false, None),
            (Some("0"), 14, false, None),
            (None, 14, true, None),
            (Some("3"), 14, true, None),
        ];
        for (value, cores, off_mode, expected) in rows {
            assert_eq!(
                limit(*value, *cores, *off_mode, Some(0.2)),
                *expected,
                "{value:?} {cores} {off_mode}"
            );
        }
        // (setting, cores, load for each CPU, slots): a busy machine halves only the
        // automatic number. An unknown load changes nothing.
        type Busy<'a> = (Option<&'a str>, usize, Option<f64>, Option<usize>);
        let busy: &[Busy] = &[
            (None, 14, Some(1.0), Some(3)),
            (None, 14, Some(1.9), Some(3)),
            (None, 14, Some(0.99), Some(7)),
            (None, 14, None, Some(7)),
            (None, 2, Some(3.0), Some(1)),
            (Some("4"), 14, Some(3.0), Some(4)),
            (Some("off"), 14, Some(3.0), None),
        ];
        for (value, cores, load, expected) in busy {
            assert_eq!(
                limit(*value, *cores, false, *load),
                *expected,
                "{value:?} {cores} {load:?}"
            );
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::command::{self, Limits};
    use serde_json::Value;
    use std::os::unix::fs::PermissionsExt;

    const HOLDER_ENV: &str = "ADLC_TEST_SLOT_HOLDER";
    const HOLDER_TOTAL_ENV: &str = "ADLC_TEST_SLOT_HOLDER_TOTAL";

    /// Not a case: the other process of a row with a holder. It holds every slot of the
    /// folder in [`HOLDER_ENV`] until it is killed.
    #[test]
    fn slot_holder_process() {
        let Some(dir) = std::env::var_os(HOLDER_ENV) else {
            return;
        };
        let total = std::env::var(HOLDER_TOTAL_ENV).unwrap().parse().unwrap();
        let slots = Slots {
            dir: PathBuf::from(dir),
            total,
        };
        let held: Vec<Held> = (0..total)
            .map(|_| take_from(&slots, |_| panic!("the holder never waits")))
            .collect();
        std::fs::write(slots.dir.join("held"), "").unwrap();
        std::thread::sleep(Duration::from_secs(120));
        drop(held);
    }

    struct Kill(std::process::Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The fake check: it notes how many fake checks run with it, and whether it runs in a
    /// slot, then waits for the test to write `release`.
    const CHECK: &str = "#!/bin/sh\ntouch \"running/$$\"\nls running | wc -l | tr -d ' ' > \"seen/$$\"\necho \"${ADLC_NEXT_HEAVY_SLOT_HELD:-none}\" > \"held/$$\"\nuntil [ -e release ]; do sleep 0.01; done\nrm \"running/$$\"\n";

    fn waiting_record(run: &Path) -> Option<Value> {
        let bytes = std::fs::read(run.join(command::running::FILE)).ok()?;
        let record: Value = serde_json::from_slice(&bytes).ok()?;
        let waiting = record["running"]["waiting"].clone();
        (!waiting.is_null()).then_some(waiting)
    }

    #[test]
    fn heavy_checks_take_turns_for_slots() {
        struct Row {
            name: &'static str,
            /// The slots, or `None` when the limit is off.
            total: Option<usize>,
            /// The fake checks that start at the same time.
            checks: usize,
            kind: Kind,
            /// Each check is a chain of two fake checks.
            chain: bool,
            /// Another process holds every slot until the test kills it.
            holder: bool,
        }
        let rows = [
            Row {
                name: "two slots, four checks",
                total: Some(2),
                checks: 4,
                kind: Kind::Test,
                chain: false,
                holder: false,
            },
            Row {
                name: "one slot, three mutant runs",
                total: Some(1),
                checks: 3,
                kind: Kind::Mutant,
                chain: false,
                holder: false,
            },
            Row {
                name: "a chain keeps one slot for its commands",
                total: Some(1),
                checks: 2,
                kind: Kind::Baseline,
                chain: true,
                holder: false,
            },
            Row {
                name: "the limit is off",
                total: None,
                checks: 4,
                kind: Kind::Test,
                chain: false,
                holder: false,
            },
            Row {
                name: "a light command takes no slot",
                total: Some(1),
                checks: 3,
                kind: Kind::Syntax,
                chain: false,
                holder: false,
            },
            Row {
                name: "another process holds the slot until it dies",
                total: Some(1),
                checks: 1,
                kind: Kind::Static,
                chain: false,
                holder: true,
            },
        ];
        for row in rows {
            let name = row.name;
            let top = adlc_conformance::fixture::Scratch::temp("heavy-slots");
            for folder in ["running", "seen", "held"] {
                std::fs::create_dir(top.join(folder)).unwrap();
            }
            let script = top.join("check");
            std::fs::write(&script, CHECK).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let slots = row.total.map(|total| Slots {
                dir: top.join("slots"),
                total,
            });
            let limited = slots.is_some() && heavy(row.kind);
            let _holder = row.holder.then(|| {
                let dir = top.join("slots");
                std::fs::create_dir_all(&dir).unwrap();
                let child = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "command::slots::tests::slot_holder_process"])
                    .env(HOLDER_ENV, &dir)
                    .env(HOLDER_TOTAL_ENV, row.total.unwrap().to_string())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap();
                let holder = Kill(child);
                let since = adlc_base::clock::now();
                while !dir.join("held").exists() {
                    assert!(
                        adlc_base::clock::since(since) < Duration::from_secs(60),
                        "{name}"
                    );
                    std::thread::sleep(Duration::from_millis(20));
                }
                holder
            });
            let text = if row.chain {
                command::chain(&["./check".to_owned(), "./check".to_owned()])
            } else {
                "./check".to_owned()
            };
            let limits = Limits {
                kind: row.kind,
                id: "test".into(),
                timeout: Duration::from_secs(60),
                ..Limits::default()
            };
            let barrier = std::sync::Barrier::new(row.checks);
            let results = using(slots, || {
                std::thread::scope(|scope| {
                    let handles: Vec<_> = (0..row.checks)
                        .map(|index| {
                            let run = top.join(format!("run-{index}"));
                            std::fs::create_dir(&run).unwrap();
                            let (top, text, limits, barrier) = (&top, &text, &limits, &barrier);
                            // Each check works for the same call, so it keeps its slots.
                            scope.spawn(carried(move || {
                                command::recording_groups_in(&run, || {
                                    barrier.wait();
                                    let since = adlc_base::clock::now();
                                    let before = waited_total();
                                    let ran = command::run_test(top, text, limits).unwrap();
                                    let wall = adlc_base::clock::since(since);
                                    let record: Value = serde_json::from_slice(
                                        &std::fs::read(run.join(command::running::FILE)).unwrap(),
                                    )
                                    .unwrap();
                                    (
                                        ran,
                                        wall,
                                        record["finished"].clone(),
                                        waited_total() - before,
                                    )
                                })
                            }))
                        })
                        .collect();
                    // The checks hold their slots until every check that gets a slot runs and
                    // every other one waits. Only then may a check end.
                    let (running, waiting) = match (limited, row.total) {
                        (true, Some(_)) if row.holder => (0, row.checks),
                        (true, Some(total)) => {
                            (total.min(row.checks), row.checks.saturating_sub(total))
                        }
                        _ => (row.checks, 0),
                    };
                    let since = adlc_base::clock::now();
                    loop {
                        let now_running = top.join("running").read_dir().unwrap().count();
                        let now_waiting = (0..row.checks)
                            .filter(|index| {
                                waiting_record(&top.join(format!("run-{index}"))).is_some()
                            })
                            .count();
                        if now_running == running && now_waiting == waiting {
                            break;
                        }
                        assert!(
                            adlc_base::clock::since(since) < Duration::from_secs(60),
                            "{name}: {now_running} running, {now_waiting} waiting"
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    std::fs::write(top.join("release"), "").unwrap();
                    if let Some(holder) = &_holder {
                        // The waiting check shows in the record that `status` reads.
                        let run = top.join("run-0");
                        let since = adlc_base::clock::now();
                        let waiting = loop {
                            if let Some(waiting) = waiting_record(&run) {
                                break waiting;
                            }
                            assert!(
                                adlc_base::clock::since(since) < Duration::from_secs(60),
                                "{name}"
                            );
                            std::thread::sleep(Duration::from_millis(20));
                        };
                        assert_eq!(waiting["slots"], row.total.unwrap(), "{name}");
                        assert!(waiting["since"].as_u64().is_some(), "{name}");
                        std::thread::sleep(Duration::from_millis(250));
                        assert!(
                            top.join("seen").read_dir().unwrap().next().is_none(),
                            "{name}"
                        );
                        // The killed holder frees its slot.
                        let _ = std::process::Command::new("kill")
                            .args(["-s", "KILL", &holder.0.id().to_string()])
                            .status();
                    }
                    handles
                        .into_iter()
                        .map(|handle| handle.join().unwrap())
                        .collect::<Vec<_>>()
                })
            });
            let (mut waits, mut longest) = (0, 0);
            for (ran, wall, finished, counted) in &results {
                assert!(ran.passed(), "{name}: {}", ran.tail);
                let waited: u64 = finished
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|entry| entry["waitedMs"].as_u64())
                    .sum();
                if waited > 0 {
                    waits += 1;
                }
                // The thread's sum of waits holds this wait, so a caller can leave it out.
                assert!(
                    counted.as_millis() + 5 >= u128::from(waited),
                    "{name}: {counted:?} < {waited} ms"
                );
                longest = longest.max(waited);
                // The time of the check leaves out its wait.
                assert!(
                    ran.took + Duration::from_millis(waited) <= *wall,
                    "{name}: {:?} + {waited} ms > {wall:?}",
                    ran.took
                );
            }
            let expected_waits = match (limited, row.total) {
                (false, _) | (_, None) => 0,
                (true, Some(_)) if row.holder => row.checks,
                (true, Some(total)) => row.checks.saturating_sub(total),
            };
            if limited {
                assert!(waits >= expected_waits, "{name}: {waits} waits");
                // A real wait, so the time check above means something.
                assert!(longest >= 100, "{name}: {longest} ms");
            } else {
                assert_eq!(waits, 0, "{name}");
            }
            let read = |folder: &str| -> Vec<String> {
                top.join(folder)
                    .read_dir()
                    .unwrap()
                    .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
                    .map(|text| text.trim().to_owned())
                    .collect()
            };
            let seen = read("seen");
            assert_eq!(
                seen.len(),
                row.checks * if row.chain { 2 } else { 1 },
                "{name}"
            );
            let most = seen
                .iter()
                .map(|count| count.parse::<usize>().unwrap())
                .max();
            if let (true, Some(total)) = (limited, row.total) {
                assert!(most.unwrap() <= total, "{name}: {seen:?}");
            }
            // A command in a slot tells the programs it starts, so a nested core takes none.
            // A command outside a slot passes on the marker that the test process inherited.
            let inherited = std::env::var(HELD_ENV)
                .ok()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "none".to_owned());
            let marked = if limited { "1".to_owned() } else { inherited };
            assert!(read("held").iter().all(|held| held == &marked), "{name}");
        }
    }

    /// Starts the holder process that holds every one of `slots` until it is dropped.
    fn hold(slots: &Slots) -> Kill {
        std::fs::create_dir_all(&slots.dir).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "command::slots::tests::slot_holder_process"])
            .env(HOLDER_ENV, &slots.dir)
            .env(HOLDER_TOTAL_ENV, slots.total.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let holder = Kill(child);
        let since = adlc_base::clock::now();
        while !slots.dir.join("held").exists() {
            assert!(adlc_base::clock::since(since) < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(20));
        }
        holder
    }

    /// Two rows. Two `done` calls for two repositories run as threads of one process, with
    /// other slot settings: each keeps its own. And a command that waited for a slot, but
    /// cannot start, leaves no waiting entry for `status`.
    #[test]
    fn slot_settings_stay_with_their_call_and_a_failed_start_leaves_no_wait() {
        let limits = Limits {
            kind: Kind::Test,
            id: "test".into(),
            timeout: Duration::from_secs(60),
            ..Limits::default()
        };
        // Row 1: repository `a` has one slot, which another process holds, and repository
        // `b` has the limit off. Both calls run at the same time.
        let top = adlc_conformance::fixture::Scratch::temp("heavy-slots-calls");
        let a = Slots {
            dir: top.join("a-slots"),
            total: 1,
        };
        let holder = hold(&a);
        std::fs::write(top.join("check"), "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(top.join("check"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let barrier = std::sync::Barrier::new(2);
        let (b_ran, a_slots) = std::thread::scope(|scope| {
            let a_call = scope.spawn(|| {
                using(Some(a.clone()), || {
                    barrier.wait();
                    // A thread that the call starts keeps the call's slots.
                    std::thread::scope(|inner| inner.spawn(carried(current)).join().unwrap())
                })
            });
            let b_call = scope.spawn(|| {
                using(None, || {
                    barrier.wait();
                    // Without settings of its own, `b` would wait for `a`'s held slot.
                    assert_eq!(current(), None, "repository b keeps the limit off");
                    // The holder of `a`'s slot does not make `b` wait: `b` has no limit.
                    let since = adlc_base::clock::now();
                    let ran = command::run_test(&top, "./check", &limits).unwrap();
                    assert!(ran.passed());
                    (
                        adlc_base::clock::since(since) < Duration::from_secs(30),
                        current(),
                    )
                })
            });
            (b_call.join().unwrap(), a_call.join().unwrap())
        });
        assert_eq!(b_ran, (true, None), "repository b keeps the limit off");
        assert_eq!(a_slots, Some(a.clone()), "repository a keeps its slots");
        assert_eq!(current(), None, "the test thread has no slots");
        // Row 2: a command that waits for `a`'s slot, which then cannot start, leaves no
        // waiting entry in the record that `status` reads.
        let run = top.join("run");
        std::fs::create_dir(&run).unwrap();
        std::fs::write(top.join("broken"), "#!/nonexistent/interpreter\n").unwrap();
        std::fs::set_permissions(top.join("broken"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let started = std::thread::scope(|scope| {
            let call = scope.spawn(|| {
                using(Some(a.clone()), || {
                    command::recording_groups_in(&run, || {
                        let ran = command::run_test(&top, "./broken", &limits).map(|_| ());
                        // The check goes on after the failed start, and `status` reads the
                        // record now.
                        (ran, waiting_record(&run))
                    })
                })
            });
            let since = adlc_base::clock::now();
            while waiting_record(&run).is_none() {
                assert!(
                    adlc_base::clock::since(since) < Duration::from_secs(60),
                    "no waiting entry"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            drop(holder);
            call.join().unwrap()
        });
        let (started, waiting) = started;
        assert!(started.is_err(), "the broken command must not start");
        assert_eq!(waiting, None, "a failed start leaves no waiting entry");
    }
}
