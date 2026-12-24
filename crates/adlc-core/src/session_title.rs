use crate::settings::{first_title_line, scrub_title, short_title, title_chars};

const WIDTH: usize = 80;
const SEP: &str = " · ";

/// The plain action of a dispatch, by step and role. The step `*` matches every step, and the
/// first match wins. Actions stay short: child titles show in a narrow sidebar.
/// A reviewer dispatch names its reviewer instead.
const ACTIONS: &[(&str, &str, &str)] = &[
    ("plan", "planner", "Write plan"),
    ("questions", "planner", "Update plan"),
    ("plan-approval", "planner", "Revise plan"),
    // The judge of words that the owner typed in the approval prompt.
    ("plan-approval", "judge", "Read approval"),
    ("premortem", "premortem", "List risks"),
    ("test-first", "builder", "Write tests"),
    ("base-proof", "builder", "Repair tests"),
    ("build", "builder", "Write code"),
    ("static-checks", "builder", "Fix checks"),
    ("mutation", "builder", "Harden tests"),
    ("review", "verifier", "Verify"),
    ("review", "fixer", "Fix"),
    ("second-opinion", "verifier", "Verify 2nd"),
    ("second-opinion", "fixer", "Fix 2nd"),
    ("*", "judge", "Pick checks"),
    // The judge that picks related tests at `build` and `static-checks`. A title key only: its
    // dispatch role is `judge`, so this key keeps its title apart from the judge of the diff.
    ("*", RELATED_TESTS, "Pick tests"),
    // The judge at `start` of whether the request is about the branch's existing commits.
    ("*", RELATION, "Check branch commits"),
    // The judge of whether a reviewer needs an architecture tour.
    ("*", TOUR, "Decide tour"),
    // The judge that shortens review findings for the pull request footer.
    ("*", FOOTER_SUMMARY, "Shorten findings"),
    // The judge of which changed files a practice measurement needs.
    ("*", MEASURE_FILES, "Pick files"),
    // The judge that sorts a blocker report before any owner question.
    ("*", BLOCKER_JUDGE, "Sort blocker"),
    // The cheap fallback of the blocker-report judge.
    ("*", BLOCKER_FALLBACK, "Sort blocker cheap"),
    // The judge of whether a run in a long chat starts in a fresh session.
    ("*", LONG_CHAT_JUDGE, "Choose session"),
    // The cheap fallback of the long-chat judge.
    ("*", LONG_CHAT_FALLBACK, "Choose cheap session"),
    ("*", "approver", "Approve for you"),
    ("*", "eval-owner", "Eval answer"),
];

/// The title key of the judge that picks related tests (§11, "Related test selection").
pub(crate) const RELATED_TESTS: &str = "related-tests";

/// The title key of the retroactive relation judge at `start` (§5, "The judge through the
/// harness"). Its dispatch role is `judge`.
pub(crate) const RELATION: &str = "relation";

/// The title key of the judge that decides whether a reviewer needs an architecture tour. Its
/// dispatch role is `judge`; the `tour` role writes the tour itself.
pub(crate) const TOUR: &str = "tour-judge";

/// The title key of the judge that shortens footer findings. Its dispatch role is `judge`.
pub(crate) const FOOTER_SUMMARY: &str = "footer-summary";

/// The title key of the judge that picks the changed files a practice measurement needs. Its
/// dispatch role is `judge`.
pub(crate) const MEASURE_FILES: &str = "measure-files";

/// The title key of the judge that sorts a blocker report (§7.2, "Refusals"). Its dispatch
/// role is `judge`.
pub(crate) const BLOCKER_JUDGE: &str = "blocker-judge";

/// The title key of the cheap fallback judge of a blocker report.
pub(crate) const BLOCKER_FALLBACK: &str = "blocker-fallback";

/// The title key of the judge of a long chat at `start` (§7.2, "A long chat at `start`"). Its
/// dispatch role is `judge`.
pub(crate) const LONG_CHAT_JUDGE: &str = "long-chat-judge";

/// The title key of the cheap fallback judge of a long chat at `start`.
pub(crate) const LONG_CHAT_FALLBACK: &str = "long-chat-fallback";

/// The phase of every reviewer dispatch, also of a pre-review that starts at `mutation`.
const REVIEW_PHASE: &str = "P5 Review";

