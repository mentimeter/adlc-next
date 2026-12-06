//! The write targets of shell commands.

use adlc_paths::shell::{ShellTargets, targets};
use adlc_paths::tools::Target;

fn known_in(command: &str, workdir: Option<&str>) -> Vec<Target> {
    match targets(command, workdir) {
        ShellTargets::Known(list) => list,
        ShellTargets::Unknown { why } => panic!("{command:?} should be known, but: {why}"),
    }
}

/// The raw targets of a command that runs in the root.
fn raws(command: &str) -> Vec<String> {
    known_in(command, None).into_iter().map(|t| t.raw).collect()
}

fn unknown(command: &str) -> String {
    match targets(command, None) {
        ShellTargets::Unknown { why } => {
            assert!(!why.is_empty(), "{command:?}: the reason is empty");
            why
        }
        ShellTargets::Known(list) => panic!("{command:?} should be unknown, but: {list:?}"),
    }
}

fn none(command: &str) {
    assert_eq!(raws(command), Vec::<String>::new(), "{command:?}");
}

#[test]
fn redirects_add_their_target() {
    assert_eq!(raws("echo x > tests/fee_test.rs"), ["tests/fee_test.rs"]);
    assert_eq!(raws("echo x >> a.txt"), ["a.txt"]);
    assert_eq!(raws("echo x >| a.txt"), ["a.txt"]);
    assert_eq!(raws("echo x &> a.txt"), ["a.txt"]);
    assert_eq!(raws("echo x &>> a.txt"), ["a.txt"]);
    assert_eq!(raws("echo x 2> err.txt"), ["err.txt"]);
    assert_eq!(raws("echo x 2>> err.txt"), ["err.txt"]);
    assert_eq!(raws("echo x 1>out.txt"), ["out.txt"]);
    assert_eq!(raws("echo x >out.txt"), ["out.txt"]);
    assert_eq!(raws("echo x >&out.txt"), ["out.txt"]);
    assert_eq!(raws("echo x > a.txt 2> b.txt"), ["a.txt", "b.txt"]);
    assert_eq!(raws("> empty.txt"), ["empty.txt"]);
}

#[test]
fn redirects_that_write_no_file_add_nothing() {
    none("cargo test 2>&1");
    none("echo x >&2");
    none("echo x 2>&-");
    none("cat < in.txt");
    none("cat <&3");
    none("cargo test > /dev/null");
    none("cargo test >/dev/null 2>&1");
    none("cargo test &> /dev/null");
    none("echo x > /dev/stdout");
    none("echo x 2> /dev/stderr");
    // A plain number is a word, not a file descriptor.
    assert_eq!(raws("echo 2 > 2"), ["2"]);
}

#[test]
fn text_that_names_a_file_is_not_a_target() {
    assert_eq!(
        raws("echo \"see tests/fee_test.rs\" > src/notes.txt"),
        ["src/notes.txt"]
    );
    none("echo 'rm tests/fee_test.rs > x'");
    none("echo \"a > b\"");
    none("grep -n fee tests/fee_test.rs");
    none("echo a\\>b");
    none("echo x # > tests/fee_test.rs");
}

#[test]
fn quotes_and_escapes_make_one_word() {
    assert_eq!(raws("touch 'my file.txt'"), ["my file.txt"]);
    assert_eq!(raws("touch \"my file.txt\""), ["my file.txt"]);
    assert_eq!(raws("touch my\\ file.txt"), ["my file.txt"]);
    assert_eq!(raws("touch 'a'\"b\"c"), ["abc"]);
    assert_eq!(raws("echo x > 'src/a b.txt'"), ["src/a b.txt"]);
    assert_eq!(raws("touch \"a\\\"b\""), ["a\"b"]);
    assert_eq!(raws("touch 'a\\b'"), ["a\\b"]);
}

#[test]
fn commands_are_split_on_every_separator() {
    assert_eq!(raws("touch a; touch b"), ["a", "b"]);
    assert_eq!(raws("touch a && touch b"), ["a", "b"]);
    assert_eq!(raws("touch a || touch b"), ["a", "b"]);
    assert_eq!(raws("touch a | touch b"), ["a", "b"]);
    assert_eq!(raws("touch a & touch b"), ["a", "b"]);
    assert_eq!(raws("touch a\ntouch b"), ["a", "b"]);
    assert_eq!(
        raws("echo x | tee tests/fee_test.rs"),
        ["tests/fee_test.rs"]
    );
    assert_eq!(raws("touch a;touch b"), ["a", "b"]);
    assert_eq!(raws("touch a\\\n b"), ["a", "b"]);
    none("");
    none("   \n  ");
}

