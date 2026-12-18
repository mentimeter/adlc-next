//! Answers for object reads from the request's open object batch, in the bytes that git
//! prints for them.
//!
//! [`crate::reuse_object_output`] keeps reads whose output depends only on objects that
//! they name by full id. Most such reads can also be answered from the request's one
//! `git cat-file --batch`, without a new git process: a blob or commit, the type of an
//! object, an entry at a path, a tree listing and a peeled tree or commit id. This module
//! builds git's exact output for those reads. Every read that it does not fully
//! understand, such as an unusual tree entry mode, a tag, a missing object, a path through
//! a submodule or a deep recursive listing, gets `None`, and the caller runs git as before.
use std::path::Path;

/// The most tree objects that one recursive listing reads through the batch. A larger tree
/// is listed by one `git ls-tree` process instead of many batch requests.
const MAX_TREES: usize = 2048;

/// One entry of a tree object, with the mode that `git ls-tree` prints.
struct Entry {
    mode: &'static str,
    kind: &'static str,
    name: Vec<u8>,
    oid: String,
}

/// The output of the read `args` in `repo`, built from the request's object batch, or
/// `None` when git must run. `width` is the full object id width of `repo`. The caller
/// checked that every object that `args` names is a full id of that width.
pub(crate) fn answer(repo: &Path, args: &[&str], width: usize) -> Option<Vec<u8>> {
    // A listing prints paths relative to the folder that git runs in. Only the top of a
    // checkout, the folder that holds `.git`, prints the full paths built here.
    std::fs::symlink_metadata(repo.join(".git")).ok()?;
    let mut read = args;
    while let ["-c", "core.quotePath=false", rest @ ..] | ["--literal-pathspecs", rest @ ..] = read
    {
        read = rest;
    }
    let objects = Objects { repo, width };
    match read {
        ["cat-file", kind @ ("blob" | "commit"), spec] => {
            let (actual, bytes) = objects.resolve(spec)?;
            (actual == *kind).then_some(bytes)
        }
        ["cat-file", "-t", spec] => {
            let (actual, _) = objects.resolve(spec)?;
            Some(format!("{actual}\n").into_bytes())
        }
        // `git show` prints a blob as it is, without a text conversion.
        ["show", spec] if spec.contains(':') => {
            let (actual, bytes) = objects.resolve(spec)?;
            (actual == "blob").then_some(bytes)
        }
        ["rev-parse", "--verify", spec]
        | ["rev-parse", "--verify", "--end-of-options", spec]
        | ["rev-parse", spec] => objects.peel(spec),
        ["ls-tree", options @ .., oid, "--", path] => objects.entry(options, oid, path),
        ["ls-tree", options @ .., oid] => objects.listing(options, oid),
        _ => None,
    }
}

struct Objects<'a> {
    repo: &'a Path,
    width: usize,
}

