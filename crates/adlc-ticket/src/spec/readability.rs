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
        .join(" ")
        .replace('`', "");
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
    if !list && words.len() > PARAGRAPH_WORDS.1 {
        report(
            problems,
            section,
            words,
            &format!("paragraph is over {} words", PARAGRAPH_WORDS.0),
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
            if i + 1 - start > SENTENCE_WORDS.1 {
                report(
                    problems,
                    section,
                    &words[start..=i],
                    &format!("sentence is over {} words", SENTENCE_WORDS.0),
                    "Split the sentence.",
                );
            }
            start = i + 1;
        }
    }
    if words.len() - start > SENTENCE_WORDS.1 {
        report(
            problems,
            section,
            &words[start..],
            &format!("sentence is over {} words", SENTENCE_WORDS.0),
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

pub(super) fn list_marker(line: &str) -> bool {
    let mut words = line.split_whitespace();
    let Some(marker) = words.next() else {
        return false;
    };
    matches!(marker, "-" | "*" | "+")
        || marker
            .strip_suffix(['.', ')'])
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// What one list item holds in a section that takes one list item each.
fn item_name(section: Section) -> &'static str {
    if section == Section::BehaviorChoices {
        "choice"
    } else {
        "exclusion"
    }
}

struct Item<'a> {
    indent: usize,
    line: usize,
    words: Vec<Word<'a>>,
}

fn finish_item(problems: &mut Vec<Problem>, section: Section, item: Item<'_>) {
    if item.words.len() > ITEM_WORDS.1 {
        report(
            problems,
            section,
            &item.words,
            &format!("list item is over {} words", ITEM_WORDS.0),
            "Split the list item.",
        );
        problems.last_mut().unwrap().line = Some(item.line);
    }
}

/// Length limits of the approved text (#581). The planner brief aims at the target; the
/// core refuses only above the target plus a 10% margin.
pub const INTENT_WORDS: (usize, usize) = (100, 110);
pub const OUTCOME_WORDS: (usize, usize) = (60, 66);
pub const OUTCOMES: (usize, usize) = (10, 11);
pub const APPROVED_WORDS: (usize, usize) = (600, 660);
/// Scan limits. The refusal names the target and never the count.
pub const SENTENCE_WORDS: (usize, usize) = (25, 27);
pub const PARAGRAPH_WORDS: (usize, usize) = (50, 55);
pub const ITEM_WORDS: (usize, usize) = (40, 44);

/// The plan text limits that the checks enforce, as one line for a planner brief. It names
/// each target, built from the constants above, so the brief and the checks cannot differ.
/// The checks refuse only above a target plus its margin.
pub fn text_limits() -> String {
    format!(
        "Aim ≤{} words/sentence, ≤{}/paragraph, ≤{}/list-item, ≤{}/Intent, ≤{}/outcome, ≤{}/outcomes, ≤{}/above---; choices/exclusions: no nested lists; no 3+-item parentheticals.",
        SENTENCE_WORDS.0,
        PARAGRAPH_WORDS.0,
        ITEM_WORDS.0,
        INTENT_WORDS.0,
        OUTCOME_WORDS.0,
        OUTCOMES.0,
        APPROVED_WORDS.0,
    )
}

fn over(
    problems: &mut Vec<Problem>,
    line: Option<usize>,
    what: String,
    count: usize,
    (target, limit): (usize, usize),
    unit: &str,
) {
    if count > limit {
        problems.push(problem(
            line,
            format!("{what} has {count} {unit}, over the limit of {limit}."),
            format!(
                "Aim for {target} {unit} or fewer: cut it, or move detail below ---. Update spec.md, then call done."
            ),
        ));
    }
}

impl Spec {
    pub(crate) fn check_readability(&self, existing_work: bool) -> Vec<Problem> {
        let mut problems = Vec::new();
        let mut approved_words = 0;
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
            let mut section_words = 0;
            let mut outcomes: Vec<(usize, usize)> = Vec::new();
            let mut words = Vec::new();
            let mut items: Vec<Item<'_>> = Vec::new();
            let one_per_item = matches!(section, Section::BehaviorChoices | Section::OutOfScope)
                && body.trim() != "None.";
            let (mut outside, mut nested) = (false, false);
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
                let ends_item = !skip && items.last().is_some_and(|item| indent <= item.indent);
                if skip || marker || ends_item {
                    check_block(&mut problems, section, &words, !items.is_empty());
                    words.clear();
                }
                if heading || table || quote {
                    while let Some(item) = items.pop() {
                        finish_item(&mut problems, section, item);
                    }
                } else if !skip {
                    while items.last().is_some_and(|item| indent <= item.indent) {
                        finish_item(&mut problems, section, items.pop().unwrap());
                    }
                }
                let line_number = self.starts[&section] + offset;
                if one_per_item && !blank {
                    let line_words: Vec<_> = trimmed
                        .split_whitespace()
                        .map(|text| Word {
                            text,
                            line: line_number,
                        })
                        .collect();
                    if marker && !items.is_empty() && !nested {
                        nested = true;
                        report(
                            &mut problems,
                            section,
                            &line_words,
                            "has a nested list",
                            &format!(
                                "Remove the nested list: write each {} as its own top-level `- ` list item. Update spec.md, then call done.",
                                item_name(section)
                            ),
                        );
                    } else if !marker && items.is_empty() && !outside {
                        outside = true;
                        report(
                            &mut problems,
                            section,
                            &line_words,
                            "has text outside a list item",
                            &format!(
                                "Write each {} as one `- ` list item, or write `None.` alone. Update spec.md, then call done.",
                                item_name(section)
                            ),
                        );
                    }
                }
                if skip {
                    continue;
                }
                let count = line.split_whitespace().count() - usize::from(marker);
                section_words += count;
                if section == Section::DoneWhen {
                    if indent == 0 {
                        outcomes.push((line_number, 0));
                    }
                    if let Some((_, words)) = outcomes.last_mut() {
                        *words += count;
                    }
                }
                if marker {
                    items.push(Item {
                        indent,
                        line: line_number,
                        words: Vec::new(),
                    });
                }
                let line_words: Vec<_> = line
                    .split_whitespace()
                    .skip(usize::from(marker))
                    .map(|text| Word {
                        text,
                        line: line_number,
                    })
                    .collect();
                if let Some(item) = items.last_mut() {
                    item.words.extend(line_words.iter().cloned());
                }
                words.extend(line_words);
            }
            check_block(&mut problems, section, &words, !items.is_empty());
            while let Some(item) = items.pop() {
                finish_item(&mut problems, section, item);
            }
            approved_words += section_words;
            match section {
                Section::Intent => over(
                    &mut problems,
                    self.starts.get(&section).copied(),
                    "## Intent".into(),
                    section_words,
                    INTENT_WORDS,
                    "words",
                ),
                Section::DoneWhen => {
                    for (n, (line, words)) in outcomes.iter().enumerate() {
                        over(
                            &mut problems,
                            Some(*line),
                            format!("## Done when outcome {}", n + 1),
                            *words,
                            OUTCOME_WORDS,
                            "words",
                        );
                    }
                    over(
                        &mut problems,
                        self.starts.get(&section).copied(),
                        "## Done when".into(),
                        outcomes.len(),
                        OUTCOMES,
                        "outcomes",
                    );
                }
                _ => {}
            }
        }
        // Outside states keep their own line shape (#479); they count only toward the total.
        let mut fence = None;
        for line in self
            .section(Section::OutsideStates)
            .unwrap_or_default()
            .lines()
        {
            let fenced = fence.is_some();
            track_fence(line, &mut fence);
            let trimmed = line.trim_start();
            if !(fenced || fence.is_some() || trimmed.starts_with(['#', '|'])) {
                approved_words += line.split_whitespace().count();
            }
        }
        over(
            &mut problems,
            None,
            "The text above ---".into(),
            approved_words,
            APPROVED_WORDS,
            "words",
        );
        problems.extend(self.check_changed_test_counts());
        problems
    }

    /// A count of existing tests in the text above `---`, such as "two existing tests", must
    /// match the number of files that `## Changed tests` lists, or zero without the section.
    fn check_changed_test_counts(&self) -> Vec<Problem> {
        let listed = self.changed_test_paths().len();
        let mut problems = Vec::new();
        for section in [
            Section::Intent,
            Section::DoneWhen,
            Section::BehaviorChoices,
            Section::OutOfScope,
            Section::KnownGaps,
            Section::OutsideStates,
        ] {
            let Some(body) = self.section(section) else {
                continue;
            };
            let mut fence = None;
            for (offset, line) in body.lines().enumerate() {
                let fenced = fence.is_some();
                track_fence(line, &mut fence);
                if fenced || fence.is_some() {
                    continue;
                }
                let Some(said) = existing_test_count(line) else {
                    continue;
                };
                if said != listed {
                    problems.push(problem(
                        Some(self.starts[&section] + offset),
                        format!(
                            "## {} says {said} existing {}, but ## Changed tests lists {listed}.",
                            section.name(),
                            if said == 1 { "test" } else { "tests" },
                        ),
                        "Make the count match the files under ## Changed tests, or remove the count, because ## Changed tests lists the files. Update spec.md, then call done.".into(),
                    ));
                    break;
                }
            }
        }
        problems
    }
}

