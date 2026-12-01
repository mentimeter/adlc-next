use crate::{Error, GitReader};
use std::path::Path;
use std::process::Command;

fn failure(error: impl std::fmt::Display) -> Error {
    Error::new(
        format!("Cannot compare a flagged path: {error}."),
        "Make the path and indexed blob readable, then retry.",
    )
}

impl GitReader {
    /// Read only the person's system/global line-ending preference, not clone config.
    pub fn checkout_autocrlf(&self) -> Result<bool, Error> {
        read_autocrlf(|| Ok(self.command()))
    }
}

fn read_autocrlf(command: impl Fn() -> Result<Command, Error>) -> Result<bool, Error> {
    let mut value = false;
    for scope in ["--system", "--global"] {
        let mut command = command()?;
        command.env("GIT_CONFIG_NOSYSTEM", "0");
        for key in [
            "HOME",
            "USERPROFILE",
            "XDG_CONFIG_HOME",
            "GIT_CONFIG_SYSTEM",
            "GIT_CONFIG_GLOBAL",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let output = crate::git_output(
            command.args(["config", scope, "--includes", "--get", "core.autocrlf"]),
            &[],
        )
        .map_err(failure)?;
        if output.status.success() {
            value = matches!(
                output.stdout.to_ascii_lowercase().as_slice(),
                b"true\n" | b"yes\n" | b"on\n" | b"1\n" | b"\n"
            );
        }
    }
    Ok(value)
}

impl GitReader {
    /// A byte comparison only; never ask git to convert a checkout file.
    pub fn flagged_matches_index(
        &self,
        top: &Path,
        path: &[u8],
        mode: &str,
        oid: &str,
        autocrlf: bool,
    ) -> Result<bool, Error> {
        compare_index(top, path, mode, oid, autocrlf, self.command())
    }
}

fn compare_index(
    top: &Path,
    path: &[u8],
    mode: &str,
    oid: &str,
    autocrlf: bool,
    mut command: Command,
) -> Result<bool, Error> {
    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(path)
    };
    #[cfg(not(unix))]
    let name = std::ffi::OsStr::new(std::str::from_utf8(path).map_err(failure)?);
    let relative = Path::new(name);
    let normal = |part| matches!(part, std::path::Component::Normal(name) if !name.eq_ignore_ascii_case(".git"));
    if !relative.components().all(normal) {
        return Err(failure("invalid index path; repair the clone"));
    }
    let disk = top.join(relative);
    let metadata = match std::fs::symlink_metadata(&disk) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(failure(e)),
    };
    if mode == "160000" {
        // An uninitialized gitlink folder has no HEAD; callers check its files.
        if !metadata.is_dir() || !disk.join(".git").exists() {
            return Ok(metadata.is_dir());
        }
        let output = crate::git_output(
            command
                .current_dir(&disk)
                .args(["rev-parse", "--verify", "--end-of-options", "HEAD"]),
            &[],
        )
        .map_err(failure)?;
        return Ok(output.status.success() && output.stdout.trim_ascii_end() == oid.as_bytes());
    }
    let content = match mode {
        "100644" | "100755" if metadata.is_file() => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if (metadata.permissions().mode() & 0o100 != 0) != (mode == "100755") {
                    return Ok(false);
                }
            }
            std::fs::read(disk).map_err(failure)?
        }
        "120000" if metadata.is_symlink() => std::fs::read_link(disk)
            .map_err(failure)?
            .as_os_str()
            .as_encoded_bytes()
            .to_vec(),
        "120000" if cfg!(windows) && metadata.is_file() => std::fs::read(disk).map_err(failure)?,
        _ => return Ok(false),
    };
    let output =
        crate::git_output(command.args(["cat-file", "blob", oid]), &[]).map_err(failure)?;
    if !output.status.success() {
        return Err(failure(String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(content == output.stdout
        || (autocrlf && mode != "120000" && crlf_checkout(&output.stdout, &content)))
}

/// Report whether `new` is the `core.autocrlf=true` checkout of blob `old`.
///
/// Git does not convert a blob that already holds a CR, so such a blob never matches a converted file.
pub fn crlf_checkout(old: &[u8], new: &[u8]) -> bool {
    !old.contains(&0)
        && !old.contains(&b'\r')
        && !new.contains(&0)
        && old
            .iter()
            .flat_map(|byte| [b'\r', *byte].into_iter().skip(usize::from(*byte != b'\n')))
            .eq(new.iter().copied())
}

#[cfg(test)]
mod tests {
    use super::crlf_checkout;

    #[test]
    fn crlf_checkout_accepts_only_lf_to_crlf_of_a_blob_without_cr() {
        assert!(crlf_checkout(b"a\nb\n", b"a\r\nb\r\n"));
        assert!(crlf_checkout(b"a\nb", b"a\r\nb"));
        assert!(!crlf_checkout(b"a\nb\r\n", b"a\r\nb\r\n"));
        assert!(!crlf_checkout(b"a\r\n", b"a\r\n"));
        assert!(!crlf_checkout(b"a\rb\n", b"a\rb\r\n"));
        assert!(!crlf_checkout(b"a\nb\n", b"a\r\nc\r\n"));
    }
}
