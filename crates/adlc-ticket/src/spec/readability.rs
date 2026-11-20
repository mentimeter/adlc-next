use super::{Section, Spec, problem, track_fence};
use crate::Problem;

#[derive(Clone)]
struct Word<'a> {
    text: &'a str,
    line: usize,
}

fn report(
    problems: &mut Vec<Problem>,
    section: Section,
    words: &[Word<'_>],
    kind: &str,
    next: &str,
) {
    if words.is_empty() {
        return;
    }
    let mut quote = words
        .iter()
        .take(6)
        .map(|word| word.text)
        .collect::<Vec<_>>()
        .join(" ");
    if words.len() > 6 {
        quote.push('…');
    }
    problems.push(problem(
        Some(words[0].line),
        format!("## {} {kind}: `{quote}`.", section.name()),
        next.into(),
    ));
}

fn check_block(problems: &mut Vec<Problem>, section: Section, words: &[Word<'_>], list: bool) {
    if !list && words.len() > 50 {
        report(
            problems,
            section,
            words,
            "paragraph is over 50 words",
            "Split the paragraph.",
        );
    }
    let mut start = 0;
    for (i, word) in words.iter().enumerate() {
        let lower = word.text.to_ascii_lowercase();
        let ends = word.text.ends_with(['.', '?', '!'])
            && !["e.g.", "i.e.", "vs."].iter().any(|abbrev| {
                lower.strip_suffix(abbrev).is_some_and(|prefix| {
                    prefix
                        .chars()
                        .last()
                        .is_none_or(|ch| !ch.is_alphanumeric() && ch != '_')
                })
            });
        if ends {
            if i + 1 - start > 25 {
                report(
                    problems,
                    section,
                    &words[start..=i],
                    "sentence is over 25 words",
                    "Split the sentence.",
                );
            }
            start = i + 1;
        }
    }
    if words.len() - start > 25 {
        report(
            problems,
            section,
            &words[start..],
            "sentence is over 25 words",
            "Split the sentence.",
        );
    }
    let mut groups: Vec<(usize, usize)> = Vec::new();
    for (i, word) in words.iter().enumerate() {
        for ch in word.text.chars() {
            match ch {
                '(' => groups.push((i, 0)),
                ',' | ';' => {
                    if let Some((_, count)) = groups.last_mut() {
                        *count += 1;
                    }
                }
                ')' => {
                    if let Some((first, count)) = groups.pop()
                        && count >= 2
                    {
                        report(
                            problems,
                            section,
                            &words[first..=i],
                            "parenthetical lists three or more items",
                            "Move the items into a sub-list.",
                        );
                    }
                }
                _ => {}
            }
        }
    }
}

fn list_marker(line: &str) -> bool {
    let mut words = line.split_whitespace();
    let Some(marker) = words.next() else {
        return false;
    };
    matches!(marker, "-" | "*" | "+")
        || marker
            .strip_suffix(['.', ')'])
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

impl Spec {
    pub(crate) fn check_readability(&self, existing_work: bool) -> Vec<Problem> {
        let mut problems = Vec::new();
        for section in [
            Section::Intent,
            Section::DoneWhen,
            Section::BehaviorChoices,
            Section::OutOfScope,
            Section::KnownGaps,
            Section::ChangedTests,
        ] {
            let Some(body) = self.section(section) else {
                continue;
            };
            let mut words = Vec::new();
            let mut item = Vec::new();
            let mut list = false;
            let mut list_indent = 0;
            let mut fence = None;
            for (offset, line) in body.lines().enumerate() {
                let trimmed = line.trim_start();
                let fenced = fence.is_some();
                track_fence(line, &mut fence);
                let in_fence = fenced || fence.is_some();
                let blank = trimmed.is_empty();
                let marks = trimmed.bytes().take_while(|byte| *byte == b'#').count();
                let heading = (1..=6).contains(&marks)
                    && (trimmed.len() == marks
                        || trimmed[marks..].starts_with(char::is_whitespace));
                let table = trimmed.starts_with('|');
                let quote = existing_work && section == Section::Intent && line.starts_with('>');
                let skip = in_fence || blank || heading || table || quote;
                let marker = !skip && list_marker(trimmed);
                let indent = line.len() - trimmed.len();
                let end_item = list
                    && (marker || heading || table || quote || (!skip && indent <= list_indent));
                if skip || marker || end_item {
                    check_block(&mut problems, section, &words, list);
                    words.clear();
                }
                if end_item {
                    if item.len() > 40 {
                        report(
                            &mut problems,
                            section,
                            &item,
                            "list item is over 40 words",
                            "Split the list item.",
                        );
                    }
                    item.clear();
                    list = false;
                }
                if skip {
                    continue;
                }
                if marker {
                    list = true;
                    list_indent = indent;
                }
                let line_words: Vec<_> = line
                    .split_whitespace()
                    .map(|text| Word {
                        text,
                        line: self.starts[&section] + offset,
                    })
                    .collect();
                if list {
                    item.extend(line_words.iter().cloned());
                }
                words.extend(line_words);
            }
            check_block(&mut problems, section, &words, list);
            if item.len() > 40 {
                report(
                    &mut problems,
                    section,
                    &item,
                    "list item is over 40 words",
                    "Split the list item.",
                );
            }
        }
        problems
    }
}
