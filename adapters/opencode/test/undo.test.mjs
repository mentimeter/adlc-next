import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { EventEmitter } from "node:events";
import { syncBuiltinESMExports } from "node:module";
import { PassThrough, Writable } from "node:stream";
import test from "node:test";
import { pollCheckTitle, sessionTitles, taskNames, undoReports } from "../undo.mjs";
import { fakeContext } from "./fake-context.mjs";
import { loadPlugin } from "./load-plugin.mjs";

function fixture() {
  const storage = new Map(), requests = [], updates = [], notes = [];
  let title = "Original title", messages = [], revert;
  const ctx = {
    storage: { get: async key => storage.get(key), set: async (key, value) => storage.set(key, value) },
    session: {
      get: async () => ({ title, revert }),
      update: async input => { updates.push(input); title = input.title; },
      context: async () => messages,
      synthetic: async input => { notes.push(input); },
    },
  };
  let answer = {};
  const ask = async (session, op, args) => { requests.push({ session, op, ...args }); return answer; };
  const titles = sessionTitles(ctx, new AbortController().signal), undo = undoReports(ctx, ask, titles);
  return { ctx, ask, titles, undo, requests, updates, notes, setMessages: value => { messages = value; },
    setRevert: value => { revert = value; }, answer: value => { answer = value; }, getTitle: () => title };
}

test("captures the initiating user before the tool's assistant, not a later prompt", async () => {
  const f = fixture();
  f.setMessages([{ type: "compaction", status: "completed", id: "compact" },
    { type: "user", id: "start" }, { type: "assistant", id: "assistant" }, { type: "user", id: "later" }]);
  const captured = await f.undo.capture({ sessionID: "session", messageID: "assistant" });
  assert.equal(captured.startMessage, "start");
  assert.deepEqual(captured.startContext, ["compact", "start"]);
  assert.equal(captured.startCompaction, "compact");
  assert.equal(typeof captured.startedAt, "number");
  assert.deepEqual(await f.undo.capture({ sessionID: "session", messageID: "missing" }), {});
});

test("forwards the staged boundary and reconciles before the next tool", async () => {
  const f = fixture();
  f.setMessages([{ type: "user", id: "start" }, { type: "assistant", id: "assistant" }]);
  const captured = await f.undo.capture({ sessionID: "session", messageID: "assistant" });
  await f.undo.started("session", captured, "run-a");
  f.setRevert({ messageID: "start" });
  await f.undo.event({ type: "session.revert.staged", created: captured.startedAt + 1,
    data: { sessionID: "session", revert: { messageID: "start" } } });
  await f.undo.before("session");
  assert.deepEqual(f.requests.map(({ session, op, message, messages, compaction, event }) =>
    ({ session, op, message, messages, compaction, event })), [
    { session: "session", op: "session-reverted", message: "start", messages: ["start", "assistant"], compaction: null, event: true },
    { session: "session", op: "session-reverted", message: "start", messages: ["start", "assistant"], compaction: null, event: false },
  ]);
});

test("reconciles the stored session after the plugin reloads", async () => {
  const f = fixture();
  f.setMessages([{ type: "user", id: "start" }, { type: "assistant", id: "assistant" }]);
  const captured = await f.undo.capture({ sessionID: "session", messageID: "assistant" });
  f.undo.started("session", captured, "run-a");
  await new Promise(setImmediate);
  f.setMessages([]);
  const reloaded = undoReports(f.ctx, f.ask, f.titles);
  await reloaded.before("session");
  assert.equal(f.requests.length, 1);
  assert.equal(f.requests[0].message, null);
  assert.deepEqual(f.requests[0].messages, []);
  assert.equal(f.requests[0].compaction, null);
});

test("reports an unreadable context as unknown rather than missing", async () => {
  const f = fixture();
  await f.undo.started("session", { startMessage: "start" }, "run-a");
  f.ctx.session.context = async () => { throw new Error("offline"); };
  await f.undo.before("session");
  await f.undo.event({ type: "session.revert.committed", created: 10, data: { sessionID: "session", to: "start" } });
  assert.equal(f.requests.length, 1);
  assert.equal(f.requests[0].message, "start");
  assert.equal(f.requests[0].messages, undefined);
});