/// The title of the builder that writes the tests and then continues through build in one
/// session (contract, "One builder across steps").
const JOINED_BUILDER: &str = "P3–P4 · Tests + code";

/// The most characters of a child session title. It shows in a narrow sidebar.
const CHILD_WIDTH: usize = 36;

/// The most words of a relayed question in its title.
const QUESTION_WORDS: usize = 3;

/// The phase label of a step, such as `P3 Test`, from the one shared table.
fn phase(step: &str) -> Option<String> {
    adlc_signals::steps::phase_label(step)
}

/// What the run waits for, when it waits for a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wait {
    Answer,
    Approval,
    TeamReview,
    Engineer,
}

impl Wait {
    fn text(self) -> &'static str {
        match self {
            Self::Answer => "Waiting for your answer",
            Self::Approval => "Waiting for your approval",
            Self::TeamReview => "Waiting for team review",
            Self::Engineer => "Waiting for an engineer",
        }
    }
}

/// The state of an open run: the open step, if any, the wait and the feedback round.
/// `round` is the feedback round number: the first feedback round is 1. Titles count the
/// first pass as round 1, so feedback round `n` shows as round `n + 1`.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Open<'a> {
    pub step: Option<&'a str>,
    pub wait: Option<Wait>,
    pub round: Option<u64>,
    /// The progress of the check that a running `done` runs now, such as `Mutation 4/14`. While
    /// a check runs, the title has no label. It has no `⏳`: that mark is only for a wait for a
    /// person.
    pub check: Option<&'a str>,
    /// The open step is `test-first` and one builder goes on to write the code too. The title
    /// then names `P4 Build`, as in the build step.
    pub joined: bool,
}

/// The numeric progress of a running check: the mutant count of `mutation`, then the finished
/// count of the started test targets. Empty when the check reports no progress. Never use
/// command text or a test target name in a title.
pub(crate) fn check_label(
    step: &str,
    mutants: Option<(u64, u64)>,
    targets: Option<(u64, u64)>,
) -> String {
    let mut parts = Vec::new();
    if let Some((completed, total)) = mutants.filter(|_| step == "mutation") {
        parts.push(format!("Mutation {completed}/{total}"));
    }
    if let Some((finished, started)) = targets.filter(|(_, started)| *started > 0) {
        parts.push(format!("{finished}/{started} targets finished"));
    }
    parts.join(SEP)
}

pub(crate) enum End {
    PullRequest { number: u64, certified: bool },
    Hold { certified: bool },
    Uncertified,
    Stopped,
}

/// The marks of a repeated dispatch: the try of the open step, counted from 1, and the
/// feedback round, as in [`Open`].
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Marks {
    pub try_number: u32,
    pub round: Option<u64>,
}

impl Marks {
    fn suffix(self) -> String {
        let mut parts = Vec::new();
        if let Some(round) = self.round {
            parts.push(if self.try_number > 1 {
                format!("r{}", round + 1)
            } else {
                format!("round {}", round + 1)
            });
        }
        if self.try_number > 1 {
            parts.push(format!("try {}", self.try_number));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!(" ({})", parts.join(", "))
        }
    }
}

/// The run's label: `<issue> · <ticket title>` with an issue, else the ticket title, else
/// the request's first words. The issue is the Linear key, else `#N` (contract §2, "Run
/// folders"). The ticket title exists once `plan` writes the ticket.
pub(crate) fn request_label(
    request: &str,
    ticket_title: impl FnOnce() -> std::io::Result<Option<String>>,
) -> String {
    let request = scrub_title(request);
    let Ok(ticket) = ticket_title() else {
        return first_words(&request);
    };
    let title = ticket
        .map(|title| {
            title_chars(&scrub_title(first_title_line(&title)))
                .collect::<String>()
                .trim()
                .to_owned()
        })
        .filter(|title| !title.is_empty());
    let issue = crate::named_issue::linear(&request)
        .map(|issue| issue.reference)
        .or_else(|| crate::named_issue::github_number(&request).map(|number| format!("#{number}")));
    match (issue, title) {
        (Some(issue), Some(title)) => format!("{issue}{SEP}{title}"),
        (Some(issue), None) => issue,
        (None, Some(title)) => title,
        (None, None) => first_words(&request),
    }
}

