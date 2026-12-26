// Runs hook.mjs against stub cores. The stub core is Node itself: `node hook <event>` runs the file `hook`
// in the current folder, so the test needs no executable script and works on every platform.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const HOOK = join(import.meta.dirname, "..", "hook.mjs");
const DENY = {
  hookSpecificOutput: { hookEventName: "PreToolUse", permissionDecision: "deny", permissionDecisionReason: "adlc-next: No." },
};
const EVAL = ["ADLC", "NEXT", "EVAL"].join("_");

// Runs hook.mjs for `event` with a stub core that prints `stdout` and exits with `status`.
function hook({ event = "pre-tool-use", tool = "Bash", status = 0, stdout = "", script, preload, env: extra = {} }) {
  const dir = mkdtempSync(join(tmpdir(), "adlc-claude-hook-"));
  try {
    writeFileSync(
      join(dir, "hook"),
      script ?? `process.stdout.write(${JSON.stringify(stdout)});process.exit(${status});\n`,
    );
    const env = { ...process.env, ADLC_NEXT_BIN: process.execPath, CLAUDE_PROJECT_DIR: dir };
    delete env[EVAL];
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

// An outage lets the call pass with a warning for the person: a message and no decision.
function passesWithWarning(stdout, pattern = /adlc-next is unavailable/) {
  const reply = JSON.parse(stdout);
  assert.deepEqual(Object.keys(reply), ["systemMessage"]);
  assert.match(reply.systemMessage, pattern);
  assert.match(reply.systemMessage, /cannot check them/);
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

test("a core that fails on pre-tool-use is an outage, and the call passes with a warning", () => {
  const allow = { hookSpecificOutput: { hookEventName: "PreToolUse", permissionDecision: "allow" } };
  const cases = [
    { name: "exit 1", status: 1, stdout: "" },
    { name: "exit 2", status: 2, stdout: JSON.stringify(DENY) },
    { name: "exit 101", status: 101, stdout: JSON.stringify(DENY) },
    { name: "garbage", stdout: "garbage" },
    { name: "empty object", stdout: "{}" },
    { name: "null", stdout: "null" },
    { name: "list", stdout: "[]" },
    { name: "allow decision", stdout: JSON.stringify(allow) },
    { name: "trailing text", stdout: `${JSON.stringify(DENY)} trailing` },
    { name: "message with a decision", stdout: JSON.stringify({ systemMessage: "x", hookSpecificOutput: allow }) },
    { name: "message with another key", stdout: JSON.stringify({ systemMessage: "x", decision: "approve" }) },
    { name: "message that is not text", stdout: JSON.stringify({ systemMessage: 1 }) },
    { name: "new input that is not an object", stdout: JSON.stringify({ hookSpecificOutput: { hookEventName: "PreToolUse", updatedInput: "x" } }) },
    { name: "new input with another key", stdout: JSON.stringify({ hookSpecificOutput: { hookEventName: "PreToolUse", updatedInput: {}, additionalContext: "x" } }) },
    { name: "new input beside a message", stdout: JSON.stringify({ systemMessage: "x", hookSpecificOutput: { hookEventName: "PreToolUse", updatedInput: {} } }) },
  ];
  for (const { name, status = 0, stdout } of cases) {
    const out = hook({ status, stdout });
    assert.equal(out.status, 0, name);
    passesWithWarning(out.stdout);
  }
});

test("a message for the person alone, or a new input without a decision, passes through", () => {
  const replies = [
    { systemMessage: "adlc-next: the plan that this prompt approves." },
    { hookSpecificOutput: { hookEventName: "PreToolUse", updatedInput: { description: "P1 Plan · Write plan", prompt: "Plan." } } },
  ];
  for (const reply of replies) {
    const out = hook({ stdout: `${JSON.stringify(reply)}\n` });
    assert.equal(out.status, 0);
    assert.deepEqual(JSON.parse(out.stdout), reply);
  }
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
  passesWithWarning(out.stdout, /did not answer within 1 seconds/);
  // Other hooks name the slow core and pass over it.
  const stop = hook({ event: "stop", script, env });
  assert.equal(stop.status, 1);
  assert.match(stop.stderr, /did not answer/);
});

test("in eval mode an outage denies every call, reads included", () => {
  for (const tool of ["Read", "Bash"]) {
    const out = hook({ status: 1, tool, env: { [EVAL]: "eval.json" } });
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

test("an exception in the hook itself is an outage", () => {
  // The preload makes spawnSync throw, as an unexpected failure inside the hook would.
  const preload = [
    'import childProcess from "node:child_process";',
    'import { syncBuiltinESMExports } from "node:module";',
    'childProcess.spawnSync = () => { throw new Error("synthetic failure"); };',
    "syncBuiltinESMExports();",
  ].join("\n");
  const out = hook({ preload });
  assert.equal(out.status, 0);
  passesWithWarning(out.stdout);
});
