//! Offer to remove the executable after the integration has been uninstalled.

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

/// Ask before removing the running executable. Non-interactive runs leave it in place.
pub fn offer(out: &mut impl Write) -> io::Result<()> {
    let path = match std::env::current_exe().and_then(|path| path.canonicalize()) {
        Ok(path) => path,
        Err(error) => {
            return Err(io::Error::other(format!(
                "Cannot locate the running adlc-next: {error}. The binary was kept; remove it using the package manager that installed it."
            )));
        }
    };

    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        writeln!(
            out,
            "No terminal available. The adlc-next binary was kept at {}.",
            path.display()
        )?;
        return instructions(out, &path);
    }

    let original = std::fs::symlink_metadata(&path).map_err(|error| {
        io::Error::other(format!(
            "Cannot check {}: {error}. The binary was kept; check the path and remove it manually if appropriate.",
            path.display()
        ))
    })?;

    confirm(&mut io::stdin().lock(), out, &path, |out, path| {
        remove(out, path, &original)
    })
}

fn confirm<W: Write>(
    input: &mut impl BufRead,
    out: &mut W,
    path: &Path,
    remove: impl FnOnce(&mut W, &Path) -> io::Result<()>,
) -> io::Result<()> {
    loop {
        write!(
            out,
            "Remove the adlc-next binary at {}? [y/N] ",
            path.display()
        )?;
        out.flush()?;
        let mut answer = String::new();
        let count = input.read_line(&mut answer).map_err(|error| {
            io::Error::other(format!("Cannot read the answer: {error}. The binary was kept; remove it manually if needed."))
        })?;
        if count == 0 {
            writeln!(out)?;
            writeln!(out, "The adlc-next binary was kept.")?;
            return Ok(());
        }
        match answer.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => return remove(out, path),
            "" | "n" | "no" => {
                writeln!(out, "The adlc-next binary was kept.")?;
                return Ok(());
            }
            _ => writeln!(out, "Answer y or n.")?,
        }
    }
}

// Match update's platform-package layout, not just any executable in node_modules.
fn npm_package(path: &Path) -> Option<&Path> {
    let bin = path.parent()?;
    let package = bin.parent()?;
    (bin.file_name()? == "bin"
        && package
            .file_name()?
            .to_string_lossy()
            .starts_with("adlc-next-")
        && package.parent()?.file_name()? == "@mentimeter")
        .then_some(package)
}

// A package at the global root may also be independently installed. Only a
// platform package nested inside the main package is safe to remove with it.
#[cfg(unix)]
fn npm_nested_main(package: &Path) -> Option<&Path> {
    let modules = package.parent()?.parent()?;
    let main = modules.parent()?;
    let scope = main.parent()?;
    (modules.file_name()? == "node_modules"
        && main.file_name()? == "adlc-next"
        && scope.file_name()? == "@mentimeter"
        && scope.parent()?.file_name()? == "node_modules")
        .then_some(main)
}

#[cfg(unix)]
fn npm_owns_binary(main_package: &Path, package: &Path, binary: &Path) -> bool {
    let Some(platform) = package.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let name = format!("@mentimeter/{platform}");
    let manifest = std::fs::read(main_package.join("package.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let Some(manifest) = manifest else {
        return false;
    };
    if manifest["name"] != "@mentimeter/adlc-next"
        || !["dependencies", "optionalDependencies"]
            .iter()
            .any(|key| manifest[*key][&name].is_string())
    {
        return false;
    }
    let output = std::process::Command::new("node")
        .args([
            "-e",
            "process.stdout.write(require.resolve(process.argv[2] + '/bin/adlc-next', { paths: [process.argv[1]] }))",
        ])
        .arg(main_package)
        .arg(name)
        .stdin(std::process::Stdio::null())
        .output();
    output
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|resolved| PathBuf::from(resolved).canonicalize().ok())
        .is_some_and(|resolved| resolved == binary)
}

