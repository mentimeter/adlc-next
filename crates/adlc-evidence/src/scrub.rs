//! Repeatable text redaction before content addressing. No secret enters an error.
const MARKER: &str = "[redacted]";

pub(crate) fn known_from_env() -> Vec<String> {
    ["AI_GATEWAY_API_KEY", "GITHUB_TOKEN", "GH_TOKEN"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .filter(|value| !value.is_empty())
        .collect()
}

/// Redacts known values and common secret forms. Existing markers stay opaque.
pub fn scrub(text: &str, known: &[&str]) -> String {
    let mut known: Vec<_> = known.iter().copied().filter(|s| !s.is_empty()).collect();
    // Longest first makes overlapping values independent of their input order.
    known.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    known.dedup();
    let mut text = text.to_string();
    loop {
        let next = patterns(&known_values(&text, &known));
        if next == text {
            return next;
        }
        // Redaction can expose a word boundary. Each pass removes original text;
        // markers stay opaque, so the process stops without restoring secrets.
        text = next;
    }
}

fn known_values(text: &str, known: &[&str]) -> String {
    let mut output = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let tail = &text[i..];
        if tail.starts_with(MARKER) {
            output.push_str(MARKER);
            i += MARKER.len();
        } else if let Some(secret) = known.iter().find(|secret| tail.starts_with(**secret)) {
            output.push_str(MARKER);
            i += secret.len();
        } else {
            let ch = tail.chars().next().expect("non-empty tail");
            output.push(ch);
            i += ch.len_utf8();
        }
    }
    output
}

fn patterns(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let tail = &text[i..];
        if tail.starts_with(MARKER) {
            output.push_str(MARKER);
            i += MARKER.len();
            continue;
        }
        let range = private_key(tail)
            .map(|end| (i, i + end))
            .or_else(|| field(text, i, "authorization", true))
            .or_else(|| bearer(text, i))
            .or_else(|| {
                ["token", "secret", "password", "api_key", "apikey"]
                    .iter()
                    .find_map(|key| field(text, i, key, false))
            })
            .or_else(|| token(tail).map(|end| (i, i + end)));
        if let Some((start, end)) = range {
            output.push_str(&text[i..start]);
            output.push_str(MARKER);
            i = end;
        } else {
            let ch = tail.chars().next().expect("non-empty tail");
            output.push(ch);
            i += ch.len_utf8();
        }
    }
    output
}

fn private_key(text: &str) -> Option<usize> {
    let rest = text.strip_prefix("-----BEGIN ")?;
    let header = rest.find("-----")?;
    let label = &rest[..header];
    if !(label == "PRIVATE KEY"
        || label.ends_with(" PRIVATE KEY")
        || label.ends_with(" PRIVATE KEY BLOCK"))
        || !label.bytes().all(|b| b.is_ascii_uppercase() || b == b' ')
    {
        return None;
    }
    let footer = format!("-----END {label}-----");
    let body = "-----BEGIN ".len() + header + 5;
    Some(
        text[body..]
            .find(&footer)
            .map_or(text.len(), |end| body + end + footer.len()),
    )
}

fn boundary(text: &str, i: usize) -> bool {
    i == 0
        || !text[..i]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
}

fn starts_case(text: &str, word: &str) -> bool {
    text.get(..word.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(word))
}

fn horizontal(bytes: &[u8], mut i: usize) -> usize {
    while bytes.get(i).is_some_and(|b| matches!(b, b' ' | b'\t')) {
        i += 1;
    }
    i
}

fn field(text: &str, i: usize, key: &str, header: bool) -> Option<(usize, usize)> {
    let key_boundary = boundary(text, i) || (!header && text[..i].ends_with('_'));
    if !key_boundary || !starts_case(&text[i..], key) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut at = i + key.len();
    if matches!(bytes.get(at), Some(b'\'' | b'"')) {
        at += 1;
    }
    at = horizontal(bytes, at);
    match bytes.get(at) {
        Some(b':') => {}
        Some(b'=') if !header => {}
        _ => return None,
    }
    value(text, horizontal(bytes, at + 1), header)
}

fn bearer(text: &str, i: usize) -> Option<(usize, usize)> {
    if !boundary(text, i) || !starts_case(&text[i..], "bearer") {
        return None;
    }
    let at = i + "bearer".len();
    let start = horizontal(text.as_bytes(), at);
    if start == at {
        return None;
    }
    value(text, start, false)
}

fn value(text: &str, mut start: usize, header: bool) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let quote = bytes
        .get(start)
        .copied()
        .filter(|b| matches!(b, b'\'' | b'"'));
    if quote.is_some() {
        start += 1;
    }
    let mut end = start;
    if text[start..].starts_with(MARKER) && quote.is_none() && !header {
        return Some((start, start + MARKER.len()));
    }
    while let Some(&b) = bytes.get(end) {
        if matches!(b, b'\n' | b'\r') {
            break;
        }
        if let Some(quote) = quote {
            if b == quote {
                break;
            }
            if b == b'\\' && bytes.get(end + 1).is_some() {
                end += 2;
                continue;
            }
        } else if !header
            && (b.is_ascii_whitespace() || matches!(b, b',' | b';' | b'}' | b']' | b'"' | b'\''))
        {
            break;
        }
        end += 1;
    }
    (end > start).then_some((start, end))
}

fn token(text: &str) -> Option<usize> {
    for prefix in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"] {
        if let Some(tail) = text.strip_prefix(prefix) {
            let len = tail
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                .count();
            if len > 0 {
                return Some(prefix.len() + len);
            }
        }
    }
    if let Some(tail) = text.strip_prefix("AKIA") {
        let len = tail.bytes().take_while(u8::is_ascii_alphanumeric).count();
        if len >= 16 {
            return Some(4 + len);
        }
    }
    for prefix in ["xoxa-", "xoxb-", "xoxp-", "xoxr-", "xoxs-"] {
        if let Some(tail) = text.strip_prefix(prefix) {
            let len = tail
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                .count();
            if len > 0 {
                return Some(prefix.len() + len);
            }
        }
    }
    None
}
