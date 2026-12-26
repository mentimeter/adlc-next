//! A stand-in `cargo` that prints recorded `cargo test` output for the synthetic fixtures
//! instead of compiling a crate. It lives outside the checkouts of the fixture repositories.
#![allow(dead_code)]

/// The PATH value that puts the stand-in `cargo` first, or the inherited PATH on a platform
/// where the script cannot run.
pub fn path_env() -> String {
    #[cfg(unix)]
    {
        let dir = install();
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![dir];
        paths.extend(std::env::split_paths(&inherited));
        std::env::join_paths(paths)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }
    #[cfg(not(unix))]
    {
        std::env::var("PATH").unwrap_or_default()
    }
}

/// The folder that holds the stand-in `cargo`.
#[cfg(unix)]
pub fn install() -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    // scratch: allow: all fixture processes share the stand-in cargo under Cargo's target tmp.
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fake-cargo");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cargo");
    let text = include_str!("fake_cargo.sh");
    let current = std::fs::read_to_string(&path).ok();
    let executable =
        std::fs::metadata(&path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0);
    if current.as_deref() != Some(text) || !executable {
        let staged = dir.join(format!("cargo-{}", std::process::id()));
        std::fs::write(&staged, text).unwrap();
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).unwrap();
        if std::fs::rename(&staged, &path).is_err() {
            // Another test process wrote the same script.
            let _ = std::fs::remove_file(&staged);
        }
    }
    dir
}
