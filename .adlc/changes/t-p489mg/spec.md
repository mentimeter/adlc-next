# Stop budget frames after a publication frame

## Intent

A `done` can publish to `origin` and then open the next step, such as the premortem step, in the same request. That next step sent its own progress frame after the publication frame. The OpenCode plugin then stopped ADLC with "sent a reply that is not JSON or breaks the protocol".

This change makes the serve loop in [`crates/adlc/src/serve.rs`](https://github.com/mentimeter/adlc-next/blob/f56b54d7a4595174263cd1631a06c7a91d430f4b/crates/adlc/src/serve.rs#L298-L337) send no frame after a publication frame. The [contract](https://github.com/mentimeter/adlc-next/blob/f56b54d7a4595174263cd1631a06c7a91d430f4b/docs/contract.md?plain=1#L21409-L21413) already forbids such frames. It has no issue; the owner agreed it in the chat.

## Done when

1. A `done` that publishes and then opens the next step in the same request sends a progress frame, then one publication frame, then the final reply of the next step. No work, progress or second publication frame follows the publication frame.
2. A `done` that publishes without opening another step still sends its work frame and its publication frame, as before.

## Out of scope

- The contract text. It already says that no frame may follow a publication frame.
- The OpenCode plugin. It already rejects a frame after a publication frame, and that check stays.
- Which branch holds the fix, and the leftover files the owner deleted before the run. These chat notes are not part of the change.

## Known gaps

None.

## Quality repairs

None.

## Changed tests

- `crates/adlc-next/tests/build/publication.rs`: the commit adds a regression test for a `done` that publishes and then opens the premortem step.

---

## Appendix

### Changes

- [`crates/adlc/src/serve.rs`](https://github.com/mentimeter/adlc-next/blob/f56b54d7a4595174263cd1631a06c7a91d430f4b/crates/adlc/src/serve.rs#L298-L337): the `announce` closure keeps a `published` flag. It sets the flag when it writes a publication frame, and it drops every later frame of the same request. Check 1, Check 2.
- [`crates/adlc-next/tests/build/publication.rs`](https://github.com/mentimeter/adlc-next/blob/f56b54d7a4595174263cd1631a06c7a91d430f4b/crates/adlc-next/tests/build/publication.rs#L403-L441): after the existing publication test, a new test runs `done` at a step whose next step is `premortem`, and checks the three output lines. Check 1.
- No change: [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/f56b54d7a4595174263cd1631a06c7a91d430f4b/docs/contract.md?plain=1#L21396-L21413) already states the rule. Check 1.

### Implementation choices

- The flag lives in the serve loop, not in the engine. The engine still calls its budget callback for each step, and the serve loop alone decides which frames reach the adapter.
- When the flag is set, a progress frame does not restart the progress ticker. The ticker stopped when the publication frame was written.

### Checks

Check 1: `cargo nextest run -p adlc-next --test build done_progress_does_not_follow_publication_when_done_opens_premortem`

Check 2: `cargo nextest run -p adlc-next --test build build_done_keeps_its_check_budget_and_announces_publication_separately`
