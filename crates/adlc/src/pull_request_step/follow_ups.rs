//! The sections that ADLC writes into the description for the review findings that the run
//! does not fix (contract §6, "`pull-request`: the follow-up sections").
//!
//! The agent never writes them. A finding's text is a reviewer's, so ADLC puts it on one
//! line with the markup escaped. The description check does not count these sections against any
//! length rule.

use super::footer_summary::Shortened;
use adlc_review::{
    findings::Severity,
    state::{Group, Unfixed},
};
use std::{collections::BTreeMap, path::Path};

/// The most characters of a finding's path in a link label.
const MAX_PATH_CHARS: usize = 120;
/// The most bytes of a diff that ADLC reads to move one line.
const MAX_DIFF_BYTES: usize = 1 << 20;
/// The note on a follow-up that the reopen cap left in the final round.
pub(crate) const FINAL_ROUND_NOTE: &str = "Found in the final round; no reviewer checked a fix.";
/// The file types that GitHub renders. A link to one needs `?plain=1` to show its lines.
const RENDERED: &[&str] = &["md", "rst", "adoc", "ipynb", "svg", "csv"];

/// Severities in the order of a group summary.
const SUMMARY_ORDER: [Severity; 4] = [
    Severity::Critical,
    Severity::High,
    Severity::Medium,
    Severity::Low,
];

/// The heading title of each group's section.
pub(crate) fn title(group: Group) -> &'static str {
    match group {
        Group::NotFixed => "ADLC: not fixed",
        Group::Disputed => "ADLC: disputed",
        Group::FollowUp => "ADLC follow-ups",
    }
}

/// The heading title of the section of design changes that the owner decides. It comes before
/// every group's section (contract §6, "Review: design changes").
pub(crate) const DECISION_TITLE: &str = "ADLC: needs your decision";

/// The heading title of the ADLC block, the last part of the footer (contract §6,
/// "`pull-request`: the ADLC block").
pub(crate) const ADLC_TITLE: &str = "ADLC";

/// The titles of ADLC's sections, in the order that the footer shows them. The follow-ups
/// title is the title of an earlier footer's section and of the folded follow-ups.
pub(crate) fn titles() -> [&'static str; 5] {
    [
        DECISION_TITLE,
        title(Group::NotFixed),
        title(Group::Disputed),
        title(Group::FollowUp),
        ADLC_TITLE,
    ]
}

