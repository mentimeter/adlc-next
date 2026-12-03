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

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap()
}

fn says(section: &str, name: &str, texts: &[&str]) {
    for text in texts {
        assert!(section.contains(text), "{name} must say {text}");
    }
}

#[test]
fn refs_name_the_branch_mirror_and_the_unbuilt_single_branch_route() {
    let contract = contract();
    says(
        &section(&contract, "### 9.1 Refs", "### 9.2 A statement"),
        "§9.1",
        &[
            "#### The branch mirror",
            "The branch mirror of `refs/adlc/<rest>` on origin is `refs/heads/adlc/<rest>`.",
            "`refs/heads/adlc/cert/<ticket id>` and `refs/heads/adlc/evidence/<shard>/<ticket id>`",
            "Local refs always stay under `refs/adlc/`.",
            "`start` chooses it once (§9.3). The run never changes it.",
            "The trust rules of §9.3 and §10 do not change.",
            "Teams add `branches-ignore: ['adlc/**']` to such workflows.",
            "A route that carries the evidence on the working branch is possible but not built.",
            "A rebase merge would copy the statement commits to the base branch.",
        ],
    );
}

#[test]
fn publication_probes_the_mirror_and_only_fast_forwards_it() {
    let contract = contract();
    says(
        &section(
            &contract,
            "#### Publication",
            "#### A stale default branch at `start`",
        ),
        "§9.3",
        &[
            "Publication pushes each local `refs/adlc/…` ref to its name in the run's publication namespace (§9.1).",
            "The core only fast-forwards a branch mirror. It never forces one.",
            "When origin's mirror is not an ancestor of the local ref, publication pushes nothing.",
            "the probe pushes a parentless commit with the empty tree to `refs/heads/adlc/probe/<key>`, with the same pins and a force-with-lease. Then it deletes that ref.",
            "so the mirror probe never pushes `HEAD`.",
            "When origin keeps the mirror probe ref, for example because a ruleset blocks its deletion, the run still uses the mirror.",
            "A run that already published under `refs/adlc/*` never moves to the mirror. `start` refuses instead.",
            "A run branch named `adlc` or under `adlc/` refuses with `publication-refused` when the run would use the mirror.",
            "The branch mirror is allowed unless `.adlc/config.json` in the working tree sets `publication.branchMirror` to `false` (§12).",
            "When origin accepts the mirror probe, the run's publication namespace is the branch mirror (§9.1).",
            "When origin refuses both probes, or refuses the first probe and the branch mirror is not allowed, `start` refuses with `publication-refused` for the owner.",
            "When the mirror probe does not finish in time, the run stays on `refs/adlc/*`.",
        ],
    );
}

#[test]
fn protection_names_the_ruleset_on_the_mirror() {
    let contract = contract();
    says(
        &section(
            &contract,
            "### 9.5 Protection",
            "## 10. The pull request gate",
        ),
        "§9.5",
        &[
            "A host's branch rules cannot protect that namespace.",
            "A ruleset on `adlc/cert/**`, `adlc/evidence/**` and `adlc/reviewed/**` that blocks deletion and force push stops anyone from rewinding or removing a mirror after it is published.",
            "The ruleset leaves out `adlc/probe/**`, so the probe can delete its ref.",
            "The ruleset protects only runs that published to the mirror. The gate does not know which name a run used.",
        ],
    );
}

#[test]
fn the_gate_reads_one_chain_and_refuses_a_split() {
    let contract = contract();
    says(
        &section(&contract, "## 10. The pull request gate", "#### Output"),
        "§10",
        &[
            "It reads only two fixed names from origin's own repository, built from the ticket id:",
            "It lists `refs/adlc/cert/<ticket id>` and its branch mirror `refs/heads/adlc/cert/<ticket id>` (§9.1) in one read.",
            "When both exist and name different commits, it fails closed with `publication-split`. It reads neither chain.",
            "The `publication.*` vectors pin this choice.",
            "When the ref moves between the listing and the fetch, it fails closed.",
        ],
    );
    says(
        &section(
            &contract,
            "#### Repository `publication.branchMirror`",
            "#### Repository `signals`",
        ),
        "§12",
        &[
            "`.adlc/config.json` may hold `{\"publication\":{\"branchMirror\":false}}`.",
            "Any other value, or a key under `publication` other than `branchMirror` and `pushRunBranch`, refuses `start` with `config`.",
            "The key steers only the core. It is not a security control: the gate does not read it and accepts either name (§10).",
        ],
    );
}

#[test]
fn the_probe_uses_one_ref_per_remote_and_start_reuses_a_fresh_result() {
    let contract = contract();
    says(
        &section(&contract, "### 9.1 Refs", "### 9.2 A statement"),
        "§9.1",
        &[
            "The mirror probe uses one ref per remote, `refs/heads/adlc/probe/<key>` (§9.3). It never adds a second one.",
        ],
    );
    says(
        &section(
            &contract,
            "#### The publication probe",
            "#### A stale default branch at `start`",
        ),
        "§9.3",
        &[
            "`<key>` is the first 16 hex digits of the SHA-256 of origin's push URLs, one per line. A remote has one probe ref, so probes never pile up.",
            "It pushes `HEAD` to `refs/adlc/probe/<key>` with the publication pins and a force-with-lease.",
            "When the push URLs of origin hold different objects there, the probe forces its own ref.",
            "the probe result names the ref once and says that it is harmless: it holds one commit and no run reads it. The result asks for no action.",
            "The next probe of that remote updates the kept ref and adds no second one.",
            "`<git common dir>/adlc-next/publication-probe.json`",
            "A refused, unreachable or kept-ref result is never kept.",
            "`start` reuses that result for 10 minutes when `<key>` matches.",
            "It still reads origin with `ls-remote`, so the stale-base check keeps its data, but it pushes nothing.",
            "A missing, unreadable, older or non-matching result means `start` runs the full probe.",
            "A changed push URL changes `<key>`, so it invalidates the result.",
            "A kept mirror result does not apply when the config turned the mirror off.",
            "`init` and doctor never reuse the result. They probe in full and replace it.",
        ],
    );
}
