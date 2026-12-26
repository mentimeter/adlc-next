// Splits the Rust tests across the CI shards by their measured time, not by their count.
//
// - `timings <dir> <shards>` reads the JUnit reports of a finished run and prints the time of
//   each test as JSON. CI saves this file from main.
// - `filter <list.json> <timings.json> <shard> <shards>` prints the nextest filterset of one shard.
// - `count <list.json> <timings.json> <max>` prints the shards to run as a JSON list, such as [1,2,3]:
//   enough for the listed tests to take about TARGET_SECONDS a shard, at most <max>.
//
// Every shard runs `filter` with the same list and timings, so each one computes the same plan.
// The tests of each TOGETHER set go to one shard.
// The shard coverage check proves afterwards that each listed test ran exactly once.
import { readFileSync } from "node:fs";
import { junitTests, listTests, readShards } from "./shard-coverage.ts";

export type Timings = Map<string, number>;

// One shell argument holds at most 128 KiB on Linux. This keeps a margin below it.
export const MAX_FILTER_BYTES = 100_000;
// The time of a test with no recorded time, when no test has one.
const DEFAULT_SECONDS = 1;

export function readTimings(json: string): Timings {
  let parsed: unknown;
  try { parsed = JSON.parse(json); } catch { throw new Error("Invalid timings JSON."); }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new Error("Invalid timings JSON: the root must be an object.");
  }
  const timings: Timings = new Map();
  for (const [identity, seconds] of Object.entries(parsed)) {
    if (typeof seconds !== "number" || !Number.isFinite(seconds) || seconds < 0) {
      throw new Error(`Invalid timings JSON: ${identity} needs a time of zero or more seconds.`);
    }
    timings.set(identity, seconds);
  }
  return timings;
}

export function collectTimings(junits: string[]): Timings {
  const timings: Timings = new Map();
  for (const junit of junits) junitTests(junit, timings);
  return timings;
}

function median(values: number[]): number {
  if (!values.length) return DEFAULT_SECONDS;
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.floor(sorted.length / 2)];
}

// Sets of tests that copy one template, which the first of them builds. Each shard has its own
// disk, so a set split over shards builds the template once in each shard. The plan puts each set
// in one shard. Tests of a set that start together wait for one build. A test group in
// .config/nextest.toml with some of the tests runs those one at a time, so only the first of
// them waits.
export const TOGETHER: RegExp[] = [
  // The templates of scoped_mutation_open, scoped_review_open, scoped_review_fixed and the
  // default-config test_first_open with the default config, in
  // crates/adlc-next/tests/passes_gate/run_passes_gate.rs. Each template is built from the one before it.
  // The four reopen tests are in the test group review-fixed-template.
  new RegExp("^adlc-next::passes_gate run_passes_gate::(" + [
    "a_merge_of_the_default_branch_in_an_open_run_refuses_run_merge",
    "chat_reopen_by_the_owners_relayed_words",
    "chat_reopen_needs_the_requesting_chats_page_and_binds_the_round",
    "feedback_round_plan_revision_runs_the_planner_before_the_build",
    "feedback_round_reopens_a_certified_run_and_passes_gate",
    "reopen_recover_vectors_pass",
    "fresh_mutation_exhaustion_defers_recognized_blockers",
    "mutation_added_test_does_not_reopen_build_after_second_opinion",
    "mutation_added_tests_finish_without_rebuilding_and_pass_verify",
    "mutation_blocker_preflight_protects_source_and_evidence",
    "mutation_without_mutants_passes_with_a_notice_after_a_failing_test",
    "report_of_a_failed_test_asks_the_owner_with_words_that_fit_the_failure",
    "review_fix_reruns_the_checks_on_the_final_head",
    "review_rechecks_when_the_mutation_evidence_cannot_be_trusted",
    "review_without_a_fix_reruns_only_the_checks_it_needs",
    "signal_driven_mutation_runaway_continues_without_owner_question",
    "signal_driven_mutation_runaway_guards_preflight_and_unsafe_handovers",
  ].join("|") + ")$"),
  // The template of scoped_review_open with the config that pushes the run branch, in the same file.
  new RegExp("^adlc-next::passes_gate run_passes_gate::(" + [
    "a_feedback_round_adopts_only_a_mechanical_conflict_resolution",
    "an_edited_conflict_resolution_takes_a_resolution_round_and_passes_gate",
    "an_update_merge_on_origin_during_review_closes_on_a_merge_that_passes_gate",
  ].join("|") + ")$"),
  // The template of the documentation run at build, in the same file.
  new RegExp("^adlc-next::passes_gate run_passes_gate::(" + [
    "a_late_signal_keeps_the_plan_approval_and_run_passes_verify",
    "certificate_push_failure_keeps_run_open_until_retry_publishes_both_refs",
    "checked_done_reads_once_and_runs_the_check_without_live_batches",
    "evidence_failures_keep_the_step_open_until_a_retry_records_it_once",
    "real_run_passes_verify_in_enforce_mode",
    "retry_after_base_changes_appends_new_full_digest",
    "sparse_checkout_run_finishes_with_an_absent_index_entry",
    "uncommitted_changes_refuse_done_and_write_no_statement",
    "unresolved_base_refuses_done_with_its_recovery",
  ].join("|") + ")$"),
  // The template of the behavior-change run at test-first with the enforced base gate, and the
  // build state that one of these tests builds from it, in the same file.
  new RegExp("^adlc-next::passes_gate run_passes_gate::(" + [
    "a_move_from_the_core_page_moves_the_run_once",
    "a_move_that_cannot_keep_the_evidence_refuses_and_changes_nothing",
    "a_moved_run_proves_again_on_the_newer_base_and_passes_gate",
    "a_run_follows_the_newer_config_of_the_default_branch",
  ].join("|") + ")$"),
];