test("restores the previous title after a release without overwriting a manual rename", async () => {
  const f = fixture();
  await f.titles.begin("session", "run-a");
  f.titles.apply("session", "Run · plan", "run-a");
  await new Promise(setImmediate);
  assert.equal(f.getTitle(), "Run · plan");
  await f.titles.release("session", "run-a");
  assert.equal(f.getTitle(), "Original title");
  f.titles.apply("session", "Run · plan", "run-a");
  await new Promise(setImmediate);
  assert.equal(f.getTitle(), "Original title");
  await f.titles.begin("session", "run-b");
  f.titles.apply("session", "Another run · plan", "run-b");
  await new Promise(setImmediate);
  await f.ctx.session.update({ sessionID: "session", title: "Owner title" });
  await f.titles.release("session", "run-b");
  await new Promise(setImmediate);
  assert.equal(f.getTitle(), "Owner title");
});

test("a late check poll cannot replace the done title or a newer owner", async () => {
  for (const row of ["late reply", "queued write", "new run", "manual rename", "wrong call", "missing call"]) {
    const f = fixture(), controller = new AbortController();
    const requested = Promise.withResolvers(), answer = Promise.withResolvers(), reading = Promise.withResolvers(), release = Promise.withResolvers();
    await f.titles.begin("session", "run-a");
    f.titles.apply("session", "Run A", "run-a");
    await new Promise(setImmediate);
    const get = f.ctx.session.get;
    if (row === "queued write" || row === "new run") f.ctx.session.get = async input => {
      reading.resolve();
      await release.promise;
      return get(input);
    };
    f.ctx.options = { checkTitlePoll: { after: 1, every: 1000 } };
    const ask = async (_session, _op, args) => { requested.resolve(args); return answer.promise; };
    const stop = pollCheckTitle(f.ctx, ask, (session, call) => session === "session" && call === "call-a", f.titles, "session", "run-a", "call-a", controller.signal);
    assert.deepEqual(await requested.promise, { run: "run-a" }, row);
    if (row === "late reply") stop();
    if (row === "manual rename") await f.ctx.session.update({ sessionID: "session", title: "Owner title" });
    const callId = row === "wrong call" ? "call-b" : row === "missing call" ? undefined : "call-a";
    answer.resolve({ ok: true, run: "run-a", runningCheck: { callId }, sessionTitle: "Run A · checking" });
    if (row === "queued write" || row === "new run") {
      await reading.promise;
      if (row === "queued write") stop();
      else void f.titles.begin("session", "run-b");
      release.resolve();
    }
    await new Promise(setImmediate);
    stop();
    assert.equal(f.getTitle(), row === "manual rename" ? "Owner title" : "Run A", row);
  }
});

test("remembering a start does not wait for title or storage writes", async () => {
  const f = fixture();
  f.ctx.storage.get = () => new Promise(() => {});
  f.ctx.storage.set = () => new Promise(() => {});
  const result = f.undo.started("session", { startMessage: "start" }, "run-a");
  assert.equal(result, undefined);
});

test("a release before the first title write prevents a stale title", async () => {
  const f = fixture();
  void f.titles.release("session", "run-a");
  f.titles.apply("session", "Run · plan", "run-a");
  await new Promise(setImmediate);
  assert.equal(f.getTitle(), "Original title");
});

test("an event during start waits for and names the admitted run", async () => {
  const f = fixture(), finish = f.undo.starting("session");
  f.setMessages([{ type: "user", id: "start" }]);
  const handled = f.undo.event({ type: "session.revert.staged", created: 10,
    data: { sessionID: "session", revert: { messageID: "start" } } });
  await new Promise(setImmediate);
  assert.equal(f.requests.length, 0);
  finish("run-a");
  await handled;
  assert.equal(f.requests[0].run, "run-a");
});

