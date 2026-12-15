//! The files named by an `apply_patch` text.
//!
//! The text looks like this:
//!
//! ```text
//! *** Begin Patch
//! *** Update File: src/a.rs
//! *** Move to: src/b.rs
//! @@
//! -old line
//! +new line
//! *** End Patch
//! ```
//!
//! Only a line that starts with `*** ` in the first column is a header. A line
//! that starts with `+`, `-`, a space or `@@` is content, whatever it says, so
//! text inside a file cannot name another file.
//!
//! Another reader can trim more than this one does. So the text cannot be read
//! when a file path holds a control, zero-width or byte-order-mark character,
//! or when a line other than a header reads as a header after leading blanks
//! and invisible characters are trimmed.

/// The paths a patch writes, in the order the patch names them, or why the
/// text cannot be read. A move writes both its source and its destination.
pub fn targets(patch_text: &str) -> Result<Vec<String>, String> {
    let mut lines = patch_text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .enumerate()
        .map(|(index, line)| (index + 1, line))
        .skip_while(|(_, line)| line.trim().is_empty());

    match lines.next() {
        Some((_, line)) if line.trim_end() == "*** Begin Patch" => {}
        _ => return Err("the patch must start with the line `*** Begin Patch`".into()),
    }

    let mut files = Vec::new();
    let mut ended = false;
    for (number, line) in lines {
        if ended {
            if line.trim().is_empty() {
                continue;
            }
            return Err(format!("line {number} comes after `*** End Patch`"));
        }
        if let Some(untrimmed) = line.strip_prefix("*** ") {
            let header = untrimmed.trim_end();
            if header == "End Patch" {
                ended = true;
            } else if header == "End of File" {
                // Marks the end of a hunk; it names no file.
            } else if let Some(raw) = file_header(untrimmed) {
                // Check before trimming: readers trim different characters.
                if let Some(c) = raw.chars().find(|&c| hidden(c)) {
                    return Err(format!(
                        "line {number}: the path holds the invisible or control character U+{:04X}; \
                         write the path without it",
                        u32::from(c)
                    ));
                }
                let path = raw.trim();
                if path.is_empty() {
                    return Err(format!("line {number}: `{line}` names no file"));
                }
                files.push(path.to_string());
            } else {
                return Err(format!("line {number}: unknown header `{line}`"));
            }
        } else if looks_like_header(line) {
            return Err(format!(
                "line {number}: `{}` reads as a header after its leading blanks; \
                 start a header in the first column. A file line that starts with `***` and a \
                 header word cannot be sent as a context line: send it as a remove-and-add \
                 pair, a `-` line and then a `+` line, or change the file with the edit tool",
                line.escape_debug()
            ));
        } else if line.is_empty() || line.starts_with(['+', '-', ' ']) || line.starts_with("@@") {
            // Content of a file, or the start of a hunk.
        } else {
            return Err(format!(
                "line {number}: `{line}` is neither a header nor content"
            ));
        }
    }
    if !ended {
        return Err("the patch must end with the line `*** End Patch`".into());
    }
    Ok(files)
}

/// The text after an `Add File:`, `Update File:`, `Delete File:` or `Move to:`
/// header, untrimmed. `None` when the header is another kind.
fn file_header(header: &str) -> Option<&str> {
    ["Add File:", "Update File:", "Delete File:", "Move to:"]
        .iter()
        .find_map(|kind| header.strip_prefix(kind))
}

/// The words that follow `***` in a header line, in lower case.
const HEADER_WORDS: [&str; 7] = [
    "begin patch",
    "end patch",
    "end of file",
    "add file:",
    "update file:",
    "delete file:",
    "move to:",
];

/// Whether a line that is not a header in the first column becomes one when a
/// reader trims leading blanks and invisible characters, or reads `***` and the
/// header words without the space or in another letter case.
fn looks_like_header(line: &str) -> bool {
    let trimmed = line.trim_start_matches(|c: char| c.is_whitespace() || hidden(c));
    let Some(rest) = trimmed.strip_prefix("***") else {
        return false;
    };
    let rest = rest
        .trim_start_matches(|c: char| c.is_whitespace() || hidden(c))
        .to_lowercase();
    HEADER_WORDS.iter().any(|word| rest.starts_with(word))
}

/// A control character, or a character that takes no space: zero-width
/// spaces and joiners, the byte-order mark, and direction and other
/// invisible format marks.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{17B4}'
                | '\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFF8}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}
