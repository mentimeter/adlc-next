import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { MAX_FILTER_BYTES, TARGET_SECONDS, TOGETHER, collectTimings, filterset, plan, readTimings, shardCount, shardFilter } from "./shard-plan.ts";

const script = new URL("./shard-plan.ts", import.meta.url).pathname;

const list = (suites: Record<string, string[]>) => JSON.stringify({
  "rust-suites": Object.fromEntries(Object.entries(suites).map(([binary, names]) => [binary, {
    "binary-id": binary,
    testcases: Object.fromEntries([
      ...names.map((name) => [name, { "filter-match": { status: "matches" } }]),
      ["ignored", { "filter-match": { status: "mismatch", reason: "ignored" } }],
    ]),
  }])),
});
const junit = (suite: string, tests: Record<string, number>) =>
  `<testsuites><testsuite name="${suite}">${Object.entries(tests).map(([name, time]) =>
    `<testcase name="${name}" time="${time}" />`).join("")}</testsuite></testsuites>`;
const load = (tests: string[], timings: Map<string, number>) =>
  tests.reduce((sum, test) => sum + (timings.get(test) ?? 0), 0);

test("each test lands in exactly one shard", () => {
  const tests = Array.from({ length: 50 }, (_, index) => `bin t${index}`);
  const timings = new Map(tests.map((test, index) => [test, (index * 7) % 13]));
  for (const shards of [1, 2, 3, 7, 50, 60]) {
    const planned = plan(tests, timings, shards);
    assert.equal(planned.length, shards);
    assert.deepEqual(planned.flat().sort(), [...tests].sort());
  }
});

test("shards are balanced by time, not by count", () => {
  // Sliced by count, the two slow tests would share a shard.
  const timings = new Map([["bin slow1", 100], ["bin slow2", 100], ...Array.from({ length: 20 }, (_, i) => [`bin fast${i}`, 1] as [string, number])]);
  const planned = plan([...timings.keys()], timings, 2);
  assert.deepEqual(planned.map((tests) => load(tests, timings)), [110, 110]);
});

test("a test with no recorded time weighs the median of the known times", () => {
  const timings = new Map([["bin a", 10], ["bin b", 1], ["bin c", 1]]);
  const planned = plan(["bin a", "bin b", "bin c", "bin new1", "bin new2"], timings, 2);
  assert.deepEqual(planned, [["bin a"], ["bin b", "bin c", "bin new1", "bin new2"]]);
});

test("the plan depends only on its inputs, not on their order", () => {
  const tests = ["bin d", "bin a", "bin c", "bin b"];
  const timings = new Map([["bin a", 2], ["bin b", 2], ["bin c", 2], ["bin d", 2]]);
  assert.deepEqual(plan(tests, timings, 3), plan([...tests].reverse(), timings, 3));
});

