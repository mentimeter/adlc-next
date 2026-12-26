//! Rechecking an earlier kill with its killing file alone, after a review fix.
//!
//! A recheck stands in for the full command only when the evidence of this call proves both:
//! the related command on the unmutated tree runs the killing file, and that file alone passes
//! on the unmutated tree. Anything else runs the full command.
use super::*;
use adlc_mutator::{KillingTest, TestFile};
use serde_json::Map;

/// What identifies a mutant across a review fix, without its line number.
type MatchKey = (String, String, String, String, u64, String);

fn key_of(mutant: &Mutant) -> Option<MatchKey> {
    (!mutant.line_sha256.is_empty()).then(|| {
        (
            mutant.file.clone(),
            mutant.rule.clone(),
            mutant.original.clone(),
            mutant.replacement.clone(),
            mutant.column as u64,
            mutant.line_sha256.clone(),
        )
    })
}

fn key_of_saved(mutant: &Value) -> Option<MatchKey> {
    let text = |name: &str| mutant[name].as_str().map(str::to_owned);
    Some((
        text("file")?,
        text("rule")?,
        text("original")?,
        text("replacement")?,
        mutant["column"].as_u64()?,
        text("lineSha256").filter(|hash| !hash.is_empty())?,
    ))
}

/// True when the saved result of an earlier key can give hints for this one: the same
/// schema, base, selected test command, binary and pack assets.
pub(crate) fn usable(saved: &Value, base: &str, command: &str, assets: &str) -> bool {
    saved["schema"] == "adlc.mutation-result/1"
        && saved["base"] == base
        && saved["testCommand"]
            .as_str()
            .is_some_and(|saved| same_tests(saved, command))
        && saved["binaryVersion"] == crate::binary_version()
        && saved["packAssets"] == assets
        && saved["mutants"].is_array()
}

/// True when the selected command `command` runs every test of the saved command `saved`: the
/// same command, or a kept related selection that build's selection extended with more
/// commands for the test files that changed since ("One selection per tree"). Each command
/// of the saved chain is then a command of this chain, so a kill of the saved command is a
/// kill of this one.
pub(crate) fn same_tests(saved: &str, command: &str) -> bool {
    if saved == command {
        return true;
    }
    // A one-command selection that build's selection extended is a chain now.
    let Some(parts) = command::chain_parts(command) else {
        return false;
    };
    // The saved text joined checked commands, which hold no separator of their own.
    saved
        .split(command::CHAIN_SEPARATOR)
        .all(|part| parts.iter().any(|known| known == part))
}

/// Marks each mutant that matches exactly one mutant of `earlier`, which must also match only
/// this mutant. A pending match of an earlier kill with a recorded killing file gets that file
/// as its recheck plan. Every other mutant runs the full command.
pub(crate) fn plan(earlier: &Value, mutants: &mut [Mutant]) {
    let mut saved = BTreeMap::<MatchKey, Vec<&Value>>::new();
    for mutant in earlier["mutants"].as_array().into_iter().flatten() {
        if let Some(key) = key_of_saved(mutant) {
            saved.entry(key).or_default().push(mutant);
        }
    }
    let mut current = BTreeMap::<MatchKey, usize>::new();
    for key in mutants.iter().filter_map(key_of) {
        *current.entry(key).or_default() += 1;
    }
    for mutant in mutants.iter_mut() {
        let Some(key) = key_of(mutant) else {
            continue;
        };
        let (Some(1), Some([old])) = (
            current.get(&key).copied(),
            saved.get(&key).map(Vec::as_slice),
        ) else {
            continue;
        };
        mutant.matched = true;
        if mutant.outcome == "pending" && old["outcome"] == "killed" {
            mutant.recheck = serde_json::from_value::<TestFile>(old["killingFile"].clone()).ok();
        }
        // A kill or a timeout whose runner named a failed test can run that test alone first.
        if mutant.outcome == "pending"
            && mutant.recheck.is_none()
            && (old["outcome"] == "killed" || old["outcome"] == "timeout")
        {
            mutant.recheck_test =
                serde_json::from_value::<KillingTest>(old["killingTest"].clone()).ok();
        }
    }
}

/// One planned recheck: the command that runs the killing file alone, and its limit.
#[derive(Debug, Clone)]
pub(crate) struct Recheck {
    pub command: String,
    pub file: TestFile,
    pub limit: Duration,
    /// For a recheck of one killing test: that test, and the failed-test line that a kill
    /// prints. `file` is then empty.
    pub test: Option<(KillingTest, String)>,
}

