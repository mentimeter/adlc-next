//! Listed programs accept more spellings of an option than its full name. The guard
//! reads each spelling that the program reads (contract section 8).

use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;

fn context(step: &str) -> StepContext {
    let narrow = matches!(step, "plan" | "review");
    StepContext {
        harness: "claude-code".into(),
        root: "/work/repo".into(),
        step: step.into(),
        may_write: if narrow {
            vec![".adlc/changes/T-x/**".into()]
        } else {
            vec!["src/**".into()]
        },
        frozen: if narrow {
            vec![]
        } else {
            vec!["tests/**".into()]
        },
        harness_owned: vec![],
        scratchpad: None,
    }
}

fn run(step: &str, command: &str) -> Decision {
    let ctx = context(step);
    decide(
        &ctx,
        "Bash",
        &json!({"command": command, "workdir": ctx.root}),
    )
}

fn denied_in_each_step(commands: &[&str]) {
    let mut allowed = Vec::new();
    for step in ["plan", "review", "build"] {
        for command in commands {
            if !matches!(run(step, command), Decision::Deny { .. }) {
                allowed.push(format!("{step}: {command}"));
            }
        }
    }
    assert!(allowed.is_empty(), "allowed:\n{}", allowed.join("\n"));
}

#[test]
fn sed_long_options_are_read_by_their_unique_prefix() {
    denied_in_each_step(&[
        "sed --in-pl s/x/y/ tests/a.rs",
        "sed --i s/x/y/ tests/a.rs",
        "sed --exp='w tests/a.rs' Cargo.toml",
        "sed --fil=.adlc/changes/T-x/s.sed Cargo.toml",
    ]);
}

#[test]
fn a_sed_script_that_writes_or_runs_is_refused_in_each_spelling() {
    denied_in_each_step(&[
        "sed -i 'w tests/a.rs' src/main.rs",
        "sed -i '1e touch tests/a.rs' src/main.rs",
        "sed -n 'wtests/a.rs' Cargo.toml",
        "sed -n '1!w tests/a.rs' Cargo.toml",
        "sed 's/a/b/gw tests/a.rs' Cargo.toml",
        "sed 's|a|b|w tests/a.rs' Cargo.toml",
        "sed 's,.*,touch tests/a.rs,e' Cargo.toml",
        "sed '1etouch tests/a.rs' Cargo.toml",
        // sed versions differ on a delimiter inside a bracket expression.
        "sed 's/[/]/p;/w tests/a.rs/p' Cargo.toml",
        "sed 's/[]/]/p;/w tests/a.rs/p' Cargo.toml",
        "sed 's/[[:alpha:]/]/p;/w tests/a.rs/p' Cargo.toml",
        "sed '/[/]/p;/w tests/a.rs/p' Cargo.toml",
        "sed -n 'r tests/a.rs' Cargo.toml",
    ]);
}

#[test]
fn plain_sed_forms_keep_their_decisions() {
    for command in [
        "sed -n 3,9p Cargo.toml",
        "sed 's/the/x/' Cargo.toml",
        "sed -e 's/a/b/g' -e '/e/d' Cargo.toml",
        "sed -E 's|a+|b|2' Cargo.toml",
        "sed ':a;N;$!ba;s/\\n/ /g' Cargo.toml",
        "sed -n '/^\\[package\\]/,/^$/p' Cargo.toml",
        "sed 's/[[:space:]]*$//; /^[^#]/!d' Cargo.toml",
        "sed --quiet --expr='1,5p' Cargo.toml",
    ] {
        for step in ["plan", "review", "build"] {
            assert_eq!(run(step, command), Decision::Allow, "{step}: {command}");
        }
    }
    assert_eq!(run("build", "sed -i 's/a/b/' src/main.rs"), Decision::Allow);
}

#[test]
fn perl_in_place_passes_only_with_a_plain_substitution() {
    denied_in_each_step(&[
        "perl -i -e 'system(\"touch tests/a.rs\")'",
        "perl -i -pe 'BEGIN{open F,\">tests/a.rs\"}' src/main.rs",
        "perl -pi -e 's/a/`touch tests/a.rs`/e' src/main.rs",
        "perl -pi -e 's/a/@{[system(q(touch x))]}/' src/main.rs",
        "perl -pi -e 's/a/$h{system(q(touch x))}/' src/main.rs",
        "perl -pi -e 's/(?{system(q(touch x))})a/b/' src/main.rs",
        "perl -Mlib=. -pi -e 's/a/b/' src/main.rs",
        "perl -pi -e 's/a/b/; system(q(touch x))' src/main.rs",
        // A subscript after a group runs code, and an even run of backslashes does not escape.
        "perl -pi -e 's/(a)/$1[system(q(touch x))]/' src/main.rs",
        "perl -pi -e 's/(a)/$&[system(q(touch x))]/' src/main.rs",
        "perl -pi -e 's/(a)/$1{system(q(touch x))}/' src/main.rs",
        "perl -pi -e 's/(a)/$1->[system(q(touch x))]/' src/main.rs",
        "perl -pi -e 's/a/\\\\$x{system(q(touch x))}/' src/main.rs",
        // A backup suffix with a folder or a `*` names another place.
        "perl -i'../tests/*' -pe 's/a/b/' src/main.rs",
        "sed -i'../tests/*' 's/a/b/' src/main.rs",
        "sed --in-place='../tests/*' 's/a/b/' src/main.rs",
    ]);
    for command in [
        "perl -pi -e 's/a/b/' src/a.rs",
        "perl -pi -e 's/(a+)b$/$1c/g;' src/a.rs",
        "perl -i.bak -pe 's|old/path|new/path|' src/a.rs",
    ] {
        assert_eq!(run("build", command), Decision::Allow, "{command}");
    }
}

#[test]
fn install_options_are_read_by_their_unique_prefix() {
    denied_in_each_step(&[
        "install --target-d=/outside/repo .adlc/changes/T-x/a",
        "install --target-d=tests src/main.rs",
        "install -s --strip-program=sh src/a src/b",
        "install --strip --strip-p=sh src/a src/b",
    ]);
}

#[test]
fn git_grep_cannot_open_files_in_a_program() {
    denied_in_each_step(&[
        "git grep -O'touch tests/a.rs' main",
        "git grep --open-files-in-pager='touch tests/a.rs' main",
        "git grep --open-files-in-pager main",
        "git grep --open-f=less main",
        "git grep -nO'touch tests/a.rs' main",
        "git grep -lOsh main",
    ]);
    assert_eq!(run("plan", "git grep -n main"), Decision::Allow);
}

#[test]
fn sort_options_are_read_by_their_unique_prefix() {
    denied_in_each_step(&[
        "sort --o=tests/a.rs Cargo.toml",
        "sort --out=tests/a.rs Cargo.toml",
        "sort --co=prog Cargo.toml",
        "sort --compress-prog=prog Cargo.toml",
        "sort -T tests Cargo.toml",
    ]);
    assert_eq!(run("plan", "sort -u --reverse Cargo.toml"), Decision::Allow);
}
