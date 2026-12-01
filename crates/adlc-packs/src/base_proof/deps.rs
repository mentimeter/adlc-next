//! Copies of the checkout's installed package dependencies into a base export.
//!
//! A pack names its dependency folder in `setup.dependencies`, next to the
//! `setup.packageFile` that marks a package. The export gets a real copy, never
//! a link back into the checkout, so a test command that writes into the
//! dependency folder (a cache, for example) changes only the export.
use crate::PackError;
use std::path::{Component, Path, PathBuf};

/// One pack's dependency layout.
#[derive(Clone, Copy)]
pub(super) struct Layout<'a> {
    pub(super) package_file: &'a str,
    pub(super) folder: &'a str,
    pub(super) fix: &'a str,
}

/// The layouts of the built-in packs that install dependencies in a package folder.
pub(super) fn layouts() -> Result<Vec<Layout<'static>>, PackError> {
    Ok(crate::manifest::builtin()?
        .iter()
        .filter_map(|pack| {
            let setup = pack.setup.as_ref()?;
            Some(Layout {
                package_file: setup.package_file.as_deref()?,
                folder: setup.dependencies.as_deref()?,
                fix: &setup.fix,
            })
        })
        .collect())
}

/// A dependency folder to copy, as a path relative to the repository root.
struct Folder<'a> {
    path: String,
    layout: Layout<'a>,
}

impl Folder<'_> {
    /// The package folder that holds this dependency folder, as a reader types it.
    fn package_dir(&self) -> &str {
        match self
            .path
            .strip_suffix(self.layout.folder)
            .map(|dir| dir.trim_end_matches('/'))
        {
            Some("") | None => ".",
            Some(dir) => dir,
        }
    }
}

/// The dependency folder next to each package file of the base. A folder that
/// the base tracks is skipped: the export already holds its committed content.
fn folders<'a, 'b>(
    layouts: &[Layout<'b>],
    base: impl Iterator<Item = &'a String> + Clone,
) -> Vec<Folder<'b>> {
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
    let mut folders: Vec<Folder> = Vec::new();
    for layout in layouts {
        for path in base.clone() {
            let Some(dir) = path
                .strip_suffix(layout.package_file)
                .filter(|dir| dir.is_empty() || dir.ends_with('/'))
            else {
                continue;
            };
            if dir.split('/').any(|part| part == layout.folder) {
                continue;
            }
            let folder = format!("{dir}{}", layout.folder);
            if !tracked(&folder) && !folders.iter().any(|f| f.path == folder) {
                folders.push(Folder {
                    path: folder,
                    layout: *layout,
                });
            }
        }
    }
    folders
}

/// The next action when Run A fails and a base package has no installed
/// dependencies in the checkout. `None` when every package has them.
pub(super) fn missing<'a>(
    checkout: &Path,
    base: impl Iterator<Item = &'a String> + Clone,
) -> Result<Option<(String, String)>, PackError> {
    let layouts = layouts()?;
    Ok(folders(&layouts, base)
        .into_iter()
        .find(|folder| {
            std::fs::symlink_metadata(checkout.join(&folder.path))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        })
        .map(|folder| {
            let dir = folder.package_dir();
            (
                format!(
                    " The checkout has no installed dependencies (`{}`) in `{dir}`, so the base export has none.",
                    folder.layout.folder
                ),
                format!(
                    "{} Do this in `{dir}` in the checkout, then call done.",
                    folder.layout.fix
                ),
            )
        }))
}

