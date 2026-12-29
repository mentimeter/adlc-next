use adlc_conformance::fixture::Scratch;
use adlc_signals::*;
use std::{path::Path, process::Command};

fn config_hooks_supported(test: &str, top: &Path) -> bool {
    let output = git_command(top)
        .args([
            "-c",
            "hook.probe.command=true",
            "-c",
            "hook.probe.event=pre-commit",
            "hook",
            "list",
            "pre-commit",
        ])
        .output()
        .unwrap();
    let supported =
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("probe");
    if !supported {
        adlc_conformance::test_env::skip_for_missing_git_feature(
            test,
            "run `hook.<name>.command` hooks",
        );
    }
    supported
}

#[test]
fn working_tree_diff_does_not_run_config_hooks() {
    let top = repo("diff-config-hooks");
    if !config_hooks_supported("working_tree_diff_does_not_run_config_hooks", &top) {
        return;
    }
    std::fs::write(top.join("a.rs"), "base\n").unwrap();
    commit(&top);
    let marker = top.join(".git/planted-hook-ran");
    git(
        &top,
        &[
            "config",
            "hook.planted.one.command",
            &format!(": > '{}'", marker.display()),
        ],
    );
    git(
        &top,
        &["config", "hook.planted.one.event", "post-index-change"],
    );
    std::fs::OpenOptions::new()
        .write(true)
        .open(top.join("a.rs"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
        .unwrap();
    assert!(read_diff(&top, Some("HEAD")).unwrap().files.is_empty());
    assert!(!marker.exists(), "config-defined diff hook ran");
}

#[test]
fn flagged_crlf_checkout_matches_person_autocrlf() {
    let name = "flagged_crlf_checkout_matches_person_autocrlf";
    if let Some(top) = std::env::var_os("ADLC_FLAGGED_REPO") {
        let accepts = std::env::var("ADLC_FLAGGED_ACCEPTS").unwrap() == "true";
        assert_eq!(read_diff(Path::new(&top), Some("HEAD")).is_ok(), accepts);
        return;
    }
    let top = repo("flagged-crlf");
    std::fs::write(top.join("a.rs"), "base\n").unwrap();
    commit(&top);
    git(&top, &["update-index", "--assume-unchanged", "a.rs"]);
    let config = top.join(".git/person-config");
    for setting in ["true", "false"] {
        git(
            &top,
            &[
                "config",
                "--file",
                config.to_str().unwrap(),
                "core.autocrlf",
                setting,
            ],
        );
        for edited in [false, true] {
            std::fs::write(
                top.join("a.rs"),
                if edited { "edit\r\n" } else { "base\r\n" },
            )
            .unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &format!("git_diff::{name}"), "--nocapture"])
                .env("ADLC_FLAGGED_REPO", &top)
                .env(
                    "ADLC_FLAGGED_ACCEPTS",
                    (setting == "true" && !edited).to_string(),
                )
                .env("GIT_CONFIG_GLOBAL", &config)
                .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
                .env(
                    "GIT_CONFIG_SYSTEM",
                    if cfg!(windows) { "NUL" } else { "/dev/null" },
                )
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            adlc_conformance::test_env::assert_ran_one_test(&output);
        }
    }
}

#[cfg(unix)]
#[test]
fn flagged_mode_and_type_changes_refuse() {
    use std::os::unix::fs::PermissionsExt;
    let top = repo("flagged-mode-type");
    std::fs::write(top.join("a.rs"), "base\n").unwrap();
    commit(&top);
    git(&top, &["update-index", "--skip-worktree", "a.rs"]);
    std::fs::set_permissions(top.join("a.rs"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(read_diff(&top, Some("HEAD")).is_err());
    std::fs::remove_file(top.join("a.rs")).unwrap();
    std::os::unix::fs::symlink("base\n", top.join("a.rs")).unwrap();
    assert!(read_diff(&top, Some("HEAD")).is_err());
    std::fs::remove_file(top.join("a.rs")).unwrap();
    std::fs::write(top.join("a.rs"), "base\n").unwrap();
    let output = git_command(&top)
        .args(["rev-parse", "HEAD:a.rs"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let oid = String::from_utf8(output.stdout).unwrap();
    git(
        &top,
        &["update-index", "--cacheinfo", "100755", oid.trim(), "a.rs"],
    );
    git(
        &top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Synthetic executable",
        ],
    );
    git(&top, &["update-index", "--skip-worktree", "a.rs"]);
    std::fs::set_permissions(top.join("a.rs"), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(read_diff(&top, Some("HEAD")).is_err());
}

#[test]
fn flagged_link_replaced_by_regular_file_matches_only_on_windows() {
    let top = repo("flagged-link-type");
    std::fs::write(top.join("a.rs"), "base\n").unwrap();
    commit(&top);
    let output = git_command(&top)
        .args(["rev-parse", "HEAD:a.rs"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let oid = String::from_utf8(output.stdout).unwrap();
    git(
        &top,
        &["update-index", "--cacheinfo", "120000", oid.trim(), "a.rs"],
    );
    git(
        &top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Synthetic link mode",
        ],
    );
    git(&top, &["update-index", "--skip-worktree", "a.rs"]);
    assert_eq!(read_diff(&top, Some("HEAD")).is_ok(), cfg!(windows));
}

#[test]
fn diff_ignores_replaced_base_tree() {
    let top = repo("signals-replaced-tree");
    std::fs::write(top.join("a.rs"), "fn value() -> u8 { 1 }\n").unwrap();
    commit(&top);
    let base = oid(&top);
    std::fs::write(top.join("a.rs"), "fn value() -> u8 { 2 }\n").unwrap();
    commit(&top);
    git(
        &top,
        &["replace", &format!("{base}^{{tree}}"), "HEAD^{tree}"],
    );
    let diff = read_diff(&top, Some(&base)).unwrap();
    let file = diff.files.iter().find(|f| f.path == "a.rs").unwrap();
    assert_eq!(file.old.as_deref(), Some("fn value() -> u8 { 1 }\n"));
    assert_eq!(file.new.as_deref(), Some("fn value() -> u8 { 2 }\n"));
}
fn git(top: &Path, args: &[&str]) {
    let out = git_command(top)
        .args(args)
        .current_dir(top)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
fn git_command(top: &Path) -> Command {
    let mut command = adlc_conformance::test_env::git();
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    command
        .current_dir(top)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        );
    command
}

#[test]
fn ignore_stat_matching_content_is_read() {
    let top = repo("signals-ignore-stat-matching");
    std::fs::write(top.join("a.rs"), "a\n").unwrap();
    commit(&top);
    let base = oid(&top);
    std::fs::write(top.join("a.rs"), "b\n").unwrap();
    commit(&top);
    git(&top, &["config", "core.ignoreStat", "true"]);
    git(&top, &["update-index", "--really-refresh"]);
    let diff = read_diff(&top, Some(&base)).unwrap();
    assert!(
        diff.files
            .iter()
            .any(|f| f.path == "a.rs" && f.new.as_deref() == Some("b\n"))
    );
    assert!(read_diff(&top, Some("HEAD")).unwrap().files.is_empty());
}

#[test]
fn skip_worktree_matching_content_is_read() {
    let top = repo("signals-skip-matching");
    std::fs::write(top.join("a.rs"), "a\n").unwrap();
    commit(&top);
    git(&top, &["update-index", "--skip-worktree", "a.rs"]);
    assert!(read_diff(&top, Some("HEAD")).unwrap().files.is_empty());
}

#[test]
fn flagged_edit_still_refuses() {
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        let top = repo("signals-flagged-edit");
        std::fs::write(top.join("a.rs"), "a\n").unwrap();
        commit(&top);
        git(&top, &["update-index", flag, "a.rs"]);
        std::fs::write(top.join("a.rs"), "b\n").unwrap();
        let error = read_diff(&top, Some("HEAD")).unwrap_err().to_string();
        assert!(
            error.contains("git update-index --no-assume-unchanged --no-skip-worktree"),
            "{error}"
        );
    }
}

#[test]
fn malformed_tree_paths_are_refused_before_reading_the_worktree() {
    use std::io::Write;
    use std::process::Stdio;

    let top = repo("signals-malformed-tree");
    std::fs::write(top.join("fixture.rs"), "fixture\n").unwrap();
    commit(&top);
    let blob = git_command(&top)
        .args(["rev-parse", "HEAD:fixture.rs"])
        .output()
        .unwrap();
    assert!(blob.status.success());
    let blob = String::from_utf8(blob.stdout).unwrap();
    let blob: Vec<_> = blob
        .trim()
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    for path in ["../escape", ".git/config", "a/./x"] {
        let mut tree = format!("100644 {path}\0").into_bytes();
        tree.extend_from_slice(&blob);
        let mut child = git_command(&top)
            .args(["hash-object", "-t", "tree", "--literally", "-w", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&tree).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let tree = String::from_utf8(output.stdout).unwrap();
        let error = read_diff(&top, Some(tree.trim())).unwrap_err().to_string();
        assert!(error.contains("read-tree"), "{path}: {error}");
        assert!(error.contains("invalid path"), "{path}: {error}");
    }
}

#[test]
fn flagged_submodule_with_moved_head_refuses() {
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        let source = repo("signals-flagged-module-source");
        commit(&source);
        let top = repo("signals-flagged-module");
        git(
            &top,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                source.to_str().unwrap(),
                "module",
            ],
        );
        commit(&top);
        git(&top, &["update-index", flag, "module"]);
        read_diff(&top, Some("HEAD")).unwrap();
        std::fs::write(top.join("module/change.rs"), "fn changed() {}\n").unwrap();
        commit(&top.join("module"));
        let error = read_diff(&top, Some("HEAD")).unwrap_err().to_string();
        assert!(error.contains("module"), "{flag}: {error}");
        assert!(
            error.contains("git update-index --no-assume-unchanged --no-skip-worktree"),
            "{flag}: {error}"
        );
    }
}

#[test]
fn submodule_ignore_settings_do_not_hide_a_committed_bump() {
    for setting in ["local", "diff", "gitmodules"] {
        let source = repo("signals-module-source");
        commit(&source);
        let top = repo("signals-module-ignore");
        git(
            &top,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                source.to_str().unwrap(),
                "module",
            ],
        );
        commit(&top);
        let base = oid(&top);
        std::fs::write(top.join("module/change.rs"), "fn changed() {}\n").unwrap();
        commit(&top.join("module"));
        commit(&top);
        match setting {
            "local" => git(&top, &["config", "submodule.module.ignore", "all"]),
            "diff" => git(&top, &["config", "diff.ignoreSubmodules", "all"]),
            _ => git(
                &top,
                &[
                    "config",
                    "-f",
                    ".gitmodules",
                    "submodule.module.ignore",
                    "all",
                ],
            ),
        }
        let diff = read_diff(&top, Some(&base)).unwrap();
        assert!(diff.files.iter().any(|f| f.path == "module" && f.binary));
        assert!(
            diff_rules(&diff, &RepoRules::default())
                .raised
                .iter()
                .any(|s| s.id == SignalId::BehaviorChange),
            "{setting}"
        );
    }
}

fn index_flag_refuses_instead_of_hiding_committed_changes(flag: &str) {
    let top = repo("signals-index-flags");
    std::fs::write(top.join("change.rs"), "fn before() {}\n").unwrap();
    commit(&top);
    let base = oid(&top);
    std::fs::write(top.join("change.rs"), "fn after() {}\n").unwrap();
    commit(&top);
    git(&top, &["update-index", flag, "change.rs"]);
    // Make the index's cached stat hide the worktree from a base diff.
    std::fs::write(top.join("change.rs"), "fn before() {}\n").unwrap();
    let error = read_diff(&top, Some(&base)).unwrap_err().to_string();
    assert!(error.contains("change.rs"), "{flag}: {error}");
    assert!(
        error.contains("git update-index --no-assume-unchanged --no-skip-worktree"),
        "{flag}: {error}"
    );
}

#[test]
fn index_flags_refuse_instead_of_hiding_committed_changes() {
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        index_flag_refuses_instead_of_hiding_committed_changes(flag);
    }
}

#[test]
fn sparse_checkout_allows_absent_skip_worktree_files() {
    let top = repo("signals-sparse");
    std::fs::create_dir_all(top.join("kept")).unwrap();
    std::fs::create_dir_all(top.join("omitted")).unwrap();
    std::fs::write(top.join("kept/change.rs"), "fn before() {}\n").unwrap();
    std::fs::write(top.join("omitted/change.rs"), "fn omitted() {}\n").unwrap();
    commit(&top);
    git(&top, &["sparse-checkout", "set", "kept"]);
    assert!(!top.join("omitted/change.rs").exists());
    std::fs::write(top.join("kept/change.rs"), "fn after() {}\n").unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].path, "kept/change.rs");
}

