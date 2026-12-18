//! Repeatable text redaction before content addressing. No secret enters an error.
//! Evidence and review packets share these rules. Only the marker text differs.
use std::borrow::Cow;

mod json;

const MARKER: &str = "[redacted]";
const KIND_MARKER: &str = "<redacted:";

/// The credential environment variables shared by evidence writers and review
/// packets, with the label that a kind marker names.
const KNOWN_ENV: [(&str, &str); 4] = [
    ("AI_GATEWAY_API_KEY", "gateway-key"),
    ("ADLC_JUDGE_API_KEY", "gateway-key"),
    ("GITHUB_TOKEN", "github-token"),
    ("GH_TOKEN", "github-token"),
];

/// Values of the credential environment variables shared by evidence writers.
pub fn known_from_env() -> Vec<String> {
    labelled_known_from_env()
        .into_iter()
        .map(|(_, value)| value)
        .collect()
}

/// Values of the credential environment variables, each with its kind label.
/// A value with outer whitespace also adds its trimmed form.
pub fn labelled_known_from_env() -> Vec<(&'static str, String)> {
    let mut known = Vec::new();
    for (name, label) in KNOWN_ENV {
        let Ok(value) = std::env::var(name) else {
            continue;
        };
        let trimmed = value.trim();
        if !trimmed.is_empty() && trimmed != value {
            known.push((label, trimmed.to_string()));
        }
        if !value.is_empty() {
            known.push((label, value));
        }
    }
    known
}

/// Redacts known values and common secret forms. Existing markers stay opaque.
pub fn scrub(text: &str, known: &[&str]) -> String {
    let known: Vec<_> = known.iter().map(|value| ("known", *value)).collect();
    scrub_inner(text, &known, Style::default())
}

/// Also treats backticks and indented line breaks inside known values or tokens
/// as formatting, not as the end of a secret. Use on text to be flattened.
pub fn scrub_wrapped(text: &str, known: &[&str]) -> String {
    let known: Vec<_> = known.iter().map(|value| ("known", *value)).collect();
    let style = Style {
        wrapped: true,
        ..Style::default()
    };
    scrub_inner(text, &known, style)
}

/// Applies the rules of [`scrub`], but each marker names what it replaced, as in
/// `<redacted:token>`. Review packets use this form. Each known value is a
/// `(label, value)` pair; its marker is `<redacted:label>`.
pub fn scrub_with_kinds(text: &str, known: &[(&str, &str)]) -> String {
    let style = Style {
        kinds: true,
        ..Style::default()
    };
    scrub_inner(text, known, style)
}

#[derive(Clone, Copy, Default)]
struct Style {
    wrapped: bool,
    kinds: bool,
}

impl Style {
    fn marker<'a>(&self, kind: &'a str) -> Cow<'a, str> {
        if self.kinds {
            Cow::Owned(format!("{KIND_MARKER}{kind}>"))
        } else {
            Cow::Borrowed(MARKER)
        }
    }
}

/// The length of a marker at the start of `text`, in either form.
fn marker_len(text: &str) -> Option<usize> {
    if text.starts_with(MARKER) {
        return Some(MARKER.len());
    }
    let rest = text.strip_prefix(KIND_MARKER)?;
    let kind = rest
        .bytes()
        .take_while(|b| b.is_ascii_lowercase() || *b == b'-')
        .count();
    (kind > 0 && rest.as_bytes().get(kind) == Some(&b'>')).then_some(KIND_MARKER.len() + kind + 1)
}

fn scrub_inner(text: &str, known: &[(&str, &str)], style: Style) -> String {
    let mut known: Vec<_> = known
        .iter()
        .copied()
        .filter(|(_, value)| !value.is_empty())
        .collect();
    // Longest first makes overlapping values independent of their input order.
    known.sort_unstable_by(|a, b| {
        b.1.len()
            .cmp(&a.1.len())
            .then_with(|| a.1.cmp(b.1))
            .then_with(|| a.0.cmp(b.0))
    });
    known.dedup_by(|a, b| a.1 == b.1);
    let scrubbed = scrub_text(text, &known, style);
    // The text rules do not know JSON strings: a header value runs to a real line break.
    // When they break a JSON record, scrub the record by its structure instead.
    if scrubbed == text || !json::is_container(text) || json::is_container(&scrubbed) {
        return scrubbed;
    }
    json::scrub(text, &known, style)
}

