//! Scrubs a JSON record by its structure, so that the result stays valid JSON (contract §9.4).
//! The text rules run on each string and on each member value on its own. A redacted value
//! becomes a marker string. All other bytes stay as they are.

use super::{MARKER, Style, marker_len, open_private_key, patterns, scrub_text};

/// Whether `text` is a JSON object or array.
pub(super) fn is_container(text: &str) -> bool {
    matches!(text.trim_start().as_bytes().first(), Some(b'{' | b'['))
        && serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok()
}

/// An open container. `inherited` is the encoded name of the nearest enclosing key that names
/// a secret: each value inside the container counts as a value of that key.
enum Frame {
    Array {
        inherited: Option<String>,
    },
    /// An object. `secret_key` is the encoded name of its current key, when it names a secret.
    Object {
        secret_key: Option<String>,
        inherited: Option<String>,
    },
}

/// The key whose value the next value counts as, if that key names a secret.
fn context(frames: &[Frame]) -> Option<String> {
    match frames.last()? {
        Frame::Array { inherited } => inherited.clone(),
        Frame::Object {
            secret_key,
            inherited,
        } => secret_key.clone().or_else(|| inherited.clone()),
    }
}

/// Scrubs the valid JSON `text`.
pub(super) fn scrub(text: &str, known: &[(&str, &str)], style: Style) -> String {
    let mut walker = Walker {
        known,
        style,
        open_key: None,
    };
    let bytes = text.as_bytes();
    let mut output = String::with_capacity(text.len());
    let mut frames = Vec::new();
    let mut expect_key = false;
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                let inherited = context(&frames);
                frames.push(Frame::Object {
                    secret_key: None,
                    inherited,
                });
                expect_key = true;
            }
            b'[' => {
                let inherited = context(&frames);
                frames.push(Frame::Array { inherited });
                expect_key = false;
            }
            b'}' | b']' => {
                frames.pop();
                expect_key = false;
            }
            b',' => expect_key = matches!(frames.last(), Some(Frame::Object { .. })),
            b':' | b' ' | b'\t' | b'\n' | b'\r' => {}
            first => {
                let end = if first == b'"' {
                    string_end(bytes, i)
                } else {
                    scalar_end(bytes, i)
                };
                let literal = &text[i..end];
                let scrubbed = if expect_key {
                    expect_key = false;
                    let key = walker.settle(literal, None);
                    if let Some(Frame::Object { secret_key, .. }) = frames.last_mut() {
                        *secret_key = secret_name(&key);
                    }
                    key
                } else {
                    walker.literal(literal, context(&frames).as_deref())
                };
                if scrubbed != literal {
                    output.push_str(&text[copied..i]);
                    output.push_str(&scrubbed);
                    copied = end;
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    output.push_str(&text[copied..]);
    output
}

/// The end of the string literal that starts at `start`.
fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// The end of the number, `true`, `false` or `null` that starts at `start`.
fn scalar_end(bytes: &[u8], start: usize) -> usize {
    start
        + bytes[start..]
            .iter()
            .take_while(|b| !matches!(b, b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r'))
            .count()
}

fn encode(text: &str) -> String {
    serde_json::to_string(text).expect("a string encodes as JSON")
}

/// The encoded name of the key literal `key`, when the key names a secret. Known values do not
/// count: only the key rules decide.
fn secret_name(key: &str) -> Option<String> {
    let name = encode(&serde_json::from_str::<String>(key).ok()?);
    let probe = format!("{name}:\"x\"");
    (patterns(&probe, Style::default()) == format!("{name}:\"{MARKER}\"")).then_some(name)
}

/// `text` as one JSON string, number, `true`, `false` or `null`. A bare marker becomes a string.
fn as_literal(text: &str) -> Option<String> {
    if marker_len(text) == Some(text.len()) {
        return Some(encode(text));
    }
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .filter(|value| !value.is_array() && !value.is_object())
        .map(|_| text.to_string())
}

struct Walker<'a> {
    known: &'a [(&'a str, &'a str)],
    style: Style,
    /// The footer of a private key block that an earlier string started and did not end.
    open_key: Option<String>,
}

impl Walker<'_> {
    /// Scrubs one value literal, in document order. `context` is the encoded name of the secret
    /// key that the literal is a value of.
    fn literal(&mut self, literal: &str, context: Option<&str>) -> String {
        let Some(text) = literal
            .starts_with('"')
            .then(|| serde_json::from_str::<String>(literal).ok())
            .flatten()
        else {
            return self.settle(literal, context);
        };
        // The text rules redact a private key block up to its footer. Here the block can go on
        // over the next string values, so each one up to the footer becomes a marker.
        let marker = self.style.marker("private-key");
        let (literal, rest) = match self.open_key.take() {
            None => (literal.to_string(), text.as_str()),
            Some(footer) => match text.find(&footer) {
                None => {
                    self.open_key = Some(footer);
                    return encode(&marker);
                }
                Some(at) => {
                    let rest = &text[at + footer.len()..];
                    (encode(&format!("{marker}{rest}")), rest)
                }
            },
        };
        self.open_key = open_private_key(rest);
        self.settle(&literal, context)
    }

    /// Scrubs one literal on its own. Repeats [`Self::step`] until the literal no longer changes,
    /// as the text rules do.
    fn settle(&self, literal: &str, context: Option<&str>) -> String {
        let mut current = literal.to_string();
        loop {
            let next = self.step(&current, context);
            if next == current {
                return next;
            }
            current = next;
        }
    }

    /// Runs the text rules on the JSON bytes of the literal, as they run on any other text. When
    /// the result is not one JSON value, the literal stays for the next rule. Then the text
    /// rules run on the decoded string, where an escape is the character it stands for.
    fn step(&self, literal: &str, context: Option<&str>) -> String {
        let rules = |text: &str| scrub_text(text, self.known, self.style);
        let raw = match context {
            None => Some(rules(literal)),
            Some(key) => rules(&format!("{key}:{literal}"))
                .strip_prefix(key)
                .and_then(|rest| rest.strip_prefix(':'))
                .map(str::to_string),
        };
        let literal = raw
            .and_then(|raw| as_literal(&raw))
            .unwrap_or_else(|| literal.to_string());
        let Some(text) = literal
            .starts_with('"')
            .then(|| serde_json::from_str::<String>(&literal).ok())
            .flatten()
        else {
            return literal;
        };
        let scrubbed = rules(&text);
        if scrubbed == text {
            literal
        } else {
            encode(&scrubbed)
        }
    }
}
