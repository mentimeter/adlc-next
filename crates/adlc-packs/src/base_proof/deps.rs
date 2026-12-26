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
    pub(super) pack: &'a crate::manifest::Pack,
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
                pack,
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

/// Whether the failed `command` belongs to `pack`: a part of the command starts with a program
/// that the pack's test runners name, such as `npm`, `pnpm exec`, `vitest` or `jest` for the
/// TypeScript pack, or its `output` holds a message that the pack's `setup.missing` names. A
/// Cargo command belongs to no pack that installs a dependency folder.
fn belongs(pack: &crate::manifest::Pack, command: &str, output: &str) -> bool {
    if pack.setup.as_ref().is_some_and(|setup| {
        setup
            .missing
            .iter()
            .any(|text| output.contains(text.as_str()))
    }) {
        return true;
    }
    let runners = &pack.test.runners;
    let programs: Vec<&str> = runners
        .prefixes
        .iter()
        .filter_map(|prefix| prefix.first())
        .chain(runners.forms.iter().filter_map(|form| form.words.first()))
        .map(String::as_str)
        .collect();
    let parts = crate::command::chain_parts(command).unwrap_or_else(|| vec![command.to_owned()]);
    parts.iter().any(|part| {
        adlc_ticket::program::words(part)
            .ok()
            .and_then(|words| {
                let word = words.into_iter().find(|word| !word.assignment_ok)?;
                let name = Path::new(&word.text).file_name()?.to_str()?.to_owned();
                Some(programs.contains(&name.as_str()))
            })
            .unwrap_or(false)
    })
}

/// The next action when Run A fails and a base package has no installed
/// dependencies in the checkout. `None` when every package has them, or when the failed
/// `command` and its `output` do not belong to the pack that owns the missing folder.
pub(super) fn missing<'a>(
    checkout: &Path,
    base: impl Iterator<Item = &'a String> + Clone,
    command: &str,
    output: &str,
) -> Result<Option<(String, String)>, PackError> {
    let layouts = layouts()?;
    Ok(folders(&layouts, base)
        .into_iter()
        .filter(|folder| belongs(folder.layout.pack, command, output))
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
/// out of the export. An absolute link to a path in the checkout becomes a
/// relative link to the same path in the export.
pub(super) fn copy<'a>(
    checkout: &Path,
    tree: &Path,
    base: impl Iterator<Item = &'a String> + Clone,
) -> Result<(), PackError> {
    let layouts = layouts()?;
    let folders = folders(&layouts, base);
    let checkout = Checkout::new(checkout);
    let mut links = Vec::new();
    for folder in &folders {
        let source = checkout.path.join(&folder.path);
        let mut prefix = PathBuf::new();
        let mut found = true;
        for part in folder.path.split('/') {
            prefix.push(part);
            match std::fs::symlink_metadata(checkout.path.join(&prefix)) {
                Ok(meta) if meta.is_symlink() => {
                    return Err(refusal(
                        format!(
                            "The dependency folder `{}` in the checkout is a symlink or has a symlinked parent, so base-proof cannot copy it into the base export.",
                            folder.path
                        ),
                        folder,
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
                        folder,
                    ));
                }
            }
        }
        if !found || !source.is_dir() {
            continue;
        }
        super::tree::no_links(tree, &folder.path)?;
        let copy = Copy {
            tree,
            checkout: &checkout,
            folder,
        };
        let target = tree.join(&folder.path);
        if clone_dir(&source, &target) {
            if let Err(error) = copy.fix_clone(&target, &folder.path, &mut links) {
                let _ = std::fs::remove_dir_all(&target);
                return Err(error);
            }
        } else {
            copy.dir(&source, &target, &folder.path, &mut links)?;
        }
    }
    // A link can lead into another dependency folder, so the links are checked
    // only when every folder is in the export.
    for link in links {
        if link.absolute {
            match resolve(tree, &link.path) {
                Some(Ok(())) => {}
                Some(Err(())) => return Err(outside(&link.shown, link.folder)),
                None => return Err(unresolved(&link.shown, link.folder)),
            }
        } else if !resolves_inside(tree, &link.path) {
            return Err(outside(&link.shown, link.folder));
        }
    }
    Ok(())
}

/// The checkout as the caller names it, and its real path. An absolute link can
/// name the checkout either way.
struct Checkout {
    path: PathBuf,
    real: Option<PathBuf>,
}

impl Checkout {
    fn new(path: &Path) -> Self {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let real = path.canonicalize().ok();
        Self { path, real }
    }

    /// The path in the repository that an absolute link target names, or `None`
    /// when the target is not in the checkout.
    fn inside(&self, target: &Path) -> Option<PathBuf> {
        let plain = target.components().all(|part| {
            matches!(
                part,
                Component::RootDir | Component::Normal(_) | Component::CurDir
            )
        });
        let roots = || std::iter::once(&self.path).chain(self.real.as_ref());
        if plain && let Some(rel) = roots().find_map(|root| target.strip_prefix(root).ok()) {
            return Some(rel.components().collect());
        }
        // A target with `..`, or one that names the checkout through another
        // link, counts only when its real path is in the checkout.
        let real = target.canonicalize().ok()?;
        let root = self.real.as_ref()?;
        real.strip_prefix(root).ok().map(Path::to_path_buf)
    }
}

/// A copied link, checked when every dependency folder is in the export.
struct Link<'a> {
    path: PathBuf,
    shown: String,
    absolute: bool,
    folder: &'a Folder<'a>,
}

