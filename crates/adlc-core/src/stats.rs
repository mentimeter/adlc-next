//! The read-only `adlc-next stats` (contract §7.1): cost and yield per judgment check.
//!
//! It reads the spend lines (§7.4) of every run folder under `<git common dir>/adlc-next/runs`
//! and `<git common dir>/adlc-next/archive`, and each run's premortem cover record. It writes
//! nothing and calls no model.

use crate::refusal::Refusal;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The folders under `<git common dir>/adlc-next` that hold run folders.
pub const RUN_ROOTS: [&str; 2] = ["runs", "archive"];

/// The check whose items a builder's cover record marks as acted on.
pub const COVERED_CHECK: &str = "premortem";

/// The longest check id that `stats` accepts.
const MAX_CHECK_ID: usize = 64;

/// Cost and yield of one judgment check across runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub check: String,
    /// Run folders with at least one line of this check.
    pub runs: u64,
    pub calls: u64,
    /// The sum of the known costs.
    pub cost_usd: f64,
    /// False when a line has no known cost.
    pub cost_complete: bool,
    /// The sum of the items of usable replies.
    pub items: u64,
    /// Calls whose reply was unusable: `items` is `null`.
    pub unusable: u64,
    /// The covered items of the cover records. `None` for a check without cover records, or
    /// when a run of the check has items and no valid cover record.
    pub acted_on: Option<u64>,
    /// Runs of the check whose items have no valid cover record.
    pub unrecorded: u64,
}

impl Row {
    fn to_json(&self) -> Value {
        json!({
            "check": self.check,
            "runs": self.runs,
            "calls": self.calls,
            "costUsd": self.cost_usd,
            "costComplete": self.cost_complete,
            "items": self.items,
            "unusable": self.unusable,
            "actedOn": self.acted_on,
            "unrecorded": self.unrecorded,
        })
    }
}

/// One run folder's spend file: a label for messages, and its text.
pub struct RunSpend {
    /// The run folder, such as `runs/T-…`.
    pub run: String,
    /// The file to name in a refusal.
    pub file: PathBuf,
    pub text: String,
    /// What the run's premortem cover record says.
    pub cover: Cover,
}

/// What one run folder records about the premortem items that its builder covered.
#[derive(Debug, Clone, PartialEq)]
pub enum Cover {
    /// The number of covered items. 0 when the run accepted no item.
    Covered(u64),
    /// The run accepted items, or its items cannot be read, and it has no valid cover record.
    Unrecorded,
}

impl Cover {
    /// The cover state of a run folder.
    pub fn of(dir: &Path) -> Self {
        crate::premortem_step::acted_on(dir).map_or(Cover::Unrecorded, Cover::Covered)
    }
}

/// One spend line, as `stats` reads it.
struct Line {
    cost_usd: Option<f64>,
    /// The check id and its items, for a line of a judgment check.
    check: Option<(String, Option<u64>)>,
}

fn check_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_CHECK_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Reads one spend line. `None` when it does not hold the fields of §7.4.
fn parse_line(text: &str) -> Option<Line> {
    let entry: Value = serde_json::from_str(text).ok()?;
    let entry = entry.as_object()?;
    entry.get("step")?.as_str()?;
    entry.get("tokens_in")?.as_u64()?;
    entry.get("tokens_out")?.as_u64()?;
    let cost_usd = match entry.get("cost_usd")? {
        Value::Null => None,
        value => Some(value.as_f64().filter(|n| n.is_finite() && *n >= 0.0)?),
    };
    let check = match (entry.get("check"), entry.get("items")) {
        (None, None) => None,
        (Some(id), Some(items)) => {
            let id = id.as_str().filter(|id| check_id_ok(id))?;
            let items = match items {
                Value::Null => None,
                value => Some(value.as_u64()?),
            };
            Some((id.to_string(), items))
        }
        // A check line has both fields, or neither.
        _ => return None,
    };
    Some(Line { cost_usd, check })
}

fn bad_line(file: &Path, line: usize) -> Refusal {
    let file = crate::path_text::run_path(file);
    Refusal::new(
        "stats-bad-spend",
        format!(
            "Line {line} of {} is not a valid spend line.",
            file.display()
        ),
        format!(
            "Restore {} from a known good copy, or move its run folder out of the adlc-next folder, then run adlc-next stats again.",
            file.display()
        ),
    )
}

