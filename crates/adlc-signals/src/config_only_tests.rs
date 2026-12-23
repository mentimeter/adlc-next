use crate::{Diff, FileChange, Status, config_only_diff};

const RUN: &str = "RUN-123";

fn change(path: &str, status: Status) -> FileChange {
    let old = (status != Status::Added).then(|| "before".into());
    let new = (status != Status::Deleted).then(|| "after".into());
    FileChange {
        path: path.into(),
        status,
        old,
        new,
        binary: false,
        mode_changed: false,
        symlink_changed: false,
        old_link: false,
        new_link: false,
        generated: false,
        same_bytes: false,
    }
}

fn modified(path: &str) -> FileChange {
    change(path, Status::Modified)
}

fn diff(files: Vec<FileChange>) -> Diff {
    Diff {
        files,
        base_links: vec![],
        base_rule_imports: vec![],
        base_paths: None,
        generated_rename_sources: Default::default(),
    }
}

#[test]
fn allows_each_supported_root_config_and_a_combination() {
    let names = [
        ".gitignore",
        ".prettierignore",
        "biome.json",
        "biome.jsonc",
        ".adlc/config.json",
    ];
    for name in names {
        assert!(config_only_diff(&diff(vec![modified(name)]), RUN), "{name}");
    }
    assert!(config_only_diff(
        &diff(names.into_iter().map(modified).collect()),
        RUN
    ));
}

#[test]
fn requires_config_changes_even_with_run_data() {
    assert!(!config_only_diff(&Diff::default(), RUN));
    assert!(!config_only_diff(
        &diff(vec![modified(".adlc/changes/RUN-123/ticket.json")]),
        RUN
    ));
}

#[test]
fn ignores_only_listed_data_for_the_current_run() {
    let listed = [
        "ticket.json",
        "spec.md",
        "questions.json",
        "run-record.json",
        "mutation.json",
        "review-verdicts.json",
        "second-opinion-verdicts.json",
        "premortem.json",
        "premortem-cover.json",
        "review-r1-correctness.json",
        "review-r255-tests.json",
    ];
    let mut files = vec![modified("biome.json")];
    files.extend(
        listed
            .iter()
            .map(|name| modified(&format!(".adlc/changes/{RUN}/{name}"))),
    );
    assert!(config_only_diff(&diff(files), RUN));

    for path in [
        ".adlc/changes/OTHER/ticket.json",
        ".adlc/changes/RUN-123/other.json",
        ".adlc/changes/RUN-123/output/spec.md",
        ".adlc/changes/RUN-123/review-r0-tests.json",
        ".adlc/changes/RUN-123/review-r01-tests.json",
        ".adlc/changes/RUN-123/review-r256-tests.json",
        ".adlc/changes/RUN-123/review-r1-other.json",
        ".adlc/changes/RUN-123/Spec.md",
    ] {
        assert!(
            !config_only_diff(&diff(vec![modified("biome.json"), modified(path)]), RUN),
            "{path}"
        );
    }
}

#[test]
fn rejects_binary_mode_and_symlink_changes_even_in_run_data() {
    for path in [".gitignore", ".adlc/changes/RUN-123/spec.md"] {
        for flag in 0..3 {
            let mut file = modified(path);
            match flag {
                0 => file.binary = true,
                1 => file.mode_changed = true,
                _ => file.symlink_changed = true,
            }
            assert!(
                !config_only_diff(&diff(vec![modified("biome.json"), file]), RUN),
                "{path}, flag {flag}"
            );
        }
    }
    assert!(!config_only_diff(
        &diff(vec![change(".gitignore", Status::ModeOnly)]),
        RUN
    ));
}

#[test]
fn allows_additions_and_deletions_but_rejects_mixed_changes() {
    assert!(config_only_diff(
        &diff(vec![
            change(".prettierignore", Status::Added),
            change("biome.jsonc", Status::Deleted),
            change(".adlc/changes/RUN-123/spec.md", Status::Deleted),
        ]),
        RUN
    ));
    for status in [Status::Added, Status::Modified, Status::Deleted] {
        assert!(!config_only_diff(
            &diff(vec![modified("biome.json"), change("src/lib.rs", status)]),
            RUN
        ));
    }
    // Diff readers represent renames as a deletion and an addition.
    assert!(config_only_diff(
        &diff(vec![
            change("biome.json", Status::Deleted),
            change("biome.jsonc", Status::Added),
        ]),
        RUN
    ));
    assert!(!config_only_diff(
        &diff(vec![
            change("src/lib.rs", Status::Deleted),
            change("biome.json", Status::Added),
        ]),
        RUN
    ));
    // A synthetic rename has two paths; do not silently accept its source.
    assert!(!config_only_diff(
        &diff(vec![change(
            "biome.json",
            Status::Renamed {
                from: "src/lib.rs".into(),
            },
        )]),
        RUN
    ));
}

#[test]
fn rejects_lookalikes_and_traversal() {
    for path in [
        "x.gitignore",
        ".gitignore.bak",
        ".prettierignore.json",
        "Biome.json",
        "biome.jsonc.bak",
        ".adlc/config.json.bak",
        ".adlc/nested/config.json",
        "nested/.gitignore",
        "nested/biome.json",
        "./biome.json",
        "../biome.json",
        ".adlc/changes/RUN-123/../RUN-123/spec.md",
        ".adlc/changes/RUN-123//spec.md",
        ".adlc\\changes\\RUN-123\\spec.md",
        "/biome.json",
    ] {
        assert!(
            !config_only_diff(&diff(vec![modified("biome.json"), modified(path)]), RUN),
            "{path}"
        );
    }
    for run in ["", ".", "..", "RUN/../RUN-123", "RUN_123", "RUN\\123"] {
        assert!(!config_only_diff(&diff(vec![modified("biome.json")]), run));
    }
}