#[test]
fn writers_name_their_arguments() {
    assert_eq!(raws("tee a b"), ["a", "b"]);
    assert_eq!(raws("tee -a a.log"), ["a.log"]);
    assert_eq!(raws("touch a b"), ["a", "b"]);
    assert_eq!(raws("touch -d '2020-01-01' a"), ["a"]);
    assert_eq!(raws("mkdir -p src/new/dir"), ["src/new/dir"]);
    assert_eq!(raws("mkdir -m 755 d"), ["d"]);
    assert_eq!(raws("rm -rf a b"), ["a", "b"]);
    assert_eq!(raws("rm -- -weird"), ["-weird"]);
    assert_eq!(raws("rmdir d"), ["d"]);
    assert_eq!(raws("truncate -s 0 a.log"), ["a.log"]);
    assert_eq!(raws("chmod +x scripts/run.sh"), ["scripts/run.sh"]);
    assert_eq!(raws("chmod -x scripts/run.sh"), ["scripts/run.sh"]);
    assert_eq!(raws("chmod -R 755 d e"), ["d", "e"]);
    assert_eq!(raws("chown user:group f"), ["f"]);
}

#[test]
fn copies_and_moves_name_sources_and_destinations() {
    assert_eq!(
        raws("cp src/lib.rs tests/fee_test.rs"),
        ["src/lib.rs", "tests/fee_test.rs"]
    );
    assert_eq!(raws("cp -r a b"), ["a", "b"]);
    assert_eq!(
        raws("mv tests/fee_test.rs tests/old.rs"),
        ["tests/fee_test.rs", "tests/old.rs"]
    );
    assert_eq!(raws("install -m 755 a b"), ["a", "b"]);
    assert_eq!(raws("ln -s a b"), ["a", "b"]);
    assert_eq!(raws("cp -t tests a b"), ["tests", "a", "b"]);
    assert_eq!(raws("cp --target-directory=tests a"), ["tests", "a"]);
    assert_eq!(raws("cp -ttests a"), ["tests", "a"]);
}

#[test]
fn in_place_editors_name_their_files() {
    assert_eq!(
        raws("sed -i 's/500/501/' tests/fee_test.rs"),
        ["tests/fee_test.rs"]
    );
    assert_eq!(raws("sed -i.bak 's/a/b/' x y"), ["x", "y"]);
    assert_eq!(raws("sed --in-place 's/a/b/' x"), ["x"]);
    assert_eq!(raws("sed --in-place=.bak 's/a/b/' x"), ["x"]);
    assert_eq!(raws("sed -n -i -e 's/a/b/' x"), ["x"]);
    assert_eq!(raws("sed -ni 's/a/b/p' x"), ["x"]);
    assert_eq!(raws("perl -i -pe 's/a/b/' x"), ["x"]);
    assert_eq!(raws("perl -pi -e 's/a/b/' x y"), ["x", "y"]);
    assert_eq!(raws("perl -i.bak -pe 's/a/b/' x"), ["x"]);
}

#[test]
fn sed_without_in_place_writes_to_stdout_and_names_no_target() {
    for command in [
        "sed -n '1,50p' tests/fee_test.rs",
        "sed 's/the/x/' f",
        "sed -e 's/a/b/' f",
        "sed --expression='s/a/b/' f",
        "sed '/e/d' f",
        "sed -n -e '1,5p' f",
        "sed 's/a/b/' x",
        "cat f | sed 's/a/b/;s/c/d/'",
        "sed -E 's/(a|b)+/x/g' f",
    ] {
        none(command);
    }
}

#[test]
fn sed_with_a_script_that_may_write_or_run_a_command_is_unknown() {
    for command in [
        "sed 's/a/b/w out.txt' f",
        "sed 's/a/b/e' f",
        "sed 'w out.txt' f",
        "sed -n '1,3w out.txt' f",
        "sed -e 's/a/b/;w out.txt' f",
        "sed -n '/x/{w out.txt\n}' f",
        "sed -f script.sed f",
        "sed --file=script.sed f",
        "sed -n -f script.sed f",
        "sed 'W out.txt' f",
        "sed '$w out.txt' f",
        "sed 'e' f",
    ] {
        unknown(command);
    }
}

#[test]
fn git_commands_that_change_files_name_their_paths() {
    assert_eq!(raws("git rm tests/fee_test.rs"), ["tests/fee_test.rs"]);
    assert_eq!(raws("git rm -r --cached a b"), ["a", "b"]);
    assert_eq!(raws("git mv a b"), ["a", "b"]);
    assert_eq!(
        raws("git checkout -- tests/fee_test.rs"),
        ["tests/fee_test.rs"]
    );
    assert_eq!(raws("git restore tests/fee_test.rs"), ["tests/fee_test.rs"]);
}

#[test]
fn git_restore_and_checkout_values_are_not_paths() {
    for command in [
        "git restore -s R a",
        "git restore --source R a",
        "git restore --source=R a",
        "git restore -sR a",
        "git restore --conflict merge a",
        "git checkout --conflict=merge R -- a",
        "git checkout R -- a",
    ] {
        assert_eq!(raws(command), ["a"], "{command}");
    }
    for command in [
        "git checkout -b x",
        "git checkout -B x",
        "git checkout --orphan x",
    ] {
        none(command);
    }
    assert_eq!(raws("git checkout main"), ["main"]);
}

#[test]
fn git_restore_unreadable_pathspecs_and_missing_values_are_unknown() {
    for command in [
        "git restore --pathspec-from-file=l",
        "git checkout --pathspec-from-file l",
        "git restore -s",
        "git restore --source",
        "git restore --source=",
        "git checkout -b",
        "git checkout --conflict",
    ] {
        unknown(command);
    }
}

