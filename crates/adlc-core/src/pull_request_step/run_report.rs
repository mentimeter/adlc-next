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
    pub commit_url: Option<String>,
    pub base: Option<String>,
    pub base_url: Option<String>,
    pub spec_url: Option<String>,
    pub pull_url: Option<String>,
    pub issue: Option<(String, Option<String>)>,
    pub scope: Vec<String>,
    /// The ticket or its scope could not be read.
    pub scope_missing: bool,
    pub files: Vec<ChangedFile>,
    /// Whether the diff was read, including an empty diff.
    pub diff_available: bool,
    /// The recorded visual check, when its evidence could be read and validated.
    pub visual: Option<adlc_evidence::visual::VisualEvidence>,
    /// Added registry package versions from supported changed lockfiles, when readable.
    pub added_packages: Option<Vec<crate::advisories::lockfiles::Package>>,
    /// `(id, from, reason)`.
    pub signals: Vec<(String, String, String)>,
    /// `(id, question, answer, by)`.
    pub decisions: Vec<(String, String, String, String)>,
    /// The run's own values of settings and models, from run state (contract §7.2, "Models for
    /// one run", and §12, "Settings for one run").
    pub overrides: Vec<crate::state::RunOverride>,
    /// `(step, result)`, in chain order.
    pub steps: Vec<(String, String)>,
    pub caveats: Vec<String>,
    /// The review findings that the run did not fix, by group.
    pub findings: Option<Value>,
    pub mutants: Vec<Value>,
    /// The advisory note on large source files that the change makes longer.
    pub large_files: Option<adlc_review::large_files::Advisory>,
    /// The machine was under heavy load at the start of a step: a load of at least 1.0 for
    /// each CPU (contract §7.2, "Run conditions"). A note, not an exception.
    pub heavy_load: bool,
}

/// The note on the page when the machine was under heavy load during the run.
pub(crate) const HEAVY_LOAD: &str =
    "⚠️ Your machine was under heavy load during this run. Timings may be slower than usual.";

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

