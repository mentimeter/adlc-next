//! The install folder on `PATH`: `setup` adds the folder of the running binary to the person's
//! shell startup file when `PATH` does not find `adlc-next` there. New terminals then find it.
//!
//! - zsh: `.zshenv` in `ZDOTDIR` or the home folder. Every zsh reads it, also the shell of an
//!   agent tool that is not interactive.
//! - bash: on macOS the first of `.bash_profile`, `.bash_login` and `.profile` that exists, else
//!   `.bash_profile`; elsewhere `.bashrc`. A shell that is neither interactive nor a login shell
//!   reads neither.
//! - fish: `fish/conf.d/adlc-next.fish` in `XDG_CONFIG_HOME` or `~/.config`. Every fish reads it.
//! - sh, dash, ksh and mksh: `.profile` in the home folder. Only a login shell reads it.
//!
//! The adapters do not need the line: they call the absolute path in `binary.json`.
//! It never fails `setup`. When it cannot write, it prints the line to add.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The comment above the line, so that a person sees where the line came from.
const MARKER: &str = "# Added by adlc-next setup: the folder of the adlc-next binary.";

/// The machine that [`add`] reads.
pub(crate) struct Machine<'a> {
    /// The running binary, with symbolic links resolved.
    pub exe: PathBuf,
    pub env: &'a dyn Fn(&str) -> Option<OsString>,
    pub macos: bool,
}

/// What [`add`] did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// `PATH` finds the running binary by name.
    OnPath,
    /// `PATH` holds the folder of the running binary, but finds this other `adlc-next` first.
    Shadowed { dir: PathBuf, other: PathBuf },
    /// The binary is a Cargo build in this target folder.
    CargoBuild(PathBuf),
    /// npm installed the binary and puts its own `adlc-next` on `PATH`.
    Npm,
    /// Setup added the line to this file. New shells then find this binary before the other
    /// `adlc-next` that `PATH` finds now, if any.
    Added {
        dir: PathBuf,
        file: PathBuf,
        overrides: Option<PathBuf>,
    },
    /// This file adds the folder already.
    AlreadyAdded { dir: PathBuf, file: PathBuf },
    /// Setup changed no file: why, and the line to add, when a shell line can hold the folder.
    Manual {
        dir: PathBuf,
        why: String,
        line: Option<String>,
    },
}

impl Outcome {
    pub(crate) fn line(&self) -> String {
        match self {
            Outcome::OnPath => "path: ok (PATH finds adlc-next)".into(),
            Outcome::Shadowed { dir, other } => format!(
                "path: not changed, but PATH finds {} first. Remove it, or put {} first on PATH",
                other.display(),
                dir.display()
            ),
            Outcome::CargoBuild(target) => format!(
                "path: not changed, because this adlc-next is a Cargo build in {}. Install it, then run its setup",
                target.display()
            ),
            Outcome::Npm => {
                "path: not changed, because npm installed this adlc-next and puts it on PATH".into()
            }
            Outcome::Added {
                dir,
                file,
                overrides,
            } => {
                let mut line = format!(
                    "path: added {} to PATH in {}. Open a new terminal, so that it finds adlc-next",
                    dir.display(),
                    file.display()
                );
                if let Some(other) = overrides {
                    line.push_str(&format!(
                        ". New shells run this adlc-next, not {}",
                        other.display()
                    ));
                }
                line
            }
            Outcome::AlreadyAdded { dir, file } => format!(
                "path: {} adds {} to PATH already. Open a new shell, so that it finds adlc-next",
                file.display(),
                dir.display()
            ),
            Outcome::Manual { dir, why, line } => match line {
                Some(line) => format!(
                    "path: {} is not on PATH, and setup changed no file ({why}). For a POSIX shell, add this line to its startup file: {line}",
                    dir.display()
                ),
                None => format!(
                    "path: {} is not on PATH, and setup changed no file ({why}). Add the folder to PATH in your shell settings",
                    dir.display()
                ),
            },
        }
    }
}