/// The first phases of one call, with the full per-mutant limit and the deadline: the
/// rechecks by mutant id, and the covering tests.
#[derive(Debug, Default)]
pub(crate) struct Rechecks {
    pub by_id: BTreeMap<String, Recheck>,
    pub limit: Duration,
    pub deadline: Option<Instant>,
    /// For each mutant with a coverage record: how many units cover its line, and the
    /// command that runs only those units.
    pub subsets: BTreeMap<String, (usize, Option<String>)>,
    /// What the covering tests did for the last mutant.
    pub subset: Option<adlc_mutator::Subset>,
    /// For each alone command of the covering tests: whether its test passed alone on the
    /// unmutated tree, in the build that the mutants use.
    pub proven: BTreeMap<String, bool>,
    /// The alone commands that still need that proof, each with its passed-test line.
    pub to_prove: BTreeMap<String, String>,
    /// The time that those proofs took. It is also a part of the time of each mutant.
    pub proof_time: Duration,
    /// The checks of the run's own spec that run first for a mutant on the classic path. A
    /// kill by one of them needs the proof of the covering tests.
    pub checks_first: Vec<String>,
}

/// The recheck baselines of one call may use at most this share of the time left.
const BASELINE_SHARE: u32 = 4;

fn listed(record: &Value, file: &TestFile) -> bool {
    serde_json::from_value::<Vec<TestFile>>(record["testFiles"].clone())
        .is_ok_and(|files| files.contains(file))
}

fn recheck_passed(
    record: &Value,
    key: &str,
    command: &str,
    related: &str,
    file: &TestFile,
) -> bool {
    related::passed(record, key, command)
        && record["related"] == related
        && serde_json::from_value::<TestFile>(record["file"].clone()).is_ok_and(|f| f == *file)
}

/// The recheck baselines on the unmutated tree, and the rechecks they allow. A mutant gets a
/// recheck only when its related baseline passed under `key` and listed the killing file, and
/// the killing file alone passed, reported a passing test and ran no other file.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare(
    top: &Path,
    prepared: &related::Prepared,
    mutants: &[Mutant],
    deadline: Instant,
    key: &str,
    related_records: &Map<String, Value>,
    records: &mut Map<String, Value>,
    mut verify: impl FnMut() -> Result<(), PackError>,
) -> Result<BTreeMap<String, Recheck>, PackError> {
    let share = super::time_left(deadline) / BASELINE_SHARE;
    let cap = adlc_base::clock::now() + share;
    let mut rechecks = BTreeMap::new();
    for mutant in mutants.iter().filter(|m| m.outcome == "pending") {
        let Some(file) = &mutant.recheck else {
            continue;
        };
        let Some(related) = prepared.related.get(&mutant.file) else {
            continue;
        };
        if !related_records
            .get(related)
            .is_some_and(|record| related::passed(record, key, related) && listed(record, file))
        {
            continue;
        }
        let Some(command) = prepared
            .plans
            .get(&mutant.file)
            .filter(|plan| &plan.command == related)
            .and_then(|plan| plan.recheck_command(file))
        else {
            continue;
        };
        if !records.contains_key(&command) {
            let left = cap
                .saturating_duration_since(adlc_base::clock::now())
                .min(super::time_left(deadline));
            if left.is_zero() {
                continue;
            }
            let started = adlc_base::clock::now();
            let ran = crate::trace::command_rerun(|| {
                crate::trace::without_causes(|| {
                    run_tests(top, &command, left, Kind::Baseline, None)
                })
            })
            .ok();
            let passed = ran.as_ref().is_some_and(|ran| {
                ran.passed()
                    && test_report::reports_passing_test(&ran.tail)
                    && test_report::executed_files(&ran.tail).as_deref()
                        == Some(std::slice::from_ref(file))
            });
            let ms = ran
                .as_ref()
                .map_or_else(|| adlc_base::clock::since(started), |ran| ran.took)
                .as_millis();
            verify()?;
            let mut record = json!({"baselineMs":ms,"passed":passed});
            // Only a passing run vouches for this key, command, related command and file.
            if passed {
                record["key"] = json!(key);
                record["command"] = json!(command);
                record["related"] = json!(related);
                record["file"] = json!(file);
            }
            records.insert(command.clone(), record);
        }
        let record = &records[&command];
        if recheck_passed(record, key, &command, related, file) {
            let baseline = Duration::from_millis(record["baselineMs"].as_u64().unwrap_or(u64::MAX));
            rechecks.insert(
                mutant.id.clone(),
                Recheck {
                    command,
                    file: file.clone(),
                    limit: super::timeout(baseline),
                    test: None,
                },
            );
        }
    }
    Ok(rechecks)
}

/// The command that runs `test` alone, the line that the runner prints when it passes and
/// the line when it fails. `None` when the test's command is no longer one that the mutant's
/// file runs, or the pack cannot run one test alone after it.
pub(crate) fn test_alone(
    packs: &[Pack],
    selected: &str,
    related: Option<&String>,
    file: &str,
    test: &KillingTest,
) -> Option<(String, String, String)> {
    let parts = command::chain_parts(selected).unwrap_or_else(|| vec![selected.to_owned()]);
    if !parts.contains(&test.command) && related != Some(&test.command) {
        return None;
    }
    let pack = packs.iter().find(|pack| pack.owns(file))?;
    let stop = super::stop_at(std::slice::from_ref(pack), &test.command)?;
    let words = stop
        .alone
        .iter()
        .map(|word| related::literal(if word == "{test}" { &test.name } else { word }))
        .collect::<Option<Vec<_>>>()?;
    Some((
        super::with_alone(&test.command, &words.join(" ")),
        format!("{}{}{}", stop.prefix, test.name, stop.passed),
        format!("{}{}{}", stop.prefix, test.name, stop.suffix),
    ))
}