/// A tool cache inside a dependency folder is never proof input and can be large. Dependency
/// folders themselves are never skipped.
fn skipped_cache(name: &str) -> bool {
    if name == ".vitest-cache" || name == ".next" {
        return true;
    }
    if crate::steps::dependency_dir_names()
        .iter()
        .any(|folder| folder == name)
    {
        return false;
    }
    adlc_pack_model::manifest::local_caches().contains(name)
}

/// Clone a dependency folder as a whole when the platform has a copy-on-write clone. On
/// macOS that is APFS `clonefile`; a failure falls back to the recursive copy.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn clone_dir(source: &Path, target: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    const CLONE_NOFOLLOW: u32 = 0x0001;
    // OS boundary: the standard library has no call for a copy-on-write directory clone.
    unsafe extern "C" {
        fn clonefile(
            source: *const std::ffi::c_char,
            target: *const std::ffi::c_char,
            flags: u32,
        ) -> std::ffi::c_int;
    }
    let (Ok(source), Ok(target)) = (
        CString::new(source.as_os_str().as_bytes()),
        CString::new(target.as_os_str().as_bytes()),
    ) else {
        return false;
    };
    // SAFETY: both pointers are valid NUL-terminated path strings for the call duration.
    // `clonefile` creates `target` and never modifies `source`.
    unsafe { clonefile(source.as_ptr(), target.as_ptr(), CLONE_NOFOLLOW) == 0 }
}

#[cfg(not(target_os = "macos"))]
fn clone_dir(_source: &Path, _target: &Path) -> bool {
    false
}

struct Copy<'a> {
    tree: &'a Path,
    checkout: &'a Checkout,
    folder: &'a Folder<'a>,
}