pub(crate) fn issue_number(request: &str) -> Option<u64> {
    let mut boundary = true;
    for (index, ch) in request.char_indices() {
        if boundary
            && let Some(digits) = request[index..]
                .strip_prefix('#')
                .or_else(|| issue_url_digits(&request[index..]))
        {
            let (number, tail) =
                digits.split_at(digits.bytes().take_while(u8::is_ascii_digit).count());
            if !tail.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                && !names_a_pull_request(&request[..index])
                && let Ok(number) = number.parse::<u64>()
                && number > 0
            {
                return Some(number);
            }
        }
        boundary = !ch.is_alphanumeric() && !matches!(ch, '_' | '/' | '.' | '#');
    }
    None
}

/// Whether the text before a `#N` ends with a word for a pull request, such as `PR` or
/// `pull request`. Such a number names no issue of the run.
fn names_a_pull_request(before: &str) -> bool {
    let words = before
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | ':'))
        .to_ascii_lowercase();
    [
        "pr",
        "prs",
        "pull request",
        "pull requests",
        "pull",
        "merge request",
        "mr",
    ]
    .iter()
    .any(|word| {
        words
            .strip_suffix(word)
            .is_some_and(|start| !start.ends_with(|c: char| c.is_alphanumeric() || c == '_'))
    })
}

fn issue_url_digits(text: &str) -> Option<&str> {
    let path = text
        .strip_prefix("https://github.com/")
        .or_else(|| text.strip_prefix("http://github.com/"))?;
    let mut parts = path.splitn(4, '/');
    for _ in 0..2 {
        let slug = parts.next()?;
        if slug.is_empty()
            || !slug
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return None;
        }
    }
    (parts.next()? == "issues").then(|| parts.next()).flatten()
}

/// Splits `<issue> · detail`, or the issue alone, into the issue and the detail. The issue is
/// `#N` or an upper-case Linear key.
fn split_issue(label: &str) -> (Option<&str>, &str) {
    let is_issue = |issue: &str| {
        issue.strip_prefix('#').is_some_and(|number| {
            number.len() <= 20
                && number.as_bytes().first().is_some_and(u8::is_ascii_digit)
                && number.parse::<u64>().is_ok_and(|n| n > 0)
        }) || (crate::named_issue::linear_key(issue)
            && !issue.bytes().any(|b| b.is_ascii_lowercase()))
    };
    if is_issue(label) {
        return (Some(label), "");
    }
    label
        .split_once(SEP)
        .filter(|(issue, _)| is_issue(issue))
        .map_or((None, label), |(issue, detail)| {
            (Some(issue), detail.trim())
        })
}

/// The root session title: `[⏳ ][#N · ]<state> · <label>`. The state is the phase of the open
/// step with its wait and round, or the end of the run. Only the label is shortened. While a
/// check runs, the title is `[#N · ]<phase>[ · <progress>]`, without the label.
pub(crate) fn root_title(label: &str, open: Open, end: Option<End>) -> String {
    let (issue, detail) = split_issue(label);
    let checking = end.is_none() && open.wait.is_none() && open.check.is_some();
    let (marker, state) = match end {
        Some(end) => (
            "",
            match end {
                End::PullRequest {
                    number,
                    certified: true,
                } => format!("✓ PR #{number}"),
                End::PullRequest {
                    number,
                    certified: false,
                } => format!("⚠ PR #{number} not certified"),
                End::Hold { certified: true } => "✓ Ready, PR held".to_owned(),
                End::Hold { certified: false } | End::Uncertified => "⚠ Not certified".to_owned(),
                End::Stopped => "Stopped".to_owned(),
            },
        ),
        None => {
            let mut state = match open.step {
                Some("test-first") if open.joined => {
                    phase("build").unwrap_or_else(|| "build".to_owned())
                }
                Some(step) => phase(step).unwrap_or_else(|| step.to_owned()),
                None => "Finished".to_owned(),
            };
            if let Some(wait) = open.wait {
                state.push_str(SEP);
                state.push_str(wait.text());
            } else if let Some(check) = open.check {
                if !check.is_empty() {
                    state.push_str(SEP);
                    state.push_str(check);
                }
            } else if open.step == Some("pull-request") {
                state.push_str(SEP);
                state.push_str("Opening the PR");
            }
            if let Some(round) = open.round {
                state.push_str(&format!("{SEP}Round {}", round + 1));
            }
            (if open.wait.is_some() { "⏳ " } else { "" }, state)
        }
    };
    let prefix = match issue {
        Some(issue) => format!("{marker}{issue}{SEP}{state}"),
        None => format!("{marker}{state}"),
    };
    if detail.is_empty() || checking {
        prefix
    } else {
        with_label(&format!("{prefix}{SEP}"), detail, "")
    }
}

