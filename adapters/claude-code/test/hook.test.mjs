// Runs hook.mjs against stub cores. The stub core is Node itself: `node hook <event>` runs the file `hook`
// in the current folder, so the test needs no executable script and works on every platform.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const HOOK = join(import.meta.dirname, "..", "hook.mjs");
const RUN = "T-01J0000000000000000000000A";
const DENY = {
  hookSpecificOutput: { hookEventName: "PreToolUse", permissionDecision: "deny", permissionDecisionReason: "adlc-next: No." },
};

// Runs hook.mjs for `event` with a stub core that prints `stdout` and exits with `status`.
function hook({ event = "pre-tool-use", tool = "Bash", status = 0, stdout = "", openRun = true, gitHead = true, script, preload, env: extra = {} }) {
  const dir = mkdtempSync(join(tmpdir(), "adlc-claude-hook-"));
  try {
    if (openRun) mkdirSync(join(dir, ".git", "adlc-next", "runs", RUN), { recursive: true });
    else mkdirSync(join(dir, ".git"));
    // A real Git folder has a HEAD file. The outage check fails closed without one.
    if (gitHead) writeFileSync(join(dir, ".git", "HEAD"), "ref: refs/heads/main\n");
    writeFileSync(
      join(dir, "hook"),
      script ?? `process.stdout.write(${JSON.stringify(stdout)});process.exit(${status});\n`,
    );
    const env = { ...process.env, ADLC_NEXT_BIN: process.execPath, CLAUDE_PROJECT_DIR: dir };
    delete env.GIT_DIR;
    delete env.ADLC_NEXT_EVAL;
    delete env.GIT_COMMON_DIR;
    delete env.NODE_OPTIONS;
    Object.assign(env, extra);
    // A preload module runs in the hook process before hook.mjs, for example to make it throw.
    const flags = [];
    if (preload) {
      writeFileSync(join(dir, "preload.mjs"), preload);
      flags.push("--import", pathToFileURL(join(dir, "preload.mjs")).href);
    }
    const out = spawnSync(process.execPath, [...flags, HOOK, event], {
      cwd: dir,
      env,
      input: JSON.stringify({ session_id: "s-1", tool_name: tool, tool_input: {} }),
      encoding: "utf8",
    });
    return { status: out.status, stdout: out.stdout.trim(), stderr: out.stderr };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function decision(stdout) {
  return JSON.parse(stdout).hookSpecificOutput.permissionDecision;
}

test("a core deny decision passes through unchanged", () => {
  const out = hook({ stdout: `${JSON.stringify(DENY)}\n` });
  assert.equal(out.status, 0);
  assert.deepEqual(JSON.parse(out.stdout), DENY);
});

test("a silent core allow passes through", () => {
  const out = hook({ stdout: "" });
  assert.equal(out.status, 0);
  assert.equal(out.stdout, "");
});

test("a core that exits 1 on pre-tool-use is an outage and denies with an open run", () => {
  const out = hook({ status: 1, stdout: "" });
  assert.equal(out.status, 0);
  assert.equal(decision(out.stdout), "deny");
});

test("a core that exits 2 or more on pre-tool-use is an outage and denies with an open run", () => {
  for (const status of [2, 101]) {
    const out = hook({ status, stdout: JSON.stringify(DENY) });
    assert.equal(out.status, 0, `exit ${status}`);
    assert.equal(decision(out.stdout), "deny", `exit ${status}`);
    assert.match(out.stdout, /adlc-next is unavailable/);
  }
});

test("garbage or a non-deny decision on exit 0 is an outage and denies with an open run", () => {
  const allow = { hookSpecificOutput: { hookEventName: "PreToolUse", permissionDecision: "allow" } };
  for (const stdout of ["garbage", "{}", "null", "[]", JSON.stringify(allow), `${JSON.stringify(DENY)} trailing`]) {
    const out = hook({ stdout });
    assert.equal(out.status, 0, stdout);
    assert.equal(decision(out.stdout), "deny", stdout);
    assert.match(out.stdout, /adlc-next is unavailable/, stdout);
  }
});

test("a message for the person alone passes through, and nothing else rides with it", () => {
  const message = { systemMessage: "adlc-next: the plan that this prompt approves." };
  const out = hook({ stdout: `${JSON.stringify(message)}\n` });
  assert.equal(out.status, 0);
  assert.deepEqual(JSON.parse(out.stdout), message);
  // A message that also carries a decision, or that is not text, is not a core reply.
  const allow = { hookEventName: "PreToolUse", permissionDecision: "allow" };
  for (const reply of [
    { systemMessage: "x", hookSpecificOutput: allow },
    { systemMessage: "x", decision: "approve" },
    { systemMessage: 1 },
  ]) {
    const odd = hook({ stdout: JSON.stringify(reply) });
    assert.equal(decision(odd.stdout), "deny", JSON.stringify(reply));
    assert.match(odd.stdout, /adlc-next is unavailable/);
  }
});

test("during an outage known reads pass, and other tools pass with no run entry", () => {
  assert.deepEqual(hook({ status: 1, tool: "Read" }).stdout, "");
  assert.deepEqual(hook({ stdout: "garbage", tool: "Grep" }).stdout, "");
  const out = hook({ status: 1, openRun: false });
  assert.equal(out.status, 0);
  assert.equal(out.stdout, "");
});

test("other hooks still forward a core notice that exits 1", () => {
  const out = hook({ event: "stop", status: 1, stdout: "" });
  assert.equal(out.status, 1);
  assert.equal(out.stdout, "");
});

test("a core that does not answer before the deadline is an outage", () => {
  // The stub core never exits, as a core blocked on a read would not.
  const script = "setInterval(() => {}, 1000);\n";
  const env = { ADLC_NEXT_HOOK_TIMEOUT_MS: "500" };
  const started = Date.now();
  const out = hook({ script, env });
  assert.ok(Date.now() - started < 30_000);
  assert.equal(out.status, 0);
  assert.equal(decision(out.stdout), "deny");
  assert.match(out.stdout, /did not answer within 1 seconds/);
  // Without a run entry the outage rule lets the call through.
  assert.equal(hook({ script, env, openRun: false }).stdout, "");
  // Other hooks name the slow core and pass over it.
  const stop = hook({ event: "stop", script, env });
  assert.equal(stop.status, 1);
  assert.match(stop.stderr, /did not answer/);
});

test("an empty .git folder is not a repository, so the outage check fails closed", () => {
  const out = hook({ status: 1, openRun: false, gitHead: false });
  assert.equal(out.status, 0);
  assert.equal(decision(out.stdout), "deny");
});

test("in eval mode an outage denies reads and calls without a run entry", () => {
  const env = { ADLC_NEXT_EVAL: "eval.json" };
  for (const tool of ["Read", "Bash"]) {
    const out = hook({ status: 1, tool, openRun: false, env });
    assert.equal(out.status, 0, tool);
    assert.equal(decision(out.stdout), "deny", tool);
  }
});

test("a failed core is tried once more before the outage rule applies", () => {
  // The stub core fails on its first run and answers on the second.
  const script = [
    'const { existsSync, writeFileSync } = await import("node:fs");',
    'if (!existsSync("tried")) { writeFileSync("tried", ""); process.exit(3); }',
    "process.exit(0);",
  ].join("\n");
  const out = hook({ script });
  assert.equal(out.status, 0);
  assert.equal(out.stdout, "");
});

test("an exception in the hook itself is an outage, not a pass", () => {
  // The preload makes spawnSync throw, as an unexpected failure inside the hook would.
  const preload = [
    'import childProcess from "node:child_process";',
    'import { syncBuiltinESMExports } from "node:module";',
    'childProcess.spawnSync = () => { throw new Error("synthetic failure"); };',
    "syncBuiltinESMExports();",
  ].join("\n");
  const out = hook({ preload });
  assert.equal(out.status, 0);
  assert.equal(decision(out.stdout), "deny");
  assert.equal(hook({ preload, openRun: false }).stdout, "");
});
