import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import test from "node:test";
import { fakeContext } from "./fake-context.mjs";
import { loadPlugin } from "./load-plugin.mjs";

test("undoing the initiating message stops the run and restores the session title", { timeout: 30000 }, async () => {
  assert.ok(process.env.ADLC_NEXT_BIN, "ADLC_NEXT_BIN must name the adlc-next binary");
  const fake = fakeContext(process.cwd());
  fake.ctx.session.context = async () => [
    { type: "user", id: "start-message" }, { type: "assistant", id: "m-1" },
  ];
  const cleanup = await (await loadPlugin()).setup(fake.ctx);
  try {
    const start = await fake.drive({ judge: "add", args: { action: "start", request: "Synthetic change" } });
    assert.equal(start.result.ok, true, JSON.stringify(start));
    await new Promise(setImmediate);
    assert.match(await fake.drive({ kind: "current-title" }), /P1 · /);
    const command = { tool: "bash", args: { command: "touch synthetic.txt" } };
    await assert.rejects(fake.drive(command), /plan|write|allowed/i);
    await fake.drive({ kind: "event", event: { type: "session.revert.staged", created: Date.now() + 1,
      data: { sessionID: "s-1", revert: { messageID: "start-message" } } } });
    const write = await fake.drive(command);
    assert.equal(write.decision, "allow");
    await new Promise(setImmediate);
    assert.equal(await fake.drive({ kind: "current-title" }), "Initial title");
    const path = join(process.cwd(), ".git", "adlc-next", "runs", start.result.run, "state.json");
    const state = JSON.parse(await readFile(path, "utf8"));
    assert.equal(state.status, "stopped");
    assert.equal(state.stopped.policy, "undo");
  } finally { fake.stop(); await cleanup(); }
});

test("a revert during start waits for the run before reaching the guard", { timeout: 30000 }, async () => {
  const fake = fakeContext(process.cwd());
  fake.ctx.session.context = async () => [
    { type: "user", id: "second-start" }, { type: "assistant", id: "m-1" },
  ];
  let release, ready;
  const blocked = new Promise(resolve => { release = resolve; });
  const entered = new Promise(resolve => { ready = resolve; });
  fake.ctx.provider = { get: async () => { ready(); await blocked; return {}; } };
  const cleanup = await (await loadPlugin()).setup(fake.ctx);
  try {
    const starting = fake.drive({ judge: "add", args: { action: "start", request: "Another synthetic change" } });
    await entered;
    await fake.drive({ kind: "event", event: { type: "session.revert.staged", created: Date.now() + 1000,
      data: { sessionID: "s-1", revert: { messageID: "second-start" } } } });
    release();
    const started = await starting;
    assert.equal(started.result.ok, true, JSON.stringify(started));
    const write = await fake.drive({ tool: "bash", args: { command: "touch synthetic.txt" } });
    assert.equal(write.decision, "allow");
    const path = join(process.cwd(), ".git", "adlc-next", "runs", started.result.run, "state.json");
    assert.equal(JSON.parse(await readFile(path, "utf8")).status, "stopped");
  } finally { release(); fake.stop(); await cleanup(); }
});