fn scrub_text(text: &str, known: &[(&str, &str)], style: Style) -> String {
    let mut text = text.to_string();
    loop {
        let next = patterns(&known_and_split_tokens(&text, known, style), style);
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

fn known_and_split_tokens(text: &str, known: &[(&str, &str)], style: Style) -> String {
    let mut output = String::with_capacity(text.len());
    let split = style.wrapped && text.contains(['`', '\r', '\n']);
    let mut i = 0;
    while i < text.len() {
        let tail = &text[i..];
        if let Some(len) = marker_len(tail) {
            output.push_str(&tail[..len]);
            i += len;
        } else if let Some((kind, end)) = known
            .iter()
            .find_map(|(label, secret)| prefix_end(tail, secret, split).map(|end| (*label, end)))
            .or_else(|| {
                // Take a split token as a whole before the ordinary patterns
                // can consume just its first piece, such as in a header value.
                split
                    .then(|| token(text, i, true))
                    .flatten()
                    .map(|end| end - i)
                    .filter(|&end| tail.as_bytes()[..end].iter().copied().any(formatting_break))
                    .map(|end| ("token", end))
            })
        {
            output.push_str(&style.marker(kind));
            i += end;
        } else {
            let ch = tail.chars().next().expect("non-empty tail");
            output.push(ch);
            i += ch.len_utf8();
        }
    }
    output
}

fn patterns(text: &str, style: Style) -> String {
    let mut output = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let tail = &text[i..];
        if let Some(len) = marker_len(tail) {
            output.push_str(&tail[..len]);
            i += len;
            continue;
        }
        let range = private_key(tail)
            .map(|end| (i, i + end, "private-key"))
            .or_else(|| url_credentials(text, i).map(|(s, e)| (s, e, "url-credential")))
            .or_else(|| jwt(text, i).map(|end| (i, end, "token")))
            .or_else(|| {
                field(text, i, "authorization", true).map(|(s, e)| {
                    let kind = if starts_case(&text[s..], "bearer") {
                        "bearer"
                    } else {
                        "authorization"
                    };
                    (s, e, kind)
                })
            })
            .or_else(|| bearer(text, i).map(|(s, e)| (s, e, "bearer")))
            .or_else(|| {
                KEYS.iter()
                    .find_map(|key| field(text, i, key, false))
                    .map(|(s, e)| (s, e, "assignment"))
            })
            .or_else(|| token(text, i, false).map(|end| (i, end, "token")));
        if let Some((start, end, kind)) = range {
            output.push_str(&text[i..start]);
            let found = &text[start..end];
            // A marker in a value position stays as it is, in either form.
            if marker_len(found) == Some(found.len()) {
                output.push_str(found);
            } else {
                output.push_str(&style.marker(kind));
            }
            i = end;
        } else {
            let ch = tail.chars().next().expect("non-empty tail");
            output.push(ch);
            i += ch.len_utf8();
        }
    }
    output
}

/// Key names whose values are secrets. Matching ignores ASCII case.
const KEYS: [&str; 10] = [
    "token",
    "secret",
    "password",
    "passwd",
    "api_key",
    "api-key",
    "apikey",
    "private_key",
    "credentials",
    "credential",
];

fn private_key(text: &str) -> Option<usize> {
    let (body, footer) = private_key_header(text)?;
    Some(
        text[body..]
            .find(&footer)
            .map_or(text.len(), |end| body + end + footer.len()),
    )
}

/// The end of the private key header at the start of `text`, and the footer that ends the block.
fn private_key_header(text: &str) -> Option<(usize, String)> {
    let rest = text.strip_prefix("-----BEGIN ")?;
    let header = rest.find("-----")?;
    let label = &rest[..header];
    if !label.contains("PRIVATE KEY") || label.contains(['\r', '\n']) {
        return None;
    }
    Some((
        "-----BEGIN ".len() + header + 5,
        format!("-----END {label}-----"),
    ))
}

/// The footer of a private key block that starts in `text` but does not end in it.
fn open_private_key(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(at) = rest.find("-----BEGIN ") {
        rest = &rest[at..];
        let Some((body, footer)) = private_key_header(rest) else {
            rest = &rest["-----BEGIN ".len()..];
            continue;
        };
        let Some(end) = rest[body..].find(&footer) else {
            return Some(footer);
        };
        rest = &rest[body + end + footer.len()..];
    }
    None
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
    // A key name may end a longer name, as in `DB_PASSWORD` or `dbpassword`, but a
    // header name must stand alone.
    if (header && !boundary(text, i)) || !starts_case(&text[i..], key) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut at = i + key.len();
    let quoted_key = matches!(bytes.get(at), Some(b'\'' | b'"'));
    if quoted_key {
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
            // `key => name` is a match arm or a hash entry that names code.
            if start > at + 2 && plain_name(&text[start..]) {
                return None;
            }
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
    if !header && bytes[at] == b':' && !quoted_key && type_shaped(&text[start..]) {
        return None;
    }
    value(text, start, header)
}

/// A run of ASCII letters and underscores up to a value terminator.
fn plain_name(text: &str) -> bool {
    let end = text
        .bytes()
        .take_while(|b| b.is_ascii_alphabetic() || *b == b'_')
        .count();
    end > 0
        && text.as_bytes().get(end).is_none_or(|b| {
            b.is_ascii_whitespace() || matches!(b, b',' | b';' | b'}' | b']' | b')')
        })
}

/// A type after `key:`, such as `string;`, `u128)`, `&Secret = x` or
/// `Vec<Token>`: a primitive or capitalised name, then the end of the text, a
/// type delimiter, or a spaced `=`.
fn type_shaped(value: &str) -> bool {
    let value = value.strip_prefix('&').unwrap_or(value).trim_start();
    let end = value
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    let identifier = &value[..end];
    let primitive = [
        "str", "u8", "u16", "u32", "u64", "u128", "i8", "i16", "i32", "i64", "i128", "usize",
        "isize", "bool", "f32", "f64", "string", "number", "boolean",
    ]
    .contains(&identifier);
    if !primitive
        && !identifier
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_uppercase)
    {
        return false;
    }
    let rest = &value[end..];
    let trimmed = rest.trim_start();
    match trimmed.as_bytes().first() {
        None => true,
        Some(b'=') => trimmed.len() < rest.len(),
        Some(b) => b"<,)>;|[&".contains(b),
    }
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
    if let Some(len) = marker_len(&text[start..])
        && quote.is_none()
        && !header
    {
        return Some((start, start + len));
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

/// A prefixed token starts at a boundary: the start of the text, a byte that is
/// not alphanumeric, `_` or `-`, an escape such as `\n`, or a percent-encoded
/// byte such as `%3D`.
fn token_boundary(text: &str, i: usize) -> bool {
    let bytes = text.as_bytes();
    i == 0
        || !bytes[i - 1].is_ascii_alphanumeric() && !b"_-".contains(&bytes[i - 1])
        || i >= 2 && bytes[i - 2] == b'\\'
        || i >= 3 && bytes[i - 3] == b'%' && bytes[i - 2..i].iter().all(u8::is_ascii_hexdigit)
}

fn token(text: &str, i: usize, split: bool) -> Option<usize> {
    let tail = &text[i..];
    let prefixes: &[&str] = match tail.as_bytes().first()? {
        b'g' => &[
            "ghp_",
            "gho_",
            "ghu_",
            "ghs_",
            "ghr_",
            "github_pat_",
            "glpat-",
        ],
        b'A' => &["AKIA", "ASIA", "AIza"],
        b'x' => &["xoxa-", "xoxb-", "xoxp-", "xoxr-", "xoxs-"],
        b's' => &["sk-", "sk_live_", "sk_test_"],
        b'r' => &["rk_live_", "rk_test_"],
        b'n' => &["npm_"],
        _ => return None,
    };
    if !token_boundary(text, i) {
        return None;
    }
    // A bare prefix or a short identifier that starts like one is code.
    const MINIMUM: usize = 16;
    for prefix in prefixes {
        if let Some(start) = prefix_end(tail, prefix, split) {
            // Fixed-width credentials cannot continue onto the next line once
            // their payload is complete. Other token shapes vary in length.
            let complete = match *prefix {
                "AKIA" | "ASIA" => 16,
                "github_pat_" => 82,
                _ if prefix.starts_with("gh") => 36,
                _ => usize::MAX,
            };
            let bytes = tail.as_bytes();
            let mut count = 0;
            let mut end = start;
            let mut at = start;
            while let Some(&byte) = bytes.get(at) {
                if byte.is_ascii_alphanumeric() || b"_-.".contains(&byte) {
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
            // A full stop after a token ends the sentence.
            while count > 0 && bytes[end - 1] == b'.' {
                end -= 1;
                count -= 1;
            }
            if count >= MINIMUM {
                return Some(i + end);
            }
        }
    }
    None
}
