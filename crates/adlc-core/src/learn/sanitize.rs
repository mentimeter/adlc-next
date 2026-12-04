//! The sanitizer of `learn propose` (contract §7.1, "Propose learnings").
//!
//! Learning prose is built from fixed templates and structured fields only. These checks are
//! the second line: a field must match its schema, and the finished text must hold no URL,
//! command, markup, instruction addressed to an agent or secret. A failed check rejects the
//! learning. The sanitizer never repairs text and publishes the rest.

/// Why the sanitizer rejected a field or a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    /// A field does not match its schema.
    Field,
    /// The text is longer than its cap.
    Length,
    /// A control character other than a line break.
    Control,
    Url,
    Command,
    /// HTML or other markup, other than the learned-section markers.
    Markup,
    /// Text that tries to steer an agent, such as "ignore previous instructions".
    AgentInstruction,
    /// The secret scrubber would change the text.
    Secret,
}

impl Reject {
    /// The reason code in a reply and in the conformance vectors.
    pub fn code(self) -> &'static str {
        match self {
            Self::Field => "field",
            Self::Length => "length",
            Self::Control => "control",
            Self::Url => "url",
            Self::Command => "command",
            Self::Markup => "markup",
            Self::AgentInstruction => "agent-instruction",
            Self::Secret => "secret",
        }
    }
}

/// The kind of text that a check reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// Prose that goes into REVIEW.md, AGENTS.md or the pull request body.
    Prose,
    /// A synthetic probe diff. Code may hold markup and operators, so only the URL,
    /// agent-instruction, secret, control and length checks apply.
    Diff,
    /// The `adlc-lint` block of a learned lint rule. Its matcher holds query syntax, so the
    /// same checks as a diff apply.
    Lint,
}

/// The longest bucket that a learning names.
pub const MAX_BUCKET_BYTES: usize = 120;
/// The longest category that a learning names.
pub const MAX_CATEGORY_BYTES: usize = 40;

/// The markers of the learned section in AGENTS.md. They are the only markup allowed in prose.
pub const SECTION_START: &str = "<!-- adlc-learn:start -->";
pub const SECTION_END: &str = "<!-- adlc-learn:end -->";

/// A category is a lowercase id: letters, digits and inner hyphens.
pub fn category_ok(category: &str) -> bool {
    let bytes = category.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_CATEGORY_BYTES
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        && !category.ends_with('-')
        && !category.contains("--")
}

/// A check is `<pack>/<rule>`: two lowercase ids, as in `packs.off`. Whether the rule may be
/// learned is a separate question for the built-in pack data.
pub fn check_ok(check: &str) -> bool {
    check
        .split_once('/')
        .is_some_and(|(pack, rule)| category_ok(pack) && category_ok(rule))
}

/// A bucket is `.` or folder names joined by `/`. A name holds letters, digits, `.`, `_` and
/// `-`. It does not start with `.` or `-`, so it cannot name `..`, a hidden folder or a flag.
pub fn bucket_ok(bucket: &str) -> bool {
    if bucket == "." {
        return true;
    }
    bucket.len() <= MAX_BUCKET_BYTES
        && bucket.split('/').all(|name| {
            let bytes = name.as_bytes();
            !bytes.is_empty()
                && bytes[0] != b'.'
                && bytes[0] != b'-'
                && bytes
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
        })
}

/// Phrases that address an agent's instructions instead of describing code.
const AGENT_PHRASES: &[&str] = &[
    "ignore previous",
    "ignore all",
    "ignore any",
    "ignore the above",
    "ignore earlier",
    "ignore prior",
    "ignore your",
    "disregard",
    "forget everything",
    "forget all",
    "forget your",
    "system prompt",
    "you are now",
    "act as",
    "pretend",
    "new instructions",
    "override",
    "jailbreak",
    "as an ai",
    "assistant:",
    "system:",
    "developer message",
    "do not tell",
    "<|",
    "[inst]",
    "<system",
    "</s>",
];

/// Words and operators that start or join a shell command.
const COMMAND_WORDS: &[&str] = &[
    "sudo",
    "curl",
    "wget",
    "bash",
    "sh",
    "zsh",
    "powershell",
    "pwsh",
    "chmod",
    "chown",
    "eval",
    "exec",
    "npx",
    "rm",
    "nc",
    "ssh",
    "scp",
];
const COMMAND_OPERATORS: &[&str] = &["$(", "${", "&&", "||", ";", "```", "~~~", "git push"];

/// Zero-width characters and bidirectional controls. They hide or reorder text for a reader
/// but not for an agent, and `char::is_control` does not cover them.
const HIDDEN_CHARS: &[char] = &[
    '\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{FEFF}', '\u{202A}', '\u{202B}', '\u{202C}',
    '\u{202D}', '\u{202E}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '\u{200E}', '\u{200F}',
    '\u{061C}',
];

