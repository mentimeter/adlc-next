pub(crate) fn valid(reason: &str) -> bool {
    if reason.chars().count() < 20
        || reason
            .split_whitespace()
            .filter(|w| w.chars().any(char::is_alphanumeric))
            .count()
            < 4
    {
        return false;
    }
    let meaningful = words(reason);
    !meaningful.is_empty()
        && ![
            "false positive",
            "fp",
            "not an issue",
            "not a bug",
            "ignore",
            "ignored",
            "won't fix",
            "n/a",
            "ok",
            "fine",
            "safe",
            "intended",
            "intentional",
            "by design",
            "todo",
            "later",
            "noise",
        ]
        .iter()
        .any(|phrase| words(phrase) == meaningful)
}

fn words(text: &str) -> std::collections::BTreeSet<String> {
    text.split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|word| {
            !word.is_empty()
                && ![
                    "this",
                    "is",
                    "a",
                    "an",
                    "the",
                    "it",
                    "just",
                    "only",
                    "here",
                    "so",
                    "and",
                    "really",
                    "very",
                    "definitely",
                    "totally",
                ]
                .contains(&word.as_str())
        })
        .collect()
}