/// Copy each installed dependency folder of the checkout into the export at
/// `tree`. Read only for the checkout. Refuses a dependency link that could lead
/// out of the export.
pub(super) fn copy<'a>(
    checkout: &Path,
    tree: &Path,
    base: impl Iterator<Item = &'a String> + Clone,
) -> Result<(), PackError> {
    let layouts = layouts()?;
    for folder in folders(&layouts, base) {
        let source = checkout.join(&folder.path);
        let mut prefix = PathBuf::new();
        let mut found = true;
        for part in folder.path.split('/') {
            prefix.push(part);
            match std::fs::symlink_metadata(checkout.join(&prefix)) {
                Ok(meta) if meta.is_symlink() => {
                    return Err(refusal(
                        format!(
                            "The dependency folder `{}` in the checkout is a symlink or has a symlinked parent, so base-proof cannot copy it into the base export.",
                            folder.path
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
                        format!(
                            "Cannot inspect the dependency folder `{}`: {e}.",
                            folder.path
                        ),
                        &folder,
                    ));
                }
            }
        }
        if !found || !source.is_dir() {
            continue;
        }
        super::tree::no_links(tree, &folder.path)?;
        let mut links = Vec::new();
        let copy = Copy {
            tree,
            folder: &folder,
        };
        copy.dir(&source, &tree.join(&folder.path), &folder.path, &mut links)?;
        for (link, shown) in links {
            if !resolves_inside(tree, &link) {
                return Err(outside(&shown, &folder));
            }
        }
    }
    Ok(())
}

struct Copy<'a> {
    tree: &'a Path,
    folder: &'a Folder<'a>,
}

impl Copy<'_> {
    fn dir(
        &self,
        source: &Path,
        target: &Path,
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
                    self.folder,
                ));
            };
            let shown = format!("{shown}/{text}");
            let kind = entry.file_type().map_err(|e| io(&shown, e))?;
            let to = target.join(&name);
            if kind.is_symlink() {
                self.link(&entry.path(), &to, &shown)?;
                links.push((to, shown));
            } else if kind.is_dir() {
                self.dir(&entry.path(), &to, &shown, links)?;
            } else if kind.is_file() {
                std::fs::copy(entry.path(), &to).map_err(|e| io(&shown, e))?;
            } else {
                return Err(refusal(
                    format!(
                        "The dependency `{shown}` is not a regular file, folder or symlink, so base-proof cannot copy it."
                    ),
                    self.folder,
                ));
            }
        }
        Ok(())
    }

    /// A relative link that stays inside the export keeps the same meaning there.
    fn link(&self, source: &Path, target: &Path, shown: &str) -> Result<(), PackError> {
        let link = std::fs::read_link(source).map_err(|e| io(shown, e))?;
        let parent = target
            .parent()
            .and_then(|parent| parent.strip_prefix(self.tree).ok())
            .ok_or_else(|| outside(shown, self.folder))?;
        let mut depth = parent.components().count();
        for part in link.components() {
            match part {
                Component::Normal(_) => depth += 1,
                Component::CurDir => {}
                Component::ParentDir if depth > 0 => depth -= 1,
                _ => return Err(outside(shown, self.folder)),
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
                self.folder,
            ))
        }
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

fn outside(shown: &str, folder: &Folder) -> PackError {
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

fn refusal(message: String, folder: &Folder) -> PackError {
    PackError::new(
        message,
        format!(
            "{} Do this in `{}` in the checkout, so that `{}` is a real folder with links only inside the repository, then call done.",
            folder.layout.fix,
            folder.package_dir(),
            folder.path
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::{Layout, folders};

    #[test]
    fn folders_sit_next_to_untracked_package_files() {
        let layout = Layout {
            package_file: "pkg.toml",
            folder: "deps",
            fix: "Install them.",
        };
        let base: Vec<String> = [
            "pkg.toml",
            "apps/web/pkg.toml",
            "apps/web/src/main.txt",
            "vendor/pkg.toml",
            "vendor/deps/kept/main.txt",
            "vendor/deps/tracked/pkg.toml",
            "docs/not-pkg.toml",
        ]
        .map(String::from)
        .into();
        let found = folders(&[layout], base.iter());
        let paths: Vec<_> = found.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["deps", "apps/web/deps"]);
        let dirs: Vec<_> = found.iter().map(|f| f.package_dir()).collect();
        assert_eq!(dirs, [".", "apps/web"]);
    }
}