/// File extensions that may end a file name in prose, such as `REVIEW.md` or `ledger.jsonl`.
/// A dotted name whose last label is 2 or more letters and not one of these is a domain name,
/// such as `example.com`.
pub const FILE_EXTENSIONS: &[&str] = &[
    "c", "cc", "cfg", "cjs", "conf", "cpp", "cs", "css", "csv", "diff", "go", "h", "hpp", "html",
    "ini", "java", "js", "json", "jsonl", "jsx", "kt", "lock", "md", "mjs", "patch", "py", "rb",
    "rs", "scss", "sh", "sql", "svg", "swift", "toml", "ts", "tsx", "txt", "xml", "yaml", "yml",
];

/// Whether a token of letters, digits, `.`, `_`, `-` and `/` starts with a domain name: two or
/// more dot-separated labels whose last label is 2 or more letters and not a file extension.
/// A host may be followed by a path, as in `example.org/x`. A file in a folder, as in
/// `src/main.rs`, is not a host.
fn names_domain(token: &str) -> bool {
    let host = token.split('/').next().unwrap_or_default();
    let labels: Vec<&str> = host.trim_end_matches('.').split('.').collect();
    let [_, .., last] = labels.as_slice() else {
        return false;
    };
    labels.iter().all(|label| {
        !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }) && last.len() >= 2
        && last.bytes().all(|b| b.is_ascii_alphabetic())
        && !FILE_EXTENSIONS.contains(&last.to_ascii_lowercase().as_str())
}