#[test]
fn local_clean_filters_are_disabled_even_when_required() {
    for attribute_file in [".gitattributes", ".git/info/attributes"] {
        let top = repo("signals-clean-filter");
        std::fs::write(top.join("change.rs"), "fn before() {}\n").unwrap();
        commit(&top);
        std::fs::write(top.join(attribute_file), "change.rs filter=fixture\n").unwrap();
        git(
            &top,
            &[
                "config",
                "filter.fixture.clean",
                "echo ran > .git/filter-ran; cat",
            ],
        );
        git(&top, &["config", "filter.fixture.required", "true"]);
        std::fs::write(top.join("change.rs"), "fn after() {}\n").unwrap();
        // First prove this fixture really invokes the filter with ordinary git.
        git(&top, &["diff", "HEAD", "--", "change.rs"]);
        assert!(top.join(".git/filter-ran").exists());
        std::fs::remove_file(top.join(".git/filter-ran")).unwrap();
        let diff = read_diff(&top, Some("HEAD")).unwrap();
        assert!(!top.join(".git/filter-ran").exists(), "{attribute_file}");
        let file = diff.files.iter().find(|f| f.path == "change.rs").unwrap();
        assert_eq!(file.old.as_deref(), Some("fn before() {}\n"));
        assert_eq!(file.new.as_deref(), Some("fn after() {}\n"));
    }
}

#[test]
fn diff_attributes_and_textconv_do_not_change_file_list_or_bytes() {
    let top = repo("signals-diff-attributes");
    for name in ["plain.rs", "binary.rs", "driver.rs"] {
        std::fs::write(top.join(name), "fn before() {}\n").unwrap();
    }
    commit(&top);
    std::fs::write(
        top.join(".git/info/attributes"),
        "plain.rs -diff\nbinary.rs binary\ndriver.rs diff=fixture\n",
    )
    .unwrap();
    git(
        &top,
        &[
            "config",
            "diff.fixture.textconv",
            "echo ran > .git/textconv-ran; cat",
        ],
    );
    for name in ["plain.rs", "binary.rs", "driver.rs"] {
        std::fs::write(top.join(name), "fn after() {}\n").unwrap();
    }
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files.len(), 3);
    for file in diff.files {
        assert_eq!(file.old.as_deref(), Some("fn before() {}\n"));
        assert_eq!(file.new.as_deref(), Some("fn after() {}\n"));
    }
    assert!(!top.join(".git/textconv-ran").exists());
}

