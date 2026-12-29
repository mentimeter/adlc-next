//! The Test proof summary of a retroactive change (contract §6, "`pull-request`: artifacts").
//!
//! It reads the per-file base-proof evidence of the latest passing `base-proof` statement,
//! the `baseTests` stats, the run log's pass-on-base refusals, the spec's `- Keeps:` lines
//! and the tests reviewer's result. It renders the run report section, the one-line footer
//! hint, the per-file footer fallback and the summary on the visual pages.
use super::run_report::escape;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

const MOVED_NOT_PROOF_LABEL: &str = "moved, passes on base, not proof";
const PASS_ON_BASE_LABEL: &str = "passes on base, not proof";

/// One row of the per-file table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub path: String,
    pub base: String,
    pub run_b: Option<String>,
    pub done_when: Vec<u64>,
    pub note: String,
}

/// The facts of the preserved-behaviour route, shown in place of the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Preserved {
    pub route: String,
    pub kept: Vec<String>,
    pub review: String,
}

/// The counts of the base results.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Counts {
    fails_by_test: u64,
    fails_by_build: u64,
    passes: u64,
    moved: u64,
    not_run: u64,
    unknown: u64,
}

/// One summary of the test proof of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Summary {
    counts: Option<String>,
    rows: Vec<Row>,
    preserved: Option<Preserved>,
    results: Counts,
}

impl Summary {
    /// The counts line of the report, or `None` for the preserved-behaviour route.
    #[cfg(test)]
    pub(crate) fn counts_line(&self) -> Option<String> {
        self.counts.clone()
    }

    /// The per-file rows of the table.
    #[cfg(test)]
    pub(crate) fn rows(&self) -> Vec<Row> {
        self.rows.clone()
    }

    /// The preserved-behaviour facts, when the run used that route.
    #[cfg(test)]
    pub(crate) fn preserved(&self) -> Option<Preserved> {
        self.preserved.clone()
    }

    /// The run report section, with `id="test-proof"`.
    pub(crate) fn html(&self) -> String {
        let mut out = String::new();
        out.push_str("<section id=\"test-proof\"><h2>🧪 Test proof</h2>");
        self.body(&mut out);
        out.push_str("</section>");
        out
    }

    /// The summary as a visual page shows it, with a link to the run report section when
    /// `report_url` is known. Otherwise it names the run report in plain text.
    pub(crate) fn visual_html(&self, report_url: Option<&str>) -> String {
        let mut out = String::new();
        out.push_str("<section class=\"test-proof\" id=\"test-proof\"><h2>Test proof</h2>");
        self.body(&mut out);
        out.push_str(&details_hint(report_url));
        out.push_str("</section>");
        out
    }

    /// The one-line footer hint with the published run report at `report_url`. `None` when
    /// every file proves by a test failure or the run used the preserved-behaviour route.
    pub(crate) fn footer_line(&self, report_url: &str) -> Option<String> {
        if self.preserved.is_some() {
            return None;
        }
        let not_proof = self.results.passes + self.results.moved;
        let build = self.results.fails_by_build;
        if not_proof == 0 && build == 0 {
            return None;
        }
        let mut parts = Vec::new();
        if not_proof > 0 {
            parts.push(if not_proof == 1 {
                "1 test file passes on the base and is not proof".to_owned()
            } else {
                format!("{not_proof} test files pass on the base and are not proof")
            });
        }
        if build > 0 {
            parts.push(if build == 1 {
                "1 proves only by a build or load failure".to_owned()
            } else {
                format!("{build} prove only by a build or load failure")
            });
        }
        Some(format!(
            "🧪 Test proof: {}. Details in [the run report]({report_url}#test-proof).",
            parts.join(" · ")
        ))
    }

    /// The per-file footer list of changed test files that do not prove the change.
    #[cfg(test)]
    pub(crate) fn fallback_lines(&self) -> Vec<String> {
        let files: Vec<String> = self
            .rows
            .iter()
            .filter_map(|row| {
                let label = if row.note == "moved, not proof" {
                    MOVED_NOT_PROOF_LABEL
                } else if row.base == "passes" && row.run_b.is_none() {
                    PASS_ON_BASE_LABEL
                } else {
                    return None;
                };
                Some(format!("`{}` ({label})", row.path))
            })
            .collect();
        if files.is_empty() {
            return Vec::new();
        }
        vec![format!(
            "⚠️ Changed tests that do not prove the change: {}.",
            files.join(", ")
        )]
    }

