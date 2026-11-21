use crate::settings::{first_title_line, scrub_title, short_title, title_chars};

const WIDTH: usize = 80;
const SEP: &str = " · ";

pub(crate) enum End {
    PullRequest { number: u64, certified: bool },
    Hold { certified: bool },
    Uncertified,
    Stopped,
}

pub(crate) fn request_label(
    request: &str,
    ticket_title: impl FnOnce() -> std::io::Result<Option<String>>,
) -> String {
    let request = scrub_title(request);
    if let Some(number) = issue_number(&request)
        && let Ok(ticket) = ticket_title()
    {
        let mut label = format!("#{number}");
        if let Some(title) = ticket {
            let title: String = title_chars(&scrub_title(first_title_line(&title))).collect();
            if !title.trim().is_empty() {
                label.push_str(SEP);
                label.push_str(title.trim());
            }
        }
        label
    } else {
        first_words(&request)
    }
}

fn issue_number(request: &str) -> Option<u64> {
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

/// A label beginning `#N · ` puts the step between the issue and its title.
pub(crate) fn root_title(label: &str, step: &str, waiting: bool, end: Option<End>) -> String {
    let (label, detail) = label
        .split_once(SEP)
        .filter(|(issue, _)| {
            issue.strip_prefix('#').is_some_and(|number| {
                number.len() <= 20
                    && number.as_bytes().first().is_some_and(u8::is_ascii_digit)
                    && number.parse::<u64>().is_ok_and(|n| n > 0)
            })
        })
        .map_or((label, ""), |(issue, detail)| (issue, detail.trim()));
    if let Some(end) = end {
        let state = match end {
            End::PullRequest { number, certified } => {
                let certification = if certified {
                    "certified"
                } else {
                    "not certified"
                };
                format!("PR #{number}{SEP}{certification}")
            }
            End::Hold { certified: true } => "certified".to_owned(),
            End::Hold { certified: false } | End::Uncertified => "not certified".to_owned(),
            End::Stopped => "stopped".to_owned(),
        };
        return with_state("", label, &state);
    }

    let marker = if waiting { "⏳ " } else { "" };
    if detail.is_empty() {
        with_state(marker, label, step)
    } else {
        with_label(&format!("{marker}{label}{SEP}{step}{SEP}"), detail, "")
    }
}

fn with_state(marker: &str, label: &str, state: &str) -> String {
    if label.is_empty() {
        format!("{marker}{state}")
    } else {
        with_label(marker, label, &format!("{SEP}{state}"))
    }
}

fn with_label(prefix: &str, label: &str, suffix: &str) -> String {
    let room = WIDTH.saturating_sub(prefix.chars().count() + suffix.chars().count());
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

/// `role` is the reviewer id for review dispatches.
pub(crate) fn dispatch_title(step: &str, role: &str) -> String {
    with_label(&format!("{step}{SEP}"), role, "")
}

pub(crate) fn question_title(question: &str) -> String {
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
    let label = first_words(&scrub_title(prompt));
    with_label("question: ", &label, "")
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
    let text: String = title_chars(text).collect();
    text.split_whitespace()
        .take(6)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_issue_reference_and_ticket_title_form_the_label() {
        assert_eq!(
            request_label("Please work on #123 before #456", || Ok(None)),
            "#123"
        );
        assert_eq!(
            request_label(
                "See (https://github.com/example/widgets/issues/123), then #456",
                || Ok(Some("Scoped review reruns".into())),
            ),
            "#123 · Scoped review reruns"
        );
        assert_eq!(
            request_label(
                "#456 before https://github.com/example/widgets/issues/123",
                || Ok(None)
            ),
            "#456"
        );
    }

    #[test]
    fn requests_without_issues_use_six_scrubbed_words() {
        assert_eq!(
            request_label(
                "Export `rows` with each column intact today.\nDetails.",
                || panic!("a request without an issue does not read its ticket")
            ),
            "Export rows with each column intact"
        );
        assert_eq!(
            request_label("Avoid #123abc and https://example.test/issues/42", || Ok(
                None
            )),
            "Avoid #123abc and https://example.test/issues/42"
        );
        assert_eq!(
            request_label("\n  Export rows\nKeep every column today please.", || Ok(
                None
            )),
            "Export rows Keep every column today"
        );
    }

    #[test]
    fn running_title_accepts_default_and_rule_filled_labels() {
        let label = request_label("#123", || Ok(Some("Scoped review reruns".into())));
        assert_eq!(
            root_title(&label, "build", false, None),
            "#123 · build · Scoped review reruns"
        );
        assert_eq!(
            root_title("Export all rows", "plan", false, None),
            "Export all rows · plan"
        );
        assert_eq!(
            root_title("Change: Export rows", "plan", false, None),
            "Change: Export rows · plan"
        );
    }

    #[test]
    fn waiting_marker_comes_and_goes() {
        let label = "#123 · Scoped review reruns";
        assert_eq!(
            root_title(label, "plan approval", true, None),
            "⏳ #123 · plan approval · Scoped review reruns"
        );
        assert_eq!(
            root_title(label, "build", false, None),
            "#123 · build · Scoped review reruns"
        );
    }

    #[test]
    fn end_titles_replace_the_step_and_waiting_marker() {
        let label = "#123 · Scoped review reruns";
        for (certified, expected) in [(true, "certified"), (false, "not certified")] {
            assert_eq!(
                root_title(
                    label,
                    "pull-request",
                    true,
                    Some(End::PullRequest {
                        number: 470,
                        certified
                    })
                ),
                format!("#123 · PR #470 · {expected}")
            );
        }
        assert_eq!(
            root_title(label, "build", false, Some(End::Hold { certified: true })),
            "#123 · certified"
        );
        assert_eq!(
            root_title(label, "build", false, Some(End::Stopped)),
            "#123 · stopped"
        );
        assert_eq!(
            root_title("Export all rows", "build", false, Some(End::Stopped)),
            "Export all rows · stopped"
        );
    }

    #[test]
    fn truncation_spends_label_space_before_it_cuts_state() {
        let long = "é".repeat(100);
        let end = End::PullRequest {
            number: 470,
            certified: false,
        };
        let title = root_title(&long, "pull-request", false, Some(end));
        assert_eq!(title.chars().count(), 80);
        assert!(title.ends_with("… · PR #470 · not certified"), "{title}");
        let title = root_title(&format!("#123 · {long}"), "plan approval", true, None);
        assert_eq!(title.chars().count(), 80);
        assert!(title.starts_with("⏳ #123 · plan approval · "), "{title}");
        assert!(title.ends_with('…'), "{title}");
        let rule_label = format!("#{} · Custom", "9".repeat(70));
        let title = root_title(&rule_label, "plan approval", true, None);
        assert_eq!(title.chars().count(), 80);
        assert!(title.ends_with("… · plan approval"), "{title}");
    }

    #[test]
    fn dispatch_titles_keep_the_role_or_reviewer_id() {
        for (step, role, expected) in [
            ("plan", "planner", "plan · planner"),
            ("test-first", "builder", "test-first · builder"),
            ("mutation", "fixer", "mutation · fixer"),
            ("review", "correctness", "review · correctness"),
            ("review", "architecture", "review · architecture"),
        ] {
            assert_eq!(dispatch_title(step, role), expected);
        }
    }

    #[test]
    fn question_title_keeps_only_the_first_words_of_the_prompt() {
        assert_eq!(
            question_title("which test runner?\n- first option"),
            "question: which test runner?"
        );
        assert_eq!(
            question_title("Should we use `helper()` for image exports this week?"),
            "question: Should we use for image exports"
        );
        assert_eq!(question_title(&"é".repeat(100)).chars().count(), 80);
    }
}
