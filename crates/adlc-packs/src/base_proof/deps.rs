//! Copies of the checkout's installed Node dependencies into a base export.
//!
//! The export gets a real copy, never a link back into the checkout, so a test
//! command that writes into `node_modules` (a cache, for example) changes only
//! the export.
use crate::PackError;
use std::path::{Component, Path, PathBuf};

const FOLDER: &str = "node_modules";

/// The `node_modules` folder next to each `package.json` of the base, as a path
/// relative to the repository root. A folder that the base tracks is skipped:
/// the export already holds its committed content.
fn folders<'a>(base: impl Iterator<Item = &'a String> + Clone) -> Vec<String> {
    let mut sorted: Vec<&str> = base.clone().map(String::as_str).collect();
    sorted.sort_unstable();
    let tracked = |folder: &str| {
        // Sorted paths under `folder/` are next to each other, so the first one at or
        // after `folder/` tells whether there is any.
        let inside = format!("{folder}/");
        sorted.binary_search(&folder).is_ok()
            || sorted[sorted.partition_point(|path| *path < inside.as_str())..]
                .first()
                .is_some_and(|path| path.starts_with(&inside))
    };
    let mut folders = Vec::new();
    for path in base {
        let Some(dir) = path
            .strip_suffix("package.json")
            .filter(|dir| dir.is_empty() || dir.ends_with('/'))
        else {
            continue;
        };
        if dir.split('/').any(|part| part == FOLDER) {
            continue;
        }
        let folder = format!("{dir}{FOLDER}");
        if !tracked(&folder) && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders
}

/// The folder that holds `folder`, as the reader would type it in a shell.
fn package_dir(folder: &str) -> &str {
    match folder
        .strip_suffix(FOLDER)
        .map(|dir| dir.trim_end_matches('/'))
    {
        Some("") | None => ".",
        Some(dir) => dir,
    }
}

/// Package folders of the base whose dependencies are not installed in the checkout.
pub(super) fn missing<'a>(
    checkout: &Path,
    base: impl Iterator<Item = &'a String> + Clone,
) -> Vec<String> {
    folders(base)
        .iter()
        .filter(|folder| {
            std::fs::symlink_metadata(checkout.join(folder))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        })
        .map(|folder| package_dir(folder).to_owned())
        .collect()
}

/// Copy each installed `node_modules` folder of the checkout into the export at
/// `tree`. Read only for the checkout. Refuses a dependency link that could lead
/// out of the export.
pub(super) fn copy<'a>(
    checkout: &Path,
    tree: &Path,
    base: impl Iterator<Item = &'a String> + Clone,
) -> Result<(), PackError> {
    for folder in folders(base) {
        let source = checkout.join(&folder);
        let mut prefix = PathBuf::new();
        let mut found = true;
        for part in folder.split('/') {
            prefix.push(part);
            match std::fs::symlink_metadata(checkout.join(&prefix)) {
                Ok(meta) if meta.is_symlink() => {
                    return Err(refusal(
                        format!(
                            "The dependency folder `{folder}` in the checkout is a symlink or has a symlinked parent, so base-proof cannot copy it into the base export."
                        ),
                        &folder,
                    ));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    found = false;
                    break;
                }
                Err(e) => {
                    return Err(refusal(
                        format!("Cannot inspect the dependency folder `{folder}`: {e}."),
                        &folder,
                    ));
                }
            }
        }
        if !found || !source.is_dir() {
            continue;
        }
        super::tree::no_links(tree, &folder)?;
        let mut links = Vec::new();
        copy_dir(
            &source,
            &tree.join(&folder),
            tree,
            &folder,
            &folder,
            &mut links,
        )?;
        for (link, shown) in links {
            if !resolves_inside(tree, &link) {
                return Err(outside(&shown, &folder));
            }
        }
    }
    Ok(())
}

