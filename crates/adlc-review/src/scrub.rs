//! Deliberately conservative, deterministic redaction without secret fingerprints.
pub const SCRUB_VERSION: &str = "adlc.scrub/1";

pub fn scrub(text: &str) -> String {
    let mut text = if let Some(key) = adlc_models::ApiKey::from_env() {
        key.scrub_with_marker(text, "<redacted:gateway-key>")
    } else {
        text.into()
    };
    let mut pem_offset = 0;
    while let Some(found) = text[pem_offset..].find("-----BEGIN ") {
        let start = pem_offset + found;
        let label_start = start + "-----BEGIN ".len();
        let Some(header_end) = text[label_start..].find("-----") else {
            break;
        };
        let header_end = label_start + header_end + 5;
        if !text[start..header_end].contains("PRIVATE KEY") {
            pem_offset = header_end;
            continue;
        }
        let end = text[header_end..]
            .find("-----END ")
            .and_then(|offset| {
                let tail = header_end + offset + 9;
                text[tail..].find("-----").map(|n| tail + n + 5)
            })
            .unwrap_or(text.len());
        text.replace_range(start..end, "<redacted:private-key>");
        pem_offset = start + "<redacted:private-key>".len();
    }
    for prefix in [
        "ghp_",
        "github_pat_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "sk-",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "xoxs-",
        "AKIA",
        "ASIA",
        "AIza",
        "npm_",
        "glpat-",
    ] {
        let mut offset = 0;
        while let Some(found) = text[offset..].find(prefix) {
            let start = offset + found;
            let end = text[start..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || "_-.".contains(c)))
                .map_or(text.len(), |n| start + n);
            let boundary = start == 0
                || !text.as_bytes()[start - 1].is_ascii_alphanumeric()
                    && !b"_-".contains(&text.as_bytes()[start - 1]);
            if !boundary || end - start - prefix.len() < 16 {
                offset = start + prefix.len();
                continue;
            }
            text.replace_range(start..end, "<redacted:token>");
            offset = start + "<redacted:token>".len();
        }
    }
    let mut offset = 0;
    while let Some(found) = text[offset..].to_ascii_lowercase().find("bearer ") {
        let start = offset + found + 7;
        let end = text[start..]
            .find(|c: char| c.is_whitespace() || "\"'`,;<>".contains(c))
            .map_or(text.len(), |n| start + n);
        text.replace_range(start..end, "<redacted:bearer>");
        offset = start + "<redacted:bearer>".len();
    }
    text.split_inclusive('\n')
        .map(scrub_assignments)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Do not archive an answer or error that echoes a diff, even as escaped JSON.
pub fn evidence_text(text: &str) -> String {
    let scrubbed = scrub(text);
    if scrubbed.contains("diff --git ") || scrubbed.lines().any(|line| line.starts_with("@@ ")) {
        "<redacted:diff-copy>".into()
    } else {
        scrubbed
    }
}
fn scrub_assignments(line: &str) -> String {
    let mut result = line.to_string();
    let bytes = line.as_bytes();
    for (separator, _) in line.char_indices().filter(|(_, c)| *c == '=' || *c == ':') {
        if bytes[separator] == b'='
            && (separator > 0 && b"=!<>+-*/%&|^".contains(&bytes[separator - 1])
                || bytes.get(separator + 1).is_some_and(|b| b"=>".contains(b)))
        {
            continue;
        }
        let quoted_key = line[..separator].trim_end().ends_with(['\'', '"']);
        let left = line[..separator]
            .trim_end()
            .trim_end_matches(['\'', '"'])
            .trim_end();
        let key = left
            .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .replace('-', "_");
        if ![
            "secret",
            "token",
            "password",
            "passwd",
            "api_key",
            "apikey",
            "private_key",
            "credential",
        ]
        .iter()
        .any(|name| key.contains(name))
        {
            continue;
        }
        let mut start = separator + 1;
        while start < bytes.len() && bytes[start].is_ascii_whitespace() {
            start += 1;
        }
        if bytes[separator] == b':'
            && !quoted_key
            && !bytes.get(start).is_some_and(|b| [b'\'', b'"'].contains(b))
        {
            continue;
        }
        let end = if start < bytes.len() && [b'\'', b'"'].contains(&bytes[start]) {
            let quote = bytes[start];
            start += 1;
            line[start..]
                .find(quote as char)
                .map_or(line.len(), |n| start + n)
        } else {
            line[start..]
                .find(|c: char| c.is_whitespace() || ",;}".contains(c))
                .map_or(line.len(), |n| start + n)
        };
        result.replace_range(start..end, "<redacted:assignment>");
        // Re-scan after each replacement so offsets cannot refer to old bytes.
        if end < line.len() && line[end..].contains(['=', ':']) {
            let tail = scrub_assignments(&line[end..]);
            result.truncate(start + "<redacted:assignment>".len());
            result.push_str(&tail);
        }
        break;
    }
    result
}
