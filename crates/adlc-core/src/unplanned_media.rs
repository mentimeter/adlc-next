//! Image and recording files that a run adds without the plan naming them (contract §6,
//! "`build`", "The core checks").
//!
//! A run saves no evidence files, such as screenshots or screen recordings. The core's own run
//! records are the only records of a run. A plan names a product image, such as an icon, under
//! `### Changes` or as an exact path in the ticket's `scope`. `build` refuses any other changed
//! image or recording file in the worktree.

use crate::steps::{CheckCtx, Outcome};
use serde_json::Value;

/// The file name endings of image and recording files, in lower case.
const MEDIA: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".tif", ".tiff", ".avif", ".heic", ".mp4",
    ".mov", ".webm", ".mkv", ".avi",
];

/// Whether `path` names an image or recording file.
fn media(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    MEDIA.iter().any(|end| lower.ends_with(end))
}

/// Whether `path` is one of `named`, or lies in a named folder.
fn named_by(named: &[String], path: &str) -> bool {
    named.iter().any(|entry| {
        let entry = entry.trim_end_matches('/');
        !entry.is_empty()
            && (path == entry
                || path
                    .strip_prefix(entry)
                    .is_some_and(|rest| rest.starts_with('/')))
    })
}

/// The paths that the plan names: the `### Changes` paths of the spec and the exact `scope`
/// entries of the ticket. A glob such as `src/**` names no file.
fn planned_paths(ctx: &CheckCtx) -> Vec<String> {
    let change = ctx.top.join(".adlc/changes").join(ctx.folder);
    let mut named: Vec<String> = std::fs::read_to_string(change.join("spec.md"))
        .ok()
        .and_then(|text| adlc_ticket::spec::parse(&text).ok())
        .map(|spec| {
            spec.changed_files()
                .into_iter()
                .map(|(_, path)| path)
                .collect()
        })
        .unwrap_or_default();
    let ticket = std::fs::read_to_string(ctx.state_dir.join("ticket-sealed.json"))
        .or_else(|_| std::fs::read_to_string(change.join("ticket.json")))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    if let Some(scope) = ticket
        .as_ref()
        .and_then(|ticket| ticket["scope"].as_array())
    {
        named.extend(
            scope
                .iter()
                .filter_map(Value::as_str)
                .filter(|entry| !entry.contains(['*', '?', '[', '{']))
                .map(str::to_owned),
        );
    }
    named
}

/// The refusal of `build` when the run changed image or recording files that the plan does
/// not name. `None` when there are none, or when the run base cannot be read: the other
/// checks of the step name that problem.
pub(crate) fn refusal(ctx: &CheckCtx) -> Option<Outcome> {
    let base = adlc_packs::changes::base(ctx.state_dir).ok()?;
    let changed = adlc_packs::changes::changed_files_in(ctx.top, ctx.state_dir, &base).ok()?;
    let named = planned_paths(ctx);
    let files: Vec<String> = changed
        .into_iter()
        .filter(|path| media(path) && ctx.top.join(path).is_file() && !named_by(&named, path))
        .collect();
    if files.is_empty() {
        return None;
    }
    let list = files
        .iter()
        .map(|path| format!("`{path}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let paths = files
        .iter()
        .map(|path| crate::planning::quote_path(path))
        .collect::<Vec<_>>()
        .join(" ");
    Some(Outcome::NotReady {
        message: format!(
            "The run changed image or recording files that the plan does not name: {list}. A run saves no evidence files, such as screenshots or recordings."
        ),
        next: format!(
            "Remove them with `git rm -- {paths}` (delete an uncommitted file instead), commit, then call done. Report what a browser check showed in your done report instead."
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_files_count_only_when_the_plan_does_not_name_them() {
        let named = vec!["public/icons/".to_string(), "docs/logo.png".to_string()];
        // Path, whether it is an image or recording, whether the plan names it.
        for (path, is_media, is_named) in [
            (".omo/evidence/run/touch.png", true, false),
            ("evidence/run.MOV", true, false),
            ("public/icons/new.png", true, true),
            ("docs/logo.png", true, true),
            ("docs/logo.png.txt", false, false),
            ("public/iconsx/new.png", true, false),
            ("src/app.ts", false, false),
            ("assets/diagram.svg", false, false),
        ] {
            assert_eq!(media(path), is_media, "{path}");
            assert_eq!(named_by(&named, path), is_named, "{path}");
        }
    }
}
