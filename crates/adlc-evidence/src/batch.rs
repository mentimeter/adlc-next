//! One framed object and ref reader per repository in a request scope.
use crate::Error;
use std::{
    cell::RefCell,
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Stdio},
    rc::Rc,
};

pub(crate) type Objects = Rc<RefCell<HashMap<String, (String, Vec<u8>)>>>;

/// A blob size that a test takes as large: a size check must not keep such a blob.
#[cfg(test)]
pub(crate) const KEEP_BYTES: usize = 1 << 20;

fn failure(reason: impl std::fmt::Display) -> Error {
    Error::new(
        format!("Cannot read a git object through cat-file --batch: {reason}."),
        "Fetch the repository's missing objects, check git, then retry the request.",
    )
}

pub(crate) fn utf8_output(repo: &Path) -> Result<bool, Error> {
    // Git's log output override falls back to commitEncoding, then UTF-8.
    // A present empty value is not an unset key: let Git handle it too.
    // One git process reads both keys. Like `git config --get`, the last value of a
    // key wins.
    let out = crate::git_read_command(repo)?
        .args([
            "config",
            "--null",
            "--get-regexp",
            "^i18n\\.(logoutputencoding|commitencoding)$",
        ])
        .output()
        .map_err(failure)?;
    if out.status.code() == Some(1) {
        return Ok(true);
    }
    if !out.status.success() {
        return Err(failure("cannot read commit output encoding"));
    }
    let invalid = || failure("invalid commit output encoding configuration response");
    let mut log = None;
    let mut commit = None;
    let entries = out.stdout.strip_suffix(&[0]).ok_or_else(invalid)?;
    for entry in entries.split(|b| *b == 0) {
        let (name, value) = match entry.iter().position(|b| *b == b'\n') {
            Some(newline) => (&entry[..newline], &entry[newline + 1..]),
            // A key without `=` has no value line. Git's formatted read handles it.
            None => (entry, b"".as_slice()),
        };
        match name {
            b"i18n.logoutputencoding" => log = Some(value),
            b"i18n.commitencoding" => commit = Some(value),
            _ => return Err(invalid()),
        }
    }
    let value = log.or(commit).ok_or_else(invalid)?;
    Ok(value.eq_ignore_ascii_case(b"utf-8") || value.eq_ignore_ascii_case(b"utf8"))
}