#[test]
fn git_long_options_resolve_unique_prefixes_and_consume_their_values() {
    for command in [
        "git restore --sour R a",
        "git restore --sour=R a",
        "git restore --confl merge a",
        "git checkout --confl=merge R -- a",
        "git checkout --orph feat R -- a",
        "git checkout --orpha feat R -- a",
        "git checkout --det R -- a",
        "git restore --unified 3 a",
        "git checkout --inter-hunk-context 3 R -- a",
        "git restore --no-overlay --worktree --quiet --progress --ignore-unmerged a",
    ] {
        assert_eq!(raws(command), ["a"], "{command}");
    }
    for command in [
        "git restore --pathspec-from=l",
        "git checkout --pathspec-from=l",
        "git restore --sour",
        "git checkout --confl",
        "git restore --p a",
        "git checkout --o a",
        "git restore --made-up a",
        "git checkout --source R a",
        "git restore --orphan feat a",
        "git checkout --no-ours a",
        "git restore --no-theirs a",
    ] {
        unknown(command);
    }
}

#[test]
fn read_only_programs_name_no_target() {
    for command in [
        "cat tests/fee_test.rs",
        "grep -rn fee .",
        "rg fee",
        "ls -la",
        "head -n 5 a",
        "tail -f a",
        "wc -l a",
        "echo hi",
        "printf '%s' hi",
        "pwd",
        "true",
        "test -f a",
        "[ -f a ]",
        "diff a b",
        "sort a",
        "sort -r a",
        "uniq a",
        "find . -name '*.rs'",
        "git status",
        "git diff HEAD~1",
        "git log --oneline",
        "git show HEAD",
        "git blame a",
        "git grep fee",
        "git ls-files",
        "git rev-parse HEAD",
        "cat a | grep b | wc -l",
        "FOO=1 cat a",
    ] {
        none(command);
    }
}

#[test]
fn test_runners_name_no_target() {
    for command in [
        "cargo test",
        "cargo test --locked --workspace",
        "cargo +nightly test",
        "cargo build --release",
        "cargo clippy -- -D warnings",
        "npm test",
        "npm run build",
        "pnpm test",
        "pnpm run lint",
        "yarn test",
        "yarn run build",
        "go test ./...",
        "pytest -x tests/",
        "cd tests && cargo test",
    ] {
        none(command);
    }
}

#[test]
fn a_literal_cd_sets_the_directory_of_the_commands_after_it() {
    assert_eq!(
        known_in("cd tests && rm x", None),
        [Target {
            raw: "x".into(),
            cwd: Some("tests".into())
        }]
    );
    assert_eq!(
        known_in("cd /work/repo/tests\nrm x", None).len(),
        2,
        "a cd that may fail leaves the old directory possible too"
    );
    assert_eq!(
        known_in("rm x", Some("tests")),
        [Target {
            raw: "x".into(),
            cwd: Some("tests".into())
        }]
    );
    assert_eq!(
        known_in("cd sub && rm x", Some("tests")),
        [Target {
            raw: "x".into(),
            cwd: Some("tests/sub".into())
        }]
    );
    assert_eq!(
        known_in("cd /abs && rm x", Some("tests")),
        [Target {
            raw: "x".into(),
            cwd: Some("/abs".into())
        }]
    );
    assert_eq!(
        known_in("rm x", None),
        [Target {
            raw: "x".into(),
            cwd: None
        }]
    );
}

#[test]
fn a_cd_that_may_fail_keeps_the_old_directory_as_a_possibility() {
    // `cd nowhere; rm tests/x` runs `rm` in the old directory when the cd fails.
    let found = known_in("cd src; rm tests/x", None);
    assert!(
        found.contains(&Target {
            raw: "tests/x".into(),
            cwd: None
        }),
        "{found:?}"
    );
    assert!(
        found.contains(&Target {
            raw: "tests/x".into(),
            cwd: Some("src".into())
        }),
        "{found:?}"
    );
    let found = known_in("cd src || rm tests/x", None);
    assert!(
        found.contains(&Target {
            raw: "tests/x".into(),
            cwd: None
        }),
        "{found:?}"
    );
    // After `&&` the chain runs only when the cd worked, and the next line
    // may run either way.
    let found = known_in("cd src && touch a\ntouch b", None);
    assert_eq!(
        found,
        [
            Target {
                raw: "a".into(),
                cwd: Some("src".into())
            },
            Target {
                raw: "b".into(),
                cwd: Some("src".into())
            },
            Target {
                raw: "b".into(),
                cwd: None
            },
        ]
    );
}

#[test]
fn other_forms_of_cd_are_unknown() {
    for command in [
        "cd",
        "cd -",
        "cd ~",
        "cd $HOME",
        "cd ../*",
        "cd a | rm x",
        "cd a & rm x",
        "(cd a; rm x)",
    ] {
        unknown(command);
    }
}

