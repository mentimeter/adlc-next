use crate::{Input, LintError, report::Hit, rules::Rule};
use regex::bytes::{Regex, RegexBuilder};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The most regexes that [`compiled`] keeps. The rules of a repository hold far fewer.
const KEPT_MAX: usize = 4096;

/// `source` compiled as a rule regex. A process keeps each regex that it compiled, because
/// every request loads the same rules again. A regex is the same for the same source and mode.
fn compiled(source: &str, multiline: bool) -> Result<Regex, regex::Error> {
    type Kept = HashMap<(String, bool), Regex>;
    static KEPT: OnceLock<Mutex<Kept>> = OnceLock::new();
    let kept = || {
        KEPT.get_or_init(Default::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if let Some(regex) = kept().get(&(source.to_owned(), multiline)) {
        return Ok(regex.clone());
    }
    let regex = RegexBuilder::new(source)
        .multi_line(multiline)
        .crlf(multiline)
        .size_limit(1 << 20)
        .build()?;
    let mut kept = kept();
    if kept.len() >= KEPT_MAX {
        kept.clear();
    }
    kept.insert((source.to_owned(), multiline), regex.clone());
    Ok(regex)
}

pub(crate) struct Compiled {
    patterns: Vec<Regex>,
    block: Option<Regex>,
    unless_line: Option<Regex>,
    unless_file: Option<Regex>,
    not_match: Option<Regex>,
    unless_same: Option<Regex>,
}

impl Compiled {
    pub fn new(rule: &Rule) -> Result<Self, LintError> {
        let compile = |source: &str, multiline: bool| {
            compiled(source, multiline).map_err(|e| rule.error(format!("invalid regex: {e}")))
        };
        let optional =
            |source: &Option<String>| source.as_ref().map(|s| compile(s, false)).transpose();
        let patterns = rule
            .pattern
            .as_ref()
            .map(|p| p.all())
            .unwrap_or_default()
            .iter()
            .map(|p| compile(p, rule.multiline))
            .collect::<Result<Vec<_>, _>>()?;
        if rule.pattern.is_some() && patterns.is_empty() {
            return Err(rule.error("pattern array must not be empty."));
        }
        let mut groups = None;
        for pattern in &patterns {
            let names: std::collections::BTreeSet<_> = pattern.capture_names().flatten().collect();
            if groups.as_ref().is_some_and(|groups| groups != &names) {
                return Err(rule.error("patterns need the same named groups."));
            }
            groups = Some(names);
            if let Some(value) = &rule.value
                && !pattern
                    .capture_names()
                    .flatten()
                    .any(|name| name == value.capture)
            {
                return Err(rule.error("value.capture must name a pattern group."));
            }
            if let Some(same) = rule.value.as_ref().and_then(|v| v.unless_same.as_ref())
                && [&same.capture, &same.place]
                    .into_iter()
                    .any(|group| !pattern.capture_names().flatten().any(|name| name == group))
            {
                return Err(rule.error(
                    "value.unlessSame.capture and value.unlessSame.where must name pattern groups.",
                ));
            }
        }
        if rule.value.is_some() && patterns.is_empty() {
            return Err(rule.error("value needs a pattern matcher."));
        }
        if rule
            .value
            .as_ref()
            .and_then(|v| v.min_entropy)
            .is_some_and(|v| !v.is_finite() || v < 0.0)
        {
            return Err(rule.error("minEntropy must be finite and nonnegative."));
        }
        Ok(Self {
            patterns,
            block: optional(&rule.block)?,
            unless_line: optional(&rule.unless_line)?,
            unless_file: optional(&rule.unless_file)?,
            not_match: rule
                .value
                .as_ref()
                .and_then(|v| v.not_match.as_ref())
                .map(|s| compile(s, false))
                .transpose()?,
            unless_same: rule
                .value
                .as_ref()
                .and_then(|v| v.unless_same.as_ref())
                .map(|same| compile(&same.pattern, false))
                .transpose()?,
        })
    }

    pub fn run(&self, rule: &Rule, input: &Input) -> Vec<Hit> {
        if self
            .unless_file
            .as_ref()
            .is_some_and(|r| r.is_match(&input.bytes))
        {
            return vec![];
        }
        if rule.file_name == Some(true) {
            // A file-name finding sits on line 1 but counts when any line of the file changed.
            let mut hit = rule.hit(input, 0, 0);
            hit.end_line = usize::MAX;
            return vec![hit];
        }
        let ranges = if let Some(block) = &self.block {
            let blocks = block_ranges(block, &input.bytes);
            if rule.multiline {
                blocks
            } else {
                blocks
                    .into_iter()
                    .flat_map(|block| {
                        line_ranges(&input.bytes[block.clone()])
                            .into_iter()
                            .map(move |line| block.start + line.start..block.start + line.end)
                    })
                    .collect()
            }
        } else if rule.multiline {
            std::iter::once(0..input.bytes.len()).collect()
        } else {
            line_ranges(&input.bytes)
        };
        let mut out = Vec::new();
        let mut reported = std::collections::BTreeSet::new();
        for range in ranges {
            let bytes = &input.bytes[range.clone()];
            for pattern in &self.patterns {
                for captures in pattern.captures_iter(bytes) {
                    if let Some(config) = &rule.value {
                        let Some(value) = captures.name(&config.capture) else {
                            continue;
                        };
                        let value = value.as_bytes();
                        let characters = String::from_utf8_lossy(value);
                        if config
                            .min_length
                            .is_some_and(|n| characters.chars().count() < n)
                            || config.min_entropy.is_some_and(|n| entropy(&characters) < n)
                            || (config.letter_and_digit
                                && (!characters.chars().any(char::is_alphabetic)
                                    || !characters.chars().any(char::is_numeric)))
                            || self.not_match.as_ref().is_some_and(|r| r.is_match(value))
                            || self.same_allowed(config, &captures, value)
                        {
                            continue;
                        }
                    }
                    let matched = captures
                        .name("finding")
                        .unwrap_or_else(|| captures.get(0).expect("full match"));
                    let start = range.start + matched.start();
                    let line_start = input.bytes[..start]
                        .iter()
                        .rposition(|b| *b == b'\n')
                        .map_or(0, |n| n + 1);
                    let line_end = input.bytes[start..]
                        .iter()
                        .position(|b| *b == b'\n')
                        .map_or(input.bytes.len(), |n| start + n);
                    let line_end = trim_cr(&input.bytes, line_start, line_end);
                    if self
                        .unless_line
                        .as_ref()
                        .is_some_and(|r| r.is_match(&input.bytes[line_start..line_end]))
                    {
                        continue;
                    }
                    // A text finding counts only on its own line, even for a multiline match.
                    if reported.insert(start) {
                        out.push(rule.hit(input, start, start));
                    }
                }
            }
        }
        out
    }
}

impl Compiled {
    fn same_allowed(
        &self,
        config: &crate::rules::Value,
        captures: &regex::bytes::Captures<'_>,
        value: &[u8],
    ) -> bool {
        let (Some(same), Some(regex)) = (&config.unless_same, &self.unless_same) else {
            return false;
        };
        captures
            .name(&same.capture)
            .is_some_and(|other| other.as_bytes() == value)
            && captures
                .name(&same.place)
                .is_some_and(|place| regex.is_match(place.as_bytes()))
    }
}

fn entropy(text: &str) -> f64 {
    let mut counts = std::collections::BTreeMap::<char, usize>::new();
    let mut length = 0;
    for c in text.chars() {
        *counts.entry(c).or_default() += 1;
        length += 1;
    }
    counts
        .into_values()
        .map(|n| {
            let p = n as f64 / length as f64;
            -p * p.log2()
        })
        .sum()
}

fn line_ranges(bytes: &[u8]) -> Vec<std::ops::Range<usize>> {
    let mut start = 0;
    let mut ranges = Vec::new();
    for (end, b) in bytes.iter().enumerate() {
        if *b == b'\n' {
            ranges.push(start..trim_cr(bytes, start, end));
            start = end + 1;
        }
    }
    ranges.push(start..trim_cr(bytes, start, bytes.len()));
    ranges
}

fn trim_cr(bytes: &[u8], start: usize, end: usize) -> usize {
    if end > start && bytes[end - 1] == b'\r' {
        end - 1
    } else {
        end
    }
}

fn block_ranges(block: &Regex, bytes: &[u8]) -> Vec<std::ops::Range<usize>> {
    let lines = line_ranges(bytes);
    let mut ranges = Vec::new();
    for (index, range) in lines.iter().enumerate() {
        let line = &bytes[range.clone()];
        let Some(header) = block.find(line) else {
            continue;
        };
        let mut indent = line
            .iter()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        // A list marker sits before the header key, not before its siblings.
        if line.get(indent) == Some(&b'-')
            && line.get(indent + 1).is_some_and(u8::is_ascii_whitespace)
        {
            indent += 1;
            indent += line[indent..]
                .iter()
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count();
        }
        let mut end = range.end;
        for next in &lines[index + 1..] {
            let line = &bytes[next.clone()];
            let blank = line.iter().all(u8::is_ascii_whitespace);
            let deeper = line
                .iter()
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count()
                > indent;
            if !blank && !deeper {
                break;
            }
            end = next.end;
        }
        ranges.push(range.start + header.end()..end);
    }
    ranges
}
