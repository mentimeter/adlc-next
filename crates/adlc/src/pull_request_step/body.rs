//! The description rules of the `pull-request` step (contract §6, "`pull-request`: the
//! description check"). A structure rule refuses the description. A length rule is a notice.
//!
//! Text in a closed `<details>` block, code, link targets and HTML comments is not visible,
//! so no word rule counts it.

use regex::Regex;
use std::sync::LazyLock;

/// The most words of a sentence before a notice.
pub(crate) const MAX_SENTENCE_WORDS: usize = 25;
/// The most words of a prose paragraph before a notice.
pub(crate) const MAX_PARAGRAPH_WORDS: usize = 40;
/// The most words of a list item before a notice.
pub(crate) const MAX_BULLET_WORDS: usize = 30;
/// The most visible words of a description before a notice.
pub(crate) const MAX_BODY_WORDS: usize = 250;
/// The table words that a word budget does not count.
pub(crate) const ARTIFACT_ALLOWANCE: usize = 50;
/// The most test file names under a Testing or Evidence heading.
const MAX_TEST_FILES: usize = 2;
/// The commands that start a test run.
const TEST_RUNNERS: &[&str] = &[
    "pnpm",
    "npm",
    "npx",
    "yarn",
    "bun",
    "node",
    "vitest",
    "jest",
    "pytest",
    "go test",
    "cargo test",
    "cargo nextest",
    "make test",
];

/// One broken rule: its name, its 1-based line when it has one, and the fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Problem {
    pub rule: &'static str,
    pub line: Option<usize>,
    pub fix: String,
}

/// The refusals and the notices of one description. Each rule reports at most once.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Report {
    pub refusals: Vec<Problem>,
    pub notices: Vec<Problem>,
}

impl Report {
    fn refuse(&mut self, rule: &'static str, line: Option<usize>, fix: impl Into<String>) {
        if !self.refusals.iter().any(|problem| problem.rule == rule) {
            self.refusals.push(Problem {
                rule,
                line,
                fix: fix.into(),
            });
        }
    }

    fn notice(&mut self, rule: &'static str, line: Option<usize>, fix: impl Into<String>) {
        if !self.notices.iter().any(|problem| problem.rule == rule) {
            self.notices.push(Problem {
                rule,
                line,
                fix: fix.into(),
            });
        }
    }
}

/// A named GitHub issue that the pull request description must close on merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClosingIssue {
    /// The issue number (always > 0).
    pub number: u64,
    /// The `owner/repo` slug of the issue, when known.
    pub repository: Option<String>,
    /// Whether the issue belongs to this repository, so a bare `#N` closes it.
    pub same_repo: bool,
}

impl ClosingIssue {
    /// The short reference to show in the guide and refusal fix text.
    pub(crate) fn target(&self) -> String {
        if self.same_repo {
            format!("#{}", self.number)
        } else if let Some(repository) = &self.repository {
            format!("{repository}#{}", self.number)
        } else {
            format!("#{}", self.number)
        }
    }
}

/// What the rules compare the description with.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Rules {
    /// The repository template's path and its headings as written, in order.
    pub template: Option<(String, Vec<String>)>,
    /// The run's spec path, when the certified commit holds it.
    pub spec: Option<String>,
    /// The spec's blob URL at the certified commit, for the fix text.
    pub spec_url: Option<String>,
    /// The named GitHub issue that the description must close on merge.
    pub closing_issue: Option<ClosingIssue>,
    /// The stable id of each review finding that the run does not fix, such as `R2`.
    pub finding_ids: Vec<String>,
    /// What the description records for each evidence check of the spec (contract §4,
    /// "Evidence checks").
    pub evidence: Vec<String>,
    /// Whether the current mutation result is an incomplete tool error.
    pub mutation_incomplete: bool,
    /// Whether an earlier tool error no longer describes the current result.
    pub mutation_error_superseded: bool,
    /// Whether mutation has another current not-run result.
    pub mutation_other_not_run: bool,
    /// Whether the current mutation result ran no mutant because mutation was off.
    pub mutation_off: bool,
}

/// The sentence that asks the agent to record each evidence outcome, with a leading space,
/// or `None` when the spec has no evidence check.
pub(crate) fn evidence_sentence(records: &[String]) -> Option<String> {
    if records.is_empty() {
        return None;
    }
    let items: Vec<String> = records
        .iter()
        .enumerate()
        .map(|(index, record)| format!("{}. \"{record}\"", index + 1))
        .collect();
    Some(format!(
        " The approved spec checks these outcomes in the pull request, not by a command. In the description, give each one its own heading whose whole text is exactly these words, and put the measured result or the report under it: {}.",
        items.join(" ")
    ))
}

/// Each evidence record that has no visible heading of its words with content under it, in
/// order. `content` holds each line without comments, core sections and fence markers, so
/// text in a folded block under the heading counts. A line counts as content only when it
/// holds a letter or a digit outside tags and a `<summary>` label.
fn missing_evidence<'a>(content: &[&str], visible: &[&str], records: &'a [String]) -> Vec<&'a str> {
    records
        .iter()
        .filter(|record| {
            let key = heading_key(record);
            !visible.iter().enumerate().any(|(index, line)| {
                let Some((level, title)) = heading(line) else {
                    return false;
                };
                if heading_key(title) != key {
                    return false;
                }
                let end = (index + 1..visible.len())
                    .find(|next| heading(visible[*next]).is_some_and(|(other, _)| other <= level))
                    .unwrap_or(visible.len());
                content[index + 1..end]
                    .iter()
                    .any(|line| !is_heading(line) && has_content(line))
            })
        })
        .map(String::as_str)
        .collect()
}

/// Whether `line` names one of `ids` as a whole word.
fn names_an_id(line: &str, ids: &[String]) -> bool {
    line.split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|word| ids.iter().any(|id| id == word))
}

/// Whether a line holds a letter or a digit once its tags and its `<summary>` label are gone.
fn has_content(line: &str) -> bool {
    let without_label = SUMMARY.replace_all(line, "");
    TAG.replace_all(&without_label, "")
        .chars()
        .any(char::is_alphanumeric)
}

