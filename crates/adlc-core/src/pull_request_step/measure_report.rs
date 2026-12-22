//! The measurement report of a practice (contract §11.2, "The measurement report").
//!
//! The core renders one page from the stored `measure` record of the run. No model writes any
//! part of it. The page is a pull request artifact named by `measure.report.artifact`. When
//! the host refuses the artifact, the same table goes in a core-owned description section
//! under `measure.report.heading`.
use super::run_report::escape;
use adlc_evidence::{EvidenceRef, Statement};
use serde_json::Value;
use std::fmt::Write as _;
use std::path::Path;

/// The most table rows that the description section holds. The page holds every row.
const SECTION_ROWS: usize = 40;

/// One row: a group, an added target or a check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub subject: String,
    /// `(passed, decided)` of each side, when the row has one.
    pub base: Option<(u64, u64)>,
    pub head: Option<(u64, u64)>,
    pub detail: String,
    pub outcome: String,
    pub too_small: bool,
}

/// The data of one report.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Page {
    pub artifact: String,
    pub heading: String,
    pub pack: String,
    pub practice: String,
    pub verdict: String,
    /// The practice only reports: its verdict never refused the run or asked the owner.
    pub report_only: bool,
    /// Why the measurement did not run, or did not finish.
    pub reason: Option<String>,
    pub base: String,
    pub head: String,
    pub trials: u64,
    pub targets: Vec<String>,
    pub rows: Vec<Row>,
    pub usd: Option<f64>,
    /// The link to the plan of the run, when the host can show it.
    pub plan_link: Option<String>,
    /// The handle of the run, such as `ABC-12`.
    pub handle: Option<String>,
}

fn counts(value: &Value) -> Option<(u64, u64)> {
    let passed = value["passed"].as_u64()?;
    Some((passed, passed + value["failed"].as_u64()?))
}

fn short(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}

/// `num / den` in points, with one decimal place, by integer work.
fn points(num: i128, den: u128) -> String {
    let tenths = num * 1000 / den as i128;
    let sign = if tenths < 0 { "-" } else { "" };
    let tenths = tenths.unsigned_abs();
    if tenths.is_multiple_of(10) {
        format!("{sign}{}", tenths / 10)
    } else {
        format!("{sign}{}.{}", tenths / 10, tenths % 10)
    }
}

fn side(counts: Option<(u64, u64)>) -> String {
    counts.map_or_else(|| "-".into(), |(p, d)| format!("{p}/{d}"))
}

/// The change of the pass rate from base to head, in points.
fn difference(row: &Row) -> String {
    match (row.base, row.head) {
        (Some((bp, bd)), Some((hp, hd))) if bd > 0 && hd > 0 => {
            let num = i128::from(hp) * i128::from(bd) - i128::from(bp) * i128::from(hd);
            let value = points(num, u128::from(bd) * u128::from(hd));
            if value.starts_with('-') {
                value
            } else {
                format!("+{value}")
            }
        }
        _ => "-".into(),
    }
}

impl Page {
    /// The page of one `adlc.measure/1` record. `None` when the record is not one.
    pub(crate) fn from_record(
        record: &Value,
        artifact: &str,
        heading: &str,
        usd: Option<f64>,
    ) -> Option<Self> {
        if record["schema"] != "adlc.measure/1" {
            return None;
        }
        let rows = record["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|line| Row {
                subject: line["subject"].as_str().unwrap_or_default().to_owned(),
                base: counts(&line["base"]),
                head: counts(&line["head"]),
                detail: line["detail"].as_str().unwrap_or_default().to_owned(),
                outcome: line["outcome"].as_str().unwrap_or_default().to_owned(),
                too_small: line["tooSmall"] == true,
            })
            .collect();
        Some(Self {
            artifact: artifact.to_owned(),
            heading: heading.to_owned(),
            pack: record["pack"].as_str()?.to_owned(),
            practice: record["practice"].as_str()?.to_owned(),
            verdict: record["verdict"].as_str()?.to_owned(),
            report_only: record["mode"] == "report",
            reason: record["reason"].as_str().map(str::to_owned),
            base: record["base"].as_str().unwrap_or_default().to_owned(),
            head: record["head"].as_str().unwrap_or_default().to_owned(),
            trials: record["trials"].as_u64().unwrap_or(1),
            targets: record["targets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|target| target.as_str().map(str::to_owned))
                .collect(),
            rows,
            usd,
            plan_link: None,
            handle: None,
        })
    }

