//! Repeatable text redaction before content addressing. No secret enters an error.
const MARKER: &str = "[redacted]";

/// Values of the credential environment variables shared by evidence writers.
pub fn known_from_env() -> Vec<String> {
    [
        "AI_GATEWAY_API_KEY",
        "ADLC_JUDGE_API_KEY",
        "GITHUB_TOKEN",
        "GH_TOKEN",
    ]
    .into_iter()
    .filter_map(|name| std::env::var(name).ok())
    .filter(|value| !value.is_empty())
    .collect()
}

/// Redacts known values and common secret forms. Existing markers stay opaque.
pub fn scrub(text: &str, known: &[&str]) -> String {
    scrub_inner(text, known, false)
}

/// Also treats backticks and indented line breaks inside known values or tokens
/// as formatting, not as the end of a secret. Use on text to be flattened.
pub fn scrub_wrapped(text: &str, known: &[&str]) -> String {
    scrub_inner(text, known, true)
}

fn scrub_inner(text: &str, known: &[&str], wrapped: bool) -> String {
    let mut known: Vec<_> = known.iter().copied().filter(|s| !s.is_empty()).collect();
    // Longest first makes overlapping values independent of their input order.
    known.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    known.dedup();
    let mut text = text.to_string();
    loop {
        let next = patterns(&known_and_split_tokens(&text, &known, wrapped));
        if next == text {
            return next;
        }
        // Redaction can expose a word boundary. Each pass removes original text;
        // markers stay opaque, so the process stops without restoring secrets.
        text = next;
    }
}

fn formatting_break(byte: u8) -> bool {
    matches!(byte, b'`' | b'\r' | b'\n')
}

fn after_formatting_break(bytes: &[u8], at: usize) -> Option<usize> {
    match bytes.get(at)? {
        b'\r' if bytes.get(at + 1) == Some(&b'\n') => Some(horizontal(bytes, at + 2)),
        b'\n' => Some(horizontal(bytes, at + 1)),
        b'`' | b'\r' => Some(at + 1),
        _ => None,
    }
}

fn prefix_end(text: &str, prefix: &str, split: bool) -> Option<usize> {
    if text.starts_with(prefix) {
        return Some(prefix.len());
    }
    let bytes = text.as_bytes();
    if !split || bytes.first() != prefix.as_bytes().first() {
        return None;
    }
    let mut end = 0;
    for expected in prefix.bytes() {
        while bytes.get(end) != Some(&expected) {
            end = after_formatting_break(bytes, end)?;
        }
        end += 1;
    }
    Some(end)
}

