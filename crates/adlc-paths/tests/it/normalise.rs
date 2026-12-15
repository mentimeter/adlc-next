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

/// A root, a working folder, a raw path and what `normalise` gives.
type Case = (&'static str, Option<&'static str>, &'static str, Want);

#[test]
fn paths_are_normalised_against_the_root_and_the_working_folder() {
    use Want::*;
    // (group, [(root, working folder, raw path, expected)])
    let rows: &[(&str, &[Case])] = &[
        (
            "relative paths are cleaned",
            &[
                (ROOT, None, "src/lib.rs", Ok("src/lib.rs")),
                (ROOT, None, "./src/lib.rs", Ok("src/lib.rs")),
                (ROOT, None, "src/./lib.rs", Ok("src/lib.rs")),
                (ROOT, None, "src//lib.rs", Ok("src/lib.rs")),
                (ROOT, None, "src/", Ok("src")),
                (ROOT, None, "src/lib.rs/", Ok("src/lib.rs")),
                (ROOT, None, ".", Ok("")),
                (ROOT, None, "", Ok("")),
            ],
        ),
        (
            "dot-dot inside the root is resolved",
            &[
                (
                    ROOT,
                    None,
                    "src/../tests/fee_test.rs",
                    Ok("tests/fee_test.rs"),
                ),
                (ROOT, None, "a/b/../../c", Ok("c")),
                (ROOT, None, "src/..", Ok("")),
            ],
        ),
        (
            "dot-dot above the root is outside",
            &[
                (ROOT, None, "..", Outside),
                (ROOT, None, "../x", Outside),
                (ROOT, None, "src/../../x", Outside),
                (ROOT, None, "a/b/../../../x", Outside),
            ],
        ),
        (
            "absolute paths are read from the root",
            &[
                (ROOT, None, "/work/repo/src/lib.rs", Ok("src/lib.rs")),
                (ROOT, None, "/work/repo/", Ok("")),
                (ROOT, None, "/work/repo", Ok("")),
                (ROOT, None, "/work/repo/src/../tests/a.rs", Ok("tests/a.rs")),
            ],
        ),
        (
            "absolute paths outside the root are outside",
            &[
                (ROOT, None, "/outside/notes.txt", Outside),
                (ROOT, None, "/work", Outside),
                (ROOT, None, "/work/repo/../other/x", Outside),
                (ROOT, None, "/", Outside),
                (ROOT, None, "C:/work/repo/src/a.rs", Outside),
            ],
        ),
        (
            "a root prefix needs a slash or the end",
            &[
                (ROOT, None, "/work/repo2", Outside),
                (ROOT, None, "/work/repo2/src/a.rs", Outside),
                (ROOT, None, "/work/repository/a", Outside),
            ],
        ),
        (
            "a root with a trailing slash works",
            &[
                ("/work/repo/", None, "/work/repo/src/a.rs", Ok("src/a.rs")),
                ("/work/repo/", None, "src/a.rs", Ok("src/a.rs")),
            ],
        ),
        (
            "a path with a leading tilde is a home error",
            &[
                (ROOT, None, "~", Home),
                (ROOT, None, "~/notes", Home),
                (ROOT, None, "~user/notes", Home),
            ],
        ),
        (
            "only a leading tilde is special",
            &[(ROOT, None, "src/a~b.rs", Ok("src/a~b.rs"))],
        ),
        (
            "a relative path is joined to the working folder",
            &[
                (ROOT, Some("tests"), "a.rs", Ok("tests/a.rs")),
                (ROOT, Some("/work/repo/tests"), "a.rs", Ok("tests/a.rs")),
                (
                    ROOT,
                    Some("/work/repo/tests"),
                    "../src/a.rs",
                    Ok("src/a.rs"),
                ),
                (ROOT, Some("tests/"), "./a.rs", Ok("tests/a.rs")),
            ],
        ),
        (
            "an absolute path ignores the working folder",
            &[(
                ROOT,
                Some("/outside"),
                "/work/repo/src/a.rs",
                Ok("src/a.rs"),
            )],
        ),
        (
            "a working folder outside the root leads outside",
            &[
                (ROOT, Some("/outside"), "a.rs", Outside),
                (ROOT, Some("tests"), "../../a.rs", Outside),
            ],
        ),
        (
            "a home working folder is a home error",
            &[(ROOT, Some("~"), "a.rs", Home)],
        ),
        (
            "a POSIX root keeps a backslash as a name character",
            &[(ROOT, None, "a\\b", Ok("a\\b"))],
        ),
        (
            "a Windows root reads both separators",
            &[
                (WINDOWS, None, "C:\\work\\repo\\src\\a.rs", Ok("src/a.rs")),
                (WINDOWS, None, "C:/work/repo/src/a.rs", Ok("src/a.rs")),
                (WINDOWS, None, "c:\\work\\repo\\src\\a.rs", Ok("src/a.rs")),
                (WINDOWS, None, "src\\a.rs", Ok("src/a.rs")),
                (WINDOWS, None, "src\\..\\tests\\a.rs", Ok("tests/a.rs")),
                (WINDOWS, Some("tests"), "a.rs", Ok("tests/a.rs")),
                ("C:/work/repo", None, "C:\\work\\repo\\a.rs", Ok("a.rs")),
            ],
        ),
        (
            "a Windows root rejects other places",
            &[
                (WINDOWS, None, "D:\\work\\repo\\a.rs", Outside),
                (WINDOWS, None, "C:\\work\\repo2\\a.rs", Outside),
                (WINDOWS, None, "C:\\other\\a.rs", Outside),
                (WINDOWS, None, "..\\x", Outside),
            ],
        ),
        // A network path may reach this machine's drives, so it is unproven, not only outside.
        (
            "a network path is unproven",
            &[(WINDOWS, None, "\\\\server\\share\\a.rs", Network)],
        ),
    ];
    let mut failures = Vec::new();
    for (group, root, cwd, raw, want) in rows
        .iter()
        .flat_map(|(group, cases)| cases.iter().map(move |(r, c, p, w)| (group, r, c, p, w)))
    {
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