/// The problems as one line: `1. \`rule\` (line N): fix 2. …`.
pub(crate) fn list(problems: &[Problem]) -> String {
    problems
        .iter()
        .enumerate()
        .map(|(index, problem)| {
            let line = problem
                .line
                .map(|line| format!(" (line {line})"))
                .unwrap_or_default();
            format!("{}. `{}`{line}: {}", index + 1, problem.rule, problem.fix)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid built-in pattern")
}

static FENCE: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(`{3,}|~{3,})"));
static DETAILS: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)</?details\b[^>]*>"));
static DETAILS_OPEN: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^<details\b[^>]*\bopen(?:\s|=|>)"));
static HEADING: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s{0,3}(#{1,6})\s+(.+?)\s*#*\s*$"));
static IS_HEADING: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s{0,3}#{1,6}\s+"));
static BULLET: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:[-*+] |\d+[.)] )"));
static LINK: LazyLock<Regex> = LazyLock::new(|| regex(r"!?\[([^\]]*)\]\(([^\s)]+)(?:\s+[^)]*)?\)"));
static SPEC_LINE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^(\s*)[-*+]\s+See \[spec\]\((<[^\s)]+>|[^\s)]+)\)\.\s*$"));
static CODE_SPAN: LazyLock<Regex> = LazyLock::new(|| regex(r"`+[^`]*`+"));
static LINK_LABEL: LazyLock<Regex> = LazyLock::new(|| regex(r"!?(\[[^\]]*\])\([^)]*\)"));
static ANGLE_URL: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)<https?://[^>]+>"));
static BARE_URL: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\b(?:https?|ftp)://\S+"));
static TAG: LazyLock<Regex> = LazyLock::new(|| regex(r"<[^>]+>"));
static SUMMARY: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)<summary[^>]*>.*?</summary>"));
static LEAD_MARK: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:#{1,6}|[-*+]|\d+[.)]|>)\s+"));
static MARKS: LazyLock<Regex> = LazyLock::new(|| regex(r"[|\[\]_*~]+"));
static WORD: LazyLock<Regex> = LazyLock::new(|| regex(r"[\p{L}\p{N}][\p{L}\p{N}.'’-]*"));
static ABBREVIATION: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)(?:^|[\s(])(?:e\.g|i\.e|vs)\.$"));
static VERSION: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\bv?\d+(?:\.\d+)+\.$"));
static ENVIRONMENT: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"^(?:[A-Za-z_][A-Za-z0-9_]*=(?:"[^"]*"|'[^']*'|\S+)\s+)+"#));
static CHANGE_DIRECTORY: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"^cd\s+(?:"[^"]+"|'[^']+'|\S+)\s*&&\s*"#));
static INLINE_CODE: LazyLock<Regex> = LazyLock::new(|| regex(r"`([^`\n]+)`"));
static TEST_FILE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"[\w./-]+\.(?:test|spec)\.[\w.-]+|[\w./-]+_test\.\w+"));
static MUTATION_CLAUSE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)\b(?:but|however|whereas|while|and)\b|[.;!?(),—–]"));
static MUTATION_NEGATION: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\b(?:not|no|never|without|neither|nor|didn't|wasn't|hasn't|haven't|don't|doesn't|can't|cannot|couldn't)\b|\bfailed\s+to\b",
    )
});
static MUTATION_PASS: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\bmutation(?:\s+(?:check|checks|step|test|tests|testing|result|run))?(?:\s+(?:has|have|was|is|are))?\s+(?:passes|passed|passing|succeeds|succeeded)\b|\bmutation\s+(?:checks|tests)\s+pass\b|\bpassing\s+mutation\s+(?:check|checks|step|test|tests|testing|result|run)\b|\bmutation(?:\s+(?:check|checks|step|test|tests|testing))?\s*(?::|\|)\s*(?:✅\s*)?(?:pass|passed)\b",
    )
});
static EMPHASIS: LazyLock<Regex> = LazyLock::new(|| regex(r"[*_~]+"));
static HTML_CODE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)</?code\b[^>]*>"));
static QUOTED_FENCE: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:>\s*)+(`{3,}|~{3,})"));
static MUTATION_INCOMPLETE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\bmutation(?:\s+(?:check|step|test|testing|run))?\s+(?:(?:did|could)\s+not|didn't|couldn't)\s+(?:complete|finish|run)\b|\bmutation\s+(?:is|was)\s+incomplete\b",
    )
});
static MUTATION_TOOL_CAUSE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\badlc\s+could\s+not\s+initialize\s+its\s+built-in\s+mutation\s+engine\b|\bmutation\b.*\bengine\b.*\b(?:failed|failure|error)\b",
    )
});
static HISTORICAL: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?i)\b(?:earlier|previous|previously|prior|historical|formerly|before)\b")
});
static HISTORICAL_INTRO: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^\s*(?:earlier|previously|formerly|before)\s*$"));
static CLOSING_KEYWORD: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?):?\s+(?:#(\d+)|([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)#(\d+)|https://github\.com/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)/issues/(\d+)/?)",
    )
});

/// Whether any visible line closes `issue` with a GitHub closing keyword (`Closes #N`,
/// `Fixes owner/repo#N`, `Resolves https://github.com/owner/repo/issues/N`, etc.) outside
/// code spans, code fences, HTML comments and ADLC's footer.
fn has_closing_keyword(visible: &[&str], issue: &ClosingIssue) -> bool {
    let mut in_html_code = false;
    for line in visible {
        if line.is_empty() {
            continue;
        }
        let text = without_inline_code(line);
        let text = without_html_code(&text, &mut in_html_code);
        let text = TAG.replace_all(&text, " ");
        let text = EMPHASIS.replace_all(&text, "");
        for found in CLOSING_KEYWORD.captures_iter(&text) {
            let end = found.get(0).map_or(text.len(), |m| m.end());
            if text[end..]
                .chars()
                .next()
                .is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '/'))
            {
                continue;
            }
            let matches = if let Some(digits) = found.get(1) {
                issue.same_repo && digits.as_str().parse::<u64>().ok() == Some(issue.number)
            } else if let (Some(repo), Some(digits)) = (found.get(2), found.get(3)) {
                digits.as_str().parse::<u64>().ok() == Some(issue.number)
                    && issue
                        .repository
                        .as_deref()
                        .is_some_and(|expected| expected.eq_ignore_ascii_case(repo.as_str()))
            } else if let (Some(repo), Some(digits)) = (found.get(4), found.get(5)) {
                digits.as_str().parse::<u64>().ok() == Some(issue.number)
                    && issue
                        .repository
                        .as_deref()
                        .is_some_and(|expected| expected.eq_ignore_ascii_case(repo.as_str()))
            } else {
                false
            };
            if matches {
                return true;
            }
        }
    }
    false
}

/// What the reader knows about one line.
#[derive(Debug, Default)]
struct LineState {
    /// Inside a fenced block.
    fence: bool,
    /// A line that opens or closes a fence.
    fence_marker: bool,
    /// Inside a closed, collapsed `<details>` block.
    hidden: bool,
    /// The line without HTML comment text.
    text: String,
}

/// The `(start, length)` of each run of backticks in `text`.
fn backtick_runs(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut runs = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'`' {
            let start = index;
            while index < bytes.len() && bytes[index] == b'`' {
                index += 1;
            }
            runs.push((start, index - start));
        } else {
            index += 1;
        }
    }
    runs
}

/// The line without the text of HTML comments. A comment start inside a code span is code.
fn without_comments(line: &str, in_comment: &mut bool) -> String {
    let mut text = String::new();
    let mut offset = 0;
    while offset < line.len() {
        if *in_comment {
            let Some(end) = line[offset..].find("-->") else {
                break;
            };
            *in_comment = false;
            offset += end + 3;
            continue;
        }
        let Some(start) = line[offset..].find("<!--").map(|at| at + offset) else {
            text.push_str(&line[offset..]);
            break;
        };
        if let Some(tick) = line[offset..].find('`').map(|at| at + offset)
            && tick < start
        {
            let opening = backtick_runs(&line[tick..])[0].1;
            let after = tick + opening;
            let end = backtick_runs(&line[after..])
                .into_iter()
                .find(|(_, length)| *length == opening)
                .map_or(after, |(at, length)| after + at + length);
            text.push_str(&line[offset..end]);
            offset = end;
            continue;
        }
        text.push_str(&line[offset..start]);
        *in_comment = true;
        offset = start + 4;
    }
    text
}

/// The state of each line, and the 1-based line of the first `<details>` that never closes.
fn line_states(lines: &[&str]) -> (Vec<LineState>, Option<usize>) {
    let mut states: Vec<LineState> = lines
        .iter()
        .map(|line| LineState {
            text: (*line).to_owned(),
            ..LineState::default()
        })
        .collect();
    let mut details: Vec<(usize, bool)> = Vec::new();
    let mut closed: Vec<(usize, usize)> = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    let mut in_comment = false;
    let marker = |text: &str| {
        FENCE
            .captures(text)
            .map(|found| (found[1].as_bytes()[0], found[1].len()))
    };
    for (index, line) in lines.iter().enumerate() {
        let raw = marker(line);
        if let Some((char, size)) = fence {
            if let Some((found, length)) = raw {
                states[index].fence_marker = true;
                if found == char && length >= size {
                    fence = None;
                }
            } else {
                states[index].fence = true;
            }
            continue;
        }
        if !in_comment && raw.is_some() {
            states[index].fence_marker = true;
            fence = raw;
            continue;
        }
        let text = without_comments(line, &mut in_comment);
        if let Some(opened) = marker(&text) {
            states[index].text = text;
            states[index].fence_marker = true;
            fence = Some(opened);
            continue;
        }
        let tags = without_inline_code(&text);
        for token in DETAILS.find_iter(&tags) {
            if token.as_str().starts_with("</") {
                if let Some((start, true)) = details.pop() {
                    closed.push((start, index));
                }
            } else {
                details.push((index, !DETAILS_OPEN.is_match(token.as_str())));
            }
        }
        states[index].text = text;
    }
    for (start, end) in closed {
        for state in &mut states[start..=end] {
            state.hidden = true;
        }
    }
    (states, details.first().map(|(line, _)| line + 1))
}

fn visible_line(state: &LineState) -> &str {
    if state.hidden || state.fence || state.fence_marker {
        ""
    } else {
        &state.text
    }
}

/// The text with each closed code span replaced by spaces of the same length.
fn without_inline_code(text: &str) -> String {
    let runs = backtick_runs(text);
    let mut result = String::new();
    let mut offset = 0;
    let mut index = 0;
    while index < runs.len() {
        let (start, length) = runs[index];
        if let Some(closing) = (index + 1..runs.len()).find(|other| runs[*other].1 == length) {
            let end = runs[closing].0 + runs[closing].1;
            result.push_str(&text[offset..start]);
            result.push_str(&" ".repeat(end - start));
            offset = end;
            index = closing;
        }
        index += 1;
    }
    result + &text[offset..]
}

/// Remove HTML code contents, including a code element that spans lines.
fn without_html_code(text: &str, in_code: &mut bool) -> String {
    let mut result = String::new();
    let mut at = 0;
    for found in HTML_CODE.find_iter(text) {
        if !*in_code {
            result.push_str(&text[at..found.start()]);
        }
        *in_code = !found.as_str().starts_with("</");
        at = found.end();
    }
    if !*in_code {
        result.push_str(&text[at..]);
    }
    result
}

fn mutation_claim_text(text: &str) -> String {
    let text = without_inline_code(text);
    let text = LINK_LABEL.replace_all(&text, "$1");
    let text = BARE_URL.replace_all(&text, " ");
    let text = TAG.replace_all(&text, " ");
    EMPHASIS.replace_all(&text, "").into_owned()
}