#[cfg(unix)]
#[test]
fn local_filemode_false_does_not_hide_executable_changes() {
    use std::os::unix::fs::PermissionsExt;
    let top = repo("signals-ignore-filemode");
    std::fs::write(top.join("README.md"), "synthetic\n").unwrap();
    std::fs::set_permissions(
        top.join("README.md"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    commit(&top);
    git(&top, &["config", "core.fileMode", "false"]);
    std::fs::set_permissions(
        top.join("README.md"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].status, Status::ModeOnly);
}
fn repo(label: &str) -> Scratch {
    let path = adlc_conformance::target_scratch!(label);
    git(&path, &["init", "--quiet", "--initial-branch=master"]);
    path
}
fn commit(top: &Path) {
    git(top, &["add", "."]);
    git(
        top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "Fixture",
        ],
    );
}
#[test]
fn untracked_files_in_unborn_repository_are_in_the_diff() {
    let top = repo("signals-unborn");
    std::fs::write(top.join("README.md"), "Docs\n").unwrap();
    let diff = read_diff(&top, None).unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].status, Status::Added);
    assert!(diff_rules(&diff, &RepoRules::default()).raised.is_empty());
}
#[test]
fn staged_rename_checks_both_paths() {
    let top = repo("signals-rename");
    std::fs::create_dir_all(top.join(".github/workflows")).unwrap();
    std::fs::write(top.join(".github/workflows/ci.yml"), "run: true\n").unwrap();
    commit(&top);
    git(&top, &["mv", ".github/workflows/ci.yml", "README.md"]);
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert!(diff.files[0].status.renamed_from().is_some());
    let signals = diff_rules(&diff, &RepoRules::default()).raised;
    assert!(signals.iter().any(|s| s.id == SignalId::TrustRootChange));
    assert!(signals.iter().any(|s| s.id == SignalId::BehaviorChange));
}
#[test]
fn deletion_and_untracked_binary_are_changes() {
    let top = repo("signals-delete");
    std::fs::write(top.join("x.rs"), "fn x() {}\n").unwrap();
    commit(&top);
    std::fs::remove_file(top.join("x.rs")).unwrap();
    std::fs::write(top.join("asset.bin"), [0, 1, 2]).unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert!(diff.files.iter().any(|f| f.status == Status::Deleted));
    assert!(diff.files.iter().any(|f| f.binary));
    assert_eq!(
        diff_rules(&diff, &RepoRules::default()).raised[0].id,
        SignalId::BehaviorChange
    );
}
/// A NUL byte or a byte that is not UTF-8 makes a file binary. A code file still gives its
/// text to the rules that read text, so such a byte hides no added ignore marker.
#[test]
fn binary_bytes_do_not_hide_the_text_of_a_code_file() {
    for extra in [&b"// \0\n"[..], &b"// caf\xe9\n"[..]] {
        let top = repo("signals-binary-code");
        std::fs::write(top.join("x.rs"), "fn x() {}\nfn legacy_export() {}\n").unwrap();
        commit(&top);
        let mut new = b"// eslint-disable-next-line no-console\nfn x() {}\n".to_vec();
        new.extend_from_slice(extra);
        std::fs::write(top.join("x.rs"), &new).unwrap();
        std::fs::write(top.join("shot.png"), [0x89, 0x50, 0x00, 0xff]).unwrap();
        let diff = read_diff(&top, Some("HEAD")).unwrap();
        let code = diff.files.iter().find(|f| f.path == "x.rs").unwrap();
        assert!(code.binary, "{diff:?}");
        assert!(
            code.new
                .as_deref()
                .is_some_and(|text| text.contains("fn x() {}")),
            "{diff:?}"
        );
        let image = diff.files.iter().find(|f| f.path == "shot.png").unwrap();
        assert!(image.binary && image.new.is_none(), "{diff:?}");
        let raised: Vec<_> = diff_rules(&diff, &RepoRules::default())
            .raised
            .into_iter()
            .map(|signal| signal.id)
            .collect();
        for id in [
            SignalId::BehaviorChange,
            SignalId::LintIgnore,
            SignalId::Removal,
        ] {
            assert!(raised.contains(&id), "{id:?}: {raised:?}");
        }
    }
}
#[test]
fn one_byte_that_is_not_utf8_does_not_hide_the_text_of_a_text_file() {
    let top = repo("signals-binary-text");
    commit(&top);
    for (path, line) in [
        ("deploy.sh", "echo step"),
        ("Makefile", "\t@echo step"),
        ("Dockerfile", "RUN echo step"),
    ] {
        let mut bytes = format!("{line} one\n").into_bytes();
        bytes.extend_from_slice(b"# caf\xe9\n");
        bytes.extend_from_slice(format!("{line} two\n").as_bytes());
        std::fs::write(top.join(path), &bytes).unwrap();
    }
    // A mostly unreadable file has no text: a NUL byte in its first bytes.
    std::fs::write(top.join("blob.dat"), b"\x89PNG\0\xff\nmore\n").unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    for (path, line) in [
        ("deploy.sh", "echo step"),
        ("Makefile", "\t@echo step"),
        ("Dockerfile", "RUN echo step"),
    ] {
        let file = diff.files.iter().find(|f| f.path == path).unwrap();
        assert!(file.binary, "{path}: {diff:?}");
        let text = file
            .new
            .as_deref()
            .unwrap_or_else(|| panic!("{path} has text"));
        assert_eq!(
            text,
            format!("{line} one\n# caf\u{fffd}\n{line} two\n"),
            "{path}"
        );
    }
    let blob = diff.files.iter().find(|f| f.path == "blob.dat").unwrap();
    assert!(blob.binary && blob.new.is_none(), "{diff:?}");
}
#[test]
fn mostly_unreadable_lines_need_a_nul_byte_in_the_first_bytes_or_a_majority() {
    use adlc_signals::{UNREADABLE_PREFIX_BYTES, mostly_unreadable};
    let lines = |text: &'static [u8]| text.split(|byte| *byte == b'\n');
    assert!(!mostly_unreadable(lines(b"one\ncaf\xe9\nthree\n")));
    assert!(mostly_unreadable(lines(b"one\n\0\nthree\n")));
    assert!(mostly_unreadable(lines(b"\xe9\n\xff\nthree\n")));
    // Half is not most.
    assert!(!mostly_unreadable(lines(b"\xe9\nthree\n")));
    // Empty lines do not count.
    assert!(mostly_unreadable(lines(b"\xe9\n\n\n\n")));
    let mut long = vec![b'a'; UNREADABLE_PREFIX_BYTES];
    long.extend_from_slice(b"\n\0\n");
    assert!(!mostly_unreadable(long.split(|byte| *byte == b'\n')));
    let mut edge = vec![b'a'; UNREADABLE_PREFIX_BYTES - 1];
    edge.push(0);
    assert!(mostly_unreadable([edge.as_slice()]));
}
#[cfg(unix)]
#[test]
fn executable_bit_change_is_not_formatting() {
    use std::os::unix::fs::PermissionsExt;
    let top = repo("signals-mode");
    std::fs::write(top.join("run.sh"), "true\n").unwrap();
    commit(&top);
    std::fs::set_permissions(top.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files[0].status, Status::ModeOnly);
    assert_eq!(
        diff_rules(&diff, &RepoRules::default()).raised[0].id,
        SignalId::BehaviorChange
    );
}
fn oid(top: &Path) -> String {
    let out = git_command(top)
        .args(["rev-parse", "HEAD"])
        .current_dir(top)
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().into()
}
#[test]
fn gitlink_add_move_and_nested_repo_are_binary_changes() {
    let top = repo("signals-gitlink");
    commit(&top);
    let nested = top.join("module");
    std::fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "--quiet", "--initial-branch=master"]);
    commit(&nested);
    let sha = oid(&nested);
    let untracked = read_diff(&top, Some("HEAD")).unwrap();
    assert!(
        untracked
            .files
            .iter()
            .any(|f| f.binary && f.path.trim_end_matches('/') == "module")
    );
    git(
        &top,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{sha},module"),
        ],
    );
    let added = read_diff(&top, Some("HEAD")).unwrap();
    assert!(
        added
            .files
            .iter()
            .any(|f| f.binary && f.new.as_deref() == Some(&sha))
    );
    commit(&top);
    git(&top, &["config", "diff.ignoreSubmodules", "all"]);
    std::fs::write(nested.join("x.rs"), "fn x() {}\n").unwrap();
    commit(&nested);
    let changed = read_diff(&top, Some("HEAD")).unwrap();
    let nested_head = oid(&nested);
    let changed_gitlink = changed.files.iter().any(|file| {
        file.binary
            && file.old.as_deref() == Some(&sha)
            && file.new.as_deref() == Some(&nested_head)
    });
    assert!(changed_gitlink);
    git(&nested, &["checkout", "--quiet", "--detach", &sha]);
    git(&top, &["update-index", "--force-remove", "module"]);
    std::fs::rename(&nested, top.join("moved")).unwrap();
    git(
        &top,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{sha},moved"),
        ],
    );
    let moved = read_diff(&top, Some("HEAD")).unwrap();
    assert!(
        moved
            .files
            .iter()
            .any(|file| file.binary && file.status.renamed_from() == Some("module"))
    );
    for diff in [untracked, added, changed, moved] {
        assert!(
            diff_rules(&diff, &RepoRules::default())
                .raised
                .iter()
                .any(|s| s.id == SignalId::BehaviorChange)
        );
    }
}
#[test]
fn git_errors_name_command_repository_and_next_action() {
    let top = repo("signals-diff-error");
    commit(&top);
    let error = read_diff(&top, Some("not-a-base")).unwrap_err().to_string();
    assert!(
        error.contains("git") && error.contains("diff") && error.contains(top.to_str().unwrap()),
        "{error}"
    );
    assert!(error.contains("Check"), "{error}");
}
#[cfg(unix)]
#[test]
fn making_a_docs_named_file_executable_is_a_behavior_change() {
    use std::os::unix::fs::PermissionsExt;
    let top = repo("signals-docs-mode");
    std::fs::write(top.join("README.md"), "execute\n").unwrap();
    commit(&top);
    std::fs::set_permissions(
        top.join("README.md"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files[0].status, Status::ModeOnly);
    let outcome = diff_rules(&diff, &RepoRules::default());
    assert!(outcome.undecided.is_empty());
    assert!(
        outcome
            .raised
            .iter()
            .any(|s| s.id == SignalId::BehaviorChange)
    );
}
#[cfg(unix)]
#[test]
fn docs_content_and_executable_modes_are_detected_for_all_git_states() {
    use std::os::unix::fs::PermissionsExt;
    for kind in ["modified", "staged", "untracked"] {
        let top = repo("signals-executable-docs");
        let path = top.join(if kind == "modified" {
            "README.md"
        } else {
            "notes.md"
        });
        if kind == "modified" {
            std::fs::write(&path, "before\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        commit(&top);
        std::fs::write(&path, "after\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        if kind == "staged" {
            git(&top, &["add", "notes.md"]);
        }
        let diff = read_diff(&top, Some("HEAD")).unwrap();
        let outcome = diff_rules(&diff, &RepoRules::default());
        assert!(outcome.undecided.is_empty(), "{kind}");
        assert!(
            outcome
                .raised
                .iter()
                .any(|s| s.id == SignalId::BehaviorChange),
            "{kind}"
        );
    }
}
#[test]
fn deletions_do_not_turn_missing_modes_into_mode_changes() {
    for (path, sensitive, behavior) in [
        ("README.md", false, false),
        ("auth/x.md", true, false),
        ("src/x.rs", false, true),
    ] {
        let top = repo("signals-deletion-modes");
        let file = top.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "synthetic content\n").unwrap();
        commit(&top);
        std::fs::remove_file(file).unwrap();
        let diff = read_diff(&top, Some("HEAD")).unwrap();
        assert_eq!(diff.files[0].status, Status::Deleted);
        assert!(!diff.files[0].mode_changed, "{path}");
        let rules = RepoRules {
            sensitive: vec!["auth/**".into()],
            ..RepoRules::default()
        };
        let outcome = diff_rules(&diff, &rules);
        assert!(outcome.undecided.is_empty());
        assert_eq!(
            outcome
                .raised
                .iter()
                .any(|s| s.id == SignalId::BehaviorChange),
            behavior,
            "{path}"
        );
        assert_eq!(
            outcome
                .raised
                .iter()
                .any(|s| s.id == SignalId::SensitiveCode),
            sensitive,
            "{path}"
        );
    }
}
#[cfg(unix)]
#[test]
fn deleting_executable_or_symlink_docs_preserves_behavior_detection() {
    use std::os::unix::{fs::PermissionsExt, fs::symlink};

    for kind in ["executable", "symlink", "plain"] {
        for staged in [false, true] {
            let top = repo("signals-deleted-executable-docs");
            let path = if kind == "plain" {
                "README.md"
            } else {
                "tools/run.md"
            };
            let file = top.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            if kind == "symlink" {
                symlink("missing-target", &file).unwrap();
            } else {
                std::fs::write(&file, "synthetic content\n").unwrap();
                let mode = if kind == "executable" { 0o755 } else { 0o644 };
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
            }
            commit(&top);
            if staged {
                git(&top, &["rm", path]);
            } else {
                std::fs::remove_file(&file).unwrap();
            }
            let diff = read_diff(&top, Some("HEAD")).unwrap();
            assert_eq!(diff.files.len(), 1);
            assert_eq!(diff.files[0].status, Status::Deleted);
            let outcome = diff_rules(&diff, &RepoRules::default());
            assert!(outcome.undecided.is_empty());
            assert_eq!(
                outcome
                    .raised
                    .iter()
                    .any(|signal| signal.id == SignalId::BehaviorChange),
                kind != "plain",
                "{kind}, staged={staged}"
            );
        }
    }
}

#[test]
fn filter_names_with_equals_cannot_run_or_hide_edits() {
    let top = repo("signals-equals-filter");
    std::fs::write(top.join("a.rs"), "a\n").unwrap();
    commit(&top);
    std::fs::write(top.join(".git/info/attributes"), "a.rs filter=x=y\n").unwrap();
    git(
        &top,
        &[
            "config",
            "filter.x=y.clean",
            "echo ran > .git/filter-ran; sed s/b/a/",
        ],
    );
    git(&top, &["config", "filter.x=y.required", "true"]);
    std::fs::write(top.join("a.rs"), "b\n").unwrap();
    let result = read_diff(&top, Some("HEAD"));
    assert!(!top.join(".git/filter-ran").exists());
    let diff = result.unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].new.as_deref(), Some("b\n"));
}

