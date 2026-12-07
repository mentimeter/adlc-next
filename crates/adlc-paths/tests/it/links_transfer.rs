//! Regression cases for link parsing and paths moved in the same command.
#![cfg(unix)]

use crate::table::{DENY, Want, expect, next, report};
use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{StepContext, decide};
use adlc_paths::shell::read;
use serde_json::json;
use std::{fs, os::unix::fs::symlink};

fn repo() -> Scratch {
    let scratch = adlc_conformance::target_scratch!("links-review");
    for dir in ["repo/src", "repo/tests/unit", "outside"] {
        fs::create_dir_all(scratch.path.join(dir)).unwrap();
    }
    for file in ["repo/tests/unit/fee_test.rs", "outside/secret"] {
        fs::write(scratch.path.join(file), "").unwrap();
    }
    scratch
}

/// [`repo`] with more files to move and copy.
fn transfer_repo() -> Scratch {
    let scratch = repo();
    for dir in ["repo/src/a", "repo/src/copies"] {
        fs::create_dir_all(scratch.path.join(dir)).unwrap();
    }
    for file in [
        "repo/src/a.rs",
        "repo/src/a/lib.rs",
        "repo/src/lib.rs",
        "repo/src/x",
    ] {
        fs::write(scratch.path.join(file), "").unwrap();
    }
    scratch
}

/// The step a row runs in.
#[derive(Clone, Copy)]
enum Step {
    /// `**` with nothing frozen.
    Broad,
    /// `src/**` and `tests/**`, with `tests/unit/fee_test.rs` frozen.
    Narrow,
    /// `src/**` with nothing frozen.
    Src,
    /// `**` with `tests/unit/fee_test.rs` frozen.
    Open,
}

fn context(scratch: &Scratch, step: Step) -> StepContext {
    let (may_write, frozen): (&[&str], &[&str]) = match step {
        Step::Broad => (&["**"], &[]),
        Step::Narrow => (&["src/**", "tests/**"], &["tests/unit/fee_test.rs"]),
        Step::Src => (&["src/**"], &[]),
        Step::Open => (&["**"], &["tests/unit/fee_test.rs"]),
    };
    StepContext {
        harness: "opencode".into(),
        root: scratch.path.join("repo").to_str().unwrap().into(),
        step: "build".into(),
        may_write: may_write.iter().map(|s| s.to_string()).collect(),
        frozen: frozen.iter().map(|s| s.to_string()).collect(),
        harness_owned: vec![],
        scratchpad: None,
    }
}

const SEPARATELY: Want = next(&["separately"]);
const LINK_LATER: Want = next(&["Make the link after the move or copy"]);

/// One shell command and the decision it needs. `{root}` in the command
/// stands for the repository root. `transfer` picks [`transfer_repo`].
struct Row {
    name: &'static str,
    transfer: bool,
    step: Step,
    tool: &'static str,
    command: String,
    workdir: Option<&'static str>,
    want: Want,
}

fn rows(
    name: &'static str,
    transfer: bool,
    step: Step,
    commands: impl IntoIterator<Item = String>,
    want: Want,
) -> impl Iterator<Item = Row> {
    commands.into_iter().map(move |command| Row {
        name,
        transfer,
        step,
        tool: "bash",
        command,
        workdir: None,
        want,
    })
}

fn texts(commands: &[&str]) -> Vec<String> {
    commands.iter().map(|c| c.to_string()).collect()
}

#[test]
fn explicit_dot_link_targets_are_read() {
    let line = read("ln -s . src/here", None).unwrap();
    let place = &line.commands[0].links[0].places[0];
    assert_eq!(place.path.raw, "src/here");
    assert_eq!(place.target.raw, ".");
    assert_eq!(place.target.cwd.as_deref(), Some("src"));
}

