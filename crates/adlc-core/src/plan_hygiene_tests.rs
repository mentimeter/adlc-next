use super::plan_hygiene::check;
use std::fs;
use std::path::{Path, PathBuf};

fn fixture(label: &str) -> (crate::testutil::Scratch, PathBuf) {
    let top = crate::testutil::temp_dir(label);
    let run = top.join(".adlc/changes/T-test");
    fs::create_dir_all(&run).unwrap();
    (top, run)
}

fn put(root: &Path, name: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "synthetic").unwrap();
}

#[test]
fn allows_only_real_run_artifact_names_and_regular_files() {
    let (top, dir) = fixture("plan-hygiene-allowed");
    for name in [
        "ticket.json",
        "spec.md",
        "practices.json",
        "questions.json",
        "mutation.json",
        "review-verdicts.json",
        "second-opinion-verdicts.json",
        "premortem.json",
        "premortem-cover.json",
        "test-removals.json",
        "review-r1-accessibility.json",
        "review-r255-second-opinion.json",
        "review-r2-contract.json",
        "review-r3-correctness.json",
        "review-r4-security.json",
        "review-r5-spec-diff.json",
        "review-r6-tests.json",
    ] {
        put(&dir, name);
    }
    check(&top, "T-test", None).unwrap();

    // The run record is the core's own only when it holds the bytes that the core wrote.
    put(&dir, "run-record.json");
    let written = |bytes: &[u8]| crate::run_record::Written {
        commit: "0".repeat(40),
        sha256: adlc_evidence::sha256(bytes),
    };
    let rows: &[(&str, Option<crate::run_record::Written>, bool)] = &[
        ("no record written", None, false),
        ("other bytes", Some(written(b"other")), false),
        ("the core's own bytes", Some(written(b"synthetic")), true),
    ];
    for (name, written, allowed) in rows {
        let result = check(&top, "T-test", written.as_ref());
        assert_eq!(result.is_ok(), *allowed, "{name}: {result:?}");
        if let Err(refusal) = result {
            assert_eq!(refusal.code, "plan-extra-files", "{name}");
            assert!(refusal.message.contains("run-record.json"), "{name}");
        }
    }
}

#[test]
fn rejects_state_names_lookalikes_and_nested_files_in_sorted_order() {
    let (top, dir) = fixture("plan-hygiene-extra");
    let names = [
        "z/inner/spec.md",
        "ticket-seal.json",
        "ticket.json.tmp",
        "base-proof.json",
        "review-r01-tests.json",
        "review-r0-tests.json",
        "review-r256-tests.json",
        "review-r1-made-up.json",
        "review.json",
        "request.txt",
        "issue.md",
        "mutation.json.bak",
        "a/inner.txt",
        ".ignored",
    ];
    for name in names {
        put(&dir, name);
    }
    let refusal = check(&top, "T-test", None).unwrap_err();
    assert_eq!(refusal.code, "plan-extra-files");
    let expected = [
        ".ignored",
        "a/inner.txt",
        "base-proof.json",
        "issue.md",
        "mutation.json.bak",
        "request.txt",
        "review-r0-tests.json",
        "review-r01-tests.json",
        "review-r1-made-up.json",
        "review-r256-tests.json",
        "review.json",
        "ticket-seal.json",
        "ticket.json.tmp",
        "z/inner/spec.md",
    ];
    let actual = expected
        .iter()
        .map(|name| format!("{:?}", format!(".adlc/changes/T-test/{name}")))
        .collect::<Vec<_>>()
        .join(", ");
    assert!(
        refusal.message.ends_with(&format!("{actual}.")),
        "{refusal:?}"
    );
    for name in names {
        assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), "synthetic");
    }
    assert!(
        refusal
            .next
            .contains("Keep ticket.json, spec.md and questions.json")
    );
    assert!(refusal.next.contains("existing unit test case"));
    assert!(refusal.next.contains("repository script"));
    assert!(refusal.next.contains("tracked file"));
}

#[test]
fn absent_folder_is_left_to_the_plan_check_and_allowed_names_cannot_be_directories() {
    let top = crate::testutil::temp_dir("plan-hygiene-absent");
    check(&top, "T-test", None).unwrap();
    let dir = top.join(".adlc/changes/T-test");
    fs::create_dir_all(dir.join("mutation.json")).unwrap();
    let refusal = check(&top, "T-test", None).unwrap_err();
    assert!(refusal.message.contains("mutation.json"));
}

#[cfg(unix)]
#[test]
fn reports_symlinks_without_following_them_even_at_allowed_names_and_ancestors() {
    use std::os::unix::fs::symlink;
    let (top, dir) = fixture("plan-hygiene-links");
    let outside = top.join("outside");
    fs::create_dir_all(&outside).unwrap();
    put(&outside, "secret-name.txt");
    symlink(&outside, dir.join("nested-link")).unwrap();
    symlink(outside.join("secret-name.txt"), dir.join("spec.md")).unwrap();
    symlink("missing", dir.join("broken")).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(dir.join("mutation.json"))
            .status()
            .unwrap()
            .success()
    );
    let refusal = check(&top, "T-test", None).unwrap_err();
    assert!(refusal.message.contains("nested-link"));
    assert!(refusal.message.contains("spec.md"));
    assert!(refusal.message.contains("broken"));
    assert!(refusal.message.contains("mutation.json"));
    assert!(!refusal.message.contains("secret-name.txt"));
    assert_eq!(
        fs::read_to_string(outside.join("secret-name.txt")).unwrap(),
        "synthetic"
    );

    let other = crate::testutil::temp_dir("plan-hygiene-parent-link");
    symlink(top.join(".adlc"), other.join(".adlc")).unwrap();
    let refusal = check(&other, "T-test", None).unwrap_err();
    assert!(refusal.message.contains(".adlc"));
    assert!(!refusal.message.contains("nested-link"));
}

#[cfg(target_os = "linux")]
#[test]
fn non_utf8_names_are_reported_without_losing_their_bytes() {
    use std::os::unix::ffi::OsStringExt;
    let (top, dir) = fixture("plan-hygiene-bytes");
    let name = std::ffi::OsString::from_vec(vec![b'x', 0xff]);
    fs::write(dir.join(name), "synthetic").unwrap();
    let refusal = check(&top, "T-test", None).unwrap_err();
    assert!(refusal.message.contains("\\xFF"), "{refusal:?}");
}