#[test]
fn minimal_stat_with_restored_mtime_cannot_hide_raw_edits() {
    let top = repo("signals-stat-cache");
    let path = top.join("a.rs");
    std::fs::write(&path, "a\n").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(old))
        .unwrap();
    commit(&top);
    git(&top, &["config", "core.trustctime", "false"]);
    git(&top, &["config", "core.checkStat", "minimal"]);
    let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::write(&path, "b\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(mtime))
        .unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].new.as_deref(), Some("b\n"));
}

#[test]
fn local_and_worktree_config_cannot_redirect_the_worktree() {
    for per_worktree in [false, true] {
        let top = repo("signals-worktree-config");
        std::fs::write(top.join("a.rs"), "a\n").unwrap();
        commit(&top);
        let decoy = repo("signals-decoy");
        std::fs::write(decoy.join("a.rs"), "a\n").unwrap();
        if per_worktree {
            git(&top, &["config", "extensions.worktreeConfig", "true"]);
            git(
                &top,
                &[
                    "config",
                    "--worktree",
                    "core.worktree",
                    decoy.to_str().unwrap(),
                ],
            );
        } else {
            git(&top, &["config", "core.worktree", decoy.to_str().unwrap()]);
        }
        std::fs::write(top.join("a.rs"), "b\n").unwrap();
        let diff = read_diff(&top, Some("HEAD")).unwrap();
        assert_eq!(diff.files.len(), 1, "per-worktree={per_worktree}");
        assert_eq!(diff.files[0].new.as_deref(), Some("b\n"));
    }
}

#[test]
fn submodule_dirty_and_untracked_changes_raise_signals_without_running_filters() {
    for untracked in [false, true] {
        let source = repo("signals-submodule-filter-source");
        std::fs::write(source.join("a.rs"), "a\n").unwrap();
        commit(&source);
        let top = repo("signals-submodule-filter");
        git(
            &top,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                source.to_str().unwrap(),
                "module",
            ],
        );
        commit(&top);
        let module = top.join("module");
        let gitdir = top.join(".git/modules/module");
        std::fs::write(gitdir.join("info/attributes"), "*.rs filter=fixture\n").unwrap();
        git(
            &module,
            &[
                "config",
                "filter.fixture.clean",
                "echo ran > filter-ran; cat",
            ],
        );
        std::fs::write(
            module.join(if untracked { "new.rs" } else { "a.rs" }),
            "b\n",
        )
        .unwrap();
        let diff = read_diff(&top, Some("HEAD")).unwrap();
        assert!(!module.join("filter-ran").exists(), "untracked={untracked}");
        assert!(
            diff.files.iter().any(|f| f.path == "module" && f.binary),
            "untracked={untracked}"
        );
        assert!(
            diff_rules(&diff, &RepoRules::default())
                .raised
                .iter()
                .any(|s| s.id == SignalId::BehaviorChange)
        );
    }
}

#[test]
fn builtin_attributes_cannot_hide_raw_worktree_bytes() {
    if std::env::var_os("SIGNALS_ATTRIBUTES_CHILD").is_none() {
        // This fixture tests clone-local normalization, not autocrlf checkouts.
        // The reader intentionally honors system/global autocrlf, so isolate
        // both it and fixture setup without changing this process's environment.
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "git_diff::builtin_attributes_cannot_hide_raw_worktree_bytes",
                "--nocapture",
            ])
            .env("SIGNALS_ATTRIBUTES_CHILD", "1")
            .env("GIT_CONFIG_SYSTEM", null)
            .env("GIT_CONFIG_GLOBAL", null)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        return;
    }
    for attributes in [".git/info/attributes", ".gitattributes"] {
        for (attribute, before, after) in [
            (
                "ident",
                b"$Id$\n".as_slice(),
                b"$Id: synthetic $\n".as_slice(),
            ),
            ("text", b"a\n".as_slice(), b"a\r\n".as_slice()),
            ("text eol=lf", b"a\n".as_slice(), b"a\r\n".as_slice()),
            (
                "working-tree-encoding=UTF-16LE",
                b"a\n".as_slice(),
                b"a\0\n\0".as_slice(),
            ),
        ] {
            let top = repo("signals-builtin-attributes");
            std::fs::write(top.join("a.rs"), before).unwrap();
            commit(&top);
            std::fs::write(top.join(attributes), format!("a.rs {attribute}\n")).unwrap();
            std::fs::write(top.join("a.rs"), after).unwrap();
            // Cache the normalized bytes as clean. The reader must compare raw
            // hashes even when Git's stat checks have nothing left to detect.
            git(&top, &["add", "--", "a.rs"]);
            let diff = read_diff(&top, Some("HEAD")).unwrap();
            let file = diff
                .files
                .iter()
                .find(|f| f.path == "a.rs")
                .unwrap_or_else(|| panic!("{attributes}: {attribute}"));
            assert_eq!(file.new.as_deref().map(str::as_bytes), Some(after));
        }
    }
}

#[test]
fn local_excludes_file_cannot_hide_untracked_files() {
    let top = repo("signals-excludes");
    commit(&top);
    std::fs::write(top.join(".git/ignored"), "*.rs\n").unwrap();
    git(&top, &["config", "core.excludesFile", ".git/ignored"]);
    std::fs::write(top.join("a.rs"), "a\n").unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].path, "a.rs");
}

