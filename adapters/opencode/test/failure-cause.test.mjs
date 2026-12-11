// Each way the core can fail gets its own message: a missed time limit, an exit, a refusal, or a bad reply.
import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { copyFile, mkdtemp, rm } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { fakeContext } from "./fake-context.mjs";

const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const spawn = childProcess.spawn;
const recovery = /Run adlc-next doctor or restart OpenCode\. Call status before retrying start or answer, and next before retrying done/;
const causes = {
  timeout: /did not answer after its time limit/,
  exit: /adlc-next exited/,
  reply: /sent a reply that is not JSON or breaks the protocol/,
  refusal: /adlc-next refused to serve:/,
};

async function exercise(t, mode, args) {
  const dir = await mkdtemp(join(tmpdir(), "adlc-failure-cause-"));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  const closed = [];
  let answered = false;
  const mock = t.mock.method(childProcess, "spawn", (bin, argv, opts) => {
    const child = spawn(process.execPath, [fixture, mode, ...argv], opts);
    // This listener runs before the shim reads the line, so the next request limit sees the flag.
    child.stdout.once("data", () => { answered = true; });
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  // Shorten the 10 s request limit and the 60 s stall only after the fake core has answered once. A loaded
  // runner can take longer than a short limit to start the fake core, and the first limit would then fire
  // before the core exits or replies. A silent mode skips one op only, so its core still answers the first
  // request (the tool-before hook) and the 60 s wait ends on that answer. Other timers keep their length.
  const nativeSetTimeout = globalThis.setTimeout;
  const timers = t.mock.method(globalThis, "setTimeout", (fn, ms, ...rest) =>
    nativeSetTimeout(fn, (ms === 10000 || ms === 60000) && answered ? 50 : ms, ...rest));
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    return await fake.drive({ args });
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    // Restore both mocks. A test that calls exercise twice would otherwise stack the second timer shim on the first,
    // whose flag is already set, and shorten the second core's first-answer wait.
    timers.mock.restore();
    mock.mock.restore();
    syncBuiltinESMExports();
    await rm(dir, { recursive: true, force: true });
  }
}

async function failure(t, mode, args) {
  try {
    await exercise(t, mode, args);
  } catch (error) {
    return error.message;
  }
  assert.fail(`${mode}: the call did not fail`);
}

function only(message, cause) {
  assert.match(message, causes[cause]);
  for (const [other, pattern] of Object.entries(causes)) if (other !== cause) assert.doesNotMatch(message, pattern);
}

test("a start that misses its time limit says the core is still running", async t => {
  const message = await failure(t, "silent-start", { action: "start", request: "Edit README.md" });
  assert.match(message, /missed the start time limit and is still running/);
  assert.match(message, /call adlc_next with action status/);
  for (const pattern of Object.values(causes)) assert.doesNotMatch(message, pattern);
});

test("a core that stays silent after the time limit is stopped as a timeout", async t => {
  const message = await failure(t, "silent-done", { action: "done" });
  only(message, "timeout");
  assert.match(message, recovery);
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