/// Sums the lines of judgment checks, one row per check id, sorted by id. Lines without a
/// check count in no row. The first line that is not valid refuses and names its file.
pub fn tally(spends: &[RunSpend]) -> Result<Vec<Row>, Refusal> {
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for spend in spends {
        let mut seen = std::collections::BTreeSet::new();
        for (index, text) in spend.text.split_terminator('\n').enumerate() {
            let line = parse_line(text).ok_or_else(|| bad_line(&spend.file, index + 1))?;
            let Some((id, items)) = line.check else {
                continue;
            };
            let row = rows.entry(id.clone()).or_insert_with(|| Row {
                check: id.clone(),
                runs: 0,
                calls: 0,
                cost_usd: 0.0,
                cost_complete: true,
                items: 0,
                unusable: 0,
                acted_on: (id == COVERED_CHECK).then_some(0),
                unrecorded: 0,
            });
            if seen.insert(id.clone()) {
                row.runs += 1;
                if id == COVERED_CHECK {
                    match spend.cover {
                        Cover::Covered(n) => {
                            row.acted_on = row.acted_on.and_then(|sum| sum.checked_add(n));
                        }
                        Cover::Unrecorded => row.unrecorded += 1,
                    }
                }
            }
            row.calls += 1;
            match line.cost_usd {
                Some(cost) => row.cost_usd += cost,
                None => row.cost_complete = false,
            }
            match items {
                Some(items) => {
                    row.items = row
                        .items
                        .checked_add(items)
                        .ok_or_else(|| bad_line(&spend.file, index + 1))?;
                }
                None => row.unusable += 1,
            }
            if !row.cost_usd.is_finite() {
                return Err(bad_line(&spend.file, index + 1));
            }
        }
    }
    // A missing or unreadable cover record fails closed: the row shows no count.
    for row in rows.values_mut() {
        if row.unrecorded > 0 {
            row.acted_on = None;
        }
    }
    Ok(rows.into_values().collect())
}

fn unreadable(path: &Path, why: &str) -> Refusal {
    Refusal::new(
        "stats-unreadable",
        format!("Cannot read {}: {why}.", path.display()),
        format!(
            "Make {} a real, readable folder or file, or move it out of the adlc-next folder, then run adlc-next stats again.",
            path.display()
        ),
    )
}

/// Reads the spend file of each run folder. A missing root or spend file adds nothing. A
/// link refuses: `stats` reads only real folders and files under the adlc-next folder.
pub fn read_spends(common_dir: &Path) -> Result<Vec<RunSpend>, Refusal> {
    let base = common_dir.join("adlc-next");
    let mut spends = Vec::new();
    for root in RUN_ROOTS {
        let dir = base.join(root);
        match std::fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(unreadable(&dir, &e.to_string())),
            Ok(meta) if !meta.is_dir() => return Err(unreadable(&dir, "not a real folder")),
            Ok(_) => {}
        }
        let entries = std::fs::read_dir(&dir).map_err(|e| unreadable(&dir, &e.to_string()))?;
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| unreadable(&dir, &e.to_string()))?;
            let file_type = entry
                .file_type()
                .map_err(|e| unreadable(&entry.path(), &e.to_string()))?;
            if file_type.is_symlink() {
                return Err(unreadable(&entry.path(), "a link, not a real folder"));
            }
            // Lock files and other loose files are not runs.
            if file_type.is_dir() {
                names.push(entry.file_name());
            }
        }
        names.sort();
        for name in names {
            let file = dir.join(&name).join("spend.jsonl");
            match std::fs::symlink_metadata(&file) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(unreadable(&file, &e.to_string())),
                Ok(meta) if !meta.is_file() => {
                    return Err(unreadable(&file, "not a regular file"));
                }
                Ok(_) => {}
            }
            let bytes = std::fs::read(&file).map_err(|e| unreadable(&file, &e.to_string()))?;
            let text = String::from_utf8(bytes).map_err(|_| bad_line(&file, 1))?;
            spends.push(RunSpend {
                run: format!("{root}/{}", name.to_string_lossy()),
                cover: Cover::of(&dir.join(&name)),
                file,
                text,
            });
        }
    }
    Ok(spends)
}

