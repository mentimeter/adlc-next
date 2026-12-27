//! The code of a test file without its comments and string literals.
//!
//! The existing-tests hint uses this to tell a use of a name from a word that only appears
//! in a fixture label or a comment. The lexer is small on purpose. It knows the comment and
//! string forms of the common test languages, and it never fails: unclosed text is masked to
//! the end of the file.

/// The file kinds that differ in their comment and string forms.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Rust,
    /// `#` starts a comment.
    Hash,
    /// `//` and `/* */` comments, and quotes, single quotes and backticks for strings.
    CLike,
}

fn lang(path: &str) -> Lang {
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("rs") => Lang::Rust,
        Some("py" | "rb" | "sh" | "bash" | "zsh" | "pl" | "ex" | "exs") => Lang::Hash,
        _ => Lang::CLike,
    }
}

/// `content` with each comment and the inside of each string literal replaced by spaces.
/// The quotes stay. Line breaks stay, so line `n` of the result is line `n` of `content`.
pub(super) fn mask(path: &str, content: &str) -> String {
    let lang = lang(path);
    let chars: Vec<char> = content.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0;
    // Push `chars[from..to]` as spaces, keeping line breaks.
    let blank = |out: &mut Vec<char>, from: usize, to: usize| {
        out.extend(
            chars[from..to]
                .iter()
                .map(|c| if *c == '\n' { '\n' } else { ' ' }),
        );
    };
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let comment_end = match (c, next) {
            ('/', Some('/')) if lang != Lang::Hash => Some(line_end(&chars, i)),
            ('/', Some('*')) if lang != Lang::Hash => {
                Some(block_end(&chars, i, lang == Lang::Rust))
            }
            ('#', _) if lang == Lang::Hash => Some(line_end(&chars, i)),
            _ => None,
        };
        if let Some(end) = comment_end {
            blank(&mut out, i, end);
            i = end;
            continue;
        }
        if lang == Lang::Rust
            && let Some((open, close, hashes)) = raw_string(&chars, i)
        {
            out.extend(&chars[i..open]);
            blank(&mut out, open, close);
            let end = (close + 1 + hashes).min(chars.len());
            out.extend(&chars[close..end]);
            i = end;
            continue;
        }
        let quote = match c {
            '"' => true,
            '\'' => lang != Lang::Rust || char_literal(&chars, i),
            '`' => lang != Lang::Rust,
            _ => false,
        };
        if quote {
            let triple = c != '`' && chars.get(i + 1) == Some(&c) && chars.get(i + 2) == Some(&c);
            let (open_len, close) = if triple {
                (3, string_end(&chars, i + 3, c, true))
            } else {
                (1, string_end(&chars, i + 1, c, false))
            };
            let inner_end = close.min(chars.len());
            out.extend(&chars[i..i + open_len]);
            blank(&mut out, i + open_len, inner_end);
            let end = (inner_end + open_len).min(chars.len());
            out.extend(&chars[inner_end..end]);
            i = end;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out.into_iter().collect()
}

/// The index of the line break that ends the line holding `from`, or the end of the text.
fn line_end(chars: &[char], from: usize) -> usize {
    chars[from..]
        .iter()
        .position(|c| *c == '\n')
        .map_or(chars.len(), |n| from + n)
}

/// The index after the `*/` that closes the block comment at `from`.
fn block_end(chars: &[char], from: usize, nested: bool) -> usize {
    let mut depth = 0usize;
    let mut i = from;
    while i < chars.len() {
        match (chars[i], chars.get(i + 1)) {
            ('/', Some('*')) if i == from || nested => {
                depth += 1;
                i += 2;
            }
            ('*', Some('/')) => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return i;
                }
            }
            _ => i += 1,
        }
    }
    chars.len()
}

/// The index of the quote that closes a string whose text starts at `from`, or the end of the
/// text. A backslash escapes the next character.
fn string_end(chars: &[char], from: usize, quote: char, triple: bool) -> usize {
    let mut i = from;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            c if c == quote
                && (!triple
                    || (chars.get(i + 1) == Some(&quote) && chars.get(i + 2) == Some(&quote))) =>
            {
                return i;
            }
            _ => i += 1,
        }
    }
    chars.len()
}

/// Whether the `'` at `at` in Rust code opens a character literal, not a lifetime or a label.
fn char_literal(chars: &[char], at: usize) -> bool {
    matches!(
        (chars.get(at + 1), chars.get(at + 2)),
        (Some('\\'), _) | (Some(_), Some('\''))
    )
}

/// For a Rust raw string at `at`, such as `r"x"`, `r#"x"#` or `br#"x"#`: the index of the
/// first character inside it, the index of the quote that closes it and the count of `#`.
fn raw_string(chars: &[char], at: usize) -> Option<(usize, usize, usize)> {
    let after_prefix = match (chars[at], chars.get(at + 1)) {
        ('r', _) => at + 1,
        ('b', Some('r')) => at + 2,
        _ => return None,
    };
    if at > 0 && (chars[at - 1].is_alphanumeric() || chars[at - 1] == '_') {
        return None;
    }
    let hashes = chars[after_prefix..]
        .iter()
        .take_while(|c| **c == '#')
        .count();
    let open = after_prefix + hashes;
    if chars.get(open) != Some(&'"') {
        return None;
    }
    let inner = open + 1;
    let mut i = inner;
    while i < chars.len() {
        if chars[i] == '"' && chars[i + 1..].iter().take_while(|c| **c == '#').count() >= hashes {
            return Some((inner, i, hashes));
        }
        i += 1;
    }
    Some((inner, chars.len(), hashes))
}

#[cfg(test)]
mod tests {
    use super::mask;

    #[test]
    fn rust_strings_and_comments_are_masked_and_code_stays() {
        let text = "let a = \"timing\"; // timing\nlet timing = 1; /* timing */\nlet b = r#\"a \"timing\" b\"#;\nlet c = 'x'; let d: &'a str = e;\n";
        let masked = mask("tests/a.rs", text);
        assert_eq!(masked.lines().count(), text.lines().count());
        assert_eq!(masked.matches("timing").count(), 1, "{masked}");
        assert!(masked.contains("let timing = 1;"), "{masked}");
        assert!(masked.contains("&'a str = e;"), "{masked}");
    }

    #[test]
    fn escapes_do_not_end_a_string_and_block_comments_nest_in_rust() {
        let masked = mask(
            "a.rs",
            "x(\"a \\\" timing\"); /* a /* timing */ timing */ y;",
        );
        assert!(!masked.contains("timing"), "{masked}");
        assert!(masked.contains("y;"), "{masked}");
    }

    #[test]
    fn other_languages_use_their_own_comment_and_string_forms() {
        let ts = mask(
            "a.test.ts",
            "it('timing', () => { run(`timing`); });\n// timing\nrun(timing);\n",
        );
        assert_eq!(ts.matches("timing").count(), 1, "{ts}");
        let py = mask(
            "a.py",
            "x = \"\"\"timing\ntiming\"\"\"  # timing\nrun(timing)\n",
        );
        assert_eq!(py.matches("timing").count(), 1, "{py}");
        assert!(py.contains("run(timing)"), "{py}");
    }

    #[test]
    fn unclosed_text_is_masked_to_the_end() {
        let masked = mask("a.rs", "ok(); \"timing\nmore timing");
        assert!(!masked.contains("timing"), "{masked}");
        assert!(masked.starts_with("ok();"), "{masked}");
    }
}
