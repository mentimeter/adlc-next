//! The files of a pack folder that a practice's commands run (contract §11.2, "Practices",
//! "Files of the pack folder run from the run base").
//!
//! A `measure.command` or a `files.inventory` command may name a file of its own pack folder,
//! such as `node .adlc-packs/stories/check.mjs`. A branch could edit that file and loosen the
//! rules that judge it, so the core never runs the head's copy. It exports the run base's copy
//! of the pack folder to a folder outside the checkout and rewrites each word of the command
//! that names a path inside the pack folder to the exported file. Files outside the pack folder
//! stay repository code.
use crate::base_packs::read_folder;
use adlc_paths::quote::shell_quote;
use adlc_ticket::program::{self, Word};
use std::path::Path;

/// A word that names a path above the folder of its side, so that no lexical rule can say which
/// file it names.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Escapes(pub String);

/// `path` with its `.` and `..` components resolved lexically, as a `/`-separated relative path.
/// An absolute path must lie under `top`, the checkout, to name a file of the repository: any
/// other absolute path is not repository code and gives `Ok(None)`. A relative path that goes
/// above its folder gives [`Escapes`].
fn normalise(path: &str, top: &Path) -> Result<Option<String>, Escapes> {
    use std::path::{Component, PathBuf};
    let absolute = Path::new(path).is_absolute();
    let mut out = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !absolute {
                    return Err(Escapes(path.to_owned()));
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    let relative = if out.is_absolute() {
        let canonical = std::fs::canonicalize(top).ok();
        let stripped = out
            .strip_prefix(top)
            .ok()
            .or_else(|| canonical.as_deref().and_then(|c| out.strip_prefix(c).ok()));
        match stripped {
            Some(rest) => rest.to_path_buf(),
            None => return Ok(None),
        }
    } else {
        out
    };
    Ok(Some(
        relative
            .components()
            .filter_map(|c| match c {
                Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/"),
    ))
}

/// The path that `word` names inside the pack folder `dir`, without the folder: `""` for the
/// folder itself. A word may carry an option prefix up to `=`. Its path is resolved lexically
/// first, so `./`, `..` and an absolute path into the checkout name the same file as the plain
/// path does.
fn inside<'a>(dir: &str, word: &'a str, top: &Path) -> Result<Option<(&'a str, String)>, Escapes> {
    let (prefix, path) = match word.split_once('=') {
        Some((prefix, path)) if !prefix.is_empty() && !path.starts_with('=') => (prefix, path),
        _ => ("", word),
    };
    let Some(path) = normalise(path, top)? else {
        return Ok(None);
    };
    Ok(match path.strip_prefix(dir) {
        Some("") => Some((prefix, String::new())),
        Some(rest) => rest.strip_prefix('/').map(|rest| (prefix, rest.to_owned())),
        None => None,
    })
}

/// The text of a word, without the `NAME=` of a leading assignment.
fn value_of(word: &Word) -> String {
    match (word.assignment_ok, word.text.split_once('=')) {
        (true, Some((_, value))) => value.to_owned(),
        _ => word.text.clone(),
    }
}

fn words(command: &str) -> Vec<Word> {
    program::words(command).unwrap_or_default()
}

/// Whether a word of `command` names a path inside the pack folder `dir`. A word that goes above
/// its folder is an error: the core cannot tell which file it names, and a pack file may hide
/// behind it. A command with no pack folder to guard is never refused.
pub(crate) fn names_pack_path(command: &str, dir: &str, top: &Path) -> Result<bool, String> {
    if dir.is_empty() {
        return Ok(false);
    }
    let mut named = false;
    for word in words(command) {
        match inside(dir, &value_of(&word), top) {
            Ok(found) => named |= found.is_some(),
            Err(Escapes(path)) => {
                return Err(format!(
                    "The command has the word `{path}`, which goes above the folder of its side, so the core cannot tell whether it names a file of the pack folder `{dir}`. Write each path in the command inside the repository."
                ));
            }
        }
    }
    Ok(named)
}

/// Write the files of the pack folder at `base` to `into`, which must exist and be empty.
/// The files are read-only. The reason of a failure is one sentence for the owner.
pub(crate) fn export(top: &Path, base: &str, dir: &str, into: &Path) -> Result<(), String> {
    let files = read_folder(top, base, dir)
        .map_err(|e| {
            format!("The core could not read the pack folder `{dir}` of the run base: {e}")
        })?
        .map_err(|reason| {
            format!("The pack folder `{dir}` cannot be read from the run base: {reason}")
        })?;
    for (path, bytes) in files {
        let file = into.join(&path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("The core could not export the pack folder `{dir}`: {e}."))?;
        }
        std::fs::write(&file, bytes)
            .map_err(|e| format!("The core could not export the pack folder `{dir}`: {e}."))?;
        let mut mode = std::fs::metadata(&file)
            .map_err(|e| format!("The core could not export the pack folder `{dir}`: {e}."))?
            .permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Read and run, never write, so that a command cannot change the files it runs.
            mode.set_mode(0o555);
        }
        #[cfg(not(unix))]
        mode.set_readonly(true);
        std::fs::set_permissions(&file, mode)
            .map_err(|e| format!("The core could not export the pack folder `{dir}`: {e}."))?;
    }
    Ok(())
}