/// The worktree task name: the label, then the pull request once it is open.
pub(crate) fn task_name(label: &str, pull_request: Option<u64>) -> String {
    match pull_request {
        Some(number) => with_label("", label, &format!("{SEP}PR #{number}")),
        None => with_label("", label, ""),
    }
}

fn with_label(prefix: &str, label: &str, suffix: &str) -> String {
    fitted(WIDTH, prefix, label, suffix)
}

/// `prefix`, `label` and `suffix` in `width` characters: only the label is shortened, with `…`.
fn fitted(width: usize, prefix: &str, label: &str, suffix: &str) -> String {
    let room = width.saturating_sub(prefix.chars().count() + suffix.chars().count());
    let label = short_title(label);
    let label = if room == 0 {
        String::new()
    } else if label.chars().count() > room {
        let head: String = label.chars().take(room - 1).collect();
        format!("{}…", head.trim_end())
    } else {
        label
    };
    format!("{prefix}{label}{suffix}")
}

/// `P<n> <Phase> · <action>`, then the marks. `role` is the dispatch role, such as `builder`
/// or `reviewer.security`. A reviewer is always in the review phase, whatever step starts it.
/// A step or role without a label keeps `<step> · <role>`.
pub(crate) fn dispatch_title(step: &str, role: &str, marks: Marks) -> String {
    let (phase, action) = match role.strip_prefix("reviewer.") {
        Some(reviewer) => (
            Some(REVIEW_PHASE.to_owned()),
            Some(if reviewer == adlc_review::fix_review::ROLE {
                "Check fix".to_owned()
            } else {
                sentence(reviewer)
            }),
        ),
        None => (
            phase(step),
            ACTIONS
                .iter()
                .find(|(at, who, _)| (*at == step || *at == "*") && *who == role)
                .map(|(.., action)| (*action).to_owned()),
        ),
    };
    match (phase, action) {
        (Some(phase), Some(action)) => {
            let suffix = marks.suffix();
            // The marks tell repeats apart, so they must not cost the action its words. When
            // the full phase leaves too little room, the phase shows only its number.
            let whole = phase.chars().count()
                + SEP.chars().count()
                + action.chars().count()
                + suffix.chars().count();
            let phase = match phase.split_once(' ') {
                Some((number, _)) if !suffix.is_empty() && whole > CHILD_WIDTH => number,
                _ => &phase,
            };
            fitted(CHILD_WIDTH, &format!("{phase}{SEP}"), &action, &suffix)
        }
        _ => {
            let role = role.strip_prefix("reviewer.").unwrap_or(role);
            fitted(CHILD_WIDTH, &format!("{step}{SEP}"), role, "")
        }
    }
}

/// The title of the `test-first` builder that continues through build in its own session.
pub(crate) fn joined_builder_title(marks: Marks) -> String {
    let (prefix, action) = JOINED_BUILDER
        .split_once(SEP)
        .expect("the joined title has a phase and an action");
    fitted(
        CHILD_WIDTH,
        &format!("{prefix}{SEP}"),
        action,
        &marks.suffix(),
    )
}

