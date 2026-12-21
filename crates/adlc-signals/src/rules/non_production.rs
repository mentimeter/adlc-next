//! Paths and edits that change no behavior by rule, or that only the judge can decide (contract
//! §5, "Paths that change no behavior").
use crate::{FileChange, RepoRules};
use serde_json::Value;

/// The data of the `storybook` pack. Its `stories` list holds the default story globs.
const STORYBOOK: &str = include_str!("../../../adlc-review/rule-packs/storybook.json");
// `TEST_SUPPORT`: the `testSupport` globs of every built-in pack, from `build.rs`.
include!(concat!(env!("OUT_DIR"), "/test_support.rs"));
/// Image types whose bytes hold no code that a program runs.
const IMAGES: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "ico", "avif"];

fn strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}

/// The story globs of one config: `packs.storybook.stories`, or the pack defaults, when
/// `packs.use` names `storybook`. Otherwise, or for a shape that the pack refuses, none.
pub(crate) fn stories(config: Option<&Value>) -> Vec<String> {
    let Some(packs) = config.and_then(|config| config.get("packs")) else {
        return vec![];
    };
    let on = packs["use"]
        .as_array()
        .is_some_and(|ids| ids.iter().any(|id| id == "storybook"));
    if !on {
        return vec![];
    }
    match packs["storybook"].get("stories") {
        None => serde_json::from_str::<Value>(STORYBOOK)
            .ok()
            .and_then(|data| strings(&data["stories"]))
            .unwrap_or_default(),
        Some(list) => strings(list).unwrap_or_default(),
    }
}

/// Whether `path` is under a `.storybook` folder, which holds Storybook config.
pub(crate) fn storybook_config(path: &str) -> bool {
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    parts
        .iter()
        .any(|part| part.eq_ignore_ascii_case(".storybook"))
}

/// Whether `path` is a test support file of a built-in pack, such as a mock or the test setup
/// file: code that only tests run. The broad e2e glob does not cover test configuration, but
/// a more specific support glob still can, such as a fixture of a config file.
pub fn test_support(path: &str) -> bool {
    TEST_SUPPORT.iter().any(|glob| {
        (*glob != "**/e2e/**" || !super::test_setup::config_path(path))
            && adlc_paths::glob::matches(glob, path)
    })
}

/// Whether `path` is no production code by its path: a story, a test support file or a path
/// that the repository lists under `signals.behavior-change.nonProduction`, or a verification
/// file of a pack practice.
pub fn non_production(path: &str, repo: &RepoRules) -> bool {
    repo.is_story(path)
        || test_support(path)
        || repo.is_listed_non_production(path)
        || repo.is_verification(path)
}

/// Whether either side of the change is a symbolic link.
fn link(file: &FileChange) -> bool {
    file.symlink_changed || file.old_link || file.new_link
}

/// Whether a modified file only changes which paths a formatter or a linter skips: a file that the
/// `ignoreLists` globs of a built-in pack match, or the `ignorePatterns` list of a JSON config that
/// its `ignorePatternConfigs` globs match (contract §5, "Paths that change no behavior"). Any other
/// change to the config still counts.
pub(crate) fn ignore_list_only(file: &FileChange) -> bool {
    let matches = |globs: &[&str]| {
        globs
            .iter()
            .any(|glob| adlc_paths::glob::matches(glob, &file.path))
    };
    if file.status != crate::Status::Modified || file.binary || link(file) {
        return false;
    }
    if matches(IGNORE_LISTS) {
        return true;
    }
    if !matches(IGNORE_PATTERN_CONFIGS) {
        return false;
    }
    let without = |text: Option<&str>| {
        let mut value: Value = serde_json::from_str(text?).ok()?;
        let object = value.as_object_mut()?;
        let patterns = object.remove("ignorePatterns");
        if patterns.is_some_and(|list| strings(&list).is_none()) {
            return None;
        }
        Some(value)
    };
    match (without(file.old.as_deref()), without(file.new.as_deref())) {
        (Some(old), Some(new)) => old == new,
        _ => false,
    }
}

/// The `testFiles` globs and markers of each built-in pack whose `testFiles` match `path`.
fn test_packs(path: &str) -> Vec<&'static (&'static [&'static str], &'static [&'static str])> {
    TEST_FILES
        .iter()
        .filter(|(globs, _)| {
            globs
                .iter()
                .any(|glob| adlc_paths::glob::matches(glob, path))
        })
        .collect()
}

/// Whether a built-in pack's `testFiles` match `path`.
pub(crate) fn test_file(path: &str) -> bool {
    !test_packs(path).is_empty()
}

/// Whether a change to a pack test file only changes tests: the file stays, and no line that the
/// change adds holds a focus or skip marker of a pack whose `testFiles` match the path. A deleted
/// or renamed test, or a new skip, still counts (contract §5, "Paths that change no behavior").
pub(crate) fn test_only(file: &FileChange, added: &str) -> bool {
    let packs = test_packs(&file.path);
    !packs.is_empty()
        && matches!(file.status, crate::Status::Added | crate::Status::Modified)
        && !file.binary
        && !link(file)
        && packs.iter().all(|(_, markers)| {
            let markers: Vec<String> = markers.iter().map(|m| (*m).to_owned()).collect();
            adlc_paths::focus_markers::find(added, &markers).is_none()
        })
}

fn extension(path: &str) -> Option<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map(|(_, ext)| ext.to_ascii_lowercase())
}

