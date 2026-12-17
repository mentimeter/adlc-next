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
    })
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
