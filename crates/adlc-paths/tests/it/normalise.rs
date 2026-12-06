//! Path normalisation: pure text, so Windows roots behave on every platform.

use adlc_paths::normalise::{PathError, normalise};

const ROOT: &str = "/work/repo";

fn ok(raw: &str) -> String {
    normalise(ROOT, None, raw).unwrap_or_else(|e| panic!("{raw:?}: {e:?}"))
}

fn outside(raw: &str) {
    assert_eq!(
        normalise(ROOT, None, raw),
        Err(PathError::OutsideRoot {
            raw: raw.to_string()
        }),
        "{raw:?}"
    );
}

#[test]
fn relative_paths_are_cleaned() {
    assert_eq!(ok("src/lib.rs"), "src/lib.rs");
    assert_eq!(ok("./src/lib.rs"), "src/lib.rs");
    assert_eq!(ok("src/./lib.rs"), "src/lib.rs");
    assert_eq!(ok("src//lib.rs"), "src/lib.rs");
    assert_eq!(ok("src/"), "src");
    assert_eq!(ok("src/lib.rs/"), "src/lib.rs");
    assert_eq!(ok("."), "");
    assert_eq!(ok(""), "");
}

#[test]
fn dot_dot_inside_the_root_is_resolved() {
    assert_eq!(ok("src/../tests/fee_test.rs"), "tests/fee_test.rs");
    assert_eq!(ok("a/b/../../c"), "c");
    assert_eq!(ok("src/.."), "");
}

#[test]
fn dot_dot_above_the_root_is_outside() {
    outside("..");
    outside("../x");
    outside("src/../../x");
    outside("a/b/../../../x");
}

#[test]
fn absolute_paths_are_read_from_the_root() {
    assert_eq!(ok("/work/repo/src/lib.rs"), "src/lib.rs");
    assert_eq!(ok("/work/repo/"), "");
    assert_eq!(ok("/work/repo"), "");
    assert_eq!(ok("/work/repo/src/../tests/a.rs"), "tests/a.rs");
}

#[test]
fn absolute_paths_outside_the_root_are_outside() {
    outside("/outside/notes.txt");
    outside("/work");
    outside("/work/repo/../other/x");
    outside("/");
    outside("C:/work/repo/src/a.rs");
}

#[test]
fn a_root_prefix_needs_a_slash_or_the_end() {
    outside("/work/repo2");
    outside("/work/repo2/src/a.rs");
    outside("/work/repository/a");
}

#[test]
fn a_root_with_a_trailing_slash_works() {
    assert_eq!(
        normalise("/work/repo/", None, "/work/repo/src/a.rs").unwrap(),
        "src/a.rs"
    );
    assert_eq!(
        normalise("/work/repo/", None, "src/a.rs").unwrap(),
        "src/a.rs"
    );
}

#[test]
fn a_path_with_a_tilde_is_a_home_error() {
    for raw in ["~", "~/notes", "~user/notes"] {
        assert_eq!(
            normalise(ROOT, None, raw),
            Err(PathError::Home {
                raw: raw.to_string()
            }),
            "{raw:?}"
        );
    }
    // Only a leading tilde is special.
    assert_eq!(ok("src/a~b.rs"), "src/a~b.rs");
}

#[test]
fn a_relative_path_is_joined_to_the_working_directory() {
    assert_eq!(
        normalise(ROOT, Some("tests"), "a.rs").unwrap(),
        "tests/a.rs"
    );
    assert_eq!(
        normalise(ROOT, Some("/work/repo/tests"), "a.rs").unwrap(),
        "tests/a.rs"
    );
    assert_eq!(
        normalise(ROOT, Some("/work/repo/tests"), "../src/a.rs").unwrap(),
        "src/a.rs"
    );
    assert_eq!(
        normalise(ROOT, Some("tests/"), "./a.rs").unwrap(),
        "tests/a.rs"
    );
    // An absolute path ignores the working directory.
    assert_eq!(
        normalise(ROOT, Some("/outside"), "/work/repo/src/a.rs").unwrap(),
        "src/a.rs"
    );
}

#[test]
fn a_working_directory_outside_the_root_leads_outside() {
    assert!(matches!(
        normalise(ROOT, Some("/outside"), "a.rs"),
        Err(PathError::OutsideRoot { .. })
    ));
    assert!(matches!(
        normalise(ROOT, Some("tests"), "../../a.rs"),
        Err(PathError::OutsideRoot { .. })
    ));
    assert!(matches!(
        normalise(ROOT, Some("~"), "a.rs"),
        Err(PathError::Home { .. })
    ));
}

#[test]
fn a_posix_root_keeps_a_backslash_as_a_name_character() {
    assert_eq!(ok("a\\b"), "a\\b");
}

#[test]
fn a_windows_root_reads_both_separators() {
    let root = "C:\\work\\repo";
    assert_eq!(
        normalise(root, None, "C:\\work\\repo\\src\\a.rs").unwrap(),
        "src/a.rs"
    );
    assert_eq!(
        normalise(root, None, "C:/work/repo/src/a.rs").unwrap(),
        "src/a.rs"
    );
    assert_eq!(
        normalise(root, None, "c:\\work\\repo\\src\\a.rs").unwrap(),
        "src/a.rs"
    );
    assert_eq!(normalise(root, None, "src\\a.rs").unwrap(), "src/a.rs");
    assert_eq!(
        normalise(root, None, "src\\..\\tests\\a.rs").unwrap(),
        "tests/a.rs"
    );
    assert_eq!(
        normalise(root, Some("tests"), "a.rs").unwrap(),
        "tests/a.rs"
    );
    assert_eq!(
        normalise("C:/work/repo", None, "C:\\work\\repo\\a.rs").unwrap(),
        "a.rs"
    );
}

#[test]
fn a_windows_root_rejects_other_places() {
    let root = "C:\\work\\repo";
    for raw in [
        "D:\\work\\repo\\a.rs",
        "C:\\work\\repo2\\a.rs",
        "C:\\other\\a.rs",
        "..\\x",
    ] {
        assert!(
            matches!(
                normalise(root, None, raw),
                Err(PathError::OutsideRoot { .. })
            ),
            "{raw:?}"
        );
    }
    // A network path may reach this machine's drives, so it is unproven, not only outside.
    let raw = "\\\\server\\share\\a.rs";
    assert_eq!(
        normalise(root, None, raw),
        Err(PathError::NetworkPath { raw: raw.into() })
    );
}
