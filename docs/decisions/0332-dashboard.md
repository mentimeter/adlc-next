# Dashboard snapshots

## Context

Several open runs need one view across clones and linked worktrees. A branch-local status cannot show which run
waits for a person. The display must not keep a stalled run looking active just because it is polled.

## Decision

Build the data first in [`dashboard`](../../crates/adlc-core/src/dashboard/mod.rs). Keep the existing run state as the
source. Register canonical shared git folders after a successful start, best effort, in a locked personal index.
The dashboard never writes that index or run state. Read schedules through the same display-only reader as stop.
Stop reads only its selected entry, so a malformed different entry cannot hide the open step.

Expose `dashboard` and `dash`, `--once`, `--json`, `--all` and `--ascii`. Both `--once` and the bare verb print an
aligned table; the live view comes later. Keep zero-based step indexes and P labels, progress, clocks, questions, session ancestry,
worktree paths and optional open commands in rows so rendering and interaction can use the same snapshot.
The exact fields and thresholds are in [contract §7.1](../contract.md#71-for-people), index paths in
[§12](../contract.md#12-settings-and-policy), and derivation in [§13](../contract.md#13-a-runs-state).

## Why

Shared git folders deduplicate worktrees without another identity scheme. A lock around read-add-rename prevents
concurrent starts losing repositories. Best-effort registration keeps personal-state failures out of the run lifecycle.
Count only workflow requests and logged events, never status or why. Derive failure from the handover question rather
than inventing a new run status. Keep person-waiting ahead of inactivity, so elapsed time cannot hide an unanswered ask.
Use state-qualified keys for refresh ordering: an unchanged row keeps its position, while a changed state re-enters
by key even when its group is unchanged.

Keep finish and waiting clocks anchored to logged transitions, not later queries or refusals. A broken repository
index warns but still shows the current repository; registration archives invalid JSON and writes a fresh index.
Use ten nonblocking attempts on the full-path `.lock` file, waiting 50 ms only between attempts (450 ms total wait).
Personal-state contention must not hold up a persisted run. Resolve relative index overrides once and strip Windows
drive/UNC verbatim prefixes. Encode display JSON paths lossily; keep the persistent index strict and skip registration
for non-Unicode shared folders. The display must not panic merely because a native filename is not UTF-8.
Reserve a unique `.bad-<unix-ms>-<n>` archive name before moving invalid JSON, preserving every earlier backup.
For other read errors, name the I/O problem to fix; starting a run cannot repair it.

## Rendering

Use a std-only [cell-width function](../../crates/adlc-core/src/dashboard/width.rs), rather than a terminal or Unicode
dependency. It treats combining marks, ZWJ and variation selectors as zero cells, East Asian wide/fullwidth ranges
and emoji as two, and other characters as one. VS16 promotes only emoji-capable bases, not ordinary letters.
Flag pairs and joined emoji stay in one two-cell unit. A modifier adds no cells only when attached to a base from
Unicode's `Emoji_Modifier_Base` property; otherwise it draws as a two-cell swatch. Hangul medial/final jamo and the
byte-order mark add no cells. ZWJ uses the larger width only when both sides are emoji bases; mixed joins add widths,
including any later presentation change in the emoji segment. Cuts never separate an attached modifier or a ZWJ
from the following base. Wide ranges were
checked against [Unicode 17 EastAsianWidth](https://www.unicode.org/Public/17.0.0/ucd/EastAsianWidth.txt); uncertain
gaps within wide blocks count wider. This is a conservative terminal-cell model, not a complete grapheme segmenter
or a promise that every terminal agrees. Keep the ranges local so a width correction needs no dependency change.

On a capable terminal, start every column after the state cell with `CSI <column> G`. Even terminals that draw ⚙️
or ⏸️ at different widths then agree on the bar, P label and step-name positions. Pipes use computed padding and no
escapes. Read `COLUMNS`, else query `tput cols` only on a terminal, else use 80; no unsafe ioctl is needed. Clamp both
the read width and renderer input to 1000 before arithmetic or allocation. The CLI spawns `tput` at most once per
render when `COLUMNS` is absent; slice 3 will cache the width instead of spawning it on each refresh. The query keeps
a read-only terminal descriptor on stderr so captured stdout does not force tput's default width.
Below 60 cells, shorten columns; below eight, show only a bounded run count. Size the P column from the widest label
(at least three cells) and the number column from the row count and row numbers. Neither cuts an identifier.
Preserve at least four step-text cells before dropping label or number columns. Skip zero-width separators and
empty rows; trim trailing padding and do not emit empty bold spans. Done keeps the last label and a full bar; failed keeps the stopped label,
step name and bar position. An unknown schedule has an unfilled bar and blank label; keep only its state word for
done or failed. Done and failed rows do not show a redundant count. Round bar fill to the nearest cell.

ASCII states are `? ~ ! * - + z` for waiting, stalled, failed, working, idle, done and abandoned. ASCII bars use `#`/`-`
and ASCII cuts use `~`, so the renderer adds no non-ASCII bytes to ASCII source text.
Choose ASCII for `--ascii`, `TERM=dumb`, or a non-UTF-8 locale. No terminal means no colour, bold, dim or cursor moves;
only a nonempty `NO_COLOR` removes colour on a terminal. Windows output has no ANSI styling or cursor moves until
VT processing is explicitly enabled; this command does not enable it. Open-run step time turns yellow at 20 minutes
and red at 60 minutes, inclusive. Done time uses only its finish timestamp, shows `--` without one and is never urgent.
Unknown time shows `--`. `session.gone:true` replaces elapsed time with `session gone`, red only on open runs; collection still leaves
that optional field null. Group titles show counts and are dimmed; abandoned rows are dimmed too. Keep styling in
explicit [Style](../../crates/adlc-core/src/dashboard/render.rs) inputs so tests can force it without a pty.

The [rendering conformance tests](../../crates/adlc-core/tests/dashboard_render.rs) cover plain, styled and cursor-move
output at 60, 80, 120 and 200 cells, including CJK, emoji, ASCII bars, missing labels, empty and one-step schedules,
done, failed and P100 labels. Every row's bar, label, step and clock columns align. Smaller widths stay bounded.
On Unix, `script` supplies a real pty for the CLI colour check; it skips with a note only if `script` is absent.
Existing snapshot JSON is unchanged. Its consumers do not need to parse the table.

## Limits

These slices have no raw mode, keys, session launching, stopping or server requests. Server-only session
fields stay null. In slice 3, Windows live view falls back to `--once`; raw mode needs a Unix terminal.
Reads are per-file snapshots, not a transaction across all runs. A partial trailing log line is ignored until complete.
An unreadable state remains visible as failed; a start that has not written state yet is skipped. Unknown clocks use
zero. This view grants no authority and never weakens run checks.
Stopped runs skip log reads. Hidden finished runs can use old state-file modification times to skip logs too;
`--all` still loads their history. Plain lines are for people; scripts use the versioned JSON, including warnings.

The existing JSONL vectors describe single requests or pure rules, not personal files, concurrent writers, linked
worktrees and a controlled wall clock. The Rust [dashboard conformance tests](../../crates/adlc-core/tests/dashboard.rs)
and [pure clock tests](../../crates/adlc-core/src/dashboard/tests.rs) cover this contract instead of adding a new vector
protocol. They use synthetic data and explicit temporary paths. Test subprocesses disable the personal index by
default, including the Node driver when run without the Rust harness. `Engine::new` disables registration;
the CLI resolves the personal index once and opts in with `with_repo_list`. Embedded callers can pass an explicit
temporary path. Engine starts never read the environment to choose where to register.
