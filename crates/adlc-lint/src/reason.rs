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
    let normalized = reason.trim().trim_end_matches(['.', '!']).to_lowercase();
    ![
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
    .contains(&normalized.as_str())
}
