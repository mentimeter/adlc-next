//! The identity of this build: its crate version plus its build commit, or a fingerprint of
//! the running binary when the build has no commit.

/// The identity of this build, for cache keys, run state and producer disclosure: the crate
/// version plus the build commit. A branch build bakes its commit in `ADLC_BUILD_COMMIT`. A
/// release build bakes its commit in `ADLC_RELEASE_COMMIT` so `--version` stays
/// `adlc-next <version>`. Without a commit it is the crate version plus a fingerprint of the
/// running binary. It never is the crate version alone, so a branch build or a local build
/// does not share a cache with a release.
pub fn binary_version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        build_identity(
            option_env!("ADLC_BUILD_COMMIT"),
            option_env!("ADLC_RELEASE_COMMIT"),
            hash_of_running_binary,
        )
    })
}

fn build_identity(
    commit: Option<&str>,
    release_commit: Option<&str>,
    binary_hash: impl FnOnce() -> String,
) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let commit = commit
        .map(str::trim)
        .filter(|commit| !commit.is_empty())
        .or_else(|| {
            release_commit
                .map(str::trim)
                .filter(|commit| !commit.is_empty())
        });
    match commit {
        Some(commit) => format!("{version}+commit.{commit}"),
        None => format!("{version}+binary.{}", binary_hash()),
    }
}

/// A cheap fingerprint of the running binary: its size, its modification time
/// and its first and last megabyte. Hashing every byte of a large debug binary
/// takes seconds, and this runs before the first mutation step of each process.
/// Two builds of different code differ in size, time or code near the ends.
fn hash_of_running_binary() -> String {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, SeekFrom};
    const SAMPLE: u64 = 1 << 20;
    let mut hash = Sha256::new();
    let sampled = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::open(std::env::current_exe()?)?;
        let meta = file.metadata()?;
        hash.update(meta.len().to_le_bytes());
        if let Ok(time) = meta.modified()
            && let Ok(since) = time.duration_since(std::time::UNIX_EPOCH)
        {
            hash.update(since.as_nanos().to_le_bytes());
        }
        let mut buf = Vec::new();
        file.by_ref().take(SAMPLE).read_to_end(&mut buf)?;
        hash.update(&buf);
        buf.clear();
        file.seek(SeekFrom::Start(meta.len().saturating_sub(SAMPLE)))?;
        file.read_to_end(&mut buf)?;
        hash.update(&buf);
        Ok(())
    })();
    if let Err(error) = sampled {
        // An unreadable binary still gets a value that no readable build shares.
        hash.update(format!("unreadable:{error}"));
    }
    crate::lower_hex(&hash.finalize())
}

#[cfg(test)]
mod tests {
    use super::build_identity;

    #[test]
    fn a_baked_commit_joins_the_version() {
        let version = env!("CARGO_PKG_VERSION");
        for (commit, release, expected) in [
            (Some("abc123"), None, "abc123"),
            (None, Some("def456"), "def456"),
            (Some("abc123"), Some("def456"), "abc123"),
        ] {
            let id = build_identity(commit, release, || unreachable!());
            assert_eq!(id, format!("{version}+commit.{expected}"));
        }
    }

    #[test]
    fn no_commit_falls_back_to_the_binary_hash_and_never_to_the_version_alone() {
        for none in [None, Some(""), Some("  ")] {
            for release in [None, Some(""), Some("  ")] {
                let id = build_identity(none, release, || "h1".into());
                assert_eq!(id, format!("{}+binary.h1", env!("CARGO_PKG_VERSION")));
                assert_ne!(id, env!("CARGO_PKG_VERSION"));
            }
        }
        assert_ne!(
            build_identity(None, None, || "h1".into()),
            build_identity(None, None, || "h2".into())
        );
    }

    #[test]
    fn this_build_is_not_the_bare_crate_version() {
        assert_ne!(super::binary_version(), env!("CARGO_PKG_VERSION"));
        assert!(super::binary_version().starts_with(env!("CARGO_PKG_VERSION")));
    }
}