/// Adds the folder of the running binary to `PATH` for new shells, and prints what it did.
/// It never fails: a problem becomes a line that says what to add.
pub(crate) fn add_to_path(out: &mut impl Write) -> io::Result<()> {
    if cfg!(windows) {
        return Ok(());
    }
    let Ok(exe) = crate::doctor::running_binary() else {
        return writeln!(
            out,
            "path: not changed, because the running binary cannot be found. Add its folder to PATH"
        );
    };
    let env = |name: &str| std::env::var_os(name);
    let outcome = add(&Machine {
        exe,
        env: &env,
        macos: cfg!(target_os = "macos"),
    });
    writeln!(out, "{}", outcome.line())
}

/// Adds the folder of `machine.exe` to the startup file of the shell that `SHELL` names.
pub(crate) fn add(machine: &Machine) -> Outcome {
    let env = |name: &str| (machine.env)(name).filter(|value| !value.is_empty());
    let exe = machine.exe.as_path();
    let Some(dir) = exe.parent().map(Path::to_path_buf) else {
        return Outcome::OnPath;
    };
    if let Some(target) = cargo_target(exe) {
        return Outcome::CargoBuild(target);
    }
    if crate::uninstall_binary::npm_package(exe).is_some() {
        return Outcome::Npm;
    }
    let path = env("PATH");
    let found = crate::doctor::check_binary(path.clone(), exe);
    if matches!(found, crate::doctor::BinaryCheck::Found(_)) {
        return Outcome::OnPath;
    }
    if path.is_some_and(|path| std::env::split_paths(&path).any(|entry| same_dir(&entry, &dir))) {
        return match &found {
            crate::doctor::BinaryCheck::Different(other) => Outcome::Shadowed {
                dir,
                other: other.clone(),
            },
            _ => Outcome::OnPath,
        };
    }
    let manual = |why: String, line: Option<String>| Outcome::Manual {
        dir: dir.clone(),
        why,
        line,
    };
    let Some(home) = env("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
    else {
        return manual("HOME is not set".into(), posix_line(&dir, None));
    };
    let under = |variable: &str, fallback: &str| {
        env(variable)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(fallback))
    };
    let shell = env("SHELL").and_then(|shell| {
        Path::new(&shell)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    });
    let (file, line) = match shell.as_deref() {
        Some("zsh") => (
            under("ZDOTDIR", "").join(".zshenv"),
            posix_line(&dir, Some(&home)),
        ),
        Some("bash") => (
            if machine.macos {
                // A login bash reads only the first of these that exists.
                [".bash_profile", ".bash_login", ".profile"]
                    .into_iter()
                    .map(|name| home.join(name))
                    .find(|file| file.symlink_metadata().is_ok())
                    .unwrap_or_else(|| home.join(".bash_profile"))
            } else {
                home.join(".bashrc")
            },
            posix_line(&dir, Some(&home)),
        ),
        Some("fish") => (
            under("XDG_CONFIG_HOME", ".config").join("fish/conf.d/adlc-next.fish"),
            fish_line(&dir, &home),
        ),
        Some("sh" | "dash" | "ksh" | "mksh") => {
            (home.join(".profile"), posix_line(&dir, Some(&home)))
        }
        Some(other) => {
            return manual(
                format!("setup does not know the startup file of {other}"),
                posix_line(&dir, None),
            );
        }
        None => return manual("SHELL is not set".into(), posix_line(&dir, None)),
    };
    let Some(line) = line else {
        return manual(
            "the folder name holds a character that a shell line cannot hold safely".into(),
            None,
        );
    };
    match std::fs::symlink_metadata(&file) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return manual(format!("{} is a symbolic link", file.display()), Some(line));
        }
        Ok(meta) if !meta.is_file() => {
            return manual(format!("{} is not a file", file.display()), Some(line));
        }
        _ => {}
    }
    let old = match std::fs::read(&file) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return manual(
                format!("cannot read {}: {error}", file.display()),
                Some(line),
            );
        }
    };
    if adds(&old, &dir, &home) {
        return Outcome::AlreadyAdded { dir, file };
    }
    let separator = if old.is_empty() || old.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    match append(&file, &format!("{separator}\n{MARKER}\n{line}\n")) {
        Ok(()) => Outcome::Added {
            dir,
            file,
            overrides: match found {
                crate::doctor::BinaryCheck::Different(other) => Some(other),
                _ => None,
            },
        },
        Err(error) => manual(
            format!("cannot write {}: {error}", file.display()),
            Some(line),
        ),
    }
}

