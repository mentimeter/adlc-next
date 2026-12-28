//! Long-lived git writers for one request scope.
//!
//! A statement or an evidence entry writes a blob, one or two trees and a ref. Inside a
//! request scope, each of these writes goes to one git process that stays open for the
//! scope: `hash-object -w --no-filters --stdin-paths` for blobs, `mktree -z --batch` for
//! trees and `update-ref --stdin` for refs. Each process uses the same trusted git and
//! write settings as a one-shot write ([`crate::git_write_command`]). Any answer that is
//! not exactly what the process promises closes it, and the caller runs the one-shot git
//! command instead, so a failure gives git's own result and error text.
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

/// The kind of write that a [`WriteBatch`] takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Blobs,
    Trees,
    Refs,
}

impl Kind {
    fn args(self) -> &'static [&'static str] {
        match self {
            Kind::Blobs => &["hash-object", "-w", "--no-filters", "--stdin-paths"],
            Kind::Trees => &["mktree", "-z", "--batch"],
            Kind::Refs => &["update-ref", "--stdin"],
        }
    }
}

/// A private folder for the file that `hash-object --stdin-paths` reads. It is removed on
/// drop.
struct Scratch(PathBuf);

impl Scratch {
    #[expect(
        clippy::disallowed_methods,
        reason = "a unique temporary folder name reads the system clock"
    )]
    fn new() -> Option<Self> {
        // scratch: allow: production code; a private folder for the blob that git reads.
        let temp = std::env::temp_dir();
        for attempt in 0..16 {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = temp.join(format!(
                "adlc-blobs-{}-{stamp}-{attempt}",
                std::process::id()
            ));
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            match builder.create(&path) {
                Ok(()) => return Some(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return None,
            }
        }
        None
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One open git writer.
pub(crate) struct WriteBatch {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    /// The file that the blob writer reads. Only [`Kind::Blobs`] has one.
    file: Option<(Scratch, PathBuf)>,
}

impl WriteBatch {
    /// Starts the writer of `kind` in `repo`, or `None` when it cannot start.
    pub(crate) fn open(repo: &Path, kind: Kind) -> Option<Self> {
        let file = match kind {
            Kind::Blobs => {
                let scratch = Scratch::new()?;
                let path = scratch.0.join("blob");
                // Git reads the path as one line of its input.
                path.to_str().filter(|path| !path.contains(['\n', '\r']))?;
                Some((scratch, path))
            }
            Kind::Trees | Kind::Refs => None,
        };
        let mut command = crate::git_write_command(repo).ok()?;
        command
            .current_dir(repo)
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(kind.args())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().ok()?;
        #[cfg(test)]
        crate::git::note_start(kind.args()[0]);
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take()?);
        Some(Self {
            child,
            input,
            output,
            file,
        })
    }

    /// Sends `request` and reads up to `lines` answer lines, without their line ends. It
    /// stops at the first line that is not `expected(index, line)`. `None` when the
    /// process can no longer answer.
    fn ask(
        &mut self,
        request: &[u8],
        lines: usize,
        expected: impl Fn(usize, &str) -> bool,
    ) -> Option<Vec<String>> {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return None;
        }
        let input = self.input.as_mut()?;
        input.write_all(request).and_then(|()| input.flush()).ok()?;
        let mut answers = Vec::new();
        for index in 0..lines {
            let mut line = String::new();
            (&mut self.output).take(256).read_line(&mut line).ok()?;
            let Some(line) = line.strip_suffix('\n') else {
                // The process ended or wrote a broken answer.
                return (!answers.is_empty()).then_some(answers);
            };
            let good = expected(index, line);
            answers.push(line.to_string());
            if !good {
                break;
            }
        }
        Some(answers)
    }

    /// The id of the blob with `bytes`, as `git hash-object -w --stdin` writes it.
    pub(crate) fn blob(&mut self, bytes: &[u8]) -> Option<String> {
        let (_, path) = self.file.as_ref()?;
        std::fs::write(path, bytes).ok()?;
        let mut request = path.to_str()?.as_bytes().to_vec();
        request.push(b'\n');
        let answer = self.ask(&request, 1, |_, line| crate::object_id(line))?;
        one_id(answer)
    }

    /// The id of the tree with `entries`, as `git mktree -z` writes it. Each entry ends with
    /// a NUL byte; an empty record ends the tree.
    pub(crate) fn tree(&mut self, entries: &[u8]) -> Option<String> {
        let mut request = entries.to_vec();
        request.push(0);
        let answer = self.ask(&request, 1, |_, line| crate::object_id(line))?;
        one_id(answer)
    }

    /// Runs the ref update `update`, a `update <ref> <new> <old>` line, in one transaction.
    /// The answer lines that git printed, which end at the first that is not `ok`.
    pub(crate) fn update(&mut self, update: &str) -> Option<Vec<String>> {
        const OK: [&str; 3] = ["start: ok", "prepare: ok", "commit: ok"];
        let request = format!("start\n{update}\nprepare\ncommit\n");
        self.ask(request.as_bytes(), OK.len(), |index, line| {
            line == OK[index]
        })
    }
}

