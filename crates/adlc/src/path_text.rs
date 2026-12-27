//! The text form of paths in agent- and owner-facing text (contract §2, paths in text).
//!
//! A relative path uses `/` between its parts on every platform. An absolute path is a root in
//! platform form, then `/` and the part below the root. These functions change text only: never
//! use their result for file access, containment or matching.
//!
//! On platforms whose separator is `/`, each function returns the path that the caller would
//! otherwise show, byte for byte.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// The parts of a relative path joined by `/`. An absolute path, or a path with a drive or
/// root, comes back unchanged.
pub fn relative(path: &Path) -> PathBuf {
    if cfg!(windows) {
        slashed(path).unwrap_or_else(|| path.to_path_buf())
    } else {
        path.to_path_buf()
    }
}

/// `root` in platform form, then `/` and `rel` with `/` between its parts.
pub fn under(root: &Path, rel: &Path) -> PathBuf {
    if !cfg!(windows) || rel.as_os_str().is_empty() || verbatim(root) {
        return root.join(rel);
    }
    let Some(rel) = slashed(rel) else {
        return root.join(rel);
    };
    let mut text = root.as_os_str().to_owned();
    if !ends_with_separator(root) {
        text.push("/");
    }
    text.push(rel.as_os_str());
    PathBuf::from(text)
}

/// `path` as `root` in platform form, then `/` and the part of `path` below `root`. A path that
/// is not below `root` comes back unchanged.
pub fn below(root: &Path, path: &Path) -> PathBuf {
    if !cfg!(windows) {
        return path.to_path_buf();
    }
    match path.strip_prefix(root) {
        Ok(rel) => under(root, rel),
        Err(_) => path.to_path_buf(),
    }
}

/// A path in or at a run folder, `<Git common folder>/adlc-next/runs/<run>`. When the Git common
/// folder is named `.git`, the root is the folder that holds it, so the text reads
/// `<repository>/.git/adlc-next/runs/<run>/…`. Otherwise the root is the Git common folder. Any
/// other path comes back unchanged.
pub fn run_path(path: &Path) -> PathBuf {
    if !cfg!(windows) {
        return path.to_path_buf();
    }
    let Some(common) = path.ancestors().find_map(|dir| {
        let runs = dir.parent()?;
        let adlc = runs.parent()?;
        (runs.file_name()? == "runs" && adlc.file_name()? == "adlc-next")
            .then(|| adlc.parent())
            .flatten()
    }) else {
        return path.to_path_buf();
    };
    let root = match common.file_name() {
        Some(name) if name == ".git" => common.parent().unwrap_or(common),
        _ => common,
    };
    below(root, path)
}

/// `None` when the path has a drive or a root, so `/` would change what it names.
fn slashed(path: &Path) -> Option<PathBuf> {
    let mut text = OsString::new();
    for part in path.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => return None,
            Component::CurDir | Component::ParentDir | Component::Normal(_) => {
                if !text.is_empty() {
                    text.push("/");
                }
                text.push(part.as_os_str());
            }
        }
    }
    Some(PathBuf::from(text))
}

/// Windows reads `/` as a name character after a `\\?\` prefix, so such a root keeps `\`.
fn verbatim(root: &Path) -> bool {
    matches!(root.components().next(), Some(Component::Prefix(prefix)) if prefix.kind().is_verbatim())
}

fn ends_with_separator(root: &Path) -> bool {
    root.to_string_lossy().ends_with(['/', '\\'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_form_keeps_the_path_where_the_separator_is_a_slash() {
        if cfg!(windows) {
            return;
        }
        let repo = Path::new("/work/repo");
        let run = repo.join(".git/adlc-next/runs/T-1");
        assert_eq!(
            relative(Path::new(".adlc/changes/T-1/a/b.md")),
            Path::new(".adlc/changes/T-1/a/b.md")
        );
        assert_eq!(
            under(repo, Path::new("fish/completions")),
            repo.join("fish/completions")
        );
        assert_eq!(below(repo, &run), run);
        assert_eq!(run_path(&run.join("request.txt")), run.join("request.txt"));
        // Byte for byte, even where a component walk would tidy the text.
        assert_eq!(relative(Path::new("./a//b/")).as_os_str(), "./a//b/");
        assert_eq!(
            run_path(Path::new("/r/.git//adlc-next/runs/T-1/")).as_os_str(),
            "/r/.git//adlc-next/runs/T-1/"
        );
    }

    #[cfg(windows)]
    mod windows {
        use super::super::*;

        fn text(path: PathBuf) -> String {
            path.into_os_string().into_string().unwrap()
        }

        #[test]
        fn a_relative_path_uses_slashes() {
            assert_eq!(
                text(relative(Path::new(r".adlc\changes\T-1\a\b.md"))),
                ".adlc/changes/T-1/a/b.md"
            );
            assert_eq!(
                text(relative(Path::new(r".adlc/changes\T-1"))),
                ".adlc/changes/T-1"
            );
        }

        #[test]
        fn a_path_with_a_drive_or_root_keeps_its_form() {
            for path in [r"C:\repo\a", r"C:a\b", r"\a\b", r"\\server\share\a"] {
                assert_eq!(text(relative(Path::new(path))), path);
            }
        }

        #[test]
        fn the_root_keeps_its_form_and_the_part_below_uses_slashes() {
            let root = Path::new(r"D:\work\config");
            assert_eq!(
                text(under(root, Path::new(r"fish\completions\adlc-next.fish"))),
                r"D:\work\config/fish/completions/adlc-next.fish"
            );
            assert_eq!(text(under(Path::new(r"D:\"), Path::new(r"a\b"))), r"D:\a/b");
            assert_eq!(
                text(below(Path::new(r"D:\work"), Path::new(r"D:\work\a\b"))),
                r"D:\work/a/b"
            );
            assert_eq!(
                text(below(Path::new(r"D:\work"), Path::new(r"E:\a\b"))),
                r"E:\a\b"
            );
        }

        #[test]
        fn a_verbatim_root_keeps_backslashes() {
            let root = Path::new(r"\\?\D:\work");
            assert_eq!(text(under(root, Path::new(r"a\b"))), r"\\?\D:\work\a\b");
        }

        #[test]
        fn a_run_folder_path_starts_at_the_repository() {
            let file = Path::new(r"D:\work\repo\.git\adlc-next\runs\T-1\request.txt");
            assert_eq!(
                text(run_path(file)),
                r"D:\work\repo/.git/adlc-next/runs/T-1/request.txt"
            );
            let folder = Path::new(r"D:\work\bare.git\adlc-next\runs\T-1");
            assert_eq!(
                text(run_path(folder)),
                r"D:\work\bare.git/adlc-next/runs/T-1"
            );
            let other = Path::new(r"D:\work\repo\notes\T-1");
            assert_eq!(text(run_path(other)), r"D:\work\repo\notes\T-1");
        }
    }
}