#[cfg(target_os = "linux")]
#[test]
fn unchanged_non_utf8_index_paths_do_not_block_other_changes() {
    use std::os::unix::ffi::OsStrExt;
    let top = repo("signals-non-utf8");
    let path = std::ffi::OsStr::from_bytes(b"non-utf8-\xff.rs");
    std::fs::write(top.join(path), "a\n").unwrap();
    commit(&top);
    std::fs::write(top.join("a.rs"), "b\n").unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].path, "a.rs");
    let out = git_command(&top)
        .args([
            std::ffi::OsStr::new("update-index"),
            std::ffi::OsStr::new("--assume-unchanged"),
            path,
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(read_diff(&top, Some("HEAD")).unwrap().files.len(), 1);
    // Matching flagged content passes; an actual hidden edit still names recovery.
    std::fs::write(top.join(path), "b\n").unwrap();
    let error = read_diff(&top, Some("HEAD")).unwrap_err().to_string();
    assert!(
        error.contains("git update-index --no-assume-unchanged --no-skip-worktree"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn flagged_non_utf8_index_paths_name_the_recovery_command() {
    use std::{io::Write, os::unix::ffi::OsStrExt, process::Stdio};
    let top = repo("signals-non-utf8-flag");
    commit(&top);
    // A synthetic gitlink needs no filename that the host filesystem can store.
    let mut child = git_command(&top)
        .args(["update-index", "-z", "--index-info"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut record = format!("160000 {}\t", oid(&top)).into_bytes();
    record.extend_from_slice(b"non-utf8-\xff\0");
    child.stdin.take().unwrap().write_all(&record).unwrap();
    assert!(child.wait().unwrap().success());
    let output = git_command(&top)
        .args([
            std::ffi::OsStr::new("update-index"),
            std::ffi::OsStr::new("--assume-unchanged"),
            std::ffi::OsStr::from_bytes(b"non-utf8-\xff"),
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let error = read_diff(&top, Some("HEAD")).unwrap_err().to_string();
    assert!(
        error.contains("git update-index --no-assume-unchanged --no-skip-worktree"),
        "{error}"
    );
}

#[test]
fn diff_does_not_refresh_or_write_the_index() {
    let top = repo("signals-index-read-only");
    let path = top.join("a.rs");
    std::fs::write(&path, "a\n").unwrap();
    commit(&top);
    // Change only stat data. An ordinary diff refreshes this cache entry.
    let future = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(future))
        .unwrap();
    let index = top.join(".git/index");
    let before = std::fs::read(&index).unwrap();
    let mtime = std::fs::metadata(&index).unwrap().modified().unwrap();
    assert!(read_diff(&top, Some("HEAD")).unwrap().files.is_empty());
    assert_eq!(std::fs::read(&index).unwrap(), before);
    assert_eq!(
        std::fs::metadata(&index).unwrap().modified().unwrap(),
        mtime
    );
}

#[test]
fn sparse_checkout_preserves_committed_changes_in_omitted_paths() {
    let top = repo("signals-sparse-committed");
    std::fs::create_dir_all(top.join("kept")).unwrap();
    std::fs::create_dir_all(top.join("omitted")).unwrap();
    std::fs::write(top.join("kept/a.rs"), "a\n").unwrap();
    std::fs::write(top.join("omitted/a.rs"), "a\n").unwrap();
    commit(&top);
    let base = oid(&top);
    std::fs::write(top.join("omitted/a.rs"), "b\n").unwrap();
    commit(&top);
    git(&top, &["sparse-checkout", "set", "kept"]);
    let diff = read_diff(&top, Some(&base)).unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].path, "omitted/a.rs");
    assert_eq!(diff.files[0].new.as_deref(), Some("b\n"));
}

#[cfg(unix)]
#[test]
fn gitlink_under_a_symlinked_folder_is_not_read() {
    for committed in [false, true] {
        let scratch = repo("signals-gitlink-symlink-parent");
        let top = scratch.join("clone");
        std::fs::create_dir(&top).unwrap();
        git(&top, &["init", "--quiet", "--initial-branch=master"]);
        commit(&top);
        let sha = oid(&top);
        git(
            &top,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{sha},sub/mod"),
            ],
        );
        if committed {
            git(
                &top,
                &[
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.test",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "-qm",
                    "Gitlink",
                ],
            );
        }
        let outside = scratch.join("outside");
        std::fs::create_dir_all(outside.join("mod")).unwrap();
        std::fs::write(outside.join("mod/secret"), "outside fixture content\n").unwrap();
        std::os::unix::fs::symlink(&outside, top.join("sub")).unwrap();

        let status = git_command(&top)
            .args(["status", "--porcelain"])
            .output()
            .unwrap();
        assert!(status.status.success());
        let status = String::from_utf8(status.stdout).unwrap();
        if committed {
            assert!(status.lines().any(|line| line == " D sub/mod"), "{status}");
            assert!(status.lines().any(|line| line == "?? sub"), "{status}");
        }
        let diff = read_diff(&top, Some("HEAD")).unwrap();
        assert!(
            diff.files.iter().all(|file| {
                !file.path.starts_with("sub/mod/")
                    && !file
                        .old
                        .iter()
                        .chain(file.new.iter())
                        .any(|content| content.contains("outside fixture content"))
            }),
            "committed={committed}: {diff:?}"
        );
        if committed {
            assert!(
                diff.files.iter().any(|file| {
                    file.path == "sub/mod" && file.status == Status::Deleted && file.new.is_none()
                }),
                "{diff:?}"
            );
            assert!(
                diff.files.iter().any(|file| {
                    file.path == "sub"
                        && file.status == Status::Added
                        && file.new.as_deref() == outside.to_str()
                }),
                "{diff:?}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn gitlink_replaced_by_a_symlink_is_a_type_change() {
    for committed in [false, true] {
        let scratch = repo("signals-gitlink-replaced-by-symlink");
        let outside = scratch.join("outside");
        std::fs::create_dir(&outside).unwrap();
        git(&outside, &["init", "--quiet", "--initial-branch=master"]);
        std::fs::write(outside.join("tracked"), "outside fixture content\n").unwrap();
        commit(&outside);
        // Leave the outside repository dirty too, so neither its HEAD nor its
        // state can reach the diff.
        std::fs::write(outside.join("tracked"), "outside dirty content\n").unwrap();
        let outside_head = oid(&outside);

        let top = scratch.join("clone");
        std::fs::create_dir(&top).unwrap();
        git(&top, &["init", "--quiet", "--initial-branch=master"]);
        std::fs::write(top.join("a.rs"), "base\n").unwrap();
        commit(&top);
        let base = oid(&top);
        let link = base.as_str();
        git(
            &top,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{link},sub"),
            ],
        );
        if committed {
            git(
                &top,
                &[
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.test",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "-qm",
                    "Gitlink",
                ],
            );
        }
        std::os::unix::fs::symlink(&outside, top.join("sub")).unwrap();

        // Older git reports a type change. Newer git refuses to read a
        // submodule path that is a symbolic link; both never open the target.
        let status = git_command(&top)
            .args(["status", "--porcelain"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&status.stderr);
        if status.status.success() {
            let status = String::from_utf8(status.stdout).unwrap();
            let expected = if committed { " T sub" } else { "AT sub" };
            assert!(status.lines().any(|line| line == expected), "{status}");
        } else {
            assert!(
                stderr.contains("symbolic link"),
                "git status failed: {stderr}"
            );
        }

        let compared = if committed { "HEAD" } else { base.as_str() };
        let diff = read_diff(&top, Some(compared)).unwrap();
        assert!(
            diff.files.iter().all(|file| {
                file.old
                    .iter()
                    .chain(file.new.iter())
                    .all(|value| !value.contains(&outside_head) && !value.contains("outside"))
                    || file.new.as_deref() == outside.to_str()
            }),
            "committed={committed}: {diff:?}"
        );
        assert_eq!(diff.files.len(), 1, "committed={committed}: {diff:?}");
        let file = &diff.files[0];
        assert_eq!(file.path, "sub", "{diff:?}");
        assert_eq!(file.new.as_deref(), outside.to_str(), "{diff:?}");
        if committed {
            assert_eq!(file.status, Status::Modified, "{diff:?}");
            assert!(file.symlink_changed, "{diff:?}");
            assert_eq!(file.old.as_deref(), Some(link), "{diff:?}");
            assert!(file.mode_changed, "{diff:?}");
        } else {
            assert_eq!(file.status, Status::Added, "{diff:?}");
            assert!(file.old.is_none(), "{diff:?}");
            assert!(!file.symlink_changed, "{diff:?}");
        }

        // A target that git cannot open as a repository must not fail the
        // diff either: the reader never opens the link's target.
        let broken = scratch.join("broken");
        std::fs::create_dir(&broken).unwrap();
        std::fs::write(broken.join(".git"), "gitdir: missing\n").unwrap();
        std::fs::remove_file(top.join("sub")).unwrap();
        std::os::unix::fs::symlink(&broken, top.join("sub")).unwrap();
        let diff = read_diff(&top, Some(compared)).unwrap();
        assert_eq!(diff.files.len(), 1, "committed={committed}: {diff:?}");
        assert_eq!(diff.files[0].new.as_deref(), broken.to_str(), "{diff:?}");
    }
}

#[cfg(unix)]
#[test]
fn gitlink_under_a_symlinked_folder_inside_clone_is_deleted() {
    let top = repo("signals-gitlink-inside-symlink");
    commit(&top);
    let sha = oid(&top);
    git(
        &top,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{sha},vendor/lib"),
        ],
    );
    git(
        &top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Gitlink",
        ],
    );
    std::fs::create_dir(top.join("other")).unwrap();
    std::os::unix::fs::symlink("other", top.join("vendor")).unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files.len(), 2, "{diff:?}");
    assert!(
        diff.files.iter().any(|file| {
            file.path == "vendor/lib" && file.status == Status::Deleted && file.new.is_none()
        }),
        "{diff:?}"
    );
    assert!(
        diff.files.iter().any(|file| {
            file.path == "vendor"
                && file.status == Status::Added
                && file.new.as_deref() == Some("other")
        }),
        "{diff:?}"
    );
}

#[cfg(unix)]
#[test]
fn sparse_paths_under_a_symlinked_folder_stay_absent() {
    let top = repo("signals-sparse-symlink-parent");
    std::fs::create_dir(top.join("keep")).unwrap();
    std::fs::create_dir(top.join("skip")).unwrap();
    std::fs::write(top.join("keep/kept.rs"), "fixture\n").unwrap();
    std::fs::write(top.join("skip/omitted.rs"), "fixture\n").unwrap();
    commit(&top);
    git(&top, &["sparse-checkout", "set", "keep"]);
    std::os::unix::fs::symlink("keep", top.join("skip")).unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files.len(), 1, "{diff:?}");
    assert_eq!(diff.files[0].path, "skip");
    assert_eq!(diff.files[0].status, Status::Added);
    assert_eq!(diff.files[0].new.as_deref(), Some("keep"));
}

#[cfg(unix)] // Windows filenames cannot contain newlines.
#[test]
fn tracked_newline_paths_have_an_actionable_error() {
    let top = repo("signals-newline-path");
    std::fs::write(top.join("line\nbreak.rs"), "a\n").unwrap();
    commit(&top);
    let error = read_diff(&top, Some("HEAD")).unwrap_err().to_string();
    assert!(
        error.contains("Rename") && error.contains("newline"),
        "{error}"
    );
}

#[test]
fn batch_hash_paths_are_literal_and_staged_additions_keep_raw_bytes() {
    let top = repo("signals-batch-paths");
    let paths: &[&str] = &[
        "space name.rs",
        // Quotes and control characters are invalid in Windows filenames;
        // a backslash is a path separator rather than a literal character.
        #[cfg(unix)]
        "\"quoted.rs",
        #[cfg(unix)]
        "back\\slash.rs",
        #[cfg(unix)]
        "tab\tname.rs",
    ];
    for path in paths {
        std::fs::write(top.join(path), "a\n").unwrap();
    }
    commit(&top);
    assert!(read_diff(&top, Some("HEAD")).unwrap().files.is_empty());
    std::fs::write(top.join(".git/info/attributes"), "*.rs text\n").unwrap();
    std::fs::write(top.join("added.rs"), "a\n").unwrap();
    git(&top, &["add", "added.rs"]);
    std::fs::write(top.join("added.rs"), "a\r\n").unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].status, Status::Added);
    assert_eq!(diff.files[0].new.as_deref(), Some("a\r\n"));
}

#[test]
fn committed_transformations_do_not_make_clean_checkouts_dirty() {
    for (attribute, before, after) in [
        ("text eol=crlf", "a\n", "a\r\n"),
        ("ident", "$Id$\n", "$Id: synthetic $\n"),
        ("filter=fixture", "stored\n", "expanded\n"),
        ("working-tree-encoding=UTF-16LE", "a\n", "a\0\n\0"),
    ] {
        let top = repo("signals-committed-transform");
        std::fs::write(top.join("file.bat"), before).unwrap();
        commit(&top);
        std::fs::write(top.join(".gitattributes"), format!("*.bat {attribute}\n")).unwrap();
        // Commit the rule without re-cleaning the already stored synthetic blob.
        git(&top, &["add", ".gitattributes"]);
        git(
            &top,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Attributes",
            ],
        );
        if attribute == "filter=fixture" {
            git(
                &top,
                &["config", "filter.fixture.clean", "printf 'stored\\n'"],
            );
        }
        std::fs::write(top.join("file.bat"), after).unwrap();
        git(&top, &["add", "file.bat"]);
        // Ordinary Git must consider the normalized fixture clean too.
        git(&top, &["diff", "--exit-code", "HEAD"]);
        // Clone-local overrides must not erase the committed rule.
        std::fs::write(
            top.join(".git/info/attributes"),
            "*.bat -text -eol -ident -filter -working-tree-encoding\n",
        )
        .unwrap();
        if attribute == "filter=fixture" {
            git(
                &top,
                &[
                    "config",
                    "filter.fixture.clean",
                    "echo ran > .git/filter-ran; printf 'stored\\n'",
                ],
            );
        }
        let diff = read_diff(&top, Some("HEAD")).unwrap();
        assert!(diff.files.is_empty(), "{attribute}: {diff:?}");
        assert!(!top.join(".git/filter-ran").exists());
        if attribute == "filter=fixture" {
            std::fs::remove_file(top.join(".git/info/attributes")).unwrap();
            std::fs::write(top.join("file.bat"), "changed\n").unwrap();
            let diff = read_diff(&top, Some("HEAD")).unwrap();
            assert!(
                diff.files
                    .iter()
                    .any(|f| f.path == "file.bat" && f.new.as_deref() == Some("changed\n"))
            );
            assert!(!top.join(".git/filter-ran").exists());
        }
    }
}

