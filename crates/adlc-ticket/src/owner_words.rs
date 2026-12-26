//! Internal words that should not reach the owner, and the plain phrase for each
//! (contract §4, "Plain words for the owner"). The check is soft: it gives hints and never
//! refuses a plan.
use serde_json::Value;

/// Each internal word, in lowercase, and the plain phrase that the owner reads instead.
/// A word also matches with an `s` or `es` ending.
pub const INTERNAL: &[(&str, &str)] = &[
    ("panel", "review round"),
    ("lens", "reviewer"),
    ("dry", "found no new problems"),
    ("delta", "the change"),
    ("rail", "test"),
    ("frozen test", "test"),
    ("premortem", "risk check"),
    ("tier", "how big the change is"),
    ("handover", "a question where the run needs the owner"),
    ("verifier", "the agent"),
    ("fixer", "the agent"),
    ("builder", "the agent"),
    ("statement", "record"),
    ("certificate", "record"),
    ("evidence chain", "record"),
    ("digest", "nothing: leave it out"),
    ("nonce", "nothing: leave it out"),
    ("packet", "nothing: leave it out"),
    ("test-first", "the phase name, such as P3 Test"),
    ("base-proof", "the phase name, such as P3 Test"),
    ("static-checks", "the phase name, such as P4 Build"),
    ("plan-approval", "plan approval"),
    ("run base", "the commit that the run started from"),
    ("second-opinion", "another review"),
    ("gate", "the check"),
    ("warn mode", "the check that only warns"),
    ("known base failure", "a test that already fails"),
    ("rounds.percause", "the retry limit"),
    ("rounds.perrun", "the run limit"),
    ("rounds.maxcostusd", "the cost limit"),
    ("test.onfailure", "the failure setting"),
    ("test.ownerafterseconds", "the owner wait limit"),
    ("test.scopes", "the test command setting"),
    ("levels.limits", "the size limit"),
    ("pullrequest.", "the pull request setting"),
    ("removal-check", "the removal check"),
    ("advisory-check", "the dependency check"),
    ("pull-request", "the pull request"),
    ("visual-check", "the visual check"),
    ("mutation", "the mutation checks"),
];

/// The planner brief's line. It names the words only; a hint gives the phrase.
pub fn brief_line() -> String {
    let words: Vec<&str> = INTERNAL.iter().map(|(word, _)| *word).collect();
    format!(
        "Owner text: avoid adlc-next's internal words ({}).",
        words.join(", ")
    )
}

/// `text` without code fences and code spans, which keep their words.
fn prose(text: &str) -> String {
    let mut out = String::new();
    let mut fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let mut code = false;
        for part in line.split('`') {
            if !code {
                out.push_str(part);
            }
            out.push(' ');
            code = !code;
        }
        out.push('\n');
    }
    out
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '-' || ch == '_'
}

/// Whether `hay`, in lowercase, holds `word` as a whole word, alone or with an `s` or `es`.
fn holds(hay: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(at) = hay[from..].find(word) {
        let start = from + at;
        let end = start + word.len();
        let before = hay[..start].chars().next_back();
        let rest = &hay[end..];
        let rest = rest
            .strip_prefix("es")
            .filter(|tail| !tail.starts_with(is_word_char))
            .or_else(|| rest.strip_prefix('s'))
            .unwrap_or(rest);
        if !before.is_some_and(is_word_char) && !rest.starts_with(is_word_char) {
            return true;
        }
        from = end;
    }
    false
}

fn is_path_token(token: &str) -> bool {
    let token = token.trim_matches(|ch: char| {
        matches!(
            ch,
            '(' | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | ','
                | ';'
                | ':'
                | '"'
                | '\''
                | '.'
                | '!'
                | '?'
                | '*'
                | '_'
                | '`'
                | '<'
                | '>'
                | '#'
        )
    });
    if token.is_empty() || token.starts_with("http://") || token.starts_with("https://") {
        return false;
    }
    let looks_like_path = token.contains('/')
        && !token.starts_with("//")
        && !token.contains("://")
        && token.chars().any(|ch| ch.is_alphanumeric());
    let extensions = [
        ".rs", ".md", ".json", ".jsonl", ".toml", ".ts", ".tsx", ".js", ".mjs", ".jsx", ".py",
        ".go", ".yml", ".yaml", ".lock", ".txt", ".sh", ".css", ".html",
    ];
    let looks_like_file = !token.contains('/')
        || token.rsplit('/').next().is_some_and(|name| {
            let lower = name.to_ascii_lowercase();
            extensions.iter().any(|ext| lower.ends_with(ext))
        });
    looks_like_path && looks_like_file
}

fn bare_paths_in(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for token in text.split_whitespace() {
        let trimmed = token.trim_matches(|ch: char| {
            matches!(
                ch,
                '(' | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | ','
                    | ';'
                    | '"'
                    | '\''
                    | '*'
                    | '`'
                    | '<'
                    | '>'
                    | '#'
            )
        });
        if is_path_token(trimmed) && !found.iter().any(|known| known == trimmed) {
            found.push(trimmed.to_owned());
        }
    }
    found
}

/// Bare file paths in `text`, outside code spans and fences.
pub fn bare_paths(text: &str) -> Vec<String> {
    bare_paths_in(&prose(text))
}

