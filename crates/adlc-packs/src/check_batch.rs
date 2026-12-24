//! Batches compatible Appendix checks into one runner invocation (contract §6, "`build`:
//! checks in one batch"). Checks whose commands differ only in their test-name selector run
//! once with the selectors combined into one non-capturing regular expression. Structured
//! runner results map each test back to every check whose selector matches it.
use crate::command::Exit;
use crate::manifest::Pack;
use crate::test_results::Status;
use crate::test_runner::Ask;
use adlc_ticket::spec;
use regex::Regex;
use std::collections::BTreeMap;

pub(crate) struct Batches {
    pub(crate) groups: Vec<Group>,
    /// Check number to the index of its group in `groups`.
    pub(crate) member: BTreeMap<usize, usize>,
}

pub(crate) struct Group {
    /// The combined command, with the combined selector.
    pub(crate) command: String,
    /// How the runner is asked for structured results.
    pub(crate) ask: Ask,
    pub(crate) members: Vec<Member>,
}

pub(crate) struct Member {
    pub(crate) number: usize,
    /// The check's own command, kept for its log and refusal.
    pub(crate) command: String,
    pub(crate) selector: String,
}

pub(crate) struct MemberOutcome {
    pub(crate) number: usize,
    pub(crate) passed: bool,
    pub(crate) why: String,
    pub(crate) matched: Vec<String>,
    pub(crate) failed: Vec<String>,
}

struct SelectorPlace {
    front: Vec<String>,
    option: String,
    tail: Vec<String>,
    inline: bool,
}

struct Candidate {
    number: usize,
    command: String,
    selector: String,
    ask: Ask,
    place: SelectorPlace,
    key: String,
}

fn selector_of(words: &[String]) -> Option<(String, SelectorPlace)> {
    let mut found: Vec<(usize, String, bool, String)> = Vec::new();
    let mut index = 0;
    while index < words.len() {
        let word = &words[index];
        if matches!(
            word.as_str(),
            "-t" | "--testNamePattern" | "--test-name-pattern"
        ) {
            let value = words.get(index + 1)?;
            if !value.is_empty() {
                found.push((index, word.clone(), false, value.clone()));
            }
            index += 2;
            continue;
        }
        for option in ["-t=", "--testNamePattern=", "--test-name-pattern="] {
            if let Some(value) = word.strip_prefix(option)
                && !value.is_empty()
            {
                found.push((index, option.to_string(), true, value.to_string()));
            }
        }
        index += 1;
    }
    if found.len() != 1 {
        return None;
    }
    let (at, option, inline, selector) = found.pop()?;
    if selector.contains('(') || selector.contains(')') {
        return None;
    }
    let regex = Regex::new(&selector).ok()?;
    if regex.is_match("") {
        return None;
    }
    let place = if inline {
        SelectorPlace {
            front: words[..at].to_vec(),
            option,
            tail: words[at + 1..].to_vec(),
            inline: true,
        }
    } else {
        SelectorPlace {
            front: words[..at].to_vec(),
            option,
            tail: words[at + 2..].to_vec(),
            inline: false,
        }
    };
    Some((selector, place))
}

fn key_of(place: &SelectorPlace) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}",
        place.front.join("\u{1e}"),
        place.option,
        place.tail.join("\u{1e}")
    )
}

fn render_word(word: &str) -> String {
    let assignment = adlc_ticket::program::words(word).is_ok_and(|parsed| {
        parsed.len() == 1 && parsed[0].assignment_ok && parsed[0].unquoted && parsed[0].text == word
    });
    if assignment {
        word.to_owned()
    } else {
        crate::mutation::related::literal(word).unwrap_or_else(|| word.to_owned())
    }
}

