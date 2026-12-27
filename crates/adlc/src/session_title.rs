use crate::settings::{first_title_line, scrub_title, short_title, title_chars};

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
    ("base-proof", "builder", "Write tests"),
    ("build", "builder", "Write code"),
    ("static-checks", "builder", "Fix checks"),
    ("mutation", "builder", "Harden tests"),
    ("review", "verifier", "Verify"),
    ("review", "fixer", "Fix"),
    ("second-opinion", "verifier", "Verify 2nd"),
    ("second-opinion", "fixer", "Fix 2nd"),
    // The triage judge at `start`. P0 has no step, so the start judge has its own title.
    ("start", "judge", "Triage request"),
    ("*", "judge", "Triage diff"),
    // The judge that picks related tests at `build` and `static-checks`. A title key only: its
    // dispatch role is `judge`, so this key keeps its title apart from the judge of the diff.
    ("*", RELATED_TESTS, "Pick tests"),
    // The judge at `start` of whether the request is about the branch's existing commits.
    ("*", RELATION, "Check branch commits"),
    // The judge of whether a reviewer needs an architecture tour.
    ("*", TOUR, "Decide code tour"),
    // The writer of the Visual code tour text.
    ("*", "tour", "Write code tour"),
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

/// The step name that the judge at `start` uses in its title. `P0 Triage` has no step.
pub(crate) const START_STEP: &str = "start";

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
            Self::Answer => "Waiting for you",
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

#[derive(Clone, Copy)]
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

/// The parts of a request for a title: the issue, and the title without the issue.
pub(crate) struct RequestParts {
    pub issue: String,
    pub title: String,
}