fn one_id(answer: Vec<String>) -> Option<String> {
    match <[String; 1]>::try_from(answer) {
        Ok([id]) if crate::object_id(&id) => Some(id),
        _ => None,
    }
}

impl Drop for WriteBatch {
    fn drop(&mut self) {
        // Close the input, so git ends; read what is left, so it cannot block on its output.
        self.input.take();
        if std::io::copy(&mut self.output, &mut std::io::sink()).is_err() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use crate::git::{self, fixtures};
    use std::path::Path;

    /// A result as text, so that an object id and an error compare in one table.
    fn shown(result: Result<String, crate::Error>) -> Result<String, (String, String)> {
        result.map_err(|error| (error.message, error.next))
    }

    /// Each row writes a blob or a tree inside a request, through the request's writer, and
    /// outside one, with one-shot git. Both give the same id or the same error, and a failed
    /// write does not stop the writes after it.
    #[test]
    fn writes_through_the_request_writers_match_one_shot_git() {
        let repo = fixtures::Repo::new();
        let blob = git::blob(&repo.0, b"synthetic statement\n").unwrap();
        let absent = "1".repeat(blob.len());
        let big = vec![b'x'; 2 * 1024 * 1024];
        let blobs: &[&[u8]] = &[
            b"synthetic statement\n",
            b"",
            b"no line end",
            b"a\r\nb\0c\n",
            &big,
        ];
        let trees = [
            format!("100644 blob {blob}\tstatement.json\0"),
            format!("100644 blob {blob}\tb\0100755 blob {blob}\ta\0"),
            format!("100644 blob {absent}\tmissing\0"),
            "not an entry\0".to_string(),
            String::new(),
            format!("100644 blob {blob}\tstatement.json"),
            format!("100644 blob {blob}\tx\0\0"),
            format!("100644 blob {blob}\tagain.json\0"),
        ];
        let one_shot: Vec<_> = blobs
            .iter()
            .map(|bytes| shown(git::blob(&repo.0, bytes)))
            .chain(
                trees
                    .iter()
                    .map(|t| shown(git::tree(&repo.0, t.as_bytes()))),
            )
            .collect();
        let (batched, starts) = git::started(|| {
            crate::reuse_object_reads(|| {
                blobs
                    .iter()
                    .map(|bytes| shown(git::blob(&repo.0, bytes)))
                    .chain(
                        trees
                            .iter()
                            .map(|t| shown(git::tree(&repo.0, t.as_bytes()))),
                    )
                    .collect::<Vec<_>>()
            })
        });
        for (row, (batched, one_shot)) in batched.iter().zip(&one_shot).enumerate() {
            assert_eq!(batched, one_shot, "row {row}");
        }
        assert!(one_shot[..blobs.len() + 2].iter().all(Result::is_ok));
        assert!(starts.contains(&"hash-object".to_string()), "{starts:?}");
        // Without a failure, one process of each kind writes every blob and tree.
        let good = [&trees[0], &trees[1], &trees[7]];
        let (_, starts) = git::started(|| {
            crate::reuse_object_reads(|| {
                for bytes in blobs {
                    git::blob(&repo.0, bytes).unwrap();
                }
                for tree in good {
                    git::tree(&repo.0, tree.as_bytes()).unwrap();
                }
            })
        });
        assert_eq!(starts, ["hash-object", "mktree"]);
        assert_eq!(
            crate::memo::write_count(),
            0,
            "the writers close with the request"
        );
    }

    /// The live value of `reference`.
    fn value(repo: &Path, reference: &str) -> Option<String> {
        let out = fixtures::output(
            repo,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                reference,
            ],
            &[],
        );
        out.status
            .success()
            .then(|| String::from_utf8(out.stdout).unwrap().trim().to_string())
    }

