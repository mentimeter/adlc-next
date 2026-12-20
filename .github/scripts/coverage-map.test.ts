import assert from "node:assert/strict";
import test from "node:test";
import { attribute, buildMap, functionSpans, GRACE, listed, WRITEBACK, reachedFiles, type CoverageMap, type ShardRows } from "./coverage-map.ts";

const root = "/work/repo";
const second = 1_000_000_000n;

test("an orphan's counters count for every test that ran while its process wrote them", () => {
  const windows = new Map<string, [bigint, bigint]>([["one", [10n * second, 20n * second]], ["two", [15n * second, 40n * second]]]);
  const late = 200n * second;
  windows.set("late", [late, late + second]);
  // Each row: a name, when the orphan's file was born and changed last (0 for no birth time), the time that a write
  // can come after the last change, and its tests.
  const rows: [string, bigint, bigint, bigint, string[]][] = [
    ["during one test", 11n * second, 12n * second, 0n, ["one"]],
    ["during two tests", 16n * second, 18n * second, 0n, ["one", "two"]],
    ["at the start of a test", 10n * second, 10n * second, 0n, ["one"]],
    ["born in one test and written in the other", 12n * second, 30n * second, 0n, ["one", "two"]],
    ["just after a test, within the grace", 20n * second + GRACE, 20n * second + GRACE, 0n, ["one", "two"]],
    ["after every test", 201n * second + GRACE + 1n, 202n * second + GRACE, 0n, []],
    ["before every test, as a test list run", 4n * second, 5n * second, 0n, []],
    ["with no birth time: from before every test", 0n, 12n * second, 0n, ["one"]],
    ["with no birth time, written in a later test", 0n, 30n * second, 0n, ["one", "two"]],
    ["written back late: every test that started before the writes could end, and not the late test", 11n * second, 12n * second, WRITEBACK, ["one", "two"]],
    ["written back late, and long before a test", 4n * second, 5n * second, WRITEBACK, ["one", "two"]],
  ];
  assert.ok(12n * second + WRITEBACK < late, "the late test starts after the write-back time");
  for (const [name, born, written, writeback, tests] of rows) {
    const found = attribute([{ path: "orphan.profraw", born, written }], windows, writeback);
    assert.deepEqual([...found.keys()].sort(), tests, name);
  }
  assert.deepEqual([...attribute([{ path: "orphan.profraw", born: 11n * second, written: 12n * second }], windows).keys()].sort(), ["one", "two"]);
});

test("a test reaches the workspace files of which at least one region ran", () => {
  const summary = (filename: string, covered: number) => ({ filename, summary: { regions: { covered } } });
  const report = { data: [{ files: [
    summary(`${root}/crates/a/src/lib.rs`, 3), summary(`${root}/crates/a/src/cold.rs`, 0),
    summary("/rustc/abc/library/std/src/io.rs", 9), summary(`${root}/scripts/x.rs`, 1), summary("/home/cargo/registry/serde/src/lib.rs", 4),
    // A file that a `#[path]` attribute takes from another folder, and one outside the workspace.
    summary(`${root}/crates/b/tests/it/../../../a/src/shared.rs`, 1), summary(`${root}/crates/../../outside/src/lib.rs`, 2),
  ] }] };
  assert.deepEqual(reachedFiles(report, root), ["crates/a/src/lib.rs", "crates/a/src/shared.rs"]);
});