fn combined_command(place: &SelectorPlace, combined: &str) -> String {
    let mut words = place.front.clone();
    if place.inline {
        words.push(format!("{}{combined}", place.option));
    } else {
        words.push(place.option.clone());
        words.push(combined.to_owned());
    }
    words.extend(place.tail.iter().cloned());
    words
        .iter()
        .map(|word| render_word(word))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Plans the batches for the Appendix `checks`. A group needs at least two checks with the
/// same command, runner form, options, folder and environment, and a structured result
/// format that the core can read.
pub(crate) fn plan(
    top: &std::path::Path,
    base: &str,
    packs: &[Pack],
    checks: &[spec::Check],
) -> Batches {
    let mut candidates: Vec<Candidate> = Vec::new();
    for check in checks {
        let words = crate::command::words(&check.command);
        let Some((selector, place)) = selector_of(&words) else {
            continue;
        };
        let ask = packs.iter().find_map(|pack| {
            crate::test_runner::ask(top, base, pack, &check.command)
                .filter(|ask| ask.format == crate::test_results::JEST_JSON)
        });
        let Some(ask) = ask else {
            continue;
        };
        candidates.push(Candidate {
            number: check.number,
            command: check.command.clone(),
            selector,
            ask,
            key: key_of(&place),
            place,
        });
    }
    let mut by_key: BTreeMap<String, Vec<Candidate>> = BTreeMap::new();
    for candidate in candidates {
        by_key
            .entry(candidate.key.clone())
            .or_default()
            .push(candidate);
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut membership: BTreeMap<usize, usize> = BTreeMap::new();
    for (_, members) in by_key {
        if members.len() < 2 {
            continue;
        }
        let combined = members
            .iter()
            .map(|member| format!("(?:{})", member.selector))
            .collect::<Vec<_>>()
            .join("|");
        if Regex::new(&combined).is_err() {
            continue;
        }
        let first = &members[0];
        let command = combined_command(&first.place, &combined);
        if crate::command::parse(&command).is_err() {
            continue;
        }
        let ask = first.ask.clone();
        let index = groups.len();
        let mut converted: Vec<Member> = Vec::new();
        for candidate in members {
            member_insert(&mut converted, candidate);
        }
        for member in &converted {
            membership.insert(member.number, index);
        }
        groups.push(Group {
            command,
            ask,
            members: converted,
        });
    }
    Batches {
        groups,
        member: membership,
    }
}

fn member_insert(members: &mut Vec<Member>, candidate: Candidate) {
    members.push(Member {
        number: candidate.number,
        command: candidate.command,
        selector: candidate.selector,
    });
}

/// Maps the structured results of one combined run to each member check. `None` means fall
/// back to the single commands: the runner gave no readable results after a zero exit, or a
/// reported test matched no selector, so its selector semantics differ.
pub(crate) fn decide(
    group: &Group,
    exit: Exit,
    results: Option<&str>,
    output_tail: &str,
) -> Option<Vec<MemberOutcome>> {
    let regexes: Vec<Regex> = group
        .members
        .iter()
        .map(|member| Regex::new(&member.selector).ok())
        .collect::<Option<Vec<_>>>()?;
    let parsed = results.and_then(|text| crate::test_results::read_jest_json(text).ok());
    let fail_all = |why: String| {
        Some(
            group
                .members
                .iter()
                .map(|member| MemberOutcome {
                    number: member.number,
                    passed: false,
                    why: why.clone(),
                    matched: Vec::new(),
                    failed: Vec::new(),
                })
                .collect(),
        )
    };
    let Some(files) = parsed else {
        if exit == Exit::Code(0) {
            return None;
        }
        let tail = output_tail.trim();
        return fail_all(format!(
            "The batched command `{}` failed before it reported test results.{}",
            group.command,
            if tail.is_empty() {
                String::new()
            } else {
                format!("\n{tail}")
            }
        ));
    };
    if matches!(exit, Exit::TimedOut | Exit::Signal) {
        return fail_all(format!(
            "The batched command `{}` stopped before its results were complete.",
            group.command
        ));
    }
    let mut matched: Vec<Vec<String>> = vec![Vec::new(); group.members.len()];
    let mut failed: Vec<Vec<String>> = vec![Vec::new(); group.members.len()];
    let mut cases = 0;
    for file in &files {
        for case in &file.cases {
            if case.status == Status::Skipped {
                continue;
            }
            cases += 1;
            let matching: Vec<usize> = regexes
                .iter()
                .enumerate()
                .filter(|(_, regex)| regex.is_match(&case.name))
                .map(|(index, _)| index)
                .collect();
            if matching.is_empty() {
                return None;
            }
            for index in matching {
                matched[index].push(case.name.clone());
                if case.status == Status::Failed {
                    failed[index].push(case.name.clone());
                }
            }
        }
    }
    if cases == 0 {
        return fail_all(format!(
            "The batched command `{}` ran no test. Each selector must match at least one executed test.",
            group.command
        ));
    }
    let nonzero = exit != Exit::Code(0);
    let any_bad = failed.iter().any(|names| !names.is_empty());
    if nonzero && !any_bad {
        return fail_all(format!(
            "The batched command `{}` failed without a failing test case.{}",
            group.command,
            if output_tail.trim().is_empty() {
                String::new()
            } else {
                format!("\n{}", output_tail.trim())
            }
        ));
    }
    Some(
        group
            .members
            .iter()
            .enumerate()
            .map(|(index, member)| {
                let names = &matched[index];
                let bad = &failed[index];
                let (passed, why) = if names.is_empty() {
                    (
                        false,
                        format!(
                            "No test matched the selector `{}` in the batched command `{}`.",
                            member.selector, group.command
                        ),
                    )
                } else if !bad.is_empty() {
                    (
                        false,
                        format!(
                            "The selector `{}` matched failing tests: {}.",
                            member.selector,
                            bad.join(", ")
                        ),
                    )
                } else {
                    (true, String::new())
                };
                MemberOutcome {
                    number: member.number,
                    passed,
                    why,
                    matched: names.clone(),
                    failed: bad.clone(),
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group() -> Group {
        Group {
            command: "vitest run -t '(?:A)|(?:B)'".into(),
            ask: Ask {
                separator: vec![],
                args: vec![],
                format: crate::test_results::JEST_JSON.into(),
                files: vec![],
                skip_markers: vec![],
                failure_summary: None,
                dir: String::new(),
            },
            members: vec![
                Member {
                    number: 1,
                    command: "vitest run -t A".into(),
                    selector: "A".into(),
                },
                Member {
                    number: 2,
                    command: "vitest run -t B".into(),
                    selector: "B".into(),
                },
            ],
        }
    }

    fn results(cases: &[(&str, &str)]) -> String {
        serde_json::json!({
            "testResults": [{
                "name": "src/stories.test.ts",
                "status": "passed",
                "assertionResults": cases.iter().map(|(name, status)| serde_json::json!({
                    "fullName": name,
                    "status": status,
                })).collect::<Vec<_>>(),
            }]
        })
        .to_string()
    }

    #[test]
    fn batch_results_map_cases_to_each_selector() {
        // (case name, status, expected pass for A, expected pass for B)
        type Row = (
            &'static [(&'static str, &'static str)],
            Exit,
            Option<(bool, bool)>,
        );
        let rows: &[Row] = &[
            (
                &[("A one", "passed"), ("B one", "passed")],
                Exit::Code(0),
                Some((true, true)),
            ),
            (&[("A one", "passed")], Exit::Code(0), Some((true, false))),
            (
                &[("A one", "failed"), ("B one", "passed")],
                Exit::Code(1),
                Some((false, true)),
            ),
            (
                &[
                    ("A one", "passed"),
                    ("A two", "failed"),
                    ("B one", "passed"),
                ],
                Exit::Code(1),
                Some((false, true)),
            ),
            (
                &[("A one", "skipped"), ("B one", "passed")],
                Exit::Code(0),
                Some((false, true)),
            ),
            (&[], Exit::Code(1), Some((false, false))),
        ];
        for (cases, exit, expect) in rows {
            let text = results(cases);
            let Some(outcomes) = decide(&group(), *exit, Some(&text), "") else {
                assert!(expect.is_none(), "{cases:?}");
                continue;
            };
            let got = (outcomes[0].passed, outcomes[1].passed);
            assert_eq!(Some(got), *expect, "{cases:?}");
        }
        assert!(
            decide(&group(), Exit::Code(0), None, "").is_none(),
            "missing results fall back"
        );
        assert!(
            decide(
                &group(),
                Exit::Code(1),
                Some(&results(&[("unmatched", "passed")])),
                ""
            )
            .is_none(),
            "a case that no selector matches falls back"
        );
    }
}