/// The number words that a count of existing tests may use.
const NUMBER_WORDS: [&str; 21] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
];

/// The count in the first "<N> existing test(s)" or "<N> existing test file(s)" phrase of a
/// line. `<N>` is a number in digits or a number word up to twenty, in any case.
pub(crate) fn existing_test_count(line: &str) -> Option<usize> {
    let words: Vec<String> = line
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .collect();
    words.windows(3).find_map(|window| {
        let [number, existing, test] = window else {
            return None;
        };
        if existing != "existing" || !matches!(test.as_str(), "test" | "tests") {
            return None;
        }
        number
            .parse()
            .ok()
            .or_else(|| NUMBER_WORDS.iter().position(|word| word == number))
    })
}

#[cfg(test)]
mod tests {
    use super::{existing_test_count, text_limits};

    #[test]
    fn a_count_of_existing_tests_is_read_in_digits_or_words() {
        for (line, count) in [
            ("- Two existing tests change.", Some(2)),
            ("Rows keep 1 existing test green.", Some(1)),
            ("(three existing tests)", Some(3)),
            ("TWENTY existing tests move.", Some(20)),
            ("Zero existing tests change.", Some(0)),
            ("Two new tests cover it.", None),
            ("No existing tests change.", None),
            ("Two existing helpers change.", None),
            ("Existing tests stay.", None),
        ] {
            assert_eq!(existing_test_count(line), count, "{line}");
        }
    }

    #[test]
    fn the_brief_limits_name_the_targets_not_the_refusal_limits() {
        let limits = text_limits();
        for (target, limit) in [
            super::SENTENCE_WORDS,
            super::PARAGRAPH_WORDS,
            super::ITEM_WORDS,
            super::INTENT_WORDS,
            super::OUTCOME_WORDS,
            super::OUTCOMES,
            super::APPROVED_WORDS,
        ] {
            assert!(limits.contains(&format!("≤{target}")), "{target}: {limits}");
            assert!(!limits.contains(&format!("≤{limit}")), "{limit}: {limits}");
        }
    }
}
