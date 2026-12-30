//! A small Markdown reader for the text of a finding on the run report page: code spans, bold,
//! italics, bullet lists, fenced code and paragraphs. It reads text that the caller has already
//! scrubbed and HTML-escaped, so it adds only tags it writes itself. A link or an image stays
//! plain text, except a web link that [`inline_links`] reads.

/// `escaped` as HTML. One paragraph gives inline HTML with no wrapper; more gives blocks.
pub(crate) fn render(escaped: &str) -> String {
    let mut blocks: Vec<String> = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut items: Vec<String> = Vec::new();
    let mut code: Option<Vec<&str>> = None;
    let mut plain_only = true;
    fn flush(blocks: &mut Vec<String>, paragraph: &mut Vec<&str>, items: &mut Vec<String>) {
        if !paragraph.is_empty() {
            blocks.push(format!("<p>{}</p>", inline(&paragraph.join(" "))));
            paragraph.clear();
        }
        if !items.is_empty() {
            blocks.push(format!("<ul>{}</ul>", items.concat()));
            items.clear();
        }
    }
    for line in escaped.lines() {
        if let Some(lines) = code.as_mut() {
            if line.trim_start().starts_with("```") {
                blocks.push(format!("<pre><code>{}</code></pre>", lines.join("\n")));
                code = None;
            } else {
                lines.push(line);
            }
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            flush(&mut blocks, &mut paragraph, &mut items);
            code = Some(Vec::new());
            plain_only = false;
        } else if trimmed.is_empty() {
            flush(&mut blocks, &mut paragraph, &mut items);
        } else if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            if !paragraph.is_empty() {
                flush(&mut blocks, &mut paragraph, &mut items);
            }
            items.push(format!("<li>{}</li>", inline(item)));
            plain_only = false;
        } else {
            if !items.is_empty() {
                flush(&mut blocks, &mut paragraph, &mut items);
            }
            paragraph.push(trimmed);
        }
    }
    if let Some(lines) = code {
        blocks.push(format!("<pre><code>{}</code></pre>", lines.join("\n")));
    }
    flush(&mut blocks, &mut paragraph, &mut items);
    if plain_only
        && blocks.len() == 1
        && let Some(inner) = blocks[0]
            .strip_prefix("<p>")
            .and_then(|b| b.strip_suffix("</p>"))
    {
        return inner.to_owned();
    }
    blocks.concat()
}

/// Inline Markdown of one line: `code`, **bold** and *italic*. An unmatched mark stays text.
pub(crate) fn inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(['`', '*']) {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let (mark, tag) = if tail.starts_with('`') {
            ("`", "code")
        } else if tail.starts_with("**") {
            ("**", "strong")
        } else {
            ("*", "em")
        };
        let body = &tail[mark.len()..];
        let closed = body.find(mark).filter(|end| {
            let inner = &body[..*end];
            *end > 0 && (tag == "code" || (!inner.starts_with(' ') && !inner.ends_with(' ')))
        });
        match closed {
            Some(end) => {
                let inner = &body[..end];
                let inner = if tag == "code" {
                    inner.to_owned()
                } else {
                    inline(inner)
                };
                out.push_str(&format!("<{tag}>{inner}</{tag}>"));
                rest = &body[end + mark.len()..];
            }
            None => {
                out.push_str(mark);
                rest = body;
            }
        }
    }
    out.push_str(rest);
    out
}

/// [`inline`], and each `[label](url)` with an `http://` or `https://` url as a link. It reads
/// text that the escape of the run report wrote, where `[` and `]` are `&#91;` and `&#93;`. A
/// link inside a code span, an image, or a link with another url stays text.
pub(crate) fn inline_links(text: &str) -> String {
    use regex::Regex;
    use std::sync::OnceLock;

    static LINK: OnceLock<Regex> = OnceLock::new();
    let link = LINK.get_or_init(|| {
        Regex::new(r"&#91;((?:[^&]|&(?:[^#]|#[^9]|#9[^13]))+?)&#93;\((https?://)").unwrap()
    });
    let html = inline(text);
    let images = image_spans(&html);
    let mut out = String::with_capacity(html.len());
    let mut end = 0;
    for found in link.captures_iter(&html) {
        let prefix = found.get(0).unwrap();
        let Some(close) = closing_paren(&html, prefix.end()) else {
            continue;
        };
        if images.iter().any(|span| span.contains(&prefix.start())) {
            continue;
        }
        let before = &html[..prefix.start()];
        if before.matches("<code>").count() > before.matches("</code>").count() {
            continue;
        }
        let scheme = found.get(2).unwrap();
        out.push_str(&html[end..prefix.start()]);
        out.push_str(&format!(
            "<a href=\"{}\">{}</a>",
            &html[scheme.start()..close - 1],
            &found[1]
        ));
        end = close;
    }
    out.push_str(&html[end..]);
    out
}

/// The index after the `)` that closes the destination after the `(` at `start - 1`. Balanced
/// parentheses belong to the destination.
fn closing_paren(html: &str, start: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, ch) in html[start..].char_indices() {
        match ch {
            ')' if depth == 0 && offset > 0 => return Some(start + offset + 1),
            ')' if depth == 0 => return None,
            ')' => depth -= 1,
            '(' => depth += 1,
            c if c.is_whitespace() || c == '<' || c == '>' => return None,
            _ => {}
        }
    }
    None
}

/// The ranges of the `![alt](destination)` images in `html`, with escaped brackets.
fn image_spans(html: &str) -> Vec<std::ops::Range<usize>> {
    const IMAGE: &str = "!&#91;";
    const OPEN: &str = "&#91;";
    const CLOSE: &str = "&#93;";
    let mut spans = Vec::new();
    let mut search = 0;
    while let Some(offset) = html[search..].find(IMAGE) {
        let start = search + offset;
        let mut depth = 1usize;
        let mut i = start + IMAGE.len();
        let mut end = None;
        while i < html.len() {
            if html[i..].starts_with(OPEN) {
                depth += 1;
                i += OPEN.len();
            } else if html[i..].starts_with(CLOSE) {
                depth -= 1;
                i += CLOSE.len();
                if depth == 0 {
                    if html[i..].starts_with('(') {
                        end = closing_paren(html, i + 1);
                    }
                    break;
                }
            } else {
                i += html[i..].chars().next().unwrap().len_utf8();
            }
        }
        match end {
            Some(end) => {
                spans.push(start..end);
                search = end;
            }
            None => search = start + 1,
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::render;

    #[test]
    fn finding_text_reads_as_markdown() {
        for (text, html) in [
            ("Plain words.", "Plain words."),
            (
                "Call `retry()` **twice** or *never*.",
                "Call <code>retry()</code> <strong>twice</strong> or <em>never</em>.",
            ),
            ("2 * 3 and a*b", "2 * 3 and a*b"),
            ("Open `tick", "Open `tick"),
            (
                "Why:\n- one\n- `two`\n\nThen stop.",
                "<p>Why:</p><ul><li>one</li><li><code>two</code></li></ul><p>Then stop.</p>",
            ),
            (
                "Use:\n```\nlet a = 1;\n```",
                "<p>Use:</p><pre><code>let a = 1;</code></pre>",
            ),
            (
                "A [link](x) stays &lt;text&gt;.",
                "A [link](x) stays &lt;text&gt;.",
            ),
        ] {
            assert_eq!(render(text), html, "{text}");
        }
    }
}
