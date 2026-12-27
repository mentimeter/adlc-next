//! Core adapter over [`adlc_evidence::ignore_baseline`] and [`adlc_signals::drop_baseline_exempt`].

use crate::{git::Repo, refusal::Refusal, state};
use adlc_evidence::GitReader;
use adlc_evidence::ignore_baseline as inner;
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Debug, PartialEq)]
pub(crate) struct Baseline(inner::Baseline);

fn refusal(error: inner::Error) -> Refusal {
    Refusal::new(error.code, error.message, error.next)
}

/// The baseline a clean check uses: the current files at `start`, the saved file of
/// this branch's open run later, or `None`, which exempts nothing.
pub(crate) fn for_step(repo: &Repo, step: &str) -> Result<Option<Baseline>, Refusal> {
    if step == "start" {
        return current(repo).map(Some);
    }
    let Some(run) = repo
        .branch
        .as_deref()
        .and_then(|branch| state::find_run(&repo.common_dir, branch))
        .filter(|run| run.status == state::RunStatus::Open)
    else {
        return Ok(None);
    };
    Ok(inner::saved(&state::run_dir(&repo.common_dir, &run.run)).map(Baseline))
}

/// Drops from `diff` each untracked file or nested repository that the baseline in the
/// run folder `dir` exempts, by the rules of [`Baseline::apply`]. The signals then read
/// the same change as the clean check. A path that is tracked now always stays.
pub(crate) fn drop_exempt(
    top: &Path,
    dir: &Path,
    diff: &mut adlc_signals::Diff,
) -> Result<(), Refusal> {
    adlc_signals::drop_baseline_exempt(top, dir, diff).map_err(refusal)
}

/// Saves the baseline in a new run folder. A tree without untracked ignore files and
/// without locally hidden files writes nothing.
pub(crate) fn save(dir: &Path, baseline: &Baseline) -> Result<(), Refusal> {
    inner::save(dir, &baseline.0).map_err(refusal)
}

pub(crate) fn current(repo: &Repo) -> Result<Baseline, Refusal> {
    inner::current(&repo.top, &repo.common_dir)
        .map(Baseline)
        .map_err(refusal)
}

impl Baseline {
    /// A start repair must not commit an untracked root ignore file as its own work.
    pub(crate) fn exclude_root_ignore(&mut self) {
        self.0.exclude_root_ignore();
    }

    /// The notice for the start reply that names the locally hidden files `start`
    /// accepted, or `None` when there are none.
    pub(crate) fn local_notice(&self) -> Option<String> {
        let local = self.0.local_ignored();
        if local.is_empty() {
            return None;
        }
        let sources: Vec<&str> = local
            .values()
            .map(|file| file.source.as_str())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let paths: Vec<&str> = local.keys().map(String::as_str).collect();
        Some(format!(
            "Start accepted untracked files that only {} hides: {}. A later step counts each of them that changes.",
            sources.join(" or "),
            crate::statements::list_paths(&paths)
        ))
    }

    /// Says why a listed path is a change when only a local source hides it.
    pub(crate) fn explain(&self, path: &str) -> String {
        self.0.explain(path)
    }