#[test]
fn link_and_transfer_commands_get_the_right_decision() {
    use Step::*;
    let (r, t) = (false, true);
    // A link made, then its parent moved or copied by `{program} {option} src/p/q`.
    let escape = |program: &str, option: &str| {
        format!(
            "mkdir -p src/p/q/b && ln -s ../../../tests/unit src/p/q/b/t && {program} {option} src/p/q && echo x > tests/q/b/t/fee_test.rs"
        )
    };
    let suffixed = |program: &str, suffix: &str| {
        format!(
            "mkdir -p src/p/q/b && ln -s ../../../tests/unit src/p/q/b/t && {program} -r {suffix} src/p/q tests && echo x > tests/q/b/t/fee_test.rs"
        )
        .replace("mv -r ", "mv ")
    };
    let alias = |link: &str, alias: &str| {
        format!("ln -s ../tests/unit src/{link} && echo x > src/{alias}/fee_test.rs")
    };
    let mut all: Vec<Row> = Vec::new();
    all.extend(rows(
        "unreadable link options are denied in broad steps",
        r,
        Broad,
        texts(&[
            "cp -al ../outside x && echo hi > x/secret",
            "ln -b ../outside/secret h && echo hi > h",
            "ln --sym ../outside x && echo hi > x/secret",
            "ln --target=. ../outside/secret && echo hi > secret",
            "cp -as {root}/../outside x && echo hi > x/secret",
            "cp -lp ../outside/secret h && echo hi > h",
            "ln --backup=numbered src/a src/b",
            "ln --suffix=.old src/a src/b",
            "ln -S .old src/a src/b",
            "ln --unknown src/a src/b",
            "custom-helper && ln -b src/a src/b",
        ]),
        SEPARATELY,
    ));
    all.extend(rows(
        "an explicit dot link target inside the step is allowed",
        r,
        Src,
        texts(&["ln -s . src/here"]),
        Want::Allow,
    ));
    all.extend(rows(
        "explicit dot link targets are checked",
        r,
        Broad,
        texts(&[
            "ln -s .. up",
            "ln -s .. up && echo hi > up/outside/secret",
            "ln -s . here && echo hi > here/../outside/secret",
        ]),
        DENY,
    ));
    all.extend(rows(
        "moving or copying a new link's parent is denied",
        r,
        Narrow,
        texts(&[
            "mkdir -p src/a && ln -s ../../tests/unit src/a/t && mv src/a src/b && echo x > src/b/t/fee_test.rs",
            "mkdir -p src/a && ln -s ../../tests/unit src/a/t && cp -rl src/a src/b && echo x > src/b/t/fee_test.rs",
            "mkdir -p src/a && ln -s ../../tests/unit src/a/t && cp --link -r src/a src/b && echo x > src/b/t/fee_test.rs",
            "ln -s a src/d/l && install src/d src/e",
            "ln -s a src/d/l && git mv src/d src/e",
        ]),
        SEPARATELY,
    ));
    all.extend(rows(
        "moving or copying an ancestor can change a relative link target",
        r,
        Src,
        texts(&[
            "mkdir -p src/a/b/c && ln -s ../../../x src/a/b/c/up && mv src/a/b/c src/m && echo hi > src/m/up",
            "mkdir -p src/a/b/c && ln -s ../../../x src/a/b/c/up && cp -r src/a/b/c src/m && echo hi > src/m/up",
        ]),
        SEPARATELY,
    ));
    all.extend(rows(
        "mkdir of a new link's parent stays allowed",
        r,
        Narrow,
        texts(&[
            "mkdir -p src/a && ln -s lib.rs src/a/alias.rs",
            "ln -s a src/d/l && cp src/other src/elsewhere",
            "ln -s a src/d/Ä && echo x > src/other/a",
            "ln -s a src/link && echo x > src/linked/a",
        ]),
        Want::Allow,
    ));
    all.extend(rows(
        "new link matching ignores case and Unicode aliases",
        r,
        Narrow,
        [
            "ln -s ../tests/unit src/T && echo x > src/t/fee_test.rs".to_string(),
            alias("Ä", "ä"),
            alias("é", "e\u{301}"),
            alias("K", "k"),
            alias("ẞ", "ß"),
            // Non-ASCII segments are conservative.
            alias("Ä", "different"),
            alias("different", "Ä"),
        ],
        SEPARATELY,
    ));
    all.push(Row {
        name: "new link matching ignores case in the workdir",
        transfer: r,
        step: Narrow,
        tool: "shell",
        command: "ln -s ../tests/unit T && echo x > t/fee_test.rs".into(),
        workdir: Some("src"),
        want: SEPARATELY,
    });
    all.extend(rows(
        "abbreviated copy link options do not become plain copies",
        r,
        Narrow,
        ["--sym", "--symbolic", "--symbolic-l", "--lin"].map(|flag| {
            format!("cp -r {flag} {{root}}/tests/unit src/t && echo x > src/t/fee_test.rs")
        }),
        SEPARATELY,
    ));
    // Reading an abbreviation or refusing it are both safe. Never call it an
    // unknown broad-step command and allow it without checking paths.
    all.extend(rows(
        "unreadable long link options fail closed without a write",
        r,
        Broad,
        [
            "cp --sym src/a src/b",
            "cp --lin src/a src/b",
            "ln --tar=src src/a",
            "ln --no-t src/a src/b",
            "ln --rel -s src/a src/b",
            "ln --fo src/a src/b",
            "ln --no-d src/a src/b",
        ]
        .map(|command| command.replace("src/a", "../outside/secret")),
        DENY,
    ));
    all.extend(rows(
        "transfer sources match Unicode parent aliases",
        r,
        Broad,
        texts(&["mkdir -p src/Ä/b/c && ln -s ../../../../outside src/Ä/b/c/up && mv src/ä src/m"]),
        SEPARATELY,
    ));
    all.extend(rows(
        "a symbolic file copy does not carry its own destination",
        t,
        Src,
        ["-s", "--symbolic-link"].map(|flag| format!("cp {flag} {{root}}/src/a.rs src/s.rs")),
        Want::Allow,
    ));
    all.extend(rows(
        "a recursive symbolic copy does not carry its own links",
        t,
        Narrow,
        texts(&[
            "cp -rs {root}/src/a src/s",
            "cp -s -t src/copies {root}/src/a.rs {root}/src/lib.rs",
        ]),
        Want::Allow,
    ));
    all.extend(rows(
        "a link in a later move or copy destination stays allowed",
        t,
        Narrow,
        texts(&[
            "mv src/a src/b && ln -s lib.rs src/b/alias.rs",
            "cp -r src/a src/b && ln -s ../lib.rs src/b/alias.rs",
        ]),
        Want::Allow,
    ));
    all.extend(rows(
        "an install directory has no transfer source",
        t,
        Narrow,
        texts(&[
            "install -d src/n && ln -s ../lib.rs src/n/alias.rs",
            "install --directory src/n && ln -s ../lib.rs src/n/alias.rs",
            "install -vd -m 755 src/n && ln -s ../lib.rs src/n/alias.rs",
        ]),
        Want::Allow,
    ));
    all.extend(rows(
        "a copy destination folder is not a transfer source",
        t,
        Src,
        texts(&[
            "cp src/a.rs src/ && ln -s lib.rs src/alias.rs",
            "cp -t src/copies src/a.rs && ln -s lib.rs src/copies/alias.rs",
            "cp -rt src/copies src/a && ln -s lib.rs src/copies/alias.rs",
            "mv --target-directory=src/copies src/a && ln -s lib.rs src/copies/alias.rs",
        ]),
        Want::Allow,
    ));
    all.push(Row {
        name: "a copy destination folder in the workdir is not a transfer source",
        transfer: t,
        step: Src,
        tool: "bash",
        command: "cp x . && ln -s lib.rs alias.rs".into(),
        workdir: Some("src"),
        want: Want::Allow,
    });
    all.extend(rows(
        "sources stay order insensitive and the refusal names a working order",
        t,
        Narrow,
        texts(&[
            "mv src/a src/b && ln -s lib.rs src/a/alias.rs",
            "ln -s lib.rs src/a/alias.rs && cp -r src/a src/b",
        ]),
        next(&["Make the link after the move or copy, in a separate command."]),
    ));
    all.extend(rows(
        "abbreviated copy target options keep every possible source",
        r,
        Narrow,
        ["-r --targ=tests", "-r --target tests", "-r --t tests"].map(|o| escape("cp", o)),
        LINK_LATER,
    ));
    all.extend(rows(
        "abbreviated move target options keep every possible source",
        r,
        Open,
        ["--t tests", "--targ=tests", "--target tests"].map(|o| escape("mv", o)),
        LINK_LATER,
    ));
    for program in ["cp", "mv"] {
        all.extend(rows(
            "a copy or move suffix is not a target directory flag",
            r,
            Open,
            ["-Sxt", "-S xt", "--suffix xt", "--suffix=xt"].map(|s| suffixed(program, s)),
            LINK_LATER,
        ));
    }
    all.extend(rows(
        "an install suffix is not a directory creation flag",
        t,
        Narrow,
        ["-Sd", "-S d", "--suffix d", "--suffix=d"]
            .map(|s| format!("ln -s lib.rs src/a/l && install {s} src/a src/m")),
        LINK_LATER,
    ));
    all.extend(rows(
        "unknown transfer options never drop the last operand",
        r,
        Narrow,
        [
            "cp --targ=tests src/p/q",
            "mv --target tests src/p/q",
            "cp -y src/other src/p/q",
            "mv -y src/other src/p/q",
            "install -y src/other src/p/q",
            "git mv --mystery src/other src/p/q",
            "git mv -y src/other src/p/q",
        ]
        .map(|transfer| {
            format!("mkdir -p src/p/q/b && ln -s ../../../tests/unit src/p/q/b/t && {transfer}")
        }),
        LINK_LATER,
    ));
    all.extend(rows(
        "uncertainty overrides directory and value option guesses",
        t,
        Narrow,
        [
            "install -yd src/a src/m",
            "install --dir src/a",
            "install --mystery -d src/a",
            "install --t -m src/a src/m",
            "cp -yt src/a src/m",
            "mv -yt src/a src/m",
        ]
        .map(|transfer| format!("ln -s lib.rs src/a/l && {transfer}")),
        LINK_LATER,
    ));
    all.extend(rows(
        "suffix arguments are not link flags or sources",
        t,
        Narrow,
        [
            "cp -Sls src/a.rs src/m.rs && ln -s lib.rs src/alias.rs",
            "cp -S -s src/a.rs src/m.rs && ln -s lib.rs src/alias.rs",
            "cp --suffix -s src/a.rs src/m.rs && ln -s lib.rs src/alias.rs",
            "mv -Sxt src/a.rs src/m.rs && ln -s lib.rs src/alias.rs",
            "install -Sdt src/a.rs src/m.rs && ln -s lib.rs src/alias.rs",
            "cp --suffix src/a src/a.rs src/m.rs && ln -s lib.rs src/a/alias.rs",
            "mv -Ssrc/a src/a.rs src/m.rs && ln -s lib.rs src/a/alias.rs",
            "install -m755 -osrc/a -gstaff -Sdt src/a.rs src/m.rs && ln -s lib.rs src/a/alias.rs",
            "install --mode 755 --owner src/a --group staff --suffix src/a src/a.rs src/m.rs && ln -s lib.rs src/a/alias.rs",
        ]
        .map(str::to_string),
        Want::Allow,
    ));
    for program in ["cp", "mv", "install"] {
        all.extend(rows(
            "separate suffix values are not write targets",
            t,
            Src,
            ["-S xt", "--suffix xt", "--suffix=xt"].map(|suffix| {
                format!("{program} {suffix} src/a.rs src/m.rs && ln -s lib.rs src/alias.rs")
            }),
            Want::Allow,
        ));
    }

    let (repo, transfer) = (repo(), transfer_repo());
    let mut failures = Vec::new();
    for row in all {
        let ctx = context(if row.transfer { &transfer } else { &repo }, row.step);
        let command = row.command.replace("{root}", &ctx.root);
        let args = match row.workdir {
            Some(workdir) => json!({"command": command, "workdir": workdir}),
            None => json!({"command": command}),
        };
        let got = decide(&ctx, row.tool, &args);
        expect(
            &mut failures,
            format!("{}: {command}", row.name),
            got,
            row.want,
        );
    }
    report(failures);
}

