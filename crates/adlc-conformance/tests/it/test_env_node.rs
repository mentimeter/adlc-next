//! A test that runs `node` names the Node version it needs and the version it found when `node`
//! is too old, through `adlc_conformance::test_env::skip_without_node`.
use adlc_conformance::test_env::{NODE_MINIMUM_MAJOR, node_version_problem, skip_without_node};

#[test]
fn a_too_old_node_names_the_needed_and_the_found_version() {
    let problem = node_version_problem("a node test", "v22.11.0\n").unwrap();
    assert_eq!(
        problem,
        "a node test needs Node 24 or newer, and `node` on PATH is v22.11.0. Install Node 24 or newer and put it first on PATH, then run the test again."
    );
    for version in ["v23.9.1", "v18.20.4", "v0.12.0"] {
        let problem = node_version_problem("a node test", version).unwrap();
        assert!(problem.contains("needs Node 24 or newer"), "{problem}");
        assert!(problem.contains(version), "{problem}");
    }
}

#[test]
fn a_new_enough_node_passes() {
    assert_eq!(NODE_MINIMUM_MAJOR, 24);
    for version in ["v24.0.0", "v24.11.1\n", "v25.2.0", "v100.0.0"] {
        assert_eq!(
            node_version_problem("a node test", version),
            None,
            "{version}"
        );
    }
}

#[test]
fn an_unreadable_version_is_refused_with_what_node_printed() {
    for version in ["", "node", "vX.1.0", "24abc"] {
        let problem = node_version_problem("a node test", version).unwrap();
        assert!(problem.contains("needs Node 24 or newer"), "{problem}");
        assert!(problem.contains(&format!("{version:?}")), "{problem}");
    }
}

const CHILD: &str = "ADLC_TEST_NODE_CHILD";

/// Runs only in a child process that the test below starts, with a fake `node` first on PATH.
#[test]
fn node_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    assert!(!skip_without_node("node child"));
}

#[cfg(unix)]
#[test]
fn a_too_old_node_on_path_fails_the_test_before_it_runs() {
    use std::os::unix::fs::PermissionsExt;
    let dir = adlc_conformance::fixture::Scratch::temp("test-env-node");
    let node = dir.join("node");
    std::fs::write(&node, "#!/bin/sh\necho v22.11.0\n").unwrap();
    std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "test_env_node::node_child", "--nocapture"])
        .env(CHILD, "1")
        .env("PATH", &*dir)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("node child needs Node 24 or newer, and `node` on PATH is v22.11.0."),
        "{stderr}"
    );
}
