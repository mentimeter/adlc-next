# Make the gate status comment easier to read

## Intent

The status comment that ADLC posts on a pull request is hard to read. It shows long commit ids and build strings that a person does not need. The owner wants a shorter heading, the level first, plain sentences and a linked commit. Commit details stay in the CI logs and the plain-text report.

## Done when

1. The comment heading reads `🧭 ADLC gate`, also on a pass that needed no run.
2. The level is always the first list item and shows four dots, filled up to the level, such as `light ●●○○`.
3. In the `certificate` row, the short commit is a link to the commit page when the host gives a web address. Otherwise it stays plain text.
4. A finding about a CI check result in the comment is a plain sentence without a commit id, such as "The CI check `rust (ubuntu-latest)` did not run on the certified commit. Run it on that commit, then rerun the gate." The plain-text report keeps the commit id.
5. A build that is not the release build is named in the comment by its release tag only, such as "this is not the published `v0.1.0-alpha.7` release build". The plain-text report keeps the build string and both commit ids.

## Behavior choices

- The gate builds the commit link only from plain characters, so text from outside cannot break the link.
- Other findings and bullets keep their current words.

## Out of scope

- The plain-text report and the CI logs keep all commit details.
- The order and words of the step table, apart from the commit link.

## Changed tests

- `crates/adlc-gate/tests/it/gate.rs`: the expected heading changes; the CI check and build cases also check the comment.
- `crates/adlc-gate/tests/it/bot_accounts.rs`: the expected heading changes.
- `crates/adlc-gate/tests/it/exempt_paths.rs`: the expected heading changes.
- `crates/adlc-gate/src/matrix.rs`: its unit test checks the new heading, the level order, the empty dots and the commit link.
- `crates/adlc-gate/src/comment.rs`: its unit test gains commit link rows, including an unsafe id and a host without a web address.

---

## Appendix

### Links

- [`crates/adlc-gate/src/matrix.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/src/matrix.rs#L441-L498): `comment` writes the heading, the bullets and the table. Changes.
- [`crates/adlc-gate/src/matrix.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/src/matrix.rs#L240-L247): the `certificate` row detail `Valid on <short>`. Unchanged.
- [`crates/adlc-gate/src/broad_tests.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/src/broad_tests.rs#L41-L159): `check` pushes each CI check finding. Changes.
- [`crates/adlc-gate/src/producer.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/src/producer.rs#L12-L17): `ProducerCheck` holds the warnings and violations. Changes.
- [`crates/adlc-gate/src/producer.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/src/producer.rs#L243-L264): the release tag mismatch lines. Changes.
- [`crates/adlc-gate/src/comment.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/src/comment.rs#L17-L28): the `Comments` trait and `file_url`. Changes.
- [`crates/adlc-gate/src/comment.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/src/comment.rs#L206-L225): the GitHub `file_url`. Changes.
- [`crates/adlc-gate/src/cli.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/src/cli.rs#L38-L50): the `Comments` forwarder for the CLI client. Changes.
- [`crates/adlc-gate/src/lib.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/src/lib.rs#L195-L220): `verify_scoped` collects the producer and CI findings. Changes.
- [`crates/adlc-gate/src/lib.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/src/lib.rs#L495-L550): the comment notes, blocking lines and `matrix::comment` call. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/docs/contract.md?plain=1#L27948-L27951): producer disclosure rules. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/docs/contract.md?plain=1#L27964-L27982): "The status comment" parts. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/docs/contract.md?plain=1#L29093-L29100): CI check findings. Changes.
- [`crates/adlc-gate/tests/it/gate.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/tests/it/gate.rs#L6876-L6920): `broad_tests_report` and the CI check table. Changes.
- [`crates/adlc-gate/tests/it/gate.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/tests/it/gate.rs#L1121-L1480): `producer_disclosure_warns_or_fails_from_base_policy`. Changes.
- [`crates/adlc-gate/tests/it/bot_accounts.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/tests/it/bot_accounts.rs#L131-L137): expected heading. Changes.
- [`crates/adlc-gate/tests/it/exempt_paths.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-gate/tests/it/exempt_paths.rs#L78-L84): expected heading. Changes.

### Changes

- `crates/adlc-gate/src/matrix.rs`: heading `### 🧭 ADLC gate`; the `Level` bullet comes first, before the blocking findings, with `●` filled and `○` empty to four. `Parts` gains `commit_url`; a passing or caveated `certificate` row turns the first back-ticked short id into `[short](url)`. Check 1, Check 2, Check 3.
- `crates/adlc-gate/src/comment.rs`: `Comments::commit_url` defaults to `None`; the GitHub host builds `<web>/<repo>/commit/<sha>` and shares a `plain_link_part` guard with `file_url`. Check 3.
- `crates/adlc-gate/src/cli.rs`: forwards `commit_url`. Check 3.
- `crates/adlc-gate/src/broad_tests.rs`: a `Findings` pair records a report line and a comment line for each finding; comment lines drop the `{LEAVES}` prefix and the commit id. Check 4.
- `crates/adlc-gate/src/producer.rs`: a `Notice` holds a report line and a comment line; the tag mismatch comment line names only the tag. Check 5.
- `crates/adlc-gate/src/lib.rs`: swaps the comment lines into the notes and blocking list of the comment; the report keeps its lines. Passes `commit_url(&view.head)`. Check 4, Check 5.
- `docs/contract.md`: states the new comment parts, the commit link and the short comment wording. No check: docs.

### Implementation choices

- Keep the report text and the comment text apart so that logs keep full detail.
- The link guard accepts only ASCII letters, digits and `._-/`.

### Test plan

- Test: `crates/adlc-gate/tests/it/gate.rs` CI check table gains a comment finding column; the producer table checks the tag-only comment line.
- Test: `crates/adlc-gate/tests/it/bot_accounts.rs` checks the heading on a pass without a run.
- CI runs `cargo clippy -- -D warnings` and `cargo fmt --check`.

### Checks

Check 1: `cargo nextest run -p adlc-gate a_listed_bot_passes_a_dependency_only_pull_request_without_a_run_contract`
Check 2: `cargo nextest run -p adlc-gate comment_layouts`
Check 3: `cargo nextest run -p adlc-gate file_links_name_the_web_page_of_the_host`
Check 4: `cargo nextest run -p adlc-gate broad_tests_in_ci_need_each_base_ci_check_to_pass_on_the_certified_commit`
Check 5: `cargo nextest run -p adlc-gate producer_disclosure_warns_or_fails_from_base_policy`
