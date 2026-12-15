// Every test here needs a macOS or Linux disk, so the file builds only there.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{Decision, StepContext, decide};
use serde_json::json;
use std::path::Path;

fn repo(label: &str) -> (Scratch, StepContext) {
    let scratch = adlc_conformance::target_scratch!(label);
    let root = scratch.path.canonicalize().unwrap();
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::create_dir(root.join("tests")).unwrap();
    std::fs::write(root.join("tests/old.rs"), "base\n").unwrap();
    let ctx = StepContext {
        harness: "opencode".into(),
        root: root.to_str().unwrap().into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        protected: vec!["tests/old.rs".into()],
        harness_owned: vec![],
        scratchpad: None,
    };
    (scratch, ctx)
}

fn check(ctx: &StepContext, tool: &str, path: &str) -> Decision {
    let args = if tool == "write" {
        json!({"filePath":path,"content":"changed\n"})
    } else {
        json!({"command":format!("git add -- {path}"),"workdir":ctx.root})
    };
    decide(ctx, tool, &args)
}

#[cfg(target_os = "macos")]
#[test]
fn deleted_protected_file_cannot_return_in_another_case() {
    let (_scratch, ctx) = repo("deleted-protected-case");
    // This regression requires a case-insensitive disk, not merely macOS.
    if !Path::new(&ctx.root).join(".GIT").exists() {
        return;
    }
    std::fs::remove_file(Path::new(&ctx.root).join("tests/old.rs")).unwrap();
    for (tool, path) in [
        ("write", "tests/OLD.RS"),
        ("write", "TESTS/OLD.RS"),
        ("bash", "tests/OLD.RS"),
    ] {
        assert!(
            matches!(check(&ctx, tool, path), Decision::Deny { .. }),
            "{tool} {path}"
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn existing_protected_file_stays_denied_in_any_case() {
    let (_scratch, ctx) = repo("existing-protected-case");
    if !Path::new(&ctx.root).join(".GIT").exists() {
        return;
    }
    for tool in ["write", "bash"] {
        assert!(
            matches!(check(&ctx, tool, "TESTS/OLD.RS"), Decision::Deny { .. }),
            "{tool}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn case_sensitive_roots_do_not_fold() {
    let (_scratch, ctx) = repo("case-sensitive-root");
    if Path::new(&ctx.root).join(".GIT").exists() {
        return;
    }
    std::fs::create_dir(Path::new(&ctx.root).join("TESTS")).unwrap();
    std::fs::write(Path::new(&ctx.root).join("TESTS/OLD.RS"), "different\n").unwrap();
    for tool in ["write", "bash"] {
        assert_eq!(check(&ctx, tool, "TESTS/OLD.RS"), Decision::Allow, "{tool}");
    }
}