test("plugin copies share pending undo, and only snapshot guards can defer it", async () => {
  const f = fixture(), events = new Map(), started = Promise.withResolvers(), release = Promise.withResolvers();
  const startedAgain = Promise.withResolvers(), releaseAgain = Promise.withResolvers();
  const ask = async (_session, _op, args) => {
    if (args.event && args.message === "start") { started.resolve(); await release.promise; }
    if (args.event && args.message === "later") { startedAgain.resolve(); await releaseAgain.promise; }
    return { ok: true };
  };
  const first = undoReports(f.ctx, ask, f.titles, events), second = undoReports(f.ctx, ask, f.titles, events);
  const event = first.event({ type: "session.revert.staged", created: 10,
    data: { sessionID: "session", revert: { messageID: "start" } } });
  await started.promise;
  assert.equal(second.pending(), true);
  await second.before("session", undefined, () => true);
  let passed = false;
  const mutation = second.before("other-session").then(() => { passed = true; });
  await new Promise(setImmediate);
  assert.equal(passed, false);
  const another = first.event({ type: "session.revert.staged", created: 11,
    data: { sessionID: "another-session", revert: { messageID: "later" } } });
  await startedAgain.promise;
  release.resolve();
  await event;
  await new Promise(setImmediate);
  assert.equal(passed, false, "a later undo event must settle too");
  releaseAgain.resolve();
  await another;
  await mutation;
  assert.equal(passed, true);
  assert.equal(second.pending(), false);
});

test("an undo during an existing-work answer follows the admitted run", async t => {
  const fake = fakeContext(process.cwd()), requests = [];
  fake.ctx.session.context = async () => [{ type: "user", id: "start" }, { type: "assistant", id: "m-1" }];
  let child, readyAnswer;
  const answering = new Promise(resolve => { readyAnswer = resolve; });
  const run = "T-00000000000000000000000001";
  const mock = t.mock.method(childProcess, "spawn", () => {
    child = new EventEmitter();
    child.stdout = new PassThrough();
    child.stdin = new Writable({ write(chunk, _encoding, done) {
      const request = JSON.parse(chunk.toString());
      requests.push(request);
      if (request.op === "answer") readyAnswer(request);
      else {
        const reply = { id: request.id, ok: true, decision: "allow" };
        if (request.op === "start") reply.questions = [{ id: "existing-work-choice-example" }];
        child.stdout.write(`${JSON.stringify(reply)}\n`);
      }
      done();
    } });
    child.kill = () => { child.emit("exit", 0); child.stdout.end(); child.stdin.end(); };
    process.nextTick(() => child.emit("spawn"));
    return child;
  });
  syncBuiltinESMExports();
  const cleanup = await (await loadPlugin()).setup(fake.ctx);
  try {
    await fake.drive({ args: { action: "start", request: "Synthetic request" } });
    const answer = fake.drive({ args: { action: "answer", question: "existing-work-choice-example", text: "These commits" } });
    const request = await answering;
    await fake.drive({ kind: "event", event: { type: "session.revert.staged", created: Date.now() + 1,
      data: { sessionID: "s-1", revert: { messageID: "start" } } } });
    assert.equal(requests.some(item => item.op === "session-reverted"), false);
    child.stdout.write(`${JSON.stringify({ id: request.id, ok: true, run })}\n`);
    await answer;
    await fake.drive({ tool: "read" });
    const reported = requests.find(item => item.op === "session-reverted" && item.event);
    assert.equal(reported?.run, run);
    assert.equal(reported?.message, "start");
  } finally {
    fake.stop(); await cleanup(); mock.mock.restore(); syncBuiltinESMExports();
  }
});

test("a delayed release cannot overwrite a newer run title or tracking", async () => {
  const f = fixture();
  await f.titles.begin("session", "run-a");
  f.titles.apply("session", "Run A", "run-a");
  await new Promise(setImmediate);
  f.undo.started("session", { startMessage: "start-b" }, "run-b");
  f.titles.apply("session", "Run B", "run-b");
  await new Promise(setImmediate);
  f.answer({ releaseTitle: true, run: "run-a" });
  await f.undo.event({ type: "session.revert.committed", created: 10, data: { sessionID: "session", to: "start-a" } });
  await new Promise(setImmediate);
  assert.equal(f.getTitle(), "Run B");
  assert.equal(await f.ctx.storage.get("session-undo:session"), "run-b");
});