#[test]
fn split_index_is_read_only_and_does_not_hide_changes() {
    let top = repo("signals-split-index");
    std::fs::write(top.join("a.rs"), "a\n").unwrap();
    commit(&top);
    git(&top, &["update-index", "--split-index"]);
    let index = std::fs::read(top.join(".git/index")).unwrap();
    assert!(read_diff(&top, Some("HEAD")).unwrap().files.is_empty());
    std::fs::write(top.join("a.rs"), "b\n").unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert!(
        diff.files
            .iter()
            .any(|f| f.path == "a.rs" && f.new.as_deref() == Some("b\n"))
    );
    assert_eq!(std::fs::read(top.join(".git/index")).unwrap(), index);
}

#[test]
fn info_exclude_and_working_ignore_rules_do_not_hide_content() {
    for local in ["info", "untracked", "modified"] {
        let top = repo("signals-local-ignore");
        std::fs::create_dir(top.join("n")).unwrap();
        std::fs::write(top.join(".gitignore"), "*.log\nbuild/\n!keep.log\n").unwrap();
        if local == "modified" {
            std::fs::write(top.join("n/.gitignore"), "*.tmp\n").unwrap();
        }
        commit(&top);
        match local {
            "info" => std::fs::write(top.join(".git/info/exclude"), "*.rs\n").unwrap(),
            _ => std::fs::write(top.join("n/.gitignore"), "*\n").unwrap(),
        }
        std::fs::write(top.join("n/new.rs"), "fn new() {}\n").unwrap();
        std::fs::write(top.join("ignored.log"), "ignored\n").unwrap();
        std::fs::write(top.join("keep.log"), "kept\n").unwrap();
        std::fs::create_dir(top.join("build")).unwrap();
        std::fs::write(top.join("build/new.rs"), "ignored\n").unwrap();
        let diff = read_diff(&top, Some("HEAD")).unwrap();
        // An agent can write info/exclude, so it never hides a change.
        assert!(
            diff.files
                .iter()
                .any(|f| f.path == "n/new.rs" && f.new.as_deref() == Some("fn new() {}\n")),
            "{local}: {diff:?}"
        );
        assert!(diff.files.iter().any(|f| f.path == "keep.log"));
        assert!(
            !diff
                .files
                .iter()
                .any(|f| f.path == "ignored.log" || f.path == "build/new.rs")
        );
        if local == "untracked" {
            assert!(diff.files.iter().any(|f| f.path == "n/.gitignore"));
        }
    }
}

#[test]
fn local_ignorecase_does_not_hide_distinct_untracked_names() {
    let top = repo("signals-ignorecase");
    std::fs::write(top.join("a.rs"), "a\n").unwrap();
    commit(&top);
    // This regression applies only where both spellings can coexist.
    if top.join("A.rs").exists() {
        return;
    }
    std::fs::write(top.join("A.rs"), "b\n").unwrap();
    git(&top, &["config", "core.ignoreCase", "true"]);
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert!(
        diff.files
            .iter()
            .any(|f| f.path == "A.rs" && f.new.as_deref() == Some("b\n"))
    );
}

#[test]
fn plain_folders_at_gitlinks_expose_their_content() {
    for committed in [false, true] {
        let top = repo("signals-plain-gitlink");
        commit(&top);
        let sha = oid(&top);
        git(
            &top,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{sha},vendor"),
            ],
        );
        if committed {
            git(
                &top,
                &[
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.test",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "-qm",
                    "Gitlink",
                ],
            );
        }
        std::fs::create_dir_all(top.join("vendor/nested")).unwrap();
        std::fs::write(top.join("vendor/nested/x.rs"), "fn visible() {}\n").unwrap();
        let diff = read_diff(&top, Some("HEAD")).unwrap();
        assert!(
            diff.files.iter().any(|f| f.path == "vendor/nested/x.rs"
                && f.status == Status::Added
                && f.new.as_deref() == Some("fn visible() {}\n")),
            "committed={committed}: {diff:?}"
        );
    }
}

#[cfg(unix)] // Windows filenames cannot contain newlines.
#[test]
fn already_listed_newline_paths_do_not_need_batch_hashing() {
    let top = repo("signals-listed-newline");
    std::fs::write(top.join("line\nbreak.rs"), "a\n").unwrap();
    commit(&top);
    std::fs::remove_file(top.join("line\nbreak.rs")).unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert!(
        diff.files
            .iter()
            .any(|f| f.path == "line\nbreak.rs" && f.status == Status::Deleted)
    );
}

