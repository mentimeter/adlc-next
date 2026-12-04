//! Whether the frozen bytes of a test file skip each of its tests (contract §11.1, "A frozen
//! file that leaves its own tests out"). It belongs to the `jest-json` result format: the
//! runners that write it, vitest and jest, run JavaScript test files, so the reading knows
//! their test functions.
//!
//! The reading is lexical and errs toward "no". The file skips each of its tests when each
//! call of a test or suite function skips, or sits inside the arguments of a call that
//! skips. A call skips when its name is `xdescribe`, `xit` or `xtest`, or when its member
//! names before the first bracket hold `skip` or `todo`, such as `describe.skip(...)`.
//!
//! Strings and comments do not count. The reading stops with a reason when it cannot tell
//! where the code is: a `/` outside a comment (a regular expression or a division), a
//! template literal with `${`, a string or a comment that does not end, or brackets that
//! do not match.

/// The test and suite functions of vitest and jest.
const FUNCTIONS: [&str; 9] = [
    "describe",
    "it",
    "test",
    "suite",
    "xdescribe",
    "xit",
    "xtest",
    "fdescribe",
    "fit",
];

/// The functions whose call skips.
const SKIPPING_FUNCTIONS: [&str; 3] = ["xdescribe", "xit", "xtest"];

/// The member names that make a call skip.
const SKIPPING_MEMBERS: [&str; 2] = ["skip", "todo"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind<'a> {
    Name(&'a str),
    Str,
    Open(u8),
    Close(u8),
    Dot,
    Other,
}

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    kind: Kind<'a>,
    line: usize,
}

/// `Ok` when the text of a test file skips each of its tests, or else the reason why the
/// core cannot read it so.
pub fn skips_each_test(text: &str) -> Result<(), String> {
    let tokens = tokens(text)?;
    // For each open bracket: its closing byte, its line, and whether a call that skips
    // holds it.
    let mut open: Vec<(u8, usize, bool)> = Vec::new();
    // The bracket depth of the call that skips, while its member names and arguments go on.
    let mut chain: Option<usize> = None;
    let mut calls = 0usize;
    let mut at = 0;
    while at < tokens.len() {
        let Token { kind, line } = tokens[at];
        let depth = open.len();
        let after_dot = at > 0 && tokens[at - 1].kind == Kind::Dot;
        if chain == Some(depth) {
            let goes_on = match kind {
                Kind::Dot | Kind::Open(_) | Kind::Str => true,
                Kind::Name(_) => after_dot,
                _ => false,
            };
            if !goes_on {
                chain = None;
            }
        }
        match kind {
            Kind::Open(byte) => {
                let close = match byte {
                    b'(' => b')',
                    b'[' => b']',
                    _ => b'}',
                };
                let held = open.last().is_some_and(|(_, _, held)| *held);
                open.push((close, line, held || chain == Some(depth)));
            }
            Kind::Close(byte) => match open.pop() {
                Some((close, _, _)) if close == byte => {}
                _ => return Err(format!("the brackets at line {line} do not match")),
            },
            // An import declaration names functions. It does not call them.
            Kind::Name("import")
                if !after_dot
                    && !matches!(
                        tokens.get(at + 1).map(|token| token.kind),
                        Some(Kind::Open(b'(') | Kind::Dot)
                    ) =>
            {
                while at < tokens.len() && tokens[at].kind != Kind::Str {
                    at += 1;
                }
            }
            Kind::Name(name) if !after_dot && FUNCTIONS.contains(&name) => {
                calls += 1;
                let held = open.last().is_some_and(|(_, _, held)| *held);
                if held {
                    // A call that skips holds this one.
                } else if skips(&tokens[at..]) {
                    chain = Some(depth);
                } else {
                    return Err(format!(
                        "line {line} uses `{name}` without `.skip`, `.todo` or an `x` name, outside a call that skips"
                    ));
                }
            }
            _ => {}
        }
        at += 1;
    }
    if let Some((_, line, _)) = open.last() {
        return Err(format!("the bracket at line {line} does not close"));
    }
    if calls == 0 {
        return Err("it calls no test function of vitest or jest".into());
    }
    Ok(())
}

