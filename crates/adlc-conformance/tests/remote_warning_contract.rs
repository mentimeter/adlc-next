use adlc_conformance::vectors;
use std::fs;

fn section(contract: &str, from: &str, to: &str) -> String {
    let start = contract.find(from).expect("contract has the start heading");
    let end = start
        + contract[start..]
            .find(to)
            .expect("contract has the end heading");
    contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn init_and_doctor_say_first_that_the_remote_cannot_hold_a_run() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let init = section(
        &contract,
        "#### Set up a repository: `adlc-next init`",
        "#### Check the setup: `adlc-next doctor`",
    );
    for text in [
        "`init` runs the publication probe as `start` does (§9.3). It never runs SSH.",
        "The first line of `init` is the remote line of doctor (below). It says that this remote cannot hold a run.",
        "The `next:` line first names the fix: make origin accept pushes to `refs/adlc/*`.",
        "`init` still writes its settings and exits zero.",
        "When origin refuses `refs/adlc/*` and accepts the branch mirror (§9.1), `init` adds a `publication: branch mirror.` line with the `start` notice.",
    ] {
        assert!(init.contains(text), "§7.1 init must say {text}");
    }
    let doctor = section(
        &contract,
        "#### Check the setup: `adlc-next doctor`",
        "#### Shell completion",
    );
    for text in [
        "The remote line is the one exception: it comes first.",
        "Doctor runs the probe before its other checks, with the branch mirror as `start` would try it. When origin refuses the probe push, and the branch mirror is not allowed or origin refuses it too, the first line of doctor is:",
        "When the config turned the branch mirror off, the line ends with how to allow it.",
        "`publication: ok (branch mirror refs/heads/adlc/*; origin refused refs/adlc/*). …`",
        "`remote: missing: this remote cannot hold a run. <the probe's reason> So adlc-next start refuses here with publication-refused. Fix: <the probe's next action>`",
        "Doctor runs the probe once for both lines.",
        "Any other probe result adds no remote line.",
    ] {
        assert!(doctor.contains(text), "§7.1 doctor must say {text}");
    }
}