/// Check each supported changed lockfile can be read on both sides before comparing it.
/// `added_packages` treats a failed blob read as an absent file, so distinguish the two here.
fn added_packages(
    top: &Path,
    base: &str,
    commit: &str,
    files: &[ChangedFile],
) -> Option<Vec<crate::advisories::lockfiles::Package>> {
    let lockfiles: Vec<_> = files
        .iter()
        .filter(|file| crate::advisories::lockfiles::kind(&file.path).is_some())
        .collect();
    if lockfiles.is_empty() {
        return None;
    }
    for file in lockfiles {
        for revision in [base, commit] {
            let tree = git(
                top,
                &[
                    "--literal-pathspecs",
                    "ls-tree",
                    "-z",
                    "--full-tree",
                    revision,
                    "--",
                    &file.path,
                ],
            )?;
            let suffix = format!("\t{}", file.path);
            let exists = tree
                .split(|byte| *byte == 0)
                .any(|entry| entry.ends_with(suffix.as_bytes()));
            if exists {
                git(
                    top,
                    &["cat-file", "blob", &format!("{revision}:{}", file.path)],
                )?;
            }
        }
    }
    crate::advisories::added_packages(top, base, commit).ok()
}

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
        let state = crate::state::load_from_dir(dir, run).ok();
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
            scope_missing: true,
            commit_url: commit_url(top, commit),
            pull_url: super::artifacts::open_pull(dir).map(|(_, url)| url),
            issue: state
                .as_ref()
                .and_then(|state| state.named_issue.clone())
                .map(|issue| (issue.reference, issue.url)),
            overrides: state.map(|state| state.overrides).unwrap_or_default(),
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
            report.scope_missing = ticket["scope"]
                .as_array()
                .is_none_or(|scope| scope.iter().any(|item| !item.is_string()));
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
                report.diff_available = true;
                report.files = files
                    .into_iter()
                    .map(|(path, lines)| ChangedFile {
                        planned: planned(&path, &report.scope, &folder),
                        path,
                        lines,
                    })
                    .collect();
                report.added_packages = added_packages(top, &base, commit, &report.files);
            }
            report.base_url = commit_url(top, &base);
            report.base = Some(base);
        }
        for (_, bytes) in adlc_evidence::read_chain(top, run).unwrap_or_default() {
            if let Ok(statement) = serde_json::from_slice::<adlc_evidence::Statement>(&bytes) {
                if report.visual.is_none()
                    && statement.predicate.step == adlc_evidence::visual::VISUAL_EVIDENCE
                {
                    report.visual = statement
                        .predicate
                        .evidence
                        .iter()
                        .find(|entry| entry.name == adlc_evidence::visual::VISUAL_EVIDENCE)
                        .and_then(|entry| adlc_evidence::read_evidence(top, run, entry).ok()?)
                        .and_then(|bytes| {
                            serde_json::from_slice::<adlc_evidence::visual::VisualEvidence>(&bytes)
                                .ok()
                        })
                        .filter(|record| record.shape_problem().is_none());
                }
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
        let entries: Vec<Value> = std::fs::read_to_string(dir.join("log.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        report.heavy_load =
            crate::run_stats::start_loads(dir, &entries, crate::engine::now_millis())
                .into_iter()
                .any(|ratio| ratio >= 1.0);
        report
    }

    /// What is unusual in the run, one line each: an unplanned file, a step that did not pass,
    /// a caveat, a review finding that the run did not fix or that is disputed, and a mutant
    /// that survived. Below `every`, the core publishes the report only when this is not empty.
    pub(crate) fn exceptions(&self) -> Vec<String> {
        let mut out = Vec::new();
        let unplanned = self.files.iter().filter(|f| !f.planned).count();
        if unplanned > 0 && !self.scope_missing {
            out.push(format!(
                "{} changed files are outside the planned scope.",
                number(unplanned as u64)
            ));
        }
        for (step, result) in &self.steps {
            if !result.starts_with("pass") {
                out.push(format!("Step `{step}`: {result}."));
            }
        }
        if !self.caveats.is_empty() {
            out.push(format!("{} caveats.", number(self.caveats.len() as u64)));
        }
        for (key, what) in [("notFixed", "not fixed"), ("disputed", "disputed")] {
            let count = self
                .findings
                .as_ref()
                .and_then(|groups| groups[key].as_array())
                .map_or(0, Vec::len);
            if count > 0 {
                out.push(format!("{} review findings {what}.", number(count as u64)));
            }
        }
        if !self.mutants.is_empty() {
            out.push(format!(
                "{} mutants survived.",
                number(self.mutants.len() as u64)
            ));
        }
        if let Some(large) = &self.large_files {
            out.push(format!(
                "{} large source files grew past {} non-blank lines.",
                number(large.files.len() as u64),
                number(large.limit)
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
            "<header><p class=\"kicker\">Run report</p><h1>{}</h1><p class=\"meta\">Run <code>{}</code> · commit ",
            e(&title),
            e(&self.run)
        );
        let reference = |label: &str, url: Option<&str>| {
            if let Some(url) = url.filter(|url| web_url(url)) {
                format!("<a href=\"{}\">{}</a>", e(url), e(label))
            } else {
                format!("<code>{}</code>", e(label))
            }
        };
        out.push_str(&reference(short(&self.commit), self.commit_url.as_deref()));
        if let Some(base) = &self.base {
            out.push_str(" · base ");
            out.push_str(&reference(short(base), self.base_url.as_deref()));
        }
        if let Some(url) = self.pull_url.as_deref().filter(|url| web_url(url)) {
            let _ = write!(out, " · <a href=\"{}\">pull request</a>", e(url));
        }
        if let Some((issue, url)) = &self.issue {
            out.push_str(" · issue ");
            if let Some(url) = url.as_deref().filter(|url| web_url(url)) {
                let _ = write!(out, "<a href=\"{}\">{}</a>", e(url), e(issue));
            } else {
                let _ = write!(out, "<code>{}</code>", e(issue));
            }
        }
        if let Some(url) = self.spec_url.as_deref().filter(|url| web_url(url)) {
            let _ = write!(out, " · <a href=\"{}\">spec</a>", e(url));
        }
        out.push_str("</p><p class=\"note\">The core wrote this page from the run's records. No model wrote it.</p></header>");

        // The size of the change first, so scope growth shows at a glance.
        let unplanned = self.files.iter().filter(|f| !f.planned).count();
        let (added, deleted) = self.files.iter().fold((0, 0), |(a, d), f| {
            let (fa, fd) = f.lines.unwrap_or((0, 0));
            (a + fa, d + fd)
        });
        let diff_available = self.diff_available || !self.files.is_empty();
        let stat = |value: String| {
            if diff_available {
                value
            } else {
                "Unavailable".into()
            }
        };
        out.push_str("<section class=\"stats\" aria-label=\"Change statistics\">");
        for (label, value, tone) in [
            ("Files changed", stat(number(self.files.len() as u64)), ""),
            (
                "Text lines added",
                stat(format!("+{}", number(added))),
                "add",
            ),
            (
                "Text lines deleted",
                stat(format!("−{}", number(deleted))),
                "del",
            ),
            (
                "Outside the planned scope",
                if self.scope_missing {
                    "Unavailable".into()
                } else {
                    stat(number(unplanned as u64))
                },
                if unplanned > 0 && !self.scope_missing {
                    "warn"
                } else {
                    ""
                },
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

        if self.heavy_load {
            let _ = write!(out, "<p class=\"note\">{}</p>", e(HEAVY_LOAD));
        }
        out.push_str("<section class=\"exceptions-panel\"><h2>What is unusual</h2>");
        let exceptions = self.exceptions();
        if exceptions.is_empty() {
            out.push_str("<p class=\"muted\">No exceptions recorded in the available data.</p>");
        } else {
            out.push_str("<ul class=\"exceptions\">");
            for line in &exceptions {
                let _ = write!(out, "<li>{}</li>", e(line));
            }
            out.push_str("</ul>");
        }
        match self.spec_url.as_deref().filter(|url| web_url(url)) {
            Some(url) => {
                let _ = write!(
                    out,
                    "<p class=\"muted\">The <a href=\"{}\">spec</a> holds the intent, the done-when checks and the scope.</p>",
                    e(url)
                );
            }
            None => out.push_str("<p class=\"muted\">Spec link unavailable.</p>"),
        }
        out.push_str("</section>");

        out.push_str("<section><div class=\"section-heading\"><div><p class=\"eyebrow\">Recorded evidence</p><h2>Visual evidence</h2></div></div>");
        if let Some(visual) = &self.visual {
            if visual.shots.is_empty() {
                out.push_str("<p class=\"muted\">The visual check recorded no shots.</p>");
            } else {
                out.push_str("<div class=\"shot-grid\">");
                for shot in &visual.shots {
                    use adlc_evidence::visual::ShotOutcome;
                    let (outcome, tone) = match shot.outcome {
                        ShotOutcome::Same => ("same", "ok"),
                        ShotOutcome::Changed => ("changed", "warn"),
                        ShotOutcome::Added => ("added", "warn"),
                        ShotOutcome::Removed => ("removed", "warn"),
                        ShotOutcome::Flaky => ("flaky", "warn"),
                    };
                    let _ = write!(
                        out,
                        "<article class=\"shot\"><div><code>{}</code> <span class=\"badge {tone}\">{outcome}</span></div>",
                        e(&shot.name)
                    );
                    match shot.changed_pixels {
                        Some(pixels) => {
                            let _ = write!(out, "<p>{} changed pixels</p>", number(pixels));
                        }
                        None => out.push_str("<p>Changed pixels unavailable</p>"),
                    }
                    let (base, head) = visual.shot_links(shot);
                    for (label, link) in [("base image", base), ("head image", head)] {
                        if let Some(url) = link.as_deref().filter(|url| web_url(url)) {
                            let _ = write!(out, "<a href=\"{}\">{label}</a> ", e(url));
                        }
                    }
                    out.push_str("</article>");
                }
                out.push_str("</div><p class=\"note\">Image links are shown when they are available in the record. Flaky shots are warnings.</p>");
            }
        } else {
            out.push_str("<p class=\"muted\">Visual evidence unavailable. No readable visual-check record was found.</p>");
        }
        out.push_str("</section>");

        out.push_str(
            "<section><p class=\"eyebrow\">Certificate chain</p><h2>Validation overview</h2>",
        );
        if self.steps.is_empty() {
            out.push_str("<p class=\"muted\">Validation unavailable: the certificate holds no readable statement.</p>");
        } else {
            let passed = self
                .steps
                .iter()
                .filter(|(_, result)| result.starts_with("pass"))
                .count();
            let failed = self
                .steps
                .iter()
                .filter(|(_, result)| result == "fail")
                .count();
            let other = self.steps.len() - passed - failed;
            let _ = write!(
                out,
                "<div class=\"validation-summary\"><span><strong>{}</strong> pass</span><span><strong>{}</strong> fail</span><span><strong>{}</strong> other</span></div><p class=\"note\">Statement results, not individual test or check counts.</p>",
                number(passed as u64),
                number(failed as u64),
                number(other as u64)
            );
            out.push_str("<h3>Steps</h3><ol class=\"steps\">");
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

        out.push_str("<section><details class=\"package-summary\"><summary>Changed packages and dependencies</summary><div class=\"details-body\"><p class=\"muted\">Changed workspace packages and dependency relationships are unavailable in this report.</p>");
        if let Some(packages) = &self.added_packages {
            out.push_str("<h3>Added registry package versions</h3><p class=\"note\">From changed Cargo, npm, pnpm and yarn lockfiles. This includes version changes and transitive packages; path, git, link and workspace entries are excluded.</p>");
            if packages.is_empty() {
                out.push_str("<p class=\"muted\">No added registry package versions found in the supported changed lockfiles.</p>");
            } else {
                out.push_str("<ul class=\"package-list\">");
                for package in packages {
                    let _ = write!(
                        out,
                        "<li><span class=\"badge warn\">added version</span> <code>{}</code> <strong>{}</strong> <span class=\"muted\">{}</span></li>",
                        e(&package.name),
                        e(&package.version),
                        e(package.ecosystem.osv())
                    );
                }
                out.push_str("</ul>");
            }
        } else {
            out.push_str("<p class=\"muted\">Added registry package versions unavailable: no readable supported changed lockfile was compared.</p>");
        }
        out.push_str("</div></details></section>");

        out.push_str("<section><h2>Files changed</h2>");
        if self.scope_missing {
            out.push_str("<p class=\"muted\">Planned scope unavailable.</p>");
        } else if !self.scope.is_empty() {
            out.push_str("<p class=\"muted\">Planned scope: ");
            let scope: Vec<String> = self
                .scope
                .iter()
                .map(|s| format!("<code>{}</code>", e(s)))
                .collect();
            out.push_str(&scope.join(", "));
            out.push_str("</p>");
        }
        if !diff_available {
            out.push_str(
                "<p class=\"muted\">Changed files unavailable: the diff could not be read.</p>",
            );
        } else if self.files.is_empty() {
            out.push_str("<p class=\"muted\">No changed files.</p>");
        } else {
            out.push_str("<div class=\"table\"><table><thead><tr><th>File</th><th class=\"num\">Added</th><th class=\"num\">Deleted</th><th>Plan</th></tr></thead><tbody>");
            let mut files: Vec<&ChangedFile> = self.files.iter().collect();
            // Unplanned files first, then by path.
            files.sort_by(|a, b| a.planned.cmp(&b.planned).then(a.path.cmp(&b.path)));
            for file in files.iter().take(MAX_FILES) {
                let (a, d) = match file.lines {
                    Some((a, d)) => (format!("+{}", number(a)), format!("−{}", number(d))),
                    None => ("binary".into(), String::new()),
                };
                let (plan, class) = if file.planned {
                    ("<span class=\"badge\">planned</span>", "planned")
                } else if self.scope_missing {
                    ("<span class=\"badge\">unavailable</span>", "unknown")
                } else {
                    ("<span class=\"badge warn\">unplanned</span>", "unplanned")
                };
                let _ = write!(
                    out,
                    "<tr class=\"{}\"><td><code>{}</code></td><td class=\"num add\">{}</td><td class=\"num del\">{}</td><td>{plan}</td></tr>",
                    class,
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
                    number((files.len() - MAX_FILES) as u64)
                );
            }
        }
        out.push_str("</section>");

        out.push_str("<section><h2>Signals</h2>");
        if self.signals.is_empty() {
            out.push_str("<p class=\"muted\">No signals recorded in the available data.</p>");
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

        if !self.overrides.is_empty() {
            out.push_str("<section><h2>Settings for this run</h2><div class=\"table\"><table><thead><tr><th>Setting</th><th>Value</th><th>Asked as</th><th>Step</th></tr></thead><tbody>");
            for o in &self.overrides {
                let asked = match (&o.quote, o.source.as_str()) {
                    (Some(quote), _) => format!("“{quote}”"),
                    (None, "flag") => "--set".to_string(),
                    (None, source) => source.to_string(),
                };
                let _ = write!(
                    out,
                    "<tr><td><code>{}</code></td><td><code>{}</code></td><td>{}</td><td>{}</td></tr>",
                    e(&o.key),
                    e(&o.value),
                    e(&asked),
                    e(&o.step)
                );
            }
            out.push_str("</tbody></table></div></section>");
        }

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
                number(large.limit)
            );
            for file in &large.files {
                let _ = write!(
                    out,
                    "<li><code>{}</code> — {} → {} non-blank lines</li>",
                    e(&file.path),
                    number(file.before),
                    number(file.after)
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

fn commit_url(top: &Path, commit: &str) -> Option<String> {
    if !super::valid_commit(commit) {
        return None;
    }
    let blob = super::blob_url(top, commit, "")?;
    let repository = blob.strip_suffix(&format!("/blob/{commit}/"))?;
    Some(format!("{repository}/commit/{commit}"))
}

fn web_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn number(value: u64) -> String {
    let digits = value.to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            formatted.push(',');
        }
        formatted.push(digit);
    }
    formatted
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

const STYLE: &str = r#"
:root{color-scheme:light dark;--bg:#fff;--fg:#1f2328;--muted:#59636e;--line:#d1d9e0;--card:#f6f8fa;--add:#1a7f37;--del:#cf222e;--warn:#9a6700;--warnbg:#fff8c5;--ok:#1a7f37;--link:#0969da}
@media (prefers-color-scheme:dark){:root{--bg:#0d1117;--fg:#e6edf3;--muted:#9198a1;--line:#3d444d;--card:#151b23;--add:#3fb950;--del:#f85149;--warn:#d29922;--warnbg:#2e2512;--ok:#3fb950;--link:#58a6ff}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI",Helvetica,Arial,sans-serif}main{max-width:960px;margin:0 auto;padding:32px 20px 64px}header{padding-bottom:12px}h1{font-size:1.7em;line-height:1.2;margin:.25em 0 .45em;overflow-wrap:anywhere}h2{font-size:1.15em;margin:.2em 0 .7em}h3{font-size:1em;margin:1.2em 0 .4em}section:not(.stats){margin-top:28px}code{font:12.5px ui-monospace,SFMono-Regular,Menlo,monospace;background:var(--card);padding:.1em .35em;border-radius:6px;overflow-wrap:anywhere}a{color:var(--link)}.kicker,.eyebrow{margin:0;color:var(--muted);font-size:.75em;font-weight:600;text-transform:uppercase;letter-spacing:.08em}.meta,.muted,.note{color:var(--muted)}.meta{overflow-wrap:anywhere}.note{font-size:.85em}.stats{display:flex;flex-wrap:wrap;gap:8px 24px;border-block:1px solid var(--line);padding:12px 0}.stat{display:flex;gap:7px;align-items:baseline;font-size:.84em}.stat span{color:var(--muted)}.stat strong{font-size:1em;font-variant-numeric:tabular-nums}.stat.add strong,.add{color:var(--add)}.stat.del strong,.del{color:var(--del)}.stat.warn strong{color:var(--warn)}.exceptions-panel{border:1px solid var(--line);border-left:3px solid var(--warn);border-radius:8px;padding:16px 18px;background:var(--card)}.exceptions-panel h2{margin-top:0}.exceptions{padding-left:1.3em}.shot-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,210px),1fr));gap:10px}.shot{border:1px solid var(--line);border-radius:8px;padding:14px;background:var(--card);min-width:0}.shot p{font-variant-numeric:tabular-nums;margin:.7em 0;color:var(--muted);font-size:.9em}.shot a{font-size:.85em;margin-right:8px}.validation-summary{display:flex;flex-wrap:wrap;gap:8px}.validation-summary span{border:1px solid var(--line);border-radius:6px;background:var(--card);padding:6px 12px;font-size:.9em}.validation-summary strong{font-variant-numeric:tabular-nums}.package-summary{border:1px solid var(--line);border-radius:8px}.package-summary summary{cursor:pointer;font-weight:600;padding:14px 16px}.details-body{border-top:1px solid var(--line);padding:0 16px 12px}.package-list li{margin:.4em 0}.table{overflow-x:auto}table{border-collapse:collapse;width:100%;font-size:.92em}th,td{text-align:left;padding:6px 8px;border-bottom:1px solid var(--line);vertical-align:top}.num{text-align:right;white-space:nowrap;font-variant-numeric:tabular-nums}tr.unplanned td{background:var(--warnbg)}.badge{display:inline-block;font-size:.75em;padding:.05em .55em;border:1px solid var(--line);border-radius:2em;color:var(--muted)}.badge.warn{color:var(--warn);border-color:var(--warn)}.badge.ok{color:var(--ok);border-color:var(--ok)}.badge.bad{color:var(--del);border-color:var(--del)}ol.steps{padding-left:1.4em}ol.steps li{margin:.35em 0}@media (max-width:480px){main{padding:22px 16px 48px}.stats{gap:8px 16px}}@media (prefers-reduced-motion:reduce){*,*::before,*::after{animation:none!important;transition:none!important}}
"#;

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
            overrides: vec![
                crate::state::RunOverride {
                    key: "questions.level".into(),
                    value: "every-choice".into(),
                    source: "owner".into(),
                    quote: Some(hostile.into()),
                    step: "start".into(),
                },
                crate::state::RunOverride {
                    key: "pullRequest.draft".into(),
                    value: "true".into(),
                    source: "flag".into(),
                    quote: None,
                    step: "build".into(),
                },
            ],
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
                .contains(&"1 large source files grew past 1,000 non-blank lines.".to_string()),
            "{html}"
        );
        assert!(html.contains("\">spec</a> holds the intent"), "{html}");
        // The run's own settings show with the owner's words, or the flag that set them.
        assert!(
            html.contains("<td><code>questions.level</code></td><td><code>every-choice</code></td><td>“&lt;script&gt;"),
            "{html}"
        );
        assert!(
            html.contains("<td><code>pullRequest.draft</code></td><td><code>true</code></td><td>--set</td><td>build</td>"),
            "{html}"
        );
        // Nothing loads from outside the page.
        for attribute in ["src=", "<link", "@import", "url("] {
            assert!(!html.contains(attribute), "{attribute}");
        }
        assert_eq!(html, report.render(), "rendering must be deterministic");

        for (value, expected) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1,000"),
            (1_234_567, "1,234,567"),
            (u64::MAX, "18,446,744,073,709,551,615"),
        ] {
            assert_eq!(number(value), expected);
        }
        let empty = Report::default().render();
        assert!(empty.contains("Changed files unavailable"));
        assert!(empty.contains("Validation unavailable"));
        assert!(empty.contains("Visual evidence unavailable"));
        assert!(empty.contains("Added registry package versions unavailable"));
        assert!(!empty.contains("every step passed"));
        assert!(!empty.contains("No changed files."));
        let empty_diff = Report {
            diff_available: true,
            ..Report::default()
        }
        .render();
        assert!(empty_diff.contains("No changed files."));

        let mut detailed = report.clone();
        detailed.commit_url = Some("https://example.com/commit/123".into());
        detailed.base = Some("b".repeat(40));
        detailed.base_url = Some("https://example.com/commit/base".into());
        detailed.pull_url = Some("https://example.com/pull/1".into());
        detailed.issue = Some((hostile.into(), Some("https://example.com/issue/1".into())));
        detailed.files[0].lines = Some((1_234, 5_678));
        detailed
            .steps
            .push(("visual-check".into(), "not run".into()));
        detailed.steps.push(("review".into(), "fail".into()));
        detailed.added_packages = Some(vec![crate::advisories::lockfiles::Package {
            ecosystem: crate::advisories::lockfiles::Ecosystem::Npm,
            name: hostile.into(),
            version: "1.2.3".into(),
        }]);
        detailed.visual = Some(adlc_evidence::visual::VisualEvidence {
            schema: adlc_evidence::visual::VISUAL_SCHEMA.into(),
            rung: "preview".into(),
            tree: "a".repeat(40),
            retakes: 1,
            tolerance: adlc_evidence::visual::Tolerance {
                pixels: 0,
                channel: 0,
            },
            shots: vec![adlc_evidence::visual::Shot {
                name: hostile.into(),
                outcome: adlc_evidence::visual::ShotOutcome::Changed,
                changed_pixels: Some(1234),
                base: vec![],
                head: vec![],
            }],
            links: None,
        });
        let html = detailed.render();
        for expected in [
            "<strong>+1,274</strong>",
            "−5,678",
            "1,234 changed pixels",
            "<strong>2</strong> pass",
            "<strong>1</strong> fail",
            "<strong>1</strong> other",
            "added version",
            "href=\"https://example.com/commit/123\"",
            "href=\"https://example.com/commit/base\"",
            "href=\"https://example.com/pull/1\"",
            "href=\"https://example.com/issue/1\"",
        ] {
            assert!(html.contains(expected), "missing {expected}: {html}");
        }
        assert!(!html.contains("<script"));
        detailed.commit_url = Some("javascript:alert(1)".into());
        detailed.issue = Some(("ISSUE-1".into(), Some("javascript:alert(1)".into())));
        let html = detailed.render();
        assert!(!html.contains("href=\"javascript:"));
        assert!(html.contains("issue <code>ISSUE-1</code>"));

        let missing_scope = Report {
            scope_missing: true,
            ..report.clone()
        };
        let html = missing_scope.render();
        assert!(html.contains("Planned scope unavailable"));
        assert!(html.contains("class=\"unknown\""));
        assert!(!html.contains("changed files are outside the planned scope"));
        assert!(
            !missing_scope
                .exceptions()
                .iter()
                .any(|line| line.contains("outside the planned scope"))
        );

        let repo = crate::testutil::temp_repo("report-lockfiles");
        let command = |args: &[&str]| crate::testutil::git(&repo, args).unwrap();
        std::fs::write(repo.join("readme.txt"), "base").unwrap();
        command(&["add", "."]);
        command(&["commit", "-m", "base"]);
        let base = command(&["rev-parse", "HEAD"]).trim().to_owned();
        std::fs::create_dir(repo.join("web")).unwrap();
        std::fs::write(
            repo.join("web/package-lock.json"),
            r#"{"lockfileVersion":1,"dependencies":{"widget":{"version":"2.0.0"}}}"#,
        )
        .unwrap();
        command(&["add", "."]);
        command(&["commit", "-m", "add lockfile"]);
        let head = command(&["rev-parse", "HEAD"]).trim().to_owned();
        let files = vec![ChangedFile {
            path: "web/package-lock.json".into(),
            lines: Some((1, 0)),
            planned: true,
        }];
        let packages = added_packages(&repo, &base, &head, &files).unwrap();
        assert_eq!(packages.len(), 1);
        assert_eq!(
            (&*packages[0].name, &*packages[0].version),
            ("widget", "2.0.0")
        );
        assert!(added_packages(&repo, "missing", &head, &files).is_none());
        assert!(added_packages(&repo, &base, &head, &[]).is_none());
        std::fs::write(repo.join("web/package-lock.json"), "not json").unwrap();
        command(&["add", "."]);
        command(&["commit", "-m", "bad lockfile"]);
        let broken = command(&["rev-parse", "HEAD"]).trim().to_owned();
        assert!(added_packages(&repo, &base, &broken, &files).is_none());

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

    #[test]
    fn heavy_load_at_a_step_start_shows_a_note_and_publishes_nothing_alone() {
        use crate::settings::ArtifactsLevel;
        use serde_json::json;
        let repo = crate::testutil::temp_repo("run-report-load");
        let run = "T-0000000000000000000000000B";
        let dir = repo.join(".git/adlc-next/runs").join(run);
        std::fs::create_dir_all(&dir).unwrap();
        let line = |ts: u64, op: &str, step: Option<&str>| match step {
            Some(step) => {
                json!({"ts":ts,"request":{"op":op},"reply":{"ok":true,"step":step},"ms":1})
            }
            None => {
                json!({"ts":ts,"request":{"op":op},"reply":{"ok":true,"status":"finished"},"ms":1})
            }
        };
        let first = vec![
            line(1000, "start", Some("build")),
            line(2000, "done", Some("review")),
            line(3000, "done", None),
        ];
        let mut with_round = first.clone();
        with_round.extend([
            json!({"ts":4000,"event":"feedback-round","source":"chat","round":1,"items":["R1"]}),
            line(4100, "next", Some("build")),
            line(5000, "done", Some("review")),
            line(6000, "done", None),
        ]);
        let sample = |ts: u64, step: &str, load: f64| json!({"ts":ts,"op":"start","step":step,"load1":load,"cpus":4});
        for (name, log, host, heavy) in [
            (
                "a ratio of 0.95",
                &first,
                vec![sample(1000, "build", 3.8)],
                false,
            ),
            (
                "a ratio of 1.0",
                &first,
                vec![sample(2000, "review", 4.0)],
                true,
            ),
            ("a missing sample", &first, vec![], false),
            (
                "high load only in a feedback round",
                &with_round,
                vec![sample(1000, "build", 0.4), sample(4100, "build", 8.0)],
                true,
            ),
        ] {
            let text = |lines: &[serde_json::Value]| -> String {
                lines.iter().map(|line| format!("{line}\n")).collect()
            };
            std::fs::write(dir.join("log.jsonl"), text(log)).unwrap();
            std::fs::write(dir.join(crate::host_load::FILE), text(&host)).unwrap();
            let report = Report::read(&repo, &dir, run, "HEAD");
            assert_eq!(report.heavy_load, heavy, "{name}");
            assert_eq!(
                report.render().contains(&escape(HEAVY_LOAD)),
                heavy,
                "{name}"
            );
            // The note is not an exception, so it alone publishes nothing below `every`.
            assert!(report.exceptions().is_empty(), "{name}");
            for (level, publish) in [
                (ArtifactsLevel::Complex, false),
                (ArtifactsLevel::Most, false),
                (ArtifactsLevel::Every, true),
            ] {
                assert_eq!(
                    super::super::artifacts::wants_run_report(level, &report),
                    publish,
                    "{name}"
                );
            }
        }
    }
}