test("a file's function spans come from the regions of its own file, merged where they overlap", () => {
  const region = (first: number, last: number, file = 0) => [first, 1, last, 2, 0, file, 0, 0];
  const fn = (filename: string, ...regions: number[][]) => ({ filenames: [filename, `${root}/crates/a/src/other.rs`], regions });
  const report = { data: [{ functions: [
    fn(`${root}/crates/a/src/lib.rs`, region(10, 12), region(11, 20), region(90, 99, 1)),
    // A closure inside the function, and the same generic function again.
    fn(`${root}/crates/a/src/lib.rs`, region(14, 16)),
    fn(`${root}/crates/a/src/lib.rs`, region(10, 20)),
    fn(`${root}/crates/a/src/lib.rs`, region(30, 35)),
    fn(`${root}/crates/a/src/lib.rs`, region(35, 40)),
    fn("/rustc/abc/library/core/src/option.rs", region(1, 5)),
    // The same file by another path, through a `#[path]` attribute.
    fn(`${root}/crates/b/src/../../a/src/lib.rs`, region(50, 60)),
  ] }] };
  assert.deepEqual(functionSpans(report, root), { "crates/a/src/lib.rs": [[10, 20], [30, 40], [50, 60]] });
});

test("the list gives the tests that run and every binary that they can start", () => {
  const list = {
    "rust-build-meta": { "target-directory": "/", "non-test-binaries": { "adlc-core": [{ name: "adlc-next", path: "bin/sh" }] } },
    "rust-suites": {
      "adlc-core::it": {
        "binary-id": "adlc-core::it", "binary-path": "/bin/ls",
        testcases: {
          "cli::runs": { ignored: false, "filter-match": { status: "matches" } },
          "cli::slow": { ignored: true, "filter-match": { status: "matches" } },
          "cli::other": { ignored: false, "filter-match": { status: "mismatch" } },
        },
      },
    },
  };
  assert.deepEqual(listed(JSON.stringify(list)), { tests: ["adlc-core::it cli::runs"], binaries: { "adlc-core::it": "/bin/ls" }, objects: ["/bin/sh"] });
  assert.throws(() => listed(JSON.stringify({ "rust-suites": {} })), /holds no test/);
});

test("the map joins the shards and the run before, and holds only the crates whose every test ended", () => {
  const commit = "a".repeat(40);
  const before = "b".repeat(40);
  const tests = ["one one_unit", "one::it module::first", "two two_unit"];
  const spans: ShardRows["spans"] = { "crates/one/src/lib.rs": [[1, 9]], "crates/one/src/cold.rs": [[1, 3]], "crates/two/src/lib.rs": [[1, 4]] };
  const shards: ShardRows[] = [
    { tests: { "one one_unit": ["crates/one/src/lib.rs"] }, spans },
    { tests: { "one::it module::first": ["crates/one/src/lib.rs", "crates/two/src/lib.rs"] }, spans: {} },
  ];
  const fresh = buildMap(commit, tests, shards);
  // two_unit has no row: its shard did not end, so crate two is not complete.
  assert.deepEqual(fresh.map, {
    version: 1, commit, commits: [commit], crates: ["one"], tests,
    files: { "crates/one/src/lib.rs": [0, 1], "crates/one/src/cold.rs": [], "crates/two/src/lib.rs": [1] },
    spans,
  } satisfies CoverageMap);
  assert.deepEqual(Object.keys(fresh.rows.tests), ["one one_unit", "one::it module::first"]);
  // The run before reached cold.rs from first, and a file and a test that are gone. Each row keeps both runs.
  const previous = {
    map: { ...fresh.map, commit: before },
    rows: { tests: { "one::it module::first": ["crates/one/src/cold.rs", "crates/one/src/gone.rs"], "one::it module::removed": ["crates/one/src/lib.rs"] }, spans },
  };
  const joined = buildMap(commit, tests, [...shards, { tests: { "two two_unit": [] }, spans: {} }], previous);
  assert.deepEqual(joined.map.commits, [commit, before]);
  assert.deepEqual(joined.map.crates, ["one", "two"]);
  assert.deepEqual(joined.map.files, { "crates/one/src/lib.rs": [0, 1], "crates/one/src/cold.rs": [1], "crates/two/src/lib.rs": [1] });
  // The rows of this run alone, for the run after.
  assert.deepEqual(joined.rows.tests["one::it module::first"], ["crates/one/src/lib.rs", "crates/two/src/lib.rs"]);
});