    fn body(&self, out: &mut String) {
        if let Some(preserved) = &self.preserved {
            let _ = write!(out, "<p>{}</p><ul>", escape(&preserved.route));
            for kept in &preserved.kept {
                let _ = write!(out, "<li>{}</li>", escape(kept));
            }
            let _ = write!(out, "</ul><p>{}</p>", escape(&preserved.review));
            return;
        }
        if let Some(counts) = &self.counts {
            let _ = write!(out, "<p class=\"counts\">{}</p>", escape(counts));
        }
        let _ = write!(
            out,
            "<details><summary>Test files ({})</summary><div class=\"table\"><table><thead><tr><th>Path</th><th>Base</th><th>Run B</th><th>Done when</th><th>Note</th></tr></thead><tbody>",
            self.rows.len()
        );
        for row in &self.rows {
            let path = escape(&row.path);
            let base = escape(&row.base);
            let run_b = escape(row.run_b.as_deref().unwrap_or("none"));
            let done = row
                .done_when
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let note = escape(&row.note);
            let _ = write!(
                out,
                "<tr><td><code>{path}</code></td><td>{base}</td><td>{run_b}</td><td>{done}</td><td>{note}</td></tr>"
            );
        }
        out.push_str("</tbody></table></div></details>");
    }
}

fn details_hint(report_url: Option<&str>) -> String {
    match report_url.filter(|url| !url.is_empty()) {
        Some(url) => format!(
            "<p>Details in <a href=\"{}\">the run report</a>.</p>",
            escape(&format!("{url}#test-proof"))
        ),
        None => "<p>Details in the run report.</p>".to_owned(),
    }
}

/// Build the summary of `spec`, the `base-proof` evidence `proof`, the `baseTests` stats
/// `base_tests`, the run's `log` and the tests reviewer result `review`.
pub(crate) fn summary(
    spec: &str,
    proof: Option<&Value>,
    base_tests: Option<&Value>,
    log: &[Value],
    review: Option<&Value>,
) -> Option<Summary> {
    let proof = proof?;
    if proof["kind"].as_str() == Some("preserved-behaviour") {
        let kept = adlc_ticket::spec::parse(spec)
            .map(|spec| {
                spec.kept_behaviours()
                    .into_iter()
                    .map(|text| adlc_evidence::scrub(text, &[]))
                    .collect()
            })
            .unwrap_or_default();
        return Some(Summary {
            counts: None,
            rows: Vec::new(),
            preserved: Some(Preserved {
                route: "Preserved-behaviour route".into(),
                kept,
                review: preserved_review(review),
            }),
            results: Counts::default(),
        });
    }
    let base_results = proof["baseResults"].as_array()?;
    if base_results.is_empty() {
        return None;
    }
    let refused_paths = refused_pass_on_base(log);
    let rows: Vec<Row> = base_results
        .iter()
        .map(|entry| {
            let raw_path = entry["path"].as_str().unwrap_or_default();
            let base = entry["result"].as_str().unwrap_or("unknown").to_owned();
            let run_b = entry["runBFailure"].as_str().map(str::to_owned);
            let done_when = entry["doneWhen"]
                .as_array()
                .map(|items| items.iter().filter_map(Value::as_u64).collect())
                .unwrap_or_default();
            let moved = entry["label"].as_str() == Some(MOVED_NOT_PROOF_LABEL);
            let repaired =
                run_b.as_deref() == Some("test-failure") && refused_paths.contains(raw_path);
            let note = if moved {
                "moved, not proof".to_owned()
            } else if repaired {
                "strengthened after a refusal".to_owned()
            } else {
                String::new()
            };
            Row {
                path: adlc_evidence::scrub(raw_path, &[]),
                base,
                run_b,
                done_when,
                note,
            }
        })
        .collect();
    let row_counts = count_results(base_results);
    let results = match base_tests.and_then(|tests| tests.get("results")) {
        Some(counts) => {
            let count = |key: &str| counts[key].as_u64().unwrap_or(0);
            let stats = Counts {
                fails_by_test: count("failsByTestFailure"),
                fails_by_build: count("failsByBuildOrLoad"),
                passes: count("passes"),
                moved: count("movedNotProof"),
                not_run: count("notRun"),
                unknown: count("unknown"),
            };
            if stats == row_counts {
                stats
            } else {
                row_counts
            }
        }
        None => row_counts,
    };
    Some(Summary {
        counts: counts_line(results),
        rows,
        preserved: None,
        results,
    })
}