/// The title parts of a request: the issue, and the ticket title, else the request's first
/// words when the request names no issue. The issue is the Linear key, else `#N` (contract §2,
/// "Run folders"). The ticket title exists once `plan` writes the ticket.
pub(crate) fn request_parts(
    request: &str,
    ticket_title: impl FnOnce() -> std::io::Result<Option<String>>,
) -> RequestParts {
    let request = scrub_title(request);
    let Ok(ticket) = ticket_title() else {
        let fallback = first_words(&request);
        return RequestParts {
            issue: String::new(),
            title: fallback,
        };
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
    let fallback = (issue.is_none() && title.is_none()).then(|| first_words(&request));
    RequestParts {
        issue: issue.unwrap_or_default(),
        title: title.or(fallback).unwrap_or_default(),
    }
}

/// The title tokens that a custom session or task name template can place.
pub(crate) struct TitleTokens {
    /// The phase name alone, such as `Build`: the open step's, or the phase where the run ended.
    pub phase: String,
    /// The phase key alone, such as `P4`: the open step's, `P5` once the run finished, or the
    /// step's where the run stopped.
    pub phase_key: String,
    pub wait: String,
    pub pr: String,
    /// What the run does now: a wait for a person, the progress of a running check or `Opening
    /// the PR`, then the feedback round. Empty otherwise, and at the end of the run.
    pub status: String,
    /// A check runs now: `{title}` is empty, so the progress stays in sight.
    pub checking: bool,
}

/// The values of the `{phase}`, `{flag}`, `{pr}` and `{status}` tokens for a run.
pub(crate) fn title_tokens(open: Open, end: Option<End>, pull: Option<u64>) -> TitleTokens {
    // The mark: ⏳ while the run waits for a person, ☑️ once it finished with a certificate,
    // ⚠️ when it ended without one or stopped. Empty otherwise.
    let wait = match end {
        None if open.wait.is_some() => "⏳",
        None => "",
        Some(End::PullRequest {
            certified: true, ..
        })
        | Some(End::Hold { certified: true }) => "☑️",
        Some(_) => "⚠️",
    }
    .to_owned();
    // The phase of the open step, such as `P4 Build`; at the end, the phase where the run ended.
    let step_phase = match open.step {
        Some("test-first") if open.joined => self::phase("build"),
        Some(step) => self::phase(step),
        None => None,
    };
    let ended_phase = match end {
        Some(End::Stopped) | None => step_phase,
        Some(_) => self::phase("review"),
    };
    let phase = ended_phase.clone().unwrap_or_else(|| match end {
        None => open
            .step
            .map_or_else(|| "Finished".to_owned(), str::to_owned),
        Some(_) => open.step.unwrap_or_default().to_owned(),
    });
    let phase_key = ended_phase
        .as_deref()
        .and_then(|name| name.split_whitespace().next().map(str::to_owned))
        .unwrap_or_default();
    // The phase name alone, such as `Build`; a step without a phase keeps its ID.
    let phase = match ended_phase.as_deref().and_then(|name| name.split_once(' ')) {
        Some((_, value)) => value.to_owned(),
        None => phase,
    };
    let number = pull.or(match end {
        Some(End::PullRequest { number, .. }) => Some(number),
        _ => None,
    });
    let checking =
        end.is_none() && open.wait.is_none() && open.check.is_some_and(|c| !c.is_empty());
    let mut status = match end {
        Some(_) => String::new(),
        None => match (open.wait, open.check) {
            (Some(wait), _) => wait.text().to_owned(),
            (None, Some(check)) => check.to_owned(),
            (None, None) if open.step == Some("pull-request") => "Opening the PR".to_owned(),
            (None, None) => String::new(),
        },
    };
    if end.is_none()
        && let Some(round) = open.round
    {
        if !status.is_empty() {
            status.push_str(SEP);
        }
        status.push_str(&format!("Round {}", round + 1));
    }
    TitleTokens {
        phase,
        phase_key,
        wait,
        pr: number
            .map(|number| format!("#{number}"))
            .unwrap_or_default(),
        status,
        checking,
    }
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
/// The judge at `start` is in phase `P0 Triage`, which has no step. A role without an action
/// uses its role as words; a step without a phase keeps `<step> · <role>`.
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
            if step == START_STEP {
                Some("P0 Triage".to_owned())
            } else {
                phase(step)
            },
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
        (Some(phase), None) => {
            let role = role.strip_prefix("reviewer.").unwrap_or(role);
            fitted(CHILD_WIDTH, &format!("{phase}{SEP}"), &sentence(role), "")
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
            (
                "Export rows in every format.\n\nRelated: #243",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "Export rows in every format.\n\nReferences:\n- #243\n- #244",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "Export rows in every format.\n\nRelated:\n- #243\n- #244\n\nDone.",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "Export rows in every format. Related #243",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "Export rows in every format. Refs #243",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "Export rows in every format. References #243",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "Export rows in every format. See #243",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "Export rows in every format. Fixes #243",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "Export rows in every format. Closes #243",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "Export rows in every format. Follows #243",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "Export rows. See #242 and #243",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "The working tree needs both #242 and #243 checked before the export lands.\n\nThe exports both need work.",
                Ok(Some("Export rows")),
                "Export rows",
            ),
            (
                "Fixes #242: export rows",
                Ok(Some("Export rows")),
                "#242 · Export rows",
            ),
            (
                "#242 export rows",
                Ok(Some("Export rows")),
                "#242 · Export rows",
            ),
            (
                "Do #17 then #18. The export still needs work in both places.",
                Ok(Some("Export rows")),
                "#17 · Export rows",
            ),
            (
                "I see the bug and fix #242 now",
                Ok(Some("Export rows")),
                "#242 · Export rows",
            ),
        ] {
            let label = request_parts(request, || {
                ticket
                    .map(|title| title.map(str::to_owned))
                    .map_err(|()| std::io::ErrorKind::TimedOut.into())
            });
            let joined = [label.issue.as_str(), label.title.as_str()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(SEP);
            assert_eq!(joined, expected, "{request}");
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
            ("start", "judge", none, "P0 Triage · Triage request"),
            (
                "start",
                "judge",
                retry,
                "P0 Triage · Triage request (try 2)",
            ),
            ("plan", "judge", none, "P1 Plan · Triage diff"),
            ("plan", "judge", retry, "P1 Plan · Triage diff (try 2)"),
            ("start", RELATION, none, "P0 Triage · Check branch commits"),
            (
                "start",
                RELATION,
                retry,
                "P0 · Check branch commits (try 2)",
            ),
            (
                "start",
                RELATION,
                both,
                "P0 · Check branch commi… (r2, try 3)",
            ),
            ("review", TOUR, none, "P5 Review · Decide code tour"),
            (
                "review",
                TOUR,
                retry,
                "P5 Review · Decide code tour (try 2)",
            ),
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
            ("start", LONG_CHAT_JUDGE, none, "P0 Triage · Choose session"),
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
            ("build", "judge", none, "P4 Build · Triage diff"),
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
            ("base-proof", "builder", none, "P3 Test · Write tests"),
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
            ("review", "tour", none, "P5 Review · Write code tour"),
            ("mutation", "fixer", none, "P4 Build · Fixer"),
            ("pull-request", "builder", none, "P5 Review · Builder"),
            ("build", "custom-role", none, "P4 Build · Custom role"),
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
