use std::path::Path;
use std::process::Command;

/// Give `path` a group whose write access the trusted lookup refuses. On Linux, a new file gets the user's primary
/// group, and the lookup trusts a private one, so switch to another group of the user. Returns false when the user
/// has no such group; the caller then cannot test a refused group.
pub fn refused_group(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let owner_only = |gid| adlc_evidence::owner_only_group(gid).unwrap();
    if !owner_only(path.metadata().unwrap().gid()) {
        return true;
    }
    let groups = Command::new("id").arg("-G").output().unwrap();
    String::from_utf8_lossy(&groups.stdout)
        .split_whitespace()
        .filter_map(|gid| gid.parse().ok())
        .any(|gid| !owner_only(gid) && std::os::unix::fs::chown(path, None, Some(gid)).is_ok())
}
