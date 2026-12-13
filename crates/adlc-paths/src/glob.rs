//! The glob matcher of `mayWrite`, protected and harness-owned patterns.
//!
//! A pattern is a list of tokens, read left to right:
//!
//! - `**/`: nothing, or any run of bytes that ends with `/`;
//! - `**`: any run of bytes, `/` included;
//! - `*`: any run of bytes without `/`;
//! - anything else is a literal. `?` and `[` are literals too.
//!
//! The matcher keeps the set of path offsets that the tokens so far can
//! reach. Each token turns that set into the next one in one pass over the
//! path, so the work is the number of tokens times the length of the path,
//! and a pattern such as `**/**/**/x` cannot make it backtrack.
//!
//! Paths are compared as bytes. A newline is an ordinary byte, so `**` and `*`
//! cross it, as a name with a newline in it is still a name.

/// One piece of a pattern.
#[derive(Debug, PartialEq, Eq)]
enum Token<'a> {
    /// `**/`
    AnyRunToSlash,
    /// `**`
    Any,
    /// `*`
    AnyInSegment,
    Literal(&'a [u8]),
}

fn tokenise(pattern: &[u8]) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut literal_from = 0;
    let mut at = 0;
    while at < pattern.len() {
        if pattern[at] != b'*' {
            at += 1;
            continue;
        }
        if literal_from < at {
            tokens.push(Token::Literal(&pattern[literal_from..at]));
        }
        if pattern[at..].starts_with(b"**/") {
            tokens.push(Token::AnyRunToSlash);
            at += 3;
        } else if pattern[at..].starts_with(b"**") {
            tokens.push(Token::Any);
            at += 2;
        } else {
            tokens.push(Token::AnyInSegment);
            at += 1;
        }
        literal_from = at;
    }
    if literal_from < pattern.len() {
        tokens.push(Token::Literal(&pattern[literal_from..]));
    }
    tokens
}

/// Applies one token to the set `from` of reachable offsets and writes the
/// offsets it reaches into `to`, which must be all `false`.
fn step(token: &Token<'_>, path: &[u8], from: &[bool], to: &mut [bool]) {
    let end = path.len();
    match token {
        Token::Any => {
            let mut open = false;
            for at in 0..=end {
                open |= from[at];
                to[at] = open;
            }
        }
        Token::AnyRunToSlash => {
            // From an offset, the run may be empty, or it may go on to just
            // after any later slash.
            let mut open = false;
            for at in 0..=end {
                if from[at] {
                    open = true;
                    to[at] = true;
                }
                if open && at > 0 && path[at - 1] == b'/' {
                    to[at] = true;
                }
            }
        }
        Token::AnyInSegment => {
            let mut open = false;
            for at in 0..=end {
                open |= from[at];
                to[at] = open;
                if at < end && path[at] == b'/' {
                    open = false;
                }
            }
        }
        Token::Literal(text) => {
            if text.len() <= end {
                for at in 0..=end - text.len() {
                    if from[at] && path[at..].starts_with(text) {
                        to[at + text.len()] = true;
                    }
                }
            }
        }
    }
}

/// True when `path` matches `pattern` in full.
pub fn matches(pattern: &str, path: &str) -> bool {
    let path = path.as_bytes();
    let mut reach = vec![false; path.len() + 1];
    let mut next = vec![false; path.len() + 1];
    reach[0] = true;
    for token in tokenise(pattern.as_bytes()) {
        next.fill(false);
        step(&token, path, &reach, &mut next);
        std::mem::swap(&mut reach, &mut next);
    }
    reach[path.len()]
}

/// True when `path` matches at least one of `patterns`.
pub fn any_match(patterns: &[String], path: &str) -> bool {
    patterns.iter().any(|pattern| matches(pattern, path))
}

/// True when a pattern could match the folder itself or a path below it.
/// Reaching the end of the prefix before the last token may over-match;
/// a protected rule must never be missed.
pub(crate) fn may_match_below(pattern: &str, dir: &str) -> bool {
    if matches(pattern, dir) {
        return true;
    }
    let prefix = below_prefix(dir);
    let path = prefix.as_bytes();
    let mut reach = vec![false; path.len() + 1];
    let mut next = vec![false; path.len() + 1];
    reach[0] = true;
    for token in tokenise(pattern.as_bytes()) {
        if reach[path.len()] {
            return true;
        }
        if let Token::Literal(text) = &token
            && reach.iter().enumerate().any(|(at, reached)| {
                *reached && path.len() - at < text.len() && text.starts_with(&path[at..])
            })
        {
            return true;
        }
        next.fill(false);
        step(&token, path, &reach, &mut next);
        std::mem::swap(&mut reach, &mut next);
    }
    reach[path.len()]
}

