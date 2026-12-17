//! Paths and edits that change no behavior by rule, or that only the judge can decide (contract
//! §5, "Paths that change no behavior").
use crate::{FileChange, RepoRules};
use adlc_paths::glob::any_match;
use serde_json::Value;
use std::sync::OnceLock;

/// The data of the `storybook` pack. Its `stories` list holds the default story globs.
const STORYBOOK: &str = include_str!("../../../adlc-review/rule-packs/storybook.json");
/// The manifest of the built-in TypeScript pack. Its `testSupport` list holds the globs of
/// files that only tests use, such as mocks.
const TYPESCRIPT: &str = include_str!("../../../../packs/typescript/pack.json");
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

fn test_support_globs() -> &'static [String] {
    static GLOBS: OnceLock<Vec<String>> = OnceLock::new();
    GLOBS.get_or_init(|| {
        serde_json::from_str::<Value>(TYPESCRIPT)
            .ok()
            .and_then(|pack| strings(&pack["testSupport"]))
            .unwrap_or_default()
    })
}

/// Whether `path` is a test support file of the TypeScript pack, such as a mock or the test
/// setup file: code that only tests run.
pub fn test_support(path: &str) -> bool {
    any_match(test_support_globs(), path)
}

/// Whether `path` is no production code by its path: a story or a test support file.
pub fn non_production(path: &str, repo: &RepoRules) -> bool {
    repo.is_story(path) || test_support(path)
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
