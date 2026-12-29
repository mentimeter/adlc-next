use crate::{Problem, program};
use std::collections::BTreeMap;

mod outside;
mod readability;

pub use readability::text_limits;

/// The `##` sections of a spec, in their required order. Every section before
/// [`Section::Appendix`] is the human part, above the `---` line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Intent,
    DoneWhen,
    BehaviorChoices,
    OutOfScope,
    KnownGaps,
    QualityRepairs,
    ChangedTests,
    OutsideStates,
    Appendix,
}

impl Section {
    pub const ALL: [Self; 9] = [
        Self::Intent,
        Self::DoneWhen,
        Self::BehaviorChoices,
        Self::OutOfScope,
        Self::KnownGaps,
        Self::QualityRepairs,
        Self::ChangedTests,
        Self::OutsideStates,
        Self::Appendix,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Intent => "Intent",
            Self::DoneWhen => "Done when",
            Self::BehaviorChoices => "Behavior choices",
            Self::OutOfScope => "Out of scope",
            Self::KnownGaps => "Known gaps",
            Self::QualityRepairs => "Quality repairs",
            Self::ChangedTests => "Changed tests",
            Self::OutsideStates => "Outside states",
            Self::Appendix => "Appendix",
        }
    }
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }
    /// Above the `---` line: what the owner reads and the approval covers.
    pub fn is_human(self) -> bool {
        self != Self::Appendix
    }
}

/// The `###` parts of the Appendix, in their required order. Only Checks is required.
const PARTS: [&str; 5] = [
    "Links",
    "Changes",
    "Implementation choices",
    "Test plan",
    "Checks",
];
const CHANGES: usize = 1;
const CHECKS: usize = 4;
const ORDER: &str = "Use Intent, Done when, optional Behavior choices, Out of scope, Known gaps for a retroactive run, Quality repairs for a retroactive run, optional Changed tests, optional Outside states, optional practice sections of the packs, a --- line, then Appendix, in that order.";

#[derive(Debug)]
pub struct DoneLine {
    pub number: usize,
    pub line: usize,
    pub text: String,
}
/// One line under `## Outside states`: `<dependency> — <state>`, and what backs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutsideState {
    pub label: String,
    pub backing: OutsideBacking,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutsideBacking {
    /// `Test: <file>`: the path of the test file.
    Test(String),
    /// `Cannot happen: <reason>`: the reason.
    CannotHappen(String),
}
#[derive(Debug)]
pub struct Check {
    pub number: usize,
    pub line: usize,
    pub command: String,
}

/// What one check line holds.
enum CheckBody {
    Command(String),
    Evidence(String),
    Measure(String, String),
}

/// The word after `Check N:` that marks a measurement check (contract §4, "Measurement checks").
pub const MEASURE_MARK: &str = "measure:";

/// A `Check N: measure: <pack id>/<practice id>` line under `### Checks`. It names a practice
/// of an external pack (§11.2, "Practices") whose measurement proves outcome N. ADLC runs
/// the practice's measurement, not a command of the spec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeasureCheck {
    pub number: usize,
    pub line: usize,
    pub pack: String,
    pub practice: String,
}

impl MeasureCheck {
    /// `<pack id>/<practice id>`, as the line wrote it.
    pub fn target(&self) -> String {
        format!("{}/{}", self.pack, self.practice)
    }
}

/// `(pack id, practice id)` when `text` is exactly `<pack id>/<practice id>`.
fn measure_target(text: &str) -> Option<(&str, &str)> {
    let (pack, practice) = text.trim().split_once('/')?;
    let id = |id: &str| {
        let mut chars = id.chars();
        (1..=32).contains(&id.len())
            && chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    (id(pack) && id(practice)).then_some((pack, practice))
}

/// The word after `Check N:` that marks an evidence check (contract §4, "Evidence checks").
pub const EVIDENCE_MARK: &str = "pull-request:";

/// A `Check N: pull-request: <record>` line under `### Checks`. It names what the pull
/// request description records for outcome N. No command runs it: the `pull-request` step
/// checks the description instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceCheck {
    pub number: usize,
    pub line: usize,
    /// What the description records, as the planner wrote it.
    pub record: String,
}
/// A line under `### Checks` that starts like a check line but is prose (contract §4,
/// "Check lines").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NearMiss {
    pub line: usize,
    pub number: usize,
    pub kind: NearMissKind,
}

/// Why a [`NearMiss`] is not a check line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NearMissKind {
    TextAfterCommand,
    InnerBacktick,
    NoBackticks,
    NoRecord,
    EvidenceForm,
    NoPractice,
    MeasureForm,
    Lowercase,
    NoColon,
    OtherMarker,
}

impl NearMissKind {
    pub const ALL: [Self; 10] = [
        Self::TextAfterCommand,
        Self::InnerBacktick,
        Self::NoBackticks,
        Self::NoRecord,
        Self::EvidenceForm,
        Self::NoPractice,
        Self::MeasureForm,
        Self::Lowercase,
        Self::NoColon,
        Self::OtherMarker,
    ];

    /// The name that vectors use.
    pub fn code(self) -> &'static str {
        match self {
            Self::TextAfterCommand => "text-after-command",
            Self::InnerBacktick => "inner-backtick",
            Self::NoBackticks => "no-backticks",
            Self::NoRecord => "no-record",
            Self::EvidenceForm => "evidence-form",
            Self::NoPractice => "no-practice",
            Self::MeasureForm => "measure-form",
            Self::Lowercase => "lowercase",
            Self::NoColon => "no-colon",
            Self::OtherMarker => "other-marker",
        }
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::TextAfterCommand => "text follows the closing backtick",
            Self::InnerBacktick => "the command holds a backtick",
            Self::NoBackticks => "the command is not in one pair of backticks",
            Self::NoRecord => "`pull-request:` names no words for the description to record",
            Self::EvidenceForm => "an evidence check is written `pull-request: <record>`",
            Self::NoPractice => "`measure:` needs exactly `<pack id>/<practice id>` after it",
            Self::MeasureForm => {
                "a measurement check is written `measure: <pack id>/<practice id>`"
            }
            Self::Lowercase => "`Check` needs a capital C",
            Self::NoColon => "a `:` must follow the number",
            Self::OtherMarker => "the only list marker allowed is `- `",
        }
    }
}

/// A `##` section after the built-in sections and before the `---` line: the records of a
/// practice of an external pack (contract §4, "Practice sections"). The parser reads it by its
/// position. ADLC checks its name against the packs of the run base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeSection {
    pub heading: String,
    /// The 1-based line of the heading.
    pub line: usize,
    pub body: String,
}

#[derive(Debug)]
pub struct Spec {
    practices: Vec<PracticeSection>,
    sections: BTreeMap<Section, String>,
    starts: BTreeMap<Section, usize>,
    divider: Option<usize>,
    checks: String,
    checks_start: usize,
    changes: String,
    changes_start: usize,
}

pub(crate) fn problem(line: Option<usize>, message: String, next: String) -> Problem {
    Problem {
        file: "spec.md",
        line,
        message,
        next,
    }
}

fn track_fence(line: &str, fence: &mut Option<(char, usize)>) {
    let trimmed = line.trim_start();
    let marker = trimmed.chars().next();
    let count = marker.map_or(0, |m| trimmed.chars().take_while(|c| *c == m).count());
    if let Some((m, length)) = *fence {
        if marker == Some(m) && count >= length && trimmed[count..].trim().is_empty() {
            *fence = None;
        }
    } else if matches!(marker, Some('`' | '~')) && count >= 3 {
        *fence = Some((marker.unwrap(), count));
    }
}

fn heading_problem(line: usize, name: &str, divider: bool) -> Problem {
    if name == "Behavior" {
        return problem(
            Some(line),
            "`## Behavior` is now `## Behavior choices`, above the --- line.".into(),
            "Keep there only what a user, an API caller, another team or a CI job can see. Move the rest to ### Changes or ### Implementation choices in the Appendix.".into(),
        );
    }
    let next = if divider && Section::named(name).is_some_and(Section::is_human) {
        "Move the --- line down, so that it sits right above ## Appendix.".into()
    } else {
        ORDER.into()
    };
    problem(
        Some(line),
        format!("Heading `## {name}` is unknown, repeated or out of order."),
        next,
    )
}

/// Returns the original text above the divider recognized by a valid spec.
pub fn covered_prefix(text: &str) -> Option<&str> {
    let divider = parse(text).ok()?.divider?;
    let end = text.split_inclusive('\n').take(divider).map(str::len).sum();
    Some(&text[..end])
}

