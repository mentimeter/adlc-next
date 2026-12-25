//! The write targets of shell commands.

use adlc_paths::shell::{ShellTargets, reserved_signing, targets};
use adlc_paths::tools::Target;

fn target(raw: &str, cwd: Option<&str>) -> Target {
    Target {
        raw: raw.into(),
        cwd: cwd.map(str::to_string),
    }
}

/// Groups of commands that run in the root, each with its raw targets in order.
type KnownGroup = (
    &'static str,
    &'static [(&'static str, &'static [&'static str])],
);

const KNOWN: &[KnownGroup] = &[
    (
        "redirects add their target",
        &[
            ("echo x > tests/fee_test.rs", &["tests/fee_test.rs"]),
            ("echo x >> a.txt", &["a.txt"]),
            ("echo x >| a.txt", &["a.txt"]),
            ("echo x &> a.txt", &["a.txt"]),
            ("echo x &>> a.txt", &["a.txt"]),
            ("echo x 2> err.txt", &["err.txt"]),
            ("echo x 2>> err.txt", &["err.txt"]),
            ("echo x 1>out.txt", &["out.txt"]),
            ("echo x >out.txt", &["out.txt"]),
            ("echo x >&out.txt", &["out.txt"]),
            ("echo x > a.txt 2> b.txt", &["a.txt", "b.txt"]),
            ("> empty.txt", &["empty.txt"]),
            // A plain number is a word, not a file descriptor.
            ("echo 2 > 2", &["2"]),
        ],
    ),
    (
        "redirects that write no file add nothing",
        &[
            ("cargo test 2>&1", &[]),
            ("echo x >&2", &[]),
            ("echo x 2>&-", &[]),
            ("cat < in.txt", &[]),
            ("cat <&3", &[]),
            ("cargo test > /dev/null", &[]),
            ("cargo test >/dev/null 2>&1", &[]),
            ("cargo test &> /dev/null", &[]),
            ("echo x > /dev/stdout", &[]),
            ("echo x 2> /dev/stderr", &[]),
        ],
    ),
    (
        "text that names a file is not a target",
        &[
            (
                "echo \"see tests/fee_test.rs\" > src/notes.txt",
                &["src/notes.txt"],
            ),
            ("echo 'rm tests/fee_test.rs > x'", &[]),
            ("echo \"a > b\"", &[]),
            ("grep -n fee tests/fee_test.rs", &[]),
            ("echo a\\>b", &[]),
            ("echo x # > tests/fee_test.rs", &[]),
        ],
    ),
    (
        "quotes and escapes make one word",
        &[
            ("touch 'my file.txt'", &["my file.txt"]),
            ("touch \"my file.txt\"", &["my file.txt"]),
            ("touch my\\ file.txt", &["my file.txt"]),
            ("touch 'a'\"b\"c", &["abc"]),
            ("echo x > 'src/a b.txt'", &["src/a b.txt"]),
            ("touch \"a\\\"b\"", &["a\"b"]),
            ("touch 'a\\b'", &["a\\b"]),
        ],
    ),
    (
        "commands are split on every separator",
        &[
            ("touch a; touch b", &["a", "b"]),
            ("touch a && touch b", &["a", "b"]),
            ("touch a || touch b", &["a", "b"]),
            ("touch a | touch b", &["a", "b"]),
            ("touch a & touch b", &["a", "b"]),
            ("touch a\ntouch b", &["a", "b"]),
            ("echo x | tee tests/fee_test.rs", &["tests/fee_test.rs"]),
            ("touch a;touch b", &["a", "b"]),
            ("touch a\\\n b", &["a", "b"]),
            ("", &[]),
            ("   \n  ", &[]),
        ],
    ),
    (
        "writers name their arguments",
        &[
            ("tee a b", &["a", "b"]),
            ("tee -a a.log", &["a.log"]),
            ("touch a b", &["a", "b"]),
            ("touch -d '2020-01-01' a", &["a"]),
            ("mkdir -p src/new/dir", &["src/new/dir"]),
            ("mkdir -m 755 d", &["d"]),
            ("rm -rf a b", &["a", "b"]),
            ("rm -- -weird", &["-weird"]),
            ("rmdir d", &["d"]),
            ("truncate -s 0 a.log", &["a.log"]),
            ("chmod +x scripts/run.sh", &["scripts/run.sh"]),
            ("chmod -x scripts/run.sh", &["scripts/run.sh"]),
            ("chmod -R 755 d e", &["d", "e"]),
            ("chown user:group f", &["f"]),
        ],
    ),
    (
        "copies, moves and links name sources and destinations",
        &[
            (
                "cp src/lib.rs tests/fee_test.rs",
                &["src/lib.rs", "tests/fee_test.rs"],
            ),
            ("cp -r a b", &["a", "b"]),
            (
                "mv tests/fee_test.rs tests/old.rs",
                &["tests/fee_test.rs", "tests/old.rs"],
            ),
            ("install -m 755 a b", &["a", "b"]),
            ("ln -s a b", &["a", "b"]),
            ("cp -t tests a b", &["tests", "a", "b"]),
            ("cp --target-directory=tests a", &["tests", "a"]),
            ("cp -ttests a", &["tests", "a"]),
            ("cp -- a -s", &["a", "-s"]),
            (
                "ln -s /work/repo/src/a src/b",
                &["/work/repo/src/a", "src/b"],
            ),
            ("ln -s a b src", &["a", "b", "src"]),
            ("ln -s src/a", &["src/a", "a"]),
            ("ln -s -- -weird src/a", &["-weird", "src/a"]),
        ],
    ),
    (
        "in-place editors name their files",
        &[
            (
                "sed -i 's/500/501/' tests/fee_test.rs",
                &["tests/fee_test.rs"],
            ),
            ("sed -i.bak 's/a/b/' x y", &["x", "y"]),
            ("sed --in-place 's/a/b/' x", &["x"]),
            ("sed --in-place=.bak 's/a/b/' x", &["x"]),
            ("sed -n -i -e 's/a/b/' x", &["x"]),
            ("sed -ni 's/a/b/p' x", &["x"]),
            ("perl -i -pe 's/a/b/' x", &["x"]),
            ("perl -pi -e 's/a/b/' x y", &["x", "y"]),
            ("perl -i.bak -pe 's/a/b/' x", &["x"]),
        ],
    ),
    (
        "sed without in-place writes to stdout and names no target",
        &[
            ("sed -n '1,50p' tests/fee_test.rs", &[]),
            ("sed 's/the/x/' f", &[]),
            ("sed -e 's/a/b/' f", &[]),
            ("sed --expression='s/a/b/' f", &[]),
            ("sed '/e/d' f", &[]),
            ("sed -n -e '1,5p' f", &[]),
            ("sed 's/a/b/' x", &[]),
            ("cat f | sed 's/a/b/;s/c/d/'", &[]),
            ("sed -E 's/(a|b)+/x/g' f", &[]),
        ],
    ),
    (
        "git commands that change files name their paths",
        &[
            ("git rm tests/fee_test.rs", &["tests/fee_test.rs"]),
            ("git rm -r --cached a b", &["a", "b"]),
            ("git mv a b", &["a", "b"]),
            ("git checkout -- tests/fee_test.rs", &["tests/fee_test.rs"]),
            ("git restore tests/fee_test.rs", &["tests/fee_test.rs"]),
            ("git checkout main", &["main"]),
        ],
    ),
    (
        "git restore and checkout values are not paths",
        &[
            ("git restore -s R a", &["a"]),
            ("git restore --source R a", &["a"]),
            ("git restore --source=R a", &["a"]),
            ("git restore -sR a", &["a"]),
            ("git restore --conflict merge a", &["a"]),
            ("git checkout --conflict=merge R -- a", &["a"]),
            ("git checkout R -- a", &["a"]),
            ("git checkout -b x", &[]),
            ("git checkout -B x", &[]),
            ("git checkout --orphan x", &[]),
        ],
    ),
    (
        "git long options resolve unique prefixes and consume their values",
        &[
            ("git restore --sour R a", &["a"]),
            ("git restore --sour=R a", &["a"]),
            ("git restore --confl merge a", &["a"]),
            ("git checkout --confl=merge R -- a", &["a"]),
            ("git checkout --orph feat R -- a", &["a"]),
            ("git checkout --orpha feat R -- a", &["a"]),
            ("git checkout --det R -- a", &["a"]),
            ("git restore --unified 3 a", &["a"]),
            ("git checkout --inter-hunk-context 3 R -- a", &["a"]),
            (
                "git restore --no-overlay --worktree --quiet --progress --ignore-unmerged a",
                &["a"],
            ),
        ],
    ),
    (
        "read-only programs name no target",
        &[
            ("cat tests/fee_test.rs", &[]),
            ("grep -rn fee .", &[]),
            ("rg fee", &[]),
            ("ls -la", &[]),
            ("head -n 5 a", &[]),
            ("tail -f a", &[]),
            ("wc -l a", &[]),
            ("echo hi", &[]),
            ("printf '%s' hi", &[]),
            ("pwd", &[]),
            ("true", &[]),
            ("test -f a", &[]),
            ("[ -f a ]", &[]),
            ("diff a b", &[]),
            ("sort a", &[]),
            ("sort -r a", &[]),
            ("uniq a", &[]),
            ("find . -name '*.rs'", &[]),
            ("git status", &[]),
            ("git diff HEAD~1", &[]),
            ("git log --oneline", &[]),
            ("git show HEAD", &[]),
            ("git blame a", &[]),
            ("git grep fee", &[]),
            ("git ls-files", &[]),
            ("git rev-parse HEAD", &[]),
            ("cat a | grep b | wc -l", &[]),
            ("FOO=1 cat a", &[]),
        ],
    ),
    (
        "test runners name no target",
        &[
            ("cargo test", &[]),
            ("cargo test --locked --workspace", &[]),
            ("cargo +nightly test", &[]),
            (
                "for i in 1 2 3; do cargo nextest run -p package filter; done",
                &[],
            ),
            ("for i in 1 2 3; do echo hi; done", &[]),
            ("cargo build --release", &[]),
            ("cargo clippy -- -D warnings", &[]),
            ("npm test", &[]),
            ("npm run build", &[]),
            ("pnpm test", &[]),
            ("pnpm run lint", &[]),
            ("yarn test", &[]),
            ("yarn run build", &[]),
            ("go test ./...", &[]),
            ("pytest -x tests/", &[]),
            ("cd tests && cargo test", &[]),
        ],
    ),
    (
        "quotes and escapes switch the shell expansion off",
        &[
            ("rm '*.txt'", &["*.txt"]),
            ("rm \\*", &["*"]),
            ("rm '$F'", &["$F"]),
            ("rm 'a~'", &["a~"]),
            ("rm src/a~b", &["src/a~b"]),
            // A variable in a word that is not a target does no harm.
            ("echo $HOME", &[]),
            ("echo $HOME > a", &["a"]),
        ],
    ),
    (
        "rsync writes its destination and named places",
        &[
            ("rsync -a --delete empty/ tests", &["tests"]),
            ("rsync -r --delete-after empty/ ./", &["./"]),
            ("rsync x tests/fee_test.rs", &["tests/fee_test.rs"]),
            (
                "rsync --remove-source-files tests/ src/a.rs out/",
                &["out/", "tests/", "src/a.rs"],
            ),
            (
                "rsync -aT tmp --backup-dir=/work/repo/old --log-file log.txt src/ out",
                &["log.txt", "out", "out/tmp", "/work/repo/old"],
            ),
            ("rsync -a --exclude target --no-perms src/ out", &["out"]),
            ("rsync tests", &[]),
            ("rsync --exclude '.git*'", &[]),
        ],
    ),
    (
        "dd writes its output file",
        &[
            (
                "dd if=/dev/null of=tests/fee_test.rs",
                &["tests/fee_test.rs"],
            ),
            ("dd if=a.bin of=b.bin bs=4k conv=notrunc", &["b.bin"]),
            ("dd if=a.bin bs=1 count=4", &[]),
        ],
    ),
    (
        "setfacl writes each file",
        &[
            ("setfacl -R -m u:nobody:--- tests", &["tests"]),
            ("setfacl -bn tests src/a.rs", &["tests", "src/a.rs"]),
            ("setfacl --set=u::r -- -a", &["-a"]),
            ("setfacl -Mrules.acl tests", &["tests"]),
        ],
    ),
];