/// The `stats` reply: one row per check, the number of run folders read, and the counts of
/// `learn report`.
pub fn stats(cwd: &Path) -> Result<Value, Refusal> {
    let repo = crate::git::discover(cwd)?;
    let spends = read_spends(&repo.common_dir)?;
    let rows = tally(&spends)?;
    Ok(json!({
        "ok": true,
        "runsRead": spends.len(),
        "checks": rows.iter().map(Row::to_json).collect::<Vec<_>>(),
        "findings": crate::learn::learned::stats_findings(&repo.top),
    }))
}

/// The text form of a `stats` reply.
pub fn render(reply: &Value) -> String {
    let mut out = String::new();
    let rows = reply["checks"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        out.push_str("no check has run\n");
    } else {
        let mut table = vec![[
            "check".to_string(),
            "runs".into(),
            "calls".into(),
            "cost_usd".into(),
            "items".into(),
            "acted_on".into(),
        ]];
        let mut partial = false;
        let mut unrecorded = 0;
        let mut no_record = false;
        for row in &rows {
            let complete = row["costComplete"] == true;
            partial |= !complete;
            unrecorded += row["unrecorded"].as_u64().unwrap_or(0);
            no_record |= row["check"] != COVERED_CHECK;
            table.push([
                row["check"].as_str().unwrap_or_default().to_string(),
                row["runs"].to_string(),
                row["calls"].to_string(),
                format!(
                    "{:.4}{}",
                    row["costUsd"].as_f64().unwrap_or_default(),
                    if complete { "" } else { "+" }
                ),
                row["items"].to_string(),
                row["actedOn"]
                    .as_u64()
                    .map_or_else(|| "-".to_string(), |n| n.to_string()),
            ]);
        }
        let widths: Vec<usize> = (0..6)
            .map(|col| table.iter().map(|row| row[col].len()).max().unwrap_or(0))
            .collect();
        for row in &table {
            let mut line = format!("{:<w$}", row[0], w = widths[0]);
            for col in 1..6 {
                line.push_str(&format!("  {:>w$}", row[col], w = widths[col]));
            }
            out.push_str(line.trim_end());
            out.push('\n');
        }
        if partial {
            out.push_str("+ Some calls have no known cost. The cost is a lower bound.\n");
        }
        if unrecorded > 0 {
            out.push_str(&format!(
                "acted_on: - for {COVERED_CHECK}: {unrecorded} runs have items without a valid cover record. The core keeps the record at build.\n"
            ));
        }
        if no_record {
            out.push_str(&format!(
                "acted_on: - for a check other than {COVERED_CHECK} means no evidence records it.\n"
            ));
        }
    }
    let findings = &reply["findings"];
    if let Some(code) = findings["unavailable"].as_str() {
        out.push_str(&format!(
            "recurring findings: not available ({code}). Run adlc-next learn report for the reason.\n"
        ));
    } else {
        out.push_str(&format!(
            "recurring findings: {} clusters, {} below the threshold, {} noisy, in {} merged certified runs (adlc-next learn report)\n",
            findings["clusters"], findings["belowThreshold"], findings["noisy"], findings["runs"]["scanned"]
        ));
        out.push_str(&format!(
            "without a learning: {} clusters (adlc-next learn propose)\n",
            findings["unlearned"]
        ));
        let recurrence = &findings["recurrence"];
        out.push_str(&format!(
            "recurrence: {} per 10 runs ({} of {} runs hit a recurring cluster)\n",
            rate(&recurrence["per10"]),
            recurrence["recurringRuns"],
            recurrence["runs"]
        ));
        for learning in findings["learnings"].as_array().into_iter().flatten() {
            let target = match learning["targetMet"].as_bool() {
                Some(true) => "target met".to_string(),
                Some(false) => "target not met".to_string(),
                None => format!(
                    "target judged after {} runs",
                    crate::learn::learned::TARGET_RUNS
                ),
            };
            out.push_str(&format!(
                "  {}: {} per 10 runs before, {} after in {} runs, {target}\n",
                learning["id"].as_str().unwrap_or_default(),
                rate(&learning["before"]),
                rate(&learning["after"]),
                learning["afterRuns"]
            ));
        }
    }
    out
}