fn cargo_root(path: &Path) -> Option<PathBuf> {
    let configured = std::env::var_os("CARGO_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let default = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".cargo"));
    cargo_root_with(path, configured, default)
}

fn cargo_root_with(
    path: &Path,
    configured: Option<PathBuf>,
    default: Option<PathBuf>,
) -> Option<PathBuf> {
    let bin = path.parent()?;
    // A Cargo bin directory may itself be a symlink. Recognize it even if its
    // canonical target is elsewhere, then refuse automatic removal below.
    for root in configured.into_iter().chain(default) {
        if root.join("bin").canonicalize().ok().as_deref() == Some(bin) {
            return Some(root);
        }
    }
    if bin.file_name()? != "bin" {
        return None;
    }
    let root = bin.parent()?;
    (root.join(".crates.toml").exists() || root.join(".crates2.json").exists())
        .then(|| root.to_path_buf())
}

fn instructions(out: &mut impl Write, path: &Path) -> io::Result<()> {
    if npm_package(path).is_some() {
        writeln!(
            out,
            "For a global npm install, run npm uninstall -g @mentimeter/adlc-next. For a local install, remove @mentimeter/adlc-next with the project's package manager."
        )
    } else if let Some(root) = cargo_root(path) {
        writeln!(
            out,
            "If Cargo installed it, run cargo uninstall adlc-core with --root set to {}. Otherwise check how it was installed before removing {}.",
            root.display(),
            path.display()
        )
    } else {
        writeln!(
            out,
            "Remove it with the package manager that installed it, or, after checking ownership and the installation method, manually remove {}.",
            path.display()
        )
    }
}

#[cfg(not(unix))]
fn remove(out: &mut impl Write, path: &Path, _original: &std::fs::Metadata) -> io::Result<()> {
    writeln!(
        out,
        "The running binary cannot remove itself on this platform. It was kept at {}.",
        path.display()
    )?;
    instructions(out, path)
}

#[cfg(unix)]
fn remove(out: &mut impl Write, path: &Path, original: &std::fs::Metadata) -> io::Result<()> {
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    use std::process::{Command, Stdio};

    // `current_exe` normally resolves links. Never treat its result alone as proof
    // that the name used to launch a standalone binary was not a symlink.
    let uid = match Command::new("/usr/bin/id")
        .arg("-u")
        .stdin(Stdio::null())
        .output()
    {
        Ok(result) if result.status.success() => String::from_utf8(result.stdout)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok()),
        _ => None,
    };
    let Some(uid) = uid else {
        writeln!(out, "Cannot verify the owner of the binary. It was kept.")?;
        return instructions(out, path);
    };
    let owned = |p: &Path| {
        fs::symlink_metadata(p).is_ok_and(|m| !m.file_type().is_symlink() && m.uid() == uid)
    };
    let current = fs::symlink_metadata(path);
    let unchanged = current.as_ref().is_ok_and(|m| {
        m.is_file() && m.uid() == uid && m.dev() == original.dev() && m.ino() == original.ino()
    });
    #[cfg(target_os = "linux")]
    let running_matches = current.as_ref().is_ok_and(|m| {
        fs::metadata("/proc/self/exe")
            .is_ok_and(|running| running.dev() == m.dev() && running.ino() == m.ino())
    });
    #[cfg(not(target_os = "linux"))]
    let running_matches = true;
    if !unchanged || !running_matches {
        writeln!(
            out,
            "The executable has changed, is not owned by the current user, or cannot be verified. It was kept."
        )?;
        return instructions(out, path);
    }

    if let Some(package) = npm_package(path) {
        let Some(main_package) = npm_nested_main(package) else {
            writeln!(
                out,
                "Cannot confirm that the global npm package owns this binary. It was kept."
            )?;
            return instructions(out, path);
        };
        let scope = package.parent().expect("npm package has a scope");
        let nested_modules = scope.parent().expect("npm scope has a parent");
        let main_scope = main_package.parent().expect("main package has a scope");
        let global_modules = main_scope.parent().expect("main scope has a parent");
        let root = Command::new("npm")
            .args(["root", "-g"])
            .stdin(Stdio::null())
            .output();
        let root = root
            .ok()
            .filter(|result| result.status.success())
            .and_then(|result| {
                String::from_utf8(result.stdout)
                    .ok()
                    .and_then(|s| PathBuf::from(s.trim()).canonicalize().ok())
            });
        if root.as_deref() != Some(global_modules)
            || !owned(global_modules)
            || !owned(main_scope)
            || !owned(main_package)
            || !owned(nested_modules)
            || !owned(scope)
            || !owned(package)
            || !main_package.is_dir()
            || !npm_owns_binary(main_package, package, path)
        {
            writeln!(
                out,
                "Cannot confirm a global npm installation owned by the current user. The binary was kept."
            )?;
            return instructions(out, path);
        }
        writeln!(
            out,
            "Removing the global npm package @mentimeter/adlc-next."
        )?;
        out.flush()?;
        let result = Command::new("npm")
            .args(["uninstall", "-g", "@mentimeter/adlc-next"])
            .stdin(Stdio::null())
            .output();
        return command_result(out, result, "npm uninstall -g @mentimeter/adlc-next", path);
    }

    if let Some(root) = cargo_root(path) {
        let bin = root.join("bin");
        if !owned(&root) || !owned(&bin) || !owned(&root.join(".crates.toml")) {
            writeln!(
                out,
                "Cannot verify the Cargo installation and its ownership. The binary was kept."
            )?;
            return instructions(out, path);
        }
        let list = Command::new("cargo")
            .args(["install", "--list", "--root"])
            .arg(&root)
            .stdin(Stdio::null())
            .output();
        let confirmed = list
            .ok()
            .filter(|result| result.status.success())
            .and_then(|result| String::from_utf8(result.stdout).ok())
            .is_some_and(|text| {
                let mut matching = false;
                let mut packages = 0;
                let mut bins = Vec::new();
                for line in text.lines() {
                    if !line.starts_with(char::is_whitespace) {
                        matching = line.starts_with("adlc-core ") && line.ends_with(':');
                        if matching {
                            packages += 1;
                        }
                    } else if matching {
                        bins.push(line.trim());
                    }
                }
                packages == 1 && bins == ["adlc-next"]
            });
        if !confirmed {
            writeln!(
                out,
                "Cargo did not confirm that adlc-core owns only this binary. The binary was kept."
            )?;
            return instructions(out, path);
        }
        writeln!(
            out,
            "Removing the Cargo package adlc-core from {}.",
            root.display()
        )?;
        out.flush()?;
        let result = Command::new("cargo")
            .arg("uninstall")
            .arg("--root")
            .arg(&root)
            .arg("adlc-core")
            .stdin(Stdio::null())
            .output();
        return command_result(
            out,
            result,
            &format!(
                "cargo uninstall adlc-core with --root set to {}",
                root.display()
            ),
            path,
        );
    }

    // Locations used by package managers are not safe to unlink directly, even
    // if the exact manager cannot be identified from the executable's path.
    let managed = path.components().any(|part| {
        matches!(
            part.as_os_str().to_str(),
            Some(
                "node_modules"
                    | ".pnpm"
                    | ".yarn"
                    | ".nix-profile"
                    | "Cellar"
                    | "nix"
                    | "homebrew"
                    | ".asdf"
                    | ".mise"
                    | ".volta"
                    | "pnpm"
            )
        )
    }) || path.starts_with("/usr")
        || path.starts_with("/opt");
    if managed
        || !direct_invocation(path)
        || path.file_name().is_none_or(|name| name != "adlc-next")
    {
        writeln!(
            out,
            "Cannot safely identify a directly installed binary. It was kept."
        )?;
        return instructions(out, path);
    }
    let Some(parent) = path.parent() else {
        writeln!(out, "Cannot verify the binary's directory. It was kept.")?;
        return instructions(out, path);
    };
    // Untrusted writable ancestors could replace a path between checking and unlinking.
    let safe_dirs = parent.ancestors().all(|dir| {
        fs::symlink_metadata(dir)
            .is_ok_and(|m| m.is_dir() && (m.uid() == uid || m.uid() == 0) && m.mode() & 0o022 == 0)
    });
    if !owned(parent) || !safe_dirs {
        writeln!(
            out,
            "The binary's directory or an ancestor is not safely owned or is writable by others. The binary was kept."
        )?;
        return instructions(out, path);
    }
    let meta = fs::symlink_metadata(path).map_err(|error| {
        io::Error::other(format!(
            "Cannot check {}: {error}. Check the path and remove it manually if appropriate.",
            path.display()
        ))
    })?;
    #[cfg(target_os = "linux")]
    let running_matches = fs::metadata("/proc/self/exe")
        .is_ok_and(|running| running.dev() == meta.dev() && running.ino() == meta.ino());
    #[cfg(not(target_os = "linux"))]
    let running_matches = true;
    if !meta.is_file()
        || meta.uid() != uid
        || meta.dev() != original.dev()
        || meta.ino() != original.ino()
        || !running_matches
    {
        writeln!(
            out,
            "The executable has changed or cannot be verified. The binary was kept."
        )?;
        return instructions(out, path);
    }
    fs::remove_file(path).map_err(|error| io::Error::other(format!(
        "Cannot remove {}: {error}. Check its ownership and permissions, then remove it manually if appropriate.", path.display()
    )))?;
    writeln!(out, "Removed the adlc-next binary at {}.", path.display())
}