/// The Cargo target folder that holds `exe`: a folder one to three levels above the binary's
/// folder that holds the `CACHEDIR.TAG` file of Cargo, or that is named `target` and has a
/// `Cargo.toml` beside it. Cargo puts a binary in `<profile>/`, `<triple>/<profile>/` or a
/// `deps/` folder below one of them.
fn cargo_target(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .skip(2)
        .take(3)
        .find(|dir| {
            std::fs::read_to_string(dir.join("CACHEDIR.TAG")).is_ok_and(|tag| tag.contains("cargo"))
                || (dir.file_name().is_some_and(|name| name == "target")
                    && dir.with_file_name("Cargo.toml").is_file())
        })
        .map(Path::to_path_buf)
}

fn same_dir(entry: &Path, dir: &Path) -> bool {
    entry == dir
        || entry
            .canonicalize()
            .is_ok_and(|entry| dir.canonicalize().is_ok_and(|dir| entry == dir))
}

/// The folder as shell text: `$HOME/…` below `home`, else the absolute path. `None` when the
/// text holds a character that is special inside double quotes, the `PATH` separator `:`, or a
/// control character.
fn shell_text(dir: &Path, home: Option<&Path>) -> Option<String> {
    let text = dir.to_str()?;
    if text
        .chars()
        .any(|c| matches!(c, '"' | '$' | '`' | '\\' | ':') || c.is_control())
    {
        return None;
    }
    if let Some(rest) = home
        .and_then(|home| dir.strip_prefix(home).ok())
        .and_then(Path::to_str)
        .filter(|rest| !rest.is_empty())
    {
        return Some(format!("$HOME/{rest}"));
    }
    Some(text.to_string())
}

/// One line for sh, bash and zsh. It adds the folder only when `PATH` does not hold it, so a
/// nested shell does not add it twice.
fn posix_line(dir: &Path, home: Option<&Path>) -> Option<String> {
    let dir = shell_text(dir, home)?;
    Some(format!(
        r#"case ":$PATH:" in *":{dir}:"*) ;; *) export PATH="{dir}:$PATH" ;; esac"#
    ))
}

fn fish_line(dir: &Path, home: &Path) -> Option<String> {
    let dir = shell_text(dir, Some(home))?;
    Some(format!(
        r#"contains -- "{dir}" $PATH; or set -gx PATH "{dir}" $PATH"#
    ))
}

/// Whether `text` has a line that sets `PATH` with `dir`, as an absolute path or below `$HOME`
/// or `~`.
fn adds(text: &str, dir: &Path, home: &Path) -> bool {
    let mut forms: Vec<String> = dir.to_str().map(str::to_string).into_iter().collect();
    if let Some(rest) = dir.strip_prefix(home).ok().and_then(Path::to_str) {
        forms.extend([
            format!("$HOME/{rest}"),
            format!("${{HOME}}/{rest}"),
            format!("~/{rest}"),
        ]);
    }
    text.lines()
        .filter(|line| line.contains("PATH") || line.contains("path"))
        .filter(|line| !line.trim_start().starts_with('#'))
        .any(|line| {
            forms.iter().any(|form| {
                line.match_indices(form.as_str()).any(|(at, _)| {
                    line[at + form.len()..]
                        .chars()
                        .next()
                        .is_none_or(|next| !(next.is_alphanumeric() || "/._-".contains(next)))
                })
            })
        })
}

