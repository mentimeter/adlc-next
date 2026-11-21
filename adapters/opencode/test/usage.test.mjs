import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { fakeContext } from "./fake-context.mjs";

test("chunks reports and remembers refused messages until they change", { timeout: 5000 }, async t => {
  const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url)), spawn = childProcess.spawn, requests = [];
  let closed;
  const mock = t.mock.method(childProcess, "spawn", (_bin, _args, opts) => {
    const child = spawn(process.execPath, [fixture, "refuse-usage"], opts), write = child.stdin.write;
    child.stdin.write = function(chunk, ...args) { requests.push(JSON.parse(chunk)); return write.call(this, chunk, ...args); };
    closed = new Promise(resolve => child.once("close", resolve)); return child;
  });
  syncBuiltinESMExports();
  const source = await readFile(new URL("../index.ts", import.meta.url), "utf8");
  const { default: plugin } = await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`);
  const fake = fakeContext(process.cwd());
  const messages = Array.from({length: 401}, (_, i) => ({type:"assistant", id:`m${i}`, time:{created:i}}));
  fake.ctx.session.context = async ({sessionID}) => sessionID === "child" ? messages : [];
  const turn = async () => { await fake.drive({kind:"turn", session:"child"}); await fake.drive({kind:"turn", session:"barrier"}); };
  const cleanup = await plugin.setup(fake.ctx);
  try {
    await turn(); await turn();
    const reports = () => requests.filter(r => r.op === "usage");
    assert.deepEqual(reports().map(r => r.messages.length), [200, 200, 1]);
    messages[0].time.completed = 10;
    await turn();
    assert.deepEqual(reports().map(r => r.messages.length), [200, 200, 1, 1]);
  } finally { await cleanup(); await closed; mock.mock.restore(); syncBuiltinESMExports(); }
});

test("reports subagent dispatches and only new or changed assistant usage", { timeout: 5000 }, async t => {
  const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
  const spawn = childProcess.spawn, requests = [];
  let closed;
  const mock = t.mock.method(childProcess, "spawn", (_bin, _args, opts) => {
    const child = spawn(process.execPath, [fixture, "allow"], opts), write = child.stdin.write;
    child.stdin.write = function(chunk, ...args) {
      requests.push(JSON.parse(chunk));
      return write.call(this, chunk, ...args);
    };
    closed = new Promise(resolve => child.once("close", resolve));
    return child;
  });
  syncBuiltinESMExports();
  const source = await readFile(new URL("../index.ts", import.meta.url), "utf8");
  const { default: plugin } = await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`);
  const fake = fakeContext(process.cwd());
  const get = fake.ctx.session.get;
  fake.ctx.session.get = async ({ sessionID }) => sessionID === "child" ? { parentID: "s-1" } : get({ sessionID });
  const assistant = { type: "assistant", id: "m1", agent: "general", model: { providerID: "pool", id: "example" },
    time: { created: 10 }, cost: 0, content: [{ type: "text", text: "not usage" }] };
  const second = { ...assistant, id: "m2" };
  let fail = false;
  fake.ctx.session.context = async ({ sessionID }) => {
    if (sessionID !== "child") return [];
    if (fail) throw new Error("fixture context unavailable");
    return [{ type: "user", id: "person" }, assistant, second];
  };
  const reports = () => requests.filter(r => r.op === "usage");
  // End a second turn as a barrier for the background report from the first.
  const turn = async () => {
    await fake.drive({ kind: "turn", session: "child" });
    await fake.drive({ kind: "turn", session: "barrier" });
  };
  const cleanup = await plugin.setup(fake.ctx);
  try {
    await fake.drive({ args: { action: "start" } });
    const prompt = " \r\nCheck café.\n", beforeDispatch = Date.now();
    await fake.drive({ tool: "subagent", args: { agent: "general", model: "pool/example", prompt },
      result: { output: { sessionID: "child", status: "completed", output: "done" }, content: [] } });
    const afterDispatch = Date.now();
    await fake.drive({ tool: "subagent", args: { agent: "general", prompt }, result: { content: [] } });
    await fake.drive({ tool: "subagent", args: { agent: "general", prompt },
      result: { metadata: { sessionID: "another-child" }, content: [] } });
    await turn();
    assert.equal(requests.find(r => r.op === "start").capabilities.usage, true);
    const [dispatch, fallback, usage] = reports();
    assert.equal(dispatch.session, "child");
    assert.equal(dispatch.parentSession, "s-1");
    assert.deepEqual(dispatch.messages, []);
    assert.deepEqual(dispatch.dispatch, {
      call: "call-2", agent: "general", model: "pool/example", startedAt: dispatch.dispatch.startedAt,
      briefSha256: createHash("sha256").update(prompt).digest("hex"),
    });
    assert.ok(Number.isInteger(dispatch.dispatch.startedAt));
    assert.ok(dispatch.dispatch.startedAt >= beforeDispatch && dispatch.dispatch.startedAt <= afterDispatch);
    assert.equal(fallback.session, "another-child");
    assert.equal(fallback.dispatch.model, null);
    assert.equal(usage.source, "opencode");
    assert.equal(usage.semantics, "opencode-v2");
    assert.equal(usage.parentSession, "s-1");
    assert.equal(usage.dispatch, null);
    assert.equal(usage.messages.length, 2);
    assert.deepEqual(usage.messages[0], {
      id: "m1", model: { providerID: "pool", id: "example" }, agent: "general", time: { created: 10 }, error: false, cost: 0,
    });
    const ended = requests.findIndex(r => r.op === "turn-ended" && r.session === "child");
    assert.ok(ended < requests.indexOf(usage));

    await turn();
    fail = true;
    await turn();
    assert.equal(reports().length, 3);
    fail = false;
    Object.assign(assistant, { time: { created: 10, firstToken: 11, completed: 25 }, finish: "error", error: { message: "not usage" },
      tokens: { input: 20, output: 5, reasoning: 2, cache: { read: 3, write: 4 } } });
    await turn();
    assert.deepEqual(reports()[3].messages, [{
      ...usage.messages[0], time: assistant.time, finish: "error", error: true, tokens: assistant.tokens,
    }]);
  } finally {
    await cleanup();
    await closed;
    mock.mock.restore();
    syncBuiltinESMExports();
  }
});