test("a delayed release in another plugin cannot replace the newer title", async () => {
  const f = fixture(), other = sessionTitles(f.ctx, new AbortController().signal);
  await f.titles.begin("session", "run-a");
  f.titles.apply("session", "Run A", "run-a");
  await new Promise(setImmediate);
  await other.begin("session", "run-b");
  other.apply("session", "Run B", "run-b");
  await new Promise(setImmediate);
  await f.titles.release("session", "run-a");
  assert.equal(f.getTitle(), "Run B");
});

test("two plugin copies that share storage follow every title without a false lock", async () => {
  const key = "session-title:session";
  const settle = () => new Promise(setImmediate);
  for (const row of ["a stale memory", "a live title applied before its record"]) {
    const f = fixture(), other = sessionTitles(f.ctx, new AbortController().signal);
    await f.ctx.session.update({ sessionID: "session", title: "Run · plan" });
    await f.ctx.storage.set(key, { title: "Run · plan", run: "run-a", previous: "Original title" });
    other.apply("session", "Run · build", "run-a");
    await settle();
    if (row === "a stale memory") {
      f.titles.apply("session", "Run · plan approval", "run-a");
      await settle();
    } else {
      // The first copy changed the live title and has not saved its record yet.
      await f.ctx.session.update({ sessionID: "session", title: "Run · plan approval" });
    }
    other.apply("session", "Run · plan approval", "run-a");
    await settle();
    assert.equal((await f.ctx.storage.get(key)).locked, undefined, row);
    other.apply("session", "Run · PR #1 · certified", "run-a");
    await settle();
    assert.equal(f.getTitle(), "Run · PR #1 · certified", row);
    await f.ctx.session.update({ sessionID: "session", title: "Owner title" });
    f.titles.apply("session", "Run · later", "run-a");
    await settle();
    assert.equal(f.getTitle(), "Owner title", row);
    assert.equal((await f.ctx.storage.get(key)).locked, true, row);
  }
});

test("an old title record without an original uses a neutral title", async () => {
  const f = fixture();
  await f.ctx.session.update({ sessionID: "session", title: "Old run" });
  await f.ctx.storage.set("session-title:session", { title: "Old run", grace: 0 });
  await f.titles.begin("session", "run-a");
  f.titles.apply("session", "Run A", "run-a");
  await new Promise(setImmediate);
  await f.titles.release("session", "run-a");
  assert.equal(f.getTitle(), "New session");
});

test("a failed title restoration is retried before a later tool", async () => {
  const f = fixture(), update = f.ctx.session.update;
  let fail = true;
  f.ctx.session.update = async input => {
    if (input.title === "Original title" && fail) { fail = false; throw new Error("title unavailable"); }
    await update(input);
  };
  f.undo.started("session", { startMessage: "start" }, "run-a");
  f.titles.apply("session", "Run A", "run-a");
  await new Promise(setImmediate);
  f.answer({ releaseTitle: true, run: "run-a" });
  await f.undo.event({ type: "session.revert.staged", created: 10,
    data: { sessionID: "session", revert: { messageID: "start" } } });
  await new Promise(setImmediate);
  assert.equal(f.getTitle(), "Run A");
  f.answer({});
  await f.undo.before("session");
  await new Promise(setImmediate);
  assert.equal(f.getTitle(), "Original title");
});

test("tracking stops after an ordinary run ends", async () => {
  const f = fixture();
  f.undo.started("session", { startMessage: "start" }, "run-a");
  await new Promise(setImmediate);
  f.answer({ tracking: false });
  await f.undo.before("session");
  await new Promise(setImmediate);
  await f.undo.before("session");
  assert.equal(f.requests.length, 1);
});

test("a failed manual-stop notice can be retried", async () => {
  const f = fixture(), deliver = f.ctx.session.synthetic;
  let attempts = 0;
  f.ctx.session.synthetic = async input => { if (++attempts === 1) throw new Error("offline"); await deliver(input); };
  f.answer({ manualStop: "Confirm a stop." });
  const event = { type: "session.revert.staged", created: 10, data: { sessionID: "session", revert: { messageID: "start" } } };
  await f.undo.event(event);
  await new Promise(setImmediate);
  await f.undo.event(event);
  await new Promise(setImmediate);
  assert.equal(attempts, 2);
  assert.equal(f.notes.length, 1);
});

