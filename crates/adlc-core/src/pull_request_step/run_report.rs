//! The `adlc-run-report` pull request artifact (contract §6, "`pull-request`: artifacts").
//!
//! The core renders one self-contained HTML page from run data only: the ticket at a commit,
//! the diff from the run base, the run's signals, its certificate chain and its review and
//! mutation records. It links the spec and copies none of it. No model writes any of it.
//! Every value is scrubbed and escaped, and the page loads nothing from outside.
use serde_json::Value;
use std::fmt::Write as _;
use std::path::Path;

/// The artifact name.
pub(crate) const NAME: &str = "adlc-run-report";
/// The most files that the page lists. It counts the rest.
pub(crate) const MAX_FILES: usize = 300;

/// One changed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChangedFile {
    pub path: String,
    /// Added and deleted lines; `None` for a binary file.
    pub lines: Option<(u64, u64)>,
    /// Whether the ticket's scope names the file, or it is in the run's own folder.
    pub planned: bool,
}

/// The data of one page.
#[derive(Debug, Default, Clone)]
pub(crate) struct Report {
    pub run: String,
    /// The run's readable handle, such as `ABC-12`. The page title starts with it.
    pub handle: Option<String>,
    pub title: String,
    /// The commit that the page describes.
    pub commit: String,
    pub base: Option<String>,
    pub spec_url: Option<String>,
    pub scope: Vec<String>,
    pub files: Vec<ChangedFile>,
    /// `(id, from, reason)`.
    pub signals: Vec<(String, String, String)>,
    /// `(id, question, answer, by)`.
    pub decisions: Vec<(String, String, String, String)>,
    /// `(step, result)`, in chain order.
    pub steps: Vec<(String, String)>,
    pub caveats: Vec<String>,
    /// The review findings that the run did not fix, by group.
    pub findings: Option<Value>,
    pub mutants: Vec<Value>,
    /// The advisory note on large source files that the change makes longer.
    pub large_files: Option<adlc_review::large_files::Advisory>,
}

