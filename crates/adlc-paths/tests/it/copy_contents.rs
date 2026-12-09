use adlc_conformance::fixture::{Scratch, materialise_paths};
use adlc_paths::conformance::tool_before_reply;
use serde_json::{Value, json};

/// Returns the fixture and the folder that holds it. The fixture comes first so
/// that it drops first.
fn materialise_repo(input: &mut Value) -> (Scratch, Scratch) {
    let base = adlc_conformance::target_scratch!("copy-contents");
    let fixture = materialise_paths(&base, input).unwrap().unwrap();
    // Verbatim Windows paths need native joins, not a string suffix of /repo.
    let root = fixture.path.canonicalize().unwrap().join("repo");
    input["context"]["root"] = json!(root.to_str().unwrap());
    (fixture, base)
}

// Verbatim Windows operands with mixed separators retain main's fail-closed disk checks.
#[cfg(unix)]
#[test]
fn outside_cd_folders_do_not_affect_absolute_copy_operands() {
    let mut input = json!({
        "id": "absolute-operands-from-outside",
        "fixture": {"dirs": ["repo/src/x"], "files": ["repo/src/b.rs"]},
        "context": {"harness": "opencode", "step": "build", "root": "", "mayWrite": ["src/**"], "frozen": [], "harnessOwned": []},
        "request": {"tool": "bash", "args": {"command": ""}}
    });
    let (fixture, _base) = materialise_repo(&mut input);
    let root = input["context"]["root"].as_str().unwrap().to_string();
    // Each folder, and whether it is a system temp folder, where a plain write passes.
    let mut outside_folders = vec![
        // scratch: allow, only a path outside the fixture; no folder is made.
        (std::env::temp_dir().canonicalize().unwrap(), true),
        (fixture.path.canonicalize().unwrap(), false),
    ];
    #[cfg(unix)]
    outside_folders.push((std::path::PathBuf::from("/tmp"), true));
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home = std::path::PathBuf::from(home).canonicalize().unwrap();
        // scratch: allow: compares paths only; makes no folder.
        let in_temp = home.starts_with(std::env::temp_dir().canonicalize().unwrap());
        outside_folders.push((home, in_temp));
    }
    for (outside, temp) in outside_folders {
        for transfer in [
            format!("cp -r '{root}/src/x' '{root}/src/y'"),
            format!("cp '{root}/src/b.rs' '{root}/src/x'"),
            format!("cp -P '{root}/src/b.rs' '{root}/src/x/c.rs'"),
            format!("ln '{root}/src/b.rs' '{root}/src/x/c.rs'"),
        ] {
            let command = format!("cd '{}' && {transfer}", outside.display());
            input["request"]["args"]["command"] = json!(command);
            let result = tool_before_reply(&input);
            assert_eq!(result["decision"], "allow", "{command}: {result}");
        }
        input["request"]["args"]["command"] = json!(format!(
            "cd '{}' && cp '{root}/src/b.rs' escaped.rs",
            outside.display()
        ));
        let result = tool_before_reply(&input);
        if temp {
            assert_eq!(result["decision"], "allow", "{result}");
            continue;
        }
        assert_eq!(result["decision"], "deny", "{result}");
        assert!(
            result["reason"]
                .as_str()
                .unwrap()
                .contains("outside the repository"),
            "{result}"
        );
        assert!(
            !result["next"]
                .as_str()
                .unwrap()
                .contains("Spell the cd folder"),
            "{result}"
        );
    }
    input["request"]["args"]["command"] = json!("CDPATH=elsewhere cd relative");
    let result = tool_before_reply(&input);
    assert_eq!(result["decision"], "deny", "{result}");
    assert!(
        result["reason"].as_str().unwrap().contains("CDPATH"),
        "{result}"
    );
    assert!(
        !result["next"]
            .as_str()
            .unwrap()
            .contains("Spell the cd folder"),
        "{result}"
    );
}