impl<'a> Copy<'a> {
    fn dir(
        &self,
        source: &Path,
        target: &Path,
        shown: &str,
        links: &mut Vec<Link<'a>>,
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
            if kind.is_dir() && skipped_cache(text) {
                continue;
            }
            let to = target.join(&name);
            if kind.is_symlink() {
                let absolute = self.link(&entry.path(), &to, &shown)?;
                links.push(Link {
                    path: to,
                    shown,
                    absolute,
                    folder: self.folder,
                });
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

    /// Applies the copy rules to a cloned dependency folder: removes tool caches and turns
    /// absolute links into relative ones. The clone lives in the export, never in the
    /// checkout, so fixing it cannot touch the source.
    fn fix_clone(
        &self,
        target: &Path,
        shown: &str,
        links: &mut Vec<Link<'a>>,
    ) -> Result<(), PackError> {
        for entry in std::fs::read_dir(target).map_err(|e| io(shown, e))? {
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
            let path = entry.path();
            if kind.is_dir() {
                if skipped_cache(text) {
                    std::fs::remove_dir_all(&path).map_err(|e| io(&shown, e))?;
                } else {
                    self.fix_clone(&path, &shown, links)?;
                }
            } else if kind.is_symlink() {
                let absolute = self.relink(&path, &shown)?;
                links.push(Link {
                    path,
                    shown,
                    absolute,
                    folder: self.folder,
                });
            } else if !kind.is_file() {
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

    /// Rewrites a cloned link in place: an absolute link to the checkout becomes relative to
    /// the export, and a relative link is checked to stay inside it. Returns whether the
    /// link was absolute.
    fn relink(&self, path: &Path, shown: &str) -> Result<bool, PackError> {
        let mut link = std::fs::read_link(path).map_err(|e| io(shown, e))?;
        let parent = path
            .parent()
            .and_then(|parent| parent.strip_prefix(self.tree).ok())
            .ok_or_else(|| outside(shown, self.folder))?;
        let absolute = link.is_absolute();
        if absolute {
            let inside = self
                .checkout
                .inside(&link)
                .ok_or_else(|| outside(shown, self.folder))?;
            link = relative(parent, &inside);
        }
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
            std::fs::remove_file(path).map_err(|e| io(shown, e))?;
            std::os::unix::fs::symlink(&link, path).map_err(|e| io(shown, e))?;
            Ok(absolute)
        }
        #[cfg(not(unix))]
        {
            let _ = (link, absolute);
            Err(refusal(
                format!(
                    "The dependency `{shown}` is a link; base-proof copies dependency links only on Unix hosts."
                ),
                self.folder,
            ))
        }
    }

    /// A relative link that stays inside the export keeps the same meaning there.
    /// An absolute link to a path in the checkout becomes a relative link to the
    /// same path in the export. Returns whether the link was absolute.
    fn link(&self, source: &Path, target: &Path, shown: &str) -> Result<bool, PackError> {
        let mut link = std::fs::read_link(source).map_err(|e| io(shown, e))?;
        let parent = target
            .parent()
            .and_then(|parent| parent.strip_prefix(self.tree).ok())
            .ok_or_else(|| outside(shown, self.folder))?;
        let absolute = link.is_absolute();
        if absolute {
            let inside = self
                .checkout
                .inside(&link)
                .ok_or_else(|| outside(shown, self.folder))?;
            link = relative(parent, &inside);
        }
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
            std::os::unix::fs::symlink(&link, target).map_err(|e| io(shown, e))?;
            Ok(absolute)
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

/// The relative link from the folder `from` to `to`, both relative to the export.
fn relative(from: &Path, to: &Path) -> PathBuf {
    let from: Vec<_> = from.components().collect();
    let to: Vec<_> = to.components().collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut link: PathBuf = std::iter::repeat_n(Component::ParentDir, from.len() - common)
        .chain(to[common..].iter().copied())
        .collect();
    if link.as_os_str().is_empty() {
        link.push(".");
    }
    link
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

/// A translated absolute link must resolve, through its whole chain, to a path
/// that exists in the export. `None` when it does not resolve: the target is
/// missing, or the chain is a cycle. `Some(Err)` when it resolves outside.
fn resolve(tree: &Path, link: &Path) -> Option<Result<(), ()>> {
    let root = tree.canonicalize().ok()?;
    let real = link.canonicalize().ok()?;
    Some(if real.starts_with(&root) {
        Ok(())
    } else {
        Err(())
    })
}

fn unresolved(shown: &str, folder: &Folder) -> PackError {
    refusal(
        format!(
            "The dependency link `{shown}` is absolute, and its target in the base export is missing or is a cycle of links, so base-proof cannot copy it."
        ),
        folder,
    )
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
    use super::{Layout, folders, missing};

    #[test]
    fn folders_sit_next_to_untracked_package_files() {
        let packs = crate::manifest::builtin().unwrap();
        let layout = Layout {
            pack: &packs[0],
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

    #[test]
    fn a_missing_dependency_folder_is_named_only_for_a_command_of_its_pack() {
        let base = ["Cargo.toml".to_owned(), "package.json".to_owned()];
        let checkout = std::path::Path::new("/nonexistent-checkout-of-a-test");
        // (command, output of the failed command, whether the folder is named)
        let rows = [
            (
                "cargo nextest run",
                "info: experimental features enabled",
                false,
            ),
            ("cargo nextest run", "Cannot find the file", false),
            ("npm test", "", true),
            ("npx vitest run", "", true),
            ("pnpm exec vitest run", "", true),
            ("./check", "Cannot find module 'dep'", true),
            ("./check", "exit 1", false),
        ];
        for (command, output, named) in rows {
            let found = missing(checkout, base.iter(), command, output).unwrap();
            assert_eq!(found.is_some(), named, "{command} / {output}");
        }
    }
}
