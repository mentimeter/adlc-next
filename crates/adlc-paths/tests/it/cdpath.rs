use adlc_conformance::fixture::{Scratch, materialise_paths};
use adlc_paths::conformance::tool_before_reply;
use serde_json::{Value, json};

/// The fixture folders of every case. A test makes them once: that is the slow part.
fn repo() -> ((Scratch, Scratch), Value) {
    let base = adlc_conformance::target_scratch!("cdpath");
    let mut input = json!({"fixture": {"dirs": [
        "repo/src/a", "repo/tests/unit", "repo/sub/src", "outside/src", "sibling"
    ]}});
    let fixture = materialise_paths(&base, &mut input).unwrap().unwrap();
    let root = fixture.path.canonicalize().unwrap().join("repo");
    ((base, fixture), json!(root.to_str().unwrap()))
}

fn reply(
    root: &Value,
    command: &str,
    may_write: &[&str],
    protected: &[&str],
    workdir: Option<&str>,
) -> Value {
    tool_before_reply(&json!({
        "id": "cdpath-review",
        "context": {
            "harness": "opencode", "step": "build", "root": root,
            "mayWrite": may_write, "protected": protected, "harnessOwned": []
        },
        "request": {"tool": "bash", "args": {"command": command, "workdir": workdir}}
    }))
}

fn denied(root: &Value, command: &str, may_write: &[&str], protected: &[&str]) {
    let reply = reply(root, command, may_write, protected, None);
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
fn printf_cdpath_is_denied_in_narrow_protected_and_broad_steps() {
    let (_repo, root) = repo();
    for (may_write, protected) in [
        (&["src/**"][..], &["tests/**"][..]),
        (&["**"][..], &["tests/**"][..]),
        (&["**"][..], &[][..]),
    ] {
        for command in [
            "printf -v CDPATH ../outside; cd src && echo hi > f",
            "printf -vCDPATH ../outside; cd src && echo hi > f",
            "printf -v CDPATH %s ../outside; cd src && echo hi > f",
            "printf -v $'CDPATH' ../outside; cd src && echo hi > f",
            "printf -v$'CDPATH' ../outside; cd src && echo hi > f",
            "printf -v $\"CDPATH\" ../outside; cd src && echo hi > f",
            "v=CDPATH; printf -v $v ../outside; cd src && echo hi > f",
            "printf -v \"$v\" ../outside; cd src && echo hi > f",
            "printf -v \"$1\" ../outside; cd src && echo hi > f",
            "printf -v C* sub; cd src && echo hi > f",
            "printf -v \"$(cat name)\" sub; cd src && echo hi > f",
            "printf -v$(cat name) sub; cd src && echo hi > f",
            "printf -v `cat name` sub; cd src && echo hi > f",
        ] {
            denied(&root, command, may_write, protected);
        }
    }
}

#[test]
fn missing_cd_is_denied_even_in_broad_steps_and_after_unrelated_commands() {
    let (_repo, root) = repo();
    for protected in [&["tests/**"][..], &[][..]] {
        for command in [
            "cd missing && echo hi > f",
            "cd sibling && echo hi > f",
            "true; cd sibling && echo hi > f",
            "true && cd missing && echo hi > f",
            "mkdir -p x; cd sibling && echo hi > f",
            "CDPATH=sub; cd src && echo hi > f",
            "touch sibling; cd sibling && echo hi > f",
            "echo > sibling; cd sibling && echo hi > f",
            "mkdir -p .; cd sibling && echo hi > f",
            "true || mkdir sibling; cd sibling && echo hi > f",
            "mkdir sibling; cd sibling && echo hi > f",
            "mkdir -p sibling/x; cd sibling && echo hi > f",
            "cp -r src sibling; cd sibling && echo hi > f",
            "mkdir -p src/../sibling; cd sibling && echo hi > f",
            "touch sibling && cd sibling && echo hi > f",
            "mkdir -p . && cd sibling && echo hi > f",
            "mkdir sibling || true && cd sibling && echo hi > f",
            "true || mkdir sibling && cd sibling && echo hi > f",
            "mkdir sibling & true && cd sibling && echo hi > f",
            "mkdir sibling | true && cd sibling && echo hi > f",
            "mkdir sibling && true; cd sibling && echo hi > f",
            "mkdir sibling && cd missing && echo hi > f",
            "mkdir -m 755 sibling && cd sibling && echo hi > f",
            "mkdir sibling > other && cd other && echo hi > f",
            "python3 gen.py; cd generated && echo hi > f",
            "cargo new generated && cd generated && echo hi > f",
            "git clone example generated && cd generated && echo hi > f",
        ] {
            denied(&root, command, &["**"], protected);
        }
    }
}

#[test]
fn only_an_exact_mkdir_in_an_and_chain_exempts_a_missing_cd_folder() {
    let (_repo, root) = repo();
    for (command, workdir, want) in [
        (
            "mkdir -p src/out && cd src/out && echo hi > f",
            None,
            "allow",
        ),
        (
            "mkdir -p src/out/deep && cd src/out && echo hi > f",
            None,
            "deny",
        ),
        (
            "mkdir -p src/out && cd src/out/deep && echo hi > f",
            None,
            "deny",
        ),
        (
            "cp -r src/a src/out && cd src/out && echo hi > f",
            None,
            "deny",
        ),
        (
            "mv src/a src/out && cd src/out && echo hi > f",
            None,
            "deny",
        ),
        (
            "install -d src/out && cd src/out && echo hi > f",
            None,
            "deny",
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
        ("python3 gen.py; cd generated && echo hi > f", None, "deny"),
        (
            "git clone example src/out && cd src/out && echo hi > f",
            None,
            "deny",
        ),
        (
            "printf -v FOO %s CDPATH; cd src && echo hi > f",
            None,
            "allow",
        ),
        ("printf CDPATH; cd src && echo hi > f", None, "allow"),
    ] {
        let protected = if command.starts_with("python3 ") || command.starts_with("git clone ") {
            &[][..]
        } else {
            &["tests/**"][..]
        };
        let reply = reply(&root, command, &["**"], protected, workdir);
        assert_eq!(reply["decision"], want, "{command}: {reply}");
    }
}

#[test]
fn literal_printf_names_and_exact_mkdir_controls_stay_allowed() {
    let (_repo, root) = repo();
    for (may_write, protected) in [
        (&["src/**"][..], &["tests/**"][..]),
        (&["**"][..], &["tests/**"][..]),
        (&["**"][..], &[][..]),
    ] {
        for command in [
            "printf -v x '%s' hi; cd src",
            "printf '%s' CDPATH; cd src",
            "printf -v x CDPATH; cd src",
            "mkdir -p src/out && cd src/out && echo hi > f",
            "mkdir src/out && true && cd src/out && echo hi > f",
            "mkdir -p src/./out && cd src/out && echo hi > f",
        ] {
            let reply = reply(&root, command, may_write, protected, None);
            assert_eq!(reply["decision"], "allow", "{command}: {reply}");
        }
    }
}