// Longest-first: each test, or each set of `together`, goes to the shard with the least time so
// far. A set weighs the time of all its tests. Ties go to the lower shard and the lower identity,
// so the plan depends only on its inputs.
export function plan(tests: string[], timings: Timings, shards: number, together: RegExp[] = TOGETHER): string[][] {
  if (!Number.isSafeInteger(shards) || shards < 1) throw new Error(`Invalid shard count ${shards}.`);
  const fallback = median(tests.flatMap((test) => timings.has(test) ? [timings.get(test)!] : []));
  const units = new Map<string, string[]>();
  for (const test of tests) {
    const set = together.findIndex((pattern) => pattern.test(test));
    // A space never starts a test identity, so a set's key never names a test.
    const key = set < 0 ? test : ` ${set}`;
    units.set(key, [...(units.get(key) ?? []), test]);
  }
  const weighted = [...units.values()].map((members) => {
    members.sort();
    const seconds = members.reduce((sum, test) => sum + (timings.get(test) ?? fallback), 0);
    return { test: members[0], members, seconds };
  });
  weighted.sort((a, b) => b.seconds - a.seconds || (a.test < b.test ? -1 : a.test > b.test ? 1 : 0));
  const loads = new Array<number>(shards).fill(0);
  const result: string[][] = Array.from({ length: shards }, () => []);
  for (const { members, seconds } of weighted) {
    let least = 0;
    for (let index = 1; index < shards; index++) if (loads[index] < loads[least]) least = index;
    loads[least] += seconds;
    result[least].push(...members);
  }
  return result;
}

// A nextest filterset that matches exactly these tests: one group for each test binary.
export function filterset(tests: string[]): string {
  if (!tests.length) return "none()";
  const binaries = new Map<string, string[]>();
  for (const identity of [...tests].sort()) {
    const space = identity.indexOf(" ");
    const binary = identity.slice(0, space);
    const name = identity.slice(space + 1);
    // Rust test names hold only these characters, so they need no escaping in a filterset.
    if (space < 1 || !/^[\w:\/-]+$/.test(binary) || !/^\w+(?:::\w+)*$/.test(name)) {
      throw new Error(`Test ${JSON.stringify(identity)} has a name that shard-plan.ts cannot put in a filterset. Add escaping for it.`);
    }
    binaries.set(binary, [...(binaries.get(binary) ?? []), name]);
  }
  return [...binaries].map(([binary, names]) =>
    `(binary_id(${binary}) & (${names.map((name) => `test(=${name})`).join(" | ")}))`).join(" | ");
}

