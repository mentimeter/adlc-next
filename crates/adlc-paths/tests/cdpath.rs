use adlc_conformance::fixture::materialise_paths;
use adlc_paths::conformance::tool_before_reply;
use serde_json::{Value, json};

fn reply(command: &str, may_write: &[&str], frozen: &[&str], workdir: Option<&str>) -> Value {
    let mut input = json!({
        "id": "cdpath-review",
        "fixture": {"dirs": [
            "repo/src/a", "repo/tests/unit", "repo/sub/src", "outside/src", "sibling"
        ]},
        "context": {
            "harness": "opencode", "step": "build", "root": "",
            "mayWrite": may_write, "frozen": frozen, "harnessOwned": []
        },
        "request": {"tool": "bash", "args": {"command": command, "workdir": workdir}}
    });
    let fixture = materialise_paths(
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")),
        &mut input,
    )
    .unwrap()
    .unwrap();
    let root = fixture.path.canonicalize().unwrap().join("repo");
    input["context"]["root"] = json!(root.to_str().unwrap());
    tool_before_reply(&input)
}

fn denied(command: &str, may_write: &[&str], frozen: &[&str]) {
    let reply = reply(command, may_write, frozen, None);
    assert_eq!(reply["decision"], "deny", "{command}: {reply}");
    assert!(
        reply["reason"].as_str().unwrap().contains("CDPATH"),
        "{command}: {reply}"
    );
    let next = reply["next"].as_str().unwrap();
    assert!(
        next.contains("./") && next.contains("separately"),
        "{command}: {reply}"
    );
}

#[test]
fn printf_cdpath_is_denied_in_narrow_frozen_and_broad_steps() {
    for (may_write, frozen) in [
        (&["src/**"][..], &["tests/**"][..]),
        (&["**"][..], &["tests/**"][..]),
        (&["**"][..], &[][..]),
    ] {
        for command in [
            "printf -v CDPATH ../outside; cd src && echo hi > f",
            "printf -vCDPATH ../outside; cd src && echo hi > f",
            "printf -v CDPATH %s ../outside; cd src && echo hi > f",
        ] {
            denied(command, may_write, frozen);
        }
    }
}

#[test]
fn missing_cd_is_denied_even_in_broad_steps_and_after_unrelated_commands() {
    for frozen in [&["tests/**"][..], &[][..]] {
        for command in [
            "cd missing && echo hi > f",
            "cd sibling && echo hi > f",
            "true; cd sibling && echo hi > f",
            "true && cd missing && echo hi > f",
            "mkdir -p x; cd sibling && echo hi > f",
            "CDPATH=sub; cd src && echo hi > f",
        ] {
            denied(command, &["**"], frozen);
        }
    }
}

#[test]
fn earlier_writes_must_overlap_the_cd_folder_in_its_working_directory() {
    for (command, workdir, want) in [
        (
            "mkdir -p src/out && cd src/out && echo hi > f",
            None,
            "allow",
        ),
        (
            "mkdir -p src/out/deep && cd src/out && echo hi > f",
            None,
            "allow",
        ),
        (
            "mkdir -p src/out && cd src/out/deep && echo hi > f",
            None,
            "allow",
        ),
        (
            "cp -r src/a src/out && cd src/out && echo hi > f",
            None,
            "allow",
        ),
        (
            "mv src/a src/out && cd src/out && echo hi > f",
            None,
            "allow",
        ),
        (
            "install -d src/out && cd src/out && echo hi > f",
            None,
            "allow",
        ),
        (
            "mkdir -p out && cd out && echo hi > f",
            Some("src"),
            "allow",
        ),
        (
            "mkdir -p src/out && cd src && cd out && echo hi > f",
            None,
            "allow",
        ),
        (
            "mkdir -p src/out && cd src && cd src/out && echo hi > f",
            None,
            "deny",
        ),
        (
            "mkdir -p src/output && cd src/out && echo hi > f",
            None,
            "deny",
        ),
        (
            "echo hi > src/note; cd sibling && echo hi > f",
            None,
            "deny",
        ),
        ("python3 gen.py; cd generated && echo hi > f", None, "allow"),
        (
            "git clone example src/out && cd src/out && echo hi > f",
            None,
            "allow",
        ),
        (
            "printf -v FOO %s CDPATH; cd src && echo hi > f",
            None,
            "allow",
        ),
        ("printf CDPATH; cd src && echo hi > f", None, "allow"),
    ] {
        // Unknown programs remain denied in frozen steps, even if they could
        // create the folder. Their broad-step counterparts may proceed.
        let frozen = if command.starts_with("python3 ") || command.starts_with("git clone ") {
            &[][..]
        } else {
            &["tests/**"][..]
        };
        let reply = reply(command, &["**"], frozen, workdir);
        assert_eq!(reply["decision"], want, "{command}: {reply}");
    }
}
