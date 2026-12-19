import assert from "node:assert/strict";
import test from "node:test";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { checkCoverage, readShards } from "./shard-coverage.ts";

const list = (names = ["first", "second", "third", "fourth"]) => JSON.stringify({
  "rust-suites": {
    suite: {
      "binary-id": "example::suite",
      testcases: Object.fromEntries([
        ...names.map((name) => [name, { "filter-match": { status: "matches" } }]),
        ["ignored", { "filter-match": { status: "mismatch", reason: "ignored" } }],
      ]),
    },
  },
});
const junit = (...names: string[]) => `<testsuites><testsuite name="example::suite">${names.map((name) =>
  `<testcase name="${name}" />`).join("")}</testsuite></testsuites>`;
const shards = () => [
  { list: list(), junit: junit("first", "second") },
  { list: list(), junit: junit("third", "fourth") },
];

test("all shards cover the filtered full list exactly once", () => {
  assert.deepEqual(checkCoverage(shards(), 2), { expected: 4, actual: 4, shards: 2 });
});

const setup = (body = "") =>
  `<testsuite name="@setup-script:git-isolation"><testcase name="git-isolation">${body}</testcase></testsuite>`;

test("a setup script in each shard is not counted as a test", () => {
  const input = shards();
  for (const shard of input) shard.junit = shard.junit.replace("<testsuites>", `<testsuites>${setup()}`);
  assert.deepEqual(checkCoverage(input, 2), { expected: 4, actual: 4, shards: 2 });
});

test("a failed setup script fails", () => {
  const input = shards();
  input[1].junit = input[1].junit.replace("<testsuites>", `<testsuites>${setup('<failure message="exit 1" />')}`);
  assert.throws(() => checkCoverage(input, 2), /failure element/);
});

test("a missing test names its identity", () => {
  const input = shards();
  input[1].junit = junit("third");
  assert.throws(() => checkCoverage(input, 2), /example::suite fourth/);
});

test("a duplicate test names its identity", () => {
  const input = shards();
  input[1].junit = junit("third", "fourth", "first");
  assert.throws(() => checkCoverage(input, 2), /example::suite first/);
});

test("a test outside the full list fails", () => {
  const input = shards();
  input[1].junit = junit("third", "fourth", "extra");
  assert.throws(() => checkCoverage(input, 2), /example::suite extra/);
});

test("a missing shard or file fails", () => {
  assert.throws(() => checkCoverage([shards()[0], undefined], 2), /shard 2/i);
  assert.throws(() => checkCoverage([shards()[0], { list: undefined, junit: junit("third") }], 2), /shard 2/i);
  assert.throws(() => checkCoverage([shards()[0], { list: list(), junit: undefined }], 2), /shard 2/i);
});

test("each shard must list the same full suite", () => {
  const input = shards();
  input[1].list = list(["first", "second", "third", "different"]);
  assert.throws(() => checkCoverage(input, 2), /list.*differ/i);
});

test("an empty JUnit fails even when other shards cover the list", () => {
  const input = shards();
  input[0].junit = junit();
  input[1].junit = junit("first", "second", "third", "fourth");
  assert.throws(() => checkCoverage(input, 2), /empty|zero/i);
});

test("malformed XML and JSON fail closed", () => {
  for (const xml of ["<testsuites>", '<testsuites><testsuite name="example::suite"><testcase name="first"></testsuite></testsuites>', '<testsuites><testsuite name="a"><testcase name="x &broken;" /></testsuite></testsuites>']) {
    const input = shards();
    input[0].junit = xml;
    assert.throws(() => checkCoverage(input, 2), /xml|junit/i);
  }
  for (const json of ["{", "{}", '{"rust-suites":{"suite":{}}}']) {
    const input = shards();
    input[0].list = json;
    assert.throws(() => checkCoverage(input, 2), /json|list/i);
  }
});

test("JUnit failures and errors never count as passing coverage", () => {
  for (const tag of ["failure", "error", "skipped"]) {
    const input = shards();
    input[0].junit = `<testsuites><testsuite name="example::suite"><testcase name="first"><${tag}/></testcase><testcase name="second"/></testsuite></testsuites>`;
    assert.throws(() => checkCoverage(input, 2), /failure|error|skipped/i);
  }
});

test("the expected shard count is enforced", () => {
  assert.throws(() => checkCoverage(shards(), 1), /shard.*count/i);
  assert.throws(() => checkCoverage(shards(), 3), /shard.*count/i);
  assert.throws(() => checkCoverage(shards(), 0), /shard.*count/i);
});

test("JUnit XML entities decode into the same test identities as JSON", () => {
  const names = ["a & b", "a < b"];
  const input = [
    { list: list(names), junit: junit("a &amp; b") },
    { list: list(names), junit: junit("a &lt; b") },
  ];
  assert.deepEqual(checkCoverage(input, 2), { expected: 2, actual: 2, shards: 2 });
});

test("shard artifacts are read only from inside the given root", () => {
  const root = mkdtempSync(join(tmpdir(), "shard-root-"));
  const outside = mkdtempSync(join(tmpdir(), "shard-outside-"));
  try {
    const folder = join(root, "artifacts", "nextest-shard-1");
    mkdirSync(folder, { recursive: true });
    writeFileSync(join(folder, "list.json"), "{}");
    writeFileSync(join(folder, "junit.xml"), "<testsuites/>");
    assert.deepEqual(readShards(join(root, "artifacts"), 1, root), [{ list: "{}", junit: "<testsuites/>" }]);
    assert.throws(() => readShards(outside, 1, root), /outside/);
    writeFileSync(join(outside, "secret.json"), "{}");
    rmSync(join(folder, "list.json"));
    symlinkSync(join(outside, "secret.json"), join(folder, "list.json"));
    assert.throws(() => readShards(join(root, "artifacts"), 1, root), /outside/);
  } finally {
    rmSync(root, { recursive: true, force: true });
    rmSync(outside, { recursive: true, force: true });
  }
});

test("one shard artifact is read when its files are directly in the folder", () => {
  const root = mkdtempSync(join(tmpdir(), "shard-root-"));
  try {
    const dir = join(root, "artifacts");
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, "list.json"), "{}");
    writeFileSync(join(dir, "junit.xml"), "<testsuites/>");
    assert.deepEqual(readShards(dir, 1, root), [{ list: "{}", junit: "<testsuites/>" }]);
    assert.throws(() => readShards(dir, 2, root), /Shard count mismatch: expected 2 artifacts, got 0/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
