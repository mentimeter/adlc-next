//! Check private spelling helpers without exposing them as public API.
#[path = "../src/normalise.rs"]
mod normalise;
#[path = "../src/resolve.rs"]
mod resolve;

use adlc_paths::decide::{Decision, StepContext, decide};
use normalise::{PathError, fold_windows_names};
use serde_json::json;

#[test]
fn every_spelling_needs_may_write_and_frozen_patterns_also_fold() {
    let mut ctx = StepContext {
        harness: "opencode".into(),
        root: "C:\\work\\repo".into(),
        step: "build".into(),
        may_write: vec!["src/a.".into()],
        frozen: vec![],
        harness_owned: vec![],
    };
    for (patterns, path) in [(vec!["src/a."], "src/a."), (vec!["src/a"], "src/a.")] {
        ctx.may_write = patterns.into_iter().map(str::to_string).collect();
        assert!(matches!(
            decide(&ctx, "write", &json!({"filePath": path})),
            Decision::Deny { .. }
        ));
    }
    ctx.may_write = vec!["src/**".into()];
    ctx.frozen = vec!["src/*.".into()];
    assert!(
        matches!(decide(&ctx, "write", &json!({"filePath": "src/a"})), Decision::Deny { reason, .. } if reason.contains("frozen"))
    );
    ctx.frozen.clear();
    for path in ["src/.../a", "src/ /a", "src/.. /a"] {
        assert!(
            matches!(decide(&ctx, "write", &json!({"filePath": path})), Decision::Deny { next, .. } if next == "Name the path without a part made only of dots and spaces.")
        );
    }
}

#[test]
fn windows_fold_preserves_the_written_name_and_pattern_stars() {
    for (raw, folded) in [
        ("a./b ", Some("a/b")),
        ("a.b", None),
        ("a.", Some("a")),
        ("a. .", Some("a")),
        ("tests/*.", Some("tests/*")),
        ("a.*", None),
    ] {
        assert_eq!(fold_windows_names(raw).unwrap().as_deref(), folded);
    }
    for raw in ["...", " ", ".. "] {
        assert_eq!(
            fold_windows_names(raw),
            Err(PathError::DotsOnly { raw: raw.into() })
        );
    }
    for raw in [".", "..", ""] {
        assert_eq!(fold_windows_names(raw).unwrap(), None);
    }
}

fn resolved(root: &str, raw: &str) -> resolve::Paths {
    match resolve::resolve(root, None, raw) {
        Ok(paths) => paths,
        Err(resolve::ResolveError::Path(error)) => panic!("{error}"),
        #[cfg(unix)]
        Err(resolve::ResolveError::Disk(reason) | resolve::ResolveError::NotDirectory(reason)) => {
            panic!("{reason}")
        }
    }
}

fn check_spellings(root: &str) {
    let paths = resolved(root, "src/x./a ");
    assert_eq!(paths.text.as_deref(), Some("src/x./a "));
    for spelling in ["src/x./a ", "src/x/a"] {
        assert!(paths.written.iter().any(|path| path == spelling));
        assert!(paths.visited.iter().any(|path| path == spelling));
    }
    assert!(paths.visited.iter().any(|path| path == "src/x"));

    // The folded prefix still matters after a later parent segment removes it.
    let paths = resolved(root, "src/x./../a");
    assert!(paths.visited.iter().any(|path| path == "src/x"));
}

#[test]
fn text_resolution_adds_folded_written_and_visited_spellings() {
    check_spellings("C:\\work\\repo");
    let paths = resolve::resolve("C:\\work\\repo", None, "src/.../../a");
    assert!(matches!(
        paths,
        Err(resolve::ResolveError::Path(PathError::DotsOnly { .. }))
    ));
}

#[cfg(unix)]
#[test]
fn physical_resolution_keeps_a_real_trailing_dot_file() {
    use adlc_conformance::fixture::Scratch;
    use std::{fs, path::Path};

    let scratch = Scratch::new(Path::new(env!("CARGO_TARGET_TMPDIR")), "windows-names").unwrap();
    let root = scratch.path.canonicalize().unwrap().join("repo");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src").join("a."), "").unwrap();
    check_spellings(root.to_str().unwrap());
    let paths = resolved(root.to_str().unwrap(), "src/a.");
    for spelling in ["src/a.", "src/a"] {
        assert!(paths.written.iter().any(|path| path == spelling));
    }
    assert!(root.join("src").join("a.").is_file());
}
