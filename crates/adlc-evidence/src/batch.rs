//! One framed object reader per repository in a request scope.
use crate::Error;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Stdio},
};

fn failure(reason: impl std::fmt::Display) -> Error {
    Error::new(
        format!("Cannot read a git object through cat-file --batch: {reason}."),
        "Fetch the repository's missing objects, check git, then retry the request.",
    )
}

#[cfg(test)]
thread_local! {
    static GRACEFUL_CLOSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) struct Batch {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    objects: HashMap<String, (String, Vec<u8>)>,
}

impl Batch {
    pub(crate) fn new(repo: &Path) -> Result<Self, Error> {
        let mut child = crate::git_read_command(repo)?
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(failure)?;
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().expect("piped batch output"));
        Ok(Self {
            child,
            input,
            output,
            objects: HashMap::new(),
        })
    }

    pub(crate) fn read(&mut self, oid: &str, kind: &str) -> Result<Vec<u8>, Error> {
        if let Some((stored_kind, bytes)) = self.objects.get(oid) {
            return if stored_kind == kind {
                Ok(bytes.clone())
            } else {
                Err(failure("object type does not match"))
            };
        }
        if self.child.try_wait().map_err(failure)?.is_some() {
            return Err(failure("batch process exited before the object request"));
        }
        trace(serde_json::json!({"event":"adlc_batch_request", "oid":oid}));
        writeln!(self.input.as_mut().expect("open batch input"), "{oid}").map_err(failure)?;
        self.input
            .as_mut()
            .expect("open batch input")
            .flush()
            .map_err(failure)?;
        let bytes = response(&mut self.output, oid, kind)?;
        self.objects
            .insert(oid.to_string(), (kind.to_string(), bytes.clone()));
        Ok(bytes)
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.input.take();
        // EOF lets Git-for-Windows wrappers wait for their real worker. Killing
        // only the wrapper can leave that worker holding the repository open.
        // Drain unread object bytes too: otherwise a protocol error can leave git
        // blocked on a full stdout pipe instead of observing stdin's EOF.
        if std::io::copy(&mut self.output, &mut std::io::sink()).is_err() {
            let _ = self.child.kill();
        }
        let status = self.child.wait();
        #[cfg(test)]
        if status.as_ref().is_ok_and(|status| status.success()) {
            GRACEFUL_CLOSES.set(GRACEFUL_CLOSES.get() + 1);
        }
        let reaped = status.is_ok();
        let success = status.is_ok_and(|status| status.success());
        trace(serde_json::json!({"event":"adlc_batch_closed", "reaped":reaped, "success":success}));
    }
}

fn response(reader: &mut impl BufRead, oid: &str, kind: &str) -> Result<Vec<u8>, Error> {
    let mut header = String::new();
    reader.take(256).read_line(&mut header).map_err(failure)?;
    let fields: Vec<_> = header.trim_end_matches('\n').split(' ').collect();
    let [actual, object_kind, size] = fields.as_slice() else {
        return Err(failure("missing object or invalid batch header"));
    };
    if *actual != oid || *object_kind != kind || !header.ends_with('\n') {
        return Err(failure(
            "object id or type does not match the full-id request",
        ));
    }
    let size: usize = size.parse().map_err(failure)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(failure)?;
    bytes.resize(size, 0);
    reader.read_exact(&mut bytes).map_err(failure)?;
    let mut newline = [0];
    reader.read_exact(&mut newline).map_err(failure)?;
    if newline != [b'\n'] {
        return Err(failure("invalid batch object terminator"));
    }
    Ok(bytes)
}

// Test-only protocol diagnostics. Normal builds neither inspect the trace path
// nor write these events. They count actual stdin requests, not cache lookups.
fn trace(event: serde_json::Value) {
    #[cfg(feature = "test-trace")]
    if let Some(path) =
        std::env::var_os("GIT_TRACE2_EVENT").filter(|path| Path::new(path).is_absolute())
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let line = format!("{event}\n");
        let _ = file.write_all(line.as_bytes());
    }
    #[cfg(not(feature = "test-trace"))]
    let _ = event;
}