export function shardFilter(list: string, timings: Timings, shard: number, shards: number): string {
  if (!Number.isSafeInteger(shard) || shard < 1 || shard > shards) throw new Error(`Invalid shard ${shard} of ${shards}.`);
  const filter = filterset(plan([...listTests(list).keys()], timings, shards)[shard - 1]);
  const bytes = Buffer.byteLength(filter);
  if (bytes > MAX_FILTER_BYTES) {
    throw new Error(`The filterset of shard ${shard} is ${bytes} bytes, over ${MAX_FILTER_BYTES}. Add shards in ci.yml.`);
  }
  return filter;
}

// The test time that one shard aims at: the full suite on main takes about this much per shard on 12 shards.
export const TARGET_SECONDS = 480;

// How many shards the listed tests need: their total time over TARGET_SECONDS, at least 1 and at most
// `max`, and never so few that a shard's filterset outgrows MAX_FILTER_BYTES. Without timings, `max`.
export function shardCount(list: string, timings: Timings, max: number): number {
  if (!Number.isSafeInteger(max) || max < 1) throw new Error(`Invalid shard count ${max}.`);
  const tests = [...listTests(list).keys()];
  if (!timings.size) return max;
  const known = tests.flatMap((test) => timings.has(test) ? [timings.get(test)!] : []);
  const fallback = median(known);
  const total = tests.reduce((sum, test) => sum + (timings.get(test) ?? fallback), 0);
  let shards = Math.min(max, Math.max(1, Math.ceil(total / TARGET_SECONDS)));
  while (shards < max && plan(tests, timings, shards).some((part) => Buffer.byteLength(filterset(part)) > MAX_FILTER_BYTES)) {
    shards++;
  }
  return shards;
}

function count(raw: string | undefined, what: string): number {
  if (!raw || !/^[1-9]\d*$/.test(raw)) throw new Error(`Invalid ${what} ${JSON.stringify(raw)}.`);
  return Number(raw);
}

if (import.meta.main) {
  try {
    const [command, ...args] = process.argv.slice(2);
    if (command === "count" && args.length === 3) {
      const [listPath, timingsPath, rawMax] = args;
      let timings: Timings = new Map();
      try {
        timings = readTimings(readFileSync(timingsPath, "utf8"));
      } catch (error) {
        const reason = error instanceof Error ? error.message : String(error);
        console.error(`::warning::No usable test timings (${reason}). The run uses every shard.`);
      }
      const shards = shardCount(readFileSync(listPath, "utf8"), timings, count(rawMax, "shard count"));
      console.log(JSON.stringify(Array.from({ length: shards }, (_, index) => index + 1)));
    } else if (command === "timings" && args.length === 2) {
      const shards = count(args[1], "shard count");
      const timings = collectTimings(readShards(args[0], shards).map((shard) => shard!.junit!));
      const sorted = [...timings].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
      console.log(JSON.stringify(Object.fromEntries(sorted.map(([test, seconds]) => [test, Math.round(seconds * 1000) / 1000]))));
    } else if (command === "filter" && args.length === 4) {
      const [listPath, timingsPath, rawShard, rawShards] = args;
      let timings: Timings = new Map();
      try {
        timings = readTimings(readFileSync(timingsPath, "utf8"));
      } catch (error) {
        // Without timings, every test weighs the same, so the shards split by count.
        // The plan stays complete, so CI still runs every test.
        const reason = error instanceof Error ? error.message : String(error);
        console.error(`::warning::No usable test timings (${reason}). The shards split the tests by count.`);
      }
      console.log(shardFilter(readFileSync(listPath, "utf8"), timings, count(rawShard, "shard"), count(rawShards, "shard count")));
    } else {
      throw new Error("Usage: node .github/scripts/shard-plan.ts timings <dir> <shards> | filter <list.json> <timings.json> <shard> <shards> | count <list.json> <timings.json> <max>");
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Shard planning failed.");
    process.exitCode = 1;
  }
}
