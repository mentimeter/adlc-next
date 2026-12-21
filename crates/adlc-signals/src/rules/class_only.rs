//! Code whose only effect is to pick CSS class names.
use super::{CALL_SPACE, apostrophe_strings, bracket_items, class_call_args, mask, masked_string};

/// The JSX attributes whose value is a class string.
const CLASS_ATTRIBUTES: &[&str] = &["className={", "class={"];

/// Whether the bytes `start..end` of `source`, the text of the file `path`, lie in a class
/// value. A class value is an argument of a class-joining call, such as `clsx`, or the value of
/// a `className` or `class` attribute. It holds only string literals, each picked by guards
/// with `&&` or `? :`, so a change in it can only add or drop class names. A guard holds no
/// call, assignment, increment or decrement.
pub fn class_only(path: &str, source: &str, start: usize, end: usize) -> bool {
    if start >= end
        || end > source.len()
        || !source.is_char_boundary(start)
        || !source.is_char_boundary(end)
    {
        return false;
    }
    // Masking each part keeps the offsets of the span known.
    let strings = apostrophe_strings(path);
    let before = mask(&source[..start], strings);
    let span = mask(&source[start..end], strings);
    let masked = format!("{before}{span}{}", mask(&source[end..], strings));
    let span = before.len()..before.len() + span.len();
    (0..span.start)
        .filter(|at| masked.is_char_boundary(*at) && !name_char_before(&masked, *at))
        .flat_map(|at| class_values(&masked, at))
        .any(|value| value.start <= span.start && span.end <= value.end)
}

/// The byte ranges of the class values that start at byte `at` of masked `text`.
fn class_values(text: &str, at: usize) -> Vec<std::ops::Range<usize>> {
    let rest = &text[at..];
    let items = if let Some((args, _)) = class_call_args(rest) {
        args
    } else if let Some(attribute) = CLASS_ATTRIBUTES.iter().find(|a| rest.starts_with(**a)) {
        match bracket_items(rest, attribute.len() - 1) {
            Some((items, _)) if items.len() == 1 => items,
            _ => return Vec::new(),
        }
    } else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter(|item| class_value(&rest[item.clone()]))
        .map(|item| at + item.start..at + item.end)
        .collect()
}

/// Whether the character before byte `at` of `text` continues a name or a member access, so
/// that no call or attribute starts at `at`.
fn name_char_before(text: &str, at: usize) -> bool {
    text[..at]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || ['_', '$', '.'].contains(&c))
}

/// Whether masked `text` is a class value: a string, a guarded class value, or a choice
/// between two class values.
fn class_value(text: &str) -> bool {
    let text = text.trim_matches(CALL_SPACE);
    if masked_string(text) {
        return true;
    }
    let top = top_level(text);
    if let Some(&(question, _)) = top
        .iter()
        .find(|(at, byte)| *byte == b'?' && !optional_or_nullish(text, *at))
    {
        // The `:` that closes this `?`, past each nested `? :`.
        let mut open = 0usize;
        let colon = top
            .iter()
            .filter(|(at, _)| *at > question)
            .find(|(at, byte)| {
                match byte {
                    b'?' if !optional_or_nullish(text, *at) => open += 1,
                    b':' if open == 0 => return true,
                    b':' => open -= 1,
                    _ => {}
                }
                false
            });
        return colon.is_some_and(|&(colon, _)| {
            pure(&text[..question])
                && class_value(&text[question + 1..colon])
                && class_value(&text[colon + 1..])
        });
    }
    // A `||` or `??` could give the guard's own value, which is no class string.
    if top
        .iter()
        .any(|(at, _)| text[*at..].starts_with("||") || text[*at..].starts_with("??"))
    {
        return false;
    }
    if let Some(&(and, _)) = top
        .iter()
        .rev()
        .find(|(at, byte)| *byte == b'&' && text[at + 1..].starts_with('&'))
    {
        return pure(&text[..and]) && class_value(&text[and + 2..]);
    }
    text.strip_prefix('(').is_some_and(|inner| {
        bracket_items(text, 0).is_some_and(|(items, close)| {
            items.len() == 1 && close + 1 == text.len() && class_value(&inner[..close - 1])
        })
    })
}

/// The bytes of masked `text` outside each bracket, with their offsets.
fn top_level(text: &str) -> Vec<(usize, u8)> {
    let mut depth = 0usize;
    let mut out = Vec::new();
    for (at, byte) in text.bytes().enumerate() {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push((at, byte)),
            _ => {}
        }
    }
    out
}

/// Whether the `?` at byte `at` of `text` is part of `?.` or `??`.
fn optional_or_nullish(text: &str, at: usize) -> bool {
    let bytes = text.as_bytes();
    matches!(bytes.get(at + 1), Some(b'.' | b'?')) || (at > 0 && bytes[at - 1] == b'?')
}

/// Whether masked guard `text` only reads values: it holds no call, assignment, increment,
/// decrement, `new`, `await`, `yield` or `delete`.
fn pure(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut previous = None;
    for (at, &byte) in bytes.iter().enumerate() {
        let next = bytes.get(at + 1).copied();
        let calls = matches!(byte, b'(' | b'`')
            && previous.is_some_and(|p: u8| p.is_ascii_alphanumeric() || b"_$)].".contains(&p));
        let assigns = byte == b'='
            && !matches!(previous, Some(b'=' | b'!' | b'<' | b'>'))
            && next != Some(b'=');
        let arrow = byte == b'=' && next == Some(b'>');
        let steps = matches!(byte, b'+' | b'-') && next == Some(byte);
        if calls || assigns || arrow || steps {
            return false;
        }
        if !byte.is_ascii_whitespace() {
            previous = Some(byte);
        }
    }
    !text
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .any(|word| ["new", "await", "yield", "delete"].contains(&word))
}