#[cfg(unix)]
fn command_result(
    out: &mut impl Write,
    result: io::Result<std::process::Output>,
    command: &str,
    path: &Path,
) -> io::Result<()> {
    match result {
        Ok(output) if output.status.success() => match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => writeln!(
                out,
                "Uninstalled with {command}; the binary was at {}.",
                path.display()
            ),
            Ok(_) => writeln!(
                out,
                "{command} succeeded, but the binary still exists at {}. Check the installation and remove it with its package manager if appropriate.",
                path.display()
            ),
            Err(error) => writeln!(
                out,
                "{command} succeeded, but cannot verify {}: {error}. Check the installation manually.",
                path.display()
            ),
        },
        Ok(output) => Err(io::Error::other(format!(
            "{command} failed ({}): {}. The installation may be partially changed; inspect it and run {command} manually.",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
        Err(error) => Err(io::Error::other(format!(
            "Cannot run {command}: {error}. The binary was kept; install the package manager or remove it manually."
        ))),
    }
}

#[cfg(unix)]
fn direct_invocation(path: &Path) -> bool {
    let Some(name) = std::env::args_os().next() else {
        return false;
    };
    let name = PathBuf::from(name);
    let candidate = if name.components().count() > 1 || name.is_absolute() {
        name
    } else {
        let Some(found) = std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join(&name))
                .find(|p| p.exists())
        }) else {
            return false;
        };
        found
    };
    let Ok(cwd) = std::env::current_dir() else {
        return false;
    };
    invocation_matches(path, &candidate, &cwd)
}