/// Returns the original text above the divider recognized by a valid spec, without the body of
/// `## Out of scope`. The heading stays. The spec scan reads this text (contract §5, "Rules for
/// the spec scan"): a path that the spec names only as out of scope raises no signal.
pub fn covered_in_scope(text: &str) -> Option<String> {
    let spec = parse(text).ok()?;
    let divider = spec.divider?;
    // `starts` holds the 1-based line of the first body line, so the heading is `start - 2`
    // and the body starts at `start - 1`, both 0-based.
    let skipped = spec.starts.get(&Section::OutOfScope).map(|start| {
        let end = spec
            .starts
            .range(Section::KnownGaps..)
            .map(|(_, next)| next - 2)
            .min()
            .unwrap_or(divider)
            .min(divider);
        start - 1..end
    });
    Some(
        text.split_inclusive('\n')
            .take(divider)
            .enumerate()
            .filter(|(line, _)| !skipped.as_ref().is_some_and(|lines| lines.contains(line)))
            .map(|(_, line)| line)
            .collect(),
    )
}

/// Headings and the `---` line inside backtick or tilde fences are prose, not boundaries.
pub fn parse(text: &str) -> Result<Spec, Vec<Problem>> {
    let (spec, errors) = parse_partial(text);
    if errors.is_empty() {
        Ok(spec)
    } else {
        Err(errors)
    }
}

/// Returns the sections that the parser could read, with every structure problem.
/// Only the readability rule may use a spec that has problems.
pub(crate) fn parse_partial(text: &str) -> (Spec, Vec<Problem>) {
    let normalized = text.replace("\r\n", "\n");
    let mut spec = Spec {
        practices: Vec::new(),
        sections: BTreeMap::new(),
        starts: BTreeMap::new(),
        divider: None,
        checks: String::new(),
        checks_start: 0,
        changes: String::new(),
        changes_start: 0,
    };
    let mut errors = Vec::new();
    let mut current: Option<Section> = None;
    let mut title = false;
    let mut fence: Option<(char, usize)> = None;
    // The lines between the divider and the next heading.
    let mut between = false;
    let mut blank_before = true;
    let mut part: Option<usize> = None;
    let mut in_practice = false;
    for (i, raw) in normalized.lines().enumerate() {
        let line = raw.trim_end();
        let blank = line.trim().is_empty();
        let was_blank = std::mem::replace(&mut blank_before, blank);
        let was_fenced = fence.is_some();
        track_fence(line, &mut fence);
        if between && !blank && (was_fenced || !line.starts_with("## ")) {
            errors.push(problem(
                Some(i + 1),
                "Text sits between the --- line and ## Appendix.".into(),
                "Move the text above the --- line, or into a part of the Appendix.".into(),
            ));
            between = false;
        }
        if !was_fenced && fence.is_none() {
            if let Some(name) = line.strip_prefix("# ") {
                if title || current.is_some() || name.trim().is_empty() {
                    errors.push(problem(
                        Some(i + 1),
                        "The title must appear once, before the sections.".into(),
                        "Start spec.md with # <title>.".into(),
                    ));
                }
                title = true;
                continue;
            }
            if let Some(name) = line.strip_prefix("## ") {
                between = false;
                if in_practice && Section::named(name).is_some_and(Section::is_human) {
                    // A built-in section after a practice section: the practice section is
                    // out of place.
                    for misplaced in spec.practices.drain(..) {
                        errors.push(heading_problem(misplaced.line, &misplaced.heading, false));
                    }
                    in_practice = false;
                }
                if title
                    && spec.divider.is_none()
                    && current.is_some()
                    && !name.trim().is_empty()
                    && name != "Behavior"
                    && Section::named(name).is_none()
                {
                    in_practice = true;
                    spec.practices.push(PracticeSection {
                        heading: name.to_owned(),
                        line: i + 1,
                        body: String::new(),
                    });
                    continue;
                }
                match Section::named(name) {
                    Some(section)
                        if title
                            && !spec.sections.contains_key(&section)
                            && current.is_none_or(|s| s < section)
                            && section.is_human() != spec.divider.is_some() =>
                    {
                        current = Some(section);
                        spec.sections.insert(section, String::new());
                        spec.starts.insert(section, i + 2);
                    }
                    Some(Section::Appendix)
                        if title && !spec.sections.contains_key(&Section::Appendix) =>
                    {
                        errors.push(problem(Some(i + 1), "There is no --- line above ## Appendix.".into(), "Put a blank line, then a line with only --- right above ## Appendix. Above it goes what the owner reads; below it, how the change is built.".into()));
                        current = Some(Section::Appendix);
                        spec.sections.insert(Section::Appendix, String::new());
                        spec.starts.insert(Section::Appendix, i + 2);
                    }
                    _ => errors.push(heading_problem(i + 1, name, spec.divider.is_some())),
                }
                continue;
            }
            if line.trim() == "---"
                && spec.divider.is_none()
                && current.is_some_and(Section::is_human)
            {
                if !was_blank {
                    errors.push(problem(Some(i + 1), "The --- line has text right above it, so Markdown shows that text as a heading.".into(), "Put a blank line above the --- line.".into()));
                }
                spec.divider = Some(i);
                in_practice = false;
                between = true;
                continue;
            }
            if current == Some(Section::Appendix)
                && let Some(name) = line.strip_prefix("### ")
            {
                match PARTS.iter().position(|p| *p == name) {
                    Some(k) if part.is_none_or(|p| p < k) => {
                        part = Some(k);
                        if k == CHECKS {
                            spec.checks_start = i + 2;
                        }
                        if k == CHANGES {
                            spec.changes_start = i + 2;
                        }
                    }
                    _ => errors.push(problem(Some(i + 1), format!("Heading `### {name}` in the Appendix is unknown, repeated or out of order."), "Use optional ### Links, ### Changes, ### Implementation choices and ### Test plan, then ### Checks last.".into())),
                }
                let body = spec.sections.get_mut(&Section::Appendix).unwrap();
                body.push_str(raw);
                body.push('\n');
                continue;
            }
            if !title && !blank {
                errors.push(problem(
                    Some(i + 1),
                    "Content appears before the title.".into(),
                    "Start spec.md with # <title>.".into(),
                ));
            }
        }
        if between {
            continue;
        }
        if in_practice && let Some(last) = spec.practices.last_mut() {
            last.body.push_str(raw);
            last.body.push('\n');
            continue;
        }
        if let Some(section) = current {
            let body = spec.sections.get_mut(&section).unwrap();
            body.push_str(raw);
            body.push('\n');
            if section == Section::Appendix && part == Some(CHECKS) {
                spec.checks.push_str(raw);
                spec.checks.push('\n');
            }
            if section == Section::Appendix && part == Some(CHANGES) {
                spec.changes.push_str(raw);
                spec.changes.push('\n');
            }
        }
    }
    if !title {
        errors.push(problem(
            None,
            "The spec has no title.".into(),
            "Add # <title> before Intent.".into(),
        ));
    }
    for section in [Section::Intent, Section::DoneWhen, Section::OutOfScope] {
        if !spec.sections.contains_key(&section) {
            errors.push(problem(
                None,
                format!("Missing ## {}.", section.name()),
                format!("Add ## {} in the required order. {ORDER}", section.name()),
            ));
        }
    }
    if !spec.sections.contains_key(&Section::Appendix) {
        errors.push(problem(
            None,
            "Missing ## Appendix.".into(),
            "End the spec with a blank line, a --- line, then ## Appendix with ### Checks.".into(),
        ));
    } else if spec.checks_start == 0 {
        errors.push(problem(
            None,
            "The Appendix has no ### Checks.".into(),
            "Add ### Checks as the last part of the Appendix, with one Check N: `<command>` line for each Done when line.".into(),
        ));
    }
    if let Some(body) = spec.section(Section::ChangedTests) {
        let start = spec.starts[&Section::ChangedTests];
        let next =
            "List each changed test file on its own line as - `<test file>`: <why it changes>.";
        if body.trim().is_empty() {
            errors.push(problem(
                Some(start - 1),
                "## Changed tests is empty.".into(),
                format!("Remove the empty section, or fill it in. {next}"),
            ));
        }
        let mut has_parent = false;
        // Whether the line above holds an entry, or a line that continues one.
        let mut after_entry = false;
        // Whether the line above starts an entry with a path but no reason.
        let mut after_bare_path = false;
        for (offset, line) in body.lines().enumerate() {
            if line.trim().is_empty() {
                after_entry = false;
                after_bare_path = false;
                continue;
            }
            let indented = line.starts_with([' ', '\t']);
            if !indented {
                has_parent = changed_test_entry(line).is_some();
                if has_parent {
                    after_entry = true;
                    after_bare_path = false;
                    continue;
                }
            } else if has_parent {
                // A nested list item, or a wrapped line that continues the line above.
                continue;
            }
            // Say how to wrap an entry when the refused line looks like a wrapped one.
            let lazy = !indented && after_entry && !line.trim_start().starts_with(['-', '*', '+']);
            let hint = if lazy {
                "If this line continues the entry above, indent it by two spaces. Otherwise list each changed test file on its own line as - `<test file>`: <why it changes>.".to_string()
            } else if indented && after_bare_path {
                format!(
                    "Put the reason on the entry's first line, after the colon; indent only the lines that continue it. {next}"
                )
            } else {
                next.into()
            };
            after_entry = false;
            after_bare_path = !indented
                && line
                    .strip_prefix("- `")
                    .and_then(|rest| rest.split_once('`'))
                    .is_some_and(|(_, rest)| rest.trim() == ":");
            errors.push(problem(
                Some(start + offset),
                "## Changed tests needs a test path and a reason.".into(),
                hint,
            ));
        }
    }
    if let Some(body) = spec.section(Section::OutsideStates) {
        let start = spec.starts[&Section::OutsideStates];
        let next = "Use one line per state: - <dependency> — <state>: <behavior>. Test: `<test file>`, or end it with `. Cannot happen: <reason>` instead.";
        if body.trim().is_empty() {
            errors.push(problem(
                Some(start - 1),
                "## Outside states is empty.".into(),
                format!("Remove the empty section, or fill it in. {next}"),
            ));
        }
        for (offset, line) in body.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            if outside::test_path(line).is_some_and(|path| path.contains('\\')) {
                errors.push(problem(
                    Some(start + offset),
                    "## Outside states test path contains a backslash.".into(),
                    "Use / separators in the test file path.".into(),
                ));
            } else if outside::state(line).is_none() {
                errors.push(problem(
                    Some(start + offset),
                    "## Outside states needs a dependency, state, behavior, and a test file or reason.".into(),
                    next.into(),
                ));
            }
        }
    }
    (spec, errors)
}

