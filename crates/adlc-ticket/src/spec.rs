use crate::{Problem, program};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Intent,
    DoneWhen,
    OutOfScope,
    Behavior,
    Appendix,
}

impl Section {
    pub const ALL: [Self; 5] = [
        Self::Intent,
        Self::DoneWhen,
        Self::OutOfScope,
        Self::Behavior,
        Self::Appendix,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Intent => "Intent",
            Self::DoneWhen => "Done when",
            Self::OutOfScope => "Out of scope",
            Self::Behavior => "Behavior",
            Self::Appendix => "Appendix",
        }
    }
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }
}

#[derive(Debug)]
pub struct DoneLine {
    pub number: usize,
    pub line: usize,
    pub text: String,
}
#[derive(Debug)]
pub struct Check {
    pub number: usize,
    pub line: usize,
    pub command: String,
}
#[derive(Debug)]
pub struct Spec {
    sections: BTreeMap<Section, String>,
    starts: BTreeMap<Section, usize>,
}

pub(crate) fn problem(line: Option<usize>, message: String, next: String) -> Problem {
    Problem {
        file: "spec.md",
        line,
        message,
        next,
    }
}

/// Headings inside backtick or tilde fences are prose, not section boundaries.
pub fn parse(text: &str) -> Result<Spec, Vec<Problem>> {
    let normalized = text.replace("\r\n", "\n");
    let mut spec = Spec {
        sections: BTreeMap::new(),
        starts: BTreeMap::new(),
    };
    let mut errors = Vec::new();
    let mut current = None;
    let mut title = false;
    let mut fence: Option<(char, usize)> = None;
    for (i, raw) in normalized.lines().enumerate() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        let marker = trimmed.chars().next();
        let count = marker.map_or(0, |m| trimmed.chars().take_while(|c| *c == m).count());
        let was_fenced = fence.is_some();
        if let Some((m, length)) = fence {
            if marker == Some(m) && count >= length && trimmed[count..].trim().is_empty() {
                fence = None;
            }
        } else if matches!(marker, Some('`' | '~')) && count >= 3 {
            fence = Some((marker.unwrap(), count));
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
                match Section::named(name) {
                    Some(section) if title && !spec.sections.contains_key(&section) && current.is_none_or(|s| s < section) => {
                        current = Some(section); spec.sections.insert(section, String::new()); spec.starts.insert(section, i + 2);
                    }
                    _ => errors.push(problem(Some(i + 1), format!("Heading `## {name}` is unknown, repeated or out of order."), "Use Intent, Done when, Out of scope, optional Behavior, then Appendix, in that order.".into())),
                }
                continue;
            }
            if !title && !line.trim().is_empty() {
                errors.push(problem(
                    Some(i + 1),
                    "Content appears before the title.".into(),
                    "Start spec.md with # <title>.".into(),
                ));
            }
        }
        if let Some(section) = current {
            let body = spec.sections.get_mut(&section).unwrap();
            body.push_str(raw);
            body.push('\n');
        }
    }
    if !title {
        errors.push(problem(
            None,
            "The spec has no title.".into(),
            "Add # <title> before Intent.".into(),
        ));
    }
    for section in [
        Section::Intent,
        Section::DoneWhen,
        Section::OutOfScope,
        Section::Appendix,
    ] {
        if !spec.sections.contains_key(&section) {
            errors.push(problem(
                None,
                format!("Missing ## {}.", section.name()),
                format!("Add ## {} in the required order.", section.name()),
            ));
        }
    }
    if errors.is_empty() {
        Ok(spec)
    } else {
        Err(errors)
    }
}

impl Spec {
    pub fn section(&self, s: Section) -> Option<&str> {
        self.sections.get(&s).map(String::as_str)
    }
    pub fn done_when(&self) -> Vec<DoneLine> {
        self.section(Section::DoneWhen)
            .unwrap_or_default()
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
            .enumerate()
            .map(|(n, (offset, text))| DoneLine {
                number: n + 1,
                line: self.starts[&Section::DoneWhen] + offset,
                text: text.into(),
            })
            .collect()
    }
    pub fn checks(&self) -> Vec<Check> {
        let mut fence: Option<char> = None;
        self.section(Section::Appendix)
            .unwrap_or_default()
            .lines()
            .enumerate()
            .filter_map(|(offset, line)| {
                let line = line.trim();
                if line.starts_with("```") || line.starts_with("~~~") {
                    let marker = line.chars().next().unwrap();
                    if fence == Some(marker) {
                        fence = None;
                    } else if fence.is_none() {
                        fence = Some(marker);
                    }
                    return None;
                }
                if fence.is_some() {
                    return None;
                }
                let (number, command) = line.strip_prefix("Check ")?.split_once(':')?;
                let number = number.parse().ok()?;
                let command = command.trim().strip_prefix('`')?.strip_suffix('`')?;
                if command.contains('`') {
                    return None;
                }
                Some(Check {
                    number,
                    line: self.starts[&Section::Appendix] + offset,
                    command: command.into(),
                })
            })
            .collect()
    }
    pub fn check(&self, lookup: &program::Lookup) -> Vec<Problem> {
        let checks = self.checks();
        let mut problems = Vec::new();
        let outcomes = self.done_when();
        if outcomes.is_empty() {
            problems.push(problem(
                None,
                "Done when has no outcomes.".into(),
                "Add an outcome and its Check 1: `<command>` in Appendix.".into(),
            ));
        }
        for outcome in outcomes {
            let matches: Vec<_> = checks
                .iter()
                .filter(|c| c.number == outcome.number)
                .collect();
            if matches.len() != 1 {
                problems.push(problem(
                    Some(outcome.line),
                    format!(
                        "Done-when line {} (`{}`) needs exactly one check.",
                        outcome.number, outcome.text
                    ),
                    format!(
                        "Add Check {}: `<command>` once in Appendix, then call done.",
                        outcome.number
                    ),
                ));
            }
        }
        for check in checks {
            if let Err(message) = lookup.find(&check.command) {
                problems.push(problem(
                    Some(check.line),
                    message,
                    format!(
                        "Install the program or fix Check {}: `{}`, then call done.",
                        check.number, check.command
                    ),
                ));
            }
        }
        problems
    }
}
