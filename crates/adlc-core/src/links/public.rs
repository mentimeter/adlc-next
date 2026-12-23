//! Links that may not be committed (contract §7.2, "The run record", "Links that may not be
//! committed").
//!
//! A repository opts in with `links.publicHosts` in `.adlc/config.json` at the run base. Each
//! link in text that the core commits whose host is not on that list becomes [`PRIVATE_LINK`].
//! A repository without the setting sees no change.
use crate::refusal::Refusal;
use serde_json::Value;
use std::path::Path;

/// What the core writes in place of a link that may not be committed.
pub(crate) const PRIVATE_LINK: &str = "[private link]";

/// `links.publicHosts` of `.adlc/config.json` at the run base `base`. `None` when the base has
/// no config or the config has no such list.
pub(crate) fn hosts(top: &Path, base: &str) -> Result<Option<Vec<String>>, Refusal> {
    let Some(bytes) = crate::signals::base_config(top, Some(base))? else {
        return Ok(None);
    };
    let config: Value = serde_json::from_slice(&bytes).map_err(|error| {
        Refusal::new(
            "config",
            format!(".adlc/config.json at the run base is not valid JSON: {error}."),
            "Fix .adlc/config.json on the base branch, then try again.",
        )
    })?;
    adlc_paths::config::links_public_hosts(&config).map_err(|e| {
        Refusal::new(
            "config",
            e.message,
            "Fix links.publicHosts in .adlc/config.json on the base branch, then try again.",
        )
    })
}

/// `text` with each `http` or `https` link whose host is not in `public` replaced by
/// [`PRIVATE_LINK`]. A host matches only exactly. A link without a DNS host name, such as an IP
/// address, is never public. Punctuation at the end of a link stays.
pub(crate) fn redact(text: &str, public: &[String]) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut offset = 0;
    while let Some(i) = ["https://", "http://"]
        .iter()
        .filter_map(|scheme| lower[offset..].find(scheme))
        .min()
    {
        let start = offset + i;
        let rest = &text[start..];
        let end = rest
            .find(|c: char| {
                c.is_whitespace()
                    || c.is_control()
                    || matches!(
                        c,
                        '<' | '>' | '"' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\'
                    )
            })
            .unwrap_or(rest.len());
        let link =
            rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '*', '_', '~']);
        out.push_str(&text[offset..start]);
        let kept = super::hosts::host(link).is_some_and(|host| public.contains(&host));
        out.push_str(if kept { link } else { PRIVATE_LINK });
        offset = start + link.len().max(1);
    }
    out.push_str(&text[offset..]);
    out
}

/// `value` with [`redact`] applied to each string, object keys included.
pub(crate) fn redact_json(value: &Value, public: &[String]) -> Value {
    match value {
        Value::String(text) => Value::String(redact(text, public)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| redact_json(item, public)).collect())
        }
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, item)| (redact(key, public), redact_json(item, public)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_keeps_only_links_to_public_hosts() {
        let public = vec!["github.com".to_string(), "docs.rs".to_string()];
        let rows: &[(&str, &str, &str)] = &[
            ("no link", "plain text", "plain text"),
            (
                "public host",
                "see https://github.com/o/r/pull/1.",
                "see https://github.com/o/r/pull/1.",
            ),
            (
                "other host",
                "see https://wiki.example.internal/page?id=7.",
                "see [private link].",
            ),
            (
                "subdomain is not the host",
                "http://gist.github.com/x",
                "[private link]",
            ),
            (
                "upper-case scheme and host",
                "HTTPS://GitHub.com/x",
                "HTTPS://GitHub.com/x",
            ),
            (
                "user part names the real host",
                "https://github.com@evil.example/",
                "[private link]",
            ),
            (
                "address without a host name",
                "http://10.0.0.1:8080/x",
                "[private link]",
            ),
            (
                "two links",
                "(https://docs.rs/serde) and <https://tracker.example/T-1>",
                "(https://docs.rs/serde) and <[private link]>",
            ),
            ("bare scheme", "https:// alone", "[private link] alone"),
        ];
        for (name, text, want) in rows {
            assert_eq!(redact(text, &public), *want, "{name}");
        }
        // An empty list makes every link private.
        assert_eq!(redact("https://github.com/x", &[]), PRIVATE_LINK);
    }

    #[test]
    fn redact_json_reaches_nested_strings() {
        let public = vec!["github.com".to_string()];
        let value = serde_json::json!({"a": ["https://x.example/1", {"b": "https://github.com/2"}], "n": 3});
        assert_eq!(
            redact_json(&value, &public),
            serde_json::json!({"a": ["[private link]", {"b": "https://github.com/2"}], "n": 3})
        );
    }
}