/// An explicit affirmative mutation-pass claim in prose, not a semantic verdict.
fn mutation_pass_claim(text: &str) -> bool {
    let text = mutation_claim_text(text);
    MUTATION_CLAUSE.split(&text).any(|clause| {
        MUTATION_PASS
            .find_iter(clause)
            .any(|found| !MUTATION_NEGATION.is_match(&clause[..found.start()]))
    })
}

/// A current-sounding incomplete-mutation claim after that result was superseded.
fn stale_mutation_claim(text: &str, other_not_run: bool) -> bool {
    let text = mutation_claim_text(text);
    let clauses: Vec<&str> = MUTATION_CLAUSE.split(&text).collect();
    let introductory_history = clauses
        .first()
        .is_some_and(|first| HISTORICAL_INTRO.is_match(first));
    clauses.iter().enumerate().any(|(index, clause)| {
        (if other_not_run {
            MUTATION_TOOL_CAUSE.is_match(clause)
        } else {
            MUTATION_INCOMPLETE.is_match(clause)
        }) && !HISTORICAL.is_match(clause)
            && !(index == 1 && introductory_history)
    })
}

/// The text that the word rules count. Link labels count; targets and code do not.
fn countable(text: &str) -> String {
    let text = CODE_SPAN.replace_all(text, " ");
    let text = LINK_LABEL.replace_all(&text, "$1");
    let text = ANGLE_URL.replace_all(&text, " ");
    let text = BARE_URL.replace_all(&text, " ");
    let text = TAG.replace_all(&text, " ");
    let text = LEAD_MARK.replace(&text, "");
    MARKS.replace_all(&text, " ").into_owned()
}

/// Words, as a reader counts them.
pub(crate) fn word_count(text: &str) -> usize {
    WORD.find_iter(&countable(text)).count()
}

/// The sentences of `text`. An abbreviation or a version number does not end a sentence.
fn sentences(text: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut result = Vec::new();
    let mut start = 0;
    for (at, &(index, char)) in chars.iter().enumerate() {
        if !matches!(char, '.' | '?' | '!') {
            continue;
        }
        if chars
            .get(at + 1)
            .is_some_and(|(_, next)| !next.is_whitespace())
        {
            continue;
        }
        let end = index + char.len_utf8();
        let part = &text[start..end];
        if char == '.' && (ABBREVIATION.is_match(part) || VERSION.is_match(part)) {
            continue;
        }
        result.push(part);
        start = end;
    }
    if !text[start..].trim().is_empty() {
        result.push(&text[start..]);
    }
    result
}

pub(crate) fn is_heading(line: &str) -> bool {
    IS_HEADING.is_match(line)
}

fn is_bullet(line: &str) -> bool {
    BULLET.is_match(line)
}

pub(crate) fn is_prose(line: &str) -> bool {
    let text = line.trim();
    !text.is_empty()
        && !is_heading(line)
        && !is_bullet(line)
        && !["<", ">", "|", "```", "~~~"]
            .iter()
            .any(|start| text.starts_with(start))
}

/// Whether `text` starts a test run, after environment assignments and a `cd … &&`.
fn command_text(text: &str) -> bool {
    let mut value = text.trim();
    loop {
        let before = value;
        if let Some(found) = ENVIRONMENT.find(value) {
            value = &value[found.end()..];
        }
        if let Some(found) = CHANGE_DIRECTORY.find(value) {
            value = &value[found.end()..];
        }
        if value == before {
            break;
        }
    }
    TEST_RUNNERS.iter().any(|runner| {
        let mut words = value.split_whitespace();
        let parts: Vec<&str> = runner.split(' ').collect();
        let matched = parts.iter().all(|part| words.next() == Some(part));
        // A one-word runner needs an argument: a lone `pnpm` or `node` is a tool name.
        matched && (parts.len() > 1 || words.next().is_some())
    })
}

/// The level and the title of a heading line.
pub(crate) fn heading(line: &str) -> Option<(usize, &str)> {
    HEADING.captures(line).map(|found| {
        (
            found[1].len(),
            found.get(2).map_or("", |title| title.as_str()),
        )
    })
}

/// A heading title without emoji, punctuation or case, for matching.
pub(crate) fn heading_key(title: &str) -> String {
    title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_lowercase().next().unwrap_or(c)
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The visible headings of a template, as written, in order. Headings in comments, fences
/// and folded blocks do not count, nor does a heading with no letter or digit.
pub(crate) fn template_headings(template: &str) -> Vec<String> {
    let normalized = template.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let (states, _) = line_states(&lines);
    states
        .iter()
        .filter_map(|state| heading(visible_line(state)))
        .map(|(_, title)| title.trim().to_owned())
        .filter(|title| !heading_key(title).is_empty())
        .collect()
}

fn table_words(lines: &[&str]) -> usize {
    lines
        .iter()
        .filter(|line| line.trim_start().starts_with('|'))
        .map(|line| word_count(line))
        .sum()
}

/// Whether `target` is a blob URL of `spec` at a commit.
fn spec_url(target: &str, spec: &str) -> bool {
    let target = target.trim_start_matches('<').trim_end_matches('>');
    let Some(rest) = target.strip_prefix("https://") else {
        return false;
    };
    let Some((host, path)) = rest.split_once('/') else {
        return false;
    };
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let Some((repository, after)) = path.split_once("/blob/") else {
        return false;
    };
    let Some((commit, file)) = after.split_once('/') else {
        return false;
    };
    !host.is_empty()
        && repository
            .split('/')
            .filter(|part| !part.is_empty())
            .count()
            >= 2
        && (7..=64).contains(&commit.len())
        && commit
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        && file == spec
}

fn leading_spaces(line: &str) -> usize {
    line.chars().take_while(|c| c.is_whitespace()).count()
}

/// The budget of a section heading, when it has one.
fn section_budget(title: &str) -> Option<usize> {
    match heading_key(title).as_str() {
        "implementation" | "what changes" => Some(80),
        "testing" | "evidence" => Some(50),
        "unknowns" => Some(60),
        _ => None,
    }
}

/// Whether each visible line is in one of ADLC's follow-up sections: from the section's
/// heading to the next heading of its level or a higher one, and the rule before the first.
fn core_lines(visible: &[&str]) -> Vec<bool> {
    let mut inside: Option<usize> = None;
    let mut lines: Vec<bool> = visible
        .iter()
        .map(|line| {
            if let Some((level, title)) = heading(line) {
                if super::follow_ups::is_title(title) {
                    inside = Some(level);
                } else if inside.is_some_and(|section| level <= section) {
                    inside = None;
                }
            }
            inside.is_some()
        })
        .collect();
    // The horizontal rule that ADLC puts before its first section belongs to the sections.
    if let Some(first) = lines.iter().position(|core| *core)
        && let Some(rule) = (0..first)
            .rev()
            .find(|index| !visible[*index].trim().is_empty())
        && visible[rule].trim() == "---"
    {
        lines[rule] = true;
    }
    lines
}

/// Whether `line` is the fold of a finding card that ADLC writes: one line with the full text
/// escaped, so it holds no other tag.
fn is_card_fold(line: &str) -> bool {
    line.strip_prefix(super::follow_ups::CARD_FOLD_OPEN)
        .and_then(|rest| rest.strip_suffix("</details>"))
        .is_some_and(|text| !text.contains('<'))
}

/// The entry IDs in ADLC's own folded group, not in other folded content. Status lines and
/// other top-level folds may come before the group, but a nested group does not count.
fn folded_core_ids(states: &[LineState]) -> Vec<&str> {
    let mut pending = None;
    let mut inside = false;
    let mut depth = 0_usize;
    let mut entries = Vec::new();
    for state in states {
        if state.fence || state.fence_marker {
            continue;
        }
        let text = state.text.trim();
        let tags = without_inline_code(text);
        let outermost = depth == 0;
        for tag in DETAILS.find_iter(&tags) {
            if tag.as_str().starts_with("</") {
                depth = depth.saturating_sub(1);
            } else {
                depth += 1;
            }
        }
        let visible = visible_line(state);
        if let Some((_, title)) = heading(visible) {
            pending = super::follow_ups::titles()
                .into_iter()
                .find(|core| heading_key(title) == heading_key(core));
            inside = false;
            continue;
        }
        if let Some(group) = pending {
            let prefix = format!(
                "<details><summary>{} (",
                super::follow_ups::folded_title(group)
            );
            if outermost
                && state.hidden
                && text.starts_with(&prefix)
                && text.ends_with(")</summary>")
            {
                inside = true;
                pending = None;
            }
            continue;
        }
        if inside {
            // Core entries escape tags. A card's own fold line, with escaped text, may stand
            // between entries. Any other details tag ends recognition, so a nested or later
            // hidden block cannot supply an ID.
            if DETAILS.is_match(&tags) && !is_card_fold(text) {
                inside = false;
            } else if state.hidden
                && let Some((id, _)) = text
                    .strip_prefix("- **")
                    .and_then(|line| line.split_once("** ("))
            {
                entries.push(id);
            }
        }
    }
    entries
}

/// The problem when an agent's `text` holds a section or a block that only ADLC writes.
pub(crate) fn core_sections_problem(text: &str) -> Option<Problem> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let (states, _) = line_states(&lines);
    let visible: Vec<&str> = states.iter().map(visible_line).collect();
    // The stats block is folded, so look at every line that a code fence does not hold.
    let stats = states
        .iter()
        .position(|state| !state.fence && !state.fence_marker && forges_stats_block(&state.text));
    let section = visible.iter().position(|line| {
        heading(line).is_some_and(|(_, title)| super::follow_ups::is_title(title))
    });
    let (line, fix) = match (section, stats) {
        (Some(line), Some(other)) if other < line => (other, STATS_FIX),
        (Some(line), _) => (line, SECTION_FIX),
        (None, Some(line)) => (line, STATS_FIX),
        (None, None) => return None,
    };
    Some(Problem {
        rule: "core-sections",
        line: Some(line + 1),
        fix: fix.into(),
    })
}

