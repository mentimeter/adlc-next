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
const newSha = "b".repeat(40);
const passed = "PASSED: all required checks on aaaaaaa\n";
const timeout = "TIMEOUT after 1 min\n";
const green = ["scripts\tcompleted\tsuccess", "rust (macos-latest)\tcompleted\tsuccess"];

type Options = { runs?: string[]; headMoves?: boolean; rulesFail?: boolean; noRequiredChecks?: boolean; env?: Record<string, string> };

// A fake gh answers the required checks of main and the check runs of the PR head. Any other request,
// such as a query for open issues on main, exits 93 so the script cannot depend on it.
function check(t: TestContext, options: Options) {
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
      // With headMoves, a new commit is pushed after the first round.
      const moved = ${options.headMoves ? "true" : "false"} && fs.readFileSync(${JSON.stringify(calls)}, "utf8").split('"view"').length > 2;
      console.log(moved ? ${JSON.stringify(newSha)} : ${JSON.stringify(sha)});
    } else if (args[0] === "api" && args[1] === ${JSON.stringify(`repos/example/project/commits/${sha}/check-runs?per_page=100`)}) {
      console.log(${JSON.stringify((options.runs ?? green).join("\n"))});
    } else if (args[0] === "api" && args[1] === ${JSON.stringify(`repos/example/project/commits/${newSha}/check-runs?per_page=100`)}) {
      console.log(${JSON.stringify(green.join("\n"))});
    } else {
      process.exit(93);
    }
  `);
  chmodSync(fake, 0o755);
  // The poll loop sleeps between rounds. A fake sleep lets a pending or missing check reach the timeout at once.
  writeFileSync(join(dir, "sleep"), "#!/bin/sh\nexit 0\n");
  chmodSync(join(dir, "sleep"), 0o755);
  const result = spawnSync("bash", [script, "7", "1"], {
    encoding: "utf8", timeout: 5_000,
    env: { ...process.env, PATH: `${dir}:${process.env.PATH}`, ADLC_REPO: "example/project", ADLC_MAIN_FIX: "", ...options.env },
  });
  assert.ifError(result.error);
  assert.equal(result.stderr, "");
  const requests = readFileSync(calls, "utf8").trim().split("\n").map((line) => JSON.parse(line) as string[]);
  return { ...result, requests };
}

const cases: { name: string; options: Options; status: number; stdout: string; requests?: number }[] = [
  { name: "passing required checks pass without a query on the state of main", options: {}, status: 0, stdout: passed },
  { name: "ADLC_MAIN_FIX=1 does not change a failed check", options: { env: { ADLC_MAIN_FIX: "1" }, runs: ["scripts\tcompleted\tfailure", green[1]] }, status: 1, stdout: "FAILED: scripts (failure) on aaaaaaa\n" },
  { name: "a new head commit is checked in the next round", options: { headMoves: true, runs: [green[0], "rust (macos-latest)\tqueued\tnull"] }, status: 0, stdout: "PASSED: all required checks on bbbbbbb\n" },
  { name: "a failed required check fails", options: { runs: ["scripts\tcompleted\tfailure", green[1]] }, status: 1, stdout: "FAILED: scripts (failure) on aaaaaaa\n" },
  { name: "a cancelled required check fails", options: { runs: [green[0], "rust (macos-latest)\tcompleted\tcancelled"] }, status: 1, stdout: "FAILED: rust (macos-latest) (cancelled) on aaaaaaa\n" },
  { name: "a missing required check times out", options: { runs: [green[0]] }, status: 2, stdout: timeout },
  { name: "a pending required check times out", options: { runs: [green[0], "rust (macos-latest)\tin_progress\tnull"] }, status: 2, stdout: timeout },
  { name: "a failing required-check lookup fails fast with its cause", options: { rulesFail: true }, status: 4, stdout: "BLOCKED: could not read the required checks of main in example/project. Check gh auth and the repository name, then retry.\n", requests: 1 },
  { name: "no required checks fails instead of passing at once", options: { noRequiredChecks: true }, status: 4, stdout: "BLOCKED: main in example/project has no required checks, so there is nothing to wait for. Check the branch rules and the repository name, then retry.\n", requests: 1 },
];

for (const row of cases) {
  test(`wait-checks: ${row.name}`, { skip }, (t) => {
    const result = check(t, row.options);
    assert.equal(result.status, row.status);
    assert.equal(result.stdout, row.stdout);
    if (row.requests !== undefined) assert.equal(result.requests.length, row.requests);
    const known = (args: string[]) => args[0] === "pr" || args[1] === "repos/example/project/rules/branches/main" || args[1]?.includes("/check-runs?");
    assert.ok(result.requests.every(known), `unexpected gh request: ${JSON.stringify(result.requests.find((args) => !known(args)))}`);
  });
}