pub(crate) fn statement(repo: &Path, commit: &str, raw: &[u8]) -> Option<Result<Vec<u8>, Error>> {
    if !crate::memo::active() {
        return None;
    }
    Some((|| {
        let invalid = || {
            Error::new(
                format!(
                    "Certificate commit {commit}: the tree must contain only statement.json as a regular file."
                ),
                "Restore the original certificate ref, then check the chain again.",
            )
        };
        let trees: Vec<_> = raw
            .split(|b| *b == b'\n')
            .take_while(|line| !line.is_empty())
            .filter_map(|line| line.strip_prefix(b"tree "))
            .collect();
        let [tree] = trees.as_slice() else {
            return Err(invalid());
        };
        let tree = std::str::from_utf8(tree).map_err(|_| invalid())?;
        if tree.len() != commit.len() {
            return Err(invalid());
        }
        let tree = crate::memo::object(repo, tree, "tree").ok_or_else(invalid)??;
        let space = tree.iter().position(|b| *b == b' ').ok_or_else(invalid)?;
        let mode = &tree[..space];
        if mode.is_empty() || !mode.iter().all(|b| (b'0'..=b'7').contains(b)) {
            return Err(invalid());
        }
        let mode = u32::from_str_radix(std::str::from_utf8(mode).map_err(|_| invalid())?, 8)
            .map_err(|_| invalid())?;
        // ls-tree normalizes non-executable regular modes (including 100600)
        // to 100644. Match that check, not just the canonical tree spelling.
        if mode & 0o170000 != 0o100000 || mode & 0o100 != 0 {
            return Err(invalid());
        }
        let blob = tree[space + 1..]
            .strip_prefix(b"statement.json\0")
            .ok_or_else(invalid)?;
        if blob.len() != commit.len() / 2 {
            return Err(invalid());
        }
        let oid: String = blob.iter().map(|b| format!("{b:02x}")).collect();
        crate::memo::object(repo, &oid, "blob").ok_or_else(invalid)?
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::fixtures::{self, Repo};

    #[test]
    fn batch_shutdown_drains_queued_output_and_waits_for_a_successful_exit() {
        let repo = Repo::new();
        let bytes = vec![b'x'; 1024 * 1024];
        let oid = fixtures::git_bytes(&repo.0, &["hash-object", "-w", "--stdin"], &bytes);
        let oid = String::from_utf8(oid).unwrap();
        let mut batch = Batch::new(&repo.0).unwrap();
        writeln!(batch.input.as_mut().unwrap(), "{}", oid.trim()).unwrap();
        batch.input.as_mut().unwrap().flush().unwrap();
        GRACEFUL_CLOSES.set(0);
        drop(batch);
        assert_eq!(
            GRACEFUL_CLOSES.get(),
            1,
            "batch shutdown must drain stdout and wait, not kill Git's wrapper"
        );
    }

    #[test]
    fn tree_mode_normalization_matches_ls_tree() {
        let repo = Repo::new();
        let blob = fixtures::git_bytes(
            &repo.0,
            &["hash-object", "-w", "--stdin"],
            b"synthetic bytes\n",
        );
        let blob = String::from_utf8(blob).unwrap();
        let blob = blob.trim();
        let mut tree = b"100600 statement.json\0".to_vec();
        for pair in blob.as_bytes().chunks_exact(2) {
            tree.push(u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap());
        }
        let oid = fixtures::git_bytes(
            &repo.0,
            &["hash-object", "--literally", "-t", "tree", "-w", "--stdin"],
            &tree,
        );
        let oid = String::from_utf8(oid).unwrap();
        assert!(fixtures::git(&repo.0, &["ls-tree", oid.trim()]).starts_with("100644 blob "));
        let raw = format!("tree {}\n\nSynthetic message\n", oid.trim());
        crate::reuse_object_reads(|| {
            assert_eq!(
                statement(&repo.0, &"a".repeat(blob.len()), raw.as_bytes())
                    .unwrap()
                    .unwrap(),
                b"synthetic bytes\n"
            );
        });
    }

    #[test]
    fn framing_requires_exact_id_type_size_and_newline() {
        let oid = "a".repeat(40);
        let valid = format!("{oid} blob 3\nx\0y\n");
        assert_eq!(
            response(&mut valid.as_bytes(), &oid, "blob").unwrap(),
            b"x\0y"
        );
        for frame in [
            format!("{oid} missing\n"),
            format!("{oid} tree 3\nabc\n"),
            format!("{} blob 3\nabc\n", "b".repeat(40)),
            format!("{oid} blob 4\nabc"),
            format!("{oid} blob 3\nabc!"),
        ] {
            assert!(response(&mut frame.as_bytes(), &oid, "blob").is_err());
        }
    }

    #[test]
    fn open_batch_reads_appended_objects_and_retries_missing_objects() {
        let repo = Repo::new();
        let head = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        crate::reuse_object_reads(|| {
            crate::memo::object(&repo.0, &head, "commit")
                .unwrap()
                .unwrap();
            let absent = "0".repeat(head.len());
            assert!(
                crate::memo::object(&repo.0, &absent, "commit")
                    .unwrap()
                    .is_err()
            );
            assert!(
                crate::memo::object(&repo.0, &absent, "commit")
                    .unwrap()
                    .is_err()
            );
            let later = repo.commit("later.txt", "Synthetic later object\n");
            assert_eq!(crate::memo::batch_count(), 0, "errors must close the batch");
            let raw = crate::memo::object(&repo.0, &later, "commit")
                .unwrap()
                .unwrap();
            assert_eq!(
                raw,
                fixtures::git_bytes(&repo.0, &["cat-file", "commit", &later], &[])
            );
            let newest = repo.commit("newest.txt", "Another object\n");
            assert!(
                crate::memo::object(&repo.0, &newest, "commit")
                    .unwrap()
                    .is_ok()
            );
        });
        assert!(crate::memo::object(&repo.0, &head, "commit").is_none());
        assert_eq!(crate::memo::batch_count(), 0);
    }

    #[test]
    fn dead_child_returns_an_error_and_unwinding_closes_the_scope() {
        let repo = Repo::new();
        let head = fixtures::git(&repo.0, &["rev-parse", "HEAD"]);
        let mut batch = Batch::new(&repo.0).unwrap();
        batch.child.kill().unwrap();
        batch.child.wait().unwrap();
        assert!(batch.read(&head, "commit").is_err());
        drop(batch);
        let result = std::panic::catch_unwind(|| {
            crate::reuse_object_reads(|| {
                crate::memo::object(&repo.0, &head, "commit")
                    .unwrap()
                    .unwrap();
                assert_eq!(crate::memo::batch_count(), 1);
                panic!("synthetic batch unwind");
            })
        });
        assert!(result.is_err());
        assert_eq!(crate::memo::batch_count(), 0);
    }
}