/// Whether the call that starts at the first token skips: by its name, or by one of its
/// member names before the first bracket.
fn skips(tokens: &[Token<'_>]) -> bool {
    let Some(Kind::Name(name)) = tokens.first().map(|token| token.kind) else {
        return false;
    };
    if SKIPPING_FUNCTIONS.contains(&name) {
        return true;
    }
    tokens[1..]
        .chunks(2)
        .map_while(|pair| match pair {
            [
                Token {
                    kind: Kind::Dot, ..
                },
                Token {
                    kind: Kind::Name(member),
                    ..
                },
            ] => Some(*member),
            _ => None,
        })
        .any(|member| SKIPPING_MEMBERS.contains(&member))
}

fn name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || byte >= 0x80
}

/// The tokens of the code, without whitespace, comments and the text of strings.
fn tokens(text: &str) -> Result<Vec<Token<'_>>, String> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut line = 1;
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let start = line;
        let kind = match byte {
            b'\n' => {
                line += 1;
                at += 1;
                continue;
            }
            _ if byte.is_ascii_whitespace() => {
                at += 1;
                continue;
            }
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                while bytes.get(at).is_some_and(|byte| *byte != b'\n') {
                    at += 1;
                }
                continue;
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at += 2;
                loop {
                    match bytes.get(at) {
                        None => {
                            return Err(format!("the comment at line {start} does not end"));
                        }
                        Some(b'*') if bytes.get(at + 1) == Some(&b'/') => break,
                        Some(b'\n') => line += 1,
                        Some(_) => {}
                    }
                    at += 1;
                }
                at += 2;
                continue;
            }
            b'/' => {
                return Err(format!(
                    "line {line} holds a `/` outside a comment, and the core cannot tell a regular expression from a division"
                ));
            }
            b'\'' | b'"' | b'`' => {
                at += 1;
                loop {
                    match bytes.get(at) {
                        None => return Err(format!("the string at line {start} does not end")),
                        Some(b'\\') => {
                            if bytes.get(at + 1) == Some(&b'\n') {
                                line += 1;
                            }
                            at += 1;
                        }
                        Some(b'\n') if byte != b'`' => {
                            return Err(format!("the string at line {start} does not end"));
                        }
                        Some(b'\n') => line += 1,
                        Some(b'$') if byte == b'`' && bytes.get(at + 1) == Some(&b'{') => {
                            return Err(format!(
                                "line {line} holds a template literal with `${{`, which the core does not read"
                            ));
                        }
                        Some(&close) if close == byte => break,
                        Some(_) => {}
                    }
                    at += 1;
                }
                at += 1;
                tokens.push(Token {
                    kind: Kind::Str,
                    line: start,
                });
                continue;
            }
            b'(' | b'[' | b'{' => Kind::Open(byte),
            b')' | b']' | b'}' => Kind::Close(byte),
            // A spread is no member access, so the name after it counts.
            b'.' if bytes[at..].starts_with(b"...") => {
                at += 3;
                tokens.push(Token {
                    kind: Kind::Other,
                    line: start,
                });
                continue;
            }
            b'.' if !bytes.get(at + 1).is_some_and(u8::is_ascii_digit) => Kind::Dot,
            _ if name_byte(byte) => {
                let end = bytes[at..]
                    .iter()
                    .position(|byte| !name_byte(*byte))
                    .map_or(bytes.len(), |length| at + length);
                let word = &text[at..end];
                at = end;
                // A number is no name.
                let kind = if byte.is_ascii_digit() {
                    Kind::Other
                } else {
                    Kind::Name(word)
                };
                tokens.push(Token { kind, line: start });
                continue;
            }
            _ => Kind::Other,
        };
        at += 1;
        tokens.push(Token { kind, line: start });
    }
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::skips_each_test;

    #[test]
    fn a_file_skips_each_test_when_each_call_skips_or_sits_inside_one() {
        for text in [
            "describe.skip('sum', () => { it('adds', () => {}); });\n",
            "xdescribe('sum', () => { test('adds', () => {}); });\n",
            "it.skip('adds', () => {});\nxtest('keeps', () => {});\ntest.todo('plans');\n",
            "suite.skip('sum', () => { it('adds', () => {}); });\n",
            "describe.concurrent.skip('sum', () => { it('adds', () => {}); });\n",
            "describe.skip.each([[1, 2]])('row %i', (a, b) => { it('adds', () => {}); });\n",
            "describe.skip.each`\n  a | b\n`('row', () => { it('adds', () => {}); });\n",
            // Imports, strings, comments and member names are no calls.
            "import { describe, it, expect } from 'vitest';\nimport type { Sum } from \"./sum\";\n/* it('x') */\n// test('y')\ndescribe.skip('it', () => {\n  it('adds', () => { expect(sum.test).toBe('test(') });\n});\n",
            // A call that skips holds focus markers and dynamic imports too.
            "describe.skip('sum', async () => {\n  await import('./sum');\n  it.only('adds', () => {});\n  fit('keeps', () => {});\n});\n",
            "it.skip('a \\' quote', () => {});\nit.skip(\"a \\\" quote\", () => {});\n",
            "describe.skip('sum', () => {\n  it('adds', () => { expect(1.5 * 2).toBe(3); });\n});\n",
        ] {
            assert_eq!(skips_each_test(text), Ok(()), "{text}");
        }
    }

    #[test]
    fn a_file_does_not_skip_each_test_when_a_call_or_the_text_is_unclear() {
        for (text, reason) in [
            ("test('adds', () => {});\n", "line 1 uses `test`"),
            (
                "it.skip('a', () => {});\nit('b', () => {});\n",
                "line 2 uses `it`",
            ),
            // A conditional skip or a focus marker does not skip for sure.
            ("it.skipIf(ci)('adds', () => {});\n", "line 1 uses `it`"),
            ("it.only('adds', () => {});\n", "line 1 uses `it`"),
            ("fdescribe('sum', () => {});\n", "line 1 uses `fdescribe`"),
            ("test.each([1])('adds', () => {});\n", "line 1 uses `test`"),
            (
                "describe['skip']('sum', () => {});\n",
                "line 1 uses `describe`",
            ),
            // An alias, a spread or a key can call a test function later.
            (
                "const t = test;\nt('adds', () => {});\n",
                "line 1 uses `test`",
            ),
            ("run(...it);\n", "line 1 uses `it`"),
            (
                "const { skip } = describe;\nskip('sum', () => {});\n",
                "line 1 uses `describe`",
            ),
            (
                "describe.skip('a', () => {});\ndescribe('b', () => {});\n",
                "line 2 uses `describe`",
            ),
            (
                "it.skip('a', () => { x = 1 / 2; });\n",
                "line 1 holds a `/`",
            ),
            ("it.skip('a', () => /\\)/);\n", "line 1 holds a `/`"),
            (
                "it.skip(`a ${b}`, () => {});\n",
                "template literal with `${`",
            ),
            (
                "it.skip('a, () => {});\n",
                "the string at line 1 does not end",
            ),
            (
                "it.skip('a', () => {});\n/* it(\n",
                "the comment at line 2 does not end",
            ),
            (
                "it.skip('a', () => {);\n",
                "the brackets at line 1 do not match",
            ),
            (
                "it.skip('a', () => {\n",
                "the bracket at line 1 does not close",
            ),
            ("export const sum = 1;\n", "calls no test function"),
            ("", "calls no test function"),
        ] {
            let found = skips_each_test(text).expect_err(text);
            assert!(found.contains(reason), "{text}: {found}");
        }
    }
}
