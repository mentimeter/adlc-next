use super::*;
use adlc_conformance::fixture::Scratch;

fn clippy() -> &'static manifest::StaticCheck {
    manifest::builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "rust")
        .unwrap()
        .static_checks
        .iter()
        .find(|check| check.id == "clippy")
        .unwrap()
}

fn write(top: &Path, path: &str, text: &str) {
    let path = top.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn files(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|path| (*path).to_owned()).collect()
}

fn workspace(label: &str) -> Scratch {
    let scratch = Scratch::temp(label);
    write(
        &scratch,
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\n",
    );
    for name in ["one", "two"] {
        write(
            &scratch,
            &format!("crates/{name}/Cargo.toml"),
            &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
        );
    }
    scratch
}

#[cfg(unix)]
#[test]
fn nearest_command_scopes_files_of_one_package_below_the_root() {
    let top = workspace("nearest-one");
    let command = nearest_command(
        &top,
        clippy(),
        &files(&["crates/one/src/lib.rs", "crates/one/tests/new.rs"]),
    );
    assert_eq!(
        command.as_deref(),
        Some(
            "cargo clippy --offline --all-targets --manifest-path crates/one/Cargo.toml -- -D warnings"
        )
    );
}

#[test]
fn nearest_command_falls_back_to_the_workspace() {
    let top = workspace("nearest-fallback");
    write(&top, "virtual/Cargo.toml", "[workspace]\nmembers = []\n");
    write(&top, "odd dir/Cargo.toml", "[package]\nname = \"odd\"\n");
    for paths in [
        // Two packages share no nearest folder.
        &["crates/one/src/lib.rs", "crates/two/src/lib.rs"][..],
        // A file of the root manifest has no package below the root.
        &["build.rs"],
        &["crates/one/src/lib.rs", "src/main.rs"],
        // A manifest without a package name is not a package.
        &["virtual/src/lib.rs"],
        // A folder that is not a plain path is never put in the command.
        &["odd dir/src/lib.rs"],
        &[],
    ] {
        assert_eq!(
            nearest_command(&top, clippy(), &files(paths)),
            None,
            "{paths:?}"
        );
    }
    let format = manifest::builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "rust")
        .unwrap()
        .static_checks
        .iter()
        .find(|check| check.format)
        .unwrap();
    assert_eq!(
        nearest_command(&top, format, &files(&["crates/one/src/lib.rs"])),
        None
    );
}

#[cfg(unix)]
#[test]
fn nearest_command_falls_back_when_the_package_folder_is_a_link() {
    let top = workspace("nearest-link");
    std::os::unix::fs::symlink(top.join("crates/one"), top.join("crates/linked")).unwrap();
    assert_eq!(
        nearest_command(&top, clippy(), &files(&["crates/linked/src/lib.rs"])),
        None
    );
}