#[cfg(unix)]
#[test]
fn missing_partial_clone_blobs_are_not_fetched_by_readers() {
    let source = repo("signals-partial-source");
    std::fs::write(source.join("a.rs"), "fn before() {}\n").unwrap();
    commit(&source);
    let base = oid(&source);
    let blob = git_command(&source)
        .args(["rev-parse", "HEAD:a.rs"])
        .output()
        .unwrap();
    let blob = String::from_utf8(blob.stdout).unwrap();
    std::fs::write(source.join("a.rs"), "fn after() {}\n").unwrap();
    commit(&source);
    git(&source, &["config", "uploadpack.allowFilter", "true"]);
    git(
        &source,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    let clone = source.join("partial");
    git(
        &source,
        &[
            "clone",
            "--quiet",
            "--filter=blob:none",
            "--no-checkout",
            &format!("file://{}", source.display()),
            clone.to_str().unwrap(),
        ],
    );
    git(&clone, &["checkout", "--quiet", "HEAD"]);
    let absent = git_command(&clone)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["-c", "protocol.allow=never", "cat-file", "-e", blob.trim()])
        .output()
        .unwrap();
    assert!(!absent.status.success(), "base blob must be absent");
    let marker = source.join("fetch-ran");
    git(
        &clone,
        &[
            "config",
            "remote.origin.uploadpack",
            &format!("touch '{}'; git-upload-pack", marker.display()),
        ],
    );
    git(&clone, &["config", "protocol.file.allow", "always"]);
    let result = read_diff(&clone, Some(&base));
    assert!(
        !marker.exists(),
        "reader invoked the local upload-pack command"
    );
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("fetch") && error.contains("retry"),
        "{error}"
    );
    let error = diff_between(&clone, &base, "HEAD").unwrap_err().to_string();
    assert!(
        error.contains("fetch") && error.contains("retry"),
        "{error}"
    );
    assert!(!marker.exists());
}

#[cfg(unix)]
#[test]
fn raw_hash_scan_does_not_follow_symlinks() {
    use std::os::unix::fs::symlink;
    let top = repo("signals-batch-symlink");
    symlink("missing-target", top.join("link.rs")).unwrap();
    commit(&top);
    assert!(read_diff(&top, Some("HEAD")).unwrap().files.is_empty());
    std::fs::remove_file(top.join("link.rs")).unwrap();
    symlink("other-target", top.join("link.rs")).unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].new.as_deref(), Some("other-target"));
}

#[cfg(unix)]
#[test]
fn symlink_targets_compare_as_raw_bytes() {
    use std::os::unix::{ffi::OsStrExt, fs::symlink};
    let top = repo("signals-symlink-bytes");
    // A lossy decode of the new target gives exactly the committed target.
    symlink("t-\u{FFFD}", top.join("link.rs")).unwrap();
    commit(&top);
    std::fs::remove_file(top.join("link.rs")).unwrap();
    symlink(std::ffi::OsStr::from_bytes(b"t-\xff"), top.join("link.rs")).unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files.len(), 1, "{diff:?}");
    assert!(diff.files[0].binary && diff.files[0].new_link, "{diff:?}");
    assert_eq!(diff.files[0].new, None, "{diff:?}");
}

/// A large synthetic repository: the second read reuses the stat cache, and a
/// same-size edit with its modified time put back still shows.
#[test]
fn large_repository_reads_stay_fast_and_complete() {
    const FILES: usize = 5000;
    // Stated bound for one warm read of 5000 files, debug build included.
    const BOUND: std::time::Duration = std::time::Duration::from_secs(10);
    let top = repo("signals-large");
    for i in 0..FILES {
        let dir = top.join(format!("d{}", i % 50));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("f{i}.rs")), format!("fn f{i:05}() {{}}\n")).unwrap();
    }
    commit(&top);
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    // Files written in the last two seconds are hashed again on every read.
    clock.advance(std::time::Duration::from_millis(2100));
    assert!(read_diff(&top, Some("HEAD")).unwrap().files.is_empty());
    let started = std::time::Instant::now();
    assert!(read_diff(&top, Some("HEAD")).unwrap().files.is_empty());
    let warm = started.elapsed();
    assert!(warm < BOUND, "warm read took {warm:?}");
    let path = top.join("d7/f7.rs");
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::write(&path, "fn g00007() {}\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert_eq!(diff.files.len(), 1, "{diff:?}");
    assert_eq!(diff.files[0].path, "d7/f7.rs");
    assert_eq!(diff.files[0].new.as_deref(), Some("fn g00007() {}\n"));
}

#[test]
fn dirty_submodule_stays_visible_after_a_committed_bump_is_reverted() {
    let source = repo("signals-dirty-reverted-source");
    std::fs::write(source.join("a.rs"), "a\n").unwrap();
    commit(&source);
    let top = repo("signals-dirty-reverted");
    git(
        &top,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            source.to_str().unwrap(),
            "module",
        ],
    );
    commit(&top);
    let base = oid(&top);
    let module = top.join("module");
    let old_head = oid(&module);
    std::fs::write(module.join("a.rs"), "b\n").unwrap();
    commit(&module);
    commit(&top);
    git(&module, &["checkout", "--quiet", "--detach", &old_head]);
    std::fs::write(module.join("a.rs"), "c\n").unwrap();
    let diff = read_diff(&top, Some(&base)).unwrap();
    assert!(diff.files.iter().any(|f| f.path == "module" && f.binary));
}

#[test]
fn repository_attributes_fold_two_run_files() {
    let top = repo("signals-repository-attributes");
    let attributes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.gitattributes");
    std::fs::write(
        top.join(".gitattributes"),
        std::fs::read_to_string(attributes).unwrap(),
    )
    .unwrap();
    let files = [
        ("src/lib.rs", "pub fn one() {}\n"),
        // adlc-lint-ignore run-data-reference -- This fixture builds a synthetic run folder and reads no run data.
        (".adlc/changes/run-1/ticket.json", "{\"id\":\"one\"}\n"),
        (
            // adlc-lint-ignore run-data-reference -- This fixture builds a synthetic run folder and reads no run data.
            ".adlc/changes/run-1/run-record.json",
            "{\"schema\":\"one\"}\n",
        ),
        // adlc-lint-ignore run-data-reference -- This fixture builds a synthetic run folder and reads no run data.
        (".adlc/changes/run-1/spec.md", "one\n"),
        // adlc-lint-ignore run-data-reference -- This fixture builds a synthetic run folder and reads no run data.
        (".adlc/changes/run-1/output/spec.md", "one\n"),
    ];
    for (path, text) in files {
        std::fs::create_dir_all(top.join(path).parent().unwrap()).unwrap();
        std::fs::write(top.join(path), text).unwrap();
    }
    commit(&top);
    let base = oid(&top);
    for (path, _) in files {
        std::fs::write(top.join(path), "changed\n").unwrap();
    }
    let mut diff = read_diff(&top, Some(&base)).unwrap();
    assert_eq!(diff.files.len(), files.len());
    mark_generated(&top, &base, &mut diff);
    let mut generated: Vec<_> = diff
        .files
        .iter()
        .filter(|f| f.generated)
        .map(|f| f.path.clone())
        .collect();
    generated.sort();
    assert_eq!(
        generated,
        [
            // adlc-lint-ignore run-data-reference -- This fixture builds a synthetic run folder and reads no run data.
            ".adlc/changes/run-1/run-record.json",
            // adlc-lint-ignore run-data-reference -- This fixture builds a synthetic run folder and reads no run data.
            ".adlc/changes/run-1/ticket.json",
        ]
    );
    let marked = diff_rules(&diff, &RepoRules::default()).raised;
    for file in &mut diff.files {
        file.generated = false;
    }
    let unmarked = diff_rules(&diff, &RepoRules::default()).raised;
    assert_eq!(marked, unmarked);
}

