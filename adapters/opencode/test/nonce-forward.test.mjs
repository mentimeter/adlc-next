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

test("keeps serve nonces out of agent-visible results and forwards the last 64 on stdin across sessions", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-nonce-forward-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  const closed = [], calls = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    calls.push({ args, env: opts.env });
    const child = spawn(process.execPath, [fixture, "forward-test", ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    const expected = [];
    for (let i = 0; i < 65; i++) {
      const reply = await fake.drive({ session: "child", args: { action: i % 2 ? "confirm" : "next" } });
      assert.equal(Object.hasOwn(reply.result, "forward"), false, JSON.stringify(reply.result));
      expected.push(`forward-${reply.result.id}`);
    }
    const result = await fake.drive({ session: "parent", tool: "question", args: { questions: [{ header: "Plan approval" }] }, result: { content: [], output: { answers: [["Approve"]] } } });
    assert.deepEqual(JSON.parse(result.result.content[0].text), expected.slice(-64));
    const approval = calls.find(call => call.args[0] === "approve");
    assert.deepEqual(approval.args, ["approve", "--chat"]);
    assert.equal(approval.env, undefined);
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});