/// The summary title of the folded group under ADLC's heading `heading`.
pub(crate) fn folded_title(heading: &'static str) -> &'static str {
    if heading == ADLC_TITLE {
        title(Group::FollowUp)
    } else {
        heading
    }
}

/// Whether a heading title is the title of one of ADLC's sections.
pub(crate) fn is_title(heading: &str) -> bool {
    let key = super::body::heading_key(heading);
    titles()
        .into_iter()
        .any(|title| super::body::heading_key(title) == key)
}

/// `path` with each byte but an unreserved one or `/` as `%XX`.
pub(crate) fn percent_path(path: &str) -> String {
    let mut out = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Whether the blob URL of `path` needs `?plain=1` to show a line.
pub(crate) fn rendered(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        RENDERED
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// A repository path that is safe to put in a link: relative, with no `.` or `..` part.
fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Untrusted reviewer text on one line: control characters and white space become one space, a
/// backtick becomes an apostrophe, and the text is cut to `max` characters.
pub(crate) fn one_line(text: &str, max: usize) -> String {
    let words = text
        .chars()
        .map(|ch| match ch {
            '`' => '\'',
            ch if ch.is_control() || ch.is_whitespace() => ' ',
            ch => ch,
        })
        .collect::<String>();
    let joined = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= max {
        return joined;
    }
    let mut cut: String = joined.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// Normalize reviewer text to one line without cutting it or changing its punctuation.
fn full_line(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_control() || ch.is_whitespace() {
                ' '
            } else {
                ch
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `text` as plain Markdown text: no link, emphasis, table cell or HTML.
pub(crate) fn plain(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '\\' | '`' | '*' | '_' | '[' | ']' | '~' | '|' => {
                out.push('\\');
                out.push(ch);
            }
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            ch => out.push(ch),
        }
    }
    out
}

/// A link label: plain text without brackets, so it cannot end the label.
fn label(text: &str) -> String {
    plain(&text.replace(['[', ']'], ""))
}

/// The hunks `(old start, old count, new start, new count)` of a zero-context diff.
fn hunks(diff: &str) -> Vec<(u32, u32, u32, u32)> {
    let number = |text: &str| {
        let (start, count) = text.split_once(',').unwrap_or((text, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    diff.lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("@@ -")?;
            let (old, rest) = rest.split_once(" +")?;
            let (new, _) = rest.split_once(" @@")?;
            let ((a, b), (c, d)) = (number(old)?, number(new)?);
            Some((a, b, c, d))
        })
        .collect()
}

/// The new number of old line `line`, or `None` when a hunk changed it.
fn map_line(hunks: &[(u32, u32, u32, u32)], line: u32) -> Option<u32> {
    let mut shift = 0_i64;
    for &(start, old, _, new) in hunks {
        if old == 0 {
            // An insertion goes after old line `start`.
            if line <= start {
                break;
            }
        } else if line < start {
            break;
        } else if line < start + old {
            return None;
        }
        shift += i64::from(new) - i64::from(old);
    }
    u32::try_from(i64::from(line) + shift)
        .ok()
        .filter(|mapped| *mapped >= 1)
}

/// Where a finding's line is at the certified commit.
#[derive(Debug, PartialEq, Eq)]
enum Place {
    /// The line, after it moved to match the certified commit.
    Line(u32),
    /// The file is there, but ADLC could not move the line.
    File,
    /// The file is not in the certified commit.
    Missing,
}

fn has(top: &Path, rev: &str, path: &str) -> bool {
    super::commit_has(top, rev, path)
}

/// The zero-context diff of `path` from the tree `tree` to `commit`.
fn diff(top: &Path, tree: &str, commit: &str, path: &str) -> Option<String> {
    let mut command = adlc_evidence::git_read_command(top).ok()?;
    command
        .args([
            "--literal-pathspecs",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--unified=0",
            tree,
            commit,
            "--",
            path,
        ])
        .stdin(std::process::Stdio::null());
    let output = adlc_evidence::git_output_limited(&mut command, &[], MAX_DIFF_BYTES).ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn locate(top: &Path, commit: &str, entry: &Unfixed) -> Place {
    let path = entry.finding.path.as_str();
    if !safe_path(path) || !has(top, commit, path) {
        return Place::Missing;
    }
    let Some(tree) = entry.tree.as_deref() else {
        return Place::File;
    };
    if !adlc_evidence::object_id(tree) || !has(top, tree, path) {
        return Place::File;
    }
    let Some(text) = diff(top, tree, commit, path) else {
        return Place::File;
    };
    if text.trim().is_empty() {
        return Place::Line(entry.finding.line);
    }
    // A diff with no hunk, such as a change of a binary file, moves nothing.
    match map_line(&hunks(&text), entry.finding.line) {
        Some(line) if text.contains("\n@@ ") || text.starts_with("@@ ") => Place::Line(line),
        _ => Place::File,
    }
}

/// The permalink of `path` at `commit`, with `line` when it has one.
fn permalink(top: &Path, commit: &str, path: &str, line: Option<u32>) -> Option<String> {
    let base = super::blob_url(top, commit, path)?;
    Some(match line {
        Some(line) if rendered(path) => format!("{base}?plain=1#L{line}"),
        Some(line) => format!("{base}#L{line}"),
        None => base,
    })
}

/// Where a finding points at the certified commit: the text to show, its permalink when the
/// host has one, and a note when the line could not follow the code.
pub(crate) struct Located {
    /// `path:line`, or `path` when the link names the file only. Not escaped.
    pub(crate) label: String,
    /// The label with the file name in place of the path, such as `a.rs:3`. A link shows it,
    /// as the link holds the path. Not escaped.
    pub(crate) name: String,
    pub(crate) url: Option<String>,
    /// Text after the label, such as ` (not in the certified commit)`. Not escaped.
    pub(crate) note: String,
}

/// Where `entry` points at `certified`.
pub(crate) fn located(top: &Path, certified: Option<&str>, entry: &Unfixed) -> Located {
    let finding = &entry.finding;
    let shown = one_line(&finding.path, MAX_PATH_CHARS);
    let file = shown.rsplit('/').next().unwrap_or(&shown).to_owned();
    let place = certified.map(|commit| locate(top, commit, entry));
    let target = |line: Option<u32>| {
        certified.and_then(|commit| permalink(top, commit, &finding.path, line))
    };
    let at_line = |note: &str| Located {
        label: format!("{shown}:{}", finding.line),
        name: format!("{file}:{}", finding.line),
        url: None,
        note: note.to_owned(),
    };
    match place {
        Some(Place::Line(line)) => Located {
            label: format!("{shown}:{line}"),
            name: format!("{file}:{line}"),
            url: target(Some(line)),
            note: String::new(),
        },
        Some(Place::File) => match target(None) {
            Some(url) => Located {
                label: shown.clone(),
                name: file.clone(),
                url: Some(url),
                note: format!(
                    " (line {} when reviewed; the code changed since)",
                    finding.line
                ),
            },
            None => at_line(""),
        },
        Some(Place::Missing) => at_line(" (not in the certified commit)"),
        None => at_line(""),
    }
}

/// `located` as Markdown: a link when it has one, else plain text.
fn located_markdown(located: &Located) -> String {
    match &located.url {
        Some(url) => format!("[{}]({url}){}", label(&located.label), plain(&located.note)),
        None => format!("{}{}", plain(&located.label), plain(&located.note)),
    }
}

/// `located` as a list entry shows it: a link labelled with the file name when it has one,
/// else the plain path.
fn located_list(located: &Located) -> String {
    match &located.url {
        Some(url) => format!("[{}]({url}){}", label(&located.name), plain(&located.note)),
        None => format!("{}{}", plain(&located.label), plain(&located.note)),
    }
}

/// One design change: `- **R1** (🔴 high) [path:line](permalink): text Reason: reason`.
fn decision_line(
    top: &Path,
    certified: Option<&str>,
    entry: &Unfixed,
    summary: Option<&Shortened>,
) -> String {
    let finding = &entry.finding;
    let severity = crate::review_findings::severity_label(finding.severity);
    let at = located_markdown(&located(top, certified, entry));
    let (text, reason) = summary.map_or(
        (finding.text.as_str(), entry.reason.as_deref()),
        |summary| (summary.text.as_str(), summary.reason.as_deref()),
    );
    let reason = reason.map_or_else(String::new, |reason| {
        format!(" Reason: {}", plain(&full_line(reason)))
    });
    format!(
        "- **{}** ({severity}) {at}: {}{reason}",
        entry.id,
        plain(&full_line(text))
    )
}

/// The entries of one section, each with its step.
type Entries = Vec<(&'static str, Unfixed)>;

/// The order key of a finding id: its letters, then its number, so `R2` comes before `R10`.
fn id_key(id: &str) -> (&str, u64, &str) {
    let digits = id.find(|ch: char| ch.is_ascii_digit()).unwrap_or(id.len());
    let (letters, number) = id.split_at(digits);
    (letters, number.parse().unwrap_or(u64::MAX), id)
}

/// `entries` with the highest severity first, then in id order.
fn by_severity(mut entries: Entries) -> Entries {
    entries.sort_by(|(_, a), (_, b)| {
        b.finding
            .severity
            .cmp(&a.finding.severity)
            .then_with(|| id_key(&a.id).cmp(&id_key(&b.id)))
    });
    entries
}

/// The open items that the follow-ups list holds: the follow-ups and the not-fixed findings
/// that are not design changes, highest severity first, then in id order (contract §6,
/// "`pull-request`: the follow-up sections").
pub(crate) fn follow_up_entries(groups: &[(Group, Vec<(&'static str, Unfixed)>)]) -> Entries {
    by_severity(
        groups
            .iter()
            .filter(|(group, _)| matches!(group, Group::NotFixed | Group::FollowUp))
            .flat_map(|(_, entries)| entries.iter())
            .filter(|(_, entry)| entry.decision.is_none())
            .cloned()
            .collect(),
    )
}

/// The start of the fold line under a finding's card.
pub(super) const CARD_FOLD_OPEN: &str = "<details><summary>Full reviewer text</summary>";

/// `text` as HTML text: only `&`, `<` and `>` are escaped, so it shows as written.
fn html_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The entries of a list, each as a card: a top line, then one nested line for each short field
/// and a folded line with the full text:
///
/// ```markdown
/// - **R7** (🟠 medium): [Chart.tsx:102](permalink)
///     - **Problem:** One plain sentence.
///     - **Why it matters:** One plain sentence.
///     - **Fix:** One plain sentence.
///     <details><summary>Full reviewer text</summary>Finding text.</details>
/// ```
///
/// A finding from before the short fields has a best-effort problem line only. `compact` drops
/// the nested lines of a low entry, and the folded full text of the others, and uses the
/// shortened text of a finding that has no short fields. Ends with the notice of a compact
/// list.
fn list(
    top: &Path,
    certified: Option<&str>,
    entries: &Entries,
    compact: Option<(&str, &BTreeMap<String, Shortened>)>,
) -> String {
    let mut out = String::new();
    let mut omitted = false;
    let mut shortened = false;
    for (_, entry) in entries {
        let finding = &entry.finding;
        let severity = crate::review_findings::severity_label(finding.severity);
        let at = located_list(&located(top, certified, entry));
        let top_note = if entry.found_in_final_round {
            format!(" ({FINAL_ROUND_NOTE})")
        } else {
            String::new()
        };
        out.push_str(&format!(
            "- **{}** ({severity}): {at}{top_note}\n",
            entry.id
        ));
        if compact.is_some() && finding.severity == Severity::Low {
            omitted = true;
            continue;
        }
        let summary = compact.and_then(|(_, summaries)| summaries.get(&entry.id));
        let problem = match summary {
            Some(summary) if finding.problem.is_none() => {
                shortened = true;
                summary.text.clone()
            }
            _ => crate::review_findings::card_problem(finding),
        };
        out.push_str(&format!(
            "    - **Problem:** {}\n",
            plain(&full_line(&problem))
        ));
        for (name, text) in [("Why it matters", &finding.impact), ("Fix", &finding.fix)] {
            if let Some(text) = text {
                out.push_str(&format!("    - **{name}:** {}\n", plain(&full_line(text))));
            }
        }
        let reason = match summary {
            Some(summary) => summary.reason.as_deref(),
            None => entry.reason.as_deref(),
        };
        if let Some(reason) = reason {
            out.push_str(&format!(
                "    - **Reason:** {}\n",
                plain(&full_line(reason))
            ));
        }
        if compact.is_some() {
            shortened = true;
        } else {
            out.push_str(&format!(
                "    {CARD_FOLD_OPEN}{}</details>\n",
                html_text(&full_line(&finding.text))
            ));
        }
    }
    out.push_str(&compact_notice(compact, omitted, shortened));
    out
}

/// The notice after a compact list, with a blank line before it, or empty.
fn compact_notice(
    compact: Option<(&str, &BTreeMap<String, Shortened>)>,
    omitted: bool,
    shortened: bool,
) -> String {
    let Some((record, _)) = compact else {
        return String::new();
    };
    let notice = match (omitted, shortened) {
        (true, true) => "Low finding text is omitted. Other findings are shortened.",
        (true, false) => "Low finding text is omitted.",
        (false, true) => "Findings are shortened.",
        (false, false) => return String::new(),
    };
    format!("\n{notice} See {record} for the full text.\n")
}

/// The lines under a design change's entry: the approved words, what the code does, the fix
/// that it needs and what that fix commits to. The verifier wrote all but the approved words,
/// which ADLC matched in the approved plan.
fn decision_lines(entry: &Unfixed) -> String {
    let Some(decision) = &entry.decision else {
        return String::new();
    };
    let mut lines: String = [
        ("Approved", &decision.approved),
        ("Observed", &decision.observed),
        ("Remedy", &decision.remedy),
        ("Consequence", &decision.consequence),
    ]
    .into_iter()
    .map(|(name, text)| format!("  - {name}: {}\n", plain(&full_line(text))))
    .collect();
    if let Some(round) = entry.kept_in_round {
        lines.push_str(&format!(
            "  - Kept by the owner in feedback round {round}.\n"
        ));
    }
    lines
}

/// The hint for the Appendix checks that changed after the plan approval: the owner's three
/// choices (contract §4, "Appendix checks at build").
const CHECK_HINT: &str = "To keep a changed check as it is now, mark the pull request ready. To make it part of the plan, approve a revised plan. To build with the approved checks, start a new run.";

/// The hint for the Appendix checks that ADLC could not compare with the approved plan.
const COMPARE_FAILED_HINT: &str = "To compare the checks again, call `next`. To restore the named state, fix it, then call `next`.";

/// The severities of `entries`, in list order.
fn entry_severities(entries: &Entries) -> Vec<Severity> {
    entries
        .iter()
        .map(|(_, entry)| entry.finding.severity)
        .collect()
}

/// The counts of a summary, such as `🔴 1 high, 🟡 2 low`.
fn summary_counts(entries: &Entries) -> Vec<String> {
    severity_counts(&entry_severities(entries))
        .into_iter()
        .map(|(emoji, count, name)| format!("{emoji} {count} {name}"))
        .collect()
}

/// The sections before the ADLC block, each as `## title` and its folded entries, with a blank
/// line between sections. Empty when the run has no design change and no changed check. A
/// disputed finding never shows: people do not see it.
///
/// - "ADLC: needs your decision" holds the design changes and the Appendix checks that changed
///   after the plan approval (`checks`), with the owner's choices.
///
/// `certified` is the certified commit that the links point at. The follow-ups and the other
/// not-fixed findings go in the ADLC block (see [`follow_ups_part`]).
pub(crate) fn sections(
    top: &Path,
    groups: &[(Group, Vec<(&'static str, Unfixed)>)],
    checks: &[crate::build_steps::HeldCheck],
    certified: Option<&str>,
    compact: Option<(&str, &BTreeMap<String, Shortened>)>,
) -> String {
    let decisions: Entries = groups
        .iter()
        .filter(|(group, _)| *group == Group::NotFixed)
        .flat_map(|(_, entries)| entries.iter())
        .filter(|(_, entry)| entry.decision.is_some())
        .cloned()
        .collect();
    let mut sections = Vec::new();
    if !decisions.is_empty() || !checks.is_empty() {
        let mut counts = summary_counts(&decisions);
        let failed_count = checks
            .iter()
            .filter(|check| check.key == crate::build_steps::COMPARE_FAILED_KEY)
            .count();
        let changed_count = checks.len() - failed_count;
        match changed_count {
            0 => {}
            1 => counts.push("1 changed check".into()),
            count => counts.push(format!("{count} changed checks")),
        }
        match failed_count {
            0 => {}
            1 => counts.push("1 compare failure".into()),
            count => counts.push(format!("{count} compare failures")),
        }
        let counts = counts.join(", ");
        let mut section = format!(
            "## 🧭 {DECISION_TITLE}\n\n<details><summary>{DECISION_TITLE} ({counts})</summary>\n\n"
        );
        let mut shortened = false;
        for (_, entry) in &decisions {
            // A design change always keeps its entry: the owner decides on it.
            let summary = compact.and_then(|(_, summaries)| summaries.get(&entry.id));
            shortened |= summary.is_some();
            section.push_str(&decision_line(top, certified, entry, summary));
            section.push('\n');
            section.push_str(&decision_lines(entry));
        }
        // A held check always keeps its line: the owner decides on it.
        for check in checks {
            let label = if check.key == crate::build_steps::COMPARE_FAILED_KEY {
                "Compare failure"
            } else {
                "Changed check"
            };
            section.push_str(&format!(
                "- **{label}:** {}\n",
                plain(&full_line(&check.line))
            ));
        }
        section.push_str(&compact_notice(compact, false, shortened));
        let mut hints = Vec::new();
        if let Some((_, first)) = decisions.first() {
            hints.push(format!(
                "To keep the change as built, mark the pull request ready. To fix it inside the approved plan, ask your agent to \"fix {}\". To change the approved plan, start a new run.",
                first.id
            ));
        }
        if changed_count > 0 {
            hints.push(CHECK_HINT.to_owned());
        }
        if failed_count > 0 {
            hints.push(COMPARE_FAILED_HINT.to_owned());
        }
        section.push_str(&format!(
            "\n</details>\n\n<small>{}</small>\n",
            hints.join(" ")
        ));
        sections.push(section);
    }
    sections.join("\n")
}

/// The count of each severity of `severities`, highest first, as `(emoji, count, name)`, such
/// as `("🟡", 5, "low")`. Severities with no entry are left out.
fn severity_counts(severities: &[Severity]) -> Vec<(String, usize, String)> {
    SUMMARY_ORDER
        .into_iter()
        .filter_map(|severity| {
            let count = severities
                .iter()
                .filter(|entry| **entry == severity)
                .count();
            if count == 0 {
                return None;
            }
            let label = crate::review_findings::severity_label(severity);
            let (emoji, name) = label.split_once(' ')?;
            Some((emoji.to_owned(), count, name.to_owned()))
        })
        .collect()
}

/// The counts of `severities` for a follow-ups summary, defects first and suggestions second,
/// each by severity. A part with no finding is left out, and parts are joined by ` · `. With
/// `with_emoji`, each count starts with its severity's emoji. Such as `defects: 🔴 1 high ·
/// suggestions: 🟡 4 low`.
pub(crate) fn kind_counts(severities: &[Severity], with_emoji: bool) -> String {
    let part = |defect: bool| {
        let selected: Vec<Severity> = severities
            .iter()
            .copied()
            .filter(|severity| severity.is_defect() == defect)
            .collect();
        let counts = severity_counts(&selected);
        if counts.is_empty() {
            return None;
        }
        let shown: Vec<String> = counts
            .into_iter()
            .map(|(icon, count, name)| {
                if with_emoji {
                    format!("{icon} {count} {name}")
                } else {
                    format!("{count} {name}")
                }
            })
            .collect();
        let label = if defect { "defects" } else { "suggestions" };
        Some(format!("{label}: {}", shown.join(", ")))
    };
    let parts: Vec<String> = [part(true), part(false)].into_iter().flatten().collect();
    parts.join(" · ")
}

/// The label of the link to the run report when the run has no follow-up.
pub(crate) const REPORT_LINK: &str = "ADLC run report";

/// The follow-ups part of the ADLC block (contract §6, "`pull-request`: the ADLC block"). It
/// holds one list: the follow-ups and the not-fixed findings that are not design changes (see
/// [`follow_up_entries`]).
///
/// - With the published run report at `report`: one list item that links it, such as
///   `- 🟠 [ADLC follow-ups (defects: 2 medium · suggestions: 6 low)](url)`, or
///   `- 📋 [ADLC run report](url)` without follow-ups.
/// - Without it: the list folded under its title, with the hint for its first id. `compact`
///   drops the nested line of low entries and uses the shortened texts.
///
/// Empty when the run has no follow-up and no published report.
pub(crate) fn follow_ups_part(
    top: &Path,
    groups: &[(Group, Vec<(&'static str, Unfixed)>)],
    certified: Option<&str>,
    compact: Option<(&str, &BTreeMap<String, Shortened>)>,
    report: Option<&str>,
) -> String {
    let entries = follow_up_entries(groups);
    let severities = entry_severities(&entries);
    let counts = severity_counts(&severities);
    let title = title(Group::FollowUp);
    match (report, counts.first()) {
        (Some(url), Some((emoji, _, _))) => {
            return format!(
                "- {emoji} [{title} ({})]({url})",
                kind_counts(&severities, false)
            );
        }
        (Some(url), None) => return format!("- 📋 [{REPORT_LINK}]({url})"),
        (None, None) => return String::new(),
        (None, Some(_)) => {}
    }
    let first = entries
        .first()
        .map(|(_, entry)| entry.id.as_str())
        .unwrap_or_default();
    format!(
        "<details><summary>{title} ({})</summary>\n\n<small>To act on a follow-up, ask your agent to \"fix {first}\".</small>\n\n{}\n</details>",
        kind_counts(&severities, true),
        list(top, certified, &entries, compact),
    )
}

/// The sentence of the `pull-request` instruction about ADLC's sections, or `None` when the
/// run has no finding that it does not fix and no held Appendix check (`checks`).
pub(crate) fn instruction(dir: &Path, checks: &[crate::build_steps::HeldCheck]) -> Option<String> {
    let ids = crate::review_findings::ids(dir);
    let failed = checks
        .iter()
        .any(|check| check.key == crate::build_steps::COMPARE_FAILED_KEY);
    let changed = checks
        .iter()
        .any(|check| check.key != crate::build_steps::COMPARE_FAILED_KEY);
    let listed = match (changed, failed) {
        (true, false) => "the Appendix checks that changed after the plan approval",
        (false, true) => "the Appendix checks that ADLC could not compare with the approved plan",
        (true, true) => {
            "the Appendix checks that changed after the plan approval and the Appendix checks that ADLC could not compare with the approved plan"
        }
        (false, false) => "",
    };
    if ids.is_empty() {
        return (!checks.is_empty()).then(|| {
            format!(
                " ADLC lists {listed} in the description, in the section \"{DECISION_TITLE}\". Do not write that section or list the checks yourself. The length rules skip it."
            )
        });
    }
    let place = if crate::review_findings::decision_ids(dir).is_empty() && checks.is_empty() {
        format!("the section \"{ADLC_TITLE}\"")
    } else {
        format!("the sections \"{DECISION_TITLE}\" and \"{ADLC_TITLE}\"")
    };
    let what = if checks.is_empty() {
        String::new()
    } else {
        format!(" and {listed}")
    };
    Some(format!(
        " ADLC adds the review findings that the run did not fix ({}){what} to the description, in {place}. Do not write those sections or list the findings yourself. The length rules skip them.",
        ids.join(", "),
    ))
}

/// The hidden line that opens ADLC's footer block.
pub(crate) const FOOTER_START: &str = "<!-- adlc-next:footer -->";
/// The hidden line that closes ADLC's footer block.
pub(crate) const FOOTER_END: &str = "<!-- /adlc-next:footer -->";

/// `body` with Unix line ends.
fn unix(body: &str) -> String {
    body.replace("\r\n", "\n").replace('\r', "\n")
}

/// The byte range of ADLC's footer block in `body`: from its start marker to the end of its
/// end marker. A missing end marker runs the block to the end of the body.
fn footer_range(body: &str) -> Option<(usize, usize)> {
    let start = body.find(FOOTER_START)?;
    let end = body[start..]
        .find(FOOTER_END)
        .map_or(body.len(), |at| start + at + FOOTER_END.len());
    Some((start, end))
}

/// Where ADLC's sections start in a body that ADLC wrote before it marked its block:
/// a `---` line whose next text line is one of its section headings or its run stats block.
fn unmarked_core_start(body: &str) -> Option<usize> {
    let lines: Vec<&str> = body.split_inclusive('\n').collect();
    let mut offset = 0;
    let mut found = None;
    for (index, line) in lines.iter().enumerate() {
        if line.trim() == "---"
            && let Some(next) = lines[index + 1..].iter().find(|l| !l.trim().is_empty())
        {
            let next = next.trim();
            let section = super::body::heading(next).is_some_and(|(_, title)| is_title(title));
            if section || super::body::forges_stats_block(next) {
                found.get_or_insert(offset);
            }
        }
        offset += line.len();
    }
    found
}

/// `body` without ADLC's footer block: the author's text before it and after it.
pub(crate) fn strip(body: &str) -> String {
    let body = unix(body);
    let (before, after) = match footer_range(&body) {
        Some((start, end)) => (&body[..start], &body[end..]),
        None => match unmarked_core_start(&body) {
            Some(start) => (&body[..start], ""),
            None => return body,
        },
    };
    let (before, after) = (before.trim_end(), after.trim());
    match (before.is_empty(), after.is_empty()) {
        (_, true) => format!("{before}\n"),
        (true, false) => format!("{after}\n"),
        (false, false) => format!("{before}\n\n{after}\n"),
    }
}

/// `body` with ADLC's footer block set to `footer`. The block goes after the author's text,
/// or in place of an earlier block. The author's text does not change. An empty `footer` leaves
/// no block. The markers keep an author's own `---` from being taken for the block.
pub(crate) fn apply(body: &str, footer: &str) -> String {
    let unix_body = unix(body);
    let author = if footer_range(&unix_body).is_some() || unmarked_core_start(&unix_body).is_some()
    {
        strip(&unix_body)
    } else {
        unix_body
    };
    let footer = footer.trim();
    if footer.is_empty() {
        return author;
    }
    // A blank line before the rule keeps it from underlining the last line of the text.
    let block = format!("{FOOTER_START}\n\n---\n\n{footer}\n\n{FOOTER_END}\n");
    let text = author.trim_end();
    if text.is_empty() {
        block
    } else {
        format!("{text}\n\n{block}")
    }
}

/// Count the bytes of a generated footer block, including its closing newline.
pub(crate) fn footer_bytes(body: &str) -> usize {
    footer_range(body).map_or(0, |(start, end)| end - start + 1)
}

/// Whether two descriptions are the same, apart from line ends and white space at the end.
pub(crate) fn same_body(a: &str, b: &str) -> bool {
    unix(a).trim_end() == unix(b).trim_end()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn a_line_moves_with_the_edits_before_it_and_stops_in_an_edited_hunk() {
        // Each case: a diff, the old line, the new line.
        let cases: &[(&str, u32, Option<u32>)] = &[
            ("", 7, Some(7)),
            // Three lines inserted after old line 2.
            ("@@ -2,0 +3,3 @@\n+a\n+b\n+c\n", 2, Some(2)),
            ("@@ -2,0 +3,3 @@\n+a\n+b\n+c\n", 3, Some(6)),
            // Old lines 5 and 6 replaced by one line.
            ("@@ -5,2 +5 @@\n-a\n-b\n+c\n", 4, Some(4)),
            ("@@ -5,2 +5 @@\n-a\n-b\n+c\n", 5, None),
            ("@@ -5,2 +5 @@\n-a\n-b\n+c\n", 6, None),
            ("@@ -5,2 +5 @@\n-a\n-b\n+c\n", 7, Some(6)),
            // Two hunks: one line removed at 1, two inserted after old line 10.
            ("@@ -1 +0,0 @@\n-a\n@@ -10,0 +10,2 @@\n+x\n+y\n", 9, Some(8)),
            (
                "@@ -1 +0,0 @@\n-a\n@@ -10,0 +10,2 @@\n+x\n+y\n",
                11,
                Some(12),
            ),
            // The only hunk removes old line 1.
            ("@@ -1 +0,0 @@\n-a\n", 1, None),
        ];
        for (diff, line, want) in cases {
            assert_eq!(map_line(&hunks(diff), *line), *want, "{diff:?} line {line}");
        }
    }

    #[test]
    fn a_link_is_encoded_and_the_anchor_follows_the_file_type() {
        assert_eq!(
            percent_path("docs/a b/ü(1)#.md"),
            "docs/a%20b/%C3%BC%281%29%23.md"
        );
        for (path, plain_mark) in [
            ("a/readme.md", true),
            ("a/B.IPYNB", true),
            ("a/x.svg", true),
            ("a/x.csv", true),
            ("a/x.rst", true),
            ("a/x.adoc", true),
            ("a/x.rs", false),
            ("a/md", false),
            ("a/x.md.rs", false),
        ] {
            assert_eq!(rendered(path), plain_mark, "{path}");
        }
        for (path, safe) in [
            ("src/a.rs", true),
            ("../a.rs", false),
            ("/etc/passwd", false),
            ("a//b", false),
            ("a/./b", false),
            ("a\\b", false),
            ("", false),
        ] {
            assert_eq!(safe_path(path), safe, "{path}");
        }
    }

    /// A repository with a reviewed commit and a later certified commit, and a review record
    /// with one finding for each place: moved, in the same file, in an edited hunk, in a rendered
    /// file with a space in its name, in a missing file, at an unsafe path, and with no tree.
    #[test]
    fn the_sections_link_the_certified_commit_and_say_where_a_line_moved() {
        let repo = crate::testutil::temp_repo("follow-up-sections");
        let top: &Path = &repo;
        let git = |args: &[&str]| crate::testutil::git(top, args).unwrap();
        git(&[
            "remote",
            "add",
            "origin",
            "https://github.com/example/project.git",
        ]);
        let lines = |stem: &str| (1..=10).map(|n| format!("{stem}{n}\n")).collect::<String>();
        std::fs::create_dir_all(top.join("src")).unwrap();
        std::fs::create_dir_all(top.join("docs")).unwrap();
        std::fs::write(top.join("src/a.rs"), lines("a")).unwrap();
        std::fs::write(top.join("src/b.rs"), lines("b")).unwrap();
        std::fs::write(top.join("docs/Read me.md"), lines("m")).unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "Reviewed"]);
        let tree = git(&["rev-parse", "HEAD^{tree}"]).trim().to_owned();
        // Two lines go in at the top of a.rs, and line 3 of b.rs changes.
        std::fs::write(top.join("src/a.rs"), format!("x\ny\n{}", lines("a"))).unwrap();
        std::fs::write(
            top.join("src/b.rs"),
            lines("b").replace("b3\n", "changed\n"),
        )
        .unwrap();
        git(&["commit", "-q", "-am", "Fix"]);
        let certified = git(&["rev-parse", "HEAD"]).trim().to_owned();

        let finding = |id: &str, severity: &str, path: &str, line: u32, text: &str| {
            json!({"id": format!("{id}-1"), "reviewer": "review", "severity": severity,
                "path": path, "line": line, "text": text})
        };
        let entry =
            |id: &str, group: &str, finding: Value, reason: Option<&str>, tree: Option<&str>| {
                let mut entry = json!({"id": id, "group": group, "finding": finding});
                if let Some(reason) = reason {
                    entry["reason"] = json!(reason);
                }
                if let Some(tree) = tree {
                    entry["tree"] = json!(tree);
                }
                entry
            };
        let unfixed = vec![
            entry(
                "R1",
                "follow-up",
                finding("a", "low", "src/a.rs", 8, "Name the *limit*."),
                None,
                Some(&tree),
            ),
            entry(
                "R2",
                "disputed",
                finding("b", "high", "docs/Read me.md", 2, "A <b>race</b>."),
                Some("Locked."),
                Some(&tree),
            ),
            entry(
                "R3",
                "not-fixed",
                finding("c", "medium", "src/b.rs", 3, "Leak."),
                Some("The tests failed."),
                Some(&tree),
            ),
            entry(
                "R4",
                "follow-up",
                finding("d", "low", "src/gone.rs", 1, "Gone."),
                None,
                Some(&tree),
            ),
            entry(
                "R5",
                "follow-up",
                finding("e", "low", "../etc/passwd", 1, "Unsafe."),
                None,
                Some(&tree),
            ),
            entry(
                "R6",
                "follow-up",
                finding("f", "low", "src/a.rs", 2, "No tree."),
                None,
                None,
            ),
            // A finding that the fixer left for the owner joins the other not-fixed findings.
            entry(
                "R7",
                "not-fixed",
                finding("g", "high", "src/gone.rs", 4, "Retry the call."),
                Some("needs-owner: The fix needs a retry setting that the plan does not cover."),
                Some(&tree),
            ),
        ];
        // A design change for the owner comes first, in its own section, with its witness.
        let mut decision = entry(
            "R8",
            "not-fixed",
            finding("h", "high", "src/a.rs", 1, "The export times out."),
            Some("design-change: The export runs in the request."),
            Some(&tree),
        );
        decision["decision"] = json!({"approved": "The export keeps no stored state.",
            "observed": "A large export\nfails.", "remedy": "Queue the *export*.",
            "consequence": "A <queue> and a migration."});
        let mut kept_decision = decision.clone();
        kept_decision["kept_in_round"] = json!(2);
        let parsed_kept: Unfixed = serde_json::from_value(kept_decision).unwrap();
        assert!(
            decision_lines(&parsed_kept).contains("  - Kept by the owner in feedback round 2.\n"),
            "{}",
            decision_lines(&parsed_kept)
        );
        let mut unfixed = unfixed;
        unfixed.push(decision);
        let dir = crate::testutil::temp_dir("follow-up-sections-run");
        let state = json!({
            "schema": "adlc.review/1", "round": 1, "phase": "passed", "from": "a", "to": tree,
            "documents_from": tree, "reviewers": ["review"], "may_write": [], "frozen": [],
            "results": [], "history": [], "verdicts": [], "follow_ups": [], "confirmed": [],
            "evidence": [], "unfixed": unfixed, "last_id": 8,
        });
        std::fs::write(dir.join("review.json"), state.to_string()).unwrap();

        let base = format!("https://github.com/example/project/blob/{certified}");
        let decision_part = format!(
            "## 🧭 ADLC: needs your decision\n\n<details><summary>ADLC: needs your decision (🔴 1 high)</summary>\n\n- **R8** (🔴 high) [src/a.rs:3]({base}/src/a.rs#L3): The export times out. Reason: design-change: The export runs in the request.\n  - Approved: The export keeps no stored state.\n  - Observed: A large export fails.\n  - Remedy: Queue the \\*export\\*.\n  - Consequence: A &lt;queue&gt; and a migration.\n\n</details>\n\n<small>To keep the change as built, mark the pull request ready. To fix it inside the approved plan, ask your agent to \"fix R8\". To change the approved plan, start a new run.</small>\n"
        );
        // A disputed finding (R2) never shows, also when the groups hold it: only the design
        // changes get a section.
        let want = decision_part.clone();
        let groups = crate::review_findings::grouped(&dir);
        assert!(groups.iter().any(|(group, _)| *group == Group::Disputed));
        assert_eq!(sections(top, &groups, &[], Some(&certified), None), want);
        let report = "https://github.com/example/project/pull/7/artifacts/2";
        // The follow-ups and the not-fixed findings make one list in the ADLC block, highest
        // severity first, then in id order: folded until the run report is published, then
        // one line that links it.
        let part = format!(
            "<details><summary>ADLC follow-ups (defects: 🔴 1 high, 🟠 1 medium · suggestions: 🟡 4 low)</summary>\n\n<small>To act on a follow-up, ask your agent to \"fix R7\".</small>\n\n\
- **R7** (🔴 high): src/gone.rs:4 (not in the certified commit)\n    - **Problem:** Retry the call.\n    - **Reason:** needs-owner: The fix needs a retry setting that the plan does not cover.\n    <details><summary>Full reviewer text</summary>Retry the call.</details>\n\
- **R3** (🟠 medium): [b.rs]({base}/src/b.rs) (line 3 when reviewed; the code changed since)\n    - **Problem:** Leak.\n    - **Reason:** The tests failed.\n    <details><summary>Full reviewer text</summary>Leak.</details>\n\
- **R1** (🟡 low): [a.rs:10]({base}/src/a.rs#L10)\n    - **Problem:** Name the \\*limit\\*.\n    <details><summary>Full reviewer text</summary>Name the *limit*.</details>\n\
- **R4** (🟡 low): src/gone.rs:1 (not in the certified commit)\n    - **Problem:** Gone.\n    <details><summary>Full reviewer text</summary>Gone.</details>\n\
- **R5** (🟡 low): ../etc/passwd:1 (not in the certified commit)\n    - **Problem:** Unsafe.\n    <details><summary>Full reviewer text</summary>Unsafe.</details>\n\
- **R6** (🟡 low): [a.rs]({base}/src/a.rs) (line 2 when reviewed; the code changed since)\n    - **Problem:** No tree.\n    <details><summary>Full reviewer text</summary>No tree.</details>\n\
\n</details>"
        );
        for (url, expected) in [
            (None, part.clone()),
            (
                Some(report),
                format!(
                    "- 🔴 [ADLC follow-ups (defects: 1 high, 1 medium · suggestions: 4 low)]({report})"
                ),
            ),
        ] {
            assert_eq!(
                follow_ups_part(top, &groups, Some(&certified), None, url),
                expected
            );
        }
        // Without follow-ups, only a published report gets a line.
        for (url, expected) in [
            (None, String::new()),
            (Some(report), format!("- 📋 [ADLC run report]({report})")),
        ] {
            assert_eq!(
                follow_ups_part(top, &[], Some(&certified), None, url),
                expected
            );
        }
        // A compact list keeps the top line of a low entry and drops its nested lines. Other
        // entries keep their short fields and lose the folded full text.
        let summaries = BTreeMap::new();
        let compact = follow_ups_part(
            top,
            &groups,
            Some(&certified),
            Some(("the run record", &summaries)),
            None,
        );
        assert!(
            compact.contains(&format!(
                "- **R1** (🟡 low): [a.rs:10]({base}/src/a.rs#L10)\n- **R4** (🟡 low)"
            )),
            "{compact}"
        );
        assert!(
            compact.contains("    - **Problem:** Leak.\n    - **Reason:** The tests failed.\n- "),
            "{compact}"
        );
        assert!(!compact.contains("Name the"), "{compact}");
        assert!(!compact.contains("Full reviewer text"), "{compact}");
        assert!(
            compact.ends_with(
                "\nLow finding text is omitted. Other findings are shortened. See the run record for the full text.\n\n</details>"
            ),
            "{compact}"
        );

        // The sections pass the description check and add nothing to its word budgets.
        let text = "A reader asked for retries.\n\n- Retry three times.\n";
        let full = apply(text, &format!("{want}\n## ADLC\n\n{part}\n"));
        assert!(!full.contains("ADLC: disputed"), "{full}");
        assert!(!full.contains("Locked."), "{full}");
        assert!(full.starts_with(
            "A reader asked for retries.\n\n- Retry three times.\n\n<!-- adlc-next:footer -->\n\n---\n\n## 🧭 ADLC: needs your decision\n"
        ));
        assert_eq!(full.matches("\n---\n").count(), 1, "{full}");
        assert!(!full.contains("ADLC: not fixed"), "{full}");
        let all: Vec<String> = [1, 3, 4, 5, 6, 7, 8]
            .iter()
            .map(|n| format!("R{n}"))
            .collect();
        let rules = super::super::body::Rules {
            finding_ids: all,
            ..Default::default()
        };
        let checked = super::super::body::check(&full, &rules);
        assert_eq!(
            (checked.refusals, checked.notices),
            (vec![], vec![]),
            "{full}"
        );
        // With the published report, the footer names only the design change, which passes
        // when the facts ask only for it.
        let linked = apply(
            text,
            &format!(
                "{decision_part}\n## ADLC\n\n{}\n",
                follow_ups_part(top, &groups, Some(&certified), None, Some(report))
            ),
        );
        let rules = super::super::body::Rules {
            finding_ids: vec!["R8".into()],
            ..Default::default()
        };
        let checked = super::super::body::check(&linked, &rules);
        assert_eq!(
            (checked.refusals, checked.notices),
            (vec![], vec![]),
            "{linked}"
        );
        assert_eq!(apply(text, ""), text);
        // Without a certified commit, an entry is plain text.
        let plain_text = sections(top, &groups, &[], None, None)
            + &follow_ups_part(top, &groups, None, None, None);
        assert!(
            plain_text.contains(
                "- **R1** (🟡 low): src/a.rs:8\n    - **Problem:** Name the \\*limit\\*.\n"
            ),
            "{plain_text}"
        );
        assert!(!plain_text.contains("https://"), "{plain_text}");

        // An Appendix check that changed after the plan approval joins the section for the
        // owner, after the design changes, with its own hint. Its text is plain.
        let check = crate::build_steps::HeldCheck {
            line:
                "Check 1 changed after the owner approved the plan. The approved check is `true`."
                    .into(),
            key: "check 1: a".into(),
        };
        let line = "- **Changed check:** Check 1 changed after the owner approved the plan. The approved check is \\`true\\`.\n";
        let check_hint = format!("<small>{CHECK_HINT}</small>");
        let owner = sections(
            top,
            &groups,
            std::slice::from_ref(&check),
            Some(&certified),
            None,
        );
        assert!(
            owner.starts_with("## 🧭 ADLC: needs your decision\n\n<details><summary>ADLC: needs your decision (🔴 1 high, 1 changed check)</summary>\n\n- **R8** "),
            "{owner}"
        );
        assert!(
            owner.contains(&format!(
                "Consequence: A &lt;queue&gt; and a migration.\n{line}\n</details>"
            )),
            "{owner}"
        );
        assert!(
            owner.ends_with(&format!("start a new run. {CHECK_HINT}</small>\n")),
            "{owner}"
        );
        // A check that ADLC could not compare is labelled and counted as the compare
        // failure, keeps its reason, and is not a "Changed check".
        let failed = crate::build_steps::HeldCheck {
            line: "ADLC could not compare the Appendix checks with the approved plan. The reason: Cannot read spec.md at the approved plan commit dddd: git cannot find it.".into(),
            key: crate::build_steps::COMPARE_FAILED_KEY.into(),
        };
        let failed_only = sections(
            top,
            &[],
            std::slice::from_ref(&failed),
            Some(&certified),
            None,
        );
        assert!(
            failed_only.contains("ADLC: needs your decision (1 compare failure)"),
            "{failed_only}"
        );
        assert!(
            failed_only.contains("**Compare failure:** ADLC could not compare the Appendix checks with the approved plan. The reason: Cannot read spec.md at the approved plan commit dddd: git cannot find it."),
            "{failed_only}"
        );
        assert!(
            !failed_only.contains("Changed check") && !failed_only.contains("changed check"),
            "{failed_only}"
        );
        let mixed = sections(top, &[], &[check.clone(), failed], Some(&certified), None);
        assert!(
            mixed.contains("ADLC: needs your decision (1 changed check, 1 compare failure)"),
            "{mixed}"
        );
        // Without findings, the changed checks still get the section.
        let only = sections(top, &[], &[check.clone(), check], Some(&certified), None);
        assert_eq!(
            only,
            format!(
                "## 🧭 ADLC: needs your decision\n\n<details><summary>ADLC: needs your decision (2 changed checks)</summary>\n\n{line}{line}\n</details>\n\n{check_hint}\n"
            )
        );
        let report = super::super::body::check(&apply(text, &only), &Default::default());
        assert_eq!(
            (report.refusals, report.notices),
            (vec![], vec![]),
            "{only}"
        );
    }

    #[test]
    fn reviewer_text_cannot_add_markup() {
        let text = "Fix `x`.\n\n# Heading <details> [a](b) *bold* <!-- c --> & more";
        let line = plain(&full_line(text));
        assert!(!line.contains('\n'), "{line}");
        assert!(!line.contains('<') && !line.contains('>'), "{line}");
        assert_eq!(
            line,
            "Fix \\`x\\`. # Heading &lt;details&gt; \\[a\\](b) \\*bold\\* &lt;!-- c --&gt; &amp; more"
        );

        // Each long finding and reason keeps its punctuation and all content after 300
        // characters. Only whitespace and controls become spaces; Markdown is escaped.
        let text = format!(
            "{}\n`last` </details> [link](relative) & end!",
            "finding ".repeat(50)
        );
        let reason = format!("{}\t`why` <!-- hidden --> *end*.", "reason ".repeat(50));
        let expected_reason = format!(
            "{} \\`why\\` &lt;!-- hidden --&gt; \\*end\\*.",
            "reason ".repeat(50).trim_end()
        );
        let expected_fold = format!(
            "<details><summary>Full reviewer text</summary>{} `last` &lt;/details&gt; [link](relative) &amp; end!</details>",
            "finding ".repeat(50).trim_end()
        );
        let ids: Vec<String> = (1..=6).map(|n| format!("R{n}")).collect();
        let severities = ["critical", "high", "medium", "low"];
        let entries: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                (
                    id.as_str(),
                    if i % 2 == 0 { "not-fixed" } else { "follow-up" },
                    severities[i % severities.len()],
                    text.as_str(),
                    Some(reason.as_str()),
                )
            })
            .collect();
        let dir = crate::testutil::temp_dir("follow-up-long");
        crate::review_findings::tests::write_state(&dir, "review", &entries);
        let groups = crate::review_findings::grouped(&dir);
        let footer = format!(
            "{}\n## ADLC\n\n{}\n",
            sections(Path::new("."), &groups, &[], None, None),
            follow_ups_part(Path::new("."), &groups, None, None, None)
        );
        assert!(
            footer.contains("<summary>ADLC follow-ups (defects: 🔴 2 critical, 🔴 2 high, 🟠 1 medium · suggestions: 🟡 1 low)</summary>"),
            "{footer}"
        );
        // The card shows a short problem line, and the full text stays whole in the fold.
        assert_eq!(footer.matches(&expected_fold).count(), 6, "{footer}");
        let problems: Vec<&str> = footer
            .lines()
            .filter_map(|line| line.strip_prefix("    - **Problem:** "))
            .collect();
        assert_eq!(problems.len(), 6, "{footer}");
        for problem in problems {
            assert!(problem.starts_with("finding finding"), "{problem}");
            assert!(problem.chars().count() < 160, "{problem}");
            assert!(!problem.contains("</details>"), "{problem}");
        }
        assert_eq!(
            footer
                .matches(&format!("    - **Reason:** {expected_reason}\n"))
                .count(),
            6
        );
        assert_eq!(footer.matches("\n- **R").count(), 6);
        assert_eq!(footer.matches("</details>").count(), 7);
        let body = apply("A short introduction.\n", &footer);
        assert_eq!(apply(&body, &footer), body);
        let rules = super::super::body::Rules {
            finding_ids: ids,
            ..Default::default()
        };
        let report = super::super::body::check(&body, &rules);
        assert_eq!((report.refusals, report.notices), (vec![], vec![]));
    }

    #[test]
    fn the_footer_block_is_appended_or_replaced_and_the_author_text_stays() {
        let footer = "## 🧭 ADLC follow-ups\n\n<details><summary>ADLC follow-ups (🟡 1 low)</summary>\n\n- **R1** (🟡 low) src/a.rs:3: Name the limit.\n\n</details>\n";
        let block =
            |text: &str| format!("{FOOTER_START}\n\n---\n\n{}\n\n{FOOTER_END}\n", text.trim());
        let new_block = block(footer);
        let old_block = block("## ADLC follow-ups\n\n- **R1** (low) src/a.rs:3: Old text.");
        let legacy =
            "Why it changes.\n\n---\n\n## ADLC follow-ups\n\n- **R1** (low) src/a.rs:3: Old.\n";
        // Each case: a name, the open body, the footer, the body that ADLC wants.
        let cases: Vec<(&str, String, &str, String)> = vec![
            (
                "no block",
                "Why it changes.\n".into(),
                footer,
                format!("Why it changes.\n\n{new_block}"),
            ),
            (
                "a block from an earlier run or a feedback round",
                format!("Why it changes.\n\n{old_block}"),
                footer,
                format!("Why it changes.\n\n{new_block}"),
            ),
            (
                "the author's own rule stays",
                "Why it changes.\n\n---\n\nMore from the author.\n".into(),
                footer,
                format!("Why it changes.\n\n---\n\nMore from the author.\n\n{new_block}"),
            ),
            (
                "text after the block stays after it",
                format!("Why it changes.\n\n{old_block}\nA late note.\n"),
                footer,
                format!("Why it changes.\n\nA late note.\n\n{new_block}"),
            ),
            (
                "unmarked sections from before the markers",
                legacy.into(),
                footer,
                format!("Why it changes.\n\n{new_block}"),
            ),
            (
                "an empty footer removes the block",
                format!("Why it changes.\n\n{old_block}"),
                "",
                "Why it changes.\n".into(),
            ),
            (
                "an empty footer leaves a plain body as it is",
                "Why it changes.\n\n---\n\nMore.\n".into(),
                "",
                "Why it changes.\n\n---\n\nMore.\n".into(),
            ),
            (
                "Windows line ends",
                format!("Why it changes.\r\n\r\n{}", old_block.replace('\n', "\r\n")),
                footer,
                format!("Why it changes.\n\n{new_block}"),
            ),
        ];
        for (name, body, footer, want) in cases {
            let got = apply(&body, footer);
            assert_eq!(got, want, "{name}");
            // A second pass changes nothing, and the check sees the body as current.
            assert_eq!(apply(&got, footer), got, "{name}: second pass");
            let windows = format!("{}\r\n", got.trim_end().replace('\n', "\r\n"));
            assert!(same_body(&got, &windows), "{name}");
        }
        // The kept body of an earlier pull request gets the block, and its own text stays.
        let kept = "Authors wrote this.\n\n---\n\nSigned off.\n";
        let got = apply(kept, footer);
        assert!(got.starts_with(kept.trim_end()), "{got}");
        assert_eq!(strip(&got), kept);
    }

    #[test]
    fn a_follow_up_found_in_the_final_round_is_marked_in_the_record_and_pull_request() {
        let dir = crate::testutil::temp_dir("final-round-follow-up");
        crate::review_findings::tests::write_state(
            &dir,
            "review",
            &[("R1", "follow-up", "high", "The final bug.", None)],
        );
        let file = dir.join("review.json");
        let mut state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        state["unfixed"][0]["found_in_final_round"] = serde_json::json!(true);
        std::fs::write(&file, state.to_string()).unwrap();
        let record = crate::review_findings::record_entries(&dir, false);
        assert_eq!(record[0]["foundInFinalRound"], true, "{record:?}");
        let groups = crate::review_findings::grouped(&dir);
        let part = follow_ups_part(Path::new("."), &groups, None, None, None);
        assert!(part.contains(FINAL_ROUND_NOTE), "{part}");
        assert!(part.contains("**R1** (🔴 high)"), "{part}");
    }
    #[test]
    fn each_severity_has_its_label_and_an_unknown_one_is_plain() {
        for (severity, label) in [
            ("critical", "🔴 critical"),
            ("high", "🔴 high"),
            ("medium", "🟠 medium"),
            ("low", "🟡 low"),
            ("nitpick", "⚪ nitpick"),
            ("unusual", "unusual"),
        ] {
            assert_eq!(
                crate::review_findings::severity_label(severity),
                label,
                "{severity}"
            );
        }
    }
}