test("the tests of a set that shares a template land in one shard, weighed as one", () => {
  const set = ["bin set::a", "bin set::b", "bin set::c"];
  const others = ["bin x", "bin y", "bin z"];
  const timings = new Map([...set, ...others].map((test) => [test, 10]));
  const together = [/^bin set::/];
  const planned = plan([...others, ...set], timings, 3, together);
  assert.deepEqual(planned.map((tests) => tests.sort()), [set, ["bin x", "bin z"], ["bin y"]]);
  assert.deepEqual(plan([...set, ...others].reverse(), timings, 3, together), planned);
  // Without the set, the plan spreads its tests over the shards.
  assert.ok(plan([...others, ...set], timings, 3, []).every((tests) => tests.length === 2));
  // The default sets hold the tests that copy the shared run states of run_passes_gate.
  const reopen = ["chat_reopen_by_the_owners_relayed_words", "chat_reopen_needs_the_requesting_chats_page_and_binds_the_round",
    "feedback_round_plan_revision_runs_the_planner_before_the_build",
    "feedback_round_reopens_a_certified_run_and_passes_gate", "reopen_recover_vectors_pass",
    "mutation_added_test_does_not_reopen_build_after_second_opinion",
    "report_of_a_failed_test_asks_the_owner_with_words_that_fit_the_failure",
    "review_without_a_fix_reruns_only_the_checks_it_needs", "signal_driven_mutation_runaway_continues_without_owner_question"]
    .map((name) => `adlc-next::passes_gate run_passes_gate::${name}`);
  const pushed = ["a_feedback_round_adopts_only_a_mechanical_conflict_resolution",
    "an_update_merge_on_origin_during_review_closes_on_a_merge_that_passes_gate"]
    .map((name) => `adlc-next::passes_gate run_passes_gate::${name}`);
  const build = ["a_late_signal_keeps_the_plan_approval_and_run_passes_verify",
    "certificate_push_failure_keeps_run_open_until_retry_publishes_both_refs",
    "checked_done_reads_once_and_runs_the_check_without_live_batches",
    "evidence_failures_keep_the_step_open_until_a_retry_records_it_once",
    "real_run_passes_verify_in_enforce_mode",
    "retry_after_base_changes_appends_new_full_digest",
    "sparse_checkout_run_finishes_with_an_absent_index_entry",
    "uncommitted_changes_refuse_done_and_write_no_statement",
    "unresolved_base_refuses_done_with_its_recovery"]
    .map((name) => `adlc-next::passes_gate run_passes_gate::${name}`);
  const move = ["a_move_from_the_core_page_moves_the_run_once",
    "a_move_that_cannot_keep_the_evidence_refuses_and_changes_nothing",
    "a_moved_run_proves_again_on_the_newer_base_and_passes_gate",
    "a_run_follows_the_newer_config_of_the_default_branch"]
    .map((name) => `adlc-next::passes_gate run_passes_gate::${name}`);
  const own = "adlc-next::passes_gate run_passes_gate::remote_reopen_binds_to_the_certificate_and_items_and_acts_once";
  const shards = plan([...reopen, ...pushed, ...build, ...move, own], new Map(), 9, TOGETHER);
  assert.deepEqual(shards.find((tests) => tests.includes(reopen[0]))!.sort(), reopen.sort());
  assert.deepEqual(shards.find((tests) => tests.includes(pushed[0]))!.sort(), pushed);
  assert.deepEqual(shards.find((tests) => tests.includes(build[0]))!.sort(), build.sort());
  assert.deepEqual(shards.find((tests) => tests.includes(move[0]))!.sort(), move.sort());
});

test("a filterset groups a shard's tests by binary", () => {
  assert.equal(filterset(["b::it x::y", "a z", "b::it w"]), "(binary_id(a) & (test(=z))) | (binary_id(b::it) & (test(=w) | test(=x::y)))");
  assert.equal(filterset(["adlc-next::bin/adlc-next x::y"]), "(binary_id(adlc-next::bin/adlc-next) & (test(=x::y)))");
  assert.equal(filterset([]), "none()");
});

test("a test name that a filterset cannot hold unescaped fails with the next step", () => {
  for (const identity of ["bin a b", "bin a)", "bin a,b", "bin a|b", "nospace", "bi(n a"]) {
    assert.throws(() => filterset([identity]), /Add escaping/, identity);
  }
});

test("a shard filter covers its share of the listed tests and skips ignored ones", () => {
  const input = list({ "core::it": ["slow", "a", "b"], core: ["c"] });
  const timings = readTimings(JSON.stringify({ "core::it slow": 30, "core::it a": 1, "core::it b": 1, "core c": 1 }));
  assert.equal(shardFilter(input, timings, 1, 2), "(binary_id(core::it) & (test(=slow)))");
  assert.equal(shardFilter(input, timings, 2, 2), "(binary_id(core) & (test(=c))) | (binary_id(core::it) & (test(=a) | test(=b)))");
});

test("timings recorded for a target before its split still plan every new test", () => {
  const input = list({
    "adlc-next::passes_gate": ["run_passes_gate::a"],
    "adlc-next::retroactive": ["retroactive::b"],
  });
  const stale = readTimings(JSON.stringify({
    "adlc-next::it run_passes_gate::a": 100,
    "adlc-next::it retroactive::b": 100,
  }));
  assert.equal(shardFilter(input, stale, 1, 1),
    "(binary_id(adlc-next::passes_gate) & (test(=run_passes_gate::a))) | (binary_id(adlc-next::retroactive) & (test(=retroactive::b)))");
});

test("invalid shard numbers and oversized filters fail", () => {
  const input = list({ bin: ["a"] });
  for (const [shard, shards] of [[0, 1], [2, 1], [1, 0]]) {
    assert.throws(() => shardFilter(input, new Map(), shard, shards), /Invalid shard/);
  }
  const many = list({ bin: Array.from({ length: MAX_FILTER_BYTES / 10 }, (_, i) => `test_${i}`) });
  assert.throws(() => shardFilter(many, new Map(), 1, 1), /Add shards in ci\.yml/);
});