#[test]
fn programs_that_run_other_commands_are_unknown() {
    assert!(unknown("eval \"$SCRIPT\"").contains("eval"));
    for command in [
        "source env.sh",
        ". env.sh",
        "exec rm a",
        "ls | xargs rm",
        "sh -c 'rm a'",
        "bash -c 'rm a'",
        "zsh -c 'rm a'",
        "echo rm a | sh",
        "echo rm a | bash",
        "bash <<< 'rm a'",
        "echo $(rm a)",
        "echo `rm a`",
        "echo \"$(rm a)\"",
        "echo \"`rm a`\"",
        "cat <<EOF > a\nx\nEOF",
        "$CMD a",
        "somecustomtool a",
        "./script.sh",
        "/usr/local/bin/rm a",
        "if true; then rm a; fi",
        "for f in a; do rm $f; done",
        "echo a && { rm b; }",
        "find . -delete",
        "find . -exec rm {} ;",
        "find . -fprint out.txt",
        "npm install",
        "go build",
        "cargo install foo",
        "git commit -m x",
        "git diff --output=out.txt",
        "perl -pe 's/a/b/' x",
        "sort -o out a",
        "uniq in out",
        "rg --pre ./hook fee",
    ] {
        unknown(command);
    }
    assert_eq!(
        known_in("git -C other rm a", None),
        [Target {
            raw: "a".into(),
            cwd: Some("other".into()),
        }]
    );
}

#[test]
fn a_target_that_the_shell_would_expand_is_unknown() {
    for command in [
        "echo x > $FILE",
        "echo x > \"$FILE\"",
        "echo x > ${DIR}/a",
        "rm $F",
        "rm *.txt",
        "rm a?",
        "rm [ab]",
        "rm ~/notes",
        "rm ~",
        "rm {a,b}",
        "cp src/* dest",
        "touch \"a$B\"",
    ] {
        unknown(command);
    }
    // Quotes and escapes switch the expansion off.
    assert_eq!(raws("rm '*.txt'"), ["*.txt"]);
    assert_eq!(raws("rm \\*"), ["*"]);
    assert_eq!(raws("rm '$F'"), ["$F"]);
    assert_eq!(raws("rm 'a~'"), ["a~"]);
    assert_eq!(raws("rm src/a~b"), ["src/a~b"]);
    // A variable in a word that is not a target does no harm.
    none("echo $HOME");
    assert_eq!(raws("echo $HOME > a"), ["a"]);
}

#[test]
fn unbalanced_quotes_are_unknown() {
    for command in ["echo 'a", "echo \"a", "rm a\\", "echo \"a\\\""] {
        unknown(command);
    }
}
#[test]
fn symlink_targets_are_read_from_the_links_folder() {
    let found = known_in("ln -s lib.rs src/alias.rs", None);
    assert_eq!(
        found,
        [
            Target {
                raw: "lib.rs".into(),
                cwd: Some("src".into())
            },
            Target {
                raw: "src/alias.rs".into(),
                cwd: None
            }
        ]
    );
    assert_eq!(
        known_in("ln -s ../lib.rs a/x", Some("src"))[0]
            .cwd
            .as_deref(),
        Some("src/a")
    );
    assert_eq!(
        known_in("cd src && ln -s lib.rs alias.rs", None)[0]
            .cwd
            .as_deref(),
        Some("src")
    );
    assert_eq!(
        raws("ln -s /work/repo/src/a src/b"),
        ["/work/repo/src/a", "src/b"]
    );
    assert_eq!(raws("ln -s a b"), ["a", "b"]);
}

#[test]
fn ln_relative_reads_the_target_from_the_working_folder() {
    assert_eq!(
        known_in("ln -sr tests/unit src/t", None)[0],
        Target {
            raw: "tests/unit".into(),
            cwd: None
        }
    );
    assert_eq!(
        known_in("ln --symbolic --relative a b", Some("src"))[0]
            .cwd
            .as_deref(),
        Some("src")
    );
}

#[test]
fn ln_options_and_forms() {
    for flag in ["-sf", "-sfn", "--symbolic"] {
        assert_eq!(
            known_in(&format!("ln {flag} lib.rs src/alias.rs"), None)[0]
                .cwd
                .as_deref(),
            Some("src")
        );
    }
    for flag in [
        "-s -t src/a",
        "-s -tsrc/a",
        "-st src/a",
        "-s --target-directory=src/a",
        "-s --target-directory src/a",
    ] {
        let found = known_in(&format!("ln {flag} ../lib.rs"), None);
        assert!(
            found.contains(&Target {
                raw: "../lib.rs".into(),
                cwd: Some("src/a".into())
            }),
            "{flag}: {found:?}"
        );
    }
    assert_eq!(raws("ln -s a b src"), ["a", "b", "src"]);
    assert_eq!(raws("ln -s src/a"), ["src/a", "a"]);
    assert_eq!(raws("ln -s -- -weird src/a"), ["-weird", "src/a"]);
}

#[test]
fn hard_links_read_the_source_from_the_working_folder() {
    for command in [
        "ln a src/b",
        "cp -l a src/b",
        "cp --link a src/b",
        "link a src/b",
    ] {
        assert_eq!(
            known_in(command, None)[0],
            Target {
                raw: "a".into(),
                cwd: None
            }
        );
    }
}