    /// Drops saved, unchanged ignore files and locally hidden files from `untracked`.
    /// Adds to `changed` each file the ignore files hide that is new or changed since
    /// start.
    pub(crate) fn apply(
        &self,
        reader: &GitReader,
        top: &Path,
        untracked: &mut Vec<String>,
        changed: &mut Vec<String>,
    ) -> Result<(), Refusal> {
        self.0
            .apply(reader, top, untracked, changed)
            .map_err(refusal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A committed root ignore file, plus OpenCode's own untracked one with the
    /// files it hides.
    fn repo() -> (crate::testutil::Scratch, Repo) {
        let tmp = crate::testutil::temp_repo("ignore-baseline");
        let top = tmp.to_path_buf();
        write(&top, ".gitignore", "*.log\n");
        crate::testutil::git(&top, &["add", ".gitignore"]).unwrap();
        crate::testutil::git(&top, &["commit", "--quiet", "-m", "base"]).unwrap();
        write(
            &top,
            ".opencode/.gitignore",
            "deps\nsettings.json\n.gitignore\n",
        );
        write(&top, ".opencode/settings.json", "{}\n");
        write(&top, ".opencode/deps/a/lib.txt", "a\n");
        write(&top, "debug.log", "committed rules hide this\n");
        let repo = Repo {
            common_dir: top.join(".git"),
            top,
            branch: Some("master".to_owned()),
        };
        (tmp, repo)
    }

    fn changes(repo: &Repo, baseline: &Baseline) -> Vec<String> {
        let reader = GitReader::open(&repo.top).unwrap();
        let mut untracked = reader.untracked().unwrap();
        let mut changed = Vec::new();
        baseline
            .apply(&reader, &repo.top, &mut untracked, &mut changed)
            .unwrap();
        changed.extend(untracked);
        changed.sort();
        changed
    }

    /// The paths of the signal diff against HEAD, without and with the saved baseline.
    fn diff_paths(repo: &Repo, baseline: &Baseline) -> (Vec<String>, Vec<String>) {
        let dir = repo.top.join(".git/run");
        std::fs::create_dir_all(&dir).unwrap();
        save(&dir, baseline).unwrap();
        let mut diff = adlc_signals::read_diff(&repo.top, Some("HEAD")).unwrap();
        let paths = |diff: &adlc_signals::Diff| {
            let mut paths: Vec<String> = diff.files.iter().map(|f| f.path.clone()).collect();
            paths.sort();
            paths
        };
        let all = paths(&diff);
        drop_exempt(&repo.top, &dir, &mut diff).unwrap();
        (all, paths(&diff))
    }

    #[test]
    fn start_saves_the_ignore_file_and_the_files_it_hides_but_not_committed_ignores() {
        let (_tmp, repo) = repo();
        let baseline = current(&repo).unwrap();
        assert_eq!(
            baseline.0.ignore_files().keys().collect::<Vec<_>>(),
            [".opencode/.gitignore"]
        );
        assert_eq!(
            baseline.0.hidden().keys().collect::<Vec<_>>(),
            [".opencode/deps/a/lib.txt", ".opencode/settings.json"]
        );
        assert_eq!(changes(&repo, &baseline), Vec::<String>::new());
        // The signal diff drops the same unchanged files.
        let (all, kept) = diff_paths(&repo, &baseline);
        assert_eq!(
            all,
            [
                ".opencode/.gitignore",
                ".opencode/deps/a/lib.txt",
                ".opencode/settings.json"
            ]
        );
        assert_eq!(kept, Vec::<String>::new());
    }

    #[test]
    fn a_change_after_start_still_counts() {
        type Change = fn(&Path);
        let cases: [(&str, Change); 5] = [
            (".opencode/settings.json", |top| {
                write(top, ".opencode/settings.json", "{\"edited\":1}\n")
            }),
            (".opencode/deps/b.txt", |top| {
                write(top, ".opencode/deps/b.txt", "new\n")
            }),
            (".opencode/.gitignore", |top| {
                write(
                    top,
                    ".opencode/.gitignore",
                    "deps\nsettings.json\n.gitignore\nsrc\n",
                )
            }),
            ("src/.gitignore", |top| {
                write(top, "src/.gitignore", ".gitignore\n")
            }),
            ("notes.txt", |top| {
                write(top, "notes.txt", "plain untracked file\n")
            }),
        ];
        for (expected, change) in cases {
            let (_tmp, repo) = repo();
            let baseline = current(&repo).unwrap();
            change(&repo.top);
            assert!(
                changes(&repo, &baseline)
                    .iter()
                    .any(|path| path == expected),
                "{expected}: {:?}",
                changes(&repo, &baseline)
            );
            // The signal diff keeps it too, so it still raises its signals.
            let (_, kept) = diff_paths(&repo, &baseline);
            assert!(
                kept.iter().any(|path| path == expected),
                "{expected}: {kept:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_execute_bit_on_a_hidden_file_counts() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, repo) = repo();
        let baseline = current(&repo).unwrap();
        let path = repo.top.join(".opencode/settings.json");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(changes(&repo, &baseline), [".opencode/settings.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_ignored_directory_refuses_instead_of_checking_an_alias() {
        use std::os::unix::ffi::OsStringExt;
        let (_tmp, repo) = repo();
        write(&repo.top, ".opencode/.gitignore", ".gitignore\n*/\n");
        let baseline = current(&repo).unwrap();
        let invalid = repo
            .top
            .join(".opencode")
            .join(std::ffi::OsString::from_vec(vec![0xff]));
        if let Err(error) = std::fs::create_dir_all(&invalid) {
            // APFS rejects byte names that are not UTF-8. The byte parser test in
            // adlc-evidence still exercises the fail-closed path on those filesystems.
            #[cfg(target_os = "macos")]
            if error.raw_os_error() == Some(92) {
                eprintln!(
                    "This filesystem rejects non-UTF-8 names; checked the raw Git fields instead."
                );
                return;
            }
            panic!("cannot create synthetic path: {error}");
        }
        std::fs::write(invalid.join("new.txt"), "new\n").unwrap();
        write(&repo.top, ".opencode/\u{fffd}/different.txt", "alias\n");
        let reader = GitReader::open(&repo.top).unwrap();
        let mut untracked = reader.untracked().unwrap();
        let error = baseline
            .apply(&reader, &repo.top, &mut untracked, &mut Vec::new())
            .unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(error.message.contains("not UTF-8"), "{error:?}");
    }

    #[test]
    fn a_configured_excludes_file_is_named_as_the_source() {
        let (_tmp, repo) = repo();
        write(&repo.top, ".git/local-ignore", "scratch.txt\n");
        crate::testutil::git(
            &repo.top,
            &["config", "core.excludesFile", ".git/local-ignore"],
        )
        .unwrap();
        write(&repo.top, "scratch.txt", "owner notes\n");
        let baseline = current(&repo).unwrap();
        assert_eq!(
            baseline
                .0
                .local_ignored()
                .get("scratch.txt")
                .map(|f| f.source.as_str()),
            Some(inner::EXCLUDES_FILE)
        );
        assert_eq!(changes(&repo, &baseline), Vec::<String>::new());
        let (all, kept) = diff_paths(&repo, &baseline);
        assert!(all.iter().any(|path| path == "scratch.txt"), "{all:?}");
        assert_eq!(kept, Vec::<String>::new());
    }

    #[test]
    fn a_saved_baseline_keeps_local_files_and_reads_older_files() {
        let (_tmp, repo) = repo();
        std::fs::remove_file(repo.top.join(".opencode/.gitignore")).unwrap();
        write(&repo.top, ".git/info/exclude", ".opencode/\n");
        let baseline = current(&repo).unwrap();
        assert!(baseline.0.ignore_files().is_empty());
        let dir = repo.top.join(".git/run");
        std::fs::create_dir_all(&dir).unwrap();
        save(&dir, &baseline).unwrap();
        let saved: inner::Baseline =
            serde_json::from_slice(&std::fs::read(dir.join(inner::FILE)).unwrap()).unwrap();
        assert_eq!(saved, baseline.0);
        let older = format!(
            r#"{{"schema":"{}","ignoreFiles":{{}},"hidden":{{}}}}"#,
            inner::SCHEMA
        );
        let older: inner::Baseline = serde_json::from_str(&older).unwrap();
        assert!(older.local_ignored().is_empty());
    }

    #[test]
    fn a_run_without_a_saved_baseline_exempts_nothing() {
        let (_tmp, repo) = repo();
        assert_eq!(for_step(&repo, "build").unwrap(), None);
    }

    #[test]
    fn a_nested_repository_hidden_by_an_untracked_ignore_file_counts_when_it_moves() {
        const NESTED: &str = ".opencode/deps/nested";
        fn commit(dir: &Path) {
            let file = dir.join("next.txt");
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            std::fs::write(&file, text + "next\n").unwrap();
            crate::testutil::git(dir, &["add", "next.txt"]).unwrap();
            crate::testutil::git(dir, &["commit", "--quiet", "-m", "next"]).unwrap();
        }
        let standalone = |top: &Path| {
            let dir = top.join(NESTED);
            std::fs::create_dir_all(&dir).unwrap();
            crate::testutil::git(&dir, &["init", "--quiet"]).unwrap();
            crate::testutil::git(&dir, &["config", "user.name", "Test"]).unwrap();
            crate::testutil::git(&dir, &["config", "user.email", "test@example.invalid"]).unwrap();
            commit(&dir);
        };
        let worktree = |top: &Path| {
            let dir = top.join(NESTED);
            crate::testutil::git(
                top,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    "--detach",
                    dir.to_str().unwrap(),
                    "HEAD",
                ],
            )
            .unwrap();
        };
        let repoint_gitfile = |dir: &Path| {
            let mut bytes = std::fs::read(dir.join(".git")).unwrap();
            bytes.push(b'\n');
            std::fs::write(dir.join(".git"), bytes).unwrap();
        };
        type Step = fn(&Path);
        let cases: [(&str, Step, Step); 3] = [
            (
                "advance HEAD of a standalone repository",
                standalone,
                commit,
            ),
            ("advance HEAD of a linked worktree", worktree, commit),
            (
                "re-point the .git file of a linked worktree",
                worktree,
                repoint_gitfile,
            ),
        ];
        for (name, setup, change) in cases {
            let (_tmp, repo) = repo();
            setup(&repo.top);
            let baseline = current(&repo).unwrap();
            assert!(
                baseline.0.hidden().contains_key(".opencode/deps/nested/"),
                "{name}: {:?}",
                baseline.0.hidden()
            );
            assert_eq!(changes(&repo, &baseline), Vec::<String>::new(), "{name}");
            change(&repo.top.join(NESTED));
            assert_eq!(
                changes(&repo, &baseline),
                [".opencode/deps/nested/"],
                "{name}"
            );
            let (_, kept) = diff_paths(&repo, &baseline);
            assert!(kept.iter().any(|path| path == NESTED), "{name}: {kept:?}");
        }
    }

    #[test]
    fn locally_excluded_nested_repositories_fingerprint_and_detect_changes() {
        let init_nested = |dir: &Path, commit: bool| {
            std::fs::create_dir_all(dir).unwrap();
            crate::testutil::git(dir, &["init", "--quiet"]).unwrap();
            crate::testutil::git(dir, &["config", "user.name", "Test"]).unwrap();
            crate::testutil::git(dir, &["config", "user.email", "test@example.invalid"]).unwrap();
            if commit {
                write(dir, "seed.txt", "v1\n");
                crate::testutil::git(dir, &["add", "seed.txt"]).unwrap();
                crate::testutil::git(dir, &["commit", "--quiet", "-m", "seed"]).unwrap();
            }
        };

        // 1. Standalone .git/ nested repo hidden by .git/info/exclude: accepted even when dirty,
        // dropped from read_diff (which strips trailing `/`), and flagged if HEAD advances.
        let (_tmp1, repo1) = repo();
        std::fs::remove_dir_all(repo1.top.join(".opencode")).unwrap();
        let stdlib = repo1.top.join("cache/stdlib");
        init_nested(&stdlib, true);
        write(&stdlib, "dirty.txt", "untracked inside nested repo\n");
        write(&repo1.top, ".git/info/exclude", "cache/\n");

        let baseline = current(&repo1).unwrap();
        assert_eq!(
            baseline
                .0
                .local_ignored()
                .get("cache/stdlib/")
                .map(|f| f.source.as_str()),
            Some(inner::INFO_EXCLUDE)
        );
        assert_eq!(changes(&repo1, &baseline), Vec::<String>::new());
        let (all, kept) = diff_paths(&repo1, &baseline);
        assert_eq!(all, ["cache/stdlib"]);
        assert_eq!(kept, Vec::<String>::new());

        // Dirty edits inside the nested repo do not change the fingerprint, while advancing HEAD does.
        write(&stdlib, "dirty.txt", "edited inside nested repo\n");
        assert_eq!(changes(&repo1, &baseline), Vec::<String>::new());

        write(&stdlib, "seed.txt", "v2\n");
        crate::testutil::git(&stdlib, &["add", "seed.txt"]).unwrap();
        crate::testutil::git(&stdlib, &["commit", "--quiet", "-m", "advance"]).unwrap();
        assert_eq!(changes(&repo1, &baseline), ["cache/stdlib/"]);
        let (_, kept) = diff_paths(&repo1, &baseline);
        assert_eq!(kept, ["cache/stdlib"]);

        // Replacing the nested repo with plain files (removing .git) exposes its files as changes.
        std::fs::remove_dir_all(stdlib.join(".git")).unwrap();
        assert!(
            changes(&repo1, &baseline)
                .iter()
                .any(|path| path == "cache/stdlib/seed.txt")
        );

        // 2. Unborn HEAD nested repo is recorded as `unborn` and detected once it gains a commit.
        let (_tmp2, repo2) = repo();
        std::fs::remove_dir_all(repo2.top.join(".opencode")).unwrap();
        let unborn = repo2.top.join("cache/unborn");
        init_nested(&unborn, false);
        write(&repo2.top, ".git/info/exclude", "cache/\n");
        let baseline2 = current(&repo2).unwrap();
        assert!(baseline2.0.local_ignored().contains_key("cache/unborn/"));
        assert_eq!(changes(&repo2, &baseline2), Vec::<String>::new());
        write(&unborn, "first.txt", "hi\n");
        crate::testutil::git(&unborn, &["add", "first.txt"]).unwrap();
        crate::testutil::git(&unborn, &["commit", "--quiet", "-m", "first"]).unwrap();
        assert_eq!(changes(&repo2, &baseline2), ["cache/unborn/"]);

        // 3. Linked worktree (.git gitfile) hidden by .git/info/exclude: accepted, dropped from
        // read_diff, and flagged when HEAD advances or its .git gitfile changes.
        let (_tmp3, repo3) = repo();
        std::fs::remove_dir_all(repo3.top.join(".opencode")).unwrap();
        let wt = repo3.top.join(".worktrees/other");
        crate::testutil::git(
            &repo3.top,
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                wt.to_str().unwrap(),
                "HEAD",
            ],
        )
        .unwrap();
        write(&repo3.top, ".git/info/exclude", ".worktrees/\n");
        let baseline3 = current(&repo3).unwrap();
        assert_eq!(
            baseline3
                .0
                .local_ignored()
                .get(".worktrees/other/")
                .map(|f| f.source.as_str()),
            Some(inner::INFO_EXCLUDE)
        );
        assert_eq!(changes(&repo3, &baseline3), Vec::<String>::new());
        crate::statements::require_clean_with_baseline(
            &repo3,
            "start",
            (
                crate::retroactive::entry::DIRTY_NEXT,
                crate::retroactive::entry::DIRTY_HIDDEN_NEXT,
            ),
        )
        .unwrap();
        let (all3, kept3) = diff_paths(&repo3, &baseline3);
        assert_eq!(all3, [".worktrees/other"]);
        assert_eq!(kept3, Vec::<String>::new());

        let original_gitfile = std::fs::read(wt.join(".git")).unwrap();
        let mut padded_gitfile = original_gitfile.clone();
        padded_gitfile.push(b'\n');
        std::fs::write(wt.join(".git"), &padded_gitfile).unwrap();
        assert_eq!(changes(&repo3, &baseline3), [".worktrees/other/"]);
        std::fs::write(wt.join(".git"), &original_gitfile).unwrap();
        assert_eq!(changes(&repo3, &baseline3), Vec::<String>::new());

        write(&wt, "wt.txt", "worktree commit\n");
        crate::testutil::git(&wt, &["add", "wt.txt"]).unwrap();
        crate::testutil::git(&wt, &["commit", "--quiet", "-m", "wt commit"]).unwrap();
        assert_eq!(changes(&repo3, &baseline3), [".worktrees/other/"]);

        // 4. Nested repo hidden by core.excludesFile is accepted with EXCLUDES_FILE as source,
        // while a nested repo under .adlc/changes/ stays refused.
        let (_tmp4, repo4) = repo();
        std::fs::remove_dir_all(repo4.top.join(".opencode")).unwrap();
        write(
            &repo4.top,
            ".git/local-ignore",
            "tool-cache/\n.adlc/changes/old/\n",
        );
        crate::testutil::git(
            &repo4.top,
            &["config", "core.excludesFile", ".git/local-ignore"],
        )
        .unwrap();
        init_nested(&repo4.top.join("tool-cache/pkg"), true);
        init_nested(&repo4.top.join(".adlc/changes/old/nested"), true);
        let baseline4 = current(&repo4).unwrap();
        assert_eq!(
            baseline4
                .0
                .local_ignored()
                .get("tool-cache/pkg/")
                .map(|f| f.source.as_str()),
            Some(inner::EXCLUDES_FILE)
        );
        assert!(
            !baseline4
                .0
                .local_ignored()
                .contains_key(".adlc/changes/old/nested/")
        );
        assert_eq!(
            baseline4
                .0
                .refused_local()
                .get(".adlc/changes/old/nested/")
                .map(String::as_str),
            Some(inner::EXCLUDES_FILE)
        );

        // 5. Unexcluded nested repo at start refuses with nested-repo guidance, not `git stash`.
        let (_tmp5, repo5) = repo();
        std::fs::remove_dir_all(repo5.top.join(".opencode")).unwrap();
        init_nested(&repo5.top.join("cache/unexcluded"), true);
        let err = crate::statements::require_clean_with_baseline(
            &repo5,
            "start",
            (
                crate::retroactive::entry::DIRTY_NEXT,
                crate::retroactive::entry::DIRTY_HIDDEN_NEXT,
            ),
        )
        .unwrap_err();
        assert_eq!(err.code, "uncommitted-changes");
        assert!(err.message.contains("cache/unexcluded/"), "{err:?}");
        assert!(err.next.contains(".git/info/exclude"), "{err:?}");
        assert!(
            err.next.contains("owner can relocate nested repositories"),
            "{err:?}"
        );
        assert!(
            err.next
                .contains("`git stash` does not save nested repositories."),
            "{err:?}"
        );
        write(&repo5.top, ".git/info/exclude", "cache/unexcluded/\n");
        crate::statements::require_clean_with_baseline(
            &repo5,
            "start",
            (
                crate::retroactive::entry::DIRTY_NEXT,
                crate::retroactive::entry::DIRTY_HIDDEN_NEXT,
            ),
        )
        .unwrap();
    }

    /// A committed README and nothing else, discovered as the repository `Repo`.
    fn plain_repo(label: &str) -> (crate::testutil::Scratch, Repo) {
        let tmp = crate::testutil::temp_repo(label);
        write(&tmp, "README.md", "Base docs\n");
        crate::testutil::git(&tmp, &["add", "README.md"]).unwrap();
        crate::testutil::git(&tmp, &["commit", "--quiet", "-m", "base"]).unwrap();
        let repo = crate::git::discover(&tmp).unwrap();
        (tmp, repo)
    }

    /// An open run on this branch with `baseline` saved in its run folder.
    fn open_run(repo: &Repo, baseline: &Baseline) -> String {
        let run = "T-01J0000000000000000000000A".to_owned();
        let dir = state::run_dir(&repo.common_dir, &run);
        std::fs::create_dir_all(&dir).unwrap();
        let st: state::RunState = serde_json::from_value(serde_json::json!({
            "run": run,
            "request": "Edit README.md",
            "branch": repo.branch.clone(),
            "session": "s",
            "open": 0,
            "status": "open",
            "waiting_for": "agent",
            "questions": [],
            "answers": [],
            "flail": {},
        }))
        .unwrap();
        state::save_atomic(&dir, &st).unwrap();
        save(&dir, baseline).unwrap();
        run
    }

    fn nested(dir: &Path, commit: bool) {
        std::fs::create_dir_all(dir).unwrap();
        crate::testutil::git(dir, &["init", "--quiet"]).unwrap();
        crate::testutil::git(dir, &["config", "user.name", "Test"]).unwrap();
        crate::testutil::git(dir, &["config", "user.email", "test@example.invalid"]).unwrap();
        if commit {
            write(dir, "entry.txt", "seed\n");
            crate::testutil::git(dir, &["add", "entry.txt"]).unwrap();
            crate::testutil::git(dir, &["commit", "--quiet", "-m", "Seed"]).unwrap();
        }
    }

    /// The local-exclude rows of `planning/start-ignore.jsonl`, checked at the clean check
    /// where the rule lives, without a `serve` process for each row.
    #[test]
    fn local_exclude_vector_cases_hold_at_start_and_done() {
        use crate::retroactive::entry::{DIRTY_HIDDEN_NEXT, DIRTY_NEXT};
        use crate::statements::{DONE_CLEAN_NEXT, require_clean_with_baseline};
        let clean_at_start = |repo: &Repo| {
            require_clean_with_baseline(repo, "start", (DIRTY_NEXT, DIRTY_HIDDEN_NEXT))
        };
        let clean_at_done =
            |repo: &Repo| require_clean_with_baseline(repo, "build", DONE_CLEAN_NEXT);

        // A plain untracked file hidden only by .git/info/exclude is accepted and named.
        let (_tmp, repo) = plain_repo("local-exclude-accepted");
        write(&repo.top, ".git/info/exclude", "bin/*.mjs\n");
        write(&repo.top, "bin/x.mjs", "owner file\n");
        let baseline = current(&repo).unwrap();
        let notice = baseline.local_notice().unwrap();
        assert!(
            notice.contains("only .git/info/exclude hides: bin/x.mjs."),
            "{notice}"
        );
        clean_at_start(&repo).unwrap();

        // A new file hidden only by .git/info/exclude counts after start; the saved one does not.
        let (_tmp, repo) = plain_repo("local-exclude-new-file");
        write(&repo.top, ".git/info/exclude", "bin/*.mjs\n");
        write(&repo.top, "bin/x.mjs", "owner file\n");
        let baseline = current(&repo).unwrap();
        open_run(&repo, &baseline);
        write(&repo.top, "bin/y.mjs", "new file\n");
        let error = clean_at_done(&repo).unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(error.message.contains("bin/y.mjs"), "{error:?}");
        assert!(!error.message.contains("bin/x.mjs"), "{error:?}");
        std::fs::remove_file(repo.top.join("bin/y.mjs")).unwrap();
        clean_at_done(&repo).unwrap();

        // A changed file hidden only by .git/info/exclude counts with the source named; restored
        // bytes pass again.
        let (_tmp, repo) = plain_repo("local-exclude-changed-file");
        write(&repo.top, ".git/info/exclude", "bin/*.mjs\n");
        write(&repo.top, "bin/x.mjs", "owner file\n");
        let baseline = current(&repo).unwrap();
        open_run(&repo, &baseline);
        write(&repo.top, "bin/x.mjs", "changed after start\n");
        let error = clean_at_done(&repo).unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(
            error
                .message
                .contains("bin/x.mjs (changed since start; ignored only by .git/info/exclude)"),
            "{error:?}"
        );
        write(&repo.top, "bin/x.mjs", "owner file\n");
        clean_at_done(&repo).unwrap();

        // A run file hidden only by .git/info/exclude is never exempt, at start.
        let (_tmp, repo) = plain_repo("local-exclude-run-file");
        write(&repo.top, ".git/info/exclude", ".adlc/changes/old/\n");
        write(&repo.top, ".adlc/changes/old/spec.md", "old run\n");
        let error = clean_at_start(&repo).unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(
            error
                .message
                .contains(".adlc/changes/old/spec.md (ignored only by .git/info/exclude)"),
            "{error:?}"
        );
        assert!(!repo.common_dir.join("adlc-next/runs").exists());

        // A path with glob characters keeps its meaning as data.
        let (_tmp, repo) = plain_repo("local-exclude-unusual-name");
        write(&repo.top, ".git/info/exclude", "bin/\n");
        write(&repo.top, "bin/odd [name] *.mjs", "owner file\n");
        let notice = current(&repo).unwrap().local_notice().unwrap();
        assert!(
            notice.contains("only .git/info/exclude hides: bin/odd [name] *.mjs."),
            "{notice}"
        );
        clean_at_start(&repo).unwrap();

        // A leading colon in a name is a path, not a pattern attribute.
        let (_tmp, repo) = plain_repo("local-exclude-colon-name");
        write(&repo.top, ".git/info/exclude", "/:x.mjs\n");
        write(&repo.top, ":x.mjs", "owner file\n");
        let baseline = current(&repo).unwrap();
        open_run(&repo, &baseline);
        write(&repo.top, ":x.mjs", "changed after start\n");
        let error = clean_at_done(&repo).unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(
            error
                .message
                .contains(":x.mjs (changed since start; ignored only by .git/info/exclude)"),
            "{error:?}"
        );
        write(&repo.top, ":x.mjs", "owner file\n");
        clean_at_done(&repo).unwrap();

        // A nested repository hidden by .git/info/exclude is accepted and named.
        let (_tmp, repo) = plain_repo("local-exclude-nested-accepted");
        nested(&repo.top.join("cache/nested"), true);
        write(&repo.top, ".git/info/exclude", "cache/\n");
        let baseline = current(&repo).unwrap();
        let notice = baseline.local_notice().unwrap();
        assert!(
            notice.contains("only .git/info/exclude hides: cache/nested/."),
            "{notice}"
        );
        open_run(&repo, &baseline);
        clean_at_done(&repo).unwrap();

        // Advancing the nested repository counts; its folder and source are named.
        let (_tmp, repo) = plain_repo("local-exclude-nested-changed");
        nested(&repo.top.join("cache/nested"), true);
        write(&repo.top, ".git/info/exclude", "cache/\n");
        let baseline = current(&repo).unwrap();
        open_run(&repo, &baseline);
        let at = repo.top.join("cache/nested");
        write(&at, "entry.txt", "updated\n");
        crate::testutil::git(&at, &["add", "entry.txt"]).unwrap();
        crate::testutil::git(&at, &["commit", "--quiet", "-m", "Update"]).unwrap();
        let error = clean_at_done(&repo).unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(
            error
                .message
                .contains("cache/nested/ (changed since start; ignored only by .git/info/exclude)"),
            "{error:?}"
        );

        // A nested repository under the run folder hidden only by .git/info/exclude is refused
        // at start, and never exempt.
        let (_tmp, repo) = plain_repo("local-exclude-nested-run-file");
        nested(&repo.top.join(".adlc/changes/old/nested"), true);
        write(&repo.top, ".git/info/exclude", ".adlc/changes/old/\n");
        let error = clean_at_start(&repo).unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(
            error
                .message
                .contains(".adlc/changes/old/nested/ (ignored only by .git/info/exclude)"),
            "{error:?}"
        );

        // An unexcluded nested repository is refused at start with the local-exclude guidance.
        let (_tmp, repo) = plain_repo("local-exclude-unexcluded-nested");
        nested(&repo.top.join("cache/nested"), true);
        let error = clean_at_start(&repo).unwrap_err();
        assert_eq!(error.code, "uncommitted-changes");
        assert!(error.message.contains("cache/nested/"), "{error:?}");
        assert!(
            error.next.contains(
                "Move the nested repository out of the checkout, or add its folder to `.git/info/exclude`, then retry. `git stash` does not save nested repositories."
            ),
            "{error:?}"
        );
    }
}