/// Whether the text of an SVG file can run code: a script element, an event handler attribute,
/// a `javascript:` link or embedded HTML. Text that is not there counts as code.
fn svg_runs_code(text: Option<&str>) -> bool {
    let Some(text) = text else {
        return false;
    };
    let lower = text.to_ascii_lowercase();
    if [
        "<script",
        "javascript:",
        "<foreignobject",
        "<iframe",
        "<embed",
        "<object",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return true;
    }
    // An event handler attribute: `on`, then letters, then `=`, not inside a longer word.
    let bytes = lower.as_bytes();
    bytes.windows(2).enumerate().any(|(index, pair)| {
        pair == b"on"
            && index
                .checked_sub(1)
                .is_none_or(|before| !bytes[before].is_ascii_alphanumeric())
            && {
                let rest = &bytes[index + 2..];
                let letters = rest.iter().take_while(|b| b.is_ascii_alphabetic()).count();
                letters > 0
                    && rest[letters..]
                        .iter()
                        .find(|b| !b.is_ascii_whitespace())
                        .is_some_and(|b| *b == b'=')
            }
    })
}

/// Whether the change swaps an image asset: an image type, or an SVG file whose two sides
/// cannot run code. Links and mode changes do not count. Each path of a rename must be an asset.
pub(crate) fn image_asset(file: &FileChange) -> bool {
    if file.old_link || file.new_link || file.symlink_changed || file.mode_changed {
        return false;
    }
    let paths = || std::iter::once(file.path.as_str()).chain(file.status.renamed_from());
    if paths().all(|path| extension(path).is_some_and(|ext| IMAGES.contains(&ext.as_str()))) {
        return true;
    }
    paths().all(|path| extension(path).as_deref() == Some("svg"))
        && !file.binary
        && !svg_runs_code(file.old.as_deref())
        && !svg_runs_code(file.new.as_deref())
}

/// Whether the change touches an SVG file whose text can run code on either side. Such a file
/// is code, so it raises `behavior-change` by rule.
pub(crate) fn svg_with_code(file: &FileChange) -> bool {
    std::iter::once(file.path.as_str())
        .chain(file.status.renamed_from())
        .any(|path| extension(path).as_deref() == Some("svg"))
        && (svg_runs_code(file.old.as_deref()) || svg_runs_code(file.new.as_deref()))
}

/// Whether `path` is a YAML file.
pub(crate) fn yaml(path: &str) -> bool {
    extension(path).is_some_and(|ext| ext == "yaml" || ext == "yml")
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// The column where a block scalar header's content must be deeper than, when `line` is one:
/// a key or sequence entry whose value is `|` or `>`, with optional indicators and comment.
fn block_header(line: &str) -> Option<usize> {
    let mut column = indent(line);
    let mut rest = &line[column..];
    while let Some(after) = rest.strip_prefix("- ") {
        let skipped = after.len() - after.trim_start_matches(' ').len();
        column += 2 + skipped;
        rest = &after[skipped..];
    }
    let value = match rest.find(": ") {
        Some(at) => &rest[at + 2..],
        None => rest,
    };
    let value = value.trim();
    let (indicator, tail) = value.split_at(value.chars().next().map_or(0, char::len_utf8));
    if indicator != "|" && indicator != ">" {
        return None;
    }
    let flags = tail
        .chars()
        .take_while(|c| *c == '-' || *c == '+' || c.is_ascii_digit())
        .count();
    let tail = tail[flags..].trim_start();
    (flags <= 2 && (tail.is_empty() || tail.starts_with('#'))).then_some(column)
}

/// The text without the content of its block scalars. Header lines stay, so a change to an
/// indicator or a key still shows. A content line is deeper than the header's key.
pub(crate) fn without_block_text(text: &str) -> String {
    let mut out = String::new();
    let mut block: Option<usize> = None;
    for line in text.split('\n') {
        if let Some(column) = block
            && (line.trim().is_empty() || (indent(line) > column && !line.starts_with('\t')))
        {
            continue;
        }
        block = block_header(line);
        out.push_str(line);
        out.push('\n');
    }
    out
}
