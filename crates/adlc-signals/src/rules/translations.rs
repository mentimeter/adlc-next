//! Translation files whose change keeps every placeholder (contract §5, "Paths that change no
//! behavior").
use crate::{FileChange, RepoRules, Status};
use serde_json::{Map, Value};

/// The deepest nesting of braces that the placeholder reader follows. A deeper string is not
/// read, so its file follows the normal rules.
const MAX_DEPTH: usize = 32;

/// Whether `name` is a locale tag: a two-letter lowercase language, then up to three parts of
/// 2 to 8 letters or digits after `-` or `_`, as in `en`, `pt-BR`, `sv_SE` or `zh-Hant-TW`.
fn locale_tag(name: &str) -> bool {
    let mut parts = name.split(['-', '_']);
    let language = parts.next().unwrap_or_default();
    let rest: Vec<&str> = parts.collect();
    language.len() == 2
        && language.bytes().all(|b| b.is_ascii_lowercase())
        && rest.len() <= 3
        && rest.iter().all(|part| {
            (2..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

/// Whether a folder name marks a locale folder.
fn locale_folder(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["i18n", "l10n", "locale", "translation"]
        .iter()
        .any(|word| name.contains(word))
        || ["lang", "langs", "languages", "messages"].contains(&name.as_str())
}

/// Whether `path` is a JSON file in a common locale layout: its name, or a folder name, is a
/// locale tag, below a locale folder. Examples: `locales/en.json`, `i18n/messages/pt-BR.json`
/// and `locales/en/common.json`.
fn locale_layout(path: &str) -> bool {
    let Some((folders, name)) = path.rsplit_once('/') else {
        return false;
    };
    let Some(stem) = name
        .len()
        .checked_sub(5)
        .filter(|at| name.is_char_boundary(*at) && name[*at..].eq_ignore_ascii_case(".json"))
        .map(|at| &name[..at])
    else {
        return false;
    };
    let folders: Vec<&str> = folders.split('/').collect();
    let Some(first) = folders.iter().position(|folder| locale_folder(folder)) else {
        return false;
    };
    folders[first + 1..]
        .iter()
        .copied()
        .chain(std::iter::once(stem))
        .any(locale_tag)
}

/// Whether `path` is a translation file by its path: a common locale layout, or a path that the
/// repository lists under `signals.behavior-change.translations`.
fn translation_path(path: &str, repo: &RepoRules) -> bool {
    locale_layout(path) || repo.is_listed_translation(path)
}

/// Reads the placeholders of a message: the text outside braces, up to a `}` when `nested`.
/// Plain text drops out. Arguments, `#`, printf forms, `$t(...)`, `@:key` and `:name` keep
/// their count but not their order, since a translation may move them. Tags keep their order.
fn message(text: &[char], at: &mut usize, nested: bool, depth: usize) -> Option<String> {
    let mut tags: Vec<String> = vec![];
    let mut tokens: Vec<String> = vec![];
    while let Some(&c) = text.get(*at) {
        match c {
            '}' if nested => break,
            '{' => {
                *at += 1;
                tokens.push(argument(text, at, depth + 1)?);
                continue;
            }
            '<' => {
                let next = text.get(*at + 1).copied().unwrap_or(' ');
                if (next == '/' || next.is_ascii_alphabetic())
                    && let Some(end) = text[*at..].iter().position(|c| *c == '>')
                {
                    tags.push(text[*at..=*at + end].iter().collect());
                    *at += end + 1;
                    continue;
                }
            }
            '%' => {
                if let Some(len) = printf(&text[*at..]) {
                    tokens.push(text[*at..*at + len].iter().collect());
                    *at += len;
                    continue;
                }
            }
            '$' if text[*at..].starts_with(&['$', 't', '(']) => {
                let end = text[*at..].iter().position(|c| *c == ')')?;
                tokens.push(text[*at..=*at + end].iter().collect());
                *at += end + 1;
                continue;
            }
            '@' | ':' => {
                if let Some(len) = link(&text[*at..], text[..*at].last()) {
                    tokens.push(text[*at..*at + len].iter().collect());
                    *at += len;
                    continue;
                }
            }
            '#' | '}' => tokens.push(c.to_string()),
            _ => {}
        }
        *at += 1;
    }
    tokens.sort();
    Some(format!("{tags:?}{tokens:?}"))
}

/// Reads one argument after its `{`, through its `}`. Its own text, such as a name, a type or a
/// plural selector, stays whole. After a `,`, a `{` opens a branch: a message whose text may
/// change. Before one, a `{` opens a nested argument, as in `{{name}}`.
fn argument(text: &[char], at: &mut usize, depth: usize) -> Option<String> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut out = String::from("{");
    while let Some(&c) = text.get(*at) {
        *at += 1;
        match c {
            '}' => {
                out.push('}');
                return Some(out);
            }
            '{' if out.contains(',') => {
                out.push('{');
                out.push_str(&message(text, at, true, depth + 1)?);
                if text.get(*at) == Some(&'}') {
                    *at += 1;
                    out.push('}');
                }
            }
            '{' => out.push_str(&argument(text, at, depth + 1)?),
            _ => out.push(c),
        }
    }
    Some(out)
}

/// The length of a printf placeholder at the start of `text`, such as `%s`, `%1$d`, `%(name)s`
/// or `%.2f`.
fn printf(text: &[char]) -> Option<usize> {
    let mut at = 1;
    let digits = |at: &mut usize| {
        while text.get(*at).is_some_and(char::is_ascii_digit) {
            *at += 1;
        }
    };
    if text.get(at) == Some(&'(') {
        let end = text[at..].iter().position(|c| *c == ')')?;
        if !text[at + 1..at + end]
            .iter()
            .all(|c| c.is_alphanumeric() || *c == '_')
        {
            return None;
        }
        at += end + 1;
    } else {
        let start = at;
        digits(&mut at);
        if at > start && text.get(at) == Some(&'$') {
            at += 1;
        } else {
            at = start;
        }
    }
    while text.get(at).is_some_and(|c| "-+#0".contains(*c)) {
        at += 1;
    }
    digits(&mut at);
    if text.get(at) == Some(&'.') {
        at += 1;
        digits(&mut at);
    }
    for length in ["hh", "ll", "h", "l", "L", "q", "j", "z", "t"] {
        if text[at.min(text.len())..].starts_with(&length.chars().collect::<Vec<_>>()) {
            at += length.len();
            break;
        }
    }
    text.get(at)
        .is_some_and(|c| "diouxXeEfFgGcrsaAp@".contains(*c))
        .then_some(at + 1)
}

/// The length of a linked key or a named placeholder at the start of `text`: `@:key` or
/// `@.lower:key`, or `:name` at the start of a word.
fn link(text: &[char], before: Option<&char>) -> Option<usize> {
    let key = |c: &char| c.is_alphanumeric() || "_.-".contains(*c);
    let mut at = 1;
    if text[0] == '@' {
        if text.get(1) == Some(&'.') {
            at = 2 + text[2..]
                .iter()
                .take_while(|c| c.is_ascii_alphabetic())
                .count();
        }
        if text.get(at) != Some(&':') {
            return None;
        }
        at += 1;
    } else if before.is_some_and(|c| c.is_alphanumeric())
        || !text.get(1).is_some_and(char::is_ascii_alphabetic)
    {
        return None;
    }
    let len = text[at..].iter().take_while(|c| key(c)).count();
    (len > 0).then_some(at + len)
}

/// The placeholders of one string, or `None` when it nests too deep to read.
fn placeholders(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut at = 0;
    message(&chars, &mut at, false, 0)
}

/// Whether `value` is a tree of objects whose leaves are all strings.
fn strings_only(value: &Map<String, Value>) -> bool {
    value.values().all(|value| match value {
        Value::String(_) => true,
        Value::Object(object) => strings_only(object),
        _ => false,
    })
}

/// Whether every key on both sides keeps its kind, and each string keeps its placeholders.
/// Added and removed keys count.
fn same_placeholders(old: &Map<String, Value>, new: &Map<String, Value>) -> bool {
    old.iter().all(|(key, old)| match (old, new.get(key)) {
        (_, None) => true,
        (Value::String(old), Some(Value::String(new))) => {
            old == new
                || placeholders(old).is_some_and(|old| placeholders(new).as_ref() == Some(&old))
        }
        (Value::Object(old), Some(Value::Object(new))) => same_placeholders(old, new),
        _ => false,
    })
}

fn object(text: Option<&str>) -> Option<Map<String, Value>> {
    match serde_json::from_str(text?).ok()? {
        Value::Object(object) if strings_only(&object) => Some(object),
        _ => None,
    }
}

/// Whether the change only edits translation strings: an added or modified translation file
/// whose sides are JSON objects of strings, where each kept key keeps its kind and each kept
/// string keeps its placeholders (contract §5, "Paths that change no behavior").
pub(crate) fn translation_only(file: &FileChange, repo: &RepoRules) -> bool {
    if file.binary
        || file.mode_changed
        || file.symlink_changed
        || file.old_link
        || file.new_link
        || !translation_path(&file.path, repo)
    {
        return false;
    }
    let Some(new) = object(file.new.as_deref()) else {
        return false;
    };
    match file.status {
        Status::Added => true,
        Status::Modified => {
            object(file.old.as_deref()).is_some_and(|old| same_placeholders(&old, &new))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_and_layouts() {
        let same = |a: &str, b: &str| placeholders(a) == placeholders(b);
        let rows = [
            ("plain text", "Hello", "Hej", true),
            ("ICU argument kept", "Hi {name}", "{name}, hej", true),
            ("ICU argument renamed", "Hi {name}", "Hi {user}", false),
            ("two arguments moved", "{a} of {b}", "{b} av {a}", true),
            ("argument dropped", "{a} of {b}", "{a}", false),
            (
                "plural branch text",
                "{n, plural, one {# item} other {# items}}",
                "{n, plural, one {# sak} other {# saker}}",
                true,
            ),
            (
                "plural selector added",
                "{n, plural, one {# item} other {# items}}",
                "{n, plural, =0 {none} one {# item} other {# items}}",
                false,
            ),
            (
                "plural count dropped",
                "{n, plural, one {# item} other {# items}}",
                "{n, plural, one {one item} other {# items}}",
                false,
            ),
            (
                "argument in branch renamed",
                "{n, select, a {{x}} other {}}",
                "{n, select, a {{y}} other {}}",
                false,
            ),
            (
                "tag text",
                "<bold>Click</bold> here",
                "Klicka <bold>här</bold>",
                true,
            ),
            (
                "tag renamed",
                "<bold>Click</bold>",
                "<italic>Click</italic>",
                false,
            ),
            ("less-than in text", "a < b", "a is below b", true),
            ("double braces kept", "Hi {{name}}", "Hej {{name}}", true),
            ("double braces renamed", "Hi {{name}}", "Hi {{user}}", false),
            ("printf kept", "%s files", "%s filer", true),
            ("printf changed", "%s files", "%d files", false),
            ("printf named", "%(count)s left", "%(total)s left", false),
            ("printf positional", "%1$s and %2$s", "%2$s och %1$s", true),
            ("percent in text", "50% off", "50 % rabatt", true),
            (
                "nesting kept",
                "See $t(common.more)",
                "Se $t(common.more)",
                true,
            ),
            (
                "nesting changed",
                "See $t(common.more)",
                "See $t(common.less)",
                false,
            ),
            (
                "linked key changed",
                "@:common.ok",
                "@:common.cancel",
                false,
            ),
            (
                "linked key modifier",
                "@.lower:common.ok",
                "@:common.ok",
                false,
            ),
            ("named colon kept", "Hello :name", "Hej :name", true),
            ("named colon changed", "Hello :name", "Hello :user", false),
            ("colon in text", "Note: read this", "Obs: läs detta", true),
        ];
        for (name, a, b, expected) in rows {
            assert_eq!(same(a, b), expected, "{name}");
        }
        let layouts = [
            ("locales file", "src/locales/sv.json", true),
            ("messages file", "apps/web/messages/pt-BR.json", true),
            (
                "deep translations package",
                "packages/translations/i18n-app/src/en.json",
                true,
            ),
            ("tag folder", "public/locales/en/common.json", true),
            ("underscore region", "i18n/sv_SE.json", true),
            ("upper-case extension", "locales/en.JSON", true),
            ("upper-case language", "locales/EN.json", false),
            ("no locale folder", "src/en.json", false),
            ("not a tag", "src/i18n/config.json", false),
            ("three letters", "src/i18n/src.json", false),
            ("code file", "src/i18n/en.ts", false),
            (
                "tag above the locale folder",
                "en/locales/strings.json",
                false,
            ),
            ("root file", "en.json", false),
        ];
        for (name, path, expected) in layouts {
            assert_eq!(locale_layout(path), expected, "{name}");
        }
    }
}