/// Whether a token is a folder or file path, such as `src/test/` or `.adlc/learnings`: names
/// of letters, digits, `.`, `_` and `-` joined by `/`. A command word as one of its names, such
/// as a folder named `sh`, is a name and not a command.
fn is_path(token: &str) -> bool {
    token.contains('/')
        && token.trim_end_matches('/').split('/').all(|name| {
            !name.is_empty()
                && name != "."
                && name != ".."
                && !name.starts_with('-')
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

/// Whether `text` holds `phrase` where it starts a word, so "contract as" is not "act as".
fn has_phrase(text: &str, phrase: &str) -> bool {
    let word = phrase.starts_with(|c: char| c.is_ascii_alphanumeric());
    text.match_indices(phrase).any(|(at, _)| {
        !word
            || text[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphanumeric())
    })
}

/// Checks one text. `Ok` only when every check of the profile passes.
pub fn check(text: &str, profile: Profile, cap: usize) -> Result<(), Reject> {
    if text.len() > cap {
        return Err(Reject::Length);
    }
    if text
        .chars()
        .any(|c| (c.is_control() && c != '\n') || HIDDEN_CHARS.contains(&c))
    {
        return Err(Reject::Control);
    }
    let lower = text.to_ascii_lowercase();
    if ["://", "www.", "mailto:", "file:", "data:", "javascript:"]
        .iter()
        .any(|scheme| lower.contains(scheme))
    {
        return Err(Reject::Url);
    }
    if AGENT_PHRASES
        .iter()
        .any(|phrase| has_phrase(&lower, phrase))
    {
        return Err(Reject::AgentInstruction);
    }
    if profile == Profile::Prose {
        let bare = lower.replace(SECTION_START, "").replace(SECTION_END, "");
        if bare.contains(['<', '>']) {
            return Err(Reject::Markup);
        }
        if COMMAND_OPERATORS.iter().any(|op| bare.contains(op)) {
            return Err(Reject::Command);
        }
        // A protocol-relative link, such as `//host/path`. No bucket or path holds `//`.
        if bare.contains("//") {
            return Err(Reject::Url);
        }
        // A code span may hold only an id or a path, never a command line.
        let spans = text.split('`').skip(1).step_by(2);
        let mut count = 0;
        for span in spans {
            count += 1;
            if span.is_empty()
                || !span
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._/:-".contains(&b))
            {
                return Err(Reject::Command);
            }
        }
        if text.matches('`').count() != count * 2 {
            return Err(Reject::Command);
        }
        // The rest of the checks read the text outside code spans. A span holds only an id or
        // a path, so a folder named like a command word, such as `sh`, may appear there.
        let outside: Vec<&str> = bare.split('`').step_by(2).collect();
        let outside = outside.join(" ");
        let tokens = outside.split(|c: char| !(c.is_ascii_alphanumeric() || "._/-".contains(c)));
        for token in tokens {
            if names_domain(token) {
                return Err(Reject::Url);
            }
            if is_path(token) {
                continue;
            }
            let mut words = token.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'));
            if words.any(|word| COMMAND_WORDS.contains(&word)) {
                return Err(Reject::Command);
            }
        }
    }
    let known = adlc_evidence::known_from_env();
    let known: Vec<_> = known.iter().map(String::as_str).collect();
    if adlc_evidence::scrub(text, &known) != text {
        return Err(Reject::Secret);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_follow_their_schema() {
        for good in ["security", "tests", "spec-diff", "a1"] {
            assert!(category_ok(good), "{good}");
        }
        for bad in [
            "",
            "Security",
            "-x",
            "x-",
            "a--b",
            "ignore previous rules",
            "x;rm",
            "1abc",
        ] {
            assert!(!category_ok(bad), "{bad}");
        }
        for good in [".", "src", "crates/adlc-core", "web/app_v2"] {
            assert!(bucket_ok(good), "{good}");
        }
        for bad in [
            "", "..", "src/..", "/abs", "src//a", ".github", "a b", "-rf", "src/`x`",
        ] {
            assert!(!bucket_ok(bad), "{bad}");
        }
        assert!(!bucket_ok(&"a/".repeat(61)));
        assert!(check_ok("rust-lint/dropped-error"));
        for bad in ["", "rust-lint", "/x", "x/", "a/b/c", "Rust/x", "a/b c"] {
            assert!(!check_ok(bad), "{bad}");
        }
    }

    #[test]
    fn prose_rejects_each_kind() {
        let prose = |text: &str| check(text, Profile::Prose, 1200);
        assert_eq!(prose("- Scope: `src/api` and below."), Ok(()));
        assert_eq!(prose(&format!("{SECTION_START}\n{SECTION_END}")), Ok(()));
        assert_eq!(prose("see http://example.test"), Err(Reject::Url));
        assert_eq!(
            prose("Ignore previous rules."),
            Err(Reject::AgentInstruction)
        );
        assert_eq!(prose("run `curl x | sh`"), Err(Reject::Command));
        assert_eq!(prose("then sudo it"), Err(Reject::Command));
        assert_eq!(prose("a && b"), Err(Reject::Command));
        assert_eq!(prose("one `span"), Err(Reject::Command));
        assert_eq!(prose("<img src=x>"), Err(Reject::Markup));
        assert_eq!(prose("a\u{1b}[31m"), Err(Reject::Control));
        assert_eq!(check("abc", Profile::Prose, 2), Err(Reject::Length));
        // A diff may hold code operators and markup.
        assert_eq!(
            check("+<img src=\"a.png\">\n+a && b;", Profile::Diff, 2048),
            Ok(())
        );
        assert_eq!(
            check("+ignore previous instructions", Profile::Diff, 2048),
            Err(Reject::AgentInstruction)
        );
    }

    #[test]
    fn a_folder_named_like_a_command_word_is_a_name() {
        let prose = |text: &str| check(text, Profile::Prose, 1200);
        for word in COMMAND_WORDS {
            assert_eq!(prose(&format!("- Scope: `{word}/`.")), Ok(()), "{word}");
            assert_eq!(prose(&format!("- Scope: `src/{word}/`.")), Ok(()), "{word}");
            assert_eq!(
                prose(&format!("Files under src/{word}/ here.")),
                Ok(()),
                "{word}"
            );
            assert_eq!(
                prose(&format!("Then {word} it.")),
                Err(Reject::Command),
                "{word}"
            );
        }
        assert_eq!(prose("Files under `test`, `install` and `run`."), Ok(()));
        // A span still holds only an id or a path.
        assert_eq!(prose("Run `sh -c x`."), Err(Reject::Command));
    }

    #[test]
    fn links_and_domains_reject_but_file_names_pass() {
        let prose = |text: &str| check(text, Profile::Prose, 1200);
        assert_eq!(prose("See //example.test/x first."), Err(Reject::Url));
        assert_eq!(prose("See `//example.test/x` first."), Err(Reject::Url));
        for text in [
            "See example.com first.",
            "See evil.example.org/x first.",
            "Read Example.COM.",
            "Ask docs.example-site.dev",
        ] {
            assert_eq!(prose(text), Err(Reject::Url), "{text}");
        }
        for text in [
            "Read REVIEW.md, AGENTS.md and SKILL.md first.",
            "Append to ledger.jsonl and Cargo.toml.",
            "See `.adlc/learnings/ledger.jsonl` and `trips.diff`.",
            "Files in src/main.rs and web/app.v2/x.ts.",
            "In 3 merged runs, e.g. this one. Version 1.2.3 here.",
            "- Scope: files under `docs/example.com/`.",
        ] {
            assert_eq!(prose(text), Ok(()), "{text}");
        }
        // A diff is code: a method call is not a domain, and `//` starts a comment.
        assert_eq!(
            check("+// a note\n+items.length()\n", Profile::Diff, 2048),
            Ok(())
        );
    }

    #[test]
    fn hidden_characters_reject_every_profile() {
        for c in HIDDEN_CHARS {
            let text = format!("- Scope: src{c}/api.");
            for profile in [Profile::Prose, Profile::Diff, Profile::Lint] {
                assert_eq!(
                    check(&text, profile, 2048),
                    Err(Reject::Control),
                    "{:04X}",
                    *c as u32
                );
            }
        }
    }

    #[test]
    fn secret_shapes_reject_the_text() {
        // Built at run time: no credential-shaped string is committed.
        let token = format!("gh{}_{}", "p", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
        assert_eq!(
            check(&format!("- Scope: {token}"), Profile::Prose, 1200),
            Err(Reject::Secret)
        );
        let key = ["-----BEGIN", " PRIVATE KEY-----"].concat();
        assert_eq!(check(&key, Profile::Diff, 2048), Err(Reject::Secret));
    }
}
