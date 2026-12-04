const STOCK: [&str; 17] = [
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
];

/// A reason needs twenty characters and four meaningful words. Filler words
/// do not count. A reason made only of stock phrases says nothing.
pub(crate) fn valid(reason: &str) -> bool {
    let meaningful = words(reason);
    let stock: std::collections::BTreeSet<String> =
        STOCK.iter().flat_map(|phrase| words(phrase)).collect();
    reason.chars().count() >= 20 && meaningful.len() >= 4 && !meaningful.is_subset(&stock)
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

#[cfg(test)]
mod tests {
    use super::valid;

    #[test]
    fn filler_and_joined_stock_phrases_do_not_make_a_reason() {
        for reason in [
            "This is fine and safe",
            "it is so very fine and safe here",
            "false positive, by design",
            "this is just a false positive really",
            "not a bug, intended by design, safe",
        ] {
            assert!(!valid(reason), "{reason}");
        }
        for reason in [
            "The fixture tests the documented fallback",
            "false positive: the parser reads test data",
        ] {
            assert!(valid(reason), "{reason}");
        }
    }
}
