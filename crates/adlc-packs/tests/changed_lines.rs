mod support;
use adlc_packs::changes;
use std::process::Command;
fn git(top: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(top)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

fn attributed_fixture(
    label: &str,
    attributes: &str,
) -> (adlc_conformance::fixture::Scratch, String) {
    let top = support::scratch(label);
    std::fs::create_dir_all(top.join("src")).unwrap();
    let original = (1..=12)
        .map(|line| format!("// line {line}\n"))
        .collect::<String>();
    std::fs::write(top.join("src/value.rs"), &original).unwrap();
    std::fs::write(top.join(".gitattributes"), attributes).unwrap();
    support::commit(&top);
    let base = git(&top, &["rev-parse", "HEAD"]);
    let edited = original
        .replace("// line 2\n", "// edited 2\n")
        .replace("// line 9\n", "// edited 9\n");
    std::fs::write(top.join("src/value.rs"), edited).unwrap();
    (top, base)
}

fn assert_only_edited_lines(top: &std::path::Path, base: &str) {
    assert_eq!(
        changes::changed_lines(top, base, "src/value.rs")
            .unwrap()
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [2, 9]
    );
}

#[test]
fn binary_attributes_do_not_hide_changed_source_lines() {
    let (top, base) = attributed_fixture("changed-binary-attribute", "*.rs -diff\n");
    assert_only_edited_lines(&top, &base);
}

#[test]
fn textconv_cannot_hide_changed_source_lines() {
    let (top, base) = attributed_fixture("changed-textconv", "*.rs diff=constant\n");
    git(&top, &["config", "diff.constant.textconv", "git --version"]);
    assert!(
        git(&top, &["diff", "--textconv", &base, "--", "src/value.rs"]).is_empty(),
        "the configured driver must hide the edit in an ordinary diff"
    );
    assert_only_edited_lines(&top, &base);
}

#[test]
fn user_inter_hunk_context_cannot_include_unchanged_lines() {
    let (top, base) = attributed_fixture("changed-inter-hunk", "");
    git(&top, &["config", "diff.interHunkContext", "10"]);
    let ordinary = git(
        &top,
        &[
            "-c",
            "diff.interHunkContext=10",
            "diff",
            "--unified=0",
            &base,
            "--",
            "src/value.rs",
        ],
    );
    assert!(
        ordinary.contains("@@ -2,8 +2,8 @@"),
        "exercise merged hunks: {ordinary}"
    );
    assert_only_edited_lines(&top, &base);
}
#[test]
fn added_edited_deleted_untracked_and_zero_count_hunks() {
    let top = support::scratch("changed-lines");
    std::fs::create_dir_all(top.join("src")).unwrap();
    for file in ["src/a.txt", "src/deleted.txt"] {
        std::fs::write(top.join(file), "one\ntwo\nthree\n").unwrap();
    }
    git(&top, &["add", "."]);
    git(
        &top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture",
        ],
    );
    let base = git(&top, &["rev-parse", "HEAD"]);
    std::fs::write(top.join("src/a.txt"), "one\nchanged\nthree\nfour\n").unwrap();
    assert_eq!(
        changes::changed_lines(&top, &base, "src/a.txt")
            .unwrap()
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [2, 4]
    );
    std::fs::write(top.join("src/a.txt"), "one\nthree\n").unwrap();
    assert!(
        changes::changed_lines(&top, &base, "src/a.txt")
            .unwrap()
            .unwrap()
            .is_empty()
    );
    std::fs::write(top.join("src/new.txt"), "new\n").unwrap();
    assert!(
        changes::changed_lines(&top, &base, "src/new.txt")
            .unwrap()
            .is_none()
    );
    git(&top, &["add", "src/new.txt"]);
    assert_eq!(
        changes::changed_lines(&top, &base, "src/new.txt")
            .unwrap()
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [1]
    );
    std::fs::remove_file(top.join("src/deleted.txt")).unwrap();
    assert!(
        changes::changed_lines(&top, &base, "src/deleted.txt")
            .unwrap()
            .unwrap()
            .is_empty()
    );
}

/// Only the hunk headers are read, so a changed line may hold any bytes.
#[test]
fn a_changed_line_that_is_not_utf8_still_reports_its_number() {
    let top = support::scratch("changed-not-utf8");
    std::fs::create_dir_all(top.join("assets")).unwrap();
    std::fs::write(top.join("assets/logo.bin"), b"one\n\xff\xfe old\nthree\n").unwrap();
    std::fs::write(top.join("notes.txt"), b"caf\xe9\nplain\n").unwrap();
    support::commit(&top);
    let base = git(&top, &["rev-parse", "HEAD"]);
    std::fs::write(
        top.join("assets/logo.bin"),
        b"one\n\xff\xfe new\x00\nthree\n",
    )
    .unwrap();
    std::fs::write(top.join("notes.txt"), b"caf\xe9s\nplain\n").unwrap();
    std::fs::write(top.join("assets/added.bin"), b"\x89\xff\n\x00\xfe\n").unwrap();
    git(&top, &["add", "assets/added.bin"]);
    for (path, lines) in [
        ("assets/logo.bin", vec![2usize]),
        ("notes.txt", vec![1]),
        ("assets/added.bin", vec![1, 2]),
    ] {
        assert_eq!(
            changes::changed_lines(&top, &base, path)
                .unwrap()
                .unwrap()
                .into_iter()
                .collect::<Vec<_>>(),
            lines,
            "{path}"
        );
    }
}