fn copy_dir(
    source: &Path,
    target: &Path,
    tree: &Path,
    folder: &str,
    shown: &str,
    links: &mut Vec<(PathBuf, String)>,
) -> Result<(), PackError> {
    std::fs::create_dir(target).map_err(|e| io(shown, e))?;
    for entry in std::fs::read_dir(source).map_err(|e| io(shown, e))? {
        let entry = entry.map_err(|e| io(shown, e))?;
        let name = entry.file_name();
        let Some(text) = name.to_str() else {
            return Err(refusal(
                format!("The dependency folder `{shown}` holds a path that is not UTF-8."),
                folder,
            ));
        };
        let shown = format!("{shown}/{text}");
        let kind = entry.file_type().map_err(|e| io(&shown, e))?;
        let to = target.join(&name);
        if kind.is_symlink() {
            copy_link(&entry.path(), &to, tree, &shown, folder)?;
            links.push((to, shown));
        } else if kind.is_dir() {
            copy_dir(&entry.path(), &to, tree, folder, &shown, links)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &to).map_err(|e| io(&shown, e))?;
        } else {
            return Err(refusal(
                format!(
                    "The dependency `{shown}` is not a regular file, folder or symlink, so base-proof cannot copy it."
                ),
                folder,
            ));
        }
    }
    Ok(())
}

/// A relative link that stays inside the export keeps the same meaning there.
fn copy_link(
    source: &Path,
    target: &Path,
    tree: &Path,
    shown: &str,
    folder: &str,
) -> Result<(), PackError> {
    let link = std::fs::read_link(source).map_err(|e| io(shown, e))?;
    let parent = target
        .parent()
        .and_then(|parent| parent.strip_prefix(tree).ok())
        .ok_or_else(|| outside(shown, folder))?;
    let mut depth = parent.components().count();
    for part in link.components() {
        match part {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir if depth > 0 => depth -= 1,
            _ => return Err(outside(shown, folder)),
        }
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&link, target).map_err(|e| io(shown, e))
    }
    #[cfg(not(unix))]
    {
        let _ = target;
        Err(refusal(
            format!(
                "The dependency `{shown}` is a link; base-proof copies dependency links only on Unix hosts."
            ),
            folder,
        ))
    }
}

/// The nearest existing ancestor of the link's target must be inside the export.
/// So a chain of links cannot lead out, and a write through the link stays in it.
fn resolves_inside(tree: &Path, link: &Path) -> bool {
    let Ok(root) = tree.canonicalize() else {
        return false;
    };
    let Ok(target) = std::fs::read_link(link) else {
        return false;
    };
    let mut path = link.parent().unwrap_or(tree).join(target);
    loop {
        if let Ok(real) = path.canonicalize() {
            return real.starts_with(&root);
        }
        if !path.pop() {
            return false;
        }
    }
}

fn outside(shown: &str, folder: &str) -> PackError {
    refusal(
        format!(
            "The dependency link `{shown}` points outside the repository, so base-proof cannot copy it into the base export without reaching the checkout."
        ),
        folder,
    )
}

fn io(shown: &str, e: std::io::Error) -> PackError {
    PackError::new(
        format!("Cannot copy the dependency `{shown}` into the base export: {e}."),
        "Free space in the temporary folder or fix the file's permissions, then call done.",
    )
}

fn refusal(message: String, folder: &str) -> PackError {
    let dir = package_dir(folder);
    PackError::new(
        message,
        format!(
            "Reinstall the dependencies as a real folder with links only inside the repository (for example, run `npm ci` in `{dir}`), then call done."
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::{folders, package_dir};

    #[test]
    fn folders_sit_next_to_untracked_package_files() {
        let base: Vec<String> = [
            "package.json",
            "apps/web/package.json",
            "apps/web/src/index.ts",
            "vendor/package.json",
            "vendor/node_modules/kept/index.js",
            "vendor/node_modules/tracked/package.json",
            "docs/not-package.json",
        ]
        .map(String::from)
        .into();
        assert_eq!(
            folders(base.iter()),
            ["node_modules", "apps/web/node_modules"]
        );
        assert_eq!(package_dir("node_modules"), ".");
        assert_eq!(package_dir("apps/web/node_modules"), "apps/web");
    }
}
