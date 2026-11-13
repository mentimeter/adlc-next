use crate::MutatorError;
use regex::{Captures, Regex, RegexBuilder};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Substitute {
    pub pattern: String,
    pub replacement: String,
    #[serde(default)]
    pub all: bool,
}
enum Part {
    Text(String),
    Group(usize),
    Arithmetic(usize, bool, i128),
}
pub(crate) struct Compiled {
    regex: Regex,
    parts: Vec<Part>,
    all: bool,
}
impl Compiled {
    pub(crate) fn new(spec: &Substitute) -> Result<Self, MutatorError> {
        let error = |message| MutatorError::new(format!("Invalid substitution: {message}."));
        let regex = RegexBuilder::new(&spec.pattern)
            .size_limit(1 << 20)
            .dfa_size_limit(1 << 20)
            .build()
            .map_err(|e| error(e.to_string()))?;
        let mut parts = Vec::new();
        let mut rest = spec.replacement.as_str();
        while let Some(at) = rest.find('$') {
            if at > 0 {
                parts.push(Part::Text(rest[..at].into()));
            }
            rest = &rest[at + 1..];
            if let Some(after) = rest.strip_prefix('$') {
                parts.push(Part::Text("$".into()));
                rest = after;
                continue;
            }
            let braced = rest.starts_with('{');
            let token = if braced {
                let end = rest
                    .find('}')
                    .ok_or_else(|| error("unclosed group".into()))?;
                let token = &rest[1..end];
                rest = &rest[end + 1..];
                token
            } else {
                let end = rest.bytes().take_while(u8::is_ascii_digit).count();
                let token = &rest[..end];
                rest = &rest[end..];
                token
            };
            let digits = token.bytes().take_while(u8::is_ascii_digit).count();
            let group = token[..digits]
                .parse::<usize>()
                .map_err(|_| error("expected a numeric group after $".into()))?;
            if group >= regex.captures_len() {
                return Err(error(format!("group {group} is not in the pattern")));
            }
            let tail = &token[digits..];
            if tail.is_empty() {
                parts.push(Part::Group(group));
            } else if braced
                && (tail.starts_with('+') || tail.starts_with('-'))
                && tail[1..].bytes().all(|b| b.is_ascii_digit())
            {
                let amount = tail[1..]
                    .parse::<i128>()
                    .map_err(|_| error("arithmetic constant exceeds i128".into()))?;
                parts.push(Part::Arithmetic(group, tail.starts_with('+'), amount));
            } else {
                return Err(error("invalid group expression".into()));
            }
        }
        if !rest.is_empty() {
            parts.push(Part::Text(rest.into()));
        }
        Ok(Self {
            regex,
            parts,
            all: spec.all,
        })
    }
    fn expand(&self, caps: &Captures<'_>) -> Option<String> {
        let mut text = String::new();
        for part in &self.parts {
            match part {
                Part::Text(s) => text.push_str(s),
                Part::Group(n) => text.push_str(caps.get(*n).map_or("", |m| m.as_str())),
                Part::Arithmetic(n, plus, k) => {
                    let value = caps.get(*n)?.as_str().parse::<i128>().ok()?;
                    let value = if *plus {
                        value.checked_add(*k)?
                    } else {
                        value.checked_sub(*k)?
                    };
                    if value < 0 {
                        return None;
                    }
                    text.push_str(&value.to_string());
                }
            }
        }
        Some(text)
    }
    pub(crate) fn edits(&self, text: &str) -> Vec<(usize, usize, String)> {
        let mut edits = Vec::new();
        for caps in self.regex.captures_iter(text) {
            let whole = caps.get(0).expect("whole match");
            match self.expand(&caps) {
                Some(replacement) => edits.push((whole.start(), whole.end(), replacement)),
                None if self.all => return Vec::new(),
                None => {}
            }
        }
        if !self.all || edits.is_empty() {
            return edits;
        }
        let mut result = String::new();
        let mut last = 0;
        for (start, end, replacement) in edits {
            result.push_str(&text[last..start]);
            result.push_str(&replacement);
            last = end;
        }
        result.push_str(&text[last..]);
        vec![(0, text.len(), result)]
    }
}
pub fn apply(text: &str, spec: &Substitute) -> Result<Vec<String>, MutatorError> {
    Ok(Compiled::new(spec)?
        .edits(text)
        .into_iter()
        .map(|(start, end, replacement)| {
            format!("{}{}{}", &text[..start], replacement, &text[end..])
        })
        .collect())
}
