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

test("forwards each session's current tools and its separate OpenChamber leader", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-session-capabilities-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const requests = [], closed = [];
  const mock = t.mock.method(childProcess, "spawn", (_bin, args, opts) => {
    const child = spawn(process.execPath, [fixture, "capture", ...args], opts);
    const write = child.stdin.write.bind(child.stdin);
    child.stdin.write = (chunk, ...rest) => { requests.push(JSON.parse(chunk)); return write(chunk, ...rest); };
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir, { availableTools: ["question", "openchamber_render"] });
  const originalGet = fake.ctx.session.get;
  const sessions = new Map();
  fake.ctx.session.get = async input => ({ ...await originalGet(input), ...sessions.get(input.sessionID) });
  let context, disposed = false, cleanup;
  fake.ctx.session.hook = async (name, callback) => {
    assert.equal(name, "context");
    context = callback;
    return { dispose: async () => { disposed = true; } };
  };
  const snapshot = (sessionID, tools) => context({ sessionID, tools: Object.fromEntries(tools.map(id => [id, {}])) });
  const last = op => requests.findLast(r => r.op === op);
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    sessions.set("worker", { metadata: { openchamber: { kind: "operator-child", parentID: "leader" } } });
    snapshot("leader", ["question", "openchamber_render"]);
    snapshot("worker", ["adlc_next"]);
    await fake.drive({ session: "worker", args: { action: "start", request: "Synthetic change" } });
    assert.equal(last("start").capabilities.questions, false);
    assert.equal(last("tool-before").parentSession, null);
    assert.equal(last("tool-before").leaderSession, "leader");
    await fake.drive({ session: "leader", args: { action: "next" } });
    assert.equal(last("next").capabilities.questions, true);
    assert.equal(last("tool-before").leaderSession, null);
    snapshot("worker", ["question"]);
    await fake.drive({ session: "worker", args: { action: "confirm", kind: "stop" } });
    assert.equal(last("confirm").capabilities.questions, true);
    // Later model hooks can remove a tool after this adapter's context hook.
    const later = { question: {} };
    context({ sessionID: "worker", tools: later });
    delete later.question;
    await fake.drive({ session: "worker", args: { action: "status" } });
    assert.equal(last("status").capabilities.questions, false);
    assert.equal(last("status").capabilities.approvalPrompt, true);
    snapshot("worker", []);
    sessions.set("worker", { parentID: "harness-parent", metadata: { openchamber: { kind: "operator-child", parentID: "leader" } } });
    await fake.drive({ session: "worker", args: { action: "next" } });
    assert.equal(last("next").capabilities.questions, false);
    assert.equal(last("tool-before").parentSession, "harness-parent");
    assert.equal(last("tool-before").leaderSession, "leader");
    for (const metadata of [undefined, { openchamber: { kind: "other", parentID: "leader" } }, { openchamber: { kind: "operator-child", parentID: "worker" } }, { openchamber: { kind: "operator-child", remoteOwner: { sessionId: "leader" } } }]) {
      sessions.set("worker", { parentID: null, metadata });
      await fake.drive({ session: "worker", args: { action: "status" } });
      assert.equal(last("tool-before").leaderSession, null);
    }
    await fake.drive({ session: "unseen", args: { action: "next" } });
    assert.equal(last("next").capabilities.questions, false);
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
  }
  assert.equal(disposed, true);
});
