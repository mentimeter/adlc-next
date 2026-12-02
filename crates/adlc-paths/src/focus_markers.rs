//! The focus and skip marker match that the guard and `done` share (contract
//! sections 5 and 8). Both check text appended to an existing test file.
//!
//! The match is on tokens, not raw text:
//!
//! - whitespace around `.` does not count, so `it . only(` matches `.only`;
//! - a string in brackets is a member name, so `it['only'](` matches `.only`;
//! - a marker `.name` also matches `name` as a key inside braces, so the
//!   destructured alias in `const {only} = it` matches `.only`.
//!
//! A marker that starts or ends with an identifier character only matches at an
//! identifier boundary, so `.skip` does not match `.skipped`.

/// The first marker, in list order, that `text` holds, and its byte offset in
/// `text`.
pub fn find<'a>(text: &str, markers: &'a [String]) -> Option<(&'a str, usize)> {
    let normal = Normal::new(text);
    markers.iter().map(String::as_str).find_map(|marker| {
        let at = normal
            .find(marker)
            .or_else(|| member_name(marker).and_then(|name| normal.find_key(name)))?;
        Some((marker, normal.origin[at]))
    })
}

fn identifier(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
}

/// `name` when `marker` is `.name` and `name` is one identifier.
fn member_name(marker: &str) -> Option<&str> {
    let name = marker.strip_prefix('.')?;
    (!name.is_empty() && name.chars().all(identifier)).then_some(name)
}

/// The text with member access in one spelling, and the offset in the
/// original text of each byte.
struct Normal {
    text: String,
    origin: Vec<usize>,
}

impl Normal {
    fn new(text: &str) -> Self {
        let mut normal = Normal {
            text: String::with_capacity(text.len()),
            origin: Vec::with_capacity(text.len()),
        };
        let mut at = 0;
        while let Some(c) = text[at..].chars().next() {
            if c == '.' {
                normal.dot(at);
                at += 1;
                at = skip_whitespace(text, at);
            } else if let Some((name, end)) = bracket_string(text, at) {
                normal.dot(at);
                for (offset, c) in text[name..].char_indices() {
                    if name + offset >= end {
                        break;
                    }
                    normal.push(c, name + offset);
                }
                at = skip_bracket_end(text, end);
            } else {
                normal.push(c, at);
                at += c.len_utf8();
            }
        }
        normal
    }

    fn push(&mut self, c: char, at: usize) {
        self.text.push(c);
        self.origin.extend(std::iter::repeat_n(at, c.len_utf8()));
    }

    /// Pushes a `.` and drops the whitespace before it.
    fn dot(&mut self, at: usize) {
        while let Some(c) = self.text.chars().next_back().filter(|c| c.is_whitespace()) {
            self.text.pop();
            self.origin.truncate(self.origin.len() - c.len_utf8());
        }
        self.push('.', at);
    }

    /// The first offset of `marker` at identifier boundaries.
    fn find(&self, marker: &str) -> Option<usize> {
        let first = marker.chars().next()?;
        let starts = identifier(first);
        let ends = marker.chars().next_back().is_some_and(identifier);
        let text = &self.text;
        text.match_indices(marker)
            .find(|(start, _)| {
                (!starts || !text[..*start].chars().next_back().is_some_and(identifier))
                    && (!ends
                        || !text[start + marker.len()..]
                            .chars()
                            .next()
                            .is_some_and(identifier))
            })
            .map(|(start, _)| start)
    }

    /// The first offset of `name` as a key in an innermost `{…}`, such as
    /// `{only}`, `{ only: focused }` or `{ 'only': focused }`.
    fn find_key(&self, name: &str) -> Option<usize> {
        let text = &self.text;
        let mut open = None;
        for (at, c) in text.char_indices() {
            match c {
                '{' => open = Some(at + 1),
                '}' => {
                    let Some(start) = open.take() else { continue };
                    let mut part_start = start;
                    for part in text[start..at].split(',') {
                        let key_end = part.find([':', '=']).unwrap_or(part.len());
                        let key = part[..key_end].trim().trim_start_matches("...").trim();
                        let key = ['\'', '"', '`']
                            .iter()
                            .find_map(|q| key.strip_prefix(*q)?.strip_suffix(*q))
                            .unwrap_or(key);
                        if key == name
                            && let Some(offset) = part.find(name)
                        {
                            return Some(part_start + offset);
                        }
                        part_start += part.len() + 1;
                    }
                }
                _ => {}
            }
        }
        None
    }
}

fn skip_whitespace(text: &str, at: usize) -> usize {
    text.len() - text[at..].trim_start().len()
}

/// When `text[at..]` starts with `[`, optional whitespace and a quoted string
/// without escapes or line breaks, the offsets of the string's first byte and of
/// its closing quote.
fn bracket_string(text: &str, at: usize) -> Option<(usize, usize)> {
    text[at..].strip_prefix('[')?;
    let open = skip_whitespace(text, at + 1);
    let quote = text[open..]
        .chars()
        .next()
        .filter(|c| "'\"`".contains(*c))?;
    let name = open + 1;
    let len = text[name..].find([quote, '\\', '\n'])?;
    let close = name + len;
    let after = skip_whitespace(text, close + 1);
    (text[close..].starts_with(quote) && text[after..].starts_with(']')).then_some((name, close))
}

/// The offset after the `]` that follows the closing quote at `close`.
fn skip_bracket_end(text: &str, close: usize) -> usize {
    skip_whitespace(text, close + 1) + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn markers() -> Vec<String> {
        [".only", ".skip", "fit", "fdescribe", "#[ignore]"]
            .map(String::from)
            .to_vec()
    }

    fn marker(text: &str) -> Option<String> {
        find(text, &markers()).map(|(marker, _)| marker.to_string())
    }

    #[test]
    fn spellings_of_member_access_match() {
        for text in [
            "it.only('x', check);",
            "it . only('x', check);",
            "it. only('x', check);",
            "it\n  .only('x', check);",
            "it['only']('x', check);",
            "it [ \"only\" ]('x', check);",
            "it[`only`]('x', check);",
            "it?.['only']('x', check);",
            "const {only} = it; only('x', check);",
            "const { skip: later, only: focused } = it;",
            "const {\n  'only': focused,\n} = it;",
        ] {
            assert!(marker(text).is_some(), "{text}");
        }
    }

    #[test]
    fn other_names_do_not_match() {
        for text in [
            "it('x', check);",
            "it.onlyOnce('x', check);",
            "it['onlyOnce']('x', check);",
            "it[only]('x', check);",
            "const {onlyOnce} = it;",
            "const { mode: 'only' } = options;",
            "exit(1); profit();",
            "#[ignored]",
        ] {
            assert_eq!(marker(text), None, "{text}");
        }
    }

    #[test]
    fn the_offset_points_into_the_original_text() {
        let markers = markers();
        let text = "it('a');\nit [ 'only' ]('b');\n";
        let (marker, at) = find(text, &markers).unwrap();
        assert_eq!(marker, ".only");
        assert_eq!(&text[at..at + 1], "[");
        let text = "const {\n  only,\n} = it;";
        let (_, at) = find(text, &markers).unwrap();
        assert_eq!(&text[at..at + 4], "only");
    }

    #[test]
    fn identifier_markers_keep_their_boundaries() {
        assert_eq!(marker("fit('x', check);"), Some("fit".into()));
        assert_eq!(
            marker("x . fdescribe('x', check);"),
            Some("fdescribe".into())
        );
        assert_eq!(marker("#[ignore]\nfn later() {}"), Some("#[ignore]".into()));
    }
}