    /// The verdict, and a note when the practice only reports.
    fn label(&self) -> String {
        if self.report_only {
            format!("{} (report only)", self.verdict)
        } else {
            self.verdict.clone()
        }
    }

    fn summary(&self) -> String {
        let mut text = format!(
            "{} trial{}, {} target{}",
            self.trials,
            if self.trials == 1 { "" } else { "s" },
            self.targets.len(),
            if self.targets.len() == 1 { "" } else { "s" },
        );
        if let Some(usd) = self.usd {
            let _ = write!(text, ", reported cost ${usd:.2}");
        }
        text
    }

    /// The page, as one self-contained HTML document that loads nothing from outside.
    pub(crate) fn render(&self) -> String {
        let mut out = String::new();
        let title = match &self.handle {
            Some(handle) => format!("{handle} · {}", self.heading),
            None => self.heading.clone(),
        };
        let _ = write!(
            out,
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{STYLE}</style></head><body><main>",
            escape(&title)
        );
        let _ = write!(
            out,
            "<header><p class=\"kicker\">Measurement report</p><h1>{}</h1><p><span class=\"badge {}\">{}</span></p><p class=\"meta\">Practice <code>{}/{}</code> · base <code>{}</code> · head <code>{}</code> · {}</p></header>",
            escape(&self.heading),
            escape(&self.verdict),
            escape(&self.label()),
            escape(&self.pack),
            escape(&self.practice),
            escape(short(&self.base)),
            escape(short(&self.head)),
            escape(&self.summary()),
        );
        if let Some(reason) = &self.reason {
            let _ = write!(out, "<p class=\"note\">{}</p>", escape(reason));
        }
        if self.rows.is_empty() {
            out.push_str("<p class=\"muted\">The measurement gave no row.</p>");
        } else {
            out.push_str("<table><thead><tr><th>Group</th><th>Base</th><th>Head</th><th>Difference (points)</th><th>Result</th></tr></thead><tbody>");
            for row in &self.rows {
                let result = if row.too_small {
                    format!("reported, not decided: {}", row.detail)
                } else {
                    format!("{}: {}", row.outcome, row.detail)
                };
                let _ = write!(
                    out,
                    "<tr class=\"{}\"><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                    if row.too_small {
                        "small"
                    } else {
                        row.outcome.as_str()
                    },
                    escape(&row.subject),
                    escape(&side(row.base)),
                    escape(&side(row.head)),
                    escape(&difference(row)),
                    escape(&result),
                );
            }
            out.push_str("</tbody></table>");
        }
        if !self.targets.is_empty() {
            out.push_str("<section><h2>Targets</h2><ul>");
            for target in &self.targets {
                let _ = write!(out, "<li><code>{}</code></li>", escape(target));
            }
            out.push_str("</ul></section>");
        }
        if let Some(link) = &self.plan_link {
            let _ = write!(
                out,
                "<p class=\"muted\"><a href=\"{}\">The plan of this run</a></p>",
                escape(link)
            );
        }
        out.push_str("<p class=\"muted\">The core made this page from the stored results. No model wrote it.</p></main></body></html>\n");
        out
    }

    /// The description section for a run whose artifact was not published: the heading, the
    /// verdict line and the same table, cut at [`SECTION_ROWS`] rows.
    pub(crate) fn section(&self) -> String {
        let mut text = format!(
            "## {}\n\n**{}**: {}/{}, base `{}`, head `{}`, {}.\n",
            escape(&self.heading),
            self.label(),
            escape(&self.pack),
            escape(&self.practice),
            short(&self.base),
            short(&self.head),
            self.summary()
        );
        if let Some(reason) = &self.reason {
            let _ = write!(text, "\n{}\n", escape(reason));
        }
        if !self.rows.is_empty() {
            text.push_str(
                "\n| Group | Base | Head | Difference (points) | Result |\n|---|---|---|---|---|\n",
            );
            for row in self.rows.iter().take(SECTION_ROWS) {
                let result = if row.too_small {
                    format!("reported, not decided: {}", row.detail)
                } else {
                    format!("{}: {}", row.outcome, row.detail)
                };
                let cell = |text: &str| escape(text).replace('|', "&#124;").replace('\n', " ");
                let _ = writeln!(
                    text,
                    "| {} | {} | {} | {} | {} |",
                    cell(&row.subject),
                    side(row.base),
                    side(row.head),
                    difference(row),
                    cell(&result),
                );
            }
            let more = self.rows.len().saturating_sub(SECTION_ROWS);
            if more > 0 {
                let _ = writeln!(
                    text,
                    "\nAnd {more} more rows. The run folder holds the full report."
                );
            }
        }
        text
    }
}

