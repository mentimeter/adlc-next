#[path = "support/repo.rs"]
mod fixtures;

#[test]
fn gpg_home_path_uses_msys_posix_spelling_only_on_windows() {
    let (native, expected) = if cfg!(windows) {
        (r"C:\synthetic home\sg-1-2", "/c/synthetic home/sg-1-2")
    } else {
        (r"/synthetic home/sg\1", r"/synthetic home/sg\1")
    };
    assert_eq!(
        fixtures::gpg_home_path(std::path::Path::new(native)),
        std::ffi::OsString::from(expected)
    );
}

#[test]
fn windows_keyring_conversion_is_absolute_lowercase_and_idempotent() {
    for (native, expected) in [
        (r"C:\synthetic home\sg-1-2", "/c/synthetic home/sg-1-2"),
        ("C:/synthetic home/sg-1-2", "/c/synthetic home/sg-1-2"),
        (r"D:\Temp\sg-1-2", "/d/Temp/sg-1-2"),
        (r"\\?\C:\Temp\sg-1-2", "/c/Temp/sg-1-2"),
        ("/c/Temp/sg-1-2", "/c/Temp/sg-1-2"),
    ] {
        let actual = fixtures::gpg::msys_path(native);
        assert_eq!(actual, expected);
        assert!(!actual.contains([':', '\\']));
        assert_eq!(fixtures::gpg::msys_path(&actual), actual);
    }
}

#[test]
fn isolated_rejects_a_missing_test_name() {
    let result = std::panic::catch_unwind(|| fixtures::isolated("nonexistent-signing-test"));
    assert!(
        result.is_err(),
        "an isolated child that ran zero tests must fail"
    );
}