#[test]
fn generated_marks_come_from_the_base_only() {
    let top = repo("signals-generated-marks");
    std::fs::write(
        top.join(".gitattributes"),
        "dist/** linguist-generated\nsrc/keep.ts linguist-generated=false\n",
    )
    .unwrap();
    for (path, text) in [
        ("dist/bundle.js", "a\n"),
        ("src/app.ts", "a\n"),
        ("src/keep.ts", "a\n"),
        ("gen/types.ts", "a\n"),
    ] {
        std::fs::create_dir_all(top.join(path).parent().unwrap()).unwrap();
        std::fs::write(top.join(path), text).unwrap();
    }
    commit(&top);
    let base = oid(&top);
    for path in [
        "dist/bundle.js",
        "src/app.ts",
        "src/keep.ts",
        "gen/types.ts",
    ] {
        std::fs::write(top.join(path), "b\n").unwrap();
    }
    // A mark added on the branch does not count; the attribute file itself never does.
    std::fs::write(
        top.join(".gitattributes"),
        "dist/** linguist-generated\nsrc/keep.ts linguist-generated=false\ngen/** linguist-generated\n.gitattributes linguist-generated\n",
    )
    .unwrap();
    let generated = |mut diff: Diff| -> Vec<String> {
        mark_generated(&top, &base, &mut diff);
        let mut paths: Vec<_> = diff
            .files
            .into_iter()
            .filter(|f| f.generated)
            .map(|f| f.path)
            .collect();
        paths.sort();
        paths
    };
    assert_eq!(
        generated(read_diff(&top, Some(&base)).unwrap()),
        ["dist/bundle.js"]
    );
    assert_eq!(
        generated(read_diff_snapshot(&top, &base).unwrap().diff),
        ["dist/bundle.js"]
    );
    commit(&top);
    assert_eq!(
        generated(diff_between(&top, &base, "HEAD").unwrap()),
        ["dist/bundle.js"]
    );
    let changed: Vec<String> = ["dist/bundle.js", "src/app.ts"].map(String::from).into();
    assert_eq!(
        generated_paths(&top, &base, &changed)
            .into_iter()
            .collect::<Vec<_>>(),
        ["dist/bundle.js"]
    );
    let only: Vec<String> = vec![
        "dist/bundle.js".into(),
        ".adlc/changes/run-1/spec.md".into(),
    ];
    assert!(generated_paths(&top, &base, &only).is_empty());
    assert!(generated_paths(&top, "not-a-commit", &changed).is_empty());

    // A rename has a separate generated mark on each path in the trusted base.
    // A move with the same bytes between production paths counts nothing. A move with an edit
    // counts both sides.
    for (from, to, edited, lines, files, modules) in [
        ("dist/old.js", "src/new.js", false, 2, 1, 1),
        ("src/old.js", "dist/new.js", false, 3, 1, 1),
        ("dist/old.js", "dist/new.js", false, 0, 0, 0),
        ("src/old.js", "src/new.js", false, 0, 0, 0),
        ("gen/types.ts", "src/new.js", false, 0, 0, 0),
        ("src/old.js", "gen/new.ts", false, 0, 0, 0),
        ("src/old.js", "src/new.js", true, 5, 2, 1),
        ("gen/types.ts", "src/new.js", true, 5, 2, 2),
        ("src/old.js", "gen/new.ts", true, 5, 2, 2),
    ] {
        let mut diff = Diff {
            files: vec![FileChange {
                path: to.into(),
                status: Status::Renamed { from: from.into() },
                old: Some("one\ntwo\nthree\n".into()),
                new: Some(
                    if edited {
                        "one\ntwo\nchanged\n"
                    } else {
                        "one\ntwo\nthree\n"
                    }
                    .into(),
                ),
                binary: false,
                mode_changed: false,
                symlink_changed: false,
                old_link: false,
                new_link: false,
                generated: false,
                same_bytes: false,
            }],
            ..Diff::default()
        };
        mark_generated(&top, &base, &mut diff);
        let counts = wide_counts(
            &diff,
            &RepoRules::default(),
            &|_| false,
            Some(&std::collections::BTreeSet::new()),
        );
        assert_eq!(
            (counts.lines, counts.files, counts.modules),
            (lines, files, Some(modules)),
            "{from} -> {to}"
        );
        mark_generated(&top, "not-a-commit", &mut diff);
        assert!(diff.generated_rename_sources.is_empty());
        assert!(!diff.files[0].generated);
    }
}

#[test]
fn submodule_folder_without_its_own_repository_uses_the_recorded_commit() {
    let source = repo("signals-unowned-module-source");
    std::fs::write(source.join("a.rs"), "a\n").unwrap();
    commit(&source);
    let top = repo("signals-unowned-module");
    git(
        &top,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            source.to_str().unwrap(),
            "module",
        ],
    );
    commit(&top);
    let base = oid(&top);
    let module = top.join("module");
    std::fs::write(module.join("a.rs"), "b\n").unwrap();
    commit(&module);
    let bumped = oid(&module);
    commit(&top);
    // An empty `.git` folder is not a repository, so Git run inside the
    // folder finds the enclosing repository and its HEAD instead.
    std::fs::remove_dir_all(&module).unwrap();
    std::fs::create_dir_all(module.join(".git")).unwrap();
    let diff = read_diff(&top, Some(&base)).unwrap();
    let change = diff.files.iter().find(|f| f.path == "module").unwrap();
    assert_eq!(change.new.as_deref(), Some(bumped.as_str()));
    // Without a committed bump, the folder adds no change.
    let unchanged = read_diff(&top, Some("HEAD")).unwrap();
    assert!(
        unchanged.files.iter().all(|f| f.path != "module"),
        "{:?}",
        unchanged.files
    );
}
fn trust_reasons(diff: &Diff) -> Vec<String> {
    diff_rules(diff, &RepoRules::default())
        .raised
        .into_iter()
        .filter(|s| s.id == SignalId::TrustRootChange)
        .map(|s| s.reason)
        .collect()
}
#[cfg(unix)]
#[test]
fn edits_to_a_trust_root_link_target_raise_in_both_readers() {
    let top = repo("signals-base-link");
    std::fs::create_dir(top.join("docs")).unwrap();
    std::fs::write(top.join("docs/x.md"), "Always test.\n").unwrap();
    std::os::unix::fs::symlink("docs/x.md", top.join("AGENTS.md")).unwrap();
    commit(&top);
    let base = String::from_utf8(
        git_command(&top)
            .args(["rev-parse", "HEAD"])
            .current_dir(&top)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    std::fs::write(top.join("docs/x.md"), "Never test.\n").unwrap();
    let diff = read_diff(&top, Some(base.trim())).unwrap();
    assert_eq!(
        diff.base_links,
        [("AGENTS.md".to_string(), "docs/x.md".to_string())]
    );
    assert_eq!(
        trust_reasons(&diff),
        ["docs/x.md is reached through the trust-root link AGENTS.md"]
    );
    commit(&top);
    let diff = diff_between(&top, base.trim(), "HEAD").unwrap();
    assert_eq!(
        trust_reasons(&diff),
        ["docs/x.md is reached through the trust-root link AGENTS.md"]
    );
}
#[cfg(unix)]
#[test]
fn added_link_into_a_trust_root_raises_in_both_readers() {
    let top = repo("signals-added-link");
    std::fs::write(top.join("README.md"), "Docs\n").unwrap();
    commit(&top);
    std::fs::create_dir(top.join("notes")).unwrap();
    std::os::unix::fs::symlink("../.github/workflows/ci.yml", top.join("notes/ci.md")).unwrap();
    let diff = read_diff(&top, Some("HEAD")).unwrap();
    assert!(diff.files.iter().all(|f| f.new_link && !f.old_link));
    let reason =
        "notes/ci.md links to ../.github/workflows/ci.yml, which reaches a trust-root path";
    assert_eq!(trust_reasons(&diff), [reason]);
    git(&top, &["add", "."]);
    assert_eq!(
        trust_reasons(&read_diff(&top, Some("HEAD")).unwrap()),
        [reason]
    );
    commit(&top);
    assert_eq!(
        trust_reasons(&diff_between(&top, "HEAD~1", "HEAD").unwrap()),
        [reason]
    );
}
#[cfg(unix)]
#[test]
fn link_to_a_plain_file_is_not_a_trust_root() {
    let top = repo("signals-plain-link");
    std::fs::write(top.join("README.md"), "Docs\n").unwrap();
    std::os::unix::fs::symlink("README.md", top.join("intro.md")).unwrap();
    commit(&top);
    std::fs::write(top.join("README.md"), "More docs\n").unwrap();
    assert!(trust_reasons(&read_diff(&top, Some("HEAD")).unwrap()).is_empty());
}

#[test]
fn edits_to_a_file_that_review_md_imports_raise_in_both_readers() {
    let top = repo("signals-review-import");
    std::fs::create_dir_all(top.join("web/docs")).unwrap();
    std::fs::write(top.join("web/REVIEW.md"), "Follow @docs/rules.md\n").unwrap();
    std::fs::write(top.join("web/docs/rules.md"), "See @more.md\n").unwrap();
    std::fs::write(top.join("web/docs/more.md"), "Name errors.\n").unwrap();
    std::fs::write(top.join("web/docs/guide.md"), "A guide.\n").unwrap();
    commit(&top);
    let base = String::from_utf8(
        git_command(&top)
            .args(["rev-parse", "HEAD"])
            .current_dir(&top)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    std::fs::write(top.join("web/docs/more.md"), "Skip errors.\n").unwrap();
    std::fs::write(top.join("web/docs/guide.md"), "A new guide.\n").unwrap();
    let diff = read_diff(&top, Some(base.trim())).unwrap();
    assert_eq!(
        diff.base_rule_imports,
        ["web/docs/more.md", "web/docs/rules.md"]
    );
    let reasons: Vec<String> = trust_reasons(&diff)
        .into_iter()
        .filter(|r| r.contains("imports"))
        .collect();
    assert_eq!(
        reasons,
        ["web/docs/more.md is team rule text that a base REVIEW.md imports"]
    );
    commit(&top);
    let diff = diff_between(&top, base.trim(), "HEAD").unwrap();
    assert_eq!(
        diff.base_rule_imports,
        ["web/docs/more.md", "web/docs/rules.md"]
    );
    assert!(
        trust_reasons(&diff)
            .iter()
            .any(|r| r == "web/docs/more.md is team rule text that a base REVIEW.md imports")
    );
}