fn violations_of(text: &str) -> Vec<String> {
    let hay = text.to_lowercase();
    let mut found: Vec<String> = INTERNAL
        .iter()
        .filter(|(word, _)| holds(&hay, word))
        .map(|(word, phrase)| {
            if phrase.starts_with("nothing:") {
                format!("internal word `{word}`")
            } else {
                format!("internal word `{word}` (say {phrase})")
            }
        })
        .collect();
    for path in bare_paths_in(text) {
        found.push(format!("bare path `{path}`"));
    }
    found
}

/// Each internal word and bare path that `text` uses outside code, as a reason for the reader.
pub fn violations(text: &str) -> Vec<String> {
    violations_of(&prose(text))
}

/// Each internal word and bare path in `text`, including inside code spans. The owner-note
/// check uses this after it removes the one allowed command from the action line.
pub fn violations_raw(text: &str) -> Vec<String> {
    violations_of(text)
}

/// Each internal word that `texts` use outside code, with its plain phrase, in list order.
pub fn hints<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<(&'static str, &'static str)> {
    let hay: String = texts
        .into_iter()
        .map(|text| prose(text).to_lowercase())
        .collect::<Vec<_>>()
        .join("\n");
    INTERNAL
        .iter()
        .filter(|(word, _)| holds(&hay, word))
        .copied()
        .collect()
}

/// One line for the planner that names each hint, or `None` without hints.
pub fn hint_line(hints: &[(&str, &str)]) -> Option<String> {
    if hints.is_empty() {
        return None;
    }
    let pairs: Vec<String> = hints
        .iter()
        .map(|(word, phrase)| format!("for `{word}` say {phrase}"))
        .collect();
    Some(format!(
        "Hint, not a refusal: text that the owner reads uses adlc-next's internal words. Where you mean adlc-next's own term, use plain words: {}. Keep a word that names the product's own feature.",
        pairs.join("; ")
    ))
}

/// The text of a spec that the owner reads: all lines above the first `---` line.
pub fn spec_owner_text(spec: &str) -> &str {
    let mut at = 0;
    for line in spec.split_inclusive('\n') {
        if line.trim() == "---" {
            return &spec[..at];
        }
        at += line.len();
    }
    spec
}

/// The strings of `questions.json` that the owner reads: each question's text, its option
/// labels and effects, and the reason.
pub fn question_texts(questions: &Value) -> Vec<String> {
    let mut texts = Vec::new();
    for entry in questions.as_array().into_iter().flatten() {
        for key in ["text", "reason"] {
            if let Some(text) = entry[key].as_str() {
                texts.push(text.to_string());
            }
        }
        for option in entry["options"].as_array().into_iter().flatten() {
            for text in [&option["label"], &option["effect"], option] {
                if let Some(text) = text.as_str() {
                    texts.push(text.to_string());
                }
            }
        }
    }
    texts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_find_internal_words_outside_code() {
        let cases: &[(&str, &[&str])] = &[
            (
                "All four panel 2 lenses are dry on the fix delta.",
                &["panel", "lens", "dry", "delta"],
            ),
            ("The panels found nothing.", &["panel"]),
            ("Run `test-first` again.", &[]),
            ("```\nhandover\n```\nPlain text.", &[]),
            ("The paneling stays; a dryer runs.", &[]),
            (
                "A frozen test changed in base-proof.",
                &["frozen test", "base-proof"],
            ),
            ("", &[]),
        ];
        for (text, expected) in cases {
            let found: Vec<&str> = hints([*text]).iter().map(|(word, _)| *word).collect();
            assert_eq!(&found, expected, "{text}");
        }
    }

    #[test]
    fn violations_name_internal_words_and_bare_paths_outside_code() {
        let cases: &[(&str, &[&str])] = &[
            (
                "The run hit rounds.perCause and run base in src/a.rs.",
                &["rounds.percause", "run base", "src/a.rs"],
            ),
            ("The certificate and gate failed.", &["certificate", "gate"]),
            ("Use `rounds.perCause` in `src/a.rs`.", &[]),
            ("A plain sentence.", &[]),
        ];
        for (text, expected) in cases {
            let found = violations(text);
            for word in *expected {
                assert!(
                    found.iter().any(|reason| reason.contains(word)),
                    "{word} in {found:?} from {text}"
                );
            }
            if expected.is_empty() {
                assert!(found.is_empty(), "{found:?} from {text}");
            }
        }
    }

    #[test]
    fn the_hint_line_names_each_phrase() {
        assert_eq!(hint_line(&[]), None);
        let line = hint_line(&hints(["The panel was dry."])).unwrap();
        assert!(line.contains("for `panel` say review round"), "{line}");
        assert!(
            line.contains("for `dry` say found no new problems"),
            "{line}"
        );
    }

    #[test]
    fn owner_text_stops_at_the_rule_line() {
        let cases = [
            (
                "# T\n## Intent\nA panel.\n\n---\n\n## Appendix\nlens\n",
                "# T\n## Intent\nA panel.\n\n",
            ),
            ("No rule line.", "No rule line."),
        ];
        for (spec, expected) in cases {
            assert_eq!(spec_owner_text(spec), expected);
        }
    }
}
