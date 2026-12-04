import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import type { TestContext } from "node:test";

const script = fileURLToPath(new URL("../../scripts/wait-checks.sh", import.meta.url));
const skip = process.platform === "win32" ? "wait-checks.sh needs bash and a POSIX executable on PATH" : false;
const sha = "a".repeat(40);
const blocked = "BLOCKED: main is red (#42): main: scripts failed at aaaaaaa. Fix or revert first, or set ADLC_MAIN_FIX=1 if this pull request is the fix.\n";
const passed = "PASSED: all required checks on aaaaaaa\n";

function check(t: TestContext, options: {
  issues?: unknown[]; bypass?: string; queryFails?: boolean; checkFails?: boolean;
  rulesFail?: boolean; noRequiredChecks?: boolean;
} = {}) {
  const dir = mkdtempSync(join(tmpdir(), "wait-checks-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const calls = join(dir, "calls.jsonl");
  const fake = join(dir, "gh");
  writeFileSync(fake, `#!${process.execPath}
    const fs = require("node:fs");
    const args = process.argv.slice(2);
    fs.appendFileSync(${JSON.stringify(calls)}, JSON.stringify(args) + "\\n");
    const jq = args.indexOf("--jq");
    if (jq < 0 || !args[jq + 1]) process.exit(91);
    if (args[0] === "api" && args[1] === "repos/example/project/rules/branches/main") {
      ${options.rulesFail ? "process.exit(1);" : ""}
      ${options.noRequiredChecks ? "" : 'console.log("scripts\\nrust (macos-latest)");'}
    } else if (args[0] === "pr" && args[1] === "view" && args[2] === "7" && args[3] === "-R" && args[4] === "example/project") {
      console.log(${JSON.stringify(sha)});
    } else if (args[0] === "api" && args[1] === ${JSON.stringify(`repos/example/project/commits/${sha}/check-runs?per_page=100`)}) {
      console.log("scripts\\tcompleted\\t${options.checkFails ? "failure" : "success"}\\nrust (macos-latest)\\tcompleted\\tsuccess");
    } else if (args[0] === "api" && args[1] === "repos/example/project/issues?state=open&labels=main-red&per_page=100") {
      ${options.queryFails ? "process.exit(1);" : ""}
      // Apply the real jq filter, including dropping pull requests and taking the first issue.
      if (!args[jq + 1].includes("pull_request")) process.exit(92);
      const first = ${JSON.stringify(options.issues ?? [])}.filter((issue) => !issue.pull_request)[0];
      if (first) console.log(first.number + "\\t" + first.title);
    } else {
      process.exit(93);
    }
  `);
  chmodSync(fake, 0o755);
  const result = spawnSync("bash", [script, "7", "1"], {
    encoding: "utf8", timeout: 5_000,
    env: { ...process.env, PATH: `${dir}:${process.env.PATH}`, ADLC_REPO: "example/project", ADLC_MAIN_FIX: options.bypass ?? "" },
  });
  assert.ifError(result.error);
  assert.equal(result.stderr, "");
  const requests = readFileSync(calls, "utf8").trim().split("\n").map((line) => JSON.parse(line) as string[]);
  return { ...result, requests };
}

test("wait-checks blocks with the first open main-red issue", { skip }, (t) => {
  const result = check(t, { issues: [{ number: 42, title: "main: scripts failed at aaaaaaa" }, { number: 43, title: "other" }] });
  assert.equal(result.status, 3);
  assert.equal(result.stdout, blocked);
});

test("ADLC_MAIN_FIX=1 skips the main check for a fixing pull request", { skip }, (t) => {
  const result = check(t, { bypass: "1", queryFails: true });
  assert.equal(result.status, 0);
  assert.equal(result.stdout, passed);
  assert.ok(result.requests.every((args) => !args[1]?.includes("/issues?")));
});

test("no open issue lets required checks pass", { skip }, (t) => {
  const result = check(t);
  assert.equal(result.status, 0);
  assert.equal(result.stdout, passed);
});

test("a labelled pull request is ignored", { skip }, (t) => {
  const result = check(t, { issues: [{ number: 41, title: "unrelated", pull_request: {} }] });
  assert.equal(result.status, 0);
  assert.equal(result.stdout, passed);
});

test("a labelled pull request does not hide a later issue", { skip }, (t) => {
  const result = check(t, { issues: [{ number: 41, title: "unrelated", pull_request: {} }, { number: 42, title: "main: scripts failed at aaaaaaa" }] });
  assert.equal(result.status, 3);
  assert.equal(result.stdout, blocked);
});

test("a failed required check keeps the existing FAILED behaviour", { skip }, (t) => {
  const result = check(t, { checkFails: true });
  assert.equal(result.status, 1);
  assert.equal(result.stdout, "FAILED: scripts (failure) on aaaaaaa\n");
  assert.ok(result.requests.every((args) => !args[1]?.includes("/issues?")));
});

test("a failing issue query fails closed with a next action", { skip }, (t) => {
  const result = check(t, { queryFails: true });
  assert.equal(result.status, 3);
  assert.equal(result.stdout, "BLOCKED: could not check whether main is red. Check gh auth and retry, or set ADLC_MAIN_FIX=1 if this pull request is the fix.\n");
});

test("only the exact bypass value 1 skips the main check", { skip }, (t) => {
  const result = check(t, { bypass: "true", issues: [{ number: 42, title: "main: scripts failed at aaaaaaa" }] });
  assert.equal(result.status, 3);
  assert.equal(result.stdout, blocked);
});

test("a failing required-check lookup fails fast with its cause", { skip }, (t) => {
  const result = check(t, { rulesFail: true });
  assert.equal(result.status, 4);
  assert.equal(result.stdout, "BLOCKED: could not read the required checks of main in example/project. Check gh auth and the repository name, then retry.\n");
  assert.equal(result.requests.length, 1);
});

test("no required checks fails instead of passing at once", { skip }, (t) => {
  const result = check(t, { noRequiredChecks: true });
  assert.equal(result.status, 4);
  assert.equal(result.stdout, "BLOCKED: main in example/project has no required checks, so there is nothing to wait for. Check the branch rules and the repository name, then retry.\n");
  assert.equal(result.requests.length, 1);
});
