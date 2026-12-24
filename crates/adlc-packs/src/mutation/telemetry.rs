//! Per-attempt mutation telemetry (contract, "Mutation: telemetry").
//!
//! Each call of the step that saves a result after the mutant loop appends one line to
//! `telemetry.jsonl` in the step's state folder. A line holds counts, times and digests only:
//! no source text and no test output. Earlier lines are never changed, so a later reader can
//! count stage times and survivor transitions across every attempt of the run.
use super::*;
use serde_json::Map;
use std::io::Write as _;

/// The file name in the step's state folder.
pub(crate) const FILE: &str = "telemetry.jsonl";
/// The schema of one line.
const SCHEMA: &str = "adlc.mutation-telemetry/1";
/// The outcomes that each line counts, in this order.
const OUTCOMES: [&str; 6] = [
    "killed", "survived", "invalid", "unviable", "timeout", "pending",
];
/// The transitions of an earlier survivor, in this order.
const TRANSITIONS: [&str; 5] = [
    "test-added",
    "explained",
    "survived",
    "pending",
    "abandoned",
];

/// The digest that matches a mutant across attempts: SHA-256 of
/// `(file, rule, original, replacement, column, lineSha256)`, cut to 16 hex digits.
/// `None` for a mutant without a line digest. The digest holds no source text.
fn match_digest(mutant: &Value) -> Option<String> {
    let text = |name: &str| mutant[name].as_str();
    let key = json!([
        text("file")?,
        text("rule")?,
        text("original")?,
        text("replacement")?,
        mutant["column"].as_u64()?,
        text("lineSha256").filter(|hash| !hash.is_empty())?,
    ]);
    let digest = Sha256::digest(key.to_string().as_bytes());
    Some(
        digest[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// The lines saved so far. A line that cannot be read is skipped.
fn lines(state: &Path) -> Vec<Value> {
    let Ok(text) = fs::read_to_string(state.join(FILE)) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["schema"] == SCHEMA)
        .collect()
}

/// Counts mutants by the text of one field. Mutants without the field are not counted.
fn count_by(mutants: &[Value], field: &str) -> Map<String, Value> {
    let mut counts = BTreeMap::<String, u64>::new();
    for mutant in mutants {
        if let Some(value) = mutant[field].as_str() {
            *counts.entry(value.to_owned()).or_default() += 1;
        }
    }
    counts.into_iter().map(|(k, v)| (k, json!(v))).collect()
}

/// What became of each survivor of the earlier attempt, matched by its digest.
fn transitions(earlier: &[Value], mutants: &[Value], explained: &[String]) -> Value {
    let mut current = BTreeMap::<String, Vec<&Value>>::new();
    for mutant in mutants {
        if let Some(digest) = match_digest(mutant) {
            current.entry(digest).or_default().push(mutant);
        }
    }
    let mut counts = TRANSITIONS
        .iter()
        .map(|name| (*name, 0u64))
        .collect::<BTreeMap<_, _>>();
    for digest in earlier.iter().filter_map(Value::as_str) {
        let to = match current.get(digest).map(Vec::as_slice) {
            Some([mutant]) => match mutant["outcome"].as_str() {
                Some("killed" | "timeout") => "test-added",
                Some("survived") if explained.iter().any(|id| mutant["id"] == *id) => "explained",
                Some("survived") => "survived",
                Some("pending") => "pending",
                _ => "abandoned",
            },
            _ => "abandoned",
        };
        *counts.get_mut(to).expect("known transition") += 1;
    }
    json!(counts)
}

/// The build time and the test time of the finished mutants that did not carry over, summed.
/// `None` when no such mutant records them.
pub(crate) fn phase_totals(mutants: &[Value]) -> Option<(u64, u64)> {
    mutants
        .iter()
        .filter(|m| m["carried"] != true && m["outcome"] != "pending")
        .filter_map(|m| Some((m["buildMs"].as_u64()?, m["testMs"].as_u64()?)))
        .reduce(|(build, test), (more_build, more_test)| {
            (
                build.saturating_add(more_build),
                test.saturating_add(more_test),
            )
        })
}

/// The line of the step summary with the build and test time of the mutants, or nothing.
pub(crate) fn phase_summary(result: &Value) -> String {
    let mutants = result["mutants"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    phase_totals(mutants).map_or_else(String::new, |(build, test)| {
        format!(" Mutant runs: {build} ms before the tests started, such as a rebuild, and {test} ms of tests.")
    })
}

/// The stage times that the saved result holds.
fn stages(result: &Value, call: Duration) -> Value {
    let mutants = result["mutants"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let coverage = result["coverage"]
        .as_object()
        .into_iter()
        .flat_map(|records| records.values())
        .filter_map(|record| record["ms"].as_u64())
        .fold(0u64, u64::saturating_add);
    let mutants_ms = mutants
        .iter()
        .filter(|m| m["carried"] != true && m["outcome"] != "pending")
        .filter_map(|m| m["ms"].as_u64())
        .fold(0u64, u64::saturating_add);
    json!({
        "callMs": u64::try_from(call.as_millis()).unwrap_or(u64::MAX),
        "keyMs": result["ms"].as_u64().unwrap_or(0),
        "baselineMs": result["baselineMs"].as_u64(),
        "switchedBaselineMs": result["switchedBaselineMs"].as_u64(),
        "switchedMs": result["switched"]["ms"].as_u64(),
        "coverageMs": coverage,
        "mutantsMs": mutants_ms,
        "mutantsBuildMs": phase_totals(mutants).map(|(build, _)| build),
        "mutantsTestMs": phase_totals(mutants).map(|(_, test)| test),
    })
}

/// What the pack's shadow selection would have run (contract, "Mutation: mutant selection"):
/// the marked mutants by outcome, their mutant time, and the survivor lines that they still
/// cover. `null` when no mutant is marked.
fn shadow(mutants: &[Value]) -> Value {
    let kept = mutants
        .iter()
        .filter(|m| m["shadowKept"] == true)
        .collect::<Vec<_>>();
    if kept.is_empty() {
        return Value::Null;
    }
    let outcomes = OUTCOMES
        .iter()
        .map(|outcome| {
            let n = kept.iter().filter(|m| m["outcome"] == *outcome).count();
            ((*outcome).to_owned(), json!(n))
        })
        .collect::<Map<_, _>>();
    let mutants_ms = kept
        .iter()
        .filter(|m| m["carried"] != true && m["outcome"] != "pending")
        .filter_map(|m| m["ms"].as_u64())
        .fold(0u64, u64::saturating_add);
    let survivor_lines = |only_kept: bool| {
        mutants
            .iter()
            .filter(|m| m["outcome"] == "survived" && (!only_kept || m["shadowKept"] == true))
            .map(|m| (m["file"].to_string(), m["line"].as_u64()))
            .collect::<BTreeSet<_>>()
            .len()
    };
    json!({
        "kept": kept.len(),
        "outcomes": outcomes,
        "mutantsMs": mutants_ms,
        "survivorLines": survivor_lines(false),
        "keptSurvivorLines": survivor_lines(true),
    })
}

/// The line of one attempt. `earlier` is the survivor digests of the line before it.
fn line(
    attempt: usize,
    result: &Value,
    run: usize,
    call: Duration,
    earlier: &[Value],
    explained: &[String],
) -> Value {
    let mutants = result["mutants"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let totals = report(result, run);
    let outcomes = OUTCOMES
        .iter()
        .map(|outcome| {
            let n = mutants.iter().filter(|m| m["outcome"] == *outcome).count();
            ((*outcome).to_owned(), json!(n))
        })
        .collect::<Map<_, _>>();
    let survivors = mutants
        .iter()
        .filter(|m| m["outcome"] == "survived")
        .filter_map(match_digest)
        .collect::<Vec<_>>();
    json!({
        "schema": SCHEMA,
        "attempt": attempt,
        "paths": count_by(mutants, "path"),
        "classicReasons": classic_reason_counts(mutants),
        "tests": count_by(mutants, "tests"),
        "stages": stages(result, call),
        "outcomes": outcomes,
        "selected": totals["selected"],
        "run": totals["run"],
        "carriedOver": totals["carriedOver"],
        "cached": totals["cached"],
        "checksFirst": result["checksFirst"].as_array().map_or(0, Vec::len),
        "survivors": survivors,
        "transitions": transitions(earlier, mutants, explained),
        "shadow": shadow(mutants),
        "reuse": reuse(mutants),
    })
}

/// How the finished mutants of the result came to their outcomes after a review fix: carried
/// over, killed by a recheck, or run in full, with the reasons for each full run (contract,
/// "Mutation: rechecking earlier kills").
pub(crate) fn reuse(mutants: &[Value]) -> Value {
    let mut carried = 0;
    let mut rechecked = 0;
    let mut full = 0;
    let mut reasons = BTreeMap::<&str, u64>::new();
    for mutant in mutants.iter().filter(|m| m["outcome"] != "pending") {
        if mutant["carried"] == true {
            carried += 1;
        } else if mutant["tests"] == "recheck" && mutant["outcome"] == "killed" {
            rechecked += 1;
        } else {
            full += 1;
            let reason = if mutant["matched"] != true {
                "new or changed line"
            } else if mutant["recheck"].is_null() && mutant["recheckTest"].is_null() {
                "no earlier kill with a known killing file or test"
            } else {
                "the recheck did not kill"
            };
            *reasons.entry(reason).or_default() += 1;
        }
    }
    json!({"carried": carried, "rechecked": rechecked, "full": full, "fullReasons": reasons})
}

/// Appends the line of this attempt. A line that cannot be written is left out: telemetry
/// never changes the verdict of the step.
pub(crate) fn record(ctx: &Ctx, state: &Path, result: &Value, run: usize, call: Duration) {
    let saved = lines(state);
    let earlier = saved
        .last()
        .and_then(|line| line["survivors"].as_array().cloned())
        .unwrap_or_default();
    let explained = explanations(ctx)
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, reason)| valid_reason(reason))
        .map(|(id, _)| id)
        .collect::<Vec<_>>();
    let line = line(saved.len() + 1, result, run, call, &earlier, &explained);
    let _ = fs::create_dir_all(state);
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.join(FILE))
    {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

/// The short summary that `status` and the finished packet show: the number of attempts,
/// the stage times and outcomes of the last one, and the survivor transitions of all of them.
/// `None` when the run has no telemetry.
pub fn summary(run_dir: &Path) -> Option<Value> {
    let saved = lines(&run_dir.join("mutation"));
    let last = saved.last()?;
    let mut transitions = TRANSITIONS
        .iter()
        .map(|name| (*name, 0u64))
        .collect::<BTreeMap<_, _>>();
    for line in &saved {
        for (name, total) in transitions.iter_mut() {
            *total = total.saturating_add(line["transitions"][*name].as_u64().unwrap_or(0));
        }
    }
    Some(json!({
        "attempts": saved.len(),
        "last": {
            "paths": last["paths"],
            "classicReasons": last.get("classicReasons").cloned().unwrap_or_else(|| json!({})),
            "tests": last["tests"],
            "stages": last["stages"],
            "outcomes": last["outcomes"],
        },
        "transitions": transitions,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mutant(id: &str, column: u64, outcome: &str) -> Value {
        json!({"id": id, "file": "src/lib.rs", "rule": "integer-plus-one", "line": 3,
            "column": column, "lineSha256": "ab", "original": "0", "replacement": "1",
            "outcome": outcome, "ms": 5, "path": "classic", "tests": "selected"})
    }

    #[test]
    fn shadow_counts_only_the_marked_mutants() {
        let marked = |mut m: Value, line: u64| {
            m["shadowKept"] = json!(true);
            m["line"] = json!(line);
            m
        };
        // A run without marks has no shadow record.
        assert!(shadow(&[mutant("a", 1, "survived")]).is_null());
        let mutants = [
            marked(mutant("kept-survivor", 1, "survived"), 3),
            marked(mutant("kept-killed", 2, "killed"), 4),
            mutant("lost-survivor", 3, "survived"),
            {
                let mut m = mutant("other-line-survivor", 4, "survived");
                m["line"] = json!(9);
                m
            },
        ];
        let got = shadow(&mutants);
        assert_eq!(got["kept"], 2, "{got}");
        assert_eq!(got["outcomes"]["survived"], 1, "{got}");
        assert_eq!(got["outcomes"]["killed"], 1, "{got}");
        assert_eq!(got["mutantsMs"], 10, "{got}");
        assert_eq!(got["survivorLines"], 2, "{got}");
        assert_eq!(got["keptSurvivorLines"], 1, "{got}");
    }

    /// Each row: the build and test time of each mutant, as `(buildMs, testMs, carried)`,
    /// and the totals of the stages and the summary.
    #[test]
    fn the_stages_and_the_summary_sum_the_build_and_test_time_of_the_mutants() {
        type Row<'a> = (
            &'a str,
            &'a [(Option<u64>, Option<u64>, bool)],
            Option<(u64, u64)>,
        );
        let rows: [Row; 3] = [
            ("no mutant records its phases", &[(None, None, false)], None),
            (
                "two mutants, and one without phases",
                &[
                    (Some(4000), Some(1000), false),
                    (Some(3000), Some(500), false),
                    (None, None, false),
                ],
                Some((7000, 1500)),
            ),
            (
                "a carried mutant does not count",
                &[(Some(10), Some(20), false), (Some(4000), Some(1000), true)],
                Some((10, 20)),
            ),
        ];
        for (name, phases, totals) in rows {
            let mutants = phases
                .iter()
                .enumerate()
                .map(|(index, (build, test, carried))| {
                    let mut m = mutant("m", index as u64, "killed");
                    m["buildMs"] = json!(build);
                    m["testMs"] = json!(test);
                    m["carried"] = json!(carried);
                    m
                })
                .collect::<Vec<_>>();
            let result = json!({"mutants": mutants, "ms": 1});
            let got = stages(&result, Duration::ZERO);
            assert_eq!(got["mutantsBuildMs"], json!(totals.map(|t| t.0)), "{name}");
            assert_eq!(got["mutantsTestMs"], json!(totals.map(|t| t.1)), "{name}");
            let summary = phase_summary(&result);
            match totals {
                Some((build, test)) => assert!(
                    summary.contains(&format!(" {build} ms before the tests"))
                        && summary.contains(&format!(" {test} ms of tests")),
                    "{name}: {summary}"
                ),
                None => assert!(summary.is_empty(), "{name}: {summary}"),
            }
        }
    }

    /// Each row: the mutant, and whether it counts as carried, rechecked or run in full, with
    /// the reason of a full run.
    #[test]
    fn reuse_counts_each_finished_mutant_once_and_names_why_it_ran_in_full() {
        let with = |fields: Value| {
            let mut m = mutant("m", 1, "killed");
            for (name, value) in fields.as_object().unwrap() {
                m[name] = value.clone();
            }
            m
        };
        let rows = [
            (
                "carried",
                with(json!({"carried": true, "matched": true})),
                "carried",
                None,
            ),
            (
                "rechecked",
                with(
                    json!({"tests": "recheck", "matched": true, "recheckTest": {"name": "a", "command": "c"}}),
                ),
                "rechecked",
                None,
            ),
            ("new", with(json!({})), "full", Some("new or changed line")),
            (
                "matched without a plan",
                with(json!({"matched": true})),
                "full",
                Some("no earlier kill with a known killing file or test"),
            ),
            (
                "a recheck that did not kill",
                with(json!({"matched": true, "recheckTest": {"name": "a", "command": "c"}})),
                "full",
                Some("the recheck did not kill"),
            ),
        ];
        for (name, mutant, kind, reason) in rows {
            let got = reuse(&[mutant, self::mutant("p", 2, "pending")]);
            for counted in ["carried", "rechecked", "full"] {
                assert_eq!(got[counted], u64::from(counted == kind), "{name}: {got}");
            }
            match reason {
                Some(reason) => assert_eq!(got["fullReasons"][reason], 1, "{name}: {got}"),
                None => assert_eq!(got["fullReasons"], json!({}), "{name}: {got}"),
            }
        }
    }

    /// Each row: the mutants with their classicReason, the line field, and the summary field.
    #[test]
    fn classic_reasons_are_counted_on_each_line_and_in_the_summary() {
        let reasons = |mutant: Value, reason: Option<&str>| {
            let mut mutant = mutant;
            if let Some(reason) = reason {
                mutant["classicReason"] = json!(reason);
            }
            mutant
        };
        let mutants = [
            reasons(mutant("a", 1, "killed"), Some("verdict-undecided")),
            reasons(mutant("b", 2, "survived"), Some("verdict-undecided")),
            reasons(mutant("c", 3, "killed"), Some("no-switch-form")),
            {
                let mut m = mutant("d", 4, "killed");
                m["path"] = json!("switch");
                m
            },
            reasons(mutant("p", 5, "pending"), None),
        ];
        let result = json!({"mutants": mutants, "ms": 1});
        let got = line(1, &result, 5, Duration::ZERO, &[], &[]);
        assert_eq!(got["schema"], SCHEMA, "{got}");
        assert_eq!(
            got["classicReasons"],
            json!({"no-switch-form": 1, "verdict-undecided": 2}),
            "{got}"
        );
        // A run without classic-path mutants still has an empty object.
        let empty = line(
            2,
            &json!({"mutants": [mutant("s", 1, "killed")], "ms": 1}),
            1,
            Duration::ZERO,
            &[],
            &[],
        );
        assert_eq!(empty["classicReasons"], json!({}), "{empty}");
        // The summary carries the classic reasons of the last line.
        let scratch = adlc_conformance::fixture::Scratch::temp("adlc-telemetry-reasons");
        fs::create_dir_all(scratch.path.join("mutation")).unwrap();
        fs::write(scratch.path.join("mutation").join(FILE), format!("{got}\n")).unwrap();
        let summary = summary(&scratch.path).unwrap();
        assert_eq!(
            summary["last"]["classicReasons"],
            json!({"no-switch-form": 1, "verdict-undecided": 2}),
            "{summary}"
        );
    }

    #[test]
    fn each_earlier_survivor_gets_one_transition() {
        let earlier = [1, 2, 3, 4, 5, 6]
            .map(|column| json!(match_digest(&mutant("m", column, "survived")).unwrap()));
        // One row per earlier survivor: its mutant in the later attempt, and the transition.
        let rows: [(Option<Value>, &str); 6] = [
            (Some(mutant("killed", 1, "killed")), "test-added"),
            (Some(mutant("timed-out", 2, "timeout")), "test-added"),
            (Some(mutant("explained", 3, "survived")), "explained"),
            (Some(mutant("unexplained", 4, "survived")), "survived"),
            (Some(mutant("cut", 5, "pending")), "pending"),
            (None, "abandoned"),
        ];
        for (i, (later, want)) in rows.iter().enumerate() {
            let mutants = later.iter().cloned().collect::<Vec<_>>();
            let got = transitions(&earlier[i..=i], &mutants, &["explained".to_owned()]);
            assert_eq!(got[*want], 1, "row {i} wants {want}: {got}");
            assert_eq!(
                TRANSITIONS
                    .iter()
                    .map(|n| got[*n].as_u64().unwrap())
                    .sum::<u64>(),
                1,
                "row {i}: {got}"
            );
        }
    }
}