fn known_and_split_tokens(text: &str, known: &[&str], wrapped: bool) -> String {
    let mut output = String::with_capacity(text.len());
    let split = wrapped && text.contains(['`', '\r', '\n']);
    let mut i = 0;
    while i < text.len() {
        let tail = &text[i..];
        if tail.starts_with(MARKER) {
            output.push_str(MARKER);
            i += MARKER.len();
        } else if let Some(end) = known
            .iter()
            .find_map(|secret| prefix_end(tail, secret, split))
            .or_else(|| {
                // Take a split token as a whole before the ordinary patterns
                // can consume just its first piece, such as in a header value.
                split
                    .then(|| token(tail, true))
                    .flatten()
                    .filter(|&end| tail.as_bytes()[..end].iter().copied().any(formatting_break))
            })
        {
            output.push_str(MARKER);
            i += end;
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
            .or_else(|| url_credentials(text, i))
            .or_else(|| jwt(text, i).map(|end| (i, end)))
            .or_else(|| field(text, i, "authorization", true))
            .or_else(|| bearer(text, i))
            .or_else(|| {
                ["token", "secret", "password", "api_key", "apikey"]
                    .iter()
                    .find_map(|key| field(text, i, key, false))
            })
            .or_else(|| token(tail, false).map(|end| (i, i + end)));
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
    if !header
        && matches!(bytes.get(at), Some(b':' | b'?' | b'+'))
        && bytes.get(at + 1) == Some(&b'=')
    {
        return value(text, horizontal(bytes, at + 2), false);
    }
    match bytes.get(at) {
        Some(b':') => {}
        Some(b'=') if !header => {}
        _ => return None,
    }
    let mut start = horizontal(bytes, at + 1);
    if !header {
        if bytes[at] == b':' {
            if bytes.get(at + 1) == Some(&b':') {
                return None;
            }
            if let Some(end) = typed_assignment(bytes, start)
                && let Some(found) = value(text, end, false)
            {
                return Some(found);
            }
        } else if bytes.get(at + 1) == Some(&b'>') {
            start = horizontal(bytes, at + 2);
        } else if bytes.get(at + 1) == Some(&b'=') {
            let mut end = at + 2;
            while bytes.get(end) == Some(&b'=') {
                end += 1;
            }
            if bytes.get(end).is_some_and(u8::is_ascii_whitespace) {
                return None;
            }
            start = end;
        }
    }
    if !header && type_annotation(&text[start..]) {
        return None;
    }
    value(text, start, header)
}

fn typed_assignment(bytes: &[u8], start: usize) -> Option<usize> {
    let mut at = start;
    let mut depth = 0usize;
    while let Some(&byte) = bytes.get(at) {
        if byte.is_ascii_whitespace() || b"\"'=,;){ }".contains(&byte) {
            break;
        }
        match byte {
            b'<' => depth += 1,
            b'>' => depth = depth.checked_sub(1)?,
            _ => (),
        }
        at += 1;
    }
    if at == start || depth != 0 {
        return None;
    }
    let before_space = at;
    at = horizontal(bytes, at);
    if bytes.get(at) != Some(&b'=') || matches!(bytes.get(at + 1), Some(b'=' | b'>')) {
        return None;
    }
    let quote = matches!(bytes.get(at + 1), Some(b'\'' | b'"'));
    if !(quote || at > before_space && bytes.get(at + 1).is_some_and(u8::is_ascii_whitespace)) {
        return None;
    }
    Some(horizontal(bytes, at + 1))
}

fn type_annotation(text: &str) -> bool {
    ["&str", "String"].iter().any(|ty| {
        text.strip_prefix(ty).is_some_and(|tail| {
            tail.is_empty()
                || tail.starts_with(|ch: char| {
                    ch.is_whitespace() || matches!(ch, ',' | ')' | '}' | ';' | '=')
                })
        })
    }) || text.starts_with("Option<")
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
            && (b.is_ascii_whitespace()
                || matches!(b, b',' | b';' | b'}' | b']' | b')' | b'"' | b'\''))
        {
            break;
        }
        end += 1;
    }
    let candidate = &text[start..end];
    (end > start && (header || quote.is_some() || secret_shaped(candidate))).then_some((start, end))
}

fn secret_shaped(candidate: &str) -> bool {
    candidate.chars().count() >= 6
        || candidate
            .bytes()
            .any(|b| b.is_ascii_digit() || b"-_./+=~".contains(&b))
}

fn url_credentials(text: &str, i: usize) -> Option<(usize, usize)> {
    if !boundary(text, i) || !text.as_bytes()[i].is_ascii_alphabetic() {
        return None;
    }
    let tail = &text[i..];
    let scheme = tail
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || b"+-.".contains(b))
        .count();
    let authority = tail.get(scheme..)?.strip_prefix("://")?;
    let end = authority
        .find(|ch: char| {
            ch.is_whitespace() || matches!(ch, '/' | '?' | '#' | '"' | '\'' | '<' | '>')
        })
        .unwrap_or(authority.len());
    let authority = &authority[..end];
    let at = authority.rfind('@')?;
    let start = i + scheme + 3;
    match authority[..at].find(':') {
        Some(colon) if colon + 1 != at => Some((start + colon + 1, start + at)),
        None if authority[..at].chars().count() >= 16 => Some((start, start + at)),
        _ => None,
    }
}

fn jwt(text: &str, i: usize) -> Option<usize> {
    if !boundary(text, i) || !text[i..].starts_with("eyJ") {
        return None;
    }
    let segment_len = |tail: &str| {
        tail.bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || b"_-".contains(b))
            .count()
    };
    let mut end = i;
    for _ in 0..2 {
        let len = segment_len(&text[end..]);
        if len == 0 || text.as_bytes().get(end + len) != Some(&b'.') {
            return None;
        }
        end += len + 1;
    }
    let len = segment_len(&text[end..]);
    (len > 0).then_some(end + len)
}

fn token(text: &str, split: bool) -> Option<usize> {
    let (prefixes, minimum, extra): (&[&str], _, &[u8]) = match text.as_bytes().first()? {
        b'g' => (
            &["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"],
            1,
            b"_",
        ),
        b'A' => (&["AKIA"], 16, b""),
        b'x' => (&["xoxa-", "xoxb-", "xoxp-", "xoxr-", "xoxs-"], 1, b"-_"),
        _ => return None,
    };
    for prefix in prefixes {
        if let Some(start) = prefix_end(text, prefix, split) {
            // Fixed-width credentials cannot continue onto the next line once
            // their payload is complete. Other token shapes vary in length.
            let complete = match *prefix {
                "AKIA" => 16,
                "github_pat_" => 82,
                _ if prefix.starts_with("gh") => 36,
                _ => usize::MAX,
            };
            let bytes = text.as_bytes();
            let mut count = 0;
            let mut end = start;
            let mut at = start;
            while let Some(&byte) = bytes.get(at) {
                if byte.is_ascii_alphanumeric() || extra.contains(&byte) {
                    at += 1;
                    end = at;
                    count += 1;
                } else if split
                    && (count < complete || byte == b'`')
                    && let Some(next) = after_formatting_break(bytes, at)
                {
                    at = next;
                } else {
                    break;
                }
            }
            if count >= minimum {
                return Some(end);
            }
        }
    }
    None
}
