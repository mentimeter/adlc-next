//! Answers for object reads from the request's open object batch, in the bytes that git
//! prints for them.
//!
//! [`crate::reuse_object_output`] keeps reads whose output depends only on objects that
//! they name by full id. Most such reads can also be answered from the request's one
//! `git cat-file --batch`, without a new git process: a blob or commit, the type of an
//! object, an entry at a path, a tree listing, the raw diff of two trees, the object format
//! and a peeled tree or commit id. This module
//! builds git's exact output for those reads. Every read that it does not fully
//! understand, such as an unusual tree entry mode, a tag to peel or list, a missing object,
//! a path through a submodule or a deep recursive listing, gets `None`, and the caller runs
//! git as before.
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
    // checkout, the folder that holds `.git`, and a bare git folder print the full paths
    // built here.
    if std::fs::symlink_metadata(repo.join(".git")).is_err() && !git_folder(repo) {
        return None;
    }
    let mut read = args;
    let mut literal = false;
    while let ["-c", "core.quotePath=false", rest @ ..] | ["--literal-pathspecs", rest @ ..] = read
    {
        literal |= read[0] == "--literal-pathspecs";
        read = rest;
    }
    // Without `--literal-pathspecs`, git reads a path with pathspec magic in its own way.
    if let ["ls-tree", .., "--", path] = read
        && !literal
        && (path.starts_with(':') || path.contains(['*', '?', '[', '\\']))
    {
        return None;
    }
    let objects = Objects { repo, width };
    match read {
        // No request changes the object format of a repository.
        ["rev-parse", "--show-object-format"] => Some(
            match width {
                40 => "sha1\n",
                64 => "sha256\n",
                _ => return None,
            }
            .into(),
        ),
        [diff @ .., from, to, "--"] if *diff == crate::memo::TREE_DIFF => {
            objects.tree_diff(from, to)
        }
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
        ["rev-parse", spec] if spec.contains(':') => objects.path_id(spec),
        ["rev-parse", spec] if spec.ends_with("^@") => objects.parents(spec),
        ["rev-parse", "--verify", spec]
        | ["rev-parse", "--verify", "--end-of-options", spec]
        | ["rev-parse", spec] => objects.peel(spec),
        ["ls-tree", options @ .., oid, "--", path] => {
            objects.entry(without_end(options), oid, path)
        }
        ["ls-tree", options @ .., oid] => objects.listing(without_end(options), oid),
        _ => None,
    }
}