/// True only when a reachable head is followed by tokens that match every
/// suffix. Other shapes are not proof that the whole subtree is writable.
pub(crate) fn covers_below(pattern: &str, dir: &str) -> bool {
    let tokens = tokenise(pattern.as_bytes());
    let prefix = below_prefix(dir);
    let path = prefix.as_bytes();
    let mut reach = vec![false; path.len() + 1];
    let mut next = vec![false; path.len() + 1];
    reach[0] = true;
    for (split, token) in tokens.iter().enumerate() {
        // The universal tail also consumes the rest of the folder prefix.
        if reach.iter().any(|reached| *reached) && matches_every_suffix(&tokens[split..]) {
            return true;
        }
        next.fill(false);
        step(token, path, &reach, &mut next);
        std::mem::swap(&mut reach, &mut next);
    }
    false
}

fn below_prefix(dir: &str) -> String {
    if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    }
}

/// True when the pattern matches every path, the empty one and those with
/// slashes included: `**`, `**/*`, `**/**` and the like. A pattern with no
/// `**` is not one of them, as `*` stops at a slash.
pub(crate) fn matches_every_path(pattern: &str) -> bool {
    matches_every_suffix(&tokenise(pattern.as_bytes()))
}

fn matches_every_suffix(tokens: &[Token<'_>]) -> bool {
    let Some((last, before)) = tokens.split_last() else {
        return false;
    };
    let runs_only = before
        .iter()
        .all(|t| matches!(t, Token::Any | Token::AnyRunToSlash));
    match last {
        Token::Any => runs_only,
        Token::AnyInSegment => runs_only && !before.is_empty(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_read_greedily_from_the_left() {
        assert_eq!(
            tokenise(b"a/***/b"),
            [
                Token::Literal(b"a/"),
                Token::Any,
                Token::AnyInSegment,
                Token::Literal(b"/b"),
            ]
        );
        assert_eq!(
            tokenise(b"**/x"),
            [Token::AnyRunToSlash, Token::Literal(b"x")]
        );
        assert!(tokenise(b"").is_empty());
    }

    #[test]
    fn finds_the_patterns_that_match_every_path() {
        for wide in ["**", "**/*", "**/**", "***", "**/**/*"] {
            assert!(matches_every_path(wide), "{wide}");
        }
        for narrow in ["", "*", "**/", "src/**", "**/*.rs", "**/*/*", "a", "*/**"] {
            assert!(!matches_every_path(narrow), "{narrow}");
        }
    }

    #[test]
    fn protected_patterns_may_match_a_folder_or_its_descendants() {
        for (pattern, dir, expected) in [
            ("tests/unit/fee_test.rs", "tests/unit", true),
            ("tests/**", "tests/unit", true),
            ("**/*_test.rs", "src", true),
            ("tests/unit/fee_test.rs", "tests", true),
            ("tests/unit", "tests/unit", true),
            ("tests/unit/fee_test.rs", "tests/unit/a", false),
            ("tests/unit/fee_test.rs", "src/b", false),
            ("tests/u*/x", "tests/v", false),
            ("tests/u*/x", "tests/unit", true),
            ("src/*.rs", "src/a", false),
            ("src/*.rs", "src/a.rs", true),
            ("**/x", "", true),
            ("", "src", false),
            ("", "", true),
        ] {
            assert_eq!(may_match_below(pattern, dir), expected, "{pattern}: {dir}");
        }
    }

    #[test]
    fn write_patterns_must_cover_every_descendant() {
        for (pattern, dir, expected) in [
            ("src/**", "src/b", true),
            ("src/**", "src", true),
            ("**", "", true),
            ("src/**/*", "src/b", true),
            ("**/*", "src/b", true),
            ("**/src/**", "a/src/b", true),
            ("src/*.rs", "src/x.rs", false),
            ("src/b/*", "src/b", false),
            ("tests/**", "src", false),
            ("src/**/x", "src/b", false),
            ("", "", false),
            ("src/**", "", false),
        ] {
            assert_eq!(covers_below(pattern, dir), expected, "{pattern}: {dir}");
        }
    }
}