/// The recheck baselines of the killing tests, on the unmutated tree, and the rechecks they
/// allow. A mutant gets one only when its killing test, run alone, exits 0 and prints its
/// passed-test line. They share the time cap of the other recheck baselines.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_tests(
    top: &Path,
    packs: &[Pack],
    selected: &str,
    prepared: &related::Prepared,
    mutants: &[Mutant],
    deadline: Instant,
    key: &str,
    records: &mut Map<String, Value>,
    rechecks: &mut BTreeMap<String, Recheck>,
    mut verify: impl FnMut() -> Result<(), PackError>,
) -> Result<(), PackError> {
    let cap = adlc_base::clock::now() + super::time_left(deadline) / BASELINE_SHARE;
    for mutant in mutants.iter().filter(|m| m.outcome == "pending") {
        let Some(test) = &mutant.recheck_test else {
            continue;
        };
        if rechecks.contains_key(&mutant.id) {
            continue;
        }
        let Some((command, passed_line, failed_line)) = test_alone(
            packs,
            selected,
            prepared.related.get(&mutant.file),
            &mutant.file,
            test,
        ) else {
            continue;
        };
        if !records.contains_key(&command) {
            let left = cap
                .saturating_duration_since(adlc_base::clock::now())
                .min(super::time_left(deadline));
            if left.is_zero() {
                continue;
            }
            let started = adlc_base::clock::now();
            let ran = crate::trace::command_rerun(|| {
                crate::trace::without_causes(|| {
                    run_tests(top, &command, left, Kind::Baseline, None)
                })
            })
            .ok();
            let passed = ran.as_ref().is_some_and(|ran| {
                ran.passed()
                    && ran
                        .tail
                        .lines()
                        .any(|line| line.strip_suffix('\r').unwrap_or(line) == passed_line)
            });
            let ms = ran
                .as_ref()
                .map_or_else(|| adlc_base::clock::since(started), |ran| ran.took)
                .as_millis();
            verify()?;
            let mut record = json!({"baselineMs":ms,"passed":passed});
            // Only a passing run vouches for this key, command and test.
            if passed {
                record["key"] = json!(key);
                record["command"] = json!(command);
                record["test"] = json!(test);
            }
            records.insert(command.clone(), record);
        }
        let record = &records[&command];
        if test_recheck_passed(record, key, &command, test) {
            let baseline = Duration::from_millis(record["baselineMs"].as_u64().unwrap_or(u64::MAX));
            rechecks.insert(
                mutant.id.clone(),
                Recheck {
                    command,
                    file: TestFile {
                        file: String::new(),
                        project: None,
                    },
                    limit: super::timeout(baseline),
                    test: Some((test.clone(), failed_line)),
                },
            );
        }
    }
    Ok(())
}

fn test_recheck_passed(record: &Value, key: &str, command: &str, test: &KillingTest) -> bool {
    related::passed(record, key, command)
        && serde_json::from_value::<KillingTest>(record["test"].clone()).is_ok_and(|t| t == *test)
}

/// True when a kill made by a recheck has the evidence of its own key: the recheck baseline
/// for its exact command and killing file, and a related baseline that listed that file.
pub(crate) fn verified_recheck(result: &Value, mutant: &Value) -> bool {
    let (Some(key), Some(command)) = (result["key"].as_str(), mutant["command"].as_str()) else {
        return false;
    };
    // A recheck of one killing test needs the passing run of that test alone under this key.
    if let Ok(test) = serde_json::from_value::<KillingTest>(mutant["killingTest"].clone())
        && mutant.get("killingFile").is_none()
    {
        return test_recheck_passed(&result["recheckBaselines"][command], key, command, &test);
    }
    let Ok(file) = serde_json::from_value::<TestFile>(mutant["killingFile"].clone()) else {
        return false;
    };
    let record = &result["recheckBaselines"][command];
    let Some(related) = record["related"].as_str() else {
        return false;
    };
    let related_record = &result["relatedBaselines"][related];
    recheck_passed(record, key, command, related, &file)
        && related::passed(related_record, key, related)
        && listed(related_record, &file)
}

/// The mutants that matched no earlier mutant, and the kills that a recheck made.
pub(crate) fn counts(mutants: &[Value]) -> (usize, usize) {
    let new = mutants.iter().filter(|m| m["matched"] != true).count();
    let rechecked = mutants
        .iter()
        .filter(|m| m["outcome"] == "killed" && m["tests"] == "recheck")
        .count();
    (new, rechecked)
}
