# Study container 2 notes

## Environment
- Checkout for BIN: origin/main ef57da6fba4e9d403bc4d72d3b6618e0b4aa1077 (contains ef57da6f; `checksFirst` present in crates/adlc-packs/src/mutation.rs).
- STUDY clone HEAD at clone time: ef57da6fba4e9d403bc4d72d3b6618e0b4aa1077.
- OS: Ubuntu 24.04.5 LTS, kernel 6.18.44-fc-v2771, x86_64; nproc 4; RAM 15 GiB.
- rustc 1.95.0 (59807616e 2026-04-14), cargo 1.95.0; node v22.23.5.
- Packs: packs/rust and packs/typescript from the same checkout (pack.json carries no version field).
- Drivers: study/study.py, study/runreq.py at f80f62d, unchanged unless noted below.

## Setup log
- First build attempt failed: three concurrent cargo invocations raced the rustup install of the pinned 1.95.0 toolchain. Re-ran the build after the toolchain was in place. Setup clock includes this.
- Release build (concurrent with warm-up): 7 min 05 s. Warm-up in STUDY: `cargo check --offline --all-targets` 149 s, then `cargo test --offline --no-run -p` for adlc-ticket, adlc-models, adlc-lint, adlc-mutator, adlc-gate, adlc-review 273 s. Total setup about 17 min wall.
- Rust fixture copy for SW: /home/user/fixture-rust, `git init && git add -A && git commit -m fixture`.

## Live log
- Run 1 of study.py: 26 commits were rejected in about 0.1-0.6 s each. Cause: the commit's older Cargo.lock needs crates absent from the offline cache (`cargo test --offline` fails at resolution: "no matching package named `tracing-attributes`"). This is an environment fault, not a weak-baseline failure.
  - Fix (real bug, documented here): study.py now runs `cargo fetch` (not timed, setup) before the `--no-run` warm build of each candidate.
  - The 26 rejection records moved to commits-envfail.jsonl and their run-tests records to requests-envfail.jsonl; those commits were requeued. Their rt reply files are overwritten by the re-run. No mutate request was affected.
  - Kept before the fix: 060fe9356, 269feb1c0, a4d531b39 (live 5.4 min).
  - The parent pushed the same fix (c938bb6, with `--locked`); merged and took theirs. The run already in flight uses the equivalent fetch without `--locked`.
- Corpus A finished (max 5 commits): kept 060fe9356, 269feb1c0, a4d531b39, 394cd9ac7, 1a48cc222; 18 mutate requests, all ok, no idMismatch, 8.5 live min.
  - Re-qualified after fix but still rejected (weak run-tests passed=false): b4177abab (0.7 s), 1e57c6700, 776de0a6b, 5c914938d (14.5 s). Not investigated further to keep the clone and CPU free.
  - 269feb1c0 c0 and 1a48cc222 c0/c1 produced 0 mutants on both trees.
- B1-checks: eligible kept commits (changed tests are tests/it/<name>.rs): 060fe9356 (gateway, 3 chunks), a4d531b39 (run_fields), 269feb1c0 (role; 0 mutants). 394cd9ac7 and 1a48cc222 change tests/<name>.rs, not tests/it/, so not eligible. 5 requests, all ok, 2.3 live min. Quick check: no mutant whose outcome differs between the full-command strong run and the narrow run (0 false survivors, 0 narrow-only kills). Narrow commands are `cargo test --offline -p <crate> --test it -- <name>::`.
- SW choice: "smallest first" taken by changed-line count, skipping commits whose chunk 0 has 0 mutants (269feb1c0 c0, 1a48cc222 c0), because a switched run on 0 mutants measures nothing. Chosen: a4d531b39 (6 lines), 394cd9ac7 (10), 060fe9356 (34). Then the fixture hollow vector.
- SW (C): 4 requests ok, 1.8 live min. All three SW-<sha>-c0-weak: switched.status "unavailable", note "the private copy of the source failed: Cannot locate trusted git: The working directory is not inside a git clone...". The driver process ran from a directory that is not a git clone (runreq.py does not set cwd), so the switched copy seems to resolve git from the process cwd rather than from the request `repo`. Not retried, per the rules. SW-fixture-rust-hollow: `switched` is null in the reply (not tried), 38 mutants on the classic path (37 survived, 1 killed). Reported to the parent.
- Extending Corpus A afterwards with study.py (max 12 commits, budget 46 live min total, leaves margin for one 900 s request under 60).
- OOM during A-26aead6d5-c0-strong: the kernel memcg killed an adlc-ticket `spec-*` test binary at 13.9 GB RSS. The mutant was most likely `src/spec.rs:381:13:remove-statement`, which the reply records as `timeout` (60064 ms) on strong and `timeout` (60423 ms) on weak. The reply itself is complete (status ok). Classify as gap-timeout-like, not real-gap.
- Corpus A extension finished: all study2 candidates walked; 11 kept commits in total (added 8e6ff724e, 26aead6d5, 0f2703bd4, 5d5c5a6b0, b5a77488e, 730009eb3). Mutants per tree across kept commits: 48. Live total 20.9 min.
  - New rejections: 4e474458a (adlc-gate warm baseline about 70 s), 1edbf1b08 (adlc-review about 26 s); parent's 9f5f809 then skipped later commits of those crates. Others rejected with passed=false: see commits.jsonl.
- B1 top-up: none of the 6 new kept commits changes tests/it/<name>.rs, so B1 stays at 3 commits (2 with mutants).
- A-0f2703bd4-c0-weak returned `error`: the pack's baseline syntaxCheck failed because the weak-tree recipe removed a conformance vector file added by the commit (conformance/vectors/gate/stack.jsonl), which an adlc-gate test reads with include_str!. The syntaxCheck compiles beyond the target crate, so it fails although `cargo test -p adlc-ticket` passes. Weak and strong ids differ (0 vs 1); study.py logged idMismatch. Treat 0f2703bd4 as dropped (weak-tree construction artifact), exclude from retention.

## Summary (container 2)
- Live mutate wall time: 20.9 min of the 60 min budget. 48 mutate requests: 47 ok, 1 error (A-0f2703bd4-c0-weak), 0 cut.
- Corpus A: 11 kept commits, 10 usable (0f2703bd4 dropped).
- Stopped early because the study2 candidate list ran out, not because of budget; remaining live budget offered to the parent.
- Steering from parent (read late, after the work): lift the 45-request cap; 60 live min is the only volume limit; run study.py with max 50 commits. Effect: none needed. The extension run (max 12) already walked all 29 study2 candidates in ranked order (11 kept), so a rerun with 50 would add no request.
