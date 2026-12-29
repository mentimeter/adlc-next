// Each way ADLC can fail gets its own message: a missed time limit, an exit, a refusal, or a bad reply.
import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { copyFile, mkdtemp, rm } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { fakeContext } from "./fake-context.mjs";

const fixture = fileURLToPath(new URL("./fake-adlc.mjs", import.meta.url));
const spawn = childProcess.spawn;
const recovery = /Run adlc-next doctor or restart OpenCode\. Call status before retrying start or answer, and next before retrying done/;
const causes = {
  timeout: /did not answer after its time limit/,
  exit: /adlc-next exited/,
  reply: /sent a reply that is not JSON or breaks the protocol/,
  refusal: /adlc-next refused to serve:/,
};

// `mode` names the fake core mode, or one mode per serve start. `received` gets the ops that each serve received.
async function exercise(t, mode, args, queued = 0, received = []) {
  const dir = await mkdtemp(join(tmpdir(), "adlc-failure-cause-"));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const closed = [];
  let answered = false;
  const sent = Promise.withResolvers();
  const mock = t.mock.method(childProcess, "spawn", (bin, argv, opts) => {
    const ops = [], current = Array.isArray(mode) ? mode[received.length] ?? "normal" : mode;
    received.push(ops);
    // Each new core starts with its own first-answer wait.
    answered = false;
    // The first reply takes longer than the shortened limit, as on a loaded runner.
    const child = spawn(process.execPath, [fixture, current, "0", "150", "[]", ...argv], opts);
    // This listener runs before the shim reads the line, so the next request limit sees the flag.
    child.stdout.once("data", () => { answered = true; });
    {
      const write = child.stdin.write.bind(child.stdin);
      t.mock.method(child.stdin, "write", (line, ...rest) => {
        const { op } = JSON.parse(line);
        ops.push(op);
        if (op === args.action) sent.resolve();
        // The fake core skips the silent request and would answer the commands out of order.
        // Leave those commands pending in the plugin, as a serial core would.
        if (queued && op === "command") return true;
        return write(line, ...rest);
      });
    }
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  // Shorten the 10 s request limit and the 60 s stall only after the fake core has answered once. A loaded
  // runner can take longer than a short limit to start the fake core, and the first limit would then fire
  // before ADLC exits or replies. The 60 s first-answer wait is shortened only for a silent core, which
  // never answers. Other timers keep their length. A call with one mode per core expects replies, so it keeps
  // every limit: a short limit could fire on a loaded runner.
  const nativeSetTimeout = globalThis.setTimeout, silent = mode === "silent", short = !Array.isArray(mode);
  // Restored in this call, so a second call in the same test does not leave the first call's timer behind.
  const timers = t.mock.method(globalThis, "setTimeout", (fn, ms, ...rest) =>
    nativeSetTimeout(fn, short && ((ms === 10000 && answered) || (ms === 60000 && (answered || silent))) ? 50 : ms, ...rest));
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    const call = fake.drive({ args });
    if (queued) {
      await Promise.race([sent.promise, call]);
      for (let i = 0; i < queued; i++) {
        // The command sends a request without another guard check and may fail during cleanup.
        void fake.drive({ kind: "command", session: `waiting-${i}` }).catch(() => {});
      }
    }
    return await call;
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    timers.mock.restore();
    mock.mock.restore();
    syncBuiltinESMExports();
    await rm(dir, { recursive: true, force: true });
  }
}

async function failure(t, mode, args, queued) {
  try {
    await exercise(t, mode, args, queued);
  } catch (error) {
    return error.message;
  }
  assert.fail(`${mode}: the call did not fail`);
}

function only(message, cause) {
  assert.match(message, causes[cause]);
  for (const [other, pattern] of Object.entries(causes)) if (other !== cause) assert.doesNotMatch(message, pattern);
}

test("a call that misses its time limit says ADLC is still running and names the next safe call", async t => {
  const rows = [
    ["silent-start", { action: "start", request: "Edit README.md" }, /missed the start time limit and is still running/,
      /call adlc_next with action status to check it/],
    ["silent-next", { action: "next" }, /still running but missed the next time limit/,
      /Call adlc_next with action status, then call next again\./],
  ];
  for (const [mode, args, said, safe] of rows) {
    const message = await failure(t, mode, args);
    assert.match(message, said, mode);
    assert.match(message, safe, mode);
    assert.doesNotMatch(message, /doctor|restart/, mode);
    for (const pattern of Object.values(causes)) assert.doesNotMatch(message, pattern, mode);
  }
});

test("a core that stays silent after the time limit is stopped as a timeout", async t => {
  const message = await failure(t, "silent-done", { action: "done" });
  only(message, "timeout");
  assert.match(message, recovery);
});

test("a done keeps waiting while keep-alive lines arrive", async t => {
  const value = await exercise(t, "heartbeat-done", { action: "done" });
  assert.equal(value.result.ok, true, JSON.stringify(value));
});

test("a done that stops sending keep-alive lines is stopped as a timeout", async t => {
  const message = await failure(t, "heartbeat-then-silent-done", { action: "done" });
  only(message, "timeout");
  assert.match(message, recovery);
});

for (const [name, mode, args] of [
  ["with a limit field", "heartbeat-bad-fields", { action: "done" }],
  ["for a non-done request", "heartbeat-for-status", { action: "status" }],
]) {
  test(`a heartbeat ${name} is a bad reply`, async t => {
    const message = await failure(t, mode, args);
    only(message, "reply");
  });
}

test("a stopped core names the stalled request, its wait and the queue", async t => {
  const message = await failure(t, "silent-done", { action: "done" }, 2);
  only(message, "timeout");
  assert.match(message, /^adlc-next did not answer after its time limit/);
  assert.match(message, /\. The done request waited \d+\.\d s; 2 other requests were waiting\.$/);
});

test("a missed limit names the request, its wait and the queue", async t => {
  const message = await failure(t, "silent-start", { action: "start", request: "Edit README.md" }, 1);
  assert.match(message, /^adlc-next missed the start time limit and is still running/);
  assert.match(message, /\. The start request waited \d+\.\d s; 1 other request was waiting\.$/);
});

test("a core that exits names its exit code", async t => {
  const message = await failure(t, "crash", { action: "status" });
  only(message, "exit");
  assert.match(message, /exited with code 101/);
  assert.match(message, recovery);
});

test("a reply that is not JSON is a bad reply", async t => {
  const message = await failure(t, "junk", { action: "status" });
  only(message, "reply");
  assert.match(message, recovery);
});

test("a reply for an unknown request is a bad reply", async t => {
  const message = await failure(t, "unknown-id", { action: "status" });
  only(message, "reply");
  assert.match(message, recovery);
});

test("a core that refuses at start shows its refusal text", async t => {
  for (const action of ["status", "start"]) {
    const message = await failure(t, "refuse-start", { action, request: "Edit README.md" });
    only(message, "refusal");
    assert.match(message, /^adlc-next refused to serve: Synthetic launch refusal\. Start OpenCode from a clean shell\./);
    assert.match(message, recovery);
  }
});

// A core that a new install replaced, or an old core that runs on after one, hands the request once to a new core.
const switches = [
  { name: "a replaced core", modes: ["replaced"], ok: true },
  { name: "an old core that answered before", modes: ["too-old"], ok: true },
  { name: "a new core that is also older than the run", modes: ["too-old", "too-old-always"], ok: false },
];
for (const row of switches) {
  test(`${row.name} hands the request once to a new core`, async t => {
    const received = [], started = Date.now();
    const value = await exercise(t, row.modes, { action: "status" }, 0, received);
    const elapsed = Date.now() - started;
    // The first serve checked the call, then got the status request; the second serve got only the retry.
    assert.deepEqual(received, [["tool-before", "status"], ["status"]], row.name);
    assert.ok(elapsed < 5000, `${row.name}: the new core started after ${elapsed} ms`);
    if (row.ok) assert.equal(value.result.ok, true, `${row.name}: ${JSON.stringify(value)}`);
    else assert.equal(value.result.refusal?.code, "core-too-old", `${row.name}: ${JSON.stringify(value)}`);
  });
}
