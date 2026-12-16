import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { copyFile, mkdtemp, rm } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { fakeContext } from "./fake-context.mjs";

const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const spawn = childProcess.spawn;

async function exercise(t, mode, scenario) {
  const dir = await mkdtemp(join(tmpdir(), "adlc-phased-budget-"));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const closed = [];
  const budget = Promise.withResolvers();
  const replied = Promise.withResolvers();
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    const child = spawn(process.execPath, [fixture, mode, ...args], opts);
    if (mode === "slow-done" && closed.length === 0) {
      const lines = createInterface({ input: child.stdout });
      lines.on("line", line => {
        if (JSON.parse(line).replyTimeoutMs === 600000) budget.resolve();
      });
    }
    if (mode === "slow-turn-ended" && closed.length === 0) {
      const write = child.stdin.write.bind(child.stdin);
      let turnId;
      child.stdin.write = (chunk, ...rest) => {
        const req = JSON.parse(String(chunk));
        if (req.op === "turn-ended") {
          turnId = req.id;
          budget.resolve();
        }
        return write(chunk, ...rest);
      };
      const outLines = createInterface({ input: child.stdout });
      outLines.on("line", line => {
        const msg = JSON.parse(line);
        if (turnId !== undefined && msg.id === turnId) replied.resolve(msg);
      });
    }
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    if (scenario) return await scenario(fake, budget.promise, () => closed.length, replied.promise);
    return await fake.drive({ args: { action: "start", request: "Edit README.md" } });
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
    await rm(dir, { recursive: true, force: true });
  }
}

test("staged frames restart the timer and requests opt in", async t => {
  const reply = await exercise(t, "staged-repeats");
  assert.equal(reply.result.ok, true);
  assert.equal(reply.result.request.replyBudget, true);
  assert.equal(reply.result.request.replyPhases, true);
});

for (const mode of ["stage-after-publication", "stage-and-phase", "unknown-stage", "double-budget"]) {
  test(`${mode} stops the core`, async t => {
    await assert.rejects(exercise(t, mode), /sent a reply that is not JSON or breaks the protocol/);
  });
}

test("a long done does not hold up tool checks or status", async t => {
  await exercise(t, "slow-done", async (fake, budget, serveSpawns) => {
    const status = session => fake.drive({ session, args: { action: "status" } });
    assert.equal((await status("main")).result.ok, true);
    assert.equal(serveSpawns(), 1);

    const done = fake.drive({ session: "subagent", args: { action: "done" } });
    const earlyDone = done.then(() => assert.fail("done replied before the quick calls"));
    await Promise.race([budget, earlyDone]);

    const started = performance.now();
    const quick = Promise.all([
      fake.drive({ session: "main", tool: "write", args: { filePath: "note.md" } }),
      status("main"),
    ]);
    const [write, state] = await Promise.race([quick, earlyDone]);
    assert.equal(write.decision, "allow");
    assert.equal(state.result.ok, true);
    assert.ok(performance.now() - started < 2000, "quick calls took more than 2 seconds");
    assert.equal(serveSpawns(), 2);
    assert.equal((await done).result.ok, true);
  });
});

test("a slow turn-ended does not hold up tool checks or status", async t => {
  await exercise(t, "slow-turn-ended", async (fake, inFlight, serveSpawns, replied) => {
    const status = session => fake.drive({ session, args: { action: "status" } });
    assert.equal((await status("main")).result.ok, true);
    assert.equal(serveSpawns(), 1);

    const earlyReply = replied.then(() => assert.fail("turn-ended replied before the quick calls"));
    const ended = fake.drive({ kind: "turn", session: "sibling" });
    await Promise.race([inFlight, earlyReply]);

    const started = performance.now();
    const quick = Promise.all([
      fake.drive({ session: "main", tool: "write", args: { filePath: "note.md" } }),
      status("main"),
    ]);
    const [write, state] = await Promise.race([quick, earlyReply]);
    assert.equal(write.decision, "allow");
    assert.equal(state.result.ok, true);
    assert.ok(performance.now() - started < 2000, "quick calls took more than 2 seconds");
    assert.equal(serveSpawns(), 2);
    assert.equal((await replied).ok, true);
    await ended;
  });
});