#[test]
fn cp_symbolic_link_is_a_link() {
    for flag in ["-s", "-rs", "--symbolic-link"] {
        assert_eq!(
            known_in(&format!("cp {flag} lib.rs src/alias.rs"), None)[0]
                .cwd
                .as_deref(),
            Some("src")
        );
    }
}

#[test]
fn mklink_names_link_then_target() {
    for (flag, cwd) in [
        ("", Some("src")),
        ("/D", Some("src")),
        ("/d", Some("src")),
        ("/H", None),
        ("/J", None),
    ] {
        assert_eq!(
            known_in(&format!("mklink {flag} src/alias.rs lib.rs"), None),
            [
                Target {
                    raw: "lib.rs".into(),
                    cwd: cwd.map(str::to_string)
                },
                Target {
                    raw: "src/alias.rs".into(),
                    cwd: None
                }
            ]
        );
    }
}

#[test]
fn link_forms_that_cannot_be_read_are_unknown() {
    for command in [
        "ln -s \"$X\" l",
        "ln -s a* d",
        "ln -s ..",
        "ln -S .bak a b",
        "ln -b a b",
        "ln --backup a b",
        "ln --suffix=.bak a b",
        "mklink /X a b",
        "mklink a",
        "link a",
    ] {
        unknown(command);
    }
}
#[test]
fn link_option_values_are_not_flags_or_operands() {
    assert_eq!(raws("cp -ttests a"), ["tests", "a"]);
    assert_eq!(raws("cp -- a -s"), ["a", "-s"]);
    for flag in [
        "-stsrc/a",
        "-sfntsrc/a",
        "--symbolic --target-directory=src/a",
    ] {
        let found = known_in(&format!("ln {flag} ../lib.rs"), None);
        assert!(
            found.contains(&Target {
                raw: "../lib.rs".into(),
                cwd: Some("src/a".into())
            }),
            "{flag}: {found:?}"
        );
    }
    for command in [
        "ln -s -t",
        "ln -s --target-directory",
        "ln -s --target-directory= a",
        "ln -s -t \"$DIR\" a",
        "ln -s --suffix .bak a b",
        "ln -sT a b/",
        "ln -s -T a b d",
    ] {
        unknown(command);
    }
}

#[test]
fn reserved_signing_checks_wrappers_options_and_parse_failures() {
    for command in [
        "env -i adlc-next approve",
        "env -u NAME adlc-next approve",
        "env --unset NAME --chdir /repo X=1 adlc-next approve",
        "command -p adlc-next approve",
        "exec -a x adlc-next approve",
        "nice adlc-next approve",
        "nice -n 5 adlc-next approve",
        "timeout 5 adlc-next approve",
        "timeout -k 2 5 adlc-next approve",
        "nohup adlc-next approve",
        "xargs -n 1 adlc-next approve",
        "xargs -I X adlc-next approve",
        "script -q -c 'adlc-next approve' /dev/null",
        "script -q /dev/null adlc-next approve",
        "bash -lc 'adlc-next approve'",
        "bash -ec 'adlc-next approve'",
        "git -c alias.u=update-ref u refs/adlc/cert/T-x HEAD",
        "git -calias.u=update-ref u refs/adlc/cert/T-x HEAD",
        "git push . HEAD:refs/adlc/cert/T-x",
        "git fetch . HEAD:refs/adlc/cert/T-x",
        "echo $(adlc-next approve)",
        "echo $(git commit-tree tree)",
        "echo $(git update-ref refs/heads/synthetic HEAD)",
        "echo $(cat refs/adlc/cert/T-x)",
        "adlc-next approve >",
    ] {
        assert!(adlc_paths::shell::reserved_signing(command), "{command}");
    }
}