fn preserved_review(review: Option<&Value>) -> String {
    let Some(review) = review else {
        return "tests reviewer: no result.".into();
    };
    let behaviours = review["preservedBehaviours"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let total = behaviours.len();
    let preserved = behaviours
        .iter()
        .filter(|entry| entry["preserved"] == true)
        .count();
    let weakened = match review["testWeakened"].as_bool() {
        Some(true) => "a test was weakened",
        Some(false) => "no test weakened",
        None => "test weakening was not reported",
    };
    format!("tests reviewer: {preserved} of {total} kept behaviours preserved; {weakened}.")
}

fn count_results(base_results: &[Value]) -> Counts {
    let mut counts = Counts::default();
    for entry in base_results {
        if entry["label"].as_str() == Some(MOVED_NOT_PROOF_LABEL) {
            counts.moved += 1;
            continue;
        }
        match entry["runBFailure"].as_str() {
            Some("test-failure") => counts.fails_by_test += 1,
            Some("build-failure") => counts.fails_by_build += 1,
            Some(_) => counts.unknown += 1,
            None => match entry["result"].as_str() {
                Some("passes") => counts.passes += 1,
                Some("fails") => counts.fails_by_test += 1,
                _ => counts.not_run += 1,
            },
        }
    }
    counts
}

fn counts_line(counts: Counts) -> Option<String> {
    let mut parts = Vec::new();
    if counts.fails_by_test > 0 {
        parts.push(format!(
            "{} {}",
            counts.fails_by_test,
            if counts.fails_by_test == 1 {
                "fails on the base"
            } else {
                "fail on the base"
            }
        ));
    }
    if counts.fails_by_build > 0 {
        parts.push(format!(
            "{} {}",
            counts.fails_by_build,
            if counts.fails_by_build == 1 {
                "fails only by build or load"
            } else {
                "fail only by build or load"
            }
        ));
    }
    if counts.passes > 0 {
        parts.push(format!(
            "{} {}",
            counts.passes,
            if counts.passes == 1 {
                "passes on the base (not proof)"
            } else {
                "pass on the base (not proof)"
            }
        ));
    }
    if counts.moved > 0 {
        parts.push(format!("{} moved, not proof", counts.moved));
    }
    if counts.not_run > 0 {
        parts.push(format!(
            "{} {}",
            counts.not_run,
            if counts.not_run == 1 {
                "was not run"
            } else {
                "were not run"
            }
        ));
    }
    if counts.unknown > 0 {
        parts.push(format!(
            "{} {}",
            counts.unknown,
            if counts.unknown == 1 {
                "is unknown"
            } else {
                "are unknown"
            }
        ));
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!("Test proof: {}", parts.join(" · ")))
}

/// The changed test paths named by the log's pass-on-base refusals.
fn refused_pass_on_base(log: &[Value]) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for entry in log {
        if entry["request"]["op"] != "done" || entry["reply"]["ok"] != false {
            continue;
        }
        let refusal = &entry["reply"]["refusal"];
        let message = refusal["message"].as_str().unwrap_or_default();
        let pass = entry["cause"] == "base-proof-passes-on-base"
            || refusal["code"] == "base-proof-passes-on-base"
            || message.starts_with("The tests pass on the base, so they prove nothing.");
        if !pass {
            continue;
        }
        let Some((_, rest)) = message.split_once("Changed tests:") else {
            continue;
        };
        for segment in rest.trim_end_matches('.').split("; ") {
            let Some(after) = segment.trim_start().strip_prefix('`') else {
                continue;
            };
            let Some((path, _)) = after.split_once('`') else {
                continue;
            };
            if !path.is_empty() {
                paths.insert(path.to_owned());
            }
        }
    }
    paths
}