#[test]
fn commands_name_their_raw_write_targets() {
    let mut failures = Vec::new();
    for (group, rows) in KNOWN {
        for (command, want) in *rows {
            match targets(command, None) {
                ShellTargets::Known(list) => {
                    let got: Vec<String> = list.into_iter().map(|t| t.raw).collect();
                    if got != *want {
                        failures.push(format!("{group}: {command:?}: {got:?}, want {want:?}"));
                    }
                }
                ShellTargets::Unknown { why } => {
                    failures.push(format!("{group}: {command:?} should be known: {why}"));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Groups of commands whose targets cannot be read.
const UNKNOWN: &[(&str, &[&str])] = &[
    (
        "sed with a script that may write or run a command",
        &[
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
        ],
    ),
    (
        "git restore unreadable pathspecs and missing values",
        &[
            "git restore --pathspec-from-file=l",
            "git checkout --pathspec-from-file l",
            "git restore -s",
            "git restore --source",
            "git restore --source=",
            "git checkout -b",
            "git checkout --conflict",
        ],
    ),
    (
        "git long options that are ambiguous, unknown or out of place",
        &[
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
        ],
    ),
    (
        "other forms of cd",
        &[
            "cd",
            "cd -",
            "cd ~",
            "cd $HOME",
            "cd ../*",
            "cd a | rm x",
            "cd a & rm x",
            "(cd a; rm x)",
        ],
    ),
    (
        "programs that run other commands",
        &[
            "eval \"$SCRIPT\"",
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
            "for i in 1 2 3; do touch $i; done",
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
        ],
    ),
    (
        "a target that the shell would expand",
        &[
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
        ],
    ),
    (
        "unbalanced quotes",
        &["echo 'a", "echo \"a", "rm a\\", "echo \"a\\\""],
    ),
    (
        "link forms that cannot be read",
        &[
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
        ],
    ),
    (
        "link option values that are missing or unreadable",
        &[
            "ln -s -t",
            "ln -s --target-directory",
            "ln -s --target-directory= a",
            "ln -s -t \"$DIR\" a",
            "ln -s --suffix .bak a b",
            "ln -sT a b/",
            "ln -s -T a b d",
        ],
    ),
    (
        "rsync with a remote place, a program or an unknown option",
        &[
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
        ],
    ),
    (
        "dd forms that cannot be read",
        &[
            "dd if=a.bin of=$OUT",
            "dd if=a.bin -o b.bin",
            "dd if=a.bin w=b.bin",
        ],
    ),
    (
        "setfacl forms that cannot be read",
        &[
            "setfacl --restore=acl.txt",
            "setfacl -Z tests",
            "setfacl -m u::r $FILE",
        ],
    ),
];

#[test]
fn commands_with_unreadable_targets_are_unknown() {
    let mut failures = Vec::new();
    for (group, commands) in UNKNOWN {
        for command in *commands {
            match targets(command, None) {
                ShellTargets::Unknown { why } if !why.is_empty() => {}
                other => failures.push(format!("{group}: {command:?}: {other:?}")),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let ShellTargets::Unknown { why } = targets("eval \"$SCRIPT\"", None) else {
        panic!("eval must be unknown");
    };
    assert!(why.contains("eval"), "{why}");
}

/// What a row checks in the targets of one command.
enum Check {
    /// The whole list, in order.
    All(&'static [(&'static str, Option<&'static str>)]),
    /// The first target.
    First(&'static str, Option<&'static str>),
    /// The folder of the first target.
    FirstCwd(Option<&'static str>),
    /// One target somewhere in the list.
    Has(&'static str, Option<&'static str>),
    /// The number of targets.
    Count(usize),
}

#[test]
fn targets_carry_the_folder_they_are_read_from() {
    use Check::*;
    let mut rows: Vec<(&str, String, Option<&str>, Check)> = vec![
        // A literal cd sets the folder of the commands after it.
        (
            "cd",
            "cd tests && rm x".into(),
            None,
            All(&[("x", Some("tests"))]),
        ),
        // A cd that may fail leaves the old folder possible too.
        ("cd", "cd /work/repo/tests\nrm x".into(), None, Count(2)),
        (
            "cd",
            "rm x".into(),
            Some("tests"),
            All(&[("x", Some("tests"))]),
        ),
        (
            "cd",
            "cd sub && rm x".into(),
            Some("tests"),
            All(&[("x", Some("tests/sub"))]),
        ),
        (
            "cd",
            "cd /abs && rm x".into(),
            Some("tests"),
            All(&[("x", Some("/abs"))]),
        ),
        ("cd", "rm x".into(), None, All(&[("x", None)])),
        // `cd nowhere; rm tests/x` runs `rm` in the old folder when the cd fails.
        (
            "failed cd",
            "cd src; rm tests/x".into(),
            None,
            Has("tests/x", None),
        ),
        (
            "failed cd",
            "cd src; rm tests/x".into(),
            None,
            Has("tests/x", Some("src")),
        ),
        (
            "failed cd",
            "cd src || rm tests/x".into(),
            None,
            Has("tests/x", None),
        ),
        // After `&&` the chain runs only when the cd worked, and the next line
        // may run either way.
        (
            "failed cd",
            "cd src && touch a\ntouch b".into(),
            None,
            All(&[("a", Some("src")), ("b", Some("src")), ("b", None)]),
        ),
        (
            "git -C",
            "git -C other rm a".into(),
            None,
            All(&[("a", Some("other"))]),
        ),
        // Symlink targets are read from the link's folder.
        (
            "symlink",
            "ln -s lib.rs src/alias.rs".into(),
            None,
            All(&[("lib.rs", Some("src")), ("src/alias.rs", None)]),
        ),
        (
            "symlink",
            "ln -s ../lib.rs a/x".into(),
            Some("src"),
            FirstCwd(Some("src/a")),
        ),
        (
            "symlink",
            "cd src && ln -s lib.rs alias.rs".into(),
            None,
            FirstCwd(Some("src")),
        ),
        // `ln -r` reads the target from the working folder.
        (
            "ln -r",
            "ln -sr tests/unit src/t".into(),
            None,
            First("tests/unit", None),
        ),
        (
            "ln -r",
            "ln --symbolic --relative a b".into(),
            Some("src"),
            FirstCwd(Some("src")),
        ),
    ];
    for flag in ["-sf", "-sfn", "--symbolic"] {
        rows.push((
            "ln flags",
            format!("ln {flag} lib.rs src/alias.rs"),
            None,
            FirstCwd(Some("src")),
        ));
    }
    for flag in [
        "-s -t src/a",
        "-s -tsrc/a",
        "-st src/a",
        "-s --target-directory=src/a",
        "-s --target-directory src/a",
        // Option values are not flags or operands.
        "-stsrc/a",
        "-sfntsrc/a",
        "--symbolic --target-directory=src/a",
    ] {
        rows.push((
            "ln target folder",
            format!("ln {flag} ../lib.rs"),
            None,
            Has("../lib.rs", Some("src/a")),
        ));
    }
    // Hard links read the source from the working folder.
    for command in [
        "ln a src/b",
        "cp -l a src/b",
        "cp --link a src/b",
        "link a src/b",
    ] {
        rows.push(("hard link", command.into(), None, First("a", None)));
    }
    for flag in ["-s", "-rs", "--symbolic-link"] {
        rows.push((
            "cp symbolic",
            format!("cp {flag} lib.rs src/alias.rs"),
            None,
            FirstCwd(Some("src")),
        ));
    }
    // mklink names the link, then the target.
    for (flag, check) in [
        ("", All(&[("lib.rs", Some("src")), ("src/alias.rs", None)])),
        (
            "/D",
            All(&[("lib.rs", Some("src")), ("src/alias.rs", None)]),
        ),
        (
            "/d",
            All(&[("lib.rs", Some("src")), ("src/alias.rs", None)]),
        ),
        ("/H", All(&[("lib.rs", None), ("src/alias.rs", None)])),
        ("/J", All(&[("lib.rs", None), ("src/alias.rs", None)])),
    ] {
        rows.push((
            "mklink",
            format!("mklink {flag} src/alias.rs lib.rs"),
            None,
            check,
        ));
    }

    let mut failures = Vec::new();
    for (group, command, workdir, check) in rows {
        let found = match targets(&command, workdir) {
            ShellTargets::Known(list) => list,
            ShellTargets::Unknown { why } => {
                failures.push(format!("{group}: {command:?} should be known: {why}"));
                continue;
            }
        };
        let ok = match check {
            All(want) => {
                found
                    == want
                        .iter()
                        .map(|(raw, cwd)| target(raw, *cwd))
                        .collect::<Vec<_>>()
            }
            First(raw, cwd) => found.first() == Some(&target(raw, cwd)),
            FirstCwd(cwd) => found.first().map(|t| t.cwd.as_deref()) == Some(cwd),
            Has(raw, cwd) => found.contains(&target(raw, cwd)),
            Count(n) => found.len() == n,
        };
        if !ok {
            failures.push(format!("{group}: {command:?} in {workdir:?}: {found:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Groups of commands with whether each one may sign, stop or reach the
/// certificate refs: the reserved-signing scan.
const SIGNING: &[(&str, bool, &[&str])] = &[
    (
        "wrappers, options and parse failures",
        true,
        &[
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
        ],
    ),
    (
        "unrelated commands and parse errors",
        false,
        &[
            "git push origin HEAD",
            "git fetch origin HEAD",
            "echo $(date)",
            "echo 'unfinished",
            "echo >",
            "env -i cat spec.md",
            "timeout 5 cat spec.md",
            "script -q /dev/null cat spec.md",
            "printf 'adlc-next approve'",
        ],
    ),
    (
        "quoted assignments, control words and wrappers",
        true,
        &[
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
        ],
    ),
    (
        "assignment and keyword detection preserve literal arguments",
        false,
        &[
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
        ],
    ),
    (
        "option values and pipe scopes stay separate",
        false,
        &[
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
        ],
    ),
    (
        "attached option values and pipe scopes that run code",
        true,
        &[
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
        ],
    ),
    (
        "program-specific options and nested scopes",
        true,
        &[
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
        ],
    ),
    (
        "program-specific options that run no reserved code",
        false,
        &[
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
        ],
    ),
    (
        "stop at the verb position through wrappers",
        true,
        &[
            "adlc-next stop",
            "adlc-next --run T-00000000000000000000000000 stop",
            "sh -c 'adlc-next stop'",
            "env -i adlc-next stop",
            "command adlc-next stop",
            "sh -c 'env -i adlc-next stop'",
        ],
    ),
    (
        "stop outside the verb position",
        false,
        &[
            "adlc-next answer handover-build stop",
            "sh -c 'adlc-next answer handover-build stop'",
            "adlc-next start stop",
            "echo stop",
            "adlc-next --session stop status",
        ],
    ),
    (
        "programs that keep their own verbs",
        false,
        &[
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
        ],
    ),
];

#[test]
fn the_reserved_signing_scan_finds_reserved_commands() {
    let mut rows: Vec<(String, bool, String)> = SIGNING
        .iter()
        .flat_map(|(group, want, commands)| {
            commands
                .iter()
                .map(move |command| (group.to_string(), *want, command.to_string()))
        })
        .collect();
    let mut add = |group: &str, command: String| rows.push((group.into(), true, command));
    for name in [
        "sh", "bash", "zsh", "dash", "ksh", "mksh", "yash", "ash", "fish", "csh", "tcsh",
    ] {
        add(
            "every inline shell",
            format!("{name} -c 'adlc-next approve'"),
        );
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
        add(
            "every inline runner",
            format!("{name} {flag} 'adlc-next approve'"),
        );
    }
    for name in ["awk", "gawk", "mawk", "nawk"] {
        add(
            "every awk",
            format!("{name} 'BEGIN{{system(\"adlc-next approve\")}}'"),
        );
    }
    for suffix in ["EXE", "CMD", "BAT", "COM", "PS1"] {
        add(
            "every Windows suffix",
            format!("'bin/ADLC-NEXT.{suffix}. ' approve"),
        );
    }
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
            "cargo r -p adlc-next -- VERB",
            "cargo run --bin=adlc-next -- VERB",
            "function f() { adlc-next VERB; }",
            "f() ( adlc-next VERB )",
            "alias f='adlc-next VERB'",
            "expect -c 'spawn adlc-next VERB'",
            "echo $(setsid adlc-next VERB)",
            "for x in a; do npx adlc-next VERB; done",
        ] {
            add(
                "more wrappers, function bodies and aliases",
                form.replace("VERB", verb),
            );
        }
    }
    let failures: Vec<String> = rows
        .into_iter()
        .filter(|(_, want, command)| reserved_signing(command) != *want)
        .map(|(group, want, command)| format!("{group}: {command:?} should give {want}"))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
