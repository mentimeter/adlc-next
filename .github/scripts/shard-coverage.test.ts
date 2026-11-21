import assert from "node:assert/strict";
import test from "node:test";
import { checkCoverage } from "./shard-coverage.ts";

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
