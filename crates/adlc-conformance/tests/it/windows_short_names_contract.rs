//! The contract states how the core reads Windows short 8.3 names (section 8, "Path spelling
//! and Windows").
use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_states_that_windows_short_names_get_their_long_names() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract
        .find("#### Path spelling and Windows")
        .expect("contract has the path spelling section");
    let end = start
        + contract[start..]
            .find("#### Limits of the path rules")
            .expect("contract has the section after it");
    let section = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "a file or folder can also have a short 8.3 name, such as `RUNNER~1` for `runneradmin`.",
        "it puts the long name in place of each part with `~` that exists on disk. It does this for the root too.",
        "A part with `~` that does not exist keeps its text.",
        "When the host cannot give the long name of a part with `~`, the path is unproven. The guard denies a write to it.",
        "This includes the checks that hold when no run is open.",
        "Other hosts do not look up short names.",
        "With a Windows root, the root part of an absolute path matches in any ASCII case.",
        "is first read in its plain form, such as `C:\\x`.",
        "or a device path that is not inside the root is unproven. The guard denies a write to it, also when no run is open.",
        "`/c/x`, `/cygdrive/c/x`, `/proc/cygdrive/c/x` and `/mnt/c/x` are the drive path `C:/x`.",
        "`/tmp/x` is `x` in the user's temporary folder (`TEMP`, or `TMP`), as the core process sees it.",
        "A shell whose `TEMP` or `TMP` differs from the core's is a known gap too.",
        "When that reading is inside the root, the guard denies the write and names the path inside the root.",
        "The protected-file scans read shell paths in the same way.",
        "The core does not read those mounts.",
        "The checks that hold when no run is open do not fold them either.",
    ] {
        assert!(section.contains(text), "the section must say: {text}");
    }
    assert!(
        !section.contains("Short 8.3 names and alternate data streams"),
        "short names with `~` are no longer a known gap"
    );
}