const SECTION_FIX: &str = "Remove this section. ADLC writes the sections for the review findings that the run did not fix, and adds them when it saves the description.";
const STATS_FIX: &str = "Remove this block. ADLC keeps the run stats in the run report and writes the ADLC block itself when it saves the description.";

/// Whether a line opens a folded block with the title of ADLC's run stats block.
pub(crate) fn forges_stats_block(line: &str) -> bool {
    let squeezed: String = line
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>()
        .to_lowercase();
    let title: String = crate::run_stats::BLOCK_TITLE
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>()
        .to_lowercase();
    squeezed.contains(&format!("<summary>{title}</summary>"))
}

/// Every problem of `body` under `rules`. ADLC's follow-up sections count only for the
/// `review-findings` rule: no other rule reads them.
pub(crate) fn check(body: &str, rules: &Rules) -> Report {
    let normalized = body.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let (states, unclosed) = line_states(&lines);
    let everything: Vec<&str> = states.iter().map(visible_line).collect();
    let core = core_lines(&everything);
    let visible: Vec<&str> = everything
        .iter()
        .zip(&core)
        .map(|(line, core)| if *core { "" } else { *line })
        .collect();
    let mut report = Report::default();

    if rules.mutation_incomplete || rules.mutation_error_superseded || rules.mutation_off {
        let mut in_html_code = false;
        let mut quoted_fence: Option<(u8, usize)> = None;
        let mut in_list = false;
        for (index, state) in states.iter().enumerate() {
            if state.fence || state.fence_marker || core[index] {
                continue;
            }
            let marker = QUOTED_FENCE
                .captures(&state.text)
                .map(|found| (found[1].as_bytes()[0], found[1].len()));
            if let Some((kind, size)) = quoted_fence {
                if state.text.trim_start().starts_with('>') {
                    if marker.is_some_and(|(next, length)| next == kind && length >= size) {
                        quoted_fence = None;
                    }
                    continue;
                }
                quoted_fence = None;
            }
            if marker.is_some() {
                quoted_fence = marker;
                continue;
            }
            let indented = state.text.starts_with('\t') || state.text.starts_with("    ");
            let bullet = is_bullet(&state.text);
            if indented && !(bullet && in_list) {
                continue;
            }
            if bullet {
                in_list = true;
            } else if !state.text.trim().is_empty() {
                in_list = false;
            }
            let text = without_inline_code(&state.text);
            let text = without_html_code(&text, &mut in_html_code);
            if (rules.mutation_incomplete || rules.mutation_off) && mutation_pass_claim(&text) {
                report.refuse(
                    "mutation-not-passed",
                    Some(index + 1),
                    if rules.mutation_off {
                        "Remove the mutation-pass claim, or say that mutation testing was off for this run."
                    } else {
                        "Remove the mutation-pass claim, or say that mutation did not complete."
                    },
                );
                break;
            }
            if rules.mutation_error_superseded
                && stale_mutation_claim(&text, rules.mutation_other_not_run)
            {
                report.refuse(
                    "mutation-stale-error",
                    Some(index + 1),
                    "Remove the outdated mutation error, or say that it was an earlier attempt.",
                );
                break;
            }
        }
    }

    if let Some((path, headings)) = &rules.template {
        let found: Vec<String> = visible
            .iter()
            .filter_map(|line| heading(line))
            .map(|(_, title)| heading_key(title))
            .collect();
        let mut at = 0;
        for wanted in headings {
            let key = heading_key(wanted);
            if let Some(position) = found[at..].iter().position(|title| *title == key) {
                at += position + 1;
                continue;
            }
            let fix = if found.contains(&key) {
                format!(
                    "Move the heading \"{wanted}\": keep the headings of the repository's template `{path}` in its order."
                )
            } else {
                format!(
                    "Add the heading \"{wanted}\" of the repository's template `{path}`. Keep every template heading, in order; write \"N/A\" under one that does not apply."
                )
            };
            report.refuse("template-headings", None, fix);
            break;
        }
    }

    let content: Vec<&str> = states
        .iter()
        .zip(&core)
        .map(|(state, core)| {
            if *core || state.fence_marker {
                ""
            } else {
                state.text.as_str()
            }
        })
        .collect();
    let missing = missing_evidence(&content, &visible, &rules.evidence);
    if !missing.is_empty() {
        let names: Vec<String> = missing
            .iter()
            .map(|record| format!("\"{record}\""))
            .collect();
        report.refuse(
            "evidence",
            None,
            format!(
                "Record each outcome that the approved spec checks in the pull request: add a heading with its words and put the measured result or the report under it. Missing: {}.",
                names.join(", ")
            ),
        );
    }

    if let Some(index) = visible
        .iter()
        .position(|line| line.contains(super::early_draft::BANNER_TEXT))
    {
        report.refuse(
            "draft-banner",
            Some(index + 1),
            "Remove the draft warning of the early draft, and write the description by the guide.",
        );
    }

    if let Some(line) = unclosed {
        report.refuse(
            "unclosed-details",
            Some(line),
            "Close this `<details>` block with `</details>`.",
        );
    }

    if let Some(issue) = &rules.closing_issue
        && !has_closing_keyword(&visible, issue)
    {
        report.refuse(
            "closing-keyword",
            None,
            format!(
                "Add a GitHub closing keyword for the named issue, such as `Closes {}`.",
                issue.target()
            ),
        );
    }

    if let Some(spec) = &rules.spec {
        let example = rules.spec_url.as_deref().map_or_else(
            || format!("<blob URL of `{spec}` at the certified commit>"),
            str::to_owned,
        );
        let linked = lines.iter().any(|line| {
            LINK.captures_iter(line)
                .any(|found| spec_url(&found[2], spec))
        });
        if !linked {
            report.refuse(
                "spec-link",
                None,
                format!("Link the spec at a commit, not a branch: `- See [spec]({example}).`"),
            );
        } else {
            let headings: Vec<(usize, usize)> = visible
                .iter()
                .enumerate()
                .filter_map(|(index, line)| heading(line).map(|(level, _)| (level, index)))
                .collect();
            let highest = headings.iter().map(|(level, _)| *level).min();
            let second = headings
                .iter()
                .filter(|(level, _)| Some(*level) == highest)
                .nth(1)
                .map_or(visible.len(), |(_, index)| *index);
            let has_line = visible[..second].iter().enumerate().any(|(index, line)| {
                let Some(found) = SPEC_LINE.captures(line) else {
                    return false;
                };
                let indent = found[1].chars().count() + 2;
                let next = visible.get(index + 1).copied().unwrap_or_default();
                let continued = leading_spaces(next) >= indent && !next.trim().is_empty();
                !continued && spec_url(&found[2], spec)
            });
            if !has_line {
                report.refuse(
                    "spec-line",
                    None,
                    format!(
                        "Add `- See [spec]({example}).` as its own list item in the first section."
                    ),
                );
            }
        }
    }

    for (index, state) in states.iter().enumerate() {
        if state.fence || state.fence_marker || state.hidden || core[index] {
            continue;
        }
        let text = without_inline_code(&state.text);
        for found in LINK.captures_iter(&text) {
            let target = found[2].trim_start_matches('<').trim_end_matches('>');
            let lower = target.to_ascii_lowercase();
            if !["https:", "http:", "mailto:", "#"]
                .iter()
                .any(|start| lower.starts_with(start))
            {
                report.refuse(
                    "relative-link",
                    Some(index + 1),
                    "Replace this relative link with a full `https://` URL, such as a blob URL at a commit.",
                );
            }
        }
    }

    let lead = visible
        .iter()
        .map(|line| line.trim())
        .find(|text| !text.is_empty() && !is_heading(text));
    if !lead.is_some_and(is_prose) {
        report.refuse(
            "lead",
            None,
            "Start with a short prose paragraph about the intent: who asked, what hurt and what changes for them.",
        );
    }

    for (index, state) in states.iter().enumerate() {
        if state.hidden || state.fence_marker || core[index] {
            continue;
        }
        let command = if state.fence {
            command_text(&state.text)
        } else {
            INLINE_CODE
                .captures_iter(&state.text)
                .any(|found| command_text(&found[1]))
        };
        if command {
            report.refuse(
                "test-command",
                Some(index + 1),
                "Move this test command into a folded `<details>` block, and say what the tests prove instead.",
            );
        }
    }

    let mut testing: Option<usize> = None;
    let mut files: Vec<&str> = Vec::new();
    let mut first_file = None;
    for (index, line) in visible.iter().enumerate() {
        if let Some((level, title)) = heading(line) {
            if matches!(heading_key(title).as_str(), "testing" | "evidence") {
                testing = Some(level);
            } else if testing.is_some_and(|section| level <= section) {
                testing = None;
            }
            continue;
        }
        // A review finding cites its path. Its line is not a list of test files.
        if testing.is_some() && !names_an_id(line, &rules.finding_ids) {
            for found in TEST_FILE.find_iter(line) {
                if !files.contains(&found.as_str()) {
                    files.push(found.as_str());
                }
                first_file.get_or_insert(index + 1);
            }
        }
    }
    if files.len() > MAX_TEST_FILES {
        report.refuse(
            "test-file-list",
            first_file,
            "Replace the list of test files with what the tests prove.",
        );
    }

    let folded_ids = folded_core_ids(&states);
    let missing: Vec<&str> = rules
        .finding_ids
        .iter()
        .filter(|id| {
            !folded_ids.contains(&id.as_str())
                && !everything
                    .iter()
                    .any(|line| names_an_id(line, std::slice::from_ref(id)))
        })
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        report.refuse(
            "review-findings",
            None,
            format!(
                "Each review finding that the run did not fix needs a line that names its id, visible or in ADLC's folded group. ADLC writes these lines in its own sections when it saves the description: call done with `text` again, then run `gh pr edit` with the body file. Missing: {}.",
                missing.join(", ")
            ),
        );
    }

    for index in 1..visible.len() {
        let (previous, current) = (visible[index - 1], visible[index]);
        if previous.trim().is_empty() || current.trim().is_empty() {
            continue;
        }
        let nested = is_bullet(current)
            || ["|", "```", "~~~", "<"]
                .iter()
                .any(|start| current.trim_start().starts_with(start));
        let bullet_wrap = is_bullet(previous) && !nested && leading_spaces(current) >= 2;
        if (is_prose(previous) && is_prose(current)) || bullet_wrap {
            report.notice(
                "hard-wrap",
                Some(index + 1),
                "Join this paragraph onto one line.",
            );
            break;
        }
    }

    for (index, line) in visible.iter().enumerate() {
        if line.trim().is_empty() || is_heading(line) || line.trim_start().starts_with(['|', '>']) {
            continue;
        }
        if sentences(&countable(line))
            .iter()
            .any(|sentence| word_count(sentence) > MAX_SENTENCE_WORDS)
        {
            report.notice(
                "sentence-length",
                Some(index + 1),
                format!("Split this sentence: keep each one to {MAX_SENTENCE_WORDS} words."),
            );
        }
    }

    let mut paragraph = String::new();
    let mut paragraph_line = 0;
    for (index, line) in visible.iter().chain([&""]).enumerate() {
        if is_prose(line) {
            if paragraph.is_empty() {
                paragraph_line = index + 1;
            } else {
                paragraph.push(' ');
            }
            paragraph.push_str(line);
            continue;
        }
        if word_count(&paragraph) > MAX_PARAGRAPH_WORDS {
            report.notice(
                "paragraph-length",
                Some(paragraph_line),
                format!("Split this paragraph: keep each one to {MAX_PARAGRAPH_WORDS} words."),
            );
        }
        paragraph.clear();
    }

    let mut bullet = String::new();
    let mut bullet_line = 0;
    for (index, line) in visible.iter().chain([&""]).enumerate() {
        if !bullet.is_empty() && !is_bullet(line) && leading_spaces(line) >= 2 {
            bullet.push(' ');
            bullet.push_str(line.trim());
            continue;
        }
        if word_count(&bullet) > MAX_BULLET_WORDS {
            report.notice(
                "bullet-length",
                Some(bullet_line),
                format!("Shorten this list item to {MAX_BULLET_WORDS} words."),
            );
        }
        bullet.clear();
        if is_bullet(line) {
            bullet.push_str(line);
            bullet_line = index + 1;
        }
    }

    for (index, line) in visible.iter().enumerate() {
        let Some((level, title)) = heading(line) else {
            continue;
        };
        let Some(budget) = section_budget(title) else {
            continue;
        };
        let end = (index + 1..visible.len())
            .find(|next| heading(visible[*next]).is_some_and(|(other, _)| other <= level))
            .unwrap_or(visible.len());
        let content: Vec<&str> = visible[index + 1..end]
            .iter()
            .copied()
            .filter(|line| !is_heading(line))
            .collect();
        let allowance = table_words(&content).min(ARTIFACT_ALLOWANCE);
        if word_count(&content.join("\n")) > budget + allowance {
            report.notice(
                "section-length",
                Some(index + 1),
                format!(
                    "Shorten this section to {budget} words, plus up to {ARTIFACT_ALLOWANCE} words of tables: move detail to the spec or a folded block."
                ),
            );
        }
    }

    let allowance = table_words(&visible).min(ARTIFACT_ALLOWANCE);
    if word_count(&visible.join("\n")) > MAX_BODY_WORDS + allowance {
        report.notice(
            "body-length",
            None,
            format!(
                "Shorten the description to {MAX_BODY_WORDS} visible words, plus up to {ARTIFACT_ALLOWANCE} words of tables: move detail to the spec or a folded block."
            ),
        );
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = ".adlc/changes/T-1/spec.md";
    const SPEC_URL: &str =
        "https://github.com/example/project/blob/4f1c2d3/.adlc/changes/T-1/spec.md";

    /// A description that follows the guide.
    fn good() -> String {
        format!(
            "## Why\n\nThis change keeps a draft when the network drops. Writers no longer lose text.\n\n- The save tries again three times before it gives up.\n- See [spec]({SPEC_URL}).\n\n| Case | Before | After | Verdict |\n| --- | --- | --- | --- |\n| Offline save | Text lost | Text kept | Better |\n\n## Evidence\n\n- CI proved that the retry keeps the draft.\n\n<details>\n<summary>Test commands</summary>\n\n`cargo test -p editor draft`\n\n</details>\n\n## Unknowns\n\n- None known.\n"
        )
    }

    /// `n` distinct words, so no rule sees a repeated token.
    fn words(n: usize, stem: &str) -> String {
        (0..n)
            .map(|i| format!("{stem}{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// `n` list items of 10 distinct words each.
    fn bullets(n: usize, stem: &str) -> String {
        (0..n)
            .map(|i| format!("- {}.", words(10, &format!("{stem}{i}x"))))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The good description with `extra` in a Notes section, which has no budget.
    fn with_section(extra: &str) -> String {
        good().replace(
            "## Unknowns",
            &format!("## Notes\n\n{extra}\n\n## Unknowns"),
        )
    }

    fn rules(template: &[&str]) -> Rules {
        Rules {
            template: (!template.is_empty()).then(|| {
                (
                    ".github/pull_request_template.md".to_owned(),
                    template.iter().map(|title| (*title).to_owned()).collect(),
                )
            }),
            spec: Some(SPEC.into()),
            spec_url: Some(SPEC_URL.into()),
            closing_issue: None,
            finding_ids: vec![],
            evidence: vec![],
            mutation_incomplete: false,
            mutation_error_superseded: false,
            mutation_other_not_run: false,
            mutation_off: false,
        }
    }

    /// The rules of a run whose spec checks these outcomes in the pull request.
    fn with_evidence(records: &[&str]) -> Rules {
        Rules {
            evidence: records.iter().map(|record| (*record).to_owned()).collect(),
            ..rules(&[])
        }
    }

    /// The rules of a run with these review findings that it does not fix.
    fn with_ids(ids: &[&str]) -> Rules {
        Rules {
            finding_ids: ids.iter().map(|id| (*id).to_owned()).collect(),
            ..rules(&[])
        }
    }

    fn names(problems: &[Problem]) -> Vec<&'static str> {
        problems.iter().map(|problem| problem.rule).collect()
    }

    #[test]
    fn a_core_section_in_the_agents_text_is_refused() {
        for (name, text, line) in [
            ("none", "## Why\n\nText.\n", None),
            (
                "follow-ups",
                "## Why\n\nText.\n\n## ADLC follow-ups\n\n- R1\n",
                Some(5),
            ),
            (
                "emoji and case",
                "## Why\n\n## 🧭 adlc: Not fixed\n",
                Some(3),
            ),
            ("in a fence", "```\n## ADLC: disputed\n```\n", None),
            (
                "in a fold",
                "<details>\n\n## ADLC: disputed\n\n</details>\n",
                None,
            ),
            ("another title", "## ADLC notes\n\n## Not fixed\n", None),
        ] {
            assert_eq!(
                core_sections_problem(text).map(|problem| problem.line),
                line.map(Some),
                "{name}"
            );
        }
    }

    #[test]
    fn each_rule_refuses_or_notices_once() {
        let see = format!("- See [spec]({SPEC_URL}).");
        let no_spec = Rules {
            spec: None,
            ..rules(&[])
        };
        type Case<'a> = (&'a str, String, Rules, &'a [&'a str], &'a [&'a str]);
        let cases: Vec<Case> = vec![
            ("good", good(), rules(&[]), &[], &[]),
            ("crlf", good().replace('\n', "\r\n"), rules(&[]), &[], &[]),
            (
                "template headings with emoji and case",
                good(),
                rules(&["🧩 why", "✅ EVIDENCE", "❓ Unknowns"]),
                &[],
                &[],
            ),
            (
                "evidence under its heading",
                with_section("### Cold and warm build times\n\n| Build | Before | After |\n| --- | --- | --- |\n| Cold | 90 s | 60 s |"),
                with_evidence(&["Cold and warm build times."]),
                &[],
                &[],
            ),
            (
                "evidence folded under its heading",
                with_section("### cold and warm BUILD times\n\n<details>\n<summary>Times</summary>\n\nCold: 60 s.\n\n</details>"),
                with_evidence(&["Cold and warm build times"]),
                &[],
                &[],
            ),
            (
                "evidence heading missing",
                good(),
                with_evidence(&["Cold and warm build times"]),
                &["evidence"],
                &[],
            ),
            (
                "evidence heading with nothing under it",
                with_section("### Cold and warm build times\n\n### Other"),
                with_evidence(&["Cold and warm build times"]),
                &["evidence"],
                &[],
            ),
            (
                "evidence heading in a fold",
                with_section("<details>\n<summary>More</summary>\n\n### Cold and warm build times\n\nCold: 60 s.\n\n</details>"),
                with_evidence(&["Cold and warm build times"]),
                &["evidence"],
                &[],
            ),
            (
                "evidence over an empty fold and a rule",
                with_section("### Cold and warm build times\n\n<details>\n<summary>Times</summary>\n\n</details>\n\n---\n\n```\n```"),
                with_evidence(&["Cold and warm build times"]),
                &["evidence"],
                &[],
            ),
            (
                "evidence heading with more words",
                with_section("### Cold and warm build times today\n\nCold: 60 s."),
                with_evidence(&["Cold and warm build times"]),
                &["evidence"],
                &[],
            ),
            (
                "evidence under a comment only",
                with_section("### Cold and warm build times\n\n<!-- Cold: 60 s. -->"),
                with_evidence(&["Cold and warm build times"]),
                &["evidence"],
                &[],
            ),
            (
                "template heading missing",
                good(),
                rules(&["Why", "🛠️ Implementation", "Evidence"]),
                &["template-headings"],
                &[],
            ),
            (
                "template headings out of order",
                good(),
                rules(&["Unknowns", "Why"]),
                &["template-headings"],
                &[],
            ),
            (
                "template heading in a fold",
                with_section("<details>\n<summary>More</summary>\n\n## Risks\n\n</details>"),
                rules(&["Why", "Risks"]),
                &["template-headings"],
                &[],
            ),
            (
                "no spec link",
                good().replace(&format!("[spec]({SPEC_URL})"), "spec"),
                rules(&[]),
                &["spec-link"],
                &[],
            ),
            (
                "spec link at a branch",
                good().replace("4f1c2d3", "main"),
                rules(&[]),
                &["spec-link"],
                &[],
            ),
            (
                "spec link of another run",
                good().replace("T-1/spec.md", "T-2/spec.md"),
                rules(&[]),
                &["spec-link"],
                &[],
            ),
            (
                "spec link without the rules",
                good().replace(&format!("[spec]({SPEC_URL})"), "spec"),
                no_spec,
                &[],
                &[],
            ),
            (
                "spec line in prose",
                good().replace(&see, &format!("- The [spec]({SPEC_URL}) has the details.")),
                rules(&[]),
                &["spec-line"],
                &[],
            ),
            (
                "spec line with more text",
                good().replace(&see, &format!("{see} It has the design.")),
                rules(&[]),
                &["spec-line"],
                &[],
            ),
            (
                "spec line late",
                good().replace(&format!("{see}\n"), "").replace(
                    "- CI proved that the retry keeps the draft.",
                    &format!("- CI proved that the retry keeps the draft.\n{see}"),
                ),
                rules(&[]),
                &["spec-line"],
                &[],
            ),
            (
                "spec line under a sub-heading of the first section",
                good().replace(&format!("{see}\n"), "").replace(
                    "| Case |",
                    &format!("### What's in it\n\n{see}\n\n| Case |"),
                ),
                rules(&[]),
                &[],
                &[],
            ),
            (
                "lead is a list",
                good().replace(
                    "This change keeps a draft when the network drops. Writers no longer lose text.\n\n",
                    "",
                ),
                rules(&[]),
                &["lead"],
                &[],
            ),
            (
                "lead after a comment",
                format!("<!-- Write the summary. -->\n{}", good()),
                rules(&[]),
                &[],
                &[],
            ),
            (
                "relative link",
                with_section("See [the hook](src/hooks/save.ts) for more."),
                rules(&[]),
                &["relative-link"],
                &[],
            ),
            (
                "anchor and mail links",
                with_section("See [above](#why) or [mail](mailto:team@example.com) for more."),
                rules(&[]),
                &[],
                &[],
            ),
            (
                "relative link in a fold or in code",
                with_section(
                    "Run `[a](b)` once.\n\n<details>\n<summary>More</summary>\n\n[hook](src/a.rs)\n\n</details>",
                ),
                rules(&[]),
                &[],
                &[],
            ),
            (
                "named issue without closing keyword is refused",
                with_section("See issue #42 for background."),
                Rules {
                    closing_issue: Some(ClosingIssue {
                        number: 42,
                        repository: Some("example/project".into()),
                        same_repo: true,
                    }),
                    ..rules(&[])
                },
                &["closing-keyword"],
                &[],
            ),
            (
                "named issue closed with Closes #N passes",
                with_section("Closes #42."),
                Rules {
                    closing_issue: Some(ClosingIssue {
                        number: 42,
                        repository: Some("example/project".into()),
                        same_repo: true,
                    }),
                    ..rules(&[])
                },
                &[],
                &[],
            ),
            (
                "named issue closed with Resolves: owner/repo#N passes",
                with_section("Resolves: Example/Project#42"),
                Rules {
                    closing_issue: Some(ClosingIssue {
                        number: 42,
                        repository: Some("example/project".into()),
                        same_repo: true,
                    }),
                    ..rules(&[])
                },
                &[],
                &[],
            ),
            (
                "named issue closed with full GitHub URL passes",
                with_section("Fixes https://github.com/example/project/issues/42/"),
                Rules {
                    closing_issue: Some(ClosingIssue {
                        number: 42,
                        repository: Some("example/project".into()),
                        same_repo: true,
                    }),
                    ..rules(&[])
                },
                &[],
                &[],
            ),
            (
                "closing keyword for another issue number (#420) does not match #42",
                with_section("Closes #420."),
                Rules {
                    closing_issue: Some(ClosingIssue {
                        number: 42,
                        repository: Some("example/project".into()),
                        same_repo: true,
                    }),
                    ..rules(&[])
                },
                &["closing-keyword"],
                &[],
            ),
            (
                "closing keyword inside inline code, comment or fence does not count",
                with_section("`Closes #42` <!-- Fixes #42 -->\n\n```\nResolves #42\n```"),
                Rules {
                    closing_issue: Some(ClosingIssue {
                        number: 42,
                        repository: Some("example/project".into()),
                        same_repo: true,
                    }),
                    ..rules(&[])
                },
                &["closing-keyword"],
                &[],
            ),
            (
                "cross-repo named issue rejects bare #N and accepts owner/repo#N",
                with_section("Closes #42."),
                Rules {
                    closing_issue: Some(ClosingIssue {
                        number: 42,
                        repository: Some("other/repo".into()),
                        same_repo: false,
                    }),
                    ..rules(&[])
                },
                &["closing-keyword"],
                &[],
            ),
            (
                "cross-repo named issue closed with owner/repo#N passes",
                with_section("Fixes other/repo#42."),
                Rules {
                    closing_issue: Some(ClosingIssue {
                        number: 42,
                        repository: Some("other/repo".into()),
                        same_repo: false,
                    }),
                    ..rules(&[])
                },
                &[],
                &[],
            ),
            (
                "the early draft banner is kept",
                with_section(&format!(
                    "> [!WARNING]\n> {}",
                    super::super::early_draft::BANNER_TEXT
                )),
                rules(&[]),
                &["draft-banner"],
                &[],
            ),
            (
                "unclosed details",
                with_section("<details>\n<summary>Oops</summary>\n\nText."),
                rules(&[]),
                &["unclosed-details"],
                &[],
            ),
            (
                "open details shows its command",
                with_section(
                    "<details open>\n<summary>Commands</summary>\n\n`pnpm test`\n\n</details>",
                ),
                rules(&[]),
                &["test-command"],
                &[],
            ),
            (
                "fenced command",
                with_section("```bash\ncargo nextest run -p editor\n```"),
                rules(&[]),
                &["test-command"],
                &[],
            ),
            (
                "command after environment and cd",
                with_section("Run `FOO=1 cd app && vitest run` to see it."),
                rules(&[]),
                &["test-command"],
                &[],
            ),
            (
                "tool names are not commands",
                with_section("The `pnpm` lockfile and the `node` binary stay."),
                rules(&[]),
                &[],
                &[],
            ),
            (
                "three test files under Evidence",
                good().replace(
                    "- CI proved that the retry keeps the draft.",
                    "- `save.test.ts` covers retries.\n- `draft.test.ts` covers drafts.\n- `offline.spec.ts` covers offline.",
                ),
                rules(&[]),
                &["test-file-list"],
                &[],
            ),
            (
                "review findings in their groups, under Evidence",
                good().replace(
                    "- CI proved that the retry keeps the draft.",
                    "- CI proved that the retry keeps the draft.\n\n### Not fixed\n\n- R4 (medium) `src/save.ts:9`: the retry count is not logged.\n\n### Disputed\n\n- R2 (high) `save.test.ts:3`: the verifier found the timeout covered.\n\n### Follow-ups\n\n- R1 (low) `draft.test.ts:7` and S1 (low) `offline.spec.ts:2`: name the cases.",
                ),
                with_ids(&["R1", "R2", "R4", "S1"]),
                &[],
                &[],
            ),
            (
                "ADLC's sections skip every length and link rule and name the ids",
                format!(
                    "{}\n\n---\n\n## ADLC\n\n<small>To act on a follow-up, ask your agent to \"fix R1\".</small>\n\n- **R1** (🟡 low): [a.rs:3](https://github.com/example/project/blob/4f1c2d3/src/a.rs#L3)\n    - {} `pnpm test x` [b](rel/path) save.test.ts a.test.ts b.test.ts\n  {}\n- **S1** (🟡 low): src/b.rs:1\n    - {}\n- **S2** (🟡 low): src/c.rs:1\n    - {}\n",
                    good(),
                    words(60, "x"),
                    words(60, "y"),
                    words(60, "z"),
                    words(60, "w"),
                ),
                with_ids(&["R1", "S1", "S2"]),
                &[],
                &[],
            ),
            (
                "folded core entries name each ID even when the hint names only the first",
                format!("{}\n\n## ADLC: disputed\n\n<details><summary>ADLC: disputed (🔴 1 high, 🟡 1 low)</summary>\n\n- **R1** (high) a:1: Text. Verifier reason: Done.\n- **S2** (low) b:2: Text.\n\n</details>\n\n<small>Fix R1.</small>\n", good()),
                with_ids(&["R1", "S2"]),
                &[],
                &[],
            ),
            (
                "folded follow-ups after mutation off name the finding",
                format!("{}\n\n## ADLC\n\n🧬 Mutation testing did not run (off).\n\n<details><summary>ADLC follow-ups (🟡 1 low)</summary>\n\n- **R1** (low) a:1: Text.\n\n</details>\n", good()),
                with_ids(&["R1"]),
                &[],
                &[],
            ),
            (
                "folded follow-ups after a separate failed-tests fold name the finding",
                format!("{}\n\n## ADLC\n\n⚠️ Build failed on the base.\n\n<details><summary>More failed tests</summary>\n\n- test one\n\n</details>\n\n<details><summary>ADLC follow-ups (🟡 1 low)</summary>\n\n- **R1** (low) a:1: Text.\n\n</details>\n", good()),
                with_ids(&["R1"]),
                &[],
                &[],
            ),
            (
                "a group nested in another fold does not name an ID",
                format!("{}\n\n## ADLC\n\n<details><summary>Other</summary>\n\n<details><summary>ADLC follow-ups (🟡 1 low)</summary>\n\n- **R1** (low) a:1: Hidden.\n\n</details>\n</details>\n", good()),
                with_ids(&["R1"]),
                &["review-findings"],
                &[],
            ),
            (
                "inline code does not close an unrelated fold",
                format!("{}\n\n## ADLC\n\n<details><summary>Other</summary>\n\n`</details>`\n\n<details><summary>ADLC follow-ups (🟡 1 low)</summary>\n\n- **R1** (low) a:1: Hidden.\n\n</details>\n</details>\n", good()),
                with_ids(&["R1"]),
                &["review-findings"],
                &[],
            ),
            (
                "inline code does not open a fold before follow-ups",
                format!("{}\n\n## ADLC\n\nUse `<details>` for more.\n\n<details><summary>ADLC follow-ups (🟡 1 low)</summary>\n\n- **R1** (low) a:1: Text.\n\n</details>\n", good()),
                with_ids(&["R1"]),
                &[],
                &[],
            ),
            (
                "a group after another heading does not name an ID",
                format!("{}\n\n## ADLC\n\n🧬 Mutation testing did not run (off).\n\n## Other\n\n<details><summary>ADLC follow-ups (🟡 1 low)</summary>\n\n- **R1** (low) a:1: Hidden.\n\n</details>\n", good()),
                with_ids(&["R1"]),
                &["review-findings"],
                &[],
            ),
            (
                "a table row in a core group does not name an ID",
                format!("{}\n\n## ADLC\n\n<details><summary>ADLC follow-ups (🟡 1 low)</summary>\n\n| ID | Severity | Where | Follow-up |\n|---|---|---|---|\n| **R1** | 🟡 low | a:1 | Hidden. |\n\n</details>\n", good()),
                with_ids(&["R1"]),
                &["review-findings"],
                &[],
            ),
            (
                "another fold under a core heading does not name an ID",
                format!("{}\n\n## ADLC follow-ups\n\n<details><summary>Other notes</summary>\n\n- **R1** (low) a:1: Hidden.\n\n</details>\n", good()),
                with_ids(&["R1"]),
                &["review-findings"],
                &[],
            ),
            (
                "a group summary under another heading does not name an ID",
                with_section("<details><summary>ADLC follow-ups (🟡 1 low)</summary>\n\n- **R1** (low) a:1: Hidden.\n\n</details>"),
                with_ids(&["R1"]),
                &["review-findings"],
                &[],
            ),
            (
                "a nested fold in a core group does not name an ID",
                format!("{}\n\n## ADLC follow-ups\n\n<details><summary>ADLC follow-ups (🟡 1 low)</summary>\n\n<details><summary>Other</summary>\n\n- **R1** (low) a:1: Hidden.\n\n</details>\n</details>\n", good()),
                with_ids(&["R1"]),
                &["review-findings"],
                &[],
            ),
            (
                "comments fences and non-entry text in a core group do not name an ID",
                format!("{}\n\n## ADLC follow-ups\n\n<details><summary>ADLC follow-ups (🟡 1 low)</summary>\n\n<!-- - **R1** -->\n\n```text\n- **R1** (low) a:1: Hidden.\n```\n\nR1 is mentioned.\n\n- **R2** (low) a:1: Other. See R1.\n\n</details>\n", good()),
                with_ids(&["R1"]),
                &["review-findings"],
                &[],
            ),
            (
                "a mismatched core group summary does not name an ID",
                format!("{}\n\n## ADLC: disputed\n\n<details><summary>ADLC follow-ups (🟡 1 low)</summary>\n\n- **R1** (low) a:1: Hidden.\n\n</details>\n", good()),
                with_ids(&["R1"]),
                &["review-findings"],
                &[],
            ),
            (
                "ADLC's stats block after its rule, with no section, counts against nothing",
                format!(
                    "{}\n\n---\n\n<details><summary>ADLC run stats</summary>\n\n| Phase | Wall |\n|---|---|\n| P1 Plan | {} |\n\n</details>\n",
                    good(),
                    words(80, "x"),
                ),
                with_ids(&[]),
                &[],
                &[],
            ),
            (
                "a section that is not ADLC's still counts against the budgets",
                format!(
                    "{}\n\n## ADLC notes\n\n- **R1** (low): {}\n",
                    good(),
                    words(80, "x"),
                ),
                with_ids(&["R1"]),
                &[],
                &["sentence-length", "bullet-length"],
            ),
            (
                "no review finding asks for no group",
                good(),
                with_ids(&[]),
                &[],
                &[],
            ),
            (
                "a review finding id is missing",
                good().replace("- None known.", "- R1 (low) `src/a.rs:3`: rename the helper."),
                with_ids(&["R1", "S2"]),
                &["review-findings"],
                &[],
            ),
            (
                "a review finding id only in a fold or as part of a word",
                good().replace(
                    "`cargo test -p editor draft`",
                    "`cargo test -p editor draft`\n\nR1 was fixed.",
                )
                .replace("- None known.", "- See R10 and xR1."),
                with_ids(&["R1"]),
                &["review-findings"],
                &[],
            ),
            (
                "two test files under Evidence",
                good().replace(
                    "- CI proved that the retry keeps the draft.",
                    "- `save.test.ts` covers retries.\n- `draft.test.ts` covers drafts.",
                ),
                rules(&[]),
                &[],
                &[],
            ),
            (
                "hard wrap",
                good().replace(
                    "drops. Writers no longer lose text.",
                    "drops.\nWriters no longer lose text.",
                ),
                rules(&[]),
                &[],
                &["hard-wrap"],
            ),
            (
                "long sentence",
                with_section(&format!("{}.", words(MAX_SENTENCE_WORDS + 1, "w"))),
                rules(&[]),
                &[],
                &["sentence-length"],
            ),
            (
                "sentence at the limit",
                with_section(&format!("{}.", words(MAX_SENTENCE_WORDS, "w"))),
                rules(&[]),
                &[],
                &[],
            ),
            (
                "abbreviations and versions do not end a sentence",
                with_section(&format!(
                    "Use a plain word, e.g. {}, and version v1.2.3 of {}.",
                    words(10, "e"),
                    words(8, "v")
                )),
                rules(&[]),
                &[],
                &["sentence-length"],
            ),
            (
                "link targets do not count",
                with_section(&format!(
                    "{} [see](https://example.com/a/very/long/path/that/is/not/words).",
                    words(MAX_SENTENCE_WORDS - 2, "w")
                )),
                rules(&[]),
                &[],
                &[],
            ),
            (
                "long paragraph",
                with_section(&format!(
                    "{}. {}. {}. {}.",
                    words(10, "a"),
                    words(10, "b"),
                    words(10, "c"),
                    words(11, "d")
                )),
                rules(&[]),
                &[],
                &["paragraph-length"],
            ),
            (
                "long list item",
                with_section(&format!(
                    "- {}. {}. {}.",
                    words(10, "a"),
                    words(10, "b"),
                    words(11, "c")
                )),
                rules(&[]),
                &[],
                &["bullet-length"],
            ),
            (
                "long Evidence section",
                good().replace(
                    "- CI proved that the retry keeps the draft.",
                    &bullets(6, "t"),
                ),
                rules(&[]),
                &[],
                &["section-length"],
            ),
            (
                "long body",
                with_section(&bullets(25, "t")),
                rules(&[]),
                &[],
                &["body-length"],
            ),
            (
                "folded, fenced and commented words do not count",
                with_section(&format!(
                    "<details>\n<summary>More</summary>\n\n{}\n\n</details>\n\n```text\n{}\n```\n\n<!--\n{}\n-->",
                    bullets(30, "h"),
                    bullets(30, "f"),
                    bullets(30, "c")
                )),
                rules(&[]),
                &[],
                &[],
            ),
        ];
        for (name, body, rules, refusals, notices) in cases {
            let report = check(&body, &rules);
            assert_eq!(names(&report.refusals), refusals, "{name}: {report:?}");
            // The evidence refusal names each outcome that the description does not record.
            if let Some(problem) = report.refusals.iter().find(|p| p.rule == "evidence") {
                assert!(
                    rules
                        .evidence
                        .iter()
                        .all(|record| problem.fix.contains(record.as_str())),
                    "{name}: {problem:?}"
                );
            }
            assert_eq!(names(&report.notices), notices, "{name}: {report:?}");
        }
        for (name, text, active, rejected) in [
            ("sentence", "Mutation passed.", true, true),
            (
                "compound",
                "Build, lint, and mutation testing passed.",
                true,
                true,
            ),
            (
                "earlier negation",
                "No errors, mutation check passed.",
                true,
                true,
            ),
            (
                "contrast",
                "Build did not fail; mutation passed.",
                true,
                true,
            ),
            ("emphasis", "**Mutation step passed** on CI.", true, true),
            (
                "pre-nominal",
                "The run recorded a passing mutation check.",
                true,
                true,
            ),
            ("label", "- **Mutation check**: pass", true, true),
            ("table", "| Mutation testing | ✅ Pass |", true, true),
            (
                "fold",
                "<details>\n<summary>Checks</summary>\nMutation passed.\n</details>",
                true,
                true,
            ),
            ("negative", "Mutation did not pass.", true, false),
            (
                "prohibition",
                "Do not report a passing mutation check.",
                true,
                false,
            ),
            ("no pass", "Continues without a mutation pass.", true, false),
            ("inline code", "`mutation passed`", true, false),
            ("fence", "```text\nmutation passed\n```", true, false),
            ("comment", "<!-- mutation passed -->", true, false),
            ("inactive", "Mutation passed.", false, false),
        ] {
            // A tool error and mutation off guard the same claims.
            for rules in [
                Rules {
                    mutation_incomplete: active,
                    ..rules(&[])
                },
                Rules {
                    mutation_off: active,
                    ..rules(&[])
                },
            ] {
                let report = check(&with_section(text), &rules);
                assert_eq!(
                    names(&report.refusals).contains(&"mutation-not-passed"),
                    rejected,
                    "{name}: {report:?}"
                );
            }
        }

        let mut mutation_claim_problems = Vec::new();
        for (name, text, rejected) in [
            ("present-tense plural", "Mutation tests pass.", true),
            ("present-tense singular", "The mutation check passes.", true),
            ("present-tense succeeds", "Mutation testing succeeds.", true),
            ("present progressive", "Mutation testing is passing.", true),
            ("present perfect", "Mutation tests have passed.", true),
            ("present negative", "Mutation tests do not pass.", false),
            ("nested list", "- Checks:\n    - Mutation tests pass.", true),
            ("indented code bullet", "    - Mutation passed.", false),
            (
                "quoted fence",
                "> ```text\n> Mutation passed.\n> ```",
                false,
            ),
            (
                "unclosed quoted fence",
                "> ```text\n> sample\nMutation passed.",
                true,
            ),
            ("indented code", "    Mutation passed.", false),
            ("tab-indented code", "\tMutation passed.", false),
            ("inline html code", "<code>Mutation passed.</code>", false),
            (
                "code tag in inline code",
                "`<code>`\nMutation tests pass.",
                true,
            ),
            (
                "multiline html code",
                "<code>\nMutation passed.\n</code>",
                false,
            ),
            (
                "html code and visible claim",
                "<code>Mutation passed.</code> Mutation tests pass.",
                true,
            ),
            (
                "markdown link title",
                "See [the report](https://example.invalid/report \"Mutation passed.\").",
                false,
            ),
            (
                "markdown link target",
                "See [the report](https://example.invalid/Mutation%20passed).",
                false,
            ),
            (
                "markdown link visible label",
                "[Mutation tests pass](https://example.invalid/report).",
                true,
            ),
        ] {
            let rules = Rules {
                mutation_incomplete: true,
                ..rules(&[])
            };
            let report = check(&with_section(text), &rules);
            let found = names(&report.refusals).contains(&"mutation-not-passed");
            if found != rejected {
                mutation_claim_problems.push(format!("{name}: {report:?}"));
            }
        }
        assert!(
            mutation_claim_problems.is_empty(),
            "{}",
            mutation_claim_problems.join("\n")
        );
        for (name, text, rejected) in [
            (
                "current then history",
                "Mutation did not complete; previous checks passed.",
                true,
            ),
            (
                "earlier result",
                "Earlier, mutation did not complete.",
                false,
            ),
            (
                "same-clause history",
                "The previous mutation did not complete.",
                false,
            ),
        ] {
            let rules = Rules {
                mutation_error_superseded: true,
                ..rules(&[])
            };
            let report = check(&with_section(text), &rules);
            assert_eq!(
                names(&report.refusals).contains(&"mutation-stale-error"),
                rejected,
                "{name}: {report:?}"
            );
        }
    }

    #[test]
    fn words_skip_code_link_targets_and_markup() {
        for (text, expected) in [
            ("one two three", 3),
            ("[see this](https://example.com/a/b/c)", 2),
            ("use `cargo test --all` now", 2),
            ("<b>bold</b> text", 2),
            ("- item one", 2),
            ("it's v1.2 fine", 3),
            ("go https://example.com/a/b now", 2),
            ("| a | b |", 2),
        ] {
            assert_eq!(word_count(text), expected, "{text}");
        }
    }

    #[test]
    fn template_headings_skip_comments_fences_and_folds() {
        let template = "## 🧩 Summary\n\n<!-- ## Hidden -->\n\n```md\n## Fenced\n```\n\n<details>\n<summary>x</summary>\n\n## Folded\n\n</details>\n\n### ✅ What it solves\n\n## ❓\n";
        assert_eq!(
            template_headings(template),
            ["🧩 Summary", "✅ What it solves"]
        );
    }
}