test("the shard count follows the listed tests' time", () => {
  const names = Array.from({ length: 10 }, (_, i) => `t${i}`);
  const input = list({ bin: names });
  const each = (seconds: number) => new Map(names.map((name) => [`bin ${name}`, seconds]));
  const rows: [string, Map<string, number>, number, number][] = [
    ["a small selection runs on one shard", each(1), 12, 1],
    ["about TARGET_SECONDS a shard", each(TARGET_SECONDS * 0.5), 12, 5],
    ["never more than the maximum", each(TARGET_SECONDS * 3), 12, 12],
    ["no timings: every shard", new Map(), 12, 12],
    ["unknown tests weigh the median", new Map([["bin t0", TARGET_SECONDS]]), 12, 10],
  ];
  for (const [name, timings, max, expected] of rows) assert.equal(shardCount(input, timings, max), expected, name);
  // A shard's filterset must stay under the size limit, so a large selection gets more shards.
  const many = Array.from({ length: MAX_FILTER_BYTES / 10 }, (_, i) => `test_${i}`);
  const big = list({ bin: many });
  const quick = new Map(many.map((name) => [`bin ${name}`, 0.001]));
  assert.ok(shardCount(big, quick, 12) > 1);
  assert.throws(() => shardCount(input, each(1), 0), /Invalid shard count/);
});

test("the command line prints the shards to run", () => {
  const root = mkdtempSync(join(tmpdir(), "shard-plan-"));
  try {
    writeFileSync(join(root, "list.json"), list({ bin: ["a", "b"] }));
    writeFileSync(join(root, "timings.json"), JSON.stringify({ "bin a": TARGET_SECONDS, "bin b": TARGET_SECONDS }));
    const run = (timings: string) => execFileSync(process.execPath, [script, "count", "list.json", timings, "12"],
      { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
    assert.equal(run("timings.json"), "[1,2]");
    assert.equal(run("missing.json"), JSON.stringify(Array.from({ length: 12 }, (_, i) => i + 1)));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("timings JSON must map tests to non-negative seconds", () => {
  assert.deepEqual(readTimings('{"bin a": 1.5, "bin b": 0}'), new Map([["bin a", 1.5], ["bin b", 0]]));
  for (const json of ["{", "[]", "null", '{"bin a": -1}', '{"bin a": "1"}']) {
    assert.throws(() => readTimings(json), /timings JSON/, json);
  }
});

test("timings come from the JUnit reports of every shard", () => {
  const timings = collectTimings([junit("bin", { a: 1.25 }), junit("bin::it", { b: 3 })]);
  assert.deepEqual(timings, new Map([["bin a", 1.25], ["bin::it b", 3]]));
  assert.throws(() => collectTimings(['<testsuites><testsuite name="bin"><testcase name="a" /></testsuite></testsuites>']), /time attribute/);
});

test("the command line writes timings and falls back to count slicing without them", () => {
  const root = mkdtempSync(join(tmpdir(), "shard-plan-"));
  try {
    const reports: Record<string, number>[] = [{ a: 2 }, { b: 5 }];
    for (const [index, tests] of reports.entries()) {
      const folder = join(root, "artifacts", `nextest-shard-${index + 1}`);
      mkdirSync(folder, { recursive: true });
      writeFileSync(join(folder, "list.json"), list({ bin: ["a", "b"] }));
      writeFileSync(join(folder, "junit.xml"), junit("bin", tests));
    }
    const timings = execFileSync(process.execPath, [script, "timings", "artifacts", "2"], { cwd: root, encoding: "utf8" });
    assert.deepEqual(JSON.parse(timings), { "bin a": 2, "bin b": 5 });

    writeFileSync(join(root, "list.json"), list({ bin: ["a", "b", "c"] }));
    writeFileSync(join(root, "timings.json"), timings);
    const run = (timingsFile: string) => [1, 2].map((shard) => execFileSync(process.execPath,
      [script, "filter", "list.json", timingsFile, String(shard), "2"], { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim());
    // c has no time, so it weighs the median, 5 s: b and c take a shard each, and a joins b.
    assert.deepEqual(run("timings.json"), ["(binary_id(bin) & (test(=a) | test(=b)))", "(binary_id(bin) & (test(=c)))"]);
    // A missing timings file still gives a complete plan.
    assert.deepEqual(run("missing.json"), ["(binary_id(bin) & (test(=a) | test(=c)))", "(binary_id(bin) & (test(=b)))"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