/// The summary of the run `run` in `dir` at `commit`, from its latest passing `base-proof`
/// statement, the run log, the `baseTests` stats and the tests reviewer result.
pub(crate) fn for_run(top: &Path, dir: &Path, run: &str, commit: &str) -> Option<Summary> {
    let bytes = adlc_evidence::read_chain(top, run).ok()?;
    let mut proof = None;
    for (_, bytes) in bytes.into_iter().rev() {
        let Ok(statement) = serde_json::from_slice::<adlc_evidence::Statement>(&bytes) else {
            continue;
        };
        if statement.predicate.step != "base-proof"
            || statement.predicate.result != adlc_evidence::StepResult::Pass
        {
            continue;
        }
        let Some(entry) = statement
            .predicate
            .evidence
            .iter()
            .find(|entry| entry.name == "base-proof")
        else {
            break;
        };
        let bytes = adlc_evidence::read_evidence(top, run, entry).ok()??;
        proof = serde_json::from_slice::<Value>(&bytes).ok();
        break;
    }
    let proof = proof?;
    let folder = crate::state::folder_in_dir(dir, run);
    let spec = crate::pull_request_step::run_report::git(
        top,
        // adlc-lint-ignore run-data-reference -- Reads the run's committed spec for the summary at a commit.
        &["show", &format!("{commit}:.adlc/changes/{folder}/spec.md")],
    )
    .and_then(|bytes| String::from_utf8(bytes).ok())
    .unwrap_or_default();
    let log: Vec<Value> = std::fs::read_to_string(dir.join("log.jsonl"))
        .map(|text| {
            text.lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .collect()
        })
        .unwrap_or_default();
    let stats = crate::run_record::committed_stats(top, run, &folder);
    let base_tests = stats.as_ref().and_then(|stats| stats.get("baseTests"));
    let review = reviewer_result(top, dir, run);
    summary(&spec, Some(&proof), base_tests, &log, review.as_ref())
}

fn reviewer_result(top: &Path, dir: &Path, run: &str) -> Option<Value> {
    let state = adlc_review::state::load_kind(dir, adlc_review::step::Kind::Review).ok()??;
    if let Some(result) = state
        .results
        .iter()
        .rev()
        .chain(state.history.iter().rev())
        .find(|result| {
            result.id == "tests"
                && (result.test_weakened.is_some() || !result.preserved_behaviours.is_empty())
        })
    {
        return Some(json!({
            "id": result.id,
            "status": "passed",
            "preservedBehaviours": serde_json::to_value(&result.preserved_behaviours).ok()?,
            "testWeakened": result.test_weakened,
        }));
    }
    let entry = state
        .evidence
        .iter()
        .find(|entry| entry.name == adlc_evidence::TESTS_REVIEW_EVIDENCE)?;
    let bytes = adlc_evidence::read_evidence(top, run, entry).ok()??;
    let record: adlc_evidence::TestsReview = serde_json::from_slice(&bytes).ok()?;
    Some(json!({
        "id": "tests",
        "status": "passed",
        "preservedBehaviours": serde_json::to_value(&record.behaviours).ok()?,
        "testWeakened": record.test_weakened,
    }))
}

/// The per-file footer fallback for the run in `dir`, from its `base-proof.json`.
pub(crate) fn fallback_lines_from_dir(dir: &Path) -> Vec<String> {
    let Some(bytes) = std::fs::read(dir.join("base-proof.json")).ok() else {
        return Vec::new();
    };
    let Ok(proof) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    let files: Vec<String> = proof["baseResults"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let label = match entry["label"].as_str()? {
                PASS_ON_BASE_LABEL => PASS_ON_BASE_LABEL,
                MOVED_NOT_PROOF_LABEL => MOVED_NOT_PROOF_LABEL,
                _ => return None,
            };
            Some(format!(
                "`{}` ({label})",
                adlc_evidence::scrub(entry["path"].as_str()?, &[])
            ))
        })
        .collect();
    if files.is_empty() {
        return Vec::new();
    }
    vec![format!(
        "⚠️ Changed tests that do not prove the change: {}.",
        files.join(", ")
    )]
}

#[cfg(test)]
mod tests;
