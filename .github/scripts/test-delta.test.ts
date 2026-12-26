import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { MAX_NAMED, THRESHOLD_SECONDS, formatSummary, formatWarning, testDelta } from "./test-delta.ts";

const script = new URL("./test-delta.ts", import.meta.url).pathname;

const junit = (suite: string, tests: Record<string, number>) =>
  `<testsuites><testsuite name="${suite}">${Object.entries(tests).map(([name, time]) =>
    `<testcase name="${name}" time="${time}" />`).join("")}</testsuite></testsuites>`;

const timings = (entries: Record<string, number>) => new Map(Object.entries(entries));

// Writes one shard artifact under root/artifacts and returns the artifacts folder.
function artifacts(root: string, shards: Record<string, number>[], xml?: string): string {
  const dir = join(root, "artifacts");
  for (const [index, tests] of shards.entries()) {
    const folder = join(dir, `nextest-shard-${index + 1}`);
    mkdirSync(folder, { recursive: true });
    writeFileSync(join(folder, "list.json"), "{}");
    writeFileSync(join(folder, "junit.xml"), xml ?? junit("bin", tests));
  }
  return dir;
}

function runCli(cwd: string, args: string[], env: NodeJS.ProcessEnv = {}) {
  return spawnSync(process.execPath, [script, ...args], {
    cwd,
    encoding: "utf8",
    env: { ...process.env, GITHUB_STEP_SUMMARY: "", ...env },
  });
}

test("a change under the threshold prints no warning", () => {
  const result = testDelta(timings({ "bin slow": 25 }), timings({ "bin slow": 10 }));
  assert.equal(result.added, 15);
  assert.equal(formatWarning(result), undefined);
  assert.equal(formatSummary(result), undefined);
});

test("exactly the threshold prints no warning, one millisecond over prints one", () => {
  const atLimit = testDelta(timings({ "bin a": THRESHOLD_SECONDS }), timings({}));
  assert.equal(atLimit.added, THRESHOLD_SECONDS);
  assert.equal(formatWarning(atLimit), undefined);
  const over = testDelta(timings({ "bin a": THRESHOLD_SECONDS + 0.001 }), timings({}));
  assert.equal(formatWarning(over)?.startsWith(`::warning title=Test time added over ${THRESHOLD_SECONDS} s::`), true);
});

test("new tests count their full time and slower tests count their increase, slowest first", () => {
  const result = testDelta(
    timings({ "bin slower": 40, "bin new": 15, "bin medium": 12, "bin unchanged": 100 }),
    timings({ "bin slower": 10, "bin medium": 2, "bin unchanged": 100 }),
  );
  assert.equal(result.added, 55);
  assert.deepEqual(result.increases.map((increase) => [increase.identity, increase.added]), [
    ["bin slower", 30],
    ["bin new", 15],
    ["bin medium", 10],
  ]);
  const warning = formatWarning(result);
  assert.ok(warning);
  const order = ["bin slower (+30 s)", "bin new (+15 s)", "bin medium (+10 s)"].map((text) => warning.indexOf(text));
  assert.ok(order.every((index) => index !== -1), warning);
  assert.deepEqual(order, [...order].sort((a, b) => a - b));
  const summary = formatSummary(result);
  assert.ok(summary);
  assert.ok(summary.indexOf("bin slower") < summary.indexOf("bin new"));
  assert.ok(summary.indexOf("bin new") < summary.indexOf("bin medium"));
});

test("faster and deleted tests do not subtract from the added time", () => {
  const result = testDelta(
    timings({ "bin faster": 10, "bin kept": 5 }),
    timings({ "bin faster": 50, "bin deleted": 100 }),
  );
  assert.equal(result.added, 5);
  assert.deepEqual(result.increases.map((increase) => increase.identity), ["bin kept"]);
});

test("the warning names at most the ten slowest tests, with a stable tie order", () => {
  const tests = Object.fromEntries(Array.from({ length: MAX_NAMED + 5 }, (_, index) => [`bin t${index}`, index + 1]));
  const result = testDelta(timings(tests), timings({}));
  assert.equal(result.added, testsTotal(tests));
  const warning = formatWarning(result);
  assert.ok(warning);
  assert.match(warning, /and 5 more\.$/);
  const named = [...warning.matchAll(/bin t(\d+)/g)].map((match) => Number(match[1]));
  assert.deepEqual(named, Array.from({ length: MAX_NAMED }, (_, index) => MAX_NAMED + 5 - 1 - index));
  assert.ok(warning.indexOf("bin t14") < warning.indexOf("bin t13"));
});

function testsTotal(tests: Record<string, number>): number {
  return Object.values(tests).reduce((sum, seconds) => sum + seconds, 0);
}

test("the command line warns over the threshold and exits 0", () => {
  const root = mkdtempSync(join(tmpdir(), "test-delta-"));
  try {
    const dir = artifacts(root, [{ slow: 40, new: 20 }]);
    const baseline = join(root, "timings.json");
    const summary = join(root, "summary.md");
    writeFileSync(baseline, JSON.stringify({ "bin slow": 10 }));
    const run = runCli(root, [dir, "1", baseline], { GITHUB_STEP_SUMMARY: summary });
    assert.equal(run.status, 0, run.stderr);
    assert.match(run.stdout, /^::warning title=Test time added over 30 s::/m);
    assert.match(run.stdout, /bin slow \(\+30 s\), bin new \(\+20 s\)/);
    const written = readFileSync(summary, "utf8");
    assert.match(written, /### Added test time/);
    assert.match(written, /bin slow/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the command line stays quiet under the threshold and exits 0", () => {
  const root = mkdtempSync(join(tmpdir(), "test-delta-"));
  try {
    const dir = artifacts(root, [{ a: 10 }]);
    const baseline = join(root, "timings.json");
    writeFileSync(baseline, JSON.stringify({ "bin a": 5 }));
    const run = runCli(root, [dir, "1", baseline]);
    assert.equal(run.status, 0, run.stderr);
    assert.doesNotMatch(run.stdout, /::warning/);
    assert.match(run.stdout, /Added test time: 5 s/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("missing baseline timings print a notice and exit 0", () => {
  const root = mkdtempSync(join(tmpdir(), "test-delta-"));
  try {
    const dir = artifacts(root, [{ new: 100 }]);
    const run = runCli(root, [dir, "1", join(root, "missing.json")]);
    assert.equal(run.status, 0, run.stderr);
    assert.match(run.stdout, /^::notice title=Test time delta not checked::/m);
    assert.doesNotMatch(run.stdout, /::warning/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("malformed JUnit XML fails closed", () => {
  const root = mkdtempSync(join(tmpdir(), "test-delta-"));
  try {
    const dir = artifacts(root, [{}], "<testsuites><testsuite name=\"bin\"><testcase name=\"a\" time=\"1\"></testsuite></testsuites>");
    const baseline = join(root, "timings.json");
    writeFileSync(baseline, "{}");
    const run = runCli(root, [dir, "1", baseline]);
    assert.notEqual(run.status, 0);
    assert.match(run.stderr, /JUnit XML/i);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("malformed baseline JSON fails closed", () => {
  const root = mkdtempSync(join(tmpdir(), "test-delta-"));
  try {
    const dir = artifacts(root, [{ a: 1 }]);
    const baseline = join(root, "timings.json");
    writeFileSync(baseline, "{");
    const run = runCli(root, [dir, "1", baseline]);
    assert.notEqual(run.status, 0);
    assert.match(run.stderr, /timings JSON/i);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
