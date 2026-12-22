import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { filesThatRan, invert, union } from "./coverage-map.ts";

const root = "/work/repo";
// One file of `llvm-cov export --summary-only`, with the regions that ran.
const file = (filename: string, covered: number) => ({ filename, summary: { regions: { count: 9, covered } } });

// Each row: a name, the exported files, and the library files that ran.
const exportCases: [string, ReturnType<typeof file>[], string[]][] = [
  ["a library file that ran", [file(`${root}/crates/a/src/lib.rs`, 3)], ["crates/a/src/lib.rs"]],
  ["a library file whose regions did not run", [file(`${root}/crates/a/src/lib.rs`, 0)], []],
  ["test code and a test module of the library", [
    file(`${root}/crates/a/tests/it/main.rs`, 2), file(`${root}/crates/a/src/parse_tests.rs`, 2), file(`${root}/crates/a/src/x/tests.rs`, 1),
  ], []],
  ["a dependency and the standard library", [
    file("/home/user/.cargo/registry/src/index/serde-1.0.0/src/lib.rs", 4), file("/rustc/abc/library/std/src/io.rs", 1),
  ], []],
  ["a build script and files of two crates, sorted", [
    file(`${root}/crates/b/build.rs`, 1), file(`${root}/crates/b/src/deep/mod.rs`, 1), file(`${root}/crates/a/src/lib.rs`, 1),
  ], ["crates/a/src/lib.rs", "crates/b/src/deep/mod.rs"]],
];

test("the export of one test gives the library files that ran", () => {
  for (const [name, files, ran] of exportCases) assert.deepEqual(filesThatRan({ data: [{ files }] }, root), ran, name);
  assert.throws(() => filesThatRan({}, root), /llvm-cov export gave no data/);
});

test("rows invert into each file's sorted tests, and two runs join test by test", () => {
  const first = { "a::it z::one": ["crates/a/src/lib.rs"], "a a::tests::two": ["crates/a/src/lib.rs", "crates/a/src/b.rs"] };
  assert.deepEqual(invert(first), {
    "crates/a/src/b.rs": ["a a::tests::two"],
    "crates/a/src/lib.rs": ["a a::tests::two", "a::it z::one"],
  });
  // A flaky test ran b.rs in the first run only; it keeps b.rs.
  const second = { "a a::tests::two": ["crates/a/src/lib.rs"], "a::it z::three": ["crates/a/src/c.rs"] };
  assert.deepEqual(union(first, second), {
    "a::it z::one": ["crates/a/src/lib.rs"],
    "a a::tests::two": ["crates/a/src/b.rs", "crates/a/src/lib.rs"],
    "a::it z::three": ["crates/a/src/c.rs"],
  });
});

test("join writes the map of every shard, joined with the run before", () => {
  const folder = mkdtempSync(join(tmpdir(), "coverage-map-"));
  const script = join(import.meta.dirname, "coverage-map.ts");
  try {
    writeFileSync(join(folder, "rows-1.json"), JSON.stringify({ "a a::tests::one": ["crates/a/src/lib.rs"] }));
    writeFileSync(join(folder, "rows-2.json"), JSON.stringify({ "a::it z::two": ["crates/a/src/b.rs"] }));
    const join2 = (commit: string, ...rows: string[]) =>
      execFileSync("node", [script, "join", commit, folder, ...rows.map((name) => join(folder, name))], { encoding: "utf8" });
    join2("a".repeat(40), "rows-1.json", "rows-2.json");
    const read = (name: string) => JSON.parse(readFileSync(join(folder, name), "utf8"));
    assert.deepEqual(read("map.json"), {
      commit: "a".repeat(40), files: { "crates/a/src/b.rs": ["a::it z::two"], "crates/a/src/lib.rs": ["a a::tests::one"] },
    });
    // The next run: z::two no longer ran b.rs, but the map keeps it from the run before. latest.json holds this run.
    writeFileSync(join(folder, "rows-1.json"), JSON.stringify({ "a::it z::two": ["crates/a/src/lib.rs"] }));
    join2("b".repeat(40), "rows-1.json");
    assert.deepEqual(read("map.json"), {
      commit: "b".repeat(40), files: { "crates/a/src/b.rs": ["a::it z::two"], "crates/a/src/lib.rs": ["a a::tests::one", "a::it z::two"] },
    });
    assert.deepEqual(read("latest.json"), { "a::it z::two": ["crates/a/src/lib.rs"] });
    assert.throws(() => execFileSync("node", [script, "join", "main", folder], { stdio: "pipe" }), /full commit/);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
});
