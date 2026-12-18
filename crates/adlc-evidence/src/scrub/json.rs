//! Scrubs a JSON record by its structure, so that the result stays valid JSON (contract §9.4).
//! The text rules run on each string on its own. The value of a secret key becomes a marker
//! string. All other bytes stay as they are.

/// Whether `text` is a JSON object or array.
pub(super) fn is_container(text: &str) -> bool {
    matches!(text.trim_start().as_bytes().first(), Some(b'{' | b'['))
        && serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok()
}

enum Frame {
    Array,
    /// An object, with the scrubbed literal of its current key.
    Object(String),
}

/// Scrubs the valid JSON `text` with the text rules `rules`.
pub(super) fn scrub(text: &str, rules: &dyn Fn(&str) -> String) -> String {
    let bytes = text.as_bytes();
    let mut output = String::with_capacity(text.len());
    let mut frames = Vec::new();
    let mut expect_key = false;
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                frames.push(Frame::Object(String::new()));
                expect_key = true;
            }
            b'[' => {
                frames.push(Frame::Array);
                expect_key = false;
            }
            b'}' | b']' => {
                frames.pop();
                expect_key = false;
            }
            b',' => expect_key = matches!(frames.last(), Some(Frame::Object(_))),
            b':' | b' ' | b'\t' | b'\n' | b'\r' => {}
            first => {
                let end = if first == b'"' {
                    string_end(bytes, i)
                } else {
                    scalar_end(bytes, i)
                };
                let literal = &text[i..end];
                let scrubbed = match frames.last_mut() {
                    Some(Frame::Object(key)) if expect_key => {
                        *key = string(literal, rules);
                        expect_key = false;
                        key.clone()
                    }
                    Some(Frame::Object(key)) => member_value(key, literal, rules),
                    _ if first == b'"' => string(literal, rules),
                    _ => literal.to_string(),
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

/// Scrubs the text of a string literal. An unchanged string keeps its bytes.
fn string(literal: &str, rules: &dyn Fn(&str) -> String) -> String {
    let Ok(text) = serde_json::from_str::<String>(literal) else {
        return literal.to_string();
    };
    let scrubbed = rules(&text);
    if scrubbed == text {
        literal.to_string()
    } else {
        serde_json::to_string(&scrubbed).expect("a string encodes as JSON")
    }
}

/// Scrubs the value of the member `key`. The text rules decide whether the key names a secret
/// and whether this value counts, as they do for `"key": value` text.
fn member_value(key: &str, literal: &str, rules: &dyn Fn(&str) -> String) -> String {
    let pair = format!("{key}:{literal}");
    if rules(&pair) != pair
        && let Some(marker) = secret_marker(key, rules)
    {
        return serde_json::to_string(&marker).expect("a string encodes as JSON");
    }
    if literal.starts_with('"') {
        string(literal, rules)
    } else {
        literal.to_string()
    }
}

/// The marker that replaces a quoted value of `key`, when `key` names a secret.
fn secret_marker(key: &str, rules: &dyn Fn(&str) -> String) -> Option<String> {
    let probe = format!("{key}:\"x\"");
    let scrubbed = rules(&probe);
    let marker = scrubbed.strip_prefix(key)?.strip_prefix(':')?;
    (scrubbed != probe)
        .then(|| serde_json::from_str::<String>(marker).ok())
        .flatten()
}
