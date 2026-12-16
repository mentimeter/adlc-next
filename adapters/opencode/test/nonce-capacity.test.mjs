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

test("preserves session title updates while forwarding nonces", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-title-forward-"));
  t.after(() => rm(dir, { recursive: true }));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    const child = spawn(process.execPath, [fixture, "session-titles", ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    for (const action of ["start", "next", "status", "done", "answer", "why"]) await fake.drive({ args: { action } });
    assert.deepEqual(await fake.drive({ kind: "session-updates" }), [
      { sessionID: "s-1", title: "#123 · plan" }, { sessionID: "s-1", title: "#123 · build" },
      { sessionID: "s-1", title: "#123 · review" }, { sessionID: "s-1", title: "#123 · verify" },
    ]);
  } finally {
    fake.stop(); await cleanup?.(); await Promise.all(closed); mock.mock.restore(); syncBuiltinESMExports();
  }
});

test("forwards the latest 64 nonces across sessions", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-forward-capacity-"));
  t.after(() => rm(dir, { recursive: true }));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    const child = spawn(process.execPath, [fixture, "forward-test", ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    const nonces = [];
    for (let i = 0; i < 65; i++) {
      const reply = await fake.drive({ session: "child", args: { action: "next" } });
      assert.equal(Object.hasOwn(reply.result, "forward"), false);
      nonces.push(`forward-${reply.result.id}`);
    }
    const result = await fake.drive({ session: "parent", tool: "question", args: { questions: [{ header: "Plan approval" }] }, result: { content: [], output: { answers: [["Approve"]] } } });
    assert.deepEqual(JSON.parse(result.result.content[0].text), nonces.slice(-64));
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});
