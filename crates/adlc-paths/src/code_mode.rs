//! OpenCode Code Mode code: JavaScript that the `execute` tool runs (contract section 8,
//! "Broad steps: tools the guard cannot read").
//!
//! Code Mode code has no file system. A path reaches a tool only as a string. So the broad
//! scan reads the text of the string literals, not names, keys or regular expressions,
//! which the shell reading takes for paths: `{y: 1}` holds the drive path `y:`, and
//! `/a|b/` the absolute path `/a`.

/// The text of each string literal in `code`: the contents of `'…'` and `"…"`, and each
/// static part of a template literal. Escapes stay as written. Comments and regular
/// expressions are skipped. `None` when the code does not lex, such as an unterminated
/// string; the caller then scans the whole text.
pub fn string_literals(code: &str) -> Option<Vec<String>> {
    let bytes = code.as_bytes();
    let mut strings = Vec::new();
    // Open template literals: the brace depth inside each `${…}` expression.
    let mut templates: Vec<usize> = Vec::new();
    // Whether a `/` here starts a regular expression rather than a division.
    let mut regex_allowed = true;
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        match byte {
            b'\'' | b'"' => {
                let end = quoted_end(bytes, at + 1, byte)?;
                strings.push(code[at + 1..end].to_string());
                at = end + 1;
                regex_allowed = false;
            }
            b'`' => {
                at = template_part(code, at + 1, &mut strings, &mut templates)?;
                regex_allowed = false;
            }
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at = code[at..].find('\n').map_or(bytes.len(), |end| at + end);
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at += 2 + code[at + 2..].find("*/")? + 2;
            }
            b'/' if regex_allowed => {
                at = regex_end(bytes, at + 1)?;
                regex_allowed = false;
            }
            b'{' => {
                if let Some(depth) = templates.last_mut() {
                    *depth += 1;
                }
                at += 1;
                regex_allowed = true;
            }
            b'}' => match templates.last_mut() {
                // The end of a `${…}` expression: the template text goes on.
                Some(0) => {
                    templates.pop();
                    at = template_part(code, at + 1, &mut strings, &mut templates)?;
                    regex_allowed = false;
                }
                Some(depth) => {
                    *depth -= 1;
                    at += 1;
                    regex_allowed = true;
                }
                None => {
                    at += 1;
                    regex_allowed = true;
                }
            },
            b if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' => {
                let start = at;
                while bytes
                    .get(at)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'$')
                {
                    at += 1;
                }
                // After a name or a number, `/` divides, except after a keyword that
                // takes an expression.
                regex_allowed = matches!(
                    &code[start..at],
                    "return"
                        | "typeof"
                        | "case"
                        | "do"
                        | "else"
                        | "in"
                        | "of"
                        | "new"
                        | "delete"
                        | "void"
                        | "throw"
                        | "await"
                        | "yield"
                );
            }
            b')' | b']' => {
                at += 1;
                regex_allowed = false;
            }
            b if b.is_ascii_whitespace() => at += 1,
            b if b < 0x80 => {
                at += 1;
                regex_allowed = true;
            }
            // Other characters, such as letters outside ASCII, are names.
            _ => {
                at += code[at..].chars().next()?.len_utf8();
                regex_allowed = false;
            }
        }
    }
    templates.is_empty().then_some(strings)
}

/// The index of the closing `quote` of a string that starts at `at`.
fn quoted_end(bytes: &[u8], mut at: usize, quote: u8) -> Option<usize> {
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'\n' => return None,
            b if b == quote => return Some(at),
            _ => at += 1,
        }
    }
    None
}

/// Reads template text from `at` up to the closing `` ` `` or the next `${`. It pushes the
/// text, opens an expression on `${`, and returns the index after what it read.
fn template_part(
    code: &str,
    mut at: usize,
    strings: &mut Vec<String>,
    templates: &mut Vec<usize>,
) -> Option<usize> {
    let bytes = code.as_bytes();
    let start = at;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'`' => {
                strings.push(code[start..at].to_string());
                return Some(at + 1);
            }
            b'$' if bytes.get(at + 1) == Some(&b'{') => {
                strings.push(code[start..at].to_string());
                templates.push(0);
                return Some(at + 2);
            }
            _ => at += 1,
        }
    }
    None
}

/// The index after a regular expression whose body starts at `at`, with its flags.
fn regex_end(bytes: &[u8], mut at: usize) -> Option<usize> {
    let mut class = false;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'\n' => return None,
            b'[' => {
                class = true;
                at += 1;
            }
            b']' => {
                class = false;
                at += 1;
            }
            b'/' if !class => {
                at += 1;
                while bytes.get(at).is_some_and(u8::is_ascii_alphabetic) {
                    at += 1;
                }
                return Some(at);
            }
            _ => at += 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::string_literals;

    #[test]
    fn reads_the_text_of_string_literals_only() {
        for (code, want) in [
            ("return {y: 1}", vec![]),
            ("const re = /a|b/; return re.test(s)", vec![]),
            ("return a / b / c", vec![]),
            (
                r#"return x.split("/").map(p=>[p.id, '.git'])"#,
                vec!["/", ".git"],
            ),
            (
                r#"// "a"
return 'b' /* "c" */"#,
                vec!["b"],
            ),
            ("return `a ${b} c`", vec!["a ", " c"]),
            ("return `a ${{k: `x${y}`}.k} c`", vec!["a ", "x", "", " c"]),
            ("return `${root}/.git`", vec!["", "/.git"]),
            (r#"return "a\"b""#, vec![r#"a\"b"#]),
            ("return é / 2", vec![]),
        ] {
            assert_eq!(
                string_literals(code),
                Some(want.iter().map(|s| s.to_string()).collect()),
                "{code}"
            );
        }
    }

    #[test]
    fn code_that_does_not_lex_has_no_reading() {
        for code in [
            "return 'a",
            "return `a ${b",
            "return /a",
            "/* a",
            "return \"a\nb\"",
            // After `)` the lexer reads `/` as a division, so a regular expression there
            // makes the code fail to lex, and the scan reads the whole text.
            r#"if (x) /"/.test(s); return "/.git""#,
        ] {
            assert_eq!(string_literals(code), None, "{code}");
        }
    }
}