#[cfg(unix)]
fn invocation_matches(path: &Path, candidate: &Path, cwd: &Path) -> bool {
    use std::path::Component;
    let absolute = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        cwd.join(candidate)
    };
    let mut normalized = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::ParentDir => {
                if !normalized.pop() {
                    return false;
                }
            }
            Component::CurDir => {}
            _ => normalized.push(part.as_os_str()),
        }
    }
    // Comparing the lexical name, not its canonical form, rejects symlinks in
    // the name and in every directory component.
    normalized == path
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "adlc-uninstall-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn confirmation_only_removes_on_yes() {
        for (answer, should_remove, retries) in [
            ("y\n", true, 0),
            (" YeS \n", true, 0),
            ("n\n", false, 0),
            ("NO\n", false, 0),
            ("\n", false, 0),
            ("", false, 0),
            ("maybe\nyes\n", true, 1),
            ("sure\nno\n", false, 1),
        ] {
            let fixture = Fixture::new();
            let binary = fixture.0.join("adlc-next");
            fs::write(&binary, b"isolated fixture").unwrap();
            let mut output = Vec::new();
            confirm(&mut answer.as_bytes(), &mut output, &binary, |_, path| {
                fs::remove_file(path)
            })
            .unwrap();
            assert_eq!(!binary.exists(), should_remove, "{answer:?}");
            let output = String::from_utf8(output).unwrap();
            assert_eq!(
                output.matches("Answer y or n.").count(),
                retries,
                "{answer:?}"
            );
            if !should_remove {
                assert!(output.contains("binary was kept"));
            }
        }
    }

    #[test]
    fn detects_npm_platform_package_layout() {
        let path = Path::new("/some/node_modules/@mentimeter/adlc-next-linux-x64/bin/adlc-next");
        assert_eq!(npm_package(path), path.parent().and_then(Path::parent));
        assert!(
            npm_package(Path::new(
                "/some/node_modules/@other/adlc-next-linux-x64/bin/adlc-next"
            ))
            .is_none()
        );
        assert!(
            npm_package(Path::new(
                "/some/node_modules/@mentimeter/adlc-next/bin/adlc-next"
            ))
            .is_none()
        );
        assert!(npm_package(Path::new("/some/bin/adlc-next")).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn npm_only_automatically_removes_a_nested_platform_package() {
        let nested = Path::new(
            "/global/node_modules/@mentimeter/adlc-next/node_modules/@mentimeter/adlc-next-linux-x64",
        );
        assert_eq!(
            npm_nested_main(nested),
            Some(Path::new("/global/node_modules/@mentimeter/adlc-next"))
        );
        let independent = Path::new("/global/node_modules/@mentimeter/adlc-next-linux-x64");
        assert!(npm_nested_main(independent).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn npm_binary_must_be_the_main_packages_resolved_dependency() {
        if std::process::Command::new("node")
            .arg("--version")
            .output()
            .is_err()
        {
            if std::env::var_os("CI").is_some() {
                panic!("Install Node to test npm uninstall detection");
            }
            eprintln!("skipped: node not found (npm uninstall detection)");
            return;
        }
        let fixture = Fixture::new();
        let scope = fixture.0.join("node_modules/@mentimeter");
        let main = scope.join("adlc-next");
        let platform = scope.join("adlc-next-linux-x64");
        let binary = platform.join("bin/adlc-next");
        let nested = main.join("node_modules/@mentimeter/adlc-next-linux-x64/bin/adlc-next");
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::create_dir_all(nested.parent().unwrap()).unwrap();
        fs::write(&binary, "global binary").unwrap();
        fs::write(&nested, "nested binary").unwrap();
        fs::write(
            main.join("package.json"),
            serde_json::json!({
                "name": "@mentimeter/adlc-next",
                "optionalDependencies": { "@mentimeter/adlc-next-linux-x64": "1.0.0" }
            })
            .to_string(),
        )
        .unwrap();
        let binary = binary.canonicalize().unwrap();
        assert!(!npm_owns_binary(&main, &platform, &binary));
        fs::remove_file(nested).unwrap();
        assert!(npm_owns_binary(&main, &platform, &binary));
        fs::write(
            main.join("package.json"),
            r#"{"name":"@mentimeter/adlc-next"}"#,
        )
        .unwrap();
        assert!(!npm_owns_binary(&main, &platform, &binary));
    }

    #[test]
    fn detects_cargo_home_and_custom_install_roots() {
        let fixture = Fixture::new();
        let root = fixture.0.join("cargo");
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let path = bin.canonicalize().unwrap().join("adlc-next");
        assert_eq!(
            cargo_root_with(&path, Some(root.clone()), None),
            Some(root.clone())
        );
        assert!(cargo_root_with(&path, None, None).is_none());
        fs::write(root.join(".crates.toml"), "").unwrap();
        assert_eq!(
            cargo_root_with(&path, None, None),
            Some(root.canonicalize().unwrap())
        );
    }

    #[cfg(unix)]
    #[test]
    fn invocation_does_not_follow_symlink_targets() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::new();
        let dir = fixture.0.canonicalize().unwrap();
        let binary = dir.join("adlc-next");
        let link = dir.join("alias");
        fs::write(&binary, b"isolated fixture").unwrap();
        symlink(&binary, &link).unwrap();
        assert!(invocation_matches(&binary, Path::new("./adlc-next"), &dir));
        assert!(!invocation_matches(&binary, &link, &dir));
        assert_eq!(link.canonicalize().unwrap(), binary);
        assert!(binary.exists());
    }
}