/// A digest over every entry of the exported folder `dir`: its relative path, its kind, and
/// its bytes or link target. The core has no sandbox, so a command could edit the export. The
/// core compares this digest before each command run and after the last one.
pub(crate) fn tree_digest(dir: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    fn walk(dir: &Path, prefix: &str, hash: &mut Sha256) -> Result<(), String> {
        let read = |error: std::io::Error| {
            format!(
                "The core could not read the exported pack files at `{}`: {error}.",
                dir.display()
            )
        };
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(read)?
            .collect::<Result<_, _>>()
            .map_err(read)?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            let path = entry.path();
            let kind = std::fs::symlink_metadata(&path).map_err(read)?.file_type();
            let text = |tag: &str| format!("{tag} {} {name}\n", name.len());
            if kind.is_symlink() {
                let target = std::fs::read_link(&path).map_err(read)?;
                hash.update(text("link"));
                hash.update(target.to_string_lossy().as_bytes());
            } else if kind.is_dir() {
                hash.update(text("dir"));
                walk(&path, &format!("{name}/"), hash)?;
            } else {
                let bytes = std::fs::read(&path).map_err(read)?;
                hash.update(text("file"));
                hash.update(bytes.len().to_string());
                hash.update(bytes);
            }
        }
        Ok(())
    }
    let mut hash = Sha256::new();
    walk(dir, "", &mut hash)?;
    Ok(adlc_evidence::lower_hex(&hash.finalize()))
}

/// The exported pack folder with the digest that it had when the core wrote it.
pub(crate) struct Guarded {
    dir: std::path::PathBuf,
    digest: String,
}

impl Guarded {
    pub(crate) fn new(dir: &Path) -> Result<Self, String> {
        Ok(Self {
            dir: dir.to_path_buf(),
            digest: tree_digest(dir)?,
        })
    }

    /// Fails with one sentence for the owner when the export is not what the core wrote.
    pub(crate) fn verify(&self) -> Result<(), String> {
        if tree_digest(&self.dir)? == self.digest {
            Ok(())
        } else {
            Err("The command changed the exported pack files while it ran, so the measured rules are not those of the run base.".into())
        }
    }
}