/// Whether `repo` is itself a git folder, such as a bare repository: it holds `HEAD`,
/// `objects` and `refs`, as git checks before it uses a folder as one. Git runs there with
/// no checkout, so it prints full paths. Its alternates are object stores of the batch too.
fn git_folder(repo: &Path) -> bool {
    repo.join("HEAD").is_file() && repo.join("objects").is_dir() && repo.join("refs").is_dir()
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

    /// The type and size of the object with the full id `oid`.
    fn size(&self, oid: &str) -> Option<(String, usize)> {
        if oid.len() != self.width || !crate::object_id(oid) {
            return None;
        }
        crate::memo::object_size(self.repo, oid)?.ok()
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
        // Git checks that the tree of a commit is in the object store and is a tree.
        let id = if tree {
            self.tree(oid)?.0
        } else {
            let (kind, _) = self.read(oid)?;
            (kind == "commit").then(|| oid.to_string())?
        };
        Some(format!("{id}\n").into_bytes())
    }

    /// `git rev-parse <oid>:<path>`: the id of the entry at `path`, without a read of the
    /// entry's own object. A submodule entry, or a path that git reads in another way, takes
    /// git.
    fn path_id(&self, spec: &str) -> Option<Vec<u8>> {
        let (oid, path) = spec.split_once(':')?;
        let (_, mut tree) = self.tree(oid)?;
        let mut names = components(path)?.peekable();
        while let Some(name) = names.next() {
            let entry = entries(&tree, self.width)?
                .into_iter()
                .find(|entry| entry.name == name.as_bytes())?;
            if names.peek().is_none() {
                return (entry.kind != "commit").then(|| format!("{}\n", entry.oid).into_bytes());
            }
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

    /// `git rev-parse <oid>^@`: the parents of the commit `oid`, one id on each line.
    fn parents(&self, spec: &str) -> Option<Vec<u8>> {
        let (kind, commit) = self.read(spec.strip_suffix("^@")?)?;
        if kind != "commit" || commit_tree(&commit, self.width).is_none() {
            return None;
        }
        let mut out = Vec::new();
        for line in commit.split(|b| *b == b'\n').skip(1) {
            let Some(parent) = line.strip_prefix(b"parent ") else {
                break;
            };
            let parent = std::str::from_utf8(parent).ok()?;
            if parent.len() != self.width || !crate::object_id(parent) {
                return None;
            }
            out.extend_from_slice(parent.as_bytes());
            out.push(b'\n');
        }
        Some(out)
    }

    /// `git ls-tree <options> <oid> -- <path>`: the one entry at `path`, or nothing when no
    /// entry has that path. A path that ends with one `/` names a folder: its entries, and
    /// with `-r` every entry below it that is not a tree.
    fn entry(&self, options: &[&str], oid: &str, path: &str) -> Option<Vec<u8>> {
        if let Some(folder) = path.strip_suffix('/') {
            return self.folder(options, oid, folder);
        }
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

    /// `git ls-tree <options> <oid> -- <folder>/`: the entries of the folder, with their full
    /// paths, or nothing when no entry has the folder's path.
    fn folder(&self, options: &[&str], oid: &str, folder: &str) -> Option<Vec<u8>> {
        flags(options)?;
        let (_, mut tree) = self.tree(oid)?;
        for name in components(folder)? {
            let Some(entry) = entries(&tree, self.width)?
                .into_iter()
                .find(|entry| entry.name == name.as_bytes())
            else {
                return Some(Vec::new());
            };
            // A blob or a submodule at the path takes git's own pathspec rules.
            if entry.kind != "tree" {
                return None;
            }
            let (kind, bytes) = self.read(&entry.oid)?;
            if kind != "tree" {
                return None;
            }
            tree = bytes;
        }
        self.list(options, tree, format!("{folder}/").into_bytes())
    }

    /// `git ls-tree <options> <oid>`: the top entries, or with `-r` every entry that is not
    /// a tree, in git's order.
    fn listing(&self, options: &[&str], oid: &str) -> Option<Vec<u8>> {
        let (_, tree) = self.tree(oid)?;
        self.list(options, tree, Vec::new())
    }

    /// The listing of the tree object `tree`, whose entries have the path `prefix`.
    fn list(&self, options: &[&str], tree: Vec<u8>, prefix: Vec<u8>) -> Option<Vec<u8>> {
        let long = flags(options)?;
        let recursive = options.contains(&"-r");
        let mut out = Vec::new();
        let mut trees = 1;
        // The trees still to list, each with its path prefix and its next entries. A stack
        // instead of recursion keeps a deep tree off the call stack.
        let mut stack = vec![(prefix, entries(&tree, self.width)?.into_iter())];
        while let Some((prefix, next)) = stack.last_mut() {
            let Some(entry) = next.next() else {
                stack.pop();
                continue;
            };
            let mut path = prefix.clone();
            path.extend_from_slice(&entry.name);
            if recursive && entry.kind == "tree" {
                trees += 1;
                if trees > MAX_TREES {
                    return None;
                }
                let (kind, bytes) = self.read(&entry.oid)?;
                if kind != "tree" {
                    return None;
                }
                path.push(b'/');
                stack.push((path, entries(&bytes, self.width)?.into_iter()));
                continue;
            }
            self.print(&mut out, &entry, &path, options, long)?;
        }
        Some(out)
    }

    /// `git diff --raw --no-abbrev -z --no-renames <from> <to> --` of two trees or commits:
    /// each changed path that is not a tree, in git's order, with `A`, `D` or `M`. A change of
    /// type, a tree that is not sorted as git writes it, or more than [`MAX_TREES`] trees on
    /// both sides gets `None`, and git prints it.
    fn tree_diff(&self, from: &str, to: &str) -> Option<Vec<u8>> {
        let (_, old) = self.tree(from)?;
        let (_, new) = self.tree(to)?;
        let mut out = Vec::new();
        let mut trees = 2;
        self.diff_trees(&mut out, &mut trees, b"", Some(&old), Some(&new))?;
        Some(out)
    }

    /// The raw diff lines of the trees `old` and `new` at `prefix`. `None` on one side is
    /// a tree that the other side adds or deletes.
    fn diff_trees(
        &self,
        out: &mut Vec<u8>,
        trees: &mut usize,
        prefix: &[u8],
        old: Option<&[u8]>,
        new: Option<&[u8]>,
    ) -> Option<()> {
        let sorted = |tree: Option<&[u8]>| -> Option<Vec<(Vec<u8>, Entry)>> {
            let Some(tree) = tree else {
                return Some(Vec::new());
            };
            let keyed: Vec<_> = entries(tree, self.width)?
                .into_iter()
                .map(|entry| (sort_key(&entry), entry))
                .collect();
            // Git writes the entries of a tree in this order; another order takes git.
            keyed
                .windows(2)
                .all(|pair| pair[0].0 < pair[1].0)
                .then_some(keyed)
        };
        let mut old = sorted(old)?.into_iter().peekable();
        let mut new = sorted(new)?.into_iter().peekable();
        loop {
            let order = match (old.peek(), new.peek()) {
                (None, None) => return Some(()),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (Some((a, _)), Some((b, _))) => a.cmp(b),
            };
            let (a, b) = match order {
                std::cmp::Ordering::Less => (old.next().map(|(_, e)| e), None),
                std::cmp::Ordering::Greater => (None, new.next().map(|(_, e)| e)),
                std::cmp::Ordering::Equal => {
                    (old.next().map(|(_, e)| e), new.next().map(|(_, e)| e))
                }
            };
            let entry = a.as_ref().or(b.as_ref())?;
            let mut path = prefix.to_vec();
            path.extend_from_slice(&entry.name);
            if entry.kind == "tree" {
                if let (Some(a), Some(b)) = (&a, &b)
                    && a.oid == b.oid
                {
                    continue;
                }
                let mut read = |entry: &Option<Entry>| -> Option<Option<Vec<u8>>> {
                    let Some(entry) = entry else {
                        return Some(None);
                    };
                    *trees += 1;
                    if *trees > MAX_TREES {
                        return None;
                    }
                    let (kind, bytes) = self.read(&entry.oid)?;
                    (kind == "tree").then_some(Some(bytes))
                };
                let (a, b) = (read(&a)?, read(&b)?);
                path.push(b'/');
                self.diff_trees(out, trees, &path, a.as_deref(), b.as_deref())?;
                continue;
            }
            let zero_id = "0".repeat(self.width);
            let side = |entry: &Option<Entry>| match entry {
                Some(entry) => (entry.mode, entry.oid.clone()),
                None => ("000000", zero_id.clone()),
            };
            let ((old_mode, old_id), (new_mode, new_id)) = (side(&a), side(&b));
            let status = match (&a, &b) {
                (None, _) => 'A',
                (_, None) => 'D',
                _ if old_mode == new_mode && old_id == new_id => continue,
                _ if file_type(old_mode) != file_type(new_mode) => return None,
                _ => 'M',
            };
            out.extend_from_slice(
                format!(":{old_mode} {new_mode} {old_id} {new_id} {status}").as_bytes(),
            );
            out.push(0);
            out.extend_from_slice(&path);
            out.push(0);
        }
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
                // A size check must not hold a large blob in memory: the batch does not
                // keep one that it reads only for its size.
                let size = if entry.kind == "blob" {
                    let (kind, size) = self.size(&entry.oid)?;
                    if kind != "blob" {
                        return None;
                    }
                    size.to_string()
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

/// `options` without a last `--end-of-options`, which only marks the object id after it as
/// no option.
fn without_end<'a, 'b>(options: &'a [&'b str]) -> &'a [&'b str] {
    options
        .strip_suffix(&["--end-of-options"])
        .unwrap_or(options)
}

/// The name by which git sorts a tree entry: a tree sorts as if its name ends with `/`.
fn sort_key(entry: &Entry) -> Vec<u8> {
    let mut key = entry.name.clone();
    if entry.kind == "tree" {
        key.push(b'/');
    }
    key
}

/// The kind of file that a mode names, as git compares two modes for a change of type.
fn file_type(mode: &str) -> &'static str {
    match mode {
        "100644" | "100755" => "file",
        "120000" => "link",
        _ => "other",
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

    /// Each read that the batch answers prints the bytes that git prints, without a git
    /// process; every other read runs git. Rows share one fixture.
    #[test]
    fn batch_answers_match_git_and_unusual_reads_run_git() {
        let repo = Repo::new();
        put(&repo.0, "tools/run.sh", "#!/bin/sh\necho synthetic\n");
        put(&repo.0, "a/b/c/deep.txt", "synthetic deep bytes\n");
        put(&repo.0, "a/b/c d/space name.txt", "synthetic\n");
        put(&repo.0, "a/b.txt", "synthetic b\n");
        put(&repo.0, "empty.txt", "");
        put(
            &repo.0,
            "big.bin",
            &"x".repeat(crate::batch::KEEP_BYTES + 1),
        );
        fixtures::git(&repo.0, &["add", "-A"]);
        fixtures::git(&repo.0, &["update-index", "--chmod=+x", "tools/run.sh"]);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("a/b.txt", repo.0.join("link")).unwrap();
            fixtures::git(&repo.0, &["add", "link"]);
        }
        fixtures::git(&repo.0, &["commit", "-q", "-m", "synthetic first"]);
        let first = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        fixtures::git(&repo.0, &["tag", "-a", "-m", "synthetic", "synthetic-tag"]);
        let tag = fixtures::git(&repo.0, &["rev-parse", "synthetic-tag"]);
        // A submodule entry: its commit is in this object store only by chance.
        let gitlink = format!("160000,{first},sub");
        fixtures::git(&repo.0, &["update-index", "--add", "--cacheinfo", &gitlink]);
        fixtures::git(&repo.0, &["commit", "-q", "-m", "synthetic tree"]);
        let head = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        let tree = fixtures::git(&repo.0, &["rev-parse", "HEAD^{tree}"]);
        let blob = fixtures::git(&repo.0, &["rev-parse", "HEAD:a/b.txt"]);
        let big = fixtures::git(&repo.0, &["rev-parse", "HEAD:big.bin"]);
        // A commit whose tree header names a blob.
        let broken = format!(
            "tree {blob}\nauthor S <s@example.org> 0 +0000\ncommitter S <s@example.org> 0 +0000\n\nsynthetic\n"
        );
        let args = [
            "hash-object",
            "--literally",
            "-t",
            "commit",
            "-w",
            "--stdin",
        ];
        let broken = fixtures::git_bytes(&repo.0, &args, broken.as_bytes());
        let broken = String::from_utf8(broken).unwrap().trim().to_string();
        // A later commit for the tree diffs: a change, a mode change, a deleted folder, a
        // file that becomes a folder and a new folder, so git's order of names counts.
        put(&repo.0, "a/b.txt", "synthetic b changed\n");
        fixtures::git(&repo.0, &["update-index", "--chmod=-x", "tools/run.sh"]);
        std::fs::remove_dir_all(repo.0.join("a/b/c")).unwrap();
        std::fs::remove_file(repo.0.join("empty.txt")).unwrap();
        put(&repo.0, "empty.txt/inner.txt", "synthetic inner\n");
        put(&repo.0, "empty.txt.more", "synthetic more\n");
        put(&repo.0, "x/y/z.txt", "synthetic z\n");
        fixtures::git(&repo.0, &["add", "-A"]);
        fixtures::git(&repo.0, &["commit", "-q", "-m", "synthetic later"]);
        let later_head = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        let later_tree = fixtures::git(&repo.0, &["rev-parse", "HEAD^{tree}"]);
        // A file that becomes a link is a change of type, which git prints.
        let typed = {
            #[cfg(unix)]
            {
                std::fs::remove_file(repo.0.join("a/b.txt")).unwrap();
                std::os::unix::fs::symlink("../x/y/z.txt", repo.0.join("a/b.txt")).unwrap();
                fixtures::git(&repo.0, &["add", "-A"]);
                fixtures::git(&repo.0, &["commit", "-q", "-m", "synthetic link"]);
            }
            fixtures::git(&repo.0, &["rev-parse", "HEAD"])
        };
        let tree_diff = |from: &str, to: &str| -> Vec<String> {
            let mut row: Vec<String> = crate::memo::TREE_DIFF
                .iter()
                .map(|s| s.to_string())
                .collect();
            row.extend([from.to_string(), to.to_string(), "--".to_string()]);
            row
        };
        let missing = "0".repeat(head.len());
        let spec = |path: &str| format!("{head}:{path}");
        let rows = |rows: Vec<Vec<&str>>| -> Vec<Vec<String>> {
            rows.into_iter()
                .map(|row| row.into_iter().map(str::to_string).collect())
                .collect()
        };
        let answered = rows(vec![
            vec!["cat-file", "blob", &blob],
            vec!["cat-file", "blob", &spec("a/b/c/deep.txt")],
            vec!["cat-file", "commit", &head],
            vec!["cat-file", "-t", &head],
            vec!["cat-file", "-t", &spec("a/b")],
            vec!["cat-file", "-t", &tag],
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
            vec!["ls-tree", "-l", "-z", &head, "--", "big.bin"],
            vec!["ls-tree", "-l", "-z", &head, "--", "sub"],
            vec!["ls-tree", "-z", "--name-only", &head, "--", "a"],
            vec!["ls-tree", "-l", "-z", &head, "--", "missing/file"],
            vec!["ls-tree", "-z", &head, "--", "a/missing"],
            vec!["--literal-pathspecs", "ls-tree", "-z", &head, "--", "*.txt"],
            vec![
                "ls-tree",
                "-r",
                "-z",
                "--name-only",
                "--end-of-options",
                &head,
            ],
            vec!["ls-tree", "-z", "--end-of-options", &head, "--", "a/b.txt"],
            vec!["rev-parse", "--show-object-format"],
            vec!["rev-parse", &spec("a/b.txt")],
            vec!["rev-parse", &spec("a/b/c d")],
            vec!["rev-parse", &format!("{head}^@")],
            vec!["rev-parse", &format!("{first}^@")],
            vec!["ls-tree", "-z", &head, "--", "a/"],
            vec!["ls-tree", "-z", "--full-tree", &head, "--", "a/b/"],
            vec!["ls-tree", "-r", "-z", &head, "--", "a/"],
            vec!["ls-tree", "-r", "-l", "-z", &head, "--", "a/b/"],
            vec!["ls-tree", "-r", "-l", "-z", &head],
            vec![
                "-c",
                "core.quotePath=false",
                "--literal-pathspecs",
                "ls-tree",
                "-r",
                "-l",
                "-z",
                &head,
                "--",
                "a/",
            ],
            vec!["ls-tree", "-z", &head, "--", "missing/"],
        ]);
        let mut answered = answered;
        answered.extend([
            tree_diff(&first, &head),
            tree_diff(&head, &later_head),
            tree_diff(&later_head, &first),
            tree_diff(&tree, &later_tree),
            tree_diff(&head, &head),
        ]);
        let unusual = rows(vec![
            // The wrong type, a missing object and a missing path are git's errors.
            vec!["cat-file", "commit", &blob],
            vec!["cat-file", "blob", &missing],
            vec!["cat-file", "blob", &spec("a/missing.txt")],
            vec!["cat-file", "blob", &spec("a/b.txt/c")],
            vec!["show", &spec("a")],
            vec!["rev-parse", "--verify", &format!("{blob}^{{tree}}")],
            // Git checks the tree that a commit names.
            vec!["rev-parse", "--verify", &format!("{broken}^{{tree}}")],
            vec!["ls-tree", "-z", &broken],
            // A tag is peeled by git.
            vec!["cat-file", "commit", &tag],
            vec!["rev-parse", "--verify", &format!("{tag}^{{commit}}")],
            vec!["ls-tree", "-z", &tag],
            // A path through a submodule.
            vec!["cat-file", "-t", &spec("sub")],
            vec!["cat-file", "blob", &spec("sub/a/b.txt")],
            vec!["ls-tree", "-z", &head, "--", "sub/a"],
            // Paths that git reads with its own rules.
            vec!["cat-file", "blob", &spec("./a/b.txt")],
            vec!["ls-tree", "-z", &head, "--", "a/b.txt/c"],
            vec!["ls-tree", "-z", &head, "--", "*.txt"],
            vec!["ls-tree", "-r", "-z", &head, "--", "a"],
            vec!["ls-tree", "-z", &blob],
            // A submodule entry, a missing path and a folder path through a blob.
            vec!["rev-parse", &spec("sub")],
            vec!["rev-parse", &spec("a/missing.txt")],
            vec!["ls-tree", "-z", &head, "--", "a/b.txt/"],
            vec!["rev-parse", &format!("{tree}^@")],
        ]);
        let mut unusual = unusual;
        #[cfg(unix)]
        unusual.push(tree_diff(&later_head, &typed));
        unusual.push(tree_diff(&blob, &head));
        let _ = &typed;
        // The gate's view: a bare git folder that reads the checkout's objects through its
        // alternates. It prints the same bytes as the checkout.
        let bare = repo.0.join(".git/view.git");
        fixtures::git(
            &repo.0,
            &["init", "--quiet", "--bare", bare.to_str().unwrap()],
        );
        let objects = repo.0.join(".git/objects");
        std::fs::write(
            bare.join("objects/info/alternates"),
            format!("{}\n", objects.display()),
        )
        .unwrap();
        // A commit that only another repository holds, until the bare folder fetches it.
        let source = Repo::new();
        let later = source.commit("later.txt", "synthetic later\n");
        let later_spec = format!("{later}:later.txt");
        let fetched = rows(vec![
            vec!["cat-file", "commit", &later],
            vec!["cat-file", "blob", &later_spec],
            vec!["ls-tree", "-r", "-z", &later],
        ]);
        let check = |top: &Path, rows: &[Vec<String>]| {
            for row in rows {
                let args: Vec<&str> = row.iter().map(String::as_str).collect();
                let read = || Err(format!("git ran for {args:?} in {top:?}"));
                let bytes = crate::reuse_object_output(top, &args, read).unwrap();
                let expected = fixtures::git_bytes(top, &args, &[]);
                assert!(
                    bytes == expected,
                    "{args:?} in {top:?}\n{}\n{}",
                    String::from_utf8_lossy(&bytes),
                    String::from_utf8_lossy(&expected)
                );
            }
        };
        for top in [repo.0.as_path(), bare.as_path()] {
            crate::reuse_object_reads(|| {
                check(top, &answered);
                // A blob read only for its size is not kept.
                assert!(!crate::memo::object_kept(top, &big), "{top:?}");
                assert!(crate::memo::object_kept(top, &blob), "{top:?}");
                if top == bare {
                    // A pack fetched after the batch opened, as the gate fetches a run's
                    // evidence into its view: the open batch reads it.
                    let source = source.0.to_str().unwrap();
                    let refspec = "+refs/heads/main:refs/heads/later";
                    let args = [
                        "-c",
                        "fetch.unpackLimit=1",
                        "fetch",
                        "--quiet",
                        source,
                        refspec,
                    ];
                    fixtures::git(top, &args);
                    let packs = std::fs::read_dir(top.join("objects/pack")).unwrap();
                    let pack = |entry: std::fs::DirEntry| {
                        entry.path().extension() == Some("pack".as_ref())
                    };
                    assert!(packs.flatten().any(pack), "the fetch keeps a pack");
                    check(top, &fetched);
                }
                for row in &unusual {
                    let args: Vec<&str> = row.iter().map(String::as_str).collect();
                    assert_eq!(answer(top, &args, head.len()), None, "{args:?} in {top:?}");
                }
                // A commit is its own ancestor without git, but only a full id of a commit.
                for (name, ancestor, expected) in [
                    ("full commit id", head.as_str(), true),
                    ("ref name", "HEAD", false),
                    ("blob id", blob.as_str(), false),
                    ("missing id", missing.as_str(), false),
                ] {
                    let answer =
                        crate::reuse_ancestry(top, ancestor, ancestor, || Ok::<_, ()>(false));
                    assert_eq!(answer, Ok(expected), "{name} in {top:?}");
                }
            });
        }
        // A folder below the top prints paths relative to itself, so git lists it.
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