#[test]
fn hard_link_folder_sources_get_transfer_checks() {
    for command in ["cp -rl tests/unit src/u", "cp --link -R tests/unit src/u"] {
        let result = reply(
            command,
            &["src/**", "tests/**"],
            &["tests/unit/fee_test.rs"],
            &[],
        );
        assert_eq!(result["decision"], "deny", "{command}: {result}");
        assert!(
            result["reason"]
                .as_str()
                .unwrap()
                .contains("may hold frozen"),
            "{result}"
        );
        assert!(
            result["next"]
                .as_str()
                .unwrap()
                .contains("copy single files"),
            "{result}"
        );
    }
}

#[test]
fn install_files_check_the_entry_inside_a_destination_folder() {
    for (command, expected) in [
        ("install src/a/fee_test.rs tests/unit", "deny"),
        ("install src/a/other.rs tests/unit", "allow"),
        ("install -d tests/unit", "deny"),
    ] {
        let result = reply(
            command,
            &["src/**", "tests/**"],
            &["tests/unit/fee_test.rs"],
            &[],
        );
        assert_eq!(result["decision"], expected, "{command}: {result}");
        if expected == "deny" {
            let reason = result["reason"].as_str().unwrap();
            // `install -d` writes the folder that holds the frozen file.
            assert!(
                reason.contains("tests/unit/fee_test.rs` is frozen")
                    || reason.contains("`tests/unit` holds frozen `tests/unit/fee_test.rs`"),
                "{result}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn file_copy_reads_the_destination_through_the_logical_cd_folder() {
    let mut input = json!({
        "id": "logical-copy-destination",
        "fixture": {
            "dirs": ["repo/src/a", "repo/tests/unit/sub"],
            "files": ["repo/src/a/fee_test.rs", "repo/tests/unit/fee_test.rs", "repo/tests/tests/unit"],
            "symlinks": [{"path": "repo/src/l", "target": "../tests/unit/sub"}]
        },
        "context": {"harness": "opencode", "step": "build", "root": "", "mayWrite": ["src/**", "tests/**"], "frozen": ["tests/unit/fee_test.rs"], "harnessOwned": []},
        "request": {"tool": "bash", "args": {"command": "cd src/l/.. && cp a/fee_test.rs ../tests/unit"}}
    });
    let _fixture = materialise_repo(&mut input);
    let result = tool_before_reply(&input);
    assert_eq!(result["decision"], "deny", "{result}");
    assert!(
        result["reason"]
            .as_str()
            .unwrap()
            .contains("tests/unit/fee_test.rs` is frozen"),
        "{result}"
    );
}

fn reply(command: &str, may_write: &[&str], frozen: &[&str], owned: &[&str]) -> Value {
    let mut input = json!({
        "id": "copy-contents",
        "fixture": {
            "dirs": ["repo/src/a", "repo/src/b", "repo/tests/unit"]
        },
        "context": {
            "harness": "opencode", "step": "build", "root": "",
            "mayWrite": may_write, "frozen": frozen, "harnessOwned": owned
        },
        "request": {"tool": "bash", "args": {"command": command}}
    });
    let _fixture = materialise_repo(&mut input);
    tool_before_reply(&input)
}

#[test]
fn trailing_dot_destination_checks_frozen_descendants_and_patterns() {
    for (command, frozen) in [
        ("cp -r src/a 'tests/unit.'", "tests/unit/fee_test.rs"),
        ("cp -r src/a tests/unit", "tests/unit./fee_test.rs"),
    ] {
        let result = reply(command, &["src/**", "tests/**"], &[frozen], &[]);
        assert_eq!(result["decision"], "deny", "{result}");
        assert!(
            result["reason"]
                .as_str()
                .unwrap()
                .contains("may hold frozen"),
            "{result}"
        );
    }
}

#[test]
fn recursive_transfers_explain_frozen_descendants_even_when_missing_on_disk() {
    for command in [
        "cp -r src/a/. tests/unit/",
        "cp -rT src/a tests/unit/",
        "cp -rl src/a/. tests/unit",
        "cp -rl -t tests/unit src/a/.",
        "mv tests/unit tests/old",
    ] {
        let reply = reply(
            command,
            &["src/**", "tests/**"],
            &["tests/unit/fee_test.rs"],
            &[],
        );
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .contains("may hold frozen"),
            "{command}: {reply}"
        );
        assert_eq!(
            reply["next"],
            "Copy into a new folder named in full, such as `cp -r src/a tests/unit/a`, or copy single files."
        );
    }
}

#[test]
fn allowing_the_folder_or_a_file_pattern_does_not_cover_its_descendants() {
    let reply = reply("cp -r src/a src/x.rs", &["src/a", "src/*.rs"], &[], &[]);
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"].as_str().unwrap().contains("outside it"),
        "{reply}"
    );
}

#[test]
fn harness_owned_subtrees_need_full_coverage_and_never_override_frozen() {
    let allowed = reply("cp -r src/a src/b", &[], &[], &["src/**"]);
    assert_eq!(allowed["decision"], "allow", "{allowed}");
    let denied = reply("cp -r src/a src/b", &[], &["src/b/held.rs"], &["src/**"]);
    assert_eq!(denied["decision"], "deny", "{denied}");
    let denied = reply("cp -r src/a src/x.rs", &[], &[], &["src/a", "src/*.rs"]);
    assert_eq!(denied["decision"], "deny", "{denied}");
}

#[cfg(unix)]
#[test]
fn subtree_checks_follow_existing_destination_links() {
    let mut input = json!({
        "id": "copy-through-alias",
        "fixture": {
            "dirs": ["repo/src/a", "repo/tests/unit"],
            "symlinks": [{"path": "repo/src/alias", "target": "../tests/unit"}]
        },
        "context": {
            "harness": "opencode", "step": "build", "root": "",
            "mayWrite": ["src/**", "tests/**"],
            "frozen": ["tests/unit/held.rs"], "harnessOwned": []
        },
        "request": {"tool": "bash", "args": {"command": "cp -r src/a src/alias"}}
    });
    let _fixture = materialise_repo(&mut input);
    let reply = tool_before_reply(&input);
    assert_eq!(reply["decision"], "deny", "{reply}");
    assert!(
        reply["reason"]
            .as_str()
            .unwrap()
            .contains("may hold frozen"),
        "{reply}"
    );
}

#[test]
fn file_moves_keep_narrow_and_frozen_glob_allowances() {
    let mut input = json!({
        "id": "file-move",
        "fixture": {
            "dirs": ["repo/src/a", "repo/src/b", "repo/tests/unit"],
            "files": ["repo/src/file.rs", "repo/src/a/x", "repo/src/new.rs"]
        },
        "context": {
            "harness": "opencode", "step": "build", "root": "",
            "mayWrite": [], "frozen": [], "harnessOwned": []
        },
        "request": {"tool": "bash", "args": {"command": ""}}
    });
    let _fixture = materialise_repo(&mut input);
    for program in ["mv", "git mv", "cp -r"] {
        input["request"]["args"]["command"] = json!(format!("{program} src/file.rs src/new.rs"));
        for (may_write, frozen) in [
            (vec!["src/*.rs"], vec![]),
            (vec!["src/file.rs", "src/new.rs"], vec![]),
            (vec!["**"], vec!["**/*_test.rs"]),
        ] {
            input["context"]["mayWrite"] = json!(may_write);
            input["context"]["frozen"] = json!(frozen);
            let reply = tool_before_reply(&input);
            assert_eq!(reply["decision"], "allow", "{program}: {reply}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_moved_symlink_is_not_a_folder_but_unreadable_sources_still_deny() {
    let mut input = json!({
        "id": "move-link",
        "fixture": {
            "dirs": ["repo/src", "repo/tests/unit"],
            "symlinks": [
                {"path": "repo/src/ua", "target": "../tests/unit"},
                {"path": "repo/src/loop", "target": "loop"}
            ]
        },
        "context": {
            "harness": "opencode", "step": "build", "root": "",
            "mayWrite": ["src/**", "tests/**"],
            "frozen": ["tests/unit/fee_test.rs"], "harnessOwned": []
        },
        "request": {"tool": "bash", "args": {"command": "mv src/ua src/x"}}
    });
    let _fixture = materialise_repo(&mut input);
    let reply = tool_before_reply(&input);
    assert_eq!(reply["decision"], "allow", "{reply}");
    for command in [
        "mv src/loop/file src/x",
        "mv src/$SOURCE src/x",
        "mv src/* src/x",
    ] {
        input["request"]["args"]["command"] = json!(command);
        let reply = tool_before_reply(&input);
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
    }
}

#[test]
fn earlier_commands_can_create_a_missing_folder_source() {
    for command in [
        "mkdir -p src/x/unit && touch src/x/unit/fee_test.rs && cp -r src/x/unit tests/",
        "mkdir -p src/x/unit; touch src/x/unit/fee_test.rs; cp -r src/x/unit tests/",
        "mkdir -p src/x/unit && touch src/x/unit/fee_test.rs && cp -a src/x/unit tests/",
        "mkdir src/u && touch src/u/fee_test.rs && cp -rT src/u tests/unit",
        "cp -r tests/unit src/k && touch src/k/fee_test.rs && cp -rT src/k tests/unit",
        "mkdir -p src/m && mv src/m tests/unit",
    ] {
        let reply = reply(
            command,
            &["src/**", "tests/**"],
            &["tests/unit/fee_test.rs"],
            &[],
        );
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .contains("may hold frozen"),
            "{command}: {reply}"
        );
    }
}

#[cfg(unix)]
#[test]
fn source_dereference_flags_choose_folder_checks_in_command_order() {
    let mut input = json!({
        "id": "dereferenced-source",
        "fixture": {
            "dirs": ["repo/src/a", "repo/src/x", "repo/src/y", "repo/tests/unit"],
            "files": ["repo/src/a/fee_test.rs", "repo/src/y/fee_test.rs"],
            "symlinks": [
                {"path": "repo/src/l", "target": "a"},
                {"path": "repo/src/x/unit", "target": "../y"}
            ]
        },
        "context": {
            "harness": "opencode", "step": "build", "root": "",
            "mayWrite": ["**"], "frozen": ["**/*_test.rs"], "harnessOwned": []
        },
        "request": {"tool": "bash", "args": {"command": ""}}
    });
    let _fixture = materialise_repo(&mut input);
    for (options, expected) in [
        ("-rL", "deny"),
        ("-rH", "deny"),
        ("-r --dereference", "deny"),
        ("-rLH", "deny"),
        ("-rHL", "deny"),
        ("-rPH", "deny"),
        ("-rHP", "allow"),
        ("-rLP", "allow"),
        ("-rP --dereference", "deny"),
        ("-r --dereference -P", "allow"),
        ("-R", "allow"),
    ] {
        input["request"]["args"]["command"] = json!(format!("cp {options} src/l src/z"));
        let reply = tool_before_reply(&input);
        assert_eq!(reply["decision"], expected, "{options}: {reply}");
        if expected == "deny" {
            assert!(
                reply["reason"]
                    .as_str()
                    .unwrap()
                    .contains("may hold frozen"),
                "{options}: {reply}"
            );
        }
    }
    input["request"]["args"]["command"] = json!("mv src/l src/z");
    assert_eq!(tool_before_reply(&input)["decision"], "allow");
    input["context"]["mayWrite"] = json!(["src/**", "tests/**"]);
    input["context"]["frozen"] = json!(["tests/unit/fee_test.rs"]);
    for command in ["cp -rLT src/l tests/unit", "cp -rL src/x/unit tests/"] {
        input["request"]["args"]["command"] = json!(command);
        let reply = tool_before_reply(&input);
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .contains("may hold frozen"),
            "{command}: {reply}"
        );
    }
}