#[test]
fn reserved_signing_leaves_unrelated_commands_and_parse_errors_alone() {
    for command in [
        "git push origin HEAD",
        "git fetch origin HEAD",
        "echo $(date)",
        "echo 'unfinished",
        "echo >",
        "env -i cat spec.md",
        "timeout 5 cat spec.md",
        "script -q /dev/null cat spec.md",
        "printf 'adlc-next approve'",
    ] {
        assert!(!adlc_paths::shell::reserved_signing(command), "{command}");
    }
}
#[test]
fn reserved_signing_checks_quoted_assignments_control_words_and_wrappers() {
    for command in [
        "bash<<EOF\nprintf hello\nEOF",
        "cat x | python3 -W ignore",
        "cat x | node --input-type module",
        "echo 'adlc-next approve' > x; source x",
        "read; eval \"$REPLY\"",
        "builtin export GIT_CONFIG_GLOBAL=x; git status",
        "if true; then GIT_CONFIG_GLOBAL=x git status; fi",
        "true && { A=adlc; eval \"$A-next approve\"; }",
        "echo 'adlc-next approve' > x; . x",
        "cat x | . /dev/stdin",
        "builtin eval 'adlc-next approve'",
        "command eval adlc-next approve",
        "ksh -c 'adlc-next approve'",
        "csh -c 'adlc-next approve'",
        "busybox sh -c 'adlc-next approve'",
        "sudo --role role --type type --command-timeout 10 --chroot root adlc-next approve",
        "script -E always -o 10 out.log adlc-next approve",
        "ENV -iS 'ADLC-NEXT approve'",
        "read X; eval \"$X\"",
        "printf -vX %s adlc-next; $X approve",
        "for X in adlc-next; do $X approve; done",
        "set -- adlc-next approve; eval \"$*\"",
        "mapfile X; eval \"${X[0]}\"",
        "getopts x X; eval \"$X\"",
        "read -a \"$N\"; eval \"$X\"",
        "sh -c \"$X\"; X=anything",
        "cat x | bash -o errexit",
        "cat x | source /dev/stdin",
        "python3 -c'import os; os.system(\"adlc-next approve\")'",
        "node --eval='adlc-next approve'",
        "cmd /c 'adlc-next approve'",
        "pwsh -ec anything",
        "git hash-object -wtcommit x",
        "git hash-object -w -t tag x",
        "git push . \"HEAD:$R\"",
        "git -c includeIf.onbranch:x.path=y status",
        "git config set include.path x",
        "git config alias.u get",
        "git config alias.u list",
        "bash -c 'env \"GIT_CONFIG_PARAMETERS=x\" git status'",
        "GIT_CONFIG_GLOBAL=x sh -c 'git status'",
        "X=adlc-next; sh -c 'eval \"$X approve\"'",
        "bash -c 'export GIT_CONFIG_GLOBAL=x; git status'",
        "X='1' adlc-next approve",
        "X='1' git update-ref refs/adlc/cert/T-x HEAD",
        "X='1' git commit-tree -S -p HEAD -m x HEAD^{tree}",
        "X=\"1\" adlc-next approve",
        "if :; then git commit-tree -S HEAD^{tree}; fi",
        "if true; then adlc-next approve; fi",
        "true && { adlc-next approve; }",
        "! adlc-next approve",
        "time adlc-next approve",
        "while true; do adlc-next approve; done",
        "until true; do adlc-next approve; done",
        "if false; then true; elif true; then adlc-next approve; else adlc-next approve; fi",
        "echo approve | xargs adlc-next",
        "echo status | xargs git",
        "xargs -n 1 git status",
        "env -S 'adlc-next approve'",
        "env --split-string 'adlc-next approve'",
        "env --split-string='adlc-next approve'",
        "sudo -u root adlc-next approve",
        "sudo -g synthetic -C 3 -D /repo -h localhost -p prompt -U synthetic adlc-next approve",
        "git -c Alias.u=update-ref u refs/adlc/x HEAD",
        "git --config-env=alias.u=V u",
        "git --config-env Alias.u=V u",
        "stdbuf -o0 adlc-next approve",
        "stdbuf -o 0 adlc-next approve",
        "arch -arm64 adlc-next approve",
        "caffeinate adlc-next approve",
        "caffeinate -t 5 -w 1 adlc-next approve",
    ] {
        assert!(adlc_paths::shell::reserved_signing(command), "{command}");
    }
}

#[test]
fn assignment_and_keyword_detection_preserve_literal_arguments() {
    for command in [
        "cat x | awk -f fmt.awk",
        "cat x | awk -ffmt.awk",
        "cat x | sh -f run.sh",
        "cat x | python3 -s fmt.py",
        "cat x | python3 -W ignore fmt.py",
        "cat x | node --input-type module fmt.js",
        "$CC $CFLAGS x.c",
        "git push origin $B",
        "git hash-object -w file",
        "git log refs/adlc/cert/T-x",
        "git commit -m 'refs/adlc approve adlc-next'",
        "git commit --message='refs/adlc approve adlc-next'",
        "git config --get alias.u",
        "git config get alias.u",
        "git diff | python3 fmt.py",
        "awk '{print $1}' | python3 x.py",
        "sh run.sh",
        "sh < run.sh",
        "eval \"$SCRIPT\"",
        "python3 -c 'print(1)'",
        "perl -pi -e 's/a/b/' src/a.rs",
        "grep approve -r .",
        "cat approve.txt",
        "git commit -m 'fix approve flow in adlc-next'",
        "git push origin HEAD",
        "echo X='1' adlc-next approve",
        "'X=1' adlc-next approve",
        "X\\=1 adlc-next approve",
        "'if' adlc-next approve",
        "env -S 'cat approve.txt'",
    ] {
        assert!(!adlc_paths::shell::reserved_signing(command), "{command}");
    }
}

#[test]
fn signing_checks_every_inline_runner_group_and_windows_suffix() {
    for name in [
        "sh", "bash", "zsh", "dash", "ksh", "mksh", "yash", "ash", "fish", "csh", "tcsh",
    ] {
        let command = format!("{name} -c 'adlc-next approve'");
        assert!(adlc_paths::shell::reserved_signing(&command), "{command}");
    }
    for (name, flag) in [
        ("python3", "-ic"),
        ("pypy3", "-c"),
        ("node", "--eval"),
        ("nodejs", "--print"),
        ("bun", "-e"),
        ("deno", "eval"),
        ("perl", "-pe"),
        ("ruby", "-E"),
        ("lua", "-e"),
        ("luajit", "-e"),
        ("osascript", "-e"),
        ("php", "-r"),
        ("pwsh", "-Command"),
        ("cmd", "/k"),
    ] {
        let command = format!("{name} {flag} 'adlc-next approve'");
        assert!(adlc_paths::shell::reserved_signing(&command), "{command}");
    }
    for name in ["awk", "gawk", "mawk", "nawk"] {
        let command = format!("{name} 'BEGIN{{system(\"adlc-next approve\")}}'");
        assert!(adlc_paths::shell::reserved_signing(&command), "{command}");
    }
    for suffix in ["EXE", "CMD", "BAT", "COM", "PS1"] {
        let command = format!("'bin/ADLC-NEXT.{suffix}. ' approve");
        assert!(adlc_paths::shell::reserved_signing(&command), "{command}");
    }
}