    /// Each row updates a ref with an old value, in two copies of one repository: inside a
    /// request through the request's ref writer, and outside one with one-shot git. Both give
    /// the same result, the same error text and the same ref value.
    #[test]
    fn ref_updates_through_the_request_writer_match_one_shot_git() {
        let repo = fixtures::Repo::new();
        let first = repo.head();
        let second = repo.commit("next.txt", "next\n");
        let absent = "1".repeat(first.len());
        let cert = "refs/adlc/cert/T-1";
        let rows: &[(&str, &str, Option<&str>)] = &[
            (cert, &first, None),
            (cert, &second, None),
            (cert, &second, Some(&first)),
            (cert, &first, Some(&first)),
            (cert, &absent, Some(&second)),
            (cert, &first, Some(&second)),
            ("refs/adlc/other", &second, Some(&first)),
            ("refs/adlc/other", &second, Some(&first[..12])),
            ("refs/adlc/other", &first, None),
        ];
        let batched_repo = repo.copy();
        let one_shot: Vec<_> = rows
            .iter()
            .map(|(name, new, old)| {
                let result = shown(git::update(&repo.0, name, new, *old).map(|()| String::new()));
                (result, value(&repo.0, name))
            })
            .collect();
        let (batched, starts) = git::started(|| {
            crate::reuse_object_reads(|| {
                rows.iter()
                    .map(|(name, new, old)| {
                        let result = shown(
                            git::update(&batched_repo.0, name, new, *old).map(|()| String::new()),
                        );
                        // A read in the request sees the update at once.
                        let read = git::resolve(&batched_repo.0, name).unwrap();
                        assert_eq!(read, value(&batched_repo.0, name), "{name}");
                        (result, read)
                    })
                    .collect::<Vec<_>>()
            })
        });
        for (row, (batched, one_shot)) in batched.iter().zip(&one_shot).enumerate() {
            assert_eq!(batched, one_shot, "row {row}: {:?}", rows[row]);
        }
        assert_eq!(
            one_shot.iter().filter(|(result, _)| result.is_ok()).count(),
            4,
            "{one_shot:?}"
        );
        assert!(starts.contains(&"update-ref".to_string()), "{starts:?}");
        // Without a failure, one process makes every update.
        let fresh = repo.copy();
        let (_, starts) = git::started(|| {
            crate::reuse_object_reads(|| {
                for (new, old) in [
                    (&first, None),
                    (&second, Some(&first)),
                    (&first, Some(&second)),
                ] {
                    git::update(&fresh.0, "refs/adlc/fresh", new, old.map(String::as_str)).unwrap();
                    assert_eq!(
                        git::resolve(&fresh.0, "refs/adlc/fresh").unwrap().as_ref(),
                        Some(new)
                    );
                }
            })
        });
        assert_eq!(starts, ["update-ref"]);
    }

    /// In one request, each statement after the first starts only `commit-tree`: the blob,
    /// the tree, the ref update and the read of the chain go to processes that stay open.
    #[test]
    fn appends_in_one_request_start_only_commit_tree() {
        const TICKET: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";
        let repo = fixtures::Repo::new();
        let digest = crate::subject(&repo.0, "HEAD", None).unwrap();
        let statement = |step: &str| crate::Statement {
            _type: crate::STATEMENT_TYPE.into(),
            subject: vec![crate::Subject {
                name: "change".into(),
                digest: digest.clone(),
            }],
            predicate_type: crate::PREDICATE_TYPE.into(),
            predicate: crate::Predicate {
                eval: false,
                ticket: TICKET.into(),
                step: step.into(),
                result: crate::StepResult::Pass,
                signals: vec![],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence: vec![],
                tool: crate::Tool {
                    version: "0.0.0".into(),
                    policy: None,
                    build: None,
                },
                previous: None,
                time: "2026-01-01T00:00:00Z".into(),
            },
        };
        let steps = [
            "test-first",
            "build",
            "static-checks",
            "review",
            "certificate",
        ];
        let commits = crate::reuse_object_reads(|| {
            steps
                .iter()
                .enumerate()
                .map(|(index, step)| {
                    let (commit, starts) = git::started(|| {
                        crate::append_local(
                            &repo.0,
                            TICKET,
                            statement(step),
                            &crate::Signer::Unsigned,
                        )
                        .unwrap()
                    });
                    if index > 0 {
                        assert_eq!(starts, ["commit-tree"], "{step}");
                    }
                    commit
                })
                .collect::<Vec<_>>()
        });
        let chain = crate::read_chain(&repo.0, TICKET).unwrap();
        assert_eq!(
            chain.iter().map(|e| e.0.clone()).collect::<Vec<_>>(),
            commits
        );
        crate::check_chain(&repo.0, TICKET, &crate::Verify::Unsigned).unwrap();
    }
}