/// A rate per 10 runs, or `-` without runs.
fn rate(value: &Value) -> String {
    value
        .as_f64()
        .map_or_else(|| "-".to_string(), |rate| format!("{rate:.2}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spend(run: &str, lines: &[&str]) -> RunSpend {
        RunSpend {
            cover: Cover::Covered(0),
            run: run.into(),
            file: PathBuf::from(format!("{run}/spend.jsonl")),
            text: lines.iter().map(|line| format!("{line}\n")).collect(),
        }
    }

    const PLAIN: &str = r#"{"step":"signals","role":"judge","model":"m","family":"f","tokens_in":1,"tokens_out":2,"cost_usd":0.5}"#;

    #[test]
    fn plain_lines_make_no_row() {
        assert_eq!(tally(&[spend("runs/a", &[PLAIN])]).unwrap(), vec![]);
    }

    #[test]
    fn check_ids_are_plain_words() {
        assert!(check_id_ok("premortem"));
        assert!(!check_id_ok(""));
        assert!(!check_id_ok("Premortem"));
        assert!(!check_id_ok("pre\u{1b}[31m"));
        assert!(!check_id_ok(&"a".repeat(MAX_CHECK_ID + 1)));
    }

    #[test]
    fn render_prints_dashes_for_acted_on() {
        let reply = json!({"checks":[{"check":"premortem","runs":1,"calls":2,"costUsd":0.25,
            "costComplete":false,"items":3,"unusable":0,"actedOn":null}],
            "findings":{"unavailable":"learn-no-base"}});
        let text = render(&reply);
        assert!(
            text.contains("premortem     1      2   0.2500+      3         -"),
            "{text}"
        );
        assert!(text.contains("lower bound"), "{text}");
        assert!(text.contains("learn-no-base"), "{text}");
    }

    #[test]
    fn render_prints_acted_on_and_says_why_a_count_is_missing() {
        let reply = json!({"checks":[
            {"check":"premortem","runs":2,"calls":2,"costUsd":0.5,"costComplete":true,
                "items":3,"unusable":0,"actedOn":2,"unrecorded":0},
            {"check":"spec-lint","runs":1,"calls":1,"costUsd":0.0,"costComplete":true,
                "items":1,"unusable":0,"actedOn":null,"unrecorded":0}],
            "findings":{"unavailable":"learn-no-base"}});
        let text = render(&reply);
        assert!(
            text.contains("premortem     2      2    0.5000      3         2"),
            "{text}"
        );
        assert!(!text.contains("cover record"), "{text}");
        assert!(
            text.contains("other than premortem means no evidence"),
            "{text}"
        );
        let reply = json!({"checks":[
            {"check":"premortem","runs":2,"calls":2,"costUsd":0.5,"costComplete":true,
                "items":3,"unusable":0,"actedOn":null,"unrecorded":1}],
            "findings":{"unavailable":"learn-no-base"}});
        let text = render(&reply);
        assert!(
            text.contains("premortem: 1 runs have items without a valid cover record"),
            "{text}"
        );
        assert!(!text.contains("other than premortem"), "{text}");
    }

    #[test]
    fn an_unrecorded_run_fails_closed() {
        let line = r#"{"step":"premortem","role":"premortem","model":"m","family":"f","tokens_in":1,"tokens_out":1,"cost_usd":0.1,"check":"premortem","items":2}"#;
        let mut covered = spend("runs/a", &[line, line]);
        covered.cover = Cover::Covered(2);
        let rows = tally(std::slice::from_ref(&covered)).unwrap();
        assert_eq!((rows[0].acted_on, rows[0].unrecorded), (Some(2), 0));
        let mut missing = spend("runs/b", &[line]);
        missing.cover = Cover::Unrecorded;
        let rows = tally(&[covered, missing]).unwrap();
        assert_eq!((rows[0].acted_on, rows[0].unrecorded), (None, 1));
    }
}