/// A reviewer id as words: `test-quality` becomes `Test quality`.
fn sentence(id: &str) -> String {
    let words = id.replace(['-', '_'], " ");
    let mut chars = words.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// `P<n> <Phase> · Ask: <first words>` for a question relayed at `step`.
pub(crate) fn question_title(step: &str, question: &str) -> String {
    let mut rest = first_title_line(question);
    let mut prose = String::new();
    while let Some(open) = rest.find('`') {
        prose.push_str(&rest[..open]);
        let ticks = rest[open..].bytes().take_while(|&b| b == b'`').count();
        let Some(after) = after_code(&rest[open + ticks..], ticks) else {
            rest = "";
            break;
        };
        prose.push(' ');
        rest = after;
    }
    prose.push_str(rest);
    let prompt = prose.split_inclusive('?').next().unwrap_or_default();
    let label = words(&scrub_title(prompt), QUESTION_WORDS);
    match phase(step) {
        Some(phase) => fitted(CHILD_WIDTH, &format!("{phase}{SEP}Ask: "), &label, ""),
        None => fitted(CHILD_WIDTH, "question: ", &label, ""),
    }
}

fn after_code(mut rest: &str, ticks: usize) -> Option<&str> {
    while let Some(close) = rest.find('`') {
        let run = rest[close..].bytes().take_while(|&b| b == b'`').count();
        rest = &rest[close + run..];
        if run == ticks {
            return Some(rest);
        }
    }
    None
}

fn first_words(text: &str) -> String {
    words(text, 6)
}

fn words(text: &str, count: usize) -> String {
    let text: String = title_chars(text).collect();
    text.split_whitespace()
        .take(count)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_use_the_issue_the_ticket_title_or_six_scrubbed_words() {
        for (request, ticket, expected) in [
            (
                "Export `rows` with each column intact today.\nDetails.",
                Ok(None),
                "Export rows with each column intact",
            ),
            (
                "Avoid #123abc and https://example.test/issues/42",
                Ok(None),
                "Avoid #123abc and https://example.test/issues/42",
            ),
            (
                "\n  Export rows\nKeep every column today please.",
                Ok(None),
                "Export rows Keep every column today",
            ),
            (
                "Can you please export all rows",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "#123",
                Ok(Some("Scoped review reruns")),
                "#123 · Scoped review reruns",
            ),
            ("Start the export for #123.", Ok(None), "#123"),
            (
                "https://linear.app/acme/issue/ABC-12/export-rows",
                Ok(Some("Export rows")),
                "ABC-12 · Export rows",
            ),
            ("abc-12", Ok(None), "ABC-12"),
            (
                "Fix #9, see https://linear.app/acme/issue/ABC-12",
                Ok(None),
                "ABC-12",
            ),
            ("Fix example/widgets#17", Ok(None), "#17"),
            (
                "Show the focus ring. The cards (PR #12) are out of scope.",
                Ok(Some("Show the focus ring")),
                "Show the focus ring",
            ),
            (
                "Show the focus ring, as pull request #12 did.",
                Ok(Some("Show the focus ring")),
                "Show the focus ring",
            ),
            (
                "Show the focus ring for #9.\n\nOut of scope:\n\n- #12",
                Ok(Some("Show the focus ring")),
                "#9 · Show the focus ring",
            ),
            (
                "Start the export for #123.",
                Err(()),
                "Start the export for #123.",
            ),
        ] {
            let label = request_label(request, || {
                ticket
                    .map(|title| title.map(str::to_owned))
                    .map_err(|()| std::io::ErrorKind::TimedOut.into())
            });
            assert_eq!(label, expected, "{request}");
        }
    }

    #[test]
    fn root_titles_show_the_phase_the_wait_the_round_and_the_end() {
        let open = |step, wait, round| Open {
            step: Some(step),
            wait,
            round,
            check: None,
            joined: false,
        };
        let joined = |wait, check| Open {
            step: Some("test-first"),
            wait,
            check,
            joined: true,
            ..Open::default()
        };
        let checking = |step, check| Open {
            step: Some(step),
            check: Some(check),
            ..Open::default()
        };
        let pull = |certified| {
            Some(End::PullRequest {
                number: 470,
                certified,
            })
        };
        let issue = "#242 · Export rows";
        for (label, state, end, expected) in [
            (
                issue,
                open("plan", None, None),
                None,
                "#242 · P1 Plan · Export rows",
            ),
            ("#242", open("plan", None, None), None, "#242 · P1 Plan"),
            (
                "Export rows",
                open("plan", None, None),
                None,
                "P1 Plan · Export rows",
            ),
            (
                "Change: #242 · Export rows",
                open("plan", None, None),
                None,
                "P1 Plan · Change: #242 · Export rows",
            ),
            (
                issue,
                open("questions", Some(Wait::Answer), None),
                None,
                "⏳ #242 · P1 Plan · Waiting for your answer · Export rows",
            ),
            (
                issue,
                checking("mutation", "Mutation 4/14"),
                None,
                "#242 · P4 Build · Mutation 4/14",
            ),
            (
                issue,
                checking("build", "0/1 targets finished"),
                None,
                "#242 · P4 Build · 0/1 targets finished",
            ),
            (
                "Stop naming trust roots",
                checking("test-first", "2/3 targets finished"),
                None,
                "P3 Test · 2/3 targets finished",
            ),
            (issue, checking("build", ""), None, "#242 · P4 Build"),
            (
                issue,
                checking("stub-one", "1/2 targets finished"),
                None,
                "#242 · stub-one · 1/2 targets finished",
            ),
            ("Export rows", checking("base-proof", ""), None, "P3 Test"),
            (
                issue,
                Open {
                    round: Some(1),
                    ..checking("build", "1/2 targets finished")
                },
                None,
                "#242 · P4 Build · 1/2 targets finished · Round 2",
            ),
            (
                issue,
                Open {
                    wait: Some(Wait::Answer),
                    ..checking("build", "1/2 targets finished")
                },
                None,
                "⏳ #242 · P4 Build · Waiting for your answer · Export rows",
            ),
            (
                issue,
                checking("build", "1/2 targets finished"),
                Some(End::Stopped),
                "#242 · Stopped · Export rows",
            ),
            (
                issue,
                open("plan-approval", Some(Wait::Approval), None),
                None,
                "⏳ #242 · P1 Plan · Waiting for your approval · Export rows",
            ),
            (
                issue,
                open("plan-approval", Some(Wait::TeamReview), None),
                None,
                "⏳ #242 · P1 Plan · Waiting for team review · Export rows",
            ),
            (
                issue,
                open("plan-approval", Some(Wait::Engineer), None),
                None,
                "⏳ #242 · P1 Plan · Waiting for an engineer · Export rows",
            ),
            (
                issue,
                open("test-first", None, None),
                None,
                "#242 · P3 Test · Export rows",
            ),
            (
                issue,
                joined(None, None),
                None,
                "#242 · P4 Build · Export rows",
            ),
            (
                issue,
                joined(Some(Wait::Answer), None),
                None,
                "⏳ #242 · P4 Build · Waiting for your answer · Export rows",
            ),
            (
                issue,
                joined(None, Some("0/1 targets finished")),
                None,
                "#242 · P4 Build · 0/1 targets finished",
            ),
            (
                issue,
                Open {
                    joined: false,
                    ..joined(None, None)
                },
                None,
                "#242 · P3 Test · Export rows",
            ),
            (
                issue,
                open("static-checks", None, None),
                None,
                "#242 · P4 Build · Export rows",
            ),
            (
                issue,
                open("review", None, None),
                None,
                "#242 · P5 Review · Export rows",
            ),
            (
                issue,
                open("pull-request", None, None),
                None,
                "#242 · P5 Review · Opening the PR · Export rows",
            ),
            (
                issue,
                open("build", None, Some(1)),
                None,
                "#242 · P4 Build · Round 2 · Export rows",
            ),
            (
                issue,
                open("stub-one", None, None),
                None,
                "#242 · stub-one · Export rows",
            ),
            (
                issue,
                Open::default(),
                None,
                "#242 · Finished · Export rows",
            ),
            (
                issue,
                Open::default(),
                pull(true),
                "#242 · ✓ PR #470 · Export rows",
            ),
            (
                issue,
                Open::default(),
                pull(false),
                "#242 · ⚠ PR #470 not certified · Export rows",
            ),
            (
                issue,
                Open::default(),
                Some(End::Hold { certified: true }),
                "#242 · ✓ Ready, PR held · Export rows",
            ),
            (
                issue,
                Open::default(),
                Some(End::Hold { certified: false }),
                "#242 · ⚠ Not certified · Export rows",
            ),
            (
                issue,
                Open::default(),
                Some(End::Uncertified),
                "#242 · ⚠ Not certified · Export rows",
            ),
            (
                issue,
                Open::default(),
                Some(End::Stopped),
                "#242 · Stopped · Export rows",
            ),
            (
                "Export rows",
                Open::default(),
                Some(End::Stopped),
                "Stopped · Export rows",
            ),
        ] {
            assert_eq!(root_title(label, state, end), expected);
        }
    }

    #[test]
    fn truncation_spends_label_space_before_it_cuts_state() {
        let long = "é".repeat(100);
        let end = End::PullRequest {
            number: 470,
            certified: false,
        };
        let title = root_title(&long, Open::default(), Some(end));
        assert_eq!(title.chars().count(), 80);
        assert!(title.starts_with("⚠ PR #470 not certified · é"), "{title}");
        assert!(title.ends_with('…'), "{title}");
        let waiting = Open {
            step: Some("plan-approval"),
            wait: Some(Wait::Approval),
            round: None,
            check: None,
            joined: false,
        };
        let title = root_title(&format!("#123 · {long}"), waiting, None);
        assert_eq!(title.chars().count(), 80);
        assert!(
            title.starts_with("⏳ #123 · P1 Plan · Waiting for your approval · "),
            "{title}"
        );
        assert!(title.ends_with('…'), "{title}");
        let task = task_name(&format!("#123 · {long}"), Some(470));
        assert_eq!(task.chars().count(), 80);
        assert!(task.ends_with("… · PR #470"), "{task}");
    }

    #[test]
    fn task_names_add_the_pull_request_once_it_is_open() {
        for (label, pull, expected) in [
            ("#242 · Export rows", None, "#242 · Export rows"),
            (
                "#242 · Export rows",
                Some(470),
                "#242 · Export rows · PR #470",
            ),
            ("Export rows", None, "Export rows"),
        ] {
            assert_eq!(task_name(label, pull), expected);
        }
    }

    #[test]
    fn dispatch_titles_name_the_phase_and_a_plain_action() {
        let none = Marks::default();
        let retry = Marks {
            try_number: 2,
            round: None,
        };
        let round = Marks {
            try_number: 1,
            round: Some(1),
        };
        let both = Marks {
            try_number: 3,
            round: Some(1),
        };
        for (step, role, marks, expected) in [
            ("plan", "planner", none, "P1 Plan · Write plan"),
            ("premortem", "premortem", none, "P1 Plan · List risks"),
            ("plan", "judge", none, "P1 Plan · Pick checks"),
            ("plan", "judge", retry, "P1 Plan · Pick checks (try 2)"),
            ("plan", RELATION, none, "P1 Plan · Check branch commits"),
            ("plan", RELATION, retry, "P1 · Check branch commits (try 2)"),
            (
                "plan",
                RELATION,
                both,
                "P1 · Check branch commi… (r2, try 3)",
            ),
            ("review", TOUR, none, "P5 Review · Decide tour"),
            ("review", TOUR, retry, "P5 Review · Decide tour (try 2)"),
            (
                "pull-request",
                FOOTER_SUMMARY,
                none,
                "P5 Review · Shorten findings",
            ),
            (
                "build",
                RELATED_TESTS,
                retry,
                "P4 Build · Pick tests (try 2)",
            ),
            ("measure", MEASURE_FILES, none, "P5 Review · Pick files"),
            ("build", BLOCKER_JUDGE, none, "P4 Build · Sort blocker"),
            ("plan", LONG_CHAT_JUDGE, none, "P1 Plan · Choose session"),
            (
                "plan-approval",
                "judge",
                retry,
                "P1 Plan · Read approval (try 2)",
            ),
            (
                "review",
                "approver",
                retry,
                "P5 Review · Approve for you (try 2)",
            ),
            (
                "questions",
                "eval-owner",
                retry,
                "P1 Plan · Eval answer (try 2)",
            ),
            ("build", "judge", none, "P4 Build · Pick checks"),
            ("build", RELATED_TESTS, none, "P4 Build · Pick tests"),
            (
                "static-checks",
                RELATED_TESTS,
                none,
                "P4 Build · Pick tests",
            ),
            ("plan-approval", "judge", none, "P1 Plan · Read approval"),
            (
                "plan-approval",
                "approver",
                none,
                "P1 Plan · Approve for you",
            ),
            ("review", "approver", none, "P5 Review · Approve for you"),
            ("questions", "eval-owner", none, "P1 Plan · Eval answer"),
            ("test-first", "builder", none, "P3 Test · Write tests"),
            ("base-proof", "builder", none, "P3 Test · Repair tests"),
            ("build", "builder", none, "P4 Build · Write code"),
            ("build", "builder", retry, "P4 Build · Write code (try 2)"),
            ("build", "builder", round, "P4 Build · Write code (round 2)"),
            (
                "build",
                "builder",
                both,
                "P4 Build · Write code (r2, try 3)",
            ),
            ("questions", "planner", none, "P1 Plan · Update plan"),
            ("plan-approval", "planner", none, "P1 Plan · Revise plan"),
            ("static-checks", "builder", none, "P4 Build · Fix checks"),
            ("mutation", "builder", none, "P4 Build · Harden tests"),
            (
                "mutation",
                "builder",
                both,
                "P4 Build · Harden tests (r2, try 3)",
            ),
            (
                "mutation",
                "reviewer.correctness",
                none,
                "P5 Review · Correctness",
            ),
            (
                "mutation",
                "reviewer.security",
                none,
                "P5 Review · Security",
            ),
            (
                "review",
                "reviewer.correctness",
                none,
                "P5 Review · Correctness",
            ),
            (
                "review",
                "reviewer.test-quality",
                none,
                "P5 Review · Test quality",
            ),
            (
                "review",
                "reviewer.dismissal",
                none,
                "P5 Review · Dismissal",
            ),
            ("review", "reviewer.fix", none, "P5 Review · Check fix"),
            (
                "review",
                "reviewer.a-very-long-reviewer-identifier",
                none,
                "P5 Review · A very long reviewer id…",
            ),
            ("review", "verifier", round, "P5 Review · Verify (round 2)"),
            ("review", "fixer", none, "P5 Review · Fix"),
            ("second-opinion", "verifier", none, "P5 Review · Verify 2nd"),
            ("second-opinion", "fixer", none, "P5 Review · Fix 2nd"),
            ("pull-request", "tour", none, "pull-request · tour"),
            ("mutation", "fixer", none, "mutation · fixer"),
            ("stub-one", "builder", retry, "stub-one · builder"),
        ] {
            assert_eq!(dispatch_title(step, role, marks), expected);
        }
    }

    #[test]
    fn the_joined_builder_title_names_tests_and_code() {
        for (try_number, round, expected) in [
            (1, None, "P3–P4 · Tests + code"),
            (2, None, "P3–P4 · Tests + code (try 2)"),
            (3, Some(1), "P3–P4 · Tests + code (r2, try 3)"),
        ] {
            let marks = Marks { try_number, round };
            assert_eq!(joined_builder_title(marks), expected);
        }
    }

    #[test]
    fn check_labels_name_only_the_progress_of_the_running_check() {
        for (name, step, mutants, targets, expected) in [
            ("mutants", "mutation", Some((4, 14)), None, "Mutation 4/14"),
            (
                "mutants and targets",
                "mutation",
                Some((4, 14)),
                Some((1, 2)),
                "Mutation 4/14 · 1/2 targets finished",
            ),
            (
                "mutants outside mutation",
                "static-checks",
                Some((4, 14)),
                None,
                "",
            ),
            ("no progress", "base-proof", None, None, ""),
            (
                "targets",
                "test-first",
                None,
                Some((2, 3)),
                "2/3 targets finished",
            ),
            ("no started target", "minimal", None, Some((0, 0)), ""),
        ] {
            assert_eq!(check_label(step, mutants, targets), expected, "{name}");
        }
    }

    #[test]
    fn question_titles_keep_the_phase_and_the_first_words_of_the_prompt() {
        for (step, question, expected) in [
            (
                "questions",
                "which test runner?\n- first option",
                "P1 Plan · Ask: which test runner?",
            ),
            (
                "questions",
                "Should we use `helper()` for image exports this week?",
                "P1 Plan · Ask: Should we use",
            ),
            (
                "stub-one",
                "which test runner?",
                "question: which test runner?",
            ),
        ] {
            assert_eq!(question_title(step, question), expected);
        }
        assert_eq!(
            question_title("questions", &"é".repeat(100))
                .chars()
                .count(),
            CHILD_WIDTH
        );
    }
}
