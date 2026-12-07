//! Path normalisation: pure text, so Windows roots behave on every platform.

use adlc_paths::normalise::{PathError, normalise};

const ROOT: &str = "/work/repo";
const WINDOWS: &str = "C:\\work\\repo";

/// What `normalise` gives for one row.
#[derive(Debug)]
enum Want {
    /// The path relative to the root.
    Ok(&'static str),
    /// `OutsideRoot` with the raw text.
    Outside,
    /// `Home` with the raw text.
    Home,
    /// `NetworkPath` with the raw text.
    Network,
}

#[test]
fn paths_are_normalised_against_the_root_and_the_working_folder() {
    use Want::*;
    // (group, root, working folder, raw path, expected)
    let rows: &[(&str, &str, Option<&str>, &str, Want)] = &[
        (
            "relative paths are cleaned",
            ROOT,
            None,
            "src/lib.rs",
            Ok("src/lib.rs"),
        ),
        (
            "relative paths are cleaned",
            ROOT,
            None,
            "./src/lib.rs",
            Ok("src/lib.rs"),
        ),
        (
            "relative paths are cleaned",
            ROOT,
            None,
            "src/./lib.rs",
            Ok("src/lib.rs"),
        ),
        (
            "relative paths are cleaned",
            ROOT,
            None,
            "src//lib.rs",
            Ok("src/lib.rs"),
        ),
        ("relative paths are cleaned", ROOT, None, "src/", Ok("src")),
        (
            "relative paths are cleaned",
            ROOT,
            None,
            "src/lib.rs/",
            Ok("src/lib.rs"),
        ),
        ("relative paths are cleaned", ROOT, None, ".", Ok("")),
        ("relative paths are cleaned", ROOT, None, "", Ok("")),
        (
            "dot-dot inside the root is resolved",
            ROOT,
            None,
            "src/../tests/fee_test.rs",
            Ok("tests/fee_test.rs"),
        ),
        (
            "dot-dot inside the root is resolved",
            ROOT,
            None,
            "a/b/../../c",
            Ok("c"),
        ),
        (
            "dot-dot inside the root is resolved",
            ROOT,
            None,
            "src/..",
            Ok(""),
        ),
        (
            "dot-dot above the root is outside",
            ROOT,
            None,
            "..",
            Outside,
        ),
        (
            "dot-dot above the root is outside",
            ROOT,
            None,
            "../x",
            Outside,
        ),
        (
            "dot-dot above the root is outside",
            ROOT,
            None,
            "src/../../x",
            Outside,
        ),
        (
            "dot-dot above the root is outside",
            ROOT,
            None,
            "a/b/../../../x",
            Outside,
        ),
        (
            "absolute paths are read from the root",
            ROOT,
            None,
            "/work/repo/src/lib.rs",
            Ok("src/lib.rs"),
        ),
        (
            "absolute paths are read from the root",
            ROOT,
            None,
            "/work/repo/",
            Ok(""),
        ),
        (
            "absolute paths are read from the root",
            ROOT,
            None,
            "/work/repo",
            Ok(""),
        ),
        (
            "absolute paths are read from the root",
            ROOT,
            None,
            "/work/repo/src/../tests/a.rs",
            Ok("tests/a.rs"),
        ),
        (
            "absolute paths outside the root are outside",
            ROOT,
            None,
            "/outside/notes.txt",
            Outside,
        ),
        (
            "absolute paths outside the root are outside",
            ROOT,
            None,
            "/work",
            Outside,
        ),
        (
            "absolute paths outside the root are outside",
            ROOT,
            None,
            "/work/repo/../other/x",
            Outside,
        ),
        (
            "absolute paths outside the root are outside",
            ROOT,
            None,
            "/",
            Outside,
        ),
        (
            "absolute paths outside the root are outside",
            ROOT,
            None,
            "C:/work/repo/src/a.rs",
            Outside,
        ),
        (
            "a root prefix needs a slash or the end",
            ROOT,
            None,
            "/work/repo2",
            Outside,
        ),
        (
            "a root prefix needs a slash or the end",
            ROOT,
            None,
            "/work/repo2/src/a.rs",
            Outside,
        ),
        (
            "a root prefix needs a slash or the end",
            ROOT,
            None,
            "/work/repository/a",
            Outside,
        ),
        (
            "a root with a trailing slash works",
            "/work/repo/",
            None,
            "/work/repo/src/a.rs",
            Ok("src/a.rs"),
        ),
        (
            "a root with a trailing slash works",
            "/work/repo/",
            None,
            "src/a.rs",
            Ok("src/a.rs"),
        ),
        (
            "a path with a leading tilde is a home error",
            ROOT,
            None,
            "~",
            Home,
        ),
        (
            "a path with a leading tilde is a home error",
            ROOT,
            None,
            "~/notes",
            Home,
        ),
        (
            "a path with a leading tilde is a home error",
            ROOT,
            None,
            "~user/notes",
            Home,
        ),
        (
            "only a leading tilde is special",
            ROOT,
            None,
            "src/a~b.rs",
            Ok("src/a~b.rs"),
        ),
        (
            "a relative path is joined to the working folder",
            ROOT,
            Some("tests"),
            "a.rs",
            Ok("tests/a.rs"),
        ),
        (
            "a relative path is joined to the working folder",
            ROOT,
            Some("/work/repo/tests"),
            "a.rs",
            Ok("tests/a.rs"),
        ),
        (
            "a relative path is joined to the working folder",
            ROOT,
            Some("/work/repo/tests"),
            "../src/a.rs",
            Ok("src/a.rs"),
        ),
        (
            "a relative path is joined to the working folder",
            ROOT,
            Some("tests/"),
            "./a.rs",
            Ok("tests/a.rs"),
        ),
        (
            "an absolute path ignores the working folder",
            ROOT,
            Some("/outside"),
            "/work/repo/src/a.rs",
            Ok("src/a.rs"),
        ),
        (
            "a working folder outside the root leads outside",
            ROOT,
            Some("/outside"),
            "a.rs",
            Outside,
        ),
        (
            "a working folder outside the root leads outside",
            ROOT,
            Some("tests"),
            "../../a.rs",
            Outside,
        ),
        (
            "a home working folder is a home error",
            ROOT,
            Some("~"),
            "a.rs",
            Home,
        ),
        (
            "a POSIX root keeps a backslash as a name character",
            ROOT,
            None,
            "a\\b",
            Ok("a\\b"),
        ),
        (
            "a Windows root reads both separators",
            WINDOWS,
            None,
            "C:\\work\\repo\\src\\a.rs",
            Ok("src/a.rs"),
        ),
        (
            "a Windows root reads both separators",
            WINDOWS,
            None,
            "C:/work/repo/src/a.rs",
            Ok("src/a.rs"),
        ),
        (
            "a Windows root reads both separators",
            WINDOWS,
            None,
            "c:\\work\\repo\\src\\a.rs",
            Ok("src/a.rs"),
        ),
        (
            "a Windows root reads both separators",
            WINDOWS,
            None,
            "src\\a.rs",
            Ok("src/a.rs"),
        ),
        (
            "a Windows root reads both separators",
            WINDOWS,
            None,
            "src\\..\\tests\\a.rs",
            Ok("tests/a.rs"),
        ),
        (
            "a Windows root reads both separators",
            WINDOWS,
            Some("tests"),
            "a.rs",
            Ok("tests/a.rs"),
        ),
        (
            "a Windows root reads both separators",
            "C:/work/repo",
            None,
            "C:\\work\\repo\\a.rs",
            Ok("a.rs"),
        ),
        (
            "a Windows root rejects other places",
            WINDOWS,
            None,
            "D:\\work\\repo\\a.rs",
            Outside,
        ),
        (
            "a Windows root rejects other places",
            WINDOWS,
            None,
            "C:\\work\\repo2\\a.rs",
            Outside,
        ),
        (
            "a Windows root rejects other places",
            WINDOWS,
            None,
            "C:\\other\\a.rs",
            Outside,
        ),
        (
            "a Windows root rejects other places",
            WINDOWS,
            None,
            "..\\x",
            Outside,
        ),
        // A network path may reach this machine's drives, so it is unproven, not only outside.
        (
            "a network path is unproven",
            WINDOWS,
            None,
            "\\\\server\\share\\a.rs",
            Network,
        ),
    ];
    let mut failures = Vec::new();
    for (group, root, cwd, raw, want) in rows {
        let got = normalise(root, *cwd, raw);
        // A working-folder error names the working folder, so only a path error names `raw`.
        let named = |error: &PathError| match error {
            PathError::OutsideRoot { raw: named }
            | PathError::Home { raw: named }
            | PathError::NetworkPath { raw: named } => cwd.is_some() || named == raw,
            _ => false,
        };
        let ok = match (want, &got) {
            (Ok(path), Result::Ok(got)) => got == path,
            (Outside, Err(error @ PathError::OutsideRoot { .. }))
            | (Home, Err(error @ PathError::Home { .. }))
            | (Network, Err(error @ PathError::NetworkPath { .. })) => named(error),
            _ => false,
        };
        if !ok {
            failures.push(format!(
                "{group}: {raw:?} in {root} from {cwd:?}: {got:?}, want {want:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