/// Whether a trimmed `### Test plan` line starts a new entry, not a wrapped line.
fn starts_entry(line: &str) -> bool {
    let ordered = line.split_once(['.', ')']).is_some_and(|(n, rest)| {
        !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && rest.starts_with(' ')
    });
    ordered
        || ["- ", "* ", "+ ", "#", "|", "Unchanged:", "Test:"]
            .iter()
            .any(|start| line.starts_with(start))
}

/// The reason of an entry that starts with `Unchanged:` and no file in backticks, so its
/// files can follow as nested list items. The reason may be empty.
fn nested_reason(text: &str) -> Option<&str> {
    let rest = text
        .strip_prefix(['-', '*', '+'])
        .map_or(text, str::trim_start)
        .strip_prefix("Unchanged:")?
        .trim();
    (!rest.starts_with('`')).then_some(rest)
}

/// The file of an indented list item that starts with a path in backticks, with any note
/// after it, as in ``  - `tests/rows.rs` (parser cases)``.
fn nested_file(line: &str) -> Option<&str> {
    if !line.starts_with([' ', '\t']) {
        return None;
    }
    let item = line
        .trim()
        .strip_prefix(['-', '*', '+'])?
        .strip_prefix(' ')?
        .trim_start();
    item.starts_with('`').then_some(item)
}

/// Adds each `(path, reason)` entry under `## Changed tests`, creating the section in its
/// required place when it is missing. Returns `None` when `text` is not a valid spec.
pub fn add_changed_tests(text: &str, entries: &[(String, String)]) -> Option<String> {
    if entries.is_empty() {
        return Some(text.to_owned());
    }
    let spec = parse(text).ok()?;
    let normalized = text.replace("\r\n", "\n");
    let mut lines: Vec<String> = normalized.split('\n').map(str::to_owned).collect();
    let divider = spec.divider?;
    let added: Vec<String> = entries
        .iter()
        .map(|(path, reason)| format!("- `{path}`: {reason}"))
        .collect();
    let next_human = |from: Section| {
        spec.starts
            .iter()
            .filter(|(section, _)| **section > from && **section != Section::Appendix)
            .map(|(_, line)| line - 2)
            .chain(spec.practices.iter().map(|practice| practice.line - 1))
            .min()
            .unwrap_or(divider)
    };
    if let Some(&start) = spec.starts.get(&Section::ChangedTests) {
        let body_start = start - 1;
        let end = next_human(Section::ChangedTests);
        let insert = (body_start..end)
            .rev()
            .find(|&index| !lines[index].trim().is_empty())
            .map_or(body_start, |index| index + 1);
        lines.splice(insert..insert, added);
    } else {
        let at = next_human(Section::QualityRepairs);
        let mut block = vec!["## Changed tests".to_owned()];
        block.extend(added);
        block.push(String::new());
        if at > 0 && !lines[at - 1].trim().is_empty() {
            block.insert(0, String::new());
        }
        lines.splice(at..at, block);
    }
    let updated = lines.join("\n");
    parse(&updated).ok()?;
    // Keep the file's own line endings, so that only the added lines change.
    Some(if text.contains("\r\n") {
        updated.replace('\n', "\r\n")
    } else {
        updated
    })
}

pub(crate) fn changed_test_entry(line: &str) -> Option<(&str, &str)> {
    let (path, reason) = line.strip_prefix("- `")?.split_once('`')?;
    let reason = reason.strip_prefix(':')?.trim();
    (!reason.is_empty()
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| !matches!(part, "" | "." | "..")))
    .then_some((path, reason))
}

/// The files that each ``Unchanged: `<path>`, `<path>`: <reason>`` entry in `line` keeps.
/// Paths are separated by commas, `and` or spaces. An entry without a reason keeps no file.
/// An unfilled `<path>` placeholder names no file. Each path may have one short note after
/// it, in parentheses or not, as ``Unchanged: `<path>` (<note>): <reason>`` or
/// ``Unchanged: `<path>` unit tests: <reason>``. A note holds no backtick, colon or
/// parenthesis, so it never names a file or starts the reason.
fn unchanged_entries(line: &str) -> Vec<&str> {
    let mut kept = Vec::new();
    let mut rest = line;
    while let Some(index) = rest.find("Unchanged: `") {
        rest = &rest[index + "Unchanged: ".len()..];
        let mut paths = Vec::new();
        while let Some(after) = rest.strip_prefix('`') {
            let Some(end) = after.find('`') else {
                rest = "";
                break;
            };
            paths.push(&after[..end]);
            rest = after[end + 1..].trim_start_matches(' ');
            if let Some(note) = rest.strip_prefix('(')
                && let Some(close) = note.find(')')
                && !note[..close].contains(['`', ':', '('])
            {
                rest = &note[close + 1..];
            }
            // A note without parentheses, such as `unit tests`, runs to the next backtick or
            // colon. It needs a colon or another file after it, and starts no other entry.
            let bare = rest.find(['`', ':', '(', ')']).filter(|&end| {
                matches!(rest.as_bytes()[end], b'`' | b':') && !rest[..end].contains("Unchanged")
            });
            if let Some(end) = bare {
                rest = &rest[end..];
            }
            rest = rest.trim_start_matches([',', ' ']);
            if let Some(more) = rest.strip_prefix("and ") {
                rest = more.trim_start();
            }
        }
        let reason = rest
            .strip_prefix(':')
            .map(|after| after.split("Unchanged: `").next().unwrap_or_default());
        if reason.is_some_and(|reason| !reason.trim().is_empty()) {
            kept.extend(
                paths
                    .into_iter()
                    .filter(|path| !(path.starts_with('<') && path.ends_with('>'))),
            );
        }
    }
    kept
}

/// The mark that the planner puts on a `## Done when` outcome that the owner's request did
/// not ask for (contract §4, "Outcomes the planner adds").
pub const ADDED_BY_PLANNING_AGENT: &str = "(added by the planning agent)";

/// The outcome without the planner's mark, when `item` holds [`ADDED_BY_PLANNING_AGENT`].
pub fn added_by_planner(item: &str) -> Option<String> {
    let (before, after) = item.split_once(ADDED_BY_PLANNING_AGENT)?;
    let text = format!("{} {}", before.trim_end(), after.trim_start());
    Some(text.trim().to_string())
}

/// The mark that starts a `## Done when` outcome of a retroactive run that the owner's request
/// asks for and the commits do not do yet (contract §4, "The spec of a retroactive run").
pub const NOT_BUILT_YET: &str = "Not built yet:";

/// Whether a `## Done when` item starts with [`NOT_BUILT_YET`], after an optional list marker.
pub fn not_built_yet(item: &str) -> bool {
    let text = item.trim_start();
    let text = ["- ", "* ", "+ "]
        .iter()
        .find_map(|marker| text.strip_prefix(marker))
        .or_else(|| {
            let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            (digits > 0)
                .then(|| text[digits..].strip_prefix(". "))
                .flatten()
        })
        .unwrap_or(text);
    text.trim_start().starts_with(NOT_BUILT_YET)
}

/// Items with their zero-based starting line offsets. Indented lines continue
/// the item above, even across blank lines; item text keeps markers but joins whitespace.
pub fn items(text: &str) -> Vec<(usize, String)> {
    let mut items: Vec<(usize, String)> = Vec::new();
    for (offset, line) in text.lines().enumerate() {
        let text = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            continue;
        }
        if line.starts_with([' ', '\t'])
            && let Some((_, item)) = items.last_mut()
        {
            item.push(' ');
            item.push_str(&text);
        } else {
            items.push((offset, text));
        }
    }
    items
}