#[test]
fn disk_alias_of_a_moved_links_parent_is_denied() {
    let scratch = repo();
    fs::create_dir_all(scratch.path.join("repo/src/a")).unwrap();
    symlink("a", scratch.path.join("repo/src/alias")).unwrap();
    let ctx = context(&scratch, Step::Narrow);
    let got = decide(
        &ctx,
        "bash",
        &json!({"command":"ln -s lib.rs src/a/l && mv src/alias src/b"}),
    );
    let mut failures = Vec::new();
    expect(&mut failures, "moved alias", got, SEPARATELY);
    report(failures);
}

#[test]
fn malformed_and_unicode_commands_never_panic_in_public_apis() {
    use adlc_paths::shell::targets;
    let scratch = repo();
    let ctx = context(&scratch, Step::Narrow);
    let mut commands: Vec<String> = [
        "mv -é a b",
        "cp -é a b",
        "install -é a b",
        "git mv -é a b",
        "mv -aé a b",
        "mv -é",
        "mv -é -t",
        "cp -Ré src/a src/b",
        "ln -sét a b",
        "ln -é a b",
        "sed -é -i 's/a/b/' src/a",
        "sed -é 'w src/a' src/a",
        "install -méo src/a src/b",
        "cp -Séo src/a src/b",
        "mv -S",
        "cp --suffix",
        "install -t",
        "git mv -",
        "ln -s -t",
        "ln -s ''",
        "ln -s --target-directory= a",
        "cp -s --target-directory= a",
        "mv '\0' src/a",
        "mv \"unterminated",
        "cp –é src/a src/b",
        "'' a b",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    for program in ["cp", "mv", "install", "git mv", "ln", "sed", "perl"] {
        for prefix in ["", "a", "rt", "S", "m", "t", "é"] {
            for unicode in ["é", "Ä", "K", "ẞ", "e\u{301}", "😀"] {
                commands.push(format!("{program} -{prefix}{unicode} src/a src/b"));
            }
        }
    }
    for command in commands {
        let result = std::panic::catch_unwind(|| {
            let _ = read(&command, None);
            let _ = targets(&command, None);
            let _ = decide(&ctx, "bash", &json!({"command":command}));
        });
        assert!(result.is_ok(), "public APIs panicked for {command:?}");
    }
}