/// Appends `text` to `file`, made with its folder when missing. It does not follow a
/// symbolic link.
fn append(file: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(file)?.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// What setup leaves when it writes no file.
    #[derive(Debug, PartialEq, Eq, Clone, Copy)]
    enum Kept {
        OnPath,
        Shadowed,
        Already,
        Cargo,
        Manual,
    }

    struct Row {
        name: &'static str,
        shell: Option<&'static str>,
        macos: bool,
        /// Startup files before setup, below the home folder. A name that ends in `/` is a folder.
        before: &'static [(&'static str, &'static str)],
        /// A startup file, below the home folder, that is a symbolic link to a file outside it.
        link: Option<&'static str>,
        /// A folder, below the home folder, that setup cannot write in.
        locked: Option<&'static str>,
        /// Extra environment, with `{home}`, `{bin}` and `{other}` expanded. `{other}` is a
        /// folder with another `adlc-next`.
        env: &'static [(&'static str, &'static str)],
        /// The install folder below the home folder.
        bin: &'static str,
        /// The startup file that setup writes once, below the home folder, or what it keeps.
        result: Result<&'static str, Kept>,
    }

    const ROW: Row = Row {
        name: "",
        shell: Some("/bin/zsh"),
        macos: false,
        before: &[],
        link: None,
        locked: None,
        env: &[],
        bin: ".local/bin",
        result: Ok(".zshenv"),
    };

    const ROWS: &[Row] = &[
        Row {
            name: "zsh writes .zshenv",
            macos: true,
            before: &[(".zshrc", "alias ll='ls -l'")],
            ..ROW
        },
        Row {
            name: "zsh honours ZDOTDIR",
            shell: Some("/usr/bin/zsh"),
            env: &[("ZDOTDIR", "{home}/.config/zsh")],
            result: Ok(".config/zsh/.zshenv"),
            ..ROW
        },
        Row {
            name: "bash on macOS without a login file writes .bash_profile",
            shell: Some("/bin/bash"),
            macos: true,
            result: Ok(".bash_profile"),
            ..ROW
        },
        Row {
            name: "bash on macOS writes the login file that it reads",
            shell: Some("/bin/bash"),
            macos: true,
            before: &[(".profile", "umask 022\n"), (".bashrc", "set -o vi\n")],
            result: Ok(".profile"),
            ..ROW
        },
        Row {
            name: "bash elsewhere writes .bashrc, after a last line without a newline",
            shell: Some("/bin/bash"),
            before: &[(".bashrc", "set -o vi")],
            result: Ok(".bashrc"),
            ..ROW
        },
        Row {
            name: "fish writes a conf.d file in XDG_CONFIG_HOME",
            shell: Some("/usr/bin/fish"),
            env: &[("XDG_CONFIG_HOME", "{home}/xdg")],
            result: Ok("xdg/fish/conf.d/adlc-next.fish"),
            ..ROW
        },
        Row {
            name: "sh writes .profile",
            shell: Some("/bin/sh"),
            bin: "tools/bin",
            result: Ok(".profile"),
            ..ROW
        },
        Row {
            name: "a cache folder that is not Cargo's is an install",
            before: &[
                (".cache/", ""),
                (
                    ".cache/CACHEDIR.TAG",
                    "Signature: 8a477f597d28d172789f06886806bc55\n",
                ),
            ],
            bin: ".cache/tool/bin",
            ..ROW
        },
        Row {
            name: "a folder on PATH changes nothing",
            env: &[("PATH", "/usr/bin:{bin}")],
            result: Err(Kept::OnPath),
            ..ROW
        },
        Row {
            name: "another adlc-next first on PATH is named",
            env: &[("PATH", "{other}:{bin}")],
            result: Err(Kept::Shadowed),
            ..ROW
        },
        Row {
            name: "a file that adds the folder already changes nothing",
            before: &[(".zshenv", "export PATH=\"$HOME/.local/bin:$PATH\"\n")],
            result: Err(Kept::Already),
            ..ROW
        },
        Row {
            name: "a line for a binary inside the folder does not count",
            before: &[(
                ".zshenv",
                "export PATH=\"$PATH\"; alias t=$HOME/.local/bin/tool\n",
            )],
            ..ROW
        },
        Row {
            name: "a target folder beside Cargo.toml without a tag is a Cargo build",
            before: &[("src/", ""), ("src/Cargo.toml", "[workspace]\n")],
            bin: "src/target/debug",
            result: Err(Kept::Cargo),
            ..ROW
        },
        Row {
            name: "another adlc-next on PATH is named when setup puts this one first",
            env: &[("PATH", "{other}:/usr/bin")],
            ..ROW
        },
        Row {
            name: "a binary under a Cargo target folder changes nothing",
            before: &[
                ("src/", ""),
                ("src/project/", ""),
                ("src/project/target/", ""),
                (
                    "src/project/target/CACHEDIR.TAG",
                    "# This file is a cache directory tag created by cargo.\n",
                ),
            ],
            bin: "src/project/target/release",
            result: Err(Kept::Cargo),
            ..ROW
        },
        Row {
            name: "an unknown shell prints the line",
            shell: Some("/usr/bin/tcsh"),
            result: Err(Kept::Manual),
            ..ROW
        },
        Row {
            name: "no SHELL prints the line",
            shell: None,
            result: Err(Kept::Manual),
            ..ROW
        },
        Row {
            name: "a ZDOTDIR that is a file prints the line",
            before: &[("not-a-folder", "")],
            env: &[("ZDOTDIR", "{home}/not-a-folder")],
            result: Err(Kept::Manual),
            ..ROW
        },
        Row {
            name: "a startup file that is a folder prints the line",
            before: &[(".zshenv/", "")],
            result: Err(Kept::Manual),
            ..ROW
        },
        Row {
            name: "a failed write prints the line",
            env: &[("ZDOTDIR", "{home}/locked")],
            locked: Some("locked"),
            result: Err(Kept::Manual),
            ..ROW
        },
        Row {
            name: "a folder name a shell line cannot hold prints the folder",
            bin: "odd$name/bin",
            result: Err(Kept::Manual),
            ..ROW
        },
        Row {
            name: "a folder name with the PATH separator prints the folder",
            bin: "odd:name/bin",
            result: Err(Kept::Manual),
            ..ROW
        },
        Row {
            name: "a symlinked startup file is not followed",
            link: Some(".zshenv"),
            result: Err(Kept::Manual),
            ..ROW
        },
    ];

    fn files(home: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut found = Vec::new();
        let mut stack = vec![home.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let meta = std::fs::symlink_metadata(&path).unwrap();
                if meta.is_dir() {
                    stack.push(path.clone());
                }
                let bytes = std::fs::read(&path).unwrap_or_default();
                found.push((path, bytes));
            }
        }
        found.sort();
        found
    }

    /// Gives write access back to a folder when the row ends, also after a failed assertion.
    struct Unlock(PathBuf);

    impl Drop for Unlock {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }

    fn executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\necho found\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // The rows run `sh`, make symbolic links and take write access away.
    #[cfg(unix)]
    #[test]
    fn setup_adds_the_install_folder_once_or_prints_the_line() {
        use std::os::unix::fs::PermissionsExt;
        let permissions_hold = !adlc_conformance::test_env::skip_when_permissions_are_ignored(
            "the failed-write row of setup_adds_the_install_folder_once_or_prints_the_line",
        );
        for row in ROWS {
            if row.locked.is_some() && !permissions_hold {
                continue;
            }
            let scratch = crate::testutil::temp_dir("shell-profile");
            let home = scratch.path.join("home");
            let bin = home.join(row.bin);
            let other = scratch.path.join("other");
            let exe = bin.join("adlc-next");
            executable(&exe);
            executable(&other.join("adlc-next"));
            for (name, text) in row.before {
                match name.strip_suffix('/') {
                    Some(dir) => std::fs::create_dir_all(home.join(dir)).unwrap(),
                    None => std::fs::write(home.join(name), text).unwrap(),
                }
            }
            let outside = scratch.path.join("dotfiles");
            if let Some(name) = row.link {
                std::fs::write(&outside, "# kept\n").unwrap();
                std::os::unix::fs::symlink(&outside, home.join(name)).unwrap();
            }
            let _unlock = row.locked.map(|name| Unlock(home.join(name)));
            if let Some(name) = row.locked {
                std::fs::create_dir_all(home.join(name)).unwrap();
                std::fs::set_permissions(home.join(name), std::fs::Permissions::from_mode(0o555))
                    .unwrap();
            }
            let expand = |value: &str| {
                value
                    .replace("{home}", home.to_str().unwrap())
                    .replace("{bin}", bin.to_str().unwrap())
                    .replace("{other}", other.to_str().unwrap())
            };
            let mut env: HashMap<&str, String> = HashMap::from([
                ("HOME", expand("{home}")),
                ("PATH", "/usr/bin:/bin".to_string()),
            ]);
            if let Some(shell) = row.shell {
                env.insert("SHELL", shell.to_string());
            }
            for (name, value) in row.env {
                env.insert(name, expand(value));
            }
            let lookup = |name: &str| env.get(name).map(OsString::from);
            let machine = Machine {
                exe: exe.clone(),
                env: &lookup,
                macos: row.macos,
            };
            let before = files(&home);
            let outcome = add(&machine);
            let line = outcome.line();
            match (row.result, &outcome) {
                (
                    Ok(name),
                    Outcome::Added {
                        file, overrides, ..
                    },
                ) => {
                    let file = file.clone();
                    let names_other = row.env.iter().any(|(_, value)| value.contains("{other}"));
                    assert_eq!(
                        overrides.as_deref(),
                        names_other.then(|| other.join("adlc-next")).as_deref(),
                        "{}",
                        row.name
                    );
                    assert_eq!(file, home.join(name), "{}", row.name);
                    assert!(
                        line.contains(&file.display().to_string()),
                        "{}: {line}",
                        row.name
                    );
                    let text = std::fs::read_to_string(&file).unwrap();
                    let old = row
                        .before
                        .iter()
                        .find(|(before, _)| *before == name)
                        .map_or("", |(_, text)| text);
                    assert!(text.starts_with(old), "{}: {text}", row.name);
                    let added: Vec<&str> = text[old.len()..]
                        .lines()
                        .filter(|line| !line.is_empty() && !line.starts_with('#'))
                        .collect();
                    assert_eq!(added.len(), 1, "{}: {text}", row.name);
                    // Every other file stays as it was.
                    let after = files(&home);
                    let unchanged = |list: &[(PathBuf, Vec<u8>)]| -> Vec<(PathBuf, Vec<u8>)> {
                        list.iter()
                            .filter(|(path, _)| !file.starts_with(path))
                            .cloned()
                            .collect()
                    };
                    assert_eq!(unchanged(&after), unchanged(&before), "{}", row.name);
                    // A second setup changes nothing.
                    assert!(
                        matches!(add(&machine), Outcome::AlreadyAdded { .. }),
                        "{}",
                        row.name
                    );
                    assert_eq!(files(&home), after, "{}", row.name);
                    // A POSIX shell that reads the file finds adlc-next by name.
                    if !name.ends_with(".fish") {
                        let output = std::process::Command::new("sh")
                            .args(["-c", ". \"$1\" && adlc-next", "sh"])
                            .arg(&file)
                            .env_clear()
                            .env("HOME", &home)
                            .env("PATH", "/usr/bin:/bin")
                            .output()
                            .unwrap();
                        assert_eq!(
                            String::from_utf8_lossy(&output.stdout),
                            "found\n",
                            "{}: {output:?}",
                            row.name
                        );
                    }
                }
                (Err(kept), outcome) => {
                    let found = match outcome {
                        Outcome::OnPath => Some(Kept::OnPath),
                        Outcome::Shadowed { .. } => Some(Kept::Shadowed),
                        Outcome::AlreadyAdded { .. } => Some(Kept::Already),
                        Outcome::CargoBuild(_) => Some(Kept::Cargo),
                        Outcome::Manual { .. } => Some(Kept::Manual),
                        _ => None,
                    };
                    assert_eq!(found, Some(kept), "{}: {line}", row.name);
                    assert_eq!(files(&home), before, "{}: {line}", row.name);
                    if row.link.is_some() {
                        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "# kept\n");
                    }
                }
                (_, outcome) => panic!("{}: {outcome:?}", row.name),
            }
        }
    }
}