/// The reports of the run `run` at `commit`: one for each practice of the run base's packs that
/// names a `report` and has a `measure` statement. The statement that counts is the latest one.
pub(crate) fn read(top: &Path, dir: &Path, run: &str, commit: &str) -> Vec<Page> {
    let Some(base) = adlc_packs::changes::base(dir).ok() else {
        return Vec::new();
    };
    let Ok(practices) = crate::signals::practices::measured(top, Some(&base)) else {
        return Vec::new();
    };
    let wanted: Vec<_> = practices
        .into_iter()
        .filter_map(|practice| {
            let report = practice.measure.report.clone()?;
            Some((practice, report))
        })
        .collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let Ok(chain) = adlc_evidence::read_chain(top, run) else {
        return Vec::new();
    };
    let statements: Vec<Statement> = chain
        .into_iter()
        .filter_map(|(_, bytes)| serde_json::from_slice(&bytes).ok())
        .filter(|statement: &Statement| statement.predicate.step == crate::measure_step::STEP)
        .collect();
    let plan_link = super::view_url(
        top,
        commit,
        &format!(
            ".adlc/changes/{}/spec.md",
            crate::state::folder_in_dir(dir, run)
        ),
    );
    let handle = crate::state::readable_handle_in_dir(dir, run);
    let mut pages = Vec::new();
    for (practice, report) in wanted {
        let name = format!("measure/{}/{}", practice.pack, practice.practice);
        let Some(statement) = statements.iter().rev().find(|statement| {
            statement
                .predicate
                .evidence
                .first()
                .is_some_and(|entry| entry.name == name)
        }) else {
            continue;
        };
        let read =
            |entry: &EvidenceRef| adlc_evidence::read_evidence(top, run, entry).ok().flatten();
        let Some(record) = statement
            .predicate
            .evidence
            .first()
            .and_then(read)
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            continue;
        };
        let usd = statement
            .predicate
            .evidence
            .iter()
            .filter(|entry| entry.name.starts_with("measure-result-"))
            .filter_map(read)
            .filter_map(|bytes| String::from_utf8(bytes).ok())
            .filter_map(|text| adlc_evidence::measure::Measurement::parse(&text).ok())
            .filter_map(|measurement| measurement.usd)
            .reduce(|a, b| a + b);
        if let Some(mut page) = Page::from_record(&record, &report.artifact, &report.heading, usd) {
            page.plan_link = plan_link.clone();
            page.handle = handle.clone();
            pages.push(page);
        }
    }
    pages
}