#[test]
fn signing_review_keeps_option_values_and_pipe_scopes_separate() {
    for command in [
        "python3 -m pytest --cov $(git diff --name-only)",
        "bash scripts/release.sh --version \"$(cat VERSION)\"",
        "grep update-ref x | sh scripts/report.sh",
        "echo 'adlc-next approve' | sh scripts/report.sh",
        "cat p | bash -c 'cat'",
        "cat p | ( cat )",
        "cat p | if true; then cat; fi; sh",
        "cat p | while :; do cat; break; done; sh",
        "env -u '-Sadlc-next approve' printf hello",
        "python3 script.py -c \"$(date)\"",
        "node script.js --eval \"$(date)\"",
    ] {
        assert!(!adlc_paths::shell::reserved_signing(command), "{command}");
    }
    for command in [
        "cat p | python3 -Wonce",
        "cat p | node -rmod",
        "cat p | bash -c 'cat; sh'",
        "cat p | { cat; sh; }",
        "tee >(env -S sh)",
        "cat <(sh)",
        "echo 'adlc-next approve' >&x.sh; sh x.sh",
        "builtin eval -- 'adlc-next approve'",
        "script -aqt 0 out.log adlc-next approve",
        "env -vP bin adlc-next approve",
        "sudo -nuroot adlc-next approve",
        "sudo -nT10 -rrole adlc-next approve",
        "'time' -p adlc-next approve",
        "\"builtin\" command adlc-next approve",
        "X=adlc-next; $X ${Y:-approve}",
    ] {
        assert!(adlc_paths::shell::reserved_signing(command), "{command}");
    }
}

#[test]
fn signing_rereview_uses_program_specific_options_and_nested_scopes() {
    for command in [
        "perl -Ilib -e 'system(\"adlc-next approve\")'",
        "perl -MFile::Spec -e 'system(\"adlc-next approve\")'",
        "perl -mFile::Spec -e 'system(\"adlc-next approve\")'",
        "perl -0777 -ne 'system(\"adlc-next approve\")' f",
        "ruby -rjson -le 'system(\"adlc-next approve\")'",
        "ruby -l -e 'system(\"adlc-next approve\")'",
        "lua -lsocket -e 'adlc-next approve'",
        "luajit -lsocket -e 'adlc-next approve'",
        "cat p | if true; then { cat; }; sh; fi",
        "cat p | while :; do { true; }; sh; break; done",
        "cat p | { case x in x) true;; esac; sh; }",
        "cat p | ( ( cat ); sh )",
        "script -q out.log -qc'adlc-next approve'",
        "bash +O extglob -c 'adlc-next approve'",
        "echo 'adlc-next approve' > ./x.sh; bash -xopipefail .//x.sh",
        "IFS=,; X='adlc-next,approve'; $X",
        "CC=gcc; read CC; $CC approve",
        "S=sh; cat p | $S",
        "env -S git update-ref refs/adlc/cert/T-1 HEAD",
        "env -S'adlc-next' approve",
    ] {
        assert!(adlc_paths::shell::reserved_signing(command), "{command}");
    }
    for command in [
        "CC=gcc; $CC -o app main.c",
        "export CC=gcc; $CC -o app main.c",
        "X='cargo test'; $X",
        "CC=gcc; CC=clang; $CC -o app main.c",
        "set -- gcc; \"$@\" approve",
        "CC=gcc; cat p | $CC -x c -",
        "pwsh 'adlc-next approve'",
        "powershell -File check.ps1 refs/adlc/cert/T-1",
        "cat p | if true; then if true; then cat; fi; cat; fi; sh",
        "env -S printf 'adlc-next approve'",
        "echo 'adlc-next approve' > notes; bash -xo pipefail check.sh",
    ] {
        assert!(!adlc_paths::shell::reserved_signing(command), "{command}");
    }
}
#[test]
fn stop_is_reserved_only_at_the_verb_position_through_wrappers() {
    for command in [
        "adlc-next stop",
        "adlc-next --run T-00000000000000000000000000 stop",
        "sh -c 'adlc-next stop'",
        "env -i adlc-next stop",
        "command adlc-next stop",
        "sh -c 'env -i adlc-next stop'",
    ] {
        assert!(adlc_paths::shell::reserved_signing(command), "{command}");
    }
    for command in [
        "adlc-next answer handover-build stop",
        "sh -c 'adlc-next answer handover-build stop'",
        "adlc-next start stop",
        "echo stop",
        "adlc-next --session stop status",
    ] {
        assert!(!adlc_paths::shell::reserved_signing(command), "{command}");
    }
}