/// The practice section problems of a spec that does not parse as a whole, so that a heading
/// that no practice declares is named together with the other problems of the spec and not one
/// round later (contract §4, "Practice sections"). The sections are read as far as the parser
/// gets.
pub fn practice_section_problems(text: &str, declared: &[String]) -> Vec<Problem> {
    parse_partial(text).0.check_practice_sections(declared)
}

/// The single top-level `- No new test: <reason>` entry in a `## Behavior choices` section.
/// Fenced examples are ignored. HTML and continued reasons are refused.
pub fn no_new_test_reason_in_section(section: &str) -> Option<&str> {
    let mut fence = None;
    let mut found = None;
    let mut after_reason = false;
    let mut blank_after_reason = false;
    for line in section.lines() {
        let was_fenced = fence.is_some();
        track_fence(line, &mut fence);
        if was_fenced || fence.is_some() {
            after_reason = false;
            continue;
        }
        if has_html_markup(line) {
            return None;
        }
        if after_reason {
            if line.trim().is_empty() {
                blank_after_reason = true;
                continue;
            }
            if line.starts_with([' ', '\t'])
                || (!blank_after_reason
                    && !["- ", "* ", "+ ", "# ", "## ", "### "]
                        .iter()
                        .any(|prefix| line.starts_with(*prefix)))
            {
                return None;
            }
            after_reason = false;
        }
        let trimmed = line.trim_start();
        if trimmed != line && trimmed.starts_with("- No new test:") {
            return None;
        }
        if ["* No new test:", "+ No new test:"]
            .iter()
            .any(|prefix| line.starts_with(*prefix))
        {
            return None;
        }
        if let Some(reason) = line.strip_prefix("- No new test:") {
            if found.is_some() || !reason.starts_with([' ', '\t']) || reason.trim().is_empty() {
                return None;
            }
            found = Some(reason.trim());
            after_reason = true;
            blank_after_reason = false;
        }
    }
    found
}

/// The `- Keeps: <behaviour>` entries of a `## Behavior choices` section, in order. Fenced
/// and HTML text is ignored. A malformed entry refuses the whole list.
pub fn kept_behaviour_lines_in_section(section: &str) -> Vec<&str> {
    let mut fence = None;
    let mut found = Vec::new();
    for line in section.lines() {
        let was_fenced = fence.is_some();
        track_fence(line, &mut fence);
        if was_fenced || fence.is_some() {
            continue;
        }
        if has_html_markup(line) {
            return Vec::new();
        }
        let trimmed = line.trim_start();
        if trimmed != line && trimmed.starts_with("- Keeps:") {
            return Vec::new();
        }
        if ["* Keeps:", "+ Keeps:"]
            .iter()
            .any(|prefix| line.starts_with(*prefix))
        {
            return Vec::new();
        }
        if let Some(behaviour) = line.strip_prefix("- Keeps:") {
            if !behaviour.starts_with([' ', '\t']) || behaviour.trim().is_empty() {
                return Vec::new();
            }
            let behaviour = behaviour.trim();
            if !found.contains(&behaviour) {
                found.push(behaviour);
            }
        }
    }
    found
}

/// Whether `line` holds an HTML-tag-like sequence that is not a Markdown item.
fn has_html_markup(line: &str) -> bool {
    line.match_indices('<').any(|(index, _)| {
        let rest = &line[index + 1..];
        rest.starts_with(['/', '!', '?'])
            || rest.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
    })
}

