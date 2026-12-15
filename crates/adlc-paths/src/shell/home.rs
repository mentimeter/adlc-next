//! Home folder expansion for the protected-file scan.
//!
//! The scan reads only literal words. A shell expands a leading `~` and `$HOME` before it
//! opens a file, so [`expand_home`] writes the home folder in their place first. Each other
//! expansion stays unresolved, and [`mark_expansions`] puts [`UNRESOLVED`] in its place, so
//! the scan can tell whether a write target depends on it.

/// The literal text that stands for an expansion the scan does not resolve.
pub(crate) const UNRESOLVED: &str = "adlc-unresolved-expansion";

#[derive(Clone, Copy)]
enum Mode<'a> {
    Home(&'a str),
    Mark,
}

/// The line with each leading `~`, `~/`, `$HOME`, `${HOME}` and `"$HOME"` replaced by `home`.
/// `None` when nothing changes, or when the line names `HOME` in any other way: it may set
/// the variable before the expansion, so the scan keeps those words unresolved.
pub(crate) fn expand_home(command: &str, home: &str) -> Option<String> {
    if home.is_empty() {
        return None;
    }
    let (text, expanded, names) = rewrite(command, Mode::Home(home))?;
    (expanded > 0 && command.matches("HOME").count() == names).then_some(text)
}

/// The line with each expansion the shell would make in a word replaced by [`UNRESOLVED`]:
/// parameters, a leading tilde and a tilde after `=` or `:` in an assignment-like word.
/// `None` when the line has none, or when its quotes are not closed.
pub(crate) fn mark_expansions(command: &str) -> Option<String> {
    let (text, marked, _) = rewrite(command, Mode::Mark)?;
    (marked > 0).then_some(text)
}

/// Bash ends a word at these characters when they are not quoted.
fn ends_word(c: char) -> bool {
    c.is_whitespace() || matches!(c, ';' | '|' | '&' | '<' | '>' | '(' | ')')
}

fn home_word(home: &str, double_quoted: bool) -> String {
    if double_quoted {
        let mut text = String::new();
        for c in home.chars() {
            if matches!(c, '"' | '\\' | '$' | '`') {
                text.push('\\');
            }
            text.push(c);
        }
        text
    } else if home
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | ':'))
    {
        home.to_string()
    } else {
        format!("'{}'", home.replace('\'', "'\\''"))
    }
}

/// Reads one parameter expansion after its `$`. Returns the number of characters it spans
/// and whether it names `HOME` with no operator, or `None` when it is not an expansion.
fn parameter(rest: &[char]) -> Option<(usize, bool)> {
    match rest.first()? {
        '{' => {
            let end = rest.iter().position(|&c| c == '}')?;
            let name: String = rest[1..end].iter().collect();
            Some((end + 1, name == "HOME"))
        }
        c if c.is_ascii_alphabetic() || *c == '_' => {
            let end = rest
                .iter()
                .position(|c| !(c.is_ascii_alphanumeric() || *c == '_'))
                .unwrap_or(rest.len());
            let name: String = rest[..end].iter().collect();
            Some((end, name == "HOME"))
        }
        c if c.is_ascii_digit() || matches!(c, '@' | '*' | '#' | '?' | '$' | '!' | '-') => {
            Some((1, false))
        }
        _ => None,
    }
}

