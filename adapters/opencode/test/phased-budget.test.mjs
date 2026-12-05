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

async function exercise(t, mode) {
  const dir = await mkdtemp(join(tmpdir(), "adlc-phased-budget-"));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  const closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    const child = spawn(process.execPath, [fixture, mode, ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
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
