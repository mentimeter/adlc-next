//! The text rules of team rule files that signals and the base-only reader
//! share (contract §11.2, "Team rules"): which words are imports, and where an
//! import points.

/// The name of a team rule file.
pub const RULE_FILE: &str = "REVIEW.md";

/// The import targets in rule text, in order: `@<path>.md` words outside code.
///
/// Code follows CommonMark: a fenced code block opens with three or more
/// backticks or tildes and closes with a run of the same character that is at
/// least as long. A code span opens with a run of backticks and closes with
/// the next run of the same length in the same paragraph. A run without a
/// closing run is plain text.
pub fn imports(text: &str) -> Vec<String> {
    let mut found = vec![];
    let mut fence: Option<(char, usize)> = None;
    let mut paragraph = String::new();
    for line in text.lines() {
        if let Some((mark, len)) = fence {
            if closes_fence(line, mark, len) {
                fence = None;
            }
            continue;
        }
        if let Some(open) = opens_fence(line) {
            words(&paragraph, &mut found);
            paragraph.clear();
            fence = Some(open);
            continue;
        }
        if line.trim().is_empty() {
            words(&paragraph, &mut found);
            paragraph.clear();
            continue;
        }
        paragraph.push_str(line);
        paragraph.push('\n');
    }
    words(&paragraph, &mut found);
    found
}

/// The indent of a fence line: at most three spaces.
fn fence_body(line: &str) -> Option<&str> {
    let body = line.trim_start_matches(' ');
    (line.len() - body.len() <= 3).then_some(body)
}

/// The fence character and length that `line` opens, if it opens a fence.
fn opens_fence(line: &str) -> Option<(char, usize)> {
    let body = fence_body(line)?;
    let mark = body.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = body.len() - body.trim_start_matches(mark).len();
    // A backtick fence's info string holds no backticks; else the line is prose.
    (len >= 3 && (mark == '~' || !body[len..].contains('`'))).then_some((mark, len))
}

/// Whether `line` closes a fence of `len` or more `mark` characters.
fn closes_fence(line: &str, mark: char, len: usize) -> bool {
    let Some(body) = fence_body(line) else {
        return false;
    };
    let rest = body.trim_start_matches(mark);
    body.len() - rest.len() >= len && rest.trim().is_empty()
}

/// Add the import words of one paragraph, with its code spans left out.
fn words(paragraph: &str, found: &mut Vec<String>) {
    for word in prose(paragraph).split_whitespace() {
        let word = word.trim_start_matches(['(', '[', '"', '\'']);
        let Some(target) = word.strip_prefix('@') else {
            continue;
        };
        let target = target.trim_end_matches([',', ';', ':', '!', '?', ')', ']', '"', '\'', '.']);
        if target.len() > 3 && target.ends_with(".md") {
            found.push(target.to_string());
        }
    }
}

/// The paragraph with each code span replaced by a space.
fn prose(paragraph: &str) -> String {
    let bytes = paragraph.as_bytes();
    let run = |at: usize| bytes[at..].iter().take_while(|b| **b == b'`').count();
    let mut out = String::with_capacity(paragraph.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'\\' && bytes.get(at + 1) == Some(&b'`') {
            // An escaped backtick is text and opens no span.
            out.push('`');
            at += 2;
            continue;
        }
        if bytes[at] != b'`' {
            let next = paragraph[at..]
                .find(['`', '\\'])
                .map_or(bytes.len(), |i| at + i.max(1));
            out.push_str(&paragraph[at..next]);
            at = next;
            continue;
        }
        let len = run(at);
        let mut close = at + len;
        let end = loop {
            match paragraph[close..].find('`') {
                None => break None,
                Some(i) => {
                    let start = close + i;
                    let found = run(start);
                    if found == len {
                        break Some(start + found);
                    }
                    close = start + found;
                }
            }
        };
        match end {
            Some(end) => {
                out.push(' ');
                at = end;
            }
            None => {
                out.push_str(&paragraph[at..at + len]);
                at += len;
            }
        }
    }
    out
}

/// Resolve `target`, written in rule file `from`, to a repository path.
/// Refuses absolute paths, home paths and paths that leave the repository.
pub fn resolve(from: &str, target: &str) -> Option<String> {
    if target.starts_with('/')
        || target.starts_with('~')
        || target.contains('\\')
        || target.contains(':')
    {
        return None;
    }
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::imports;

    #[test]
    fn code_spans_follow_their_backtick_runs() {
        assert!(imports("``a ` @span.md b``").is_empty());
        assert_eq!(imports("`` @a.md ` `` @b.md"), ["b.md"]);
        assert!(imports("text `start\n@wrapped.md end` text").is_empty());
        assert_eq!(imports("a ` stray @after.md"), ["after.md"]);
        assert_eq!(imports("\\`not code @x.md `"), ["x.md"]);
    }

    #[test]
    fn a_long_fence_holds_shorter_fence_lines() {
        let text = "````\n```\n@inner.md\n```\n@still.md\n````\n@out.md\n";
        assert_eq!(imports(text), ["out.md"]);
        assert_eq!(imports("~~~\n```\n@in.md\n~~~\n@out.md"), ["out.md"]);
        assert_eq!(imports("```\n@open.md"), Vec::<String>::new());
    }

    #[test]
    fn a_paragraph_ends_an_open_span() {
        assert_eq!(imports("`open\n\n@next.md `"), ["next.md"]);
        assert_eq!(imports("```js `x`\n@info.md"), ["info.md"]);
        assert_eq!(imports("``` a`b\n@prose.md"), ["prose.md"]);
    }
}
