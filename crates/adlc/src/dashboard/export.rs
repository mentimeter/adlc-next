//! Export of a run's session to a JSON file, for the live view's `s` key.
use super::Row;
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

/// The most characters of the session title in a file name.
const SLUG_MOST: usize = 32;

/// The file name part of a session title: without `√`, `[ADLC]`, `·` and `#`, in lower case,
/// with each run of other characters than letters and digits made one `-`, and cut to
/// [`SLUG_MOST`] characters at a word boundary.
pub fn slug(title: &str) -> String {
    let title = title
        .replace("[ADLC]", " ")
        .replace(['√', '·', '#'], " ")
        .to_lowercase();
    let mut slug = String::new();
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.len() <= SLUG_MOST {
        return slug.into();
    }
    let cut = if slug.as_bytes()[SLUG_MOST] == b'-' {
        SLUG_MOST
    } else {
        slug[..SLUG_MOST].rfind('-').unwrap_or(SLUG_MOST)
    };
    slug[..cut].into()
}

/// The local time as `MMdd-HHmm`, for a file name.
pub fn stamp_now() -> String {
    let time = jiff::Timestamp::now();
    let now = crate::build_info::local_zone()
        .to_offset_info(time)
        .offset()
        .to_datetime(time);
    format!(
        "{:02}{:02}-{:02}{:02}",
        now.month(),
        now.day(),
        now.hour(),
        now.minute()
    )
}

/// The default file name of a run's export: `adlc-<slug>-<stamp>.json`, or
/// `adlc-<run>-<stamp>.json` when the title gives no slug.
pub fn file_name(title: Option<&str>, run: &str, stamp: &str) -> String {
    let part = title
        .map(slug)
        .filter(|slug| !slug.is_empty())
        .unwrap_or_else(|| run.to_lowercase());
    format!("adlc-{part}-{stamp}.json")
}

/// `name` in `folder`, or the first of `<stem>-2.json`, `<stem>-3.json` and on that no file
/// has.
pub fn free_path(folder: &Path, name: &str) -> PathBuf {
    let first = folder.join(name);
    if std::fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let stem = name.strip_suffix(".json").unwrap_or(name);
    (2..)
        .map(|n| folder.join(format!("{stem}-{n}.json")))
        .find(|path| std::fs::symlink_metadata(path).is_err())
        .expect("a free name")
}

/// The home folder, when known.
pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
}

/// The path that the owner typed: `~` and a leading `~/` stand for `home`. A relative path
/// counts from `home` too, since the live view has no folder of its own to show.
pub fn typed_path(text: &str, home: Option<&Path>) -> Option<PathBuf> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text == "~" {
        return home.map(Path::to_path_buf);
    }
    if let Some(rest) = text.strip_prefix("~/") {
        return home.map(|home| home.join(rest));
    }
    let path = PathBuf::from(text);
    if path.is_absolute() {
        Some(path)
    } else {
        home.map(|home| home.join(path))
    }
}

/// `path` with `home` shown as `~`.
pub fn shown_path(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.to_string_lossy()),
        None => path.to_string_lossy().into_owned(),
    }
}

/// A folder text that ends with `/`, as the prompt shows it.
pub fn folder_text(folder: &Path, home: Option<&Path>) -> String {
    let text = shown_path(folder, home);
    if text.ends_with('/') {
        text
    } else {
        format!("{text}/")
    }
}

/// A size such as `412 KB` or `1.1 MB`.
pub fn size_text(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Whether the dashboard can export `row`: it has a session.
pub fn exportable(row: &Row) -> bool {
    !row.session.open.trim().is_empty()
}

/// The export of `row`: the run's dashboard row and its session. An OpenCode session comes
/// from the OpenCode server, with all its messages. A Claude Code session comes from its
/// transcript, one value per line.
pub fn content(row: &Row) -> Result<Value, String> {
    let session = if row.harness == Some(crate::claude_code::HARNESS) {
        let session = super::claude_code::session(&row.session.open);
        let transcript = crate::launch_env::recorded_transcript(&row.common_dir, session)
            .map_err(|_| "The session has no recorded transcript.".to_owned())?;
        crate::claude_code::transcript::check_path(&transcript, session)?;
        let meta = std::fs::symlink_metadata(&transcript)
            .map_err(|error| format!("Cannot read the transcript: {error}."))?;
        if !meta.file_type().is_file()
            || meta.len() > crate::claude_code::transcript::MAX_TRANSCRIPT_BYTES
        {
            return Err("The transcript is not a regular file of a readable size.".into());
        }
        let text = std::fs::read_to_string(&transcript)
            .map_err(|error| format!("Cannot read the transcript: {error}."))?;
        let lines: Vec<Value> = text
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        json!({"id": session, "transcript": lines})
    } else {
        let mut server = super::opencode::server()
            .ok_or("No OpenCode server answers. Start OpenCode, then export again.".to_owned())?;
        server.export(&row.session.open)?
    };
    Ok(json!({
        "adlcExport": 1,
        "run": row,
        "harness": row.harness,
        "session": session,
    }))
}

/// Write `value` to `path` and return its size. Without `overwrite`, an existing file is
/// kept and the write fails.
pub fn write(path: &Path, value: &Value, overwrite: bool) -> Result<u64, String> {
    let text = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    if overwrite {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    let mut file = options
        .open(path)
        .map_err(|error| format!("Cannot write {}: {error}.", path.display()))?;
    file.write_all(&text)
        .and_then(|()| file.write_all(b"\n"))
        .map_err(|error| format!("Cannot write {}: {error}.", path.display()))?;
    Ok(text.len() as u64 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_comes_from_the_session_title_and_the_time() {
        // (title, file name at stamp 1224-0817)
        for (title, name) in [
            (
                Some("PR #42 · Add a dark mode toggle to the settings page"),
                "adlc-pr-42-add-a-dark-mode-toggle-to-1224-0817.json",
            ),
            (
                Some("√ PR #7 · [ADLC] #6 · Keep the cache out of the build"),
                "adlc-pr-7-6-keep-the-cache-out-of-the-1224-0817.json",
            ),
            (Some("[ADLC] Notes"), "adlc-notes-1224-0817.json"),
            (
                Some("Averyveryveryveryverylongwordwithoutanybreaksatall"),
                "adlc-averyveryveryveryverylongwordwit-1224-0817.json",
            ),
            (Some(" √ · # "), "adlc-t-1-1224-0817.json"),
            (None, "adlc-t-1-1224-0817.json"),
        ] {
            assert_eq!(file_name(title, "T-1", "1224-0817"), name, "{title:?}");
        }
        let stamp = stamp_now();
        assert_eq!(stamp.len(), "1224-0817".len(), "{stamp}");
    }

    #[test]
    fn typed_paths_count_from_home() {
        let home = Path::new("/home/owner");
        // (typed, path)
        for (typed, path) in [
            ("~", Some("/home/owner")),
            ("~/out/a.json", Some("/home/owner/out/a.json")),
            ("out/a.json", Some("/home/owner/out/a.json")),
            ("/tmp/a.json", Some("/tmp/a.json")),
            ("  ", None),
        ] {
            assert_eq!(
                typed_path(typed, Some(home)),
                path.map(PathBuf::from),
                "{typed}"
            );
        }
        assert_eq!(shown_path(Path::new("/home/owner/a"), Some(home)), "~/a");
        assert_eq!(folder_text(home, Some(home)), "~/");
        assert_eq!(size_text(412 * 1024), "412 KB");
        assert_eq!(size_text(1_153_434), "1.1 MB");
    }
}
