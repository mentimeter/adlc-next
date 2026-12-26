//! ADLC's own scratch folder for a session, for a harness that names none.
//!
//! OpenCode gives its hooks no scratchpad, so ADLC names one: a folder for the session
//! under a private folder of the system temp folder. The guard then treats it as the
//! harness's scratchpad (contract section 8, "Agent notes"), with every check that rule
//! holds: a real folder, not a link, closed to other users, outside the repository.
//! The folder is never used for a session that no run governs.

/// The scratch folder for `session`, created when it is missing, or `None` when it cannot be
/// made safe: on Windows, when the temp folder is unusable or lies inside one of `protected`
/// (the worktree and the git folder), or when the private parent or the session folder is a
/// link, belongs to another user, or is open to others. Nothing is created in a refused case.
#[cfg(unix)]
pub fn folder(session: &str, protected: &[&std::path::Path]) -> Option<String> {
    // scratch: allow: the session's own scratch folder, which the guard keeps for the agent
    folder_in(&std::env::temp_dir(), session, protected)
}

#[cfg(not(unix))]
pub fn folder(_session: &str, _protected: &[&std::path::Path]) -> Option<String> {
    None
}

/// A folder name for `session`: its safe characters, then a hash of the whole id, so two
/// sessions never share a folder.
#[cfg(unix)]
fn session_name(session: &str) -> String {
    let safe: String = session
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect();
    // FNV-1a, 64 bits. The name is not secret, and the folder is private.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in session.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{safe}-{hash:016x}")
}

/// The effective user id. This is a call into the C library, a boundary with
/// the operating system; the standard library has no safe form of it.
#[cfg(unix)]
#[allow(unsafe_code)]
fn euid() -> u32 {
    // SAFETY: `geteuid` takes no arguments, cannot fail and touches no memory.
    unsafe { libc::geteuid() }
}

#[cfg(unix)]
fn folder_in(
    temp: &std::path::Path,
    session: &str,
    protected: &[&std::path::Path],
) -> Option<String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    // A temp folder inside the worktree or the git folder would put the scratch folder
    // there. Compare real places, before anything is created.
    let real_temp = std::fs::canonicalize(temp).ok()?;
    if protected.iter().any(|path| {
        [Some(path.to_path_buf()), std::fs::canonicalize(path).ok()]
            .into_iter()
            .flatten()
            .any(|path| real_temp.starts_with(&path) || temp.starts_with(&path))
    }) {
        return None;
    }

    let user_number = euid();
    let private = |path: &std::path::Path| -> Option<()> {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        (metadata.is_dir()
            && metadata.uid() == user_number
            && metadata.permissions().mode() & 0o077 == 0)
            .then_some(())
    };
    let make = |path: &std::path::Path| -> Option<()> {
        match std::fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => Some(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Some(()),
            Err(_) => None,
        }
    };
    let parent = temp.join(format!("adlc-next-scratch-{user_number}"));
    make(&parent)?;
    private(&parent)?;
    let folder = parent.join(session_name(session));
    make(&folder)?;
    private(&folder)?;
    Some(folder.to_str()?.to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_session_gets_a_private_folder_that_stays_the_same() {
        let temp = adlc_conformance::fixture::Scratch::temp("core-scratch");
        let first = folder_in(&temp, "ses_abc", &[]).unwrap();
        assert_eq!(folder_in(&temp, "ses_abc", &[]).unwrap(), first);
        assert_ne!(folder_in(&temp, "ses_abd", &[]).unwrap(), first);
        // Names that differ only in unsafe characters stay apart.
        assert_ne!(
            folder_in(&temp, "a/b", &[]).unwrap(),
            folder_in(&temp, "a:b", &[]).unwrap()
        );
        let metadata = std::fs::metadata(&first).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
        assert!(!first.contains(".."));
    }

    #[test]
    fn an_open_or_linked_folder_is_refused() {
        let temp = adlc_conformance::fixture::Scratch::temp("core-scratch-unsafe");
        let first = folder_in(&temp, "ses_1", &[]).unwrap();
        std::fs::set_permissions(&first, std::fs::Permissions::from_mode(0o770)).unwrap();
        assert_eq!(folder_in(&temp, "ses_1", &[]), None);
        let parent = std::path::Path::new(&first).parent().unwrap().to_path_buf();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(folder_in(&temp, "ses_2", &[]), None);
        // A link in place of the private parent.
        let other = adlc_conformance::fixture::Scratch::temp("core-scratch-link");
        let target = other.join("target");
        std::fs::create_dir_all(&target).unwrap();
        let user_number = euid();
        std::os::unix::fs::symlink(
            &target,
            other.join(format!("adlc-next-scratch-{user_number}")),
        )
        .unwrap();
        assert_eq!(folder_in(&other, "ses_3", &[]), None);
    }

    #[test]
    fn a_temp_folder_inside_the_worktree_or_the_git_folder_gets_nothing_created() {
        let base = adlc_conformance::fixture::Scratch::temp("core-scratch-inside");
        let top = base.join("repo");
        let git = top.join(".git");
        std::fs::create_dir_all(&git).unwrap();
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        for temp in [top.join("tmp"), git.join("tmp"), top.clone()] {
            std::fs::create_dir_all(&temp).unwrap();
            assert_eq!(
                folder_in(&temp, "ses_1", &[top.as_path(), git.as_path()]),
                None,
                "{}",
                temp.display()
            );
            let made = std::fs::read_dir(&temp).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("adlc-next-scratch")
            });
            assert!(!made, "a folder was made in {}", temp.display());
        }
        // A temp folder beside the worktree is fine.
        assert!(folder_in(&outside, "ses_1", &[top.as_path(), git.as_path()]).is_some());
    }
}