/// Returns the new text, the number of expansions replaced and how many of them name `HOME`.
fn rewrite(command: &str, mode: Mode) -> Option<(String, usize, usize)> {
    let chars: Vec<char> = command.chars().collect();
    let mut out = String::with_capacity(command.len());
    let mut count = 0;
    let mut names = 0;
    let mut at = 0;
    // The characters of the current word so far, and whether they are all unquoted.
    let mut word = String::new();
    let mut in_word = false;
    let mut unquoted = true;
    let mut double = false;
    while at < chars.len() {
        let c = chars[at];
        if double {
            match c {
                '"' => double = false,
                '\\' if at + 1 < chars.len() => {
                    out.push(c);
                    out.push(chars[at + 1]);
                    at += 2;
                    continue;
                }
                '$' => {
                    if let Some((len, home)) = parameter(&chars[at + 1..]) {
                        match mode {
                            Mode::Home(value) if home => {
                                out.push_str(&home_word(value, true));
                                count += 1;
                                names += 1;
                            }
                            Mode::Home(_) => out.extend(&chars[at..=at + len]),
                            Mode::Mark => {
                                out.push_str(UNRESOLVED);
                                count += 1;
                            }
                        }
                        at += len + 1;
                        continue;
                    }
                }
                _ => {}
            }
            out.push(c);
            at += 1;
            continue;
        }
        if ends_word(c) {
            in_word = false;
            out.push(c);
            at += 1;
            continue;
        }
        if !in_word {
            in_word = true;
            unquoted = true;
            word.clear();
            if c == '#' {
                while at < chars.len() && chars[at] != '\n' {
                    out.push(chars[at]);
                    at += 1;
                }
                in_word = false;
                continue;
            }
        }
        // A tilde starts a tilde prefix at the start of a word, and after `=` or `:` in a
        // word that looks like an assignment.
        let assignment = unquoted && {
            let name = word.split('=').next().unwrap_or_default();
            word.contains('=')
                && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        let tilde_point =
            word.is_empty() || (assignment && (word.ends_with('=') || word.ends_with(':')));
        match c {
            '~' if tilde_point => {
                let end = chars[at + 1..]
                    .iter()
                    .position(|&c| c == '/' || ends_word(c) || (assignment && c == ':'))
                    .map_or(chars.len(), |end| at + 1 + end);
                match mode {
                    Mode::Home(value) if end == at + 1 => {
                        out.push_str(&home_word(value, false));
                        count += 1;
                    }
                    Mode::Home(_) => out.push('~'),
                    Mode::Mark => {
                        out.push_str(UNRESOLVED);
                        count += 1;
                    }
                }
                word.push('~');
                at += 1;
            }
            '\\' => {
                unquoted = false;
                word.push(c);
                out.push(c);
                if let Some(&next) = chars.get(at + 1) {
                    out.push(next);
                }
                at += 2;
            }
            '\'' => {
                unquoted = false;
                word.push(c);
                let end = chars[at + 1..].iter().position(|&c| c == '\'')? + at + 1;
                out.extend(&chars[at..=end]);
                at = end + 1;
            }
            '"' => {
                unquoted = false;
                word.push(c);
                double = true;
                out.push(c);
                at += 1;
            }
            '$' if chars.get(at + 1) == Some(&'\'') => {
                // An ANSI-C string: a backslash escapes the next character.
                unquoted = false;
                word.push('$');
                out.push_str("$'");
                at += 2;
                loop {
                    match chars.get(at)? {
                        '\'' => break,
                        '\\' => {
                            out.push('\\');
                            out.push(*chars.get(at + 1)?);
                            at += 2;
                        }
                        &inside => {
                            out.push(inside);
                            at += 1;
                        }
                    }
                }
                out.push('\'');
                at += 1;
            }
            '$' => match parameter(&chars[at + 1..]) {
                Some((len, home)) => {
                    let value = match mode {
                        Mode::Home(value) => Some(value),
                        Mode::Mark => None,
                    };
                    let safe = value.is_some_and(|value| {
                        !value.chars().any(|c| {
                            c.is_whitespace() || matches!(c, '*' | '?' | '[' | ']' | '{' | '}')
                        })
                    });
                    match value {
                        Some(value) if home && safe => {
                            out.push_str(&home_word(value, false));
                            count += 1;
                            names += 1;
                        }
                        Some(_) => out.extend(&chars[at..=at + len]),
                        None => {
                            out.push_str(UNRESOLVED);
                            count += 1;
                        }
                    }
                    unquoted = false;
                    word.push('$');
                    at += len + 1;
                }
                None => {
                    out.push(c);
                    word.push(c);
                    at += 1;
                }
            },
            _ => {
                out.push(c);
                word.push(c);
                at += 1;
            }
        }
    }
    (!double).then_some((out, count, names))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_forms_expand() {
        for (line, want) in [
            ("echo x > ~", "echo x > /h/u"),
            ("echo x > ~/a", "echo x > /h/u/a"),
            ("echo x >~/a", "echo x >/h/u/a"),
            ("cp a $HOME/b", "cp a /h/u/b"),
            ("cp a ${HOME}/b", "cp a /h/u/b"),
            ("cp a \"$HOME/b\"", "cp a \"/h/u/b\""),
            ("cp a \"${HOME}\"/b", "cp a \"/h/u\"/b"),
            ("dd of=~/a", "dd of=/h/u/a"),
            ("rm -rf ~ ~/a;ls ~", "rm -rf /h/u /h/u/a;ls /h/u"),
        ] {
            assert_eq!(expand_home(line, "/h/u").as_deref(), Some(want), "{line}");
        }
    }

    #[test]
    fn other_forms_stay() {
        for line in [
            "echo x > a~/b",
            "echo x > '~/a'",
            "echo x > \"~/a\"",
            "echo x > \\~/a",
            "echo x > ~user/a",
            "echo '$HOME' > a",
            "echo x > $HOMEDIR/a",
            "HOME=/tmp; echo x > ~/a",
            "export HOME; echo x > $HOME/a",
            "echo x > ${HOME:-/tmp}/a",
            "echo x > a # ~/b",
            "echo x > \"$HOME",
            "echo x > $'~/a'",
        ] {
            assert_eq!(expand_home(line, "/h/u"), None, "{line}");
        }
    }

    #[test]
    fn a_home_with_spaces_is_quoted_or_left() {
        assert_eq!(
            expand_home("cp a ~/b \"$HOME/c\"", "/h/a b").as_deref(),
            Some("cp a '/h/a b'/b \"/h/a b/c\"")
        );
        assert_eq!(expand_home("cp a $HOME/b", "/h/a b"), None);
    }

    #[test]
    fn expansions_are_marked() {
        let mark = |line: &str| mark_expansions(line).map(|text| text.replace(UNRESOLVED, "@"));
        for (line, want) in [
            ("cp a $DEST", "cp a @"),
            ("cp a \"${DEST:-x}/b\"", "cp a \"@/b\""),
            ("cp a ~user/b", "cp a @user/b"),
            ("dd if=a of=~/b", "dd if=a of=@/b"),
            ("echo $1 > x", "echo @ > x"),
        ] {
            assert_eq!(mark(line).as_deref(), Some(want), "{line}");
        }
        for line in ["cp a b", "echo '$X' > a", "echo $'$X' > a", "echo a~ > b"] {
            assert_eq!(mark(line), None, "{line}");
        }
    }
}