#[test]
fn reserved_signing_reads_more_wrappers_function_bodies_and_aliases() {
    for verb in ["stop", "approve"] {
        for form in [
            "setsid -w adlc-next VERB",
            "doas -u root adlc-next VERB",
            "unbuffer -p adlc-next VERB",
            "chronic -e adlc-next VERB",
            "watch -n 2 adlc-next VERB",
            "watch 'adlc-next VERB'",
            "watch -x adlc-next VERB",
            "flock -w 5 /tmp/run.lock adlc-next VERB",
            "flock /tmp/run.lock --command 'adlc-next VERB'",
            r"find . -maxdepth 0 -ok adlc-next VERB \;",
            "parallel -j 2 'adlc-next VERB' ::: x",
            "parallel ::: 'adlc-next VERB'",
            "echo VERB | parallel adlc-next",
            "npx adlc-next@1.2.0 VERB",
            "npx @scope/adlc-next VERB",
            "npx -c 'adlc-next VERB'",
            "bunx adlc-next VERB",
            "cargo +stable run --release -- VERB",
            "cargo r -p adlc-core -- VERB",
            "cargo run --bin=adlc-next -- VERB",
            "function f() { adlc-next VERB; }",
            "f() ( adlc-next VERB )",
            "alias f='adlc-next VERB'",
            "expect -c 'spawn adlc-next VERB'",
            "echo $(setsid adlc-next VERB)",
            "for x in a; do npx adlc-next VERB; done",
        ] {
            let command = form.replace("VERB", verb);
            assert!(adlc_paths::shell::reserved_signing(&command), "{command}");
        }
    }
    for command in [
        "setsid cat spec.md",
        "watch -n 1 ls",
        "flock /tmp/run.lock cargo build",
        "find . -name '*.rs' -exec grep -n stop {} +",
        "parallel echo ::: a b",
        "npx prettier --check .",
        "cargo run --bin demo -- stop",
        "cargo run --example demo -- approve",
        "cargo run -- status",
        "cargo test run -- stop",
        "function f { adlc-next status; }; f",
        "alias ll='ls -l'",
        "expect script.exp",
        "expect -c 'puts done'",
    ] {
        assert!(!adlc_paths::shell::reserved_signing(command), "{command}");
    }
}

#[test]
fn rsync_writes_its_destination_and_named_places() {
    assert_eq!(raws("rsync -a --delete empty/ tests"), ["tests"]);
    assert_eq!(raws("rsync -r --delete-after empty/ ./"), ["./"]);
    assert_eq!(raws("rsync x tests/fee_test.rs"), ["tests/fee_test.rs"]);
    assert_eq!(
        raws("rsync --remove-source-files tests/ src/a.rs out/"),
        ["out/", "tests/", "src/a.rs"]
    );
    assert_eq!(
        raws("rsync -aT tmp --backup-dir=/work/repo/old --log-file log.txt src/ out"),
        ["log.txt", "out", "out/tmp", "/work/repo/old"]
    );
    assert_eq!(
        raws("rsync -a --exclude target --no-perms src/ out"),
        ["out"]
    );
    none("rsync tests");
    none("rsync --exclude '.git*'");
}

#[test]
fn rsync_with_a_remote_place_a_program_or_an_unknown_option_is_unknown() {
    for command in [
        "rsync -a src/ host:out",
        "rsync -a host::module/ out",
        "rsync -a rsync://host/module/ out",
        "rsync -e ssh src/ out",
        "rsync -ae ssh src/ out",
        "rsync --rsh=ssh src/ out",
        "rsync --rsync-path 'sudo rsync' src/ out",
        "rsync --read-batch=batch out",
        "rsync --unknown-option src/ out",
        "rsync -Z src/ out",
        "rsync --delete=yes src/ out",
        "rsync src/ $DEST",
    ] {
        unknown(command);
    }
}

#[test]
fn dd_writes_its_output_file() {
    assert_eq!(
        raws("dd if=/dev/null of=tests/fee_test.rs"),
        ["tests/fee_test.rs"]
    );
    assert_eq!(raws("dd if=a.bin of=b.bin bs=4k conv=notrunc"), ["b.bin"]);
    none("dd if=a.bin bs=1 count=4");
    for command in [
        "dd if=a.bin of=$OUT",
        "dd if=a.bin -o b.bin",
        "dd if=a.bin w=b.bin",
    ] {
        unknown(command);
    }
}

#[test]
fn setfacl_writes_each_file() {
    assert_eq!(raws("setfacl -R -m u:nobody:--- tests"), ["tests"]);
    assert_eq!(raws("setfacl -bn tests src/a.rs"), ["tests", "src/a.rs"]);
    assert_eq!(raws("setfacl --set=u::r -- -a"), ["-a"]);
    assert_eq!(raws("setfacl -Mrules.acl tests"), ["tests"]);
    for command in [
        "setfacl --restore=acl.txt",
        "setfacl -Z tests",
        "setfacl -m u::r $FILE",
    ] {
        unknown(command);
    }
}
