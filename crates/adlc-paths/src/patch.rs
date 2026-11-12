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
        if let Some(header) = line.strip_prefix("*** ") {
            let header = header.trim_end();
            if header == "End Patch" {
                ended = true;
            } else if header == "End of File" {
                // Marks the end of a hunk; it names no file.
            } else if let Some(path) = file_header(header) {
                if path.is_empty() {
                    return Err(format!("line {number}: `{line}` names no file"));
                }
                files.push(path.to_string());
            } else {
                return Err(format!("line {number}: unknown header `{line}`"));
            }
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

/// The path of an `Add File:`, `Update File:`, `Delete File:` or `Move to:`
/// header, trimmed. `None` when the header is another kind.
fn file_header(header: &str) -> Option<&str> {
    ["Add File:", "Update File:", "Delete File:", "Move to:"]
        .iter()
        .find_map(|kind| header.strip_prefix(kind))
        .map(str::trim)
}
