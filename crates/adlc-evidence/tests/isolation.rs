#[path = "support/repo.rs"]
mod fixtures;

#[test]
fn gpg_home_path_uses_forward_slashes_only_on_windows() {
    let (native, expected) = if cfg!(windows) {
        (r"C:\synthetic home\sg-1-2", "C:/synthetic home/sg-1-2")
    } else {
        (r"/synthetic home/sg\1", r"/synthetic home/sg\1")
    };
    assert_eq!(
        fixtures::gpg_home_path(std::path::Path::new(native)),
        std::ffi::OsString::from(expected)
    );
}

#[test]
fn isolated_rejects_a_missing_test_name() {
    let result = std::panic::catch_unwind(|| fixtures::isolated("nonexistent-signing-test"));
    assert!(
        result.is_err(),
        "an isolated child that ran zero tests must fail"
    );
}