const STYLE: &str = r#"
:root{color-scheme:light dark;--bg:#fff;--fg:#1f2328;--muted:#59636e;--line:#d1d9e0;--soft:#f6f8fa;--bad:#a40e26;--badbg:#ffebe9;--ok:#1a7f37;--okbg:#dafbe1;--warn:#7d4e00;--warnbg:#fff8c5;--accent:#0969da}
@media(prefers-color-scheme:dark){:root{--bg:#0d1117;--fg:#e6edf3;--muted:#9198a1;--line:#3d444d;--soft:#151b23;--bad:#ffb3ad;--badbg:#3b1b20;--ok:#7ee787;--okbg:#12261e;--warn:#e3b341;--warnbg:#302512;--accent:#4493f8}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI",Helvetica,Arial,sans-serif}main{max-width:1100px;margin:auto;padding:36px 24px 72px}h1{font-size:clamp(1.6rem,3vw,2.2rem);letter-spacing:-.03em;line-height:1.2;margin:8px 0}h2{font-size:1.05rem;margin:24px 0 8px}p{margin:8px 0}code{font:.9em ui-monospace,SFMono-Regular,Menlo,monospace;overflow-wrap:anywhere}a{color:var(--accent)}.kicker{color:var(--muted);font-size:.73rem;font-weight:600;letter-spacing:.07em;text-transform:uppercase;margin:0}.meta,.muted{color:var(--muted)}.badge{display:inline-block;font-size:.8rem;font-weight:600;padding:3px 12px;border-radius:20px}.badge.pass{color:var(--ok);background:var(--okbg)}.badge.fail{color:var(--bad);background:var(--badbg)}.badge.inconclusive{color:var(--warn);background:var(--warnbg)}.note{background:var(--warnbg);border:1px solid var(--warn);border-radius:8px;padding:10px 12px;font-size:.9rem}table{border-collapse:collapse;width:100%;margin:18px 0;font-size:.88rem;font-variant-numeric:tabular-nums}th,td{border-bottom:1px solid var(--line);padding:7px 10px;text-align:left;vertical-align:top;overflow-wrap:anywhere}th{color:var(--muted);font-size:.75rem;text-transform:uppercase;letter-spacing:.05em}tr.fail td:last-child{color:var(--bad)}tr.inconclusive td:last-child,tr.small td:last-child{color:var(--warn)}ul{margin:0;padding-left:20px}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(verdict: &str, lines: Value) -> Value {
        json!({"schema": "adlc.measure/1", "base": "a".repeat(40), "head": "b".repeat(40),
            "pack": "sample", "practice": "proof", "verdict": verdict, "trials": 3,
            "targets": ["area:a"], "lines": lines})
    }

    fn counts(passed: u64, failed: u64) -> Value {
        json!({"passed": passed, "failed": failed, "skipped": 0, "errored": 0})
    }

    #[test]
    fn a_page_and_a_section_show_the_same_rows_and_escape_what_a_command_wrote() {
        let lines = json!([
            {"subject": "alpha · gamma|delta", "base": counts(9, 1), "head": counts(7, 3),
             "detail": "drop 20 points, limit 5", "outcome": "fail"},
            {"subject": "<b>form</b> [x](y)", "base": counts(2, 1), "head": counts(1, 2),
             "detail": "too small to decide", "outcome": "pass", "tooSmall": true},
            {"subject": "skipped and errored, head", "base": null, "head": null,
             "detail": "0 of 40 checks, limit 5%", "outcome": "pass"},
        ]);
        let page = Page::from_record(
            &record("fail", lines),
            "sample-report",
            "Sample report",
            Some(1.5),
        )
        .unwrap();
        let html = page.render();
        let section = page.section();
        // (the text that both hold)
        for part in ["9/10", "7/10", "-20", "drop 20 points, limit 5", "1/3", "-"] {
            assert!(html.contains(part), "{part}: {html}");
            assert!(section.contains(part), "{part}: {section}");
        }
        assert!(html.contains("reported, not decided"), "{html}");
        assert!(html.contains("reported cost $1.50"), "{html}");
        assert!(section.starts_with("## Sample report\n"), "{section}");
        // Text from a command never reaches the page as markup or as a Markdown link.
        for text in [&html, &section] {
            assert!(!text.contains("<b>"), "{text}");
            assert!(!text.contains("](y)"), "{text}");
        }
        assert!(section.contains("gamma&#124;delta"), "{section}");
        assert_eq!(super::super::artifacts::host_filter_problem(&html), None);
    }

    #[test]
    fn a_report_only_verdict_says_so_on_the_page_and_in_the_section() {
        let mut report = record("fail", json!([]));
        report["mode"] = json!("report");
        let page = Page::from_record(&report, "sample-report", "Sample report", None).unwrap();
        assert!(page.render().contains("fail (report only)"));
        assert!(page.section().contains("**fail (report only)**"));
        let enforced = Page::from_record(
            &record("fail", json!([])),
            "sample-report",
            "Sample report",
            None,
        )
        .unwrap();
        assert!(!enforced.render().contains("report only"));
        assert!(!enforced.section().contains("report only"));
    }

    #[test]
    fn a_long_table_is_cut_in_the_section_and_whole_on_the_page() {
        let lines: Vec<Value> = (0..SECTION_ROWS + 5)
            .map(|n| {
                json!({"subject": format!("group {n}"), "base": counts(5, 0), "head": counts(5, 0),
                "detail": "ok", "outcome": "pass"})
            })
            .collect();
        let page = Page::from_record(&record("pass", json!(lines)), "r", "R", None).unwrap();
        assert!(page.render().contains("group 44"));
        let section = page.section();
        assert!(!section.contains("group 44"), "{section}");
        assert!(section.contains("And 5 more rows"), "{section}");
    }

    #[test]
    fn a_record_of_another_schema_gives_no_page() {
        assert!(Page::from_record(&json!({"schema": "x"}), "r", "R", None).is_none());
    }

    const PACK: &str = r#"{"schema": "adlc.external-pack/2", "id": "sample", "version": "0.1.0",
        "prose": {"planner": "planner.md"},
        "practices": [{"id": "proof", "when": {"paths": ["src/**"]},
          "measure": {"command": ["sh", "tools/measure.sh"],
            "targets": [{"paths": ["src/**"], "run": ["area:a"]}], "groupBy": ["k"],
            "thresholds": {"existing": {"maxDropPoints": 5}}, "timeoutSeconds": 60,
            "report": {"artifact": "sample-report", "heading": "Sample report"}}}]}"#;

    /// A repository whose run base holds the pack, with a `measure` statement when `measured`.
    /// Returns the repository, the run folder, the run and the certified commit.
    fn measured_run(
        measured: bool,
    ) -> (crate::testutil::Scratch, std::path::PathBuf, String, String) {
        use adlc_evidence::{EvidenceKind, Predicate, Signer, StepResult, Subject, Tool};
        let repo = crate::testutil::temp_repo("measure-report");
        let git = |args: &[&str]| crate::testutil::git(&repo, args).unwrap().trim().to_owned();
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::create_dir_all(repo.join("tools/sample-pack")).unwrap();
        std::fs::write(
            repo.join(".adlc/config.json"),
            r#"{"packs": {"use": ["accessibility"], "external": [{"id": "sample", "path": "tools/sample-pack"}]}}"#,
        )
        .unwrap();
        std::fs::write(repo.join("tools/sample-pack/pack.json"), PACK).unwrap();
        std::fs::write(
            repo.join("tools/sample-pack/planner.md"),
            "# Sample\n\n## Notes\n\nA synthetic pack.\n",
        )
        .unwrap();
        git(&["add", "-A"]);
        git(&["commit", "--quiet", "--no-gpg-sign", "-m", "Synthetic base"]);
        let dir = repo.join(".git/run");
        std::fs::create_dir_all(&dir).unwrap();
        adlc_packs::changes::record_base(&repo, &dir).unwrap();
        std::fs::write(repo.join("change.txt"), "Synthetic change\n").unwrap();
        git(&["add", "-A"]);
        git(&[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Synthetic change",
        ]);
        let head = git(&["rev-parse", "HEAD"]);
        let run = "T-00000000000000000000000001".to_owned();
        if measured {
            let lines = json!([
                {"subject": "alpha", "base": counts(9, 1), "head": counts(7, 3),
                 "detail": "drop 20 points, limit 5", "outcome": "fail"},
            ]);
            let mut entry = adlc_evidence::put_evidence(
                &repo,
                &run,
                EvidenceKind::TestOutput,
                record("fail", lines).to_string().as_bytes(),
            )
            .unwrap();
            entry.name = "measure/sample/proof".into();
            let statement = Statement {
                _type: adlc_evidence::STATEMENT_TYPE.into(),
                predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
                subject: vec![Subject {
                    name: "change".into(),
                    digest: adlc_evidence::subject(&repo, &head, None).unwrap(),
                }],
                predicate: Predicate {
                    ticket: run.clone(),
                    step: "measure".into(),
                    eval: false,
                    result: StepResult::Fail,
                    signals: vec![],
                    reviewers: vec![],
                    missing_capabilities: vec![],
                    evidence: vec![entry],
                    tool: Tool {
                        version: "0.0.0".into(),
                        policy: None,
                    },
                    previous: None,
                    time: adlc_evidence::timestamp(),
                },
            };
            adlc_evidence::append_local(&repo, &run, statement, &Signer::Unsigned).unwrap();
        }
        (repo, dir, run, head)
    }

    #[test]
    fn a_measurement_report_is_published_or_goes_in_the_description() {
        use super::super::{GitHubPullRequests, artifacts, guide, host_fixture::Server};
        use crate::settings::ArtifactsLevel;
        const PUT: &str = "PUT /repos/example/project/pulls/7/artifacts/sample-report";
        const PULL: &str = "/repos/example/project/pulls/7";
        // (name, has a statement, status of the PUT, published page, section in the description)
        for (name, measured, status, published, section) in [
            ("accepted", true, 201, true, false),
            ("refused by the host", true, 422, false, true),
            ("no measure statement", false, 201, false, false),
        ] {
            let (repo, dir, run, head) = measured_run(measured);
            let server = Server::new();
            server.respond_path(PUT, status, json!({"number": 3}));
            server.respond_path(PULL, 200, json!({"body": "Synthetic lead.\n"}));
            server.respond_path(&format!("PATCH {PULL}"), 200, json!({}));
            let host = GitHubPullRequests(
                adlc_evidence::GitHub::new(
                    server.url.clone(),
                    "example/project".into(),
                    adlc_evidence::Secret::new(["synthetic", "read"].join("-")),
                )
                .unwrap(),
            );
            // The level `off` publishes the pack's report too.
            let records = artifacts::publish_all(
                &repo,
                &dir,
                &run,
                ArtifactsLevel::Off,
                &host,
                (7, "https://github.com/example/project/pull/7"),
                &head,
            );
            let record = records.iter().find(|r| r["name"] == "sample-report");
            assert_eq!(record.is_some(), measured, "{name}: {records:?}");
            if let Some(record) = record {
                assert_eq!(
                    record["status"] == "published",
                    published,
                    "{name}: {record}"
                );
                assert!(dir.join("artifacts/sample-report.html").is_file(), "{name}");
            }
            // The link line shows the heading of the pack, never the artifact name.
            let edits: Vec<String> = server
                .bodies
                .lock()
                .unwrap()
                .iter()
                .filter_map(|body| body["body"].as_str().filter(|_| body.get("type").is_none()))
                .map(str::to_owned)
                .collect();
            let line =
                "- 📏 [Sample report](https://github.com/example/project/pull/7/artifacts/3).";
            assert_eq!(
                edits.iter().any(|body| body.contains(line)),
                published,
                "{name}: {edits:?}"
            );
            assert!(
                edits.iter().all(|body| !body.contains("[sample-report]")),
                "{name}"
            );
            let refused = artifacts::names_not_published(&records);
            assert_eq!(
                refused.contains(&"sample-report".to_owned()),
                !published && measured,
                "{name}"
            );
            let body = guide::body_with_footer(
                &repo,
                &dir,
                &run,
                Some(&head),
                "Synthetic lead.\n",
                false,
                &[],
                None,
                &refused,
            )
            .unwrap();
            assert_eq!(body.contains("## Sample report"), section, "{name}: {body}");
            if section {
                assert!(
                    body.contains("| alpha | 9/10 | 7/10 | -20 |"),
                    "{name}: {body}"
                );
            }
        }
    }

    #[test]
    fn the_reserved_artifact_names_are_the_names_of_the_core_pages() {
        let mut names = vec![
            super::super::run_report::NAME,
            super::super::visual_report::NAME,
            super::super::tour::NAME,
        ];
        names.sort_unstable();
        let mut reserved = adlc_packs::external::RESERVED_ARTIFACTS.to_vec();
        reserved.sort_unstable();
        assert_eq!(names, reserved);
    }
}