impl Spec {
    /// Refuses each practice section whose heading is not in `declared` (contract §4, "Practice
    /// sections"). `declared` holds the headings of the active practices of the run, and the
    /// comparison folds ASCII letters to lower case. A repeated heading is refused too.
    pub fn check_practice_sections(&self, declared: &[String]) -> Vec<Problem> {
        let mut problems = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for section in &self.practices {
            let known = declared
                .iter()
                .any(|heading| heading.eq_ignore_ascii_case(&section.heading));
            let repeated = seen
                .iter()
                .any(|heading| heading.eq_ignore_ascii_case(&section.heading));
            seen.push(&section.heading);
            if repeated {
                problems.push(problem(
                    Some(section.line),
                    format!("Heading `## {}` appears twice.", section.heading),
                    "Keep one section for each practice.".into(),
                ));
            } else if !known {
                let expected = if declared.is_empty() {
                    "This run has no practice with a plan section.".to_owned()
                } else {
                    format!(
                        "This run expects: {}.",
                        declared
                            .iter()
                            .map(|heading| format!("`## {heading}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                problems.push(problem(
                    Some(section.line),
                    format!(
                        "Heading `## {}` is not the section of any active practice, and it is not a section of a spec. {expected}",
                        section.heading
                    ),
                    ORDER.into(),
                ));
            }
        }
        problems
    }

    pub fn section(&self, s: Section) -> Option<&str> {
        self.sections.get(&s).map(String::as_str)
    }

    /// The practice sections, in the order of the spec.
    pub fn practice_sections(&self) -> &[PracticeSection] {
        &self.practices
    }

    /// Returns the single top-level no-new-test reason in Behavior choices, if unambiguous.
    /// Fenced examples are ignored. HTML and continued reasons are refused.
    /// The caller must separately verify that this spec has the owner's approval.
    pub fn config_no_test_reason(&self) -> Option<&str> {
        no_new_test_reason_in_section(self.section(Section::BehaviorChoices)?)
    }

    /// Returns the top-level `- Keeps: <behaviour>` entries of Behavior choices, in order.
    /// Fenced examples and HTML are ignored. A malformed entry refuses the whole list.
    pub fn kept_behaviours(&self) -> Vec<&str> {
        self.section(Section::BehaviorChoices)
            .map(kept_behaviour_lines_in_section)
            .unwrap_or_default()
    }

    /// The reason and named behaviours of the person-approved no-new-test route for a
    /// retroactive refactor: both a nonblank reason and at least one kept behaviour.
    pub fn no_new_test_route(&self) -> Option<(&str, Vec<&str>)> {
        let reason = self.config_no_test_reason()?;
        let behaviours = kept_behaviour_lines_in_section(self.section(Section::BehaviorChoices)?);
        (!behaviours.is_empty()).then_some((reason, behaviours))
    }

    /// Lists states with neither a changed test file nor a reason they cannot happen.
    pub fn uncovered_outside_states(&self, test_changed: impl Fn(&str) -> bool) -> Vec<&str> {
        outside::uncovered(
            self.section(Section::OutsideStates).unwrap_or_default(),
            test_changed,
        )
    }

    /// Checks the test paths against the run's language packs.
    pub fn check_outside_test_paths(&self, is_test: impl Fn(&str) -> bool) -> Vec<Problem> {
        let section = Section::OutsideStates;
        self.section(section)
            .into_iter()
            .flat_map(str::lines)
            .enumerate()
            .filter_map(|(offset, line)| {
                let path = outside::state(line)?.test?;
                (!is_test(path)).then(|| problem(
                    Some(self.starts[&section] + offset),
                    format!("## Outside states test file `{path}` matches no pack's testFiles glob and no test.dataFiles glob."),
                    "Name a test file that matches a pack's testFiles globs or test.dataFiles globs, then call done.".into(),
                ))
            })
            .collect()
    }
    /// The lines of `### Test plan`, with their line numbers.
    fn test_plan_lines(&self) -> Vec<(usize, &str)> {
        let Some(appendix) = self.section(Section::Appendix) else {
            return Vec::new();
        };
        let start = self.starts[&Section::Appendix];
        let mut in_test_plan = false;
        let mut lines = Vec::new();
        for (offset, line) in appendix.lines().enumerate() {
            if let Some(name) = line.strip_prefix("### ") {
                in_test_plan = name == "Test plan";
                continue;
            }
            if in_test_plan {
                lines.push((start + offset, line));
            }
        }
        lines
    }

    /// The test files that the entries of `## Changed tests` name.
    pub fn changed_test_paths(&self) -> Vec<&str> {
        self.section(Section::ChangedTests)
            .into_iter()
            .flat_map(str::lines)
            .filter_map(changed_test_entry)
            .map(|(path, _)| path)
            .collect()
    }

    /// The existing test files that `### Test plan` says stay unchanged, as
    /// ``Unchanged: `<path>`: <reason>``. One line may name several files before the
    /// reason, as ``Unchanged: `<a>`, `<b>` and `<c>`: <reason>``. A line without a
    /// reason names no file.
    /// An entry may wrap over several lines: see [`Spec::test_plan_entries`].
    pub fn unchanged_test_paths(&self) -> Vec<String> {
        self.test_plan_entries()
            .into_iter()
            .flat_map(|(_, _, text)| {
                unchanged_entries(&text)
                    .into_iter()
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// The `### Test plan` entries that say `Unchanged:` but keep no file, with the
    /// number and text of each entry's first line. Such an entry has no reason, or no
    /// file in backticks.
    pub fn unread_unchanged_lines(&self) -> Vec<(usize, &str)> {
        self.test_plan_entries()
            .into_iter()
            .filter(|(_, _, text)| {
                let named = text.matches("Unchanged:").count();
                let read = text
                    .split("Unchanged:")
                    .skip(1)
                    .filter(|part| !unchanged_entries(&format!("Unchanged:{part}")).is_empty())
                    .count();
                read < named
            })
            .map(|(number, first, _)| (number, first))
            .collect()
    }

    /// The entries of `### Test plan`: each with the number and text of its first line,
    /// and its whole text with wrapped lines joined by one space. A blank line, a heading,
    /// a list item, a table row, or a line that starts with `Unchanged:` or `Test:` starts
    /// a new entry. Any other line continues the entry above it.
    ///
    /// An entry that starts with `Unchanged:` and a reason, not a file, may name its files as
    /// indented list items below it, one file each. Such an entry reads as
    /// ``Unchanged: `<a>`, `<b>`: <reason>``.
    fn test_plan_entries(&self) -> Vec<(usize, &str, String)> {
        let mut entries: Vec<(usize, &str, String)> = Vec::new();
        // The nested files of each entry, in entry order.
        let mut nested: Vec<Vec<&str>> = Vec::new();
        let mut open = false;
        for (number, line) in self.test_plan_lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                open = false;
                continue;
            }
            if open
                && let Some(file) = nested_file(line)
                && entries
                    .last()
                    .is_some_and(|(_, _, text)| nested_reason(text).is_some())
                && let Some(files) = nested.last_mut()
            {
                files.push(file);
                continue;
            }
            if open && !starts_entry(trimmed) {
                if let Some((_, _, text)) = entries.last_mut() {
                    text.push(' ');
                    text.push_str(trimmed);
                }
                continue;
            }
            entries.push((number, line, trimmed.to_string()));
            nested.push(Vec::new());
            open = true;
        }
        entries
            .into_iter()
            .zip(nested)
            .map(
                |((number, first, text), files)| match nested_reason(&text) {
                    Some(reason) if !files.is_empty() => (
                        number,
                        first,
                        format!("Unchanged: {}: {reason}", files.join(", ")),
                    ),
                    _ => (number, first, text),
                },
            )
            .collect()
    }

    /// The new test files that `### Test plan` names, as ``Test: `<path>` ``, with their lines.
    pub fn test_plan_paths(&self) -> Vec<(usize, &str)> {
        let mut paths = Vec::new();
        for (line_number, line) in self.test_plan_lines() {
            let mut rest = line;
            while let Some(index) = rest.find("Test: `") {
                rest = &rest[index + "Test: `".len()..];
                let Some(end) = rest.find('`') else { break };
                let path = &rest[..end];
                // An unfilled `<path>` placeholder names no file.
                if !(path.starts_with('<') && path.ends_with('>')) {
                    paths.push((line_number, path));
                }
                rest = &rest[end + 1..];
            }
        }
        paths
    }

    /// Refuses a `### Test plan` that puts a new test where test-first may not write.
    /// `globs` names the allowed test-file globs for the next action.
    pub fn check_test_plan_paths(
        &self,
        is_test: impl Fn(&str) -> bool,
        globs: &str,
    ) -> Vec<Problem> {
        self.test_plan_paths()
            .into_iter()
            .filter(|(_, path)| !is_test(path))
            .map(|(line, path)| if path.contains(char::is_whitespace) {
                // A value with whitespace is a command, such as `pnpm run test`, not a file.
                problem(
                    Some(line),
                    format!("### Test plan names the command `{path}` on a Test: line. A Test: line names the path of a new test file, not a command."),
                    format!("Remove Test: `{path}`. To run the command as proof, put it on a Check line under ### Checks. A change that needs no new test file names no Test: line. Then call done."),
                )
            } else { problem(
                Some(line),
                format!("### Test plan puts a new test in `{path}`. That path matches no pack's testFiles glob and no test.dataFiles glob, so test-first may not write it."),
                format!("Put each new test in a file that matches one of these globs: {globs}. Name it as Test: `<path>` under ### Test plan. If `{path}` is an existing file that holds unit tests, such as a `#[cfg(test)]` module, do not name it on a Test: line: list it under ## Changed tests with a reason. Then call done."),
            )})
            .collect()
    }
    /// The caller supplies ADLC-owned run kind, never a claim in the spec.
    pub fn check_retroactive(&self, retroactive: bool) -> Vec<Problem> {
        let mut problems = Vec::new();
        for (section, missing, normal) in [
            (
                Section::KnownGaps,
                "The spec of a retroactive run needs a `## Known gaps` section after `## Out of scope`. Write what the intent asks for and the commits do not do, or `None.`",
                "`## Known gaps` is only for a retroactive run. Remove it, or move its lines to `## Out of scope`.",
            ),
            (
                Section::QualityRepairs,
                "The spec of a retroactive run needs a `## Quality repairs` section after `## Known gaps`. List the planned repairs, or `None.`",
                "`## Quality repairs` is only for a retroactive run. Remove it, or move its lines to `## Out of scope`.",
            ),
        ] {
            let body = self.section(section);
            let present = body.is_some_and(|text| !text.trim().is_empty());
            let message = match (retroactive, present) {
                (true, false) => missing,
                (false, true) => normal,
                _ => continue,
            };
            problems.push(problem(
                self.starts.get(&section).map(|line| line - 1),
                message.into(),
                "Update spec.md, then call done.".into(),
            ));
        }
        problems
    }
    /// Whether a `## Done when` outcome is marked [`NOT_BUILT_YET`]: the spec plans extra work.
    /// The caller must separately verify that this spec has the owner's approval.
    pub fn plans_extra_work(&self) -> bool {
        self.done_when()
            .iter()
            .any(|line| not_built_yet(&line.text))
    }
    pub fn done_when(&self) -> Vec<DoneLine> {
        items(self.section(Section::DoneWhen).unwrap_or_default())
            .into_iter()
            .enumerate()
            .map(|(n, (offset, text))| DoneLine {
                number: n + 1,
                line: self.starts[&Section::DoneWhen] + offset,
                text,
            })
            .collect()
    }
    /// The well-formed lines under `## Outside states`, in order. A line that does not parse is
    /// left out; `parse` reports it.
    pub fn outside_states(&self) -> Vec<OutsideState> {
        self.section(Section::OutsideStates)
            .unwrap_or_default()
            .lines()
            .filter_map(outside::state)
            .map(|state| OutsideState {
                label: state.label.trim().to_owned(),
                backing: match (state.test, state.reason) {
                    (Some(path), _) => OutsideBacking::Test(path.to_owned()),
                    (None, reason) => {
                        OutsideBacking::CannotHappen(reason.unwrap_or_default().trim().to_owned())
                    }
                },
            })
            .collect()
    }
    /// The `Check N:` lines under `### Checks` that run a command. Check lines elsewhere
    /// are prose. Evidence checks are not here: see [`Spec::evidence_checks`].
    pub fn checks(&self) -> Vec<Check> {
        self.check_lines()
            .into_iter()
            .filter_map(|(line, number, body)| match body {
                CheckBody::Command(command) => Some(Check {
                    number,
                    line,
                    command,
                }),
                CheckBody::Evidence(_) | CheckBody::Measure(..) => None,
            })
            .collect()
    }
    /// The `Check N: pull-request: <record>` lines under `### Checks` (contract §4,
    /// "Evidence checks"). No command runs them.
    pub fn evidence_checks(&self) -> Vec<EvidenceCheck> {
        self.check_lines()
            .into_iter()
            .filter_map(|(line, number, body)| match body {
                CheckBody::Evidence(record) => Some(EvidenceCheck {
                    number,
                    line,
                    record,
                }),
                CheckBody::Command(_) | CheckBody::Measure(..) => None,
            })
            .collect()
    }
    /// The `Check N: measure: <pack>/<practice>` lines under `### Checks` (contract §4,
    /// "Measurement checks"). No step of the spec runs them.
    pub fn measure_checks(&self) -> Vec<MeasureCheck> {
        self.check_lines()
            .into_iter()
            .filter_map(|(line, number, body)| match body {
                CheckBody::Measure(pack, practice) => Some(MeasureCheck {
                    number,
                    line,
                    pack,
                    practice,
                }),
                CheckBody::Command(_) | CheckBody::Evidence(_) => None,
            })
            .collect()
    }
    /// Each check line under `### Checks`, outside a fence: its spec line, its number and
    /// its body.
    fn check_lines(&self) -> Vec<(usize, usize, CheckBody)> {
        let mut fence: Option<(char, usize)> = None;
        self.checks
            .lines()
            .enumerate()
            .filter_map(|(offset, line)| {
                let line = line.trim();
                let was_fenced = fence.is_some();
                track_fence(line, &mut fence);
                if was_fenced || fence.is_some() {
                    return None;
                }
                let line = line.strip_prefix("- ").unwrap_or(line);
                let (number, rest) = line.strip_prefix("Check ")?.split_once(':')?;
                // The number is digits only: `parse` alone also reads `+1`.
                if !number.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let number = number.parse().ok()?;
                let rest = rest.trim();
                let body = match rest.strip_prefix(EVIDENCE_MARK) {
                    Some(record) if has_words(record) => CheckBody::Evidence(record.trim().into()),
                    Some(_) => return None,
                    None if rest.starts_with(MEASURE_MARK) => {
                        let target = rest.strip_prefix(MEASURE_MARK)?;
                        let (pack, practice) = measure_target(target)?;
                        CheckBody::Measure(pack.into(), practice.into())
                    }
                    None => {
                        let command = rest.strip_prefix('`')?.strip_suffix('`')?;
                        if command.contains('`') {
                            return None;
                        }
                        CheckBody::Command(command.into())
                    }
                };
                Some((self.checks_start + offset, number, body))
            })
            .collect()
    }
    /// The lines under `### Checks` that start like a check line but are prose.
    pub fn near_misses(&self) -> Vec<NearMiss> {
        let mut fence: Option<(char, usize)> = None;
        self.checks
            .lines()
            .enumerate()
            .filter_map(|(offset, line)| {
                let line = line.trim();
                let was_fenced = fence.is_some();
                track_fence(line, &mut fence);
                if was_fenced || fence.is_some() {
                    return None;
                }
                let (number, kind) = near_miss(line)?;
                Some(NearMiss {
                    line: self.checks_start + offset,
                    number,
                    kind,
                })
            })
            .collect()
    }
    pub fn check(&self, lookup: &program::Lookup) -> Vec<Problem> {
        let checks = self.checks();
        let evidence = self.evidence_checks();
        let measures = self.measure_checks();
        let near_misses = self.near_misses();
        let mut problems = Vec::new();
        let outcomes = self.done_when();
        if outcomes.is_empty() {
            problems.push(problem(
                None,
                "Done when has no outcomes.".into(),
                "Add an outcome and its Check 1: `<command>` under ### Checks in the Appendix."
                    .into(),
            ));
        }
        for outcome in outcomes {
            let matches = checks.iter().filter(|c| c.number == outcome.number).count()
                + evidence
                    .iter()
                    .filter(|c| c.number == outcome.number)
                    .count()
                + measures
                    .iter()
                    .filter(|c| c.number == outcome.number)
                    .count();
            if matches != 1 {
                let mut message = format!(
                    "Done-when line {} (`{}`) needs exactly one check. Under ### Checks, use Check {}: `<command>`, or Check {}: {EVIDENCE_MARK} <what the description records> for a measurement or a report.",
                    outcome.number, outcome.text, outcome.number, outcome.number
                );
                if matches == 0 {
                    for miss in near_misses.iter().filter(|m| m.number == outcome.number) {
                        message.push_str(&format!(
                            " Line {} under ### Checks is not a check line: {}.",
                            miss.line,
                            miss.kind.reason()
                        ));
                    }
                }
                problems.push(problem(
                    Some(outcome.line),
                    message,
                    format!(
                        "Add or keep exactly one Check {0}: `<command>` or Check {0}: {EVIDENCE_MARK} <record> under ### Checks in the Appendix, then call done.",
                        outcome.number
                    ),
                ));
            }
        }
        for check in checks {
            let (message, next) = match program::words(&check.command) {
                Err(message) => {
                    let next = if message.starts_with("Command contains shell character") {
                        format!(
                            "Fix Check {}: `{}` so it runs without a shell: quotes are fine; put pipes, redirects, ;, && and $ in a repository script, then call done.",
                            check.number, check.command
                        )
                    } else {
                        format!(
                            "Fix Check {}: `{}` so its quotes close and no word starts with #, then call done.",
                            check.number, check.command
                        )
                    };
                    (message, next)
                }
                Ok(_) => match lookup.find(&check.command) {
                    Ok(_) => continue,
                    Err(message) => (
                        message,
                        format!(
                            "Install the program or fix Check {}: `{}`, then call done.",
                            check.number, check.command
                        ),
                    ),
                },
            };
            problems.push(problem(Some(check.line), message, next));
        }
        problems
    }

    /// Refuses a behavior change whose every check is an evidence check (contract §4,
    /// "Evidence checks"). A change of behavior needs at least one check that runs it.
    pub(crate) fn check_evidence_only(&self, behavior_change: bool) -> Vec<Problem> {
        let evidence = self.evidence_checks();
        // A measurement check runs the practice's measurement, so it counts as a check that runs.
        if !behavior_change
            || evidence.is_empty()
            || !self.checks().is_empty()
            || !self.measure_checks().is_empty()
        {
            return Vec::new();
        }
        vec![problem(
            Some(evidence[0].line),
            "Every check is a pull-request evidence check. A change of behavior needs at least one check that runs a command.".into(),
            "Give the outcome that the change makes visible a Check N: `<command>` that runs it, then call done.".into(),
        )]
    }

    pub(crate) fn check_absence_only(&self) -> Vec<Problem> {
        let checks = self.checks();
        if checks.iter().any(|check| !absence_only(&check.command)) {
            return Vec::new();
        }
        checks.into_iter().map(|check| problem(
            Some(check.line),
            format!("Check {} only proves that something is gone. Add a Done-when outcome for the behavior that stays, with a check that runs it.", check.number),
            "Update spec.md, then call done.".into(),
        )).collect()
    }

    /// Refuses a check that runs the same command as an earlier check with another number
    /// (contract §4, "Repeated checks"). Two outcomes that one command proves are one outcome.
    pub(crate) fn check_repeated(&self) -> Vec<Problem> {
        let checks = self.checks();
        checks
            .iter()
            .enumerate()
            .filter_map(|(k, check)| {
                let first = checks[..k].iter().find(|earlier| {
                    earlier.number != check.number && same_command(&earlier.command, &check.command)
                })?;
                Some(problem(
                    Some(check.line),
                    format!(
                        "Check {} runs the same command as Check {}: `{}`. One command proves one Done-when outcome.",
                        check.number, first.number, check.command
                    ),
                    format!(
                        "Give Check {} a command that proves Done-when line {}, or merge the two outcomes into one. Then call done.",
                        check.number, check.number
                    ),
                ))
            })
            .collect()
    }

    /// Each repository path under `### Changes`, once, with the spec line of its entry.
    pub fn changed_files(&self) -> Vec<(usize, String)> {
        let mut files: Vec<(usize, String)> = Vec::new();
        for (offset, entry) in items(&self.changes) {
            for path in changed_paths(&entry) {
                if !files.iter().any(|(_, seen)| seen == path) {
                    files.push((self.changes_start + offset, path.into()));
                }
            }
        }
        files
    }

    /// A `### Changes` file that no line names `Check N` for is best effort: ADLC does not
    /// refuse the plan. The planner briefs state the rule, and the check is kept here as a
    /// hint for later readers.
    pub(crate) fn check_changed_files(&self) -> Vec<Problem> {
        Vec::new()
    }

    /// The Check that ADLC infers for each `### Changes` file whose entry names no
    /// `Check N` and no `No check:`. A unique Check command that names the file or its
    /// folder wins; otherwise a `### Test plan` line that holds the file in a code span and
    /// names one Check. `check` is `None` when no Check or more than one match.
    pub fn inferred_check_links(&self) -> Vec<InferredLink> {
        let checks = self.checks();
        let numbers: Vec<usize> = checks.iter().map(|check| check.number).collect();
        let mut links = Vec::new();
        for (offset, entry) in items(&self.changes) {
            if names_check(&entry, &numbers) || no_check_reason(&entry) {
                continue;
            }
            for file in changed_paths(&entry) {
                let folder = file.rsplit_once('/').map(|(folder, _)| folder);
                let mut from_commands: Vec<usize> = checks
                    .iter()
                    .filter(|check| {
                        program::words(&check.command).is_ok_and(|words| {
                            words.iter().any(|word| {
                                word_names_path(&word.text, file)
                                    || folder.is_some_and(|folder| {
                                        word_names_path(&word.text, folder)
                                            || word
                                                .text
                                                .strip_prefix("./")
                                                .unwrap_or(&word.text)
                                                .strip_prefix(folder)
                                                .is_some_and(|rest| rest.starts_with('/'))
                                    })
                            })
                        })
                    })
                    .map(|check| check.number)
                    .collect();
                from_commands.sort_unstable();
                from_commands.dedup();
                let check = if from_commands.len() == 1 {
                    Some(from_commands[0])
                } else {
                    let mut from_plan: Vec<usize> = Vec::new();
                    for (_, line) in self.test_plan_lines() {
                        if line.contains(&format!("`{file}`")) {
                            from_plan.extend(check_numbers_named(line, &numbers));
                        }
                    }
                    from_plan.sort_unstable();
                    from_plan.dedup();
                    if from_plan.len() == 1 {
                        Some(from_plan[0])
                    } else {
                        None
                    }
                };
                links.push(InferredLink {
                    file: file.to_string(),
                    line: self.changes_start + offset,
                    check,
                });
            }
        }
        links
    }
}

/// A Check inferred for a `### Changes` file that names none (contract §4, "Changed files and
/// their checks").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferredLink {
    pub file: String,
    /// The 1-based line of the entry under `### Changes`.
    pub line: usize,
    /// The Check number, or `None` when no Check or more than one matches.
    pub check: Option<usize>,
}

/// The Check numbers named in `text` that are in `numbers`, in order.
fn check_numbers_named(text: &str, numbers: &[usize]) -> Vec<usize> {
    text.split("Check ")
        .skip(1)
        .filter_map(|rest| {
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits
                .parse::<usize>()
                .ok()
                .filter(|number| numbers.contains(number))
        })
        .collect()
}

/// The outcome number and the reason when a trimmed line starts like a check line but is not
/// one. A valid check line and plain prose give `None`.
fn near_miss(line: &str) -> Option<(usize, NearMissKind)> {
    let (rest, marker) = match line.strip_prefix("- ") {
        Some(rest) => (rest, None),
        None => match ["* ", "+ "].iter().find_map(|m| line.strip_prefix(m)) {
            Some(rest) => (rest, Some(NearMissKind::OtherMarker)),
            None => (line, None),
        },
    };
    let head = rest.get(..6)?;
    if !head.eq_ignore_ascii_case("check ") {
        return None;
    }
    let case = (head != "Check ").then_some(NearMissKind::Lowercase);
    let after = &rest[6..];
    let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let number: usize = after[..digits].parse().ok()?;
    let after = &after[digits..];
    let shape = match after.strip_prefix(':') {
        // Prose such as `Check 1 covers the export.` names no command.
        None if !after.contains('`') => return None,
        None => Some(NearMissKind::NoColon),
        Some(command) => {
            let command = command.trim();
            match command.strip_prefix('`') {
                None => match command.strip_prefix(EVIDENCE_MARK) {
                    Some(record) if !has_words(record) => Some(NearMissKind::NoRecord),
                    Some(_) => None,
                    None if command.starts_with(MEASURE_MARK) => {
                        match measure_target(&command[MEASURE_MARK.len()..]) {
                            Some(_) => None,
                            None => Some(NearMissKind::NoPractice),
                        }
                    }
                    None if evidence_spelling(command) => Some(NearMissKind::EvidenceForm),
                    None if measure_spelling(command) => Some(NearMissKind::MeasureForm),
                    None => Some(NearMissKind::NoBackticks),
                },
                Some(inner) => match inner.strip_suffix('`') {
                    Some(inner) if inner.contains('`') => Some(NearMissKind::InnerBacktick),
                    Some(_) => None,
                    None if inner.contains('`') => Some(NearMissKind::TextAfterCommand),
                    None => Some(NearMissKind::NoBackticks),
                },
            }
        }
    };
    Some((number, marker.or(case).or(shape)?))
}

/// A record with at least one letter or digit. The description check matches a heading
/// on these, so a record without them could never be found.
fn has_words(record: &str) -> bool {
    record.chars().any(char::is_alphanumeric)
}

/// Text that starts like `pull-request:` in another spelling, such as `Pull-request:`,
/// `pull request:` or `pull-request -`.
fn evidence_spelling(text: &str) -> bool {
    let head: String = text
        .chars()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    head.starts_with("pullrequest")
}

/// Text that starts like `measure:` in another spelling, such as `Measure:`, `measure :` or
/// `measure -`. Plain prose that starts with the word does not count.
fn measure_spelling(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower
        .strip_prefix("measure")
        .is_some_and(|rest| rest.trim_start().starts_with([':', '-']))
}

/// Two commands are the same when they split into the same words. A command that does not
/// split is compared as written; another rule refuses it.
fn same_command(a: &str, b: &str) -> bool {
    let texts = |command: &str| {
        program::words(command)
            .map(|words| words.into_iter().map(|word| word.text).collect::<Vec<_>>())
    };
    match (texts(a), texts(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.trim() == b.trim(),
    }
}

/// An entry with `No check:` and a reason after it.
fn no_check_reason(entry: &str) -> bool {
    entry
        .split("No check:")
        .skip(1)
        .any(|reason| !reason.trim().is_empty())
}

/// An entry that names `Check N` for one of the spec's checks.
fn names_check(entry: &str, numbers: &[usize]) -> bool {
    entry.split("Check ").skip(1).any(|rest| {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().is_ok_and(|n: usize| numbers.contains(&n))
    })
}

/// The repository paths in the code spans of a `### Changes` entry, with a link's code span
/// included. A path has no spaces and holds a `/`, or ends in one of [`FILE_EXTENSIONS`],
/// such as `Cargo.toml`. Code such as `Spec::check()`, `self.rows` or `--flag` is not a path.
fn changed_paths(entry: &str) -> Vec<&str> {
    let mut paths: Vec<&str> = Vec::new();
    for span in entry.split('`').skip(1).step_by(2) {
        if let Some(path) = repository_path(span)
            && !paths.contains(&path)
        {
            paths.push(path);
        }
    }
    paths
}

/// A repository path in a single word, with an optional `./` or line reference removed.
/// A path contains `/` or has a recognized file extension.
pub fn repository_path(span: &str) -> Option<&str> {
    let path = span.strip_prefix("./").unwrap_or(span);
    // A trailing line reference, such as `spec.rs:12` or `spec.rs:12-20`.
    let path = match path.rsplit_once(':') {
        Some((file, lines))
            if !lines.is_empty() && lines.chars().all(|c| c.is_ascii_digit() || c == '-') =>
        {
            file
        }
        _ => path,
    };
    if path.is_empty()
        || path.starts_with('-')
        || path.contains("://")
        || path
            .chars()
            .any(|c| c.is_whitespace() || "()<>{}[]$*?|;,'\"=@:!&#~\\".contains(c))
    {
        return None;
    }
    let file_name = path
        .rsplit_once('.')
        .is_some_and(|(stem, extension)| !stem.is_empty() && FILE_EXTENSIONS.contains(&extension));
    (path.contains('/') || file_name).then_some(path)
}

/// The extensions that make a name without `/` a file, such as `Cargo.toml`. Code such as
/// `self.rows` has a dot too, so other names need a `/`.
const FILE_EXTENSIONS: &[&str] = &[
    "c", "cjs", "cpp", "cs", "css", "go", "h", "html", "java", "js", "json", "jsonl", "jsx", "kt",
    "lock", "md", "mjs", "py", "rb", "rs", "scss", "sh", "sql", "svg", "swift", "toml", "ts",
    "tsx", "txt", "yaml", "yml",
];

/// A check word that runs or names the path, such as `test/fee.test.mjs` or `--file=docs/a.md`.
fn word_names_path(word: &str, path: &str) -> bool {
    let word = word.strip_prefix("./").unwrap_or(word);
    word == path
        || word
            .rsplit_once('=')
            .is_some_and(|(_, value)| value.strip_prefix("./").unwrap_or(value) == path)
}

/// A character that the covered plan may not hold (contract §4, "Hidden characters above
/// the line"). A terminal can hide such a character, or it can move, repaint or reorder the
/// text around it. Every terminal approval and waiver prompt shows it as an escape too.
///
/// - A control character other than a line break or a tab.
/// - A format character: Unicode category `Cf`.
/// - A line or paragraph separator.
/// - A character of the tag block, `U+E0000` to `U+E007F`.
/// - An invisible filler: the combining grapheme joiner, the Hangul fillers, the Khmer
///   inherent vowels, and the reserved invisible characters near the format characters.
pub fn hidden_character(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || format_character(c)
        || matches!(
            c,
            '\u{2028}'..='\u{2029}'
                | '\u{E0000}'..='\u{E007F}'
                | '\u{034F}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{2065}'
                | '\u{3164}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFF8}'
        )
}

/// Whether `c` is in the Unicode General Category Format (`Cf`). The set is the same in
/// Unicode 15, 16 and 17.
fn format_character(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

/// One problem for each line above the `---` line that holds a [`hidden_character`].
/// The owner approves that text, so it must show the same in every place. Without a
/// `---` line, every line is checked.
pub fn check_hidden_characters(text: &str) -> Vec<Problem> {
    let normalized = text.replace("\r\n", "\n");
    let end = parse_partial(&normalized).0.divider.unwrap_or(usize::MAX);
    normalized
        .lines()
        .take(end)
        .enumerate()
        .filter_map(|(index, line)| {
            let mut found: Vec<String> = Vec::new();
            for c in line.chars().filter(|c| hidden_character(*c)) {
                let code = format!("U+{:04X}", u32::from(c));
                if !found.contains(&code) {
                    found.push(code);
                }
            }
            (!found.is_empty()).then(|| {
                problem(
                    Some(index + 1),
                    format!(
                        "Line {} above the --- line holds {}, a character that a terminal can hide or show out of order.",
                        index + 1,
                        found.join(", ")
                    ),
                    "Remove control, format, bidirectional, tag and invisible filler characters above the --- line. Keep only line breaks and tabs, then call done.".into(),
                )
            })
        })
        .collect()
}

fn search_args<'a, 'b>(words: &'a [&'b str]) -> Option<&'a [&'b str]> {
    match words {
        ["grep" | "egrep" | "fgrep" | "rg" | "ag" | "ack", args @ ..]
        | ["git", "grep", args @ ..] => Some(args),
        _ => None,
    }
}

fn absence_only(command: &str) -> bool {
    let Ok(words) = program::words(command) else {
        return false;
    };
    let words = command_words(&words);
    if direct_absence(&words) {
        return true;
    }
    match words.as_slice() {
        ["sh" | "bash" | "zsh" | "dash", args @ ..] => {
            let script = args
                .iter()
                .take_while(|arg| arg.starts_with('-') && **arg != "--")
                .position(|arg| *arg == "-c")
                .and_then(|index| args.get(index + 1));
            script.is_some_and(|script| absence_script(script))
        }
        _ => false,
    }
}

fn command_words(words: &[program::Word]) -> Vec<&str> {
    words
        .iter()
        .skip_while(|word| word.assignment_ok)
        .map(|word| word.text.as_str())
        .collect()
}

fn direct_absence(words: &[&str]) -> bool {
    if let Some(args) = search_args(words) {
        let rg = words[0] == "rg";
        let file_takes_value = !matches!(words[0], "ag" | "ack");
        let mut args = args.iter().copied();
        while let Some(arg) = args.next() {
            match arg {
                "--" => break,
                "--files-without-match" | "--invert-match" => return true,
                "--files-without-matches" if !rg => return true,
                "--regexp" | "--file" => {
                    args.next();
                }
                short if short.starts_with('-') && !short.starts_with("--") => {
                    let mut flags = short[1..].chars().peekable();
                    while let Some(flag) = flags.next() {
                        match flag {
                            'v' => return true,
                            'L' if !rg => return true,
                            flag if flag == 'e' || flag == 'f' && file_takes_value => {
                                if flags.peek().is_none() {
                                    args.next();
                                }
                                break;
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        return false;
    }
    matches!(words, ["test" | "[", "!", ..])
}

fn absence_script(script: &str) -> bool {
    let script = script.trim();
    let script = script.strip_suffix(';').unwrap_or(script).trim_end();
    let search_or_test =
        |words: &[&str]| search_args(words).is_some() || matches!(words, ["test" | "[", ..]);
    // `program::words` rejects bare `&&` and `;`, so this branch sees only one command.
    if let Ok(words) = program::words(script) {
        let words = command_words(&words);
        return direct_absence(&words)
            || matches!(words.as_slice(), ["!", rest @ ..] if search_or_test(rest));
    }
    script.rsplit_once("&&").is_some_and(|(prefix, tail)| {
        let tail = tail.split_whitespace();
        (tail.clone().eq(["exit", "1"]) || tail.eq(["false"]))
            && program::words(prefix).is_ok_and(|words| search_or_test(&command_words(&words)))
    })
}

#[cfg(test)]
mod check_number_tests {
    use super::*;

    /// The outcome number is digits only (§4). A signed number is prose.
    #[test]
    fn a_check_number_with_a_sign_is_not_a_check() {
        let good = include_str!("../tests/fixtures/specs/good.md");
        let numbers = |text: &str| -> Vec<usize> {
            parse(text)
                .unwrap()
                .checks()
                .iter()
                .map(|check| check.number)
                .collect()
        };
        let plain = numbers(good);
        assert!(plain.contains(&1), "{plain:?}");
        let signed = numbers(&good.replacen("Check 1:", "Check +1:", 1));
        assert!(!signed.contains(&1), "{signed:?}");
    }
}

#[cfg(test)]
mod absence_tests {
    use super::*;

    #[test]
    fn recognizes_only_listed_absence_checks() {
        let original = include_str!("../tests/fixtures/specs/listed.md")
            .replace(
                "Rows are exported.\nEmpty input works.",
                "The old output is gone.",
            )
            .replace("Check 2: `EMPTY_INPUT=1 cargo test`\n", "");
        for (command, absent) in [
            ("grep -L pattern file", true),
            ("egrep --files-without-match pattern file", true),
            ("fgrep --invert-match pattern file", true),
            ("rg -v pattern file", true),
            ("ag -L pattern file", true),
            ("ack -v pattern file", true),
            ("A=x B='two words' git grep -L pattern", true),
            ("test ! -e x", true),
            ("[ ! -f x ]", true),
            ("sh -c '! grep pattern file'", true),
            ("bash -c 'grep pattern file && exit 1'", true),
            ("zsh -c 'git grep pattern && false'", true),
            ("dash -c 'test -f x; exit 1'", false),
            ("grep pattern file", false),
            ("rg pattern", false),
            ("test -f x", false),
            ("grep -- -v file", false),
            ("tool -L pattern file", false),
            ("git show -v path", false),
            ("sh -c 'build && false'", false),
            ("sh -c 'grep pattern file; exit 0'", false),
            ("sh -c '!named-command'", false),
        ] {
            let text = original.replace("Check 1: `cargo test`", &format!("Check 1: `{command}`"));
            let problems = parse(&text).unwrap().check_absence_only();
            assert_eq!(
                problems
                    .iter()
                    .any(|p| p.message.starts_with("Check 1 only proves")),
                absent,
                "{command}: {problems:?}"
            );
        }
    }

    #[test]
    fn recognizes_short_groups_and_only_the_listed_shell_forms() {
        for (command, absence) in [
            ("grep -rL pattern", true),
            ("egrep -iv pattern", true),
            ("fgrep -lv pattern", true),
            ("git grep --files-without-matches pattern", true),
            ("ag --files-without-matches pattern", true),
            ("ag -f -v x", true),
            ("ack -fv x", true),
            ("grep -f -v x", false),
            ("ack -rL pattern", true),
            ("rg --files-without-match pattern", true),
            ("rg --invert-match pattern", true),
            ("rg -iv pattern", true),
            ("rg -L pattern", false),
            ("rg -iL pattern", false),
            ("rg --files-without-matches pattern", false),
            ("grep -e-v file", false),
            ("grep -e -v file", false),
            ("sh -c 'grep -iv pattern file;  '", true),
            ("bash -c 'rg --invert-match pattern'", true),
            ("zsh -c 'test ! -f x'", true),
            ("dash -c '[ ! -f x ];'", true),
            ("sh -c '! cargo test'", false),
            ("sh -c '! test -f x ;  '", true),
            ("bash -c 'grep pattern&&exit 1; '", true),
            ("zsh -c 'git grep pattern && false;'", true),
            ("dash -c 'test -f x && false  '", true),
            ("sh -c 'rg -L pattern'", false),
            ("sh -c 'rg -L pattern && false'", true),
            ("sh -c 'cargo test && false;'", false),
            ("sh -c 'grep pattern; exit 1;'", false),
            ("sh -c 'grep pattern; cargo test && false'", false),
            ("sh -c 'grep -v pattern; cargo test'", false),
            ("sh -c 'grep \"pattern && false\" file'", false),
        ] {
            assert_eq!(absence_only(command), absence, "{command}");
        }
    }
}

#[cfg(test)]
mod add_changed_tests_tests {
    use super::*;

    const LISTED: &str = include_str!("../tests/fixtures/specs/listed.md");

    #[test]
    fn adds_changed_test_entries_in_the_required_place() {
        let entries = || {
            vec![(
                "tests/view.test.ts".to_owned(),
                "Reason not stated in the commits.".to_owned(),
            )]
        };
        let with_practice =
            LISTED.replace("\n---", "\n## Team review\n- Reviewed by the team.\n\n---");
        let with_section = LISTED.replace(
            "\n---",
            "\n## Changed tests\n- `tests/a.test.ts`: The label moved.\n\n## Outside states\n- Flag — on: it works. Cannot happen: no flag.\n\n---",
        );
        let cases: [(&str, &str, Option<&str>); 4] = [
            (
                "missing section",
                LISTED,
                Some(
                    "## Changed tests\n- `tests/view.test.ts`: Reason not stated in the commits.\n\n---\n",
                ),
            ),
            (
                "before a practice section",
                &with_practice,
                Some(
                    "## Changed tests\n- `tests/view.test.ts`: Reason not stated in the commits.\n\n## Team review",
                ),
            ),
            (
                "existing section",
                &with_section,
                Some(
                    "- `tests/a.test.ts`: The label moved.\n- `tests/view.test.ts`: Reason not stated in the commits.\n\n## Outside states",
                ),
            ),
            ("invalid spec", "# Only a title\n", None),
        ];
        let crlf = LISTED.replace('\n', "\r\n");
        let updated = add_changed_tests(&crlf, &entries()).unwrap();
        assert!(
            !updated.replace("\r\n", "").contains('\n'),
            "crlf: {updated:?}"
        );
        for (name, text, expected) in cases {
            let updated = add_changed_tests(text, &entries());
            match expected {
                Some(expected) => {
                    let updated = updated.unwrap_or_else(|| panic!("{name}: no update"));
                    assert!(updated.contains(expected), "{name}: {updated}");
                    assert!(parse(&updated).is_ok(), "{name}: {updated}");
                }
                None => assert!(updated.is_none(), "{name}: {updated:?}"),
            }
        }
    }
}