impl Objects<'_> {
    /// The type and bytes of the object with the full id `oid`.
    fn read(&self, oid: &str) -> Option<(String, Vec<u8>)> {
        if oid.len() != self.width || !crate::object_id(oid) {
            return None;
        }
        crate::memo::any_object(self.repo, oid)?.ok()
    }

    /// The tree of the commit or tree `oid`, as `git ls-tree` and `<oid>:<path>` peel it.
    fn tree(&self, oid: &str) -> Option<(String, Vec<u8>)> {
        let (kind, bytes) = self.read(oid)?;
        match kind.as_str() {
            "tree" => Some((oid.to_string(), bytes)),
            "commit" => {
                let tree = commit_tree(&bytes, self.width)?;
                let (kind, bytes) = self.read(&tree)?;
                (kind == "tree").then_some((tree, bytes))
            }
            _ => None,
        }
    }

    /// The type and bytes of `<oid>` or `<oid>:<path>`.
    fn resolve(&self, spec: &str) -> Option<(String, Vec<u8>)> {
        let Some((oid, path)) = spec.split_once(':') else {
            return self.read(spec);
        };
        let (_, mut tree) = self.tree(oid)?;
        let mut names = components(path)?.peekable();
        while let Some(name) = names.next() {
            let entry = entries(&tree, self.width)?
                .into_iter()
                .find(|entry| entry.name == name.as_bytes())?;
            // A submodule commit is not in this repository's object store.
            if entry.kind == "commit" {
                return None;
            }
            let (kind, bytes) = self.read(&entry.oid)?;
            if kind != entry.kind {
                return None;
            }
            if names.peek().is_none() {
                return Some((kind, bytes));
            }
            if kind != "tree" {
                return None;
            }
            tree = bytes;
        }
        None
    }

    /// `git rev-parse` of `<oid>^{tree}` or `<oid>^{commit}`.
    fn peel(&self, spec: &str) -> Option<Vec<u8>> {
        let (oid, tree) = match spec.strip_suffix("^{tree}") {
            Some(oid) => (oid, true),
            None => (spec.strip_suffix("^{commit}")?, false),
        };
        let (kind, bytes) = self.read(oid)?;
        let id = match (kind.as_str(), tree) {
            ("commit", true) => commit_tree(&bytes, self.width)?,
            ("tree", true) | ("commit", false) => oid.to_string(),
            _ => return None,
        };
        Some(format!("{id}\n").into_bytes())
    }

    /// `git ls-tree <options> <oid> -- <path>` without `-r`: the one entry at `path`, or
    /// nothing when no entry has that path.
    fn entry(&self, options: &[&str], oid: &str, path: &str) -> Option<Vec<u8>> {
        let long = flags(options)?;
        if options.contains(&"-r") {
            return None;
        }
        let names: Vec<&str> = components(path)?.collect();
        let (_, mut tree) = self.tree(oid)?;
        let mut out = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let parsed = entries(&tree, self.width)?;
            let Some(entry) = parsed
                .into_iter()
                .find(|entry| entry.name == name.as_bytes())
            else {
                // No entry has this path: git prints nothing and succeeds.
                return Some(out);
            };
            if index + 1 == names.len() {
                self.print(&mut out, &entry, path.as_bytes(), options, long)?;
                return Some(out);
            }
            // A path through a blob or a submodule takes git's own pathspec rules.
            if entry.kind != "tree" {
                return None;
            }
            let (kind, bytes) = self.read(&entry.oid)?;
            if kind != "tree" {
                return None;
            }
            tree = bytes;
        }
        None
    }

    /// `git ls-tree <options> <oid>`: the top entries, or with `-r` every entry that is not
    /// a tree, in git's order.
    fn listing(&self, options: &[&str], oid: &str) -> Option<Vec<u8>> {
        let long = flags(options)?;
        let recursive = options.contains(&"-r");
        // A recursive listing with sizes reads every blob: one git process does it better.
        if recursive && long {
            return None;
        }
        let (_, tree) = self.tree(oid)?;
        let mut out = Vec::new();
        let mut trees = 1;
        self.walk(&mut out, &tree, b"", options, long, recursive, &mut trees)?;
        Some(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn walk(
        &self,
        out: &mut Vec<u8>,
        tree: &[u8],
        prefix: &[u8],
        options: &[&str],
        long: bool,
        recursive: bool,
        trees: &mut usize,
    ) -> Option<()> {
        for entry in entries(tree, self.width)? {
            let mut path = prefix.to_vec();
            path.extend_from_slice(&entry.name);
            if recursive && entry.kind == "tree" {
                *trees += 1;
                if *trees > MAX_TREES {
                    return None;
                }
                let (kind, bytes) = self.read(&entry.oid)?;
                if kind != "tree" {
                    return None;
                }
                path.push(b'/');
                self.walk(out, &bytes, &path, options, long, recursive, trees)?;
                continue;
            }
            self.print(out, &entry, &path, options, long)?;
        }
        Some(())
    }

    /// One line of `git ls-tree -z`: `<mode> <type> <id>[ <size>]\t<path>\0`, or the path
    /// alone with `--name-only`.
    fn print(
        &self,
        out: &mut Vec<u8>,
        entry: &Entry,
        path: &[u8],
        options: &[&str],
        long: bool,
    ) -> Option<()> {
        if !options.contains(&"--name-only") {
            out.extend_from_slice(
                format!("{} {} {}", entry.mode, entry.kind, entry.oid).as_bytes(),
            );
            if long {
                let size = if entry.kind == "blob" {
                    let (kind, bytes) = self.read(&entry.oid)?;
                    if kind != "blob" {
                        return None;
                    }
                    bytes.len().to_string()
                } else {
                    "-".to_string()
                };
                out.extend_from_slice(format!(" {size:>7}").as_bytes());
            }
            out.push(b'\t');
        }
        out.extend_from_slice(path);
        out.push(0);
        Some(())
    }
}

/// Whether the `ls-tree` options are the ones this module prints: `-z` and any of `-r`,
/// `-l`, `--name-only` and `--full-tree`. The answer is whether `-l` asks for sizes. A
/// listing runs at the top of the checkout, where `--full-tree` changes nothing.
fn flags(options: &[&str]) -> Option<bool> {
    let known = options.contains(&"-z")
        && options
            .iter()
            .all(|option| matches!(*option, "-z" | "-r" | "-l" | "--name-only" | "--full-tree"));
    let long = options.contains(&"-l");
    (known && !(long && options.contains(&"--name-only"))).then_some(long)
}

/// The names of a plain path, such as `.adlc/config.json`. A path that git reads in another
/// way, such as one with an empty, `.` or `..` part or with a line break, gets `None`.
fn components(path: &str) -> Option<impl Iterator<Item = &str>> {
    let plain = !path.is_empty()
        && !path.contains(['\n', '\r'])
        && path
            .split('/')
            .all(|name| !name.is_empty() && name != "." && name != "..");
    plain.then(|| path.split('/'))
}

/// The tree id in the first header line of a commit object.
fn commit_tree(commit: &[u8], width: usize) -> Option<String> {
    let line = commit.split(|b| *b == b'\n').next()?;
    let oid = std::str::from_utf8(line.strip_prefix(b"tree ")?).ok()?;
    (oid.len() == width && crate::object_id(oid)).then(|| oid.to_string())
}

/// The entries of a tree object. Only the modes that git writes itself are taken; any other
/// mode, or a malformed entry, gets `None`.
fn entries(tree: &[u8], width: usize) -> Option<Vec<Entry>> {
    let raw = width / 2;
    let mut rest = tree;
    let mut parsed = Vec::new();
    while !rest.is_empty() {
        let space = rest.iter().position(|b| *b == b' ')?;
        let (mode, kind) = match &rest[..space] {
            b"100644" => ("100644", "blob"),
            b"100755" => ("100755", "blob"),
            b"120000" => ("120000", "blob"),
            b"40000" => ("040000", "tree"),
            b"160000" => ("160000", "commit"),
            _ => return None,
        };
        rest = &rest[space + 1..];
        let nul = rest.iter().position(|b| *b == 0)?;
        let name = rest[..nul].to_vec();
        if name.is_empty() || name.contains(&b'/') {
            return None;
        }
        rest = &rest[nul + 1..];
        let id = rest.get(..raw)?;
        rest = &rest[raw..];
        parsed.push(Entry {
            mode,
            kind,
            name,
            oid: crate::lower_hex(id),
        });
    }
    Some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::fixtures::{self, Repo};

    fn put(top: &Path, path: &str, text: &str) {
        let path = top.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Each read that the batch answers prints the bytes that git prints.
    #[test]
    fn batch_answers_match_git_output() {
        let repo = Repo::new();
        let script = "#!/bin/sh\necho synthetic\n";
        let deep = "synthetic deep bytes\n";
        put(&repo.0, "tools/run.sh", script);
        put(&repo.0, "a/b/c/deep.txt", deep);
        put(&repo.0, "a/b/c d/space name.txt", "synthetic\n");
        put(&repo.0, "a/b.txt", "synthetic b\n");
        put(&repo.0, "empty.txt", "");
        fixtures::git(&repo.0, &["add", "-A"]);
        fixtures::git(&repo.0, &["update-index", "--chmod=+x", "tools/run.sh"]);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("a/b.txt", repo.0.join("link")).unwrap();
            fixtures::git(&repo.0, &["add", "link"]);
        }
        fixtures::git(&repo.0, &["commit", "-q", "-m", "synthetic tree"]);
        let head = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        let tree = fixtures::git(&repo.0, &["rev-parse", "HEAD^{tree}"]);
        let blob = fixtures::git(&repo.0, &["rev-parse", "HEAD:a/b.txt"]);
        let spec = |path: &str| format!("{head}:{path}");
        let rows: Vec<Vec<String>> = [
            vec!["cat-file", "blob", &blob],
            vec!["cat-file", "blob", &spec("a/b/c/deep.txt")],
            vec!["cat-file", "commit", &head],
            vec!["cat-file", "-t", &head],
            vec!["cat-file", "-t", &spec("a/b")],
            vec!["show", &spec("tools/run.sh")],
            vec!["show", &spec("empty.txt")],
            vec!["rev-parse", "--verify", &format!("{head}^{{tree}}")],
            vec![
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{head}^{{commit}}"),
            ],
            vec!["rev-parse", &format!("{tree}^{{tree}}")],
            vec!["ls-tree", "-z", &head],
            vec!["ls-tree", "-l", "-z", &head],
            vec!["ls-tree", "-r", "-z", &head],
            vec!["ls-tree", "-r", "-z", "--full-tree", &tree],
            vec!["ls-tree", "-r", "-z", "--name-only", &head],
            vec!["-c", "core.quotePath=false", "ls-tree", "-r", "-z", &head],
            vec!["ls-tree", "-z", &head, "--", "a/b/c/deep.txt"],
            vec!["ls-tree", "-l", "-z", &head, "--", "a/b/c d/space name.txt"],
            vec!["ls-tree", "-l", "-z", &head, "--", "a/b"],
            vec!["ls-tree", "-l", "-z", &head, "--", "empty.txt"],
            vec!["ls-tree", "-z", "--name-only", &head, "--", "a"],
            vec!["ls-tree", "-l", "-z", &head, "--", "missing/file"],
            vec!["ls-tree", "-z", &head, "--", "a/missing"],
            vec!["--literal-pathspecs", "ls-tree", "-z", &head, "--", "*.txt"],
        ]
        .into_iter()
        .map(|row| row.into_iter().map(str::to_string).collect())
        .collect();
        let width = head.len();
        crate::reuse_object_reads(|| {
            for row in &rows {
                let args: Vec<&str> = row.iter().map(String::as_str).collect();
                let answered = answer(&repo.0, &args, width)
                    .unwrap_or_else(|| panic!("the batch answers {args:?}"));
                assert_eq!(
                    String::from_utf8_lossy(&answered),
                    String::from_utf8_lossy(&fixtures::git_bytes(&repo.0, &args, &[])),
                    "{args:?}"
                );
            }
        });
    }

    /// Reads that the batch does not answer run git, which keeps its own output and errors.
    #[test]
    fn unusual_reads_run_git() {
        let repo = Repo::new();
        put(&repo.0, "a/b.txt", "synthetic b\n");
        fixtures::git(&repo.0, &["add", "-A"]);
        fixtures::git(&repo.0, &["commit", "-q", "-m", "synthetic tree"]);
        let head = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        let blob = fixtures::git(&repo.0, &["rev-parse", "HEAD:a/b.txt"]);
        let missing = "0".repeat(head.len());
        let spec = |path: &str| format!("{head}:{path}");
        let rows: Vec<Vec<String>> = [
            // The wrong type, a missing object and a missing path are git's errors.
            vec!["cat-file", "commit", &blob],
            vec!["cat-file", "blob", &missing],
            vec!["cat-file", "blob", &spec("a/missing.txt")],
            vec!["cat-file", "blob", &spec("a/b.txt/c")],
            vec!["show", &spec("a")],
            vec!["rev-parse", "--verify", &format!("{blob}^{{tree}}")],
            // Paths that git reads with its own rules.
            vec!["cat-file", "blob", &spec("./a/b.txt")],
            vec!["ls-tree", "-z", &head, "--", "a/"],
            vec!["ls-tree", "-z", &head, "--", "a/b.txt/c"],
            vec!["ls-tree", "-r", "-z", &head, "--", "a"],
            vec!["ls-tree", "-r", "-l", "-z", &head],
            vec!["ls-tree", "-z", &blob],
        ]
        .into_iter()
        .map(|row| row.into_iter().map(str::to_string).collect())
        .collect();
        crate::reuse_object_reads(|| {
            for row in &rows {
                let args: Vec<&str> = row.iter().map(String::as_str).collect();
                assert_eq!(answer(&repo.0, &args, head.len()), None, "{args:?}");
            }
        });
        // A folder below the top prints paths relative to itself, so git lists it.
        std::fs::create_dir_all(repo.0.join("a")).unwrap();
        crate::reuse_object_reads(|| {
            let args = ["ls-tree", "-r", "-z", head.as_str()];
            assert_eq!(answer(&repo.0.join("a"), &args, head.len()), None);
        });
    }

    #[test]
    fn unusual_tree_modes_take_git() {
        let width = 40;
        let id = [0x11u8; 20];
        let tree = |mode: &[u8]| {
            let mut tree = mode.to_vec();
            tree.extend_from_slice(b" name\0");
            tree.extend_from_slice(&id);
            tree
        };
        assert!(entries(&tree(b"100644"), width).is_some());
        assert!(entries(&tree(b"40000"), width).is_some());
        for mode in [&b"100600"[..], b"040000", b"100664", b"644"] {
            assert!(entries(&tree(mode), width).is_none(), "{mode:?}");
        }
        assert!(
            entries(&tree(b"100644")[..30], width).is_none(),
            "a cut entry"
        );
    }
}