test("plugin copies that share storage send one manual-stop notice per session", async () => {
  // Each row: how the two copies handle the same undo event.
  for (const row of ["at the same time", "one after the other"]) {
    const f = fixture(), other = undoReports(f.ctx, f.ask, f.titles);
    f.answer({ manualStop: "Confirm a stop." });
    const event = { type: "session.revert.staged", created: 10, data: { sessionID: "session", revert: { messageID: "start" } } };
    if (row === "at the same time") await Promise.all([f.undo.event(event), other.event(event)]);
    else { await f.undo.event(event); await new Promise(setImmediate); await other.event(event); }
    await new Promise(setImmediate);
    assert.equal(f.requests.length, 2, row);
    assert.equal(f.notes.length, 1, row);
  }
});

test("warns once when the core cannot prove the revert", async () => {
  const f = fixture();
  f.answer({ manualStop: "The undo could not be checked. Confirm a stop to release this run." });
  f.setMessages([{ type: "user", id: "start" }]);
  const event = { type: "session.revert.staged", created: 10, data: { sessionID: "session", revert: { messageID: "earlier" } } };
  await f.undo.event(event);
  await f.undo.event(event);
  assert.equal(f.notes.length, 1);
  assert.equal(f.notes[0].resume, false);
});

const AGENT_TOOL = "http://127.0.0.1:9/agent-tool";

// A fake agent tool: it records each call and answers with the given status, or throws.
function agentTool(answer = () => ({ ok: true })) {
  const calls = [];
  const post = async (url, init) => {
    calls.push({ url, init, body: JSON.parse(init.body) });
    const reply = answer(calls.length);
    if (reply instanceof Error) throw reply;
    return reply;
  };
  return { calls, post };
}

test("task names go to the agent tool once per name, and only with its address", async () => {
  for (const { env, names, answer, sent } of [
    // One work.name call per new name; a repeat sends nothing.
    { env: { OPENCHAMBER_AGENT_TOOL_URL: AGENT_TOOL, OPENCHAMBER_AGENT_TOOL_TOKEN: "t" },
      names: ["#242 · Export rows", "#242 · Export rows", "#242 · Export rows · PR #470"],
      sent: ["#242 · Export rows", "#242 · Export rows · PR #470"] },
    // Outside OpenChamber the agent tool has no address, so nothing is sent.
    { env: {}, names: ["#242 · Export rows"], sent: [] },
    { env: { OPENCHAMBER_AGENT_TOOL_URL: AGENT_TOOL }, names: ["#242 · Export rows"], sent: [] },
    // No name, or an empty one, sends nothing.
    { env: { OPENCHAMBER_AGENT_TOOL_URL: AGENT_TOOL, OPENCHAMBER_AGENT_TOOL_TOKEN: "t" },
      names: [undefined, " ", null], sent: [] },
    // A refused or failed call is tried again with the next reply.
    { env: { OPENCHAMBER_AGENT_TOOL_URL: AGENT_TOOL, OPENCHAMBER_AGENT_TOOL_TOKEN: "t" },
      names: ["Export rows", "Export rows", "Export rows", "Export rows"],
      answer: n => (n === 1 ? { ok: false } : n === 2 ? new Error("offline") : { ok: true }),
      sent: ["Export rows", "Export rows", "Export rows"] },
  ]) {
    const tool = agentTool(answer);
    const tasks = taskNames(env, tool.post);
    for (const name of names) await tasks.apply("s-1", name);
    assert.deepEqual(tool.calls.map(call => call.body.input.title), sent, JSON.stringify({ env, names }));
    for (const call of tool.calls) {
      assert.equal(call.url, AGENT_TOOL);
      assert.equal(call.init.method, "POST");
      assert.equal(call.init.headers.authorization, "Bearer t");
      assert.equal(call.body.tool, "openchamber");
      assert.equal(call.body.sessionID, "s-1");
      assert.equal(call.body.input.action, "work.name");
    }
  }
});