#[cfg(test)]
thread_local! {
    static GRACEFUL_CLOSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The batch's answer for a name.
#[derive(Debug, PartialEq)]
pub(crate) enum RefAnswer {
    /// The name resolves to an object in the object store.
    Found(String),
    /// The name resolves to nothing, or to an object that is not in the object store.
    Missing,
    /// Any other answer, such as an ambiguous short id.
    Other,
}

pub(crate) struct Batch {
    id: u64,
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    objects: Objects,
    oid_width: usize,
}

impl Batch {
    /// Opens the batch. `oid_width` is the full object id width of `repo`, as
    /// [`crate::memo::full_width`] reads it; `None` refuses.
    pub(crate) fn new(
        repo: &Path,
        objects: Objects,
        oid_width: Option<usize>,
    ) -> Result<Self, Error> {
        let oid_width =
            oid_width.ok_or_else(|| failure("cannot determine repository object format"))?;
        let mut child = crate::git_read_command(repo)?
            .args(["cat-file", "--batch-command"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(failure)?;
        #[cfg(test)]
        crate::git::SPAWNS.set(crate::git::SPAWNS.get() + 1);
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        trace(
            serde_json::json!({"event":"adlc_batch_open", "id":id, "repo":repo.display().to_string()}),
        );
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().expect("piped batch output"));
        Ok(Self {
            id,
            child,
            input,
            output,
            objects,
            oid_width,
        })
    }

    #[cfg(test)]
    pub(crate) fn read(&mut self, oid: &str, kind: &str) -> Result<Vec<u8>, Error> {
        self.read_if_kind(oid, kind)?
            .ok_or_else(|| failure("object type does not match"))
    }

    pub(crate) fn read_if_kind(&mut self, oid: &str, kind: &str) -> Result<Option<Vec<u8>>, Error> {
        // A 40-character name can be an abbreviation in a SHA-256 repository.
        // Let the ordinary git path resolve it; never send it to the batch.
        if oid.len() != self.oid_width {
            return Ok(None);
        }
        let (actual, bytes) = self.read_object(oid)?;
        Ok((actual == kind).then_some(bytes))
    }

    /// The type and bytes of the object with the full id `oid`, whatever its type. A name
    /// of another width is not sent to git.
    pub(crate) fn read_any(&mut self, oid: &str) -> Result<Option<(String, Vec<u8>)>, Error> {
        if oid.len() != self.oid_width {
            return Ok(None);
        }
        self.read_object(oid).map(Some)
    }

    /// The type and size of the object with the full id `oid`, whatever its type. The batch
    /// asks git for the header alone, so a size check reads and keeps no object bytes.
    pub(crate) fn size(&mut self, oid: &str) -> Result<Option<(String, usize)>, Error> {
        if oid.len() != self.oid_width {
            return Ok(None);
        }
        if let Some((kind, bytes)) = self.objects.borrow().get(oid) {
            return Ok(Some((kind.clone(), bytes.len())));
        }
        if self.child.try_wait().map_err(failure)?.is_some() {
            return Err(failure("batch process exited before the object request"));
        }
        let input = self.input.as_mut().expect("open batch input");
        writeln!(input, "info {oid}").map_err(failure)?;
        input.flush().map_err(failure)?;
        let (kind, size) = header(&mut self.output, oid, None)?;
        Ok(Some((kind, size)))
    }

    fn read_object(&mut self, oid: &str) -> Result<(String, Vec<u8>), Error> {
        if let Some(object) = self.objects.borrow().get(oid).cloned() {
            return Ok(object);
        }
        self.request(oid)?;
        let (kind, bytes) = response(&mut self.output, oid, None)?;
        self.objects
            .borrow_mut()
            .insert(oid.to_string(), (kind.clone(), bytes.clone()));
        Ok((kind, bytes))
    }

    /// Sends the request for `oid` to the batch.
    fn request(&mut self, oid: &str) -> Result<(), Error> {
        if self.child.try_wait().map_err(failure)?.is_some() {
            return Err(failure("batch process exited before the object request"));
        }
        trace(serde_json::json!({"event":"adlc_batch_request", "oid":oid, "batch":self.id}));
        writeln!(
            self.input.as_mut().expect("open batch input"),
            "contents {oid}"
        )
        .map_err(failure)?;
        self.input
            .as_mut()
            .expect("open batch input")
            .flush()
            .map_err(failure)?;
        Ok(())
    }

    /// The object id that `name` names, as git resolves it now: git reads the ref again for
    /// each name, so the answer sees every ref change, also one by this thread. An error
    /// means that the batch can no longer answer.
    pub(crate) fn ref_id(&mut self, name: &str) -> Result<RefAnswer, ()> {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return Err(());
        }
        let input = self.input.as_mut().ok_or(())?;
        writeln!(input, "info {name}")
            .and_then(|()| input.flush())
            .map_err(drop)?;
        let mut line = String::new();
        (&mut self.output)
            .take(512)
            .read_line(&mut line)
            .map_err(drop)?;
        let line = line.strip_suffix('\n').ok_or(())?;
        if line.strip_suffix(" missing") == Some(name) {
            return Ok(RefAnswer::Missing);
        }
        if line.strip_suffix(" ambiguous") == Some(name) {
            return Ok(RefAnswer::Other);
        }
        match line.split(' ').collect::<Vec<_>>().as_slice() {
            [oid, _, size] if crate::object_id(oid) && size.parse::<u64>().is_ok() => {
                Ok(RefAnswer::Found((*oid).to_string()))
            }
            _ => Err(()),
        }
    }

    /// The message bytes of the commit `oid` when git prints them as they are stored, given
    /// that its output encoding is UTF-8 ([`crate::memo::message`] checks that). `None`
    /// sends the read to git's formatted-message read.
    pub(crate) fn message(&mut self, oid: &str) -> Result<Option<Vec<u8>>, Error> {
        let Some(raw) = self.read_if_kind(oid, "commit")? else {
            return Ok(None);
        };
        if canonical_tree(&raw, oid.len()).is_none()
            || raw
                .split(|b| *b == b'\n')
                .take_while(|line| !line.is_empty())
                .any(|line| line.starts_with(b"encoding "))
        {
            return Ok(None);
        }
        let Some(start) = raw.windows(2).position(|w| w == b"\n\n") else {
            return Ok(None);
        };
        let message = &raw[start + 2..];
        if message.contains(&0) || message.starts_with(&[0xef, 0xbb, 0xbf]) {
            return Ok(None);
        }
        Ok(Some(message.to_vec()))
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
        trace(
            serde_json::json!({"event":"adlc_batch_closed", "id":self.id, "reaped":reaped, "success":success}),
        );
    }
}

fn response(
    reader: &mut impl BufRead,
    oid: &str,
    kind: Option<&str>,
) -> Result<(String, Vec<u8>), Error> {
    let (object_kind, size) = header(reader, oid, kind)?;
    Ok((object_kind, body(reader, size)?))
}

/// The type and size in the header line of the batch's answer for `oid`.
fn header(
    reader: &mut impl BufRead,
    oid: &str,
    kind: Option<&str>,
) -> Result<(String, usize), Error> {
    let mut header = String::new();
    reader.take(256).read_line(&mut header).map_err(failure)?;
    let fields: Vec<_> = header.trim_end_matches('\n').split(' ').collect();
    let [actual, object_kind, size] = fields.as_slice() else {
        return Err(failure("missing object or invalid batch header"));
    };
    if *actual != oid || kind.is_some_and(|kind| *object_kind != kind) || !header.ends_with('\n') {
        return Err(failure(
            "object id or type does not match the full-id request",
        ));
    }
    let size: usize = size.parse().map_err(failure)?;
    Ok((object_kind.to_string(), size))
}

/// The `size` content bytes of an answer, after its header line.
fn body(reader: &mut impl BufRead, size: usize) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(failure)?;
    bytes.resize(size, 0);
    reader.read_exact(&mut bytes).map_err(failure)?;
    terminator(reader)?;
    Ok(bytes)
}