/// Whether `path` is planned: the run's own folder, or a file that a `scope` entry names. An
/// entry is a path, a folder or a glob; `.` names the whole repository.
pub(crate) fn planned(path: &str, scope: &[String], folder: &str) -> bool {
    if path.starts_with(&format!(".adlc/changes/{folder}/")) {
        return true;
    }
    scope.iter().any(|entry| {
        let entry = entry.trim().trim_start_matches("./");
        if entry.contains(['*', '?', '[', '{']) {
            return adlc_paths::glob::matches(entry, path);
        }
        let folder = entry.trim_end_matches('/');
        folder.is_empty()
            || folder == "."
            || path == folder
            || path
                .strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

fn git(top: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output =
        adlc_evidence::git_output(adlc_evidence::git_read_command(top).ok()?.args(args), &[])
            .ok()?;
    output.status.success().then_some(output.stdout)
}

/// Added and deleted lines of one file; `None` for a binary file.
type Lines = Option<(u64, u64)>;

/// The changed files of `base..commit`, from `git diff --numstat -z`.
fn changed_files(top: &Path, base: &str, commit: &str) -> Option<Vec<(String, Lines)>> {
    let raw = git(
        top,
        &[
            "diff",
            "--numstat",
            "-z",
            "--no-renames",
            base,
            commit,
            "--",
        ],
    )?;
    let text = String::from_utf8(raw).ok()?;
    let mut files = Vec::new();
    for entry in text.split_terminator('\0') {
        let mut parts = entry.splitn(3, '\t');
        let (added, deleted, path) = (parts.next()?, parts.next()?, parts.next()?);
        let lines = added.parse().ok().zip(deleted.parse().ok());
        files.push((path.to_owned(), lines));
    }
    Some(files)
}

impl Report {
    /// Read the page of the run in `dir` at `commit`. A part that cannot be read stays empty.
    pub(crate) fn read(top: &Path, dir: &Path, run: &str, commit: &str) -> Self {
        let folder = crate::state::folder_in_dir(dir, run);
        let show = |name: &str| {
            git(
                top,
                &["show", &format!("{commit}:.adlc/changes/{folder}/{name}")],
            )
            .and_then(|bytes| String::from_utf8(bytes).ok())
        };
        let mut report = Self {
            run: run.into(),
            handle: crate::state::readable_handle_in_dir(dir, run),
            commit: commit.into(),
            ..Self::default()
        };
        let spec_path = super::guide::spec_path(&folder);
        if super::commit_has(top, commit, &spec_path) {
            report.spec_url = super::blob_url(top, commit, &spec_path);
        }
        if let Some(ticket) =
            show("ticket.json").and_then(|text| serde_json::from_str::<Value>(&text).ok())
        {
            report.title = ticket["title"].as_str().unwrap_or_default().into();
            report.scope = ticket["scope"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            report.decisions = ticket["decisions"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|d| {
                    let text = |key: &str| d[key].as_str().unwrap_or_default().to_owned();
                    (text("id"), text("question"), text("answer"), text("by"))
                })
                .collect();
            report.signals = ticket["signals"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|s| {
                    let text = |key: &str| s[key].as_str().unwrap_or_default().to_owned();
                    (text("id"), text("from"), text("reason"))
                })
                .collect();
        }
        // Signals that the run found after the plan, such as from the diff.
        if let Ok(Some(run_signals)) = crate::signals::load(dir)
            && let Ok(Value::Array(found)) = serde_json::to_value(&run_signals.signals)
        {
            for signal in found {
                let id = signal["id"].as_str().unwrap_or_default();
                if !id.is_empty() && !report.signals.iter().any(|(known, _, _)| known == id) {
                    let text = |key: &str| signal[key].as_str().unwrap_or_default().to_owned();
                    report
                        .signals
                        .push((id.into(), text("from"), text("reason")));
                }
            }
        }
        if let Ok(base) = adlc_packs::changes::base(dir) {
            report.large_files = adlc_review::large_files::advisory(top, &base, &base, commit);
            if let Some(files) = changed_files(top, &base, commit) {
                report.files = files
                    .into_iter()
                    .map(|(path, lines)| ChangedFile {
                        planned: planned(&path, &report.scope, &folder),
                        path,
                        lines,
                    })
                    .collect();
            }
            report.base = Some(base);
        }
        for (_, bytes) in adlc_evidence::read_chain(top, run).unwrap_or_default() {
            if let Ok(statement) = serde_json::from_slice::<adlc_evidence::Statement>(&bytes) {
                // A `test-first` that passed without a failing test says so (contract §6,
                // "`test-first` after `build`").
                let no_proof = statement
                    .predicate
                    .evidence
                    .iter()
                    .any(|entry| entry.name == "no-test-proof");
                let result = match statement.predicate.result {
                    adlc_evidence::StepResult::Pass if no_proof => "pass, no failing test needed",
                    adlc_evidence::StepResult::Pass => "pass",
                    adlc_evidence::StepResult::Fail => "fail",
                    adlc_evidence::StepResult::NeedsAttention => "needs attention",
                    adlc_evidence::StepResult::NotRun { .. } => "not run",
                };
                report.steps.push((statement.predicate.step, result.into()));
            }
        }
        report.caveats = super::guide::check_caveats(top, dir, run);
        if let Ok(state) = crate::state::load_from_dir(dir, run) {
            let commands = state
                .related_tests
                .values()
                .flat_map(|check| check["commands"].as_array().into_iter().flatten());
            let (unverified, zero) =
                commands.fold((0usize, 0usize), |(unverified, zero), command| {
                    (
                        unverified + usize::from(command["verified"] == false),
                        zero + usize::from(command["count"] == "zero"),
                    )
                });
            if unverified > 0 || zero > 0 {
                report.caveats.push(format!(
                    "Related tests: {unverified} commands unverified, {zero} ran zero tests."
                ));
            }
        }
        report.findings = crate::review_findings::groups(dir);
        report.mutants = crate::mutation_explanations::list(dir);
        report
    }

    /// What is unusual in the run, one line each: an unplanned file, a step that did not pass,
    /// a caveat, a review finding that the run did not fix or that is disputed, and a mutant
    /// that survived. Below `every`, the core publishes the report only when this is not empty.
    pub(crate) fn exceptions(&self) -> Vec<String> {
        let mut out = Vec::new();
        let unplanned = self.files.iter().filter(|f| !f.planned).count();
        if unplanned > 0 {
            out.push(format!(
                "{unplanned} changed files are outside the planned scope."
            ));
        }
        for (step, result) in &self.steps {
            if !result.starts_with("pass") {
                out.push(format!("Step `{step}`: {result}."));
            }
        }
        if !self.caveats.is_empty() {
            out.push(format!("{} caveats.", self.caveats.len()));
        }
        for (key, what) in [("notFixed", "not fixed"), ("disputed", "disputed")] {
            let count = self
                .findings
                .as_ref()
                .and_then(|groups| groups[key].as_array())
                .map_or(0, Vec::len);
            if count > 0 {
                out.push(format!("{count} review findings {what}."));
            }
        }
        if !self.mutants.is_empty() {
            out.push(format!("{} mutants survived.", self.mutants.len()));
        }
        if let Some(large) = &self.large_files {
            out.push(format!(
                "{} large source files grew past {} non-blank lines.",
                large.files.len(),
                large.limit
            ));
        }
        out
    }

    /// The page as one self-contained HTML document.
    pub(crate) fn render(&self) -> String {
        let known = adlc_evidence::known_from_env();
        let known: Vec<&str> = known.iter().map(String::as_str).collect();
        let e = |text: &str| escape(&adlc_evidence::scrub(text, &known));
        let mut out = String::with_capacity(16 * 1024);
        let title = if self.title.is_empty() {
            "Run report".to_owned()
        } else {
            self.title.clone()
        };
        let title = match &self.handle {
            Some(handle) => format!("{handle} · {title}"),
            None => title,
        };
        let _ = write!(
            out,
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{STYLE}</style></head><body><main>",
            e(&title)
        );
        let _ = write!(
            out,
            "<header><p class=\"kicker\">adlc-next run report</p><h1>{}</h1><p class=\"meta\">Run <code>{}</code> · commit <code>{}</code>",
            e(&title),
            e(&self.run),
            e(short(&self.commit))
        );
        if let Some(base) = &self.base {
            let _ = write!(out, " · base <code>{}</code>", e(short(base)));
        }
        if let Some(url) = &self.spec_url {
            let _ = write!(out, " · <a href=\"{}\">spec</a>", e(url));
        }
        out.push_str("</p><p class=\"note\">The core wrote this page from the run's records. No model wrote it.</p></header>");

        // The size of the change first, so scope growth shows at a glance.
        let unplanned = self.files.iter().filter(|f| !f.planned).count();
        let (added, deleted) = self.files.iter().fold((0, 0), |(a, d), f| {
            let (fa, fd) = f.lines.unwrap_or((0, 0));
            (a + fa, d + fd)
        });
        out.push_str("<section class=\"stats\">");
        for (label, value, tone) in [
            ("Files changed", self.files.len().to_string(), ""),
            ("Lines added", format!("+{added}"), "add"),
            ("Lines deleted", format!("−{deleted}"), "del"),
            (
                "Outside the planned scope",
                unplanned.to_string(),
                if unplanned > 0 { "warn" } else { "" },
            ),
        ] {
            let _ = write!(
                out,
                "<div class=\"stat {tone}\"><span>{}</span><strong>{}</strong></div>",
                e(label),
                e(&value)
            );
        }
        out.push_str("</section>");

        out.push_str("<section><h2>What is unusual</h2>");
        let exceptions = self.exceptions();
        if exceptions.is_empty() {
            out.push_str("<p class=\"muted\">Nothing: every file is planned, every step passed, and no finding or mutant is left.</p>");
        } else {
            out.push_str("<ul class=\"exceptions\">");
            for line in &exceptions {
                let _ = write!(out, "<li>{}</li>", e(line));
            }
            out.push_str("</ul>");
        }
        match &self.spec_url {
            Some(url) => {
                let _ = write!(
                    out,
                    "<p class=\"muted\">The <a href=\"{}\">spec</a> holds the intent, the done-when checks and the scope.</p>",
                    e(url)
                );
            }
            None => {
                out.push_str("<p class=\"muted\">The spec is in the run folder of this commit.</p>")
            }
        }
        out.push_str("</section>");

        out.push_str("<section><h2>Files changed</h2>");
        if !self.scope.is_empty() {
            out.push_str("<p class=\"muted\">Planned scope: ");
            let scope: Vec<String> = self
                .scope
                .iter()
                .map(|s| format!("<code>{}</code>", e(s)))
                .collect();
            out.push_str(&scope.join(", "));
            out.push_str("</p>");
        }
        if self.files.is_empty() {
            out.push_str("<p class=\"muted\">No changed files.</p>");
        } else {
            out.push_str("<div class=\"table\"><table><thead><tr><th>File</th><th class=\"num\">Added</th><th class=\"num\">Deleted</th><th>Plan</th></tr></thead><tbody>");
            let mut files: Vec<&ChangedFile> = self.files.iter().collect();
            // Unplanned files first, then by path.
            files.sort_by(|a, b| a.planned.cmp(&b.planned).then(a.path.cmp(&b.path)));
            for file in files.iter().take(MAX_FILES) {
                let (a, d) = match file.lines {
                    Some((a, d)) => (format!("+{a}"), format!("−{d}")),
                    None => ("binary".into(), String::new()),
                };
                let plan = if file.planned {
                    "<span class=\"badge\">planned</span>"
                } else {
                    "<span class=\"badge warn\">unplanned</span>"
                };
                let _ = write!(
                    out,
                    "<tr class=\"{}\"><td><code>{}</code></td><td class=\"num add\">{}</td><td class=\"num del\">{}</td><td>{plan}</td></tr>",
                    if file.planned { "planned" } else { "unplanned" },
                    e(&file.path),
                    e(&a),
                    e(&d)
                );
            }
            out.push_str("</tbody></table></div>");
            if files.len() > MAX_FILES {
                let _ = write!(
                    out,
                    "<p class=\"muted\">And {} more files.</p>",
                    files.len() - MAX_FILES
                );
            }
        }
        out.push_str("</section>");

        out.push_str("<section><h2>Signals</h2>");
        if self.signals.is_empty() {
            out.push_str("<p class=\"muted\">No signal: the run took the minimal path.</p>");
        } else {
            out.push_str("<ul>");
            for (id, from, reason) in &self.signals {
                let _ = write!(
                    out,
                    "<li><code>{}</code> <span class=\"muted\">from {}</span> — {}</li>",
                    e(id),
                    e(from),
                    e(reason)
                );
            }
            out.push_str("</ul>");
        }
        out.push_str("</section>");

        if !self.decisions.is_empty() {
            out.push_str("<section><h2>Decisions</h2><div class=\"table\"><table><thead><tr><th>Id</th><th>Question</th><th>Answer</th><th>By</th></tr></thead><tbody>");
            for (id, question, answer, by) in &self.decisions {
                let _ = write!(
                    out,
                    "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                    e(id),
                    e(question),
                    e(answer),
                    e(by)
                );
            }
            out.push_str("</tbody></table></div></section>");
        }

        out.push_str("<section><h2>Steps</h2>");
        if self.steps.is_empty() {
            out.push_str("<p class=\"muted\">The certificate holds no statement yet.</p>");
        } else {
            out.push_str("<ol class=\"steps\">");
            for (step, result) in &self.steps {
                let tone = match result.as_str() {
                    result if result.starts_with("pass") => "ok",
                    "fail" => "bad",
                    _ => "warn",
                };
                let _ = write!(
                    out,
                    "<li><code>{}</code> <span class=\"badge {tone}\">{}</span></li>",
                    e(step),
                    e(result)
                );
            }
            out.push_str("</ol>");
        }
        out.push_str("</section>");

        if !self.caveats.is_empty() {
            out.push_str("<section><h2>Caveats</h2><ul>");
            for caveat in &self.caveats {
                let _ = write!(out, "<li>{}</li>", e(caveat));
            }
            out.push_str("</ul></section>");
        }

        if let Some(groups) = self.findings.as_ref().and_then(Value::as_object) {
            out.push_str("<section><h2>Review findings the run did not fix</h2>");
            for (key, heading) in [
                ("notFixed", "Not fixed"),
                ("disputed", "Disputed"),
                ("followUps", "Follow-ups"),
            ] {
                let Some(entries) = groups.get(key).and_then(Value::as_array) else {
                    continue;
                };
                let _ = write!(out, "<h3>{heading}</h3><ul>");
                for entry in entries {
                    let text = |k: &str| entry[k].as_str().unwrap_or_default();
                    let line = entry["line"]
                        .as_u64()
                        .map(|n| format!(":{n}"))
                        .unwrap_or_default();
                    let _ = write!(
                        out,
                        "<li><strong>{}</strong> <span class=\"badge\">{}</span> <code>{}{}</code> — {}",
                        e(text("id")),
                        e(text("severity")),
                        e(text("path")),
                        e(&line),
                        e(text("text"))
                    );
                    if !text("reason").is_empty() {
                        let _ = write!(
                            out,
                            " <span class=\"muted\">Reason: {}</span>",
                            e(text("reason"))
                        );
                    }
                    out.push_str("</li>");
                }
                out.push_str("</ul>");
            }
            out.push_str("</section>");
        }

        if let Some(large) = &self.large_files {
            let _ = write!(
                out,
                "<section><h2>Large files that grew</h2><p class=\"muted\">{} Limit: {} non-blank lines.</p><ul>",
                e(&large.note),
                large.limit
            );
            for file in &large.files {
                let _ = write!(
                    out,
                    "<li><code>{}</code> — {} → {} non-blank lines</li>",
                    e(&file.path),
                    file.before,
                    file.after
                );
            }
            out.push_str("</ul></section>");
        }

        if !self.mutants.is_empty() {
            out.push_str("<section><h2>Mutants that survived, with a reason</h2><ul>");
            for mutant in &self.mutants {
                let text = |k: &str| mutant[k].as_str().unwrap_or_default();
                let _ = write!(
                    out,
                    "<li><code>{}:{}</code> <code>{}</code> → <code>{}</code> — {}</li>",
                    e(text("path")),
                    mutant["line"].as_u64().unwrap_or(0),
                    e(text("original")),
                    e(text("replacement")),
                    e(text("reason"))
                );
            }
            out.push_str("</ul></section>");
        }

        out.push_str("</main></body></html>\n");
        out
    }
}

fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// Escape text for HTML content and quoted attribute values.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() && !matches!(c, '\n' | '\t') => {
                let _ = write!(out, "&#x{:x};", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

const STYLE: &str = ":root{color-scheme:light dark;--bg:#fff;--fg:#1f2328;--muted:#59636e;--line:#d1d9e0;--card:#f6f8fa;--add:#1a7f37;--del:#cf222e;--warn:#9a6700;--warnbg:#fff8c5;--ok:#1a7f37}@media (prefers-color-scheme:dark){:root{--bg:#0d1117;--fg:#e6edf3;--muted:#9198a1;--line:#3d444d;--card:#151b23;--add:#3fb950;--del:#f85149;--warn:#d29922;--warnbg:#2e2512;--ok:#3fb950}}*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 -apple-system,BlinkMacSystemFont,\"Segoe UI\",Helvetica,Arial,sans-serif}main{max-width:960px;margin:0 auto;padding:24px 16px 48px}h1{font-size:1.6em;margin:.1em 0 .3em}h2{font-size:1.15em;border-bottom:1px solid var(--line);padding-bottom:.3em;margin-top:2em}h3{font-size:1em;margin:1.2em 0 .4em}code{font:12.5px ui-monospace,SFMono-Regular,Menlo,monospace;background:var(--card);padding:.1em .35em;border-radius:6px;overflow-wrap:anywhere}a{color:#0969da}.kicker{margin:0;color:var(--muted);font-size:.8em;text-transform:uppercase;letter-spacing:.06em}.meta,.muted,.note{color:var(--muted)}.note{font-size:.85em}.prose{white-space:pre-wrap}.stats{display:grid;grid-template-columns:repeat(auto-fit,minmax(160px,1fr));gap:12px;margin-top:20px}.stat{background:var(--card);border:1px solid var(--line);border-radius:10px;padding:12px 14px}.stat span{display:block;color:var(--muted);font-size:.8em}.stat strong{font-size:1.5em}.stat.add strong,.add{color:var(--add)}.stat.del strong,.del{color:var(--del)}.stat.warn{background:var(--warnbg);border-color:var(--warn)}.stat.warn strong{color:var(--warn)}.table{overflow-x:auto}table{border-collapse:collapse;width:100%;font-size:.92em}th,td{text-align:left;padding:6px 8px;border-bottom:1px solid var(--line);vertical-align:top}.num{text-align:right;white-space:nowrap;font-variant-numeric:tabular-nums}tr.unplanned td{background:var(--warnbg)}.badge{display:inline-block;font-size:.75em;padding:.05em .55em;border:1px solid var(--line);border-radius:2em;color:var(--muted)}.badge.warn{color:var(--warn);border-color:var(--warn)}.badge.ok{color:var(--ok);border-color:var(--ok)}.badge.bad{color:var(--del);border-color:var(--del)}ol.steps{padding-left:1.4em}ol.steps li{margin:.2em 0}";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_planned_by_a_path_a_folder_a_glob_or_the_run_folder() {
        let scope: Vec<String> = ["src/slides/**", "docs/a.md", "crates/core/"]
            .map(str::to_owned)
            .to_vec();
        for (path, expected) in [
            ("src/slides/text.ts", true),
            ("src/slides/deep/text.ts", true),
            ("docs/a.md", true),
            ("crates/core/src/lib.rs", true),
            (".adlc/changes/T-1/spec.md", true),
            (".adlc/changes/T-2/spec.md", false),
            ("docs/a.mdx", false),
            ("crates/core-extra/lib.rs", false),
            ("src/other.ts", false),
        ] {
            assert_eq!(planned(path, &scope, "T-1"), expected, "{path}");
        }
        assert!(planned("anything", &[".".into()], "T-1"));
        assert!(!planned("anything", &[], "T-1"));
    }

    #[test]
    fn the_page_escapes_every_value_and_marks_unplanned_files() {
        let hostile = "<script>alert(1)</script>\"'&";
        let secret = ["ghp", "_", &"a".repeat(36)].concat();
        let report = Report {
            run: "T-1".into(),
            handle: Some("ABC-12".into()),
            commit: "a".repeat(40),
            spec_url: Some(format!(
                "https://github.com/example/project/blob/c/{hostile}"
            )),
            title: format!("{hostile} {secret}"),
            scope: vec!["src/**".into()],
            files: vec![
                ChangedFile {
                    path: "src/a.rs".into(),
                    lines: Some((3, 1)),
                    planned: true,
                },
                ChangedFile {
                    path: format!("other/{hostile}.rs"),
                    lines: Some((40, 0)),
                    planned: false,
                },
                ChangedFile {
                    path: "img.png".into(),
                    lines: None,
                    planned: false,
                },
            ],
            signals: vec![("behavior-change".into(), "request".into(), hostile.into())],
            decisions: vec![("D1".into(), hostile.into(), hostile.into(), "owner".into())],
            steps: vec![
                ("build".into(), "pass".into()),
                ("test-first".into(), "pass, no failing test needed".into()),
            ],
            caveats: vec![hostile.into()],
            findings: Some(
                serde_json::json!({"notFixed":[{"id":"R1","severity":"high","path":hostile,"line":3,"text":hostile}]}),
            ),
            mutants: vec![
                serde_json::json!({"path":"src/a.rs","line":2,"original":"<","replacement":"<=","reason":hostile}),
            ],
            large_files: Some(adlc_review::large_files::Advisory {
                note: adlc_review::large_files::NOTE.into(),
                limit: 1000,
                files: vec![adlc_review::large_files::Grown {
                    path: format!("src/{hostile}.rs"),
                    before: 1200,
                    after: 1250,
                }],
            }),
            ..Report::default()
        };
        let html = report.render();
        assert!(html.contains("<title>ABC-12 · "), "missing handle in title");
        assert!(html.contains("<h1>ABC-12 · "), "missing handle in heading");
        assert!(!html.contains("<script"), "raw markup leaked");
        assert!(!html.contains(&secret), "a credential-shaped value leaked");
        assert!(html.contains("&lt;script&gt;"));
        assert!(
            html.contains("<span class=\"badge ok\">pass, no failing test needed</span>"),
            "{html}"
        );
        assert_eq!(html.matches("class=\"unplanned\"").count(), 2);
        assert_eq!(html.matches("class=\"planned\"").count(), 1);
        // The totals count text lines only.
        assert!(html.contains("<strong>+43</strong>"), "{html}");
        // Unplanned files come first.
        assert!(html.find("img.png").unwrap() < html.find("src/a.rs").unwrap());
        // The exceptions lead the page, and the spec is a link.
        assert!(
            html.contains("<li>2 changed files are outside the planned scope.</li>"),
            "{html}"
        );
        assert!(
            html.contains("<li>1 review findings not fixed.</li>"),
            "{html}"
        );
        // A large file that grew is an exception, so the owner sees the note.
        assert!(
            report
                .exceptions()
                .contains(&"1 large source files grew past 1000 non-blank lines.".to_string()),
            "{html}"
        );
        assert!(html.contains("\">spec</a> holds the intent"), "{html}");
        // Nothing loads from outside the page.
        for attribute in ["src=", "<link", "@import", "url("] {
            assert!(!html.contains(attribute), "{attribute}");
        }

        // The report reads related checks from run state, not from the page's caller.
        let repo = crate::testutil::temp_repo("related-tests-report");
        let run = "T-0000000000000000000000000A";
        let dir = repo.join(".git/adlc-next/runs").join(run);
        std::fs::create_dir_all(&dir).unwrap();
        for (commands, expected) in [
            (
                serde_json::json!([
                    {"verified":false,"count":"unknown"},
                    {"verified":true,"count":"zero"}
                ]),
                Some("Related tests: 1 commands unverified, 1 ran zero tests."),
            ),
            (
                serde_json::json!([{"verified":false,"count":2}]),
                Some("Related tests: 1 commands unverified, 0 ran zero tests."),
            ),
            (serde_json::json!([{"verified":true,"count":3}]), None),
            (serde_json::json!([]), None),
        ] {
            let state = serde_json::json!({
                "run":run, "request":"Synthetic request", "session":"s-1", "open":0,
                "status":"open", "flail":{}, "waiting_for":"agent", "questions":[], "answers":[],
                "relatedTests":{"2":{"commands":commands}}
            });
            std::fs::write(dir.join("state.json"), state.to_string()).unwrap();
            let page = Report::read(&repo, &dir, run, "HEAD").render();
            match expected {
                Some(line) => assert!(page.contains(line), "{page}"),
                None => assert!(!page.contains("Related tests:"), "{page}"),
            }
        }
    }
}