/// `command` with each word that names a path inside the pack folder `dir` pointing at the
/// same path inside `exported`. The other words keep their text, and `{files}` stays unquoted.
pub(crate) fn rewrite(command: &str, dir: &str, exported: &Path, top: &Path) -> String {
    let mut out = Vec::new();
    for word in words(command) {
        if word.unquoted && word.text == "{files}" {
            out.push(word.text);
            continue;
        }
        let assignment = word.assignment_ok.then(|| {
            word.text
                .split_once('=')
                .expect("assignment has =")
                .0
                .to_owned()
        });
        let value = value_of(&word);
        let text = match inside(dir, &value, top).ok().flatten() {
            Some((prefix, rest)) => {
                let path = if cfg!(windows) {
                    let base = adlc_evidence::windows_path(exported);
                    if rest.is_empty() {
                        base
                    } else {
                        format!("{base}/{rest}")
                    }
                } else {
                    let path = if rest.is_empty() {
                        exported.to_path_buf()
                    } else {
                        exported.join(&rest)
                    };
                    path.display().to_string()
                };
                let sep = if prefix.is_empty() { "" } else { "=" };
                format!("{prefix}{sep}{path}")
            }
            None => value,
        };
        match assignment {
            Some(name) => out.push(format!("{name}={}", shell_quote(&text))),
            None => out.push(shell_quote(&text)),
        }
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::{Escapes, inside, names_pack_path, rewrite};
    use std::path::Path;

    #[cfg(windows)]
    const TOP: &str = "C:/work/repo";
    #[cfg(not(windows))]
    const TOP: &str = "/work/repo";

    fn found(dir: &str, word: &str) -> Result<Option<(String, String)>, Escapes> {
        inside(dir, word, Path::new(TOP))
            .map(|found| found.map(|(prefix, rest)| (prefix.to_owned(), rest)))
    }

    #[test]
    fn a_word_names_a_path_inside_the_folder_only_when_the_folder_is_a_whole_prefix() {
        let dir = ".adlc-packs/x";
        let pack = |prefix: &str, rest: &str| Ok(Some((prefix.to_owned(), rest.to_owned())));
        // (word, what it names inside the folder)
        for (word, expected) in [
            (".adlc-packs/x/run.mjs", pack("", "run.mjs")),
            ("./.adlc-packs/x/run.mjs", pack("", "run.mjs")),
            (".adlc-packs/x", pack("", "")),
            ("--config=.adlc-packs/x/c.json", pack("--config", "c.json")),
            // The same file, written another way.
            ("tools/../.adlc-packs/x/run.mjs", pack("", "run.mjs")),
            ("./a/./../.adlc-packs//x/run.mjs", pack("", "run.mjs")),
            (".adlc-packs/x/sub/../run.mjs", pack("", "run.mjs")),
            (".adlc-packs/y/../x/run.mjs", pack("", "run.mjs")),
            (
                "--config=./.adlc-packs/x/../x/c.json",
                pack("--config", "c.json"),
            ),
            ("{top}/.adlc-packs/x/run.mjs", pack("", "run.mjs")),
            ("{top}/tools/../.adlc-packs/x/run.mjs", pack("", "run.mjs")),
            // Not the folder.
            (".adlc-packs/xy/run.mjs", Ok(None)),
            ("tools/.adlc-packs/x/run.mjs", Ok(None)),
            (".adlc-packs/x/../y/run.mjs", Ok(None)),
            ("/elsewhere/.adlc-packs/x/run.mjs", Ok(None)),
            ("/work/repository/.adlc-packs/x/run.mjs", Ok(None)),
            ("--note=a=b", Ok(None)),
            ("node", Ok(None)),
            // A path that goes above its folder cannot be resolved.
            (
                "../.adlc-packs/x/run.mjs",
                Err(Escapes("../.adlc-packs/x/run.mjs".into())),
            ),
            ("..", Err(Escapes("..".into()))),
            ("tools/../../x", Err(Escapes("tools/../../x".into()))),
        ] {
            let word = word.replace("{top}", TOP);
            assert_eq!(found(dir, &word), expected, "{word}");
        }
    }

    #[test]
    fn every_pack_path_word_is_rewritten_and_the_rest_is_kept() {
        let dir = ".adlc-packs/x";
        let top = Path::new(TOP);
        let command =
            "A=1 node .adlc-packs/x/run.mjs --config=.adlc-packs/x/c.json tools/own.sh {files}";
        assert_eq!(names_pack_path(command, dir, top), Ok(true));
        assert_eq!(names_pack_path("node tools/own.sh", dir, top), Ok(false));
        assert_eq!(
            names_pack_path("A=.adlc-packs/x/y node tools/own.sh", dir, top),
            Ok(true)
        );
        assert_eq!(
            rewrite(command, dir, Path::new("/tmp/export"), top),
            "A='1' 'node' '/tmp/export/run.mjs' '--config=/tmp/export/c.json' 'tools/own.sh' {files}"
        );
    }

    #[test]
    fn a_word_that_reaches_the_pack_folder_another_way_is_rewritten() {
        let dir = ".adlc-packs/x";
        let top = Path::new(TOP);
        let absolute = format!("{TOP}/.adlc-packs/x/run.mjs");
        for word in [
            "./.adlc-packs/x/run.mjs",
            "tools/../.adlc-packs/x/run.mjs",
            absolute.as_str(),
        ] {
            let command = format!("node {word}");
            assert_eq!(names_pack_path(&command, dir, top), Ok(true), "{word}");
            assert_eq!(
                rewrite(&command, dir, Path::new("/tmp/export"), top),
                "'node' '/tmp/export/run.mjs'",
                "{word}"
            );
        }
    }

    #[test]
    fn a_word_above_the_folder_of_its_side_is_refused_only_when_a_pack_folder_is_known() {
        let top = Path::new(TOP);
        let command = "node ../.adlc-packs/x/run.mjs";
        let refused = names_pack_path(command, ".adlc-packs/x", top).unwrap_err();
        assert!(
            refused.contains("goes above the folder of its side"),
            "{refused}"
        );
        assert_eq!(names_pack_path(command, "", top), Ok(false));
    }
}