/// The line break that ends each answer of the batch.
fn terminator(reader: &mut impl BufRead) -> Result<(), Error> {
    let mut newline = [0];
    reader.read_exact(&mut newline).map_err(failure)?;
    if newline != [b'\n'] {
        return Err(failure("invalid batch object terminator"));
    }
    Ok(())
}

// Test-only protocol diagnostics. Normal builds neither inspect the trace path
// nor write these events. They count actual stdin requests, not cache lookups.
pub(crate) fn trace(event: serde_json::Value) {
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

fn canonical_tree(raw: &[u8], width: usize) -> Option<&str> {
    if !matches!(width, 40 | 64) {
        return None;
    }
    let mut lines = raw.split_inclusive(|b| *b == b'\n').peekable();
    let tree = lines.next()?.strip_suffix(b"\n")?.strip_prefix(b"tree ")?;
    let full_id = |oid: &[u8]| {
        oid.len() == width
            && oid
                .iter()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
    };
    if !full_id(tree) {
        return None;
    }
    while lines
        .peek()
        .is_some_and(|line| line.starts_with(b"parent "))
    {
        let parent = lines.next()?;
        if !full_id(&parent.strip_suffix(b"\n")?[b"parent ".len()..]) {
            return None;
        }
    }
    // Fast-path only ordinary Git-written headers. Let Git decide the validity
    // of truncated or noncanonical identity/header layouts too.
    let author = lines
        .next()?
        .strip_prefix(b"author ")?
        .strip_suffix(b"\n")?;
    let committer = lines
        .next()?
        .strip_prefix(b"committer ")?
        .strip_suffix(b"\n")?;
    if author.contains(&0) || committer.contains(&0) {
        return None;
    }
    std::str::from_utf8(tree).ok()
}

pub(crate) fn statement(repo: &Path, commit: &str, raw: &[u8]) -> Option<Result<Vec<u8>, Error>> {
    if !crate::memo::active() || crate::git_deadline().is_some() {
        return None;
    }
    Some((|| {
        // Git, not a second parser, owns unusual commit and tree semantics.
        let legacy = || crate::chain::read_statement(repo, commit);
        let Some(tree) = canonical_tree(raw, commit.len()) else {
            return legacy();
        };
        let Some(tree) = crate::memo::maybe_object(repo, tree, "tree").expect("active scope")?
        else {
            return legacy();
        };
        let Some(blob) = tree.strip_prefix(b"100644 statement.json\0") else {
            return legacy();
        };
        if blob.len() != commit.len() / 2 {
            return legacy();
        }
        let oid: String = blob.iter().map(|b| format!("{b:02x}")).collect();
        match crate::memo::maybe_object(repo, &oid, "blob").expect("full blob id")? {
            Some(bytes) => Ok(bytes),
            None => legacy(),
        }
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
        let mut batch = Batch::new(
            &repo.0,
            Objects::default(),
            crate::memo::full_width(&repo.0),
        )
        .unwrap();
        writeln!(batch.input.as_mut().unwrap(), "contents {}", oid.trim()).unwrap();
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
        let raw = format!(
            "tree {}\nauthor Synthetic <author@example.org> 0 +0000\ncommitter Synthetic <author@example.org> 0 +0000\n\nSynthetic message\n",
            oid.trim()
        );
        let commit = fixtures::git_bytes(
            &repo.0,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            raw.as_bytes(),
        );
        let commit = String::from_utf8(commit).unwrap();
        crate::reuse_object_reads(|| {
            assert_eq!(
                statement(&repo.0, commit.trim(), raw.as_bytes())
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
            response(&mut valid.as_bytes(), &oid, Some("blob"))
                .unwrap()
                .1,
            b"x\0y"
        );
        for frame in [
            format!("{oid} missing\n"),
            format!("{oid} tree 3\nabc\n"),
            format!("{} blob 3\nabc\n", "b".repeat(40)),
            format!("{oid} blob 4\nabc"),
            format!("{oid} blob 3\nabc!"),
        ] {
            assert!(response(&mut frame.as_bytes(), &oid, Some("blob")).is_err());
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
        let mut batch = Batch::new(
            &repo.0,
            Objects::default(),
            crate::memo::full_width(&repo.0),
        )
        .unwrap();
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
