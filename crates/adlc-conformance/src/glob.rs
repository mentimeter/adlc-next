//! A reference matcher for the path globs of `mayWrite`, frozen paths and
//! harness-owned paths (contract section 8, issue #3).
//!
//! It is here only to check that the glob vectors agree with one another and
//! with the token rules below. It is not the core's matcher; the core must
//! pass the same vectors on its own.
//!
//! Tokens, read left to right:
//!
//! - `**/`: nothing, or any run of characters that ends with `/`;
//! - `**`: any run of characters, `/` included;
//! - `*`: any run of characters with no `/`;
//! - anything else is a literal, `?` and `[` included.
//!
//! The match keeps the set of path offsets the pattern can reach, one token at
//! a time, so the work is tokens times path length, with no backtracking.

#[derive(Debug, PartialEq, Eq)]
enum Token<'a> {
    AnyThenSlash,
    Any,
    Segment,
    Literal(&'a [u8]),
}

fn tokens(pattern: &[u8]) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut literal_start = 0;
    let mut i = 0;
    while i < pattern.len() {
        if pattern[i] != b'*' {
            i += 1;
            continue;
        }
        if literal_start < i {
            out.push(Token::Literal(&pattern[literal_start..i]));
        }
        if pattern.get(i + 1) == Some(&b'*') {
            if pattern.get(i + 2) == Some(&b'/') {
                out.push(Token::AnyThenSlash);
                i += 3;
            } else {
                out.push(Token::Any);
                i += 2;
            }
        } else {
            out.push(Token::Segment);
            i += 1;
        }
        literal_start = i;
    }
    if literal_start < pattern.len() {
        out.push(Token::Literal(&pattern[literal_start..]));
    }
    out
}

/// True when `path` matches `pattern` in full. Both are compared as bytes, so
/// non-ASCII text needs no special case: a literal always starts on a
/// character boundary.
pub fn matches(pattern: &str, path: &str) -> bool {
    let path = path.as_bytes();
    let end = path.len();
    let mut reach = vec![false; end + 1];
    reach[0] = true;
    for token in tokens(pattern.as_bytes()) {
        let mut next = vec![false; end + 1];
        match token {
            Token::Any => {
                let mut open = false;
                for i in 0..=end {
                    open |= reach[i];
                    next[i] = open;
                }
            }
            Token::AnyThenSlash => {
                let mut open = false;
                for i in 0..=end {
                    if reach[i] {
                        next[i] = true;
                        open = true;
                    }
                    if open && i < end && path[i] == b'/' {
                        next[i + 1] = true;
                    }
                }
            }
            Token::Segment => {
                let mut open = false;
                for i in 0..=end {
                    open |= reach[i];
                    next[i] |= open;
                    if i < end && path[i] == b'/' {
                        open = false;
                    }
                }
            }
            Token::Literal(text) => {
                for i in 0..=end {
                    if reach[i] && path[i..].starts_with(text) {
                        next[i + text.len()] = true;
                    }
                }
            }
        }
        reach = next;
    }
    reach[end]
}

/// A matcher by plain recursion over the pattern bytes. It is slow on purpose: it shares no
/// design with [`matches`] or the core matcher, so the exhaustive vectors can compare all three.
/// The branches follow the grammar in order: `**/`, then `**`, then `*`, then a literal byte.
pub fn matches_naive(pattern: &str, path: &str) -> bool {
    naive(pattern.as_bytes(), path.as_bytes())
}

fn naive(p: &[u8], s: &[u8]) -> bool {
    if let Some(rest) = p.strip_prefix(b"**/") {
        naive(rest, s) || (0..s.len()).any(|i| s[i] == b'/' && naive(rest, &s[i + 1..]))
    } else if let Some(rest) = p.strip_prefix(b"**") {
        (0..=s.len()).any(|i| naive(rest, &s[i..]))
    } else if let Some(rest) = p.strip_prefix(b"*") {
        (0..=s.len())
            .take_while(|&i| i == 0 || s[i - 1] != b'/')
            .any(|i| naive(rest, &s[i..]))
    } else if let Some((first, rest)) = p.split_first() {
        s.first() == Some(first) && naive(rest, &s[1..])
    } else {
        s.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_tokens_greedily() {
        assert_eq!(
            tokens(b"a/***/b"),
            [
                Token::Literal(b"a/"),
                Token::Any,
                Token::Segment,
                Token::Literal(b"/b"),
            ]
        );
        assert_eq!(tokens(b"**/x"), [Token::AnyThenSlash, Token::Literal(b"x")]);
        assert!(tokens(b"").is_empty());
    }

    #[test]
    fn segment_star_stops_at_slash() {
        assert!(matches("a/*", "a/b"));
        assert!(!matches("a/*", "a/b/c"));
        assert!(matches("a/*/c", "a//c"));
    }
}
