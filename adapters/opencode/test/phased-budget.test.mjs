import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { copyFile, mkdtemp, rm, writeFile } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { fakeContext } from "./fake-context.mjs";

const fixture = fileURLToPath(new URL("./fake-adlc.mjs", import.meta.url));
const spawn = childProcess.spawn;

async function exercise(t, mode, scenario, config) {
  const dir = await mkdtemp(join(tmpdir(), "adlc-phased-budget-"));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const closed = [], titlePolls = [], titleDones = [], quickTraffic = [], pollReplies = [], pollWaiters = new Set();
  const budget = Promise.withResolvers(), sentDone = Promise.withResolvers();
  const replied = Promise.withResolvers(), blocked = Promise.withResolvers(), sentUsage = Promise.withResolvers();
  const sentUndo = Promise.withResolvers(), sentSecondDone = Promise.withResolvers();
  const blockedMode = ["slow-done-quick-block", "slow-done-unbudgeted-quick-block"].includes(mode);
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    const snapshotSwitch = ["snapshot-replaced", "snapshot-unsupported", "status-unsupported"].includes(mode);
    const childMode = !snapshotSwitch ? mode : closed.length === 0 ? "slow-done-preflight"
      : mode === "snapshot-unsupported" ? "old-snapshot" : mode === "status-unsupported" ? "old-status-only"
      : closed.length === 1 ? "replaced" : "slow-done-preflight";
    const child = spawn(process.execPath, [fixture, childMode, ...args], opts);
    if (["slow-done", "slow-done-cancel", "slow-done-stop", "slow-done-short", "slow-done-quick-block", "slow-done-capture"].includes(mode) && closed.length === 0) {
      const lines = createInterface({ input: child.stdout });
      lines.on("line", line => {
        if (JSON.parse(line).replyTimeoutMs === 600000) budget.resolve();
      });
    }
    // ADLC reads its input in order, so a request written after done waits for done on this process.
    if ((["slow-done-unbudgeted", "slow-done-unbudgeted-quick-block", "slow-done-preflight", "slow-usage-before-done"].includes(mode) || snapshotSwitch) && closed.length === 0) {
      const write = child.stdin.write.bind(child.stdin);
      child.stdin.write = (line, ...rest) => {
        const ok = write(line, ...rest);
        const op = JSON.parse(line).op;
        if (op === "done") sentDone.resolve();
        if (op === "usage") sentUsage.resolve();
        return ok;
      };
    }
    if (mode === "slow-done-short" && closed.length === 0) {
      const write = child.stdin.write.bind(child.stdin);
      let count = 0;
      child.stdin.write = (line, ...rest) => {
        const result = write(line, ...rest);
        if (JSON.parse(line).op === "done" && ++count === 2) sentSecondDone.resolve();
        return result;
      };
    }
    if (blockedMode || snapshotSwitch || ["capture-snapshot", "slow-done-capture"].includes(mode)) {
      const index = closed.length, requests = quickTraffic[index] = [];
      const write = child.stdin.write.bind(child.stdin);
      child.stdin.write = (line, ...rest) => {
        const request = JSON.parse(line);
        requests.push(request);
        const result = write(line, ...rest);
        if (index === 1 && request.op === "tool-before" && request.tool === "write") blocked.resolve();
        if (index === 0 && request.op === "session-reverted" && request.event === true) sentUndo.resolve();
        return result;
      };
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
    if (mode.startsWith("slow-done-titles")) {
      const write = child.stdin.write.bind(child.stdin), asked = new Map();
      child.stdin.write = (line, ...rest) => {
        const request = JSON.parse(String(line));
        if (["status", "status-snapshot"].includes(request.op)) titlePolls.push(request), asked.set(request.id, request);
        if (request.op === "done") titleDones.push(request);
        return write(line, ...rest);
      };
      // A poll counts once its reply names the running check, which ADLC adds only while done runs. This
      // reader sees the line before the plugin's does, so the count waits for setImmediate: by then the plugin has
      // read the line, and its title write has applied or refused the title, as that chain uses only promises.
      createInterface({ input: child.stdout }).on("line", line => {
        const reply = JSON.parse(line), request = asked.get(reply.id);
        if (request && reply.runningCheck) setImmediate(() => { pollReplies.push(request); for (const wake of pollWaiters) wake(); });
      });
    }
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir, { config });
  // Ends the next slow reply of that name now (see `hold` in fake-adlc.mjs), instead of at its fixed time. Each
  // test holds a name in one core only, so the test and ADLC count the same waits.
  const released = new Map();
  fake.release = name => {
    const n = released.get(name) ?? 0;
    released.set(name, n + 1);
    return writeFile(join(dir, `release-${name}-${n}`), "");
  };
  // Resolves once the plugin has handled a check-title poll reply of the session that names the running check, or
  // when `ended` settles.
  fake.pollAnswered = (session, ended) => new Promise(resolve => {
    const look = () => { if (pollReplies.some(request => request.session === session)) resolve(); };
    pollWaiters.add(look);
    look();
    ended.then(resolve, resolve);
  });
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    const signal = ["slow-done-unbudgeted", "slow-done-unbudgeted-quick-block", "slow-done-preflight", "slow-usage-before-done", "snapshot-replaced", "snapshot-unsupported", "status-unsupported"].includes(mode) ? sentDone.promise : budget.promise;
    if (scenario) return await scenario(fake, signal, () => closed.length,
      blockedMode ? blocked.promise : mode === "slow-usage-before-done" ? sentUsage.promise : replied.promise,
      () => titlePolls, () => titleDones, () => quickTraffic, sentUndo.promise, sentSecondDone.promise);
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
  assert.equal(reply.result.request.replyProgress, true);
});

test("progress frames restart the timer while a done check runs", async t => {
  const reply = await exercise(t, "progress-done", fake => fake.drive({ args: { action: "done" } }));
  assert.equal(reply.result.ok, true);
  assert.equal(reply.result.step, "fixture-step");
});

for (const [mode, action] of [
  ["stage-after-publication", "start"], ["stage-and-phase", "start"], ["unknown-stage", "start"],
  ["double-budget", "start"], ["progress-for-start", "start"],
  ["unknown-progress", "done"], ["progress-after-publication", "done"], ["progress-and-stage", "done"],
]) {
  test(`${mode} stops ADLC`, async t => {
    const run = action === "start"
      ? exercise(t, mode)
      : exercise(t, mode, fake => fake.drive({ args: { action: "done" } }));
    await assert.rejects(run, /sent a reply that is not JSON or breaks the protocol/);
  });
}

// `slow-done` announces its limit before it waits; `slow-done-unbudgeted` waits before any frame.
for (const mode of ["slow-done", "slow-done-unbudgeted"]) test(`${mode}: a long done does not hold up tool checks, status or next`, async t => {
  await exercise(t, mode, async (fake, budget, serveSpawns) => {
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
      fake.drive({ session: "main", args: { action: "next" } }),
    ]);
    const [write, state, next] = await Promise.race([quick, earlyDone]);
    assert.equal(write.decision, "allow");
    assert.equal(state.result.ok, true);
    assert.equal(next.result.ok, true);
    assert.equal(next.result.request.op, "next-snapshot");
    assert.ok(performance.now() - started < 2000, "quick calls took more than 2 seconds");
    assert.equal(serveSpawns(), 4);
    await fake.release("done");
    assert.equal((await done).result.ok, true);
  });
});

test("a long done does not hold up why, owner verbs or a child's call end, and a stop ends the children", async t => {
  await exercise(t, "slow-done-capture", async (fake, budget, serveSpawns, _blocked, _polls, _dones, traffic) => {
    const aborted = [];
    fake.ctx.session.abort = async input => { aborted.push(input.sessionID); };
    assert.equal((await fake.drive({ args: { action: "status" } })).result.ok, true);
    const done = fake.drive({ args: { action: "done" } });
    const earlyDone = done.then(() => assert.fail("done replied before the quick calls"));
    await Promise.race([budget, earlyDone]);
    const started = performance.now();
    const replies = await Promise.race([Promise.all([
      fake.drive({ args: { action: "why" } }),
      fake.drive({ args: { action: "answer", question: "D1", text: "CSV" } }),
      fake.drive({ args: { action: "approve" } }),
      fake.drive({ args: { action: "rebase" } }),
      fake.drive({ args: { action: "confirm", kind: "stop", params: {}, reason: "Restart" } }),
      fake.drive({ session: "child-a", parentSession: "s-1", tool: "bash", args: { command: "true" } }),
    ]), earlyDone]);
    assert.ok(performance.now() - started < 2000, "quick calls took more than 2 seconds");
    for (const reply of replies.slice(0, 5)) assert.equal(reply.result.ok, true);
    assert.deepEqual(aborted, ["child-a"]);
    const sent = traffic().slice(1).flat();
    for (const op of ["why", "answer", "approve", "rebase", "confirm"]) assert.ok(sent.some(r => r.op === op), op);
    const before = sent.find(r => r.op === "tool-before" && r.session === "child-a" && r.tool === "bash");
    assert.ok(before?.callId, JSON.stringify(before));
    await new Promise(resolve => setTimeout(resolve, 100));
    const after = traffic().slice(1).flat().find(r => r.op === "tool-after" && r.session === "child-a");
    assert.equal(after?.callId, before.callId);
    assert.ok(!traffic()[0].some(r => r.op === "tool-after"), "tool-after waited behind done");
    await fake.release("done");
    assert.equal((await done).result.ok, true);
    // An interrupted or failed session reports an aborted turn end, not a plain one.
    for (const [type, session] of [["session.execution.interrupted", "child-a"], ["session.execution.failed", "child-b"]]) {
      await fake.drive({ kind: "event", event: { id: `event-${session}`, type, data: { sessionID: session } } });
    }
    await new Promise(resolve => setTimeout(resolve, 200));
    const ended = traffic().flat().filter(r => r.op === "turn-ended");
    assert.deepEqual(ended.map(r => [r.session, r.aborted]), [["child-a", true], ["child-b", true]]);
  });
});

for (const mode of ["slow-done-quick-block", "slow-done-unbudgeted-quick-block"]) {
  test(`${mode}: a blocked quick tool check does not hold up next or status during done`, async t => {
    await exercise(t, mode, async (fake, budget, serveSpawns, blocked, _polls, _dones, traffic, sentUndo) => {
      assert.equal((await fake.drive({ args: { action: "status" } })).result.ok, true);
      await fake.ctx.storage.set("session-undo:s-1", "T-01J0000000000000000000000B");
      fake.ctx.session.context = async () => [];
      const run = "T-01J0000000000000000000000A";
      const done = fake.drive({ args: { action: "done", run } });
      void done.catch(() => {});
      await budget;
      const write = fake.drive({ tool: "write", args: { filePath: "note.md" } });
      void write.catch(() => {});
      await blocked;
      const earlyWrite = write.then(() => assert.fail("tool check returned before next and status"));
      const otherRun = "T-01J0000000000000000000000B";
      const [next, status, sameRun, alias, lowercase, otherRoot, related] = await Promise.race([Promise.all([
        fake.drive({ args: { action: "next" } }),
        fake.drive({ args: { action: "status" } }),
        fake.drive({ args: { action: "next", run } }),
        fake.drive({ args: { action: "next", run: "#7" } }),
        fake.drive({ args: { action: "next", run: otherRun.toLowerCase() } }),
        fake.drive({ session: "separate-root", args: { action: "next", run: otherRun } }),
        fake.drive({ session: "child", parentSession: "s-1", args: { action: "next", run: otherRun } }),
      ]), earlyWrite]);
      // Different ids or parent chains alone do not prove disjoint run and worktree scope.
      for (const reply of [next, sameRun, alias, lowercase, otherRoot, related]) {
        assert.equal(reply.result.request.op, "next-snapshot");
      }
      const childGuard = traffic().flat().find(r => r.op === "tool-before" && r.session === "child");
      const rootGuard = traffic().flat().find(r => r.op === "tool-before" && r.session === "separate-root");
      assert.equal(childGuard?.parentSession, "s-1");
      assert.equal(rootGuard?.parentSession, null);
      assert.equal(status.result.ok, true);
      assert.equal(status.result.request.op, "status-snapshot");
      const statusLane = traffic().slice(1).find(requests => requests.some(r => r.op === "status-snapshot" && r.session === "s-1"));
      assert.ok(statusLane, "status did not reach a separate connection");
      const undo = statusLane.findIndex(r => r.op === "session-reverted" && r.event === false);
      const guard = statusLane.findIndex(r => r.op === "tool-before" && r.args?.action === "status");
      const request = statusLane.findIndex(r => r.op === "status-snapshot" && r.session === "s-1");
      assert.ok(undo >= 0 && undo < guard && guard < request, JSON.stringify(statusLane));
      await assert.rejects(Promise.race([
        fake.drive({ session: "denied-status", args: { action: "status" } }), earlyWrite,
      ]), /Synthetic status denial/);
      assert.ok(!traffic().flat().some(r => ["status", "status-snapshot"].includes(r.op) && r.session === "denied-status"));
      assert.equal(serveSpawns(), 4);
      await fake.drive({ kind: "event", event: { type: "session.revert.staged", created: Date.now(),
        data: { sessionID: "s-1", revert: { messageID: "start" } } } });
      await sentUndo;
      const earlyDone = done.then(() => assert.fail("done returned before the undo snapshots"));
      const [undoNext, undoStatus] = await Promise.race([Promise.all([
        fake.drive({ args: { action: "next" } }),
        fake.drive({ args: { action: "status" } }),
      ]), earlyDone]);
      assert.equal(undoNext.result.request.op, "next-snapshot");
      assert.equal(undoStatus.result.request.op, "status-snapshot");
      await assert.rejects(Promise.race([
        fake.drive({ session: "denied-status", args: { action: "status" } }), earlyDone,
      ]), /Synthetic status denial/);
      assert.ok(!traffic().flat().some(r => ["status", "status-snapshot"].includes(r.op) && r.session === "denied-status"));
      // The event may settle after the guard but before the tool executor starts.
      const heldNext = await fake.holdCall({ args: { action: "next" } });
      const heldStatus = await fake.holdCall({ args: { action: "status" } });
      const edit = fake.drive({ tool: "edit", args: { filePath: "note.md" } });
      void edit.catch(() => {});
      const waited = await Promise.race([edit.then(() => false), new Promise(resolve => setTimeout(() => resolve(true), 100))]);
      assert.equal(waited, true, "a mutating tool passed before the undo event settled");
      await fake.release("write");
      assert.equal((await write).decision, "allow");
      await fake.release("done");
      assert.equal((await done).result.ok, true);
      assert.equal((await edit).decision, "allow");
      heldNext.release();
      heldStatus.release();
      assert.equal((await heldNext.result).result.request.op, "next-snapshot");
      assert.equal((await heldStatus.result).result.request.op, "status-snapshot");
      const resumed = await fake.drive({ session: "separate-root", args: { action: "next", run: otherRun } });
      assert.equal(resumed.result.request.op, "next");
    });
  });
}

test("a pending undo without done permits only read-only snapshots", async t => {
  await exercise(t, "capture-snapshot", async (fake, _signal, _spawns, _blocked, _polls, _dones, traffic) => {
    assert.equal((await fake.drive({ args: { action: "status" } })).result.ok, true);
    const otherRun = "T-01J0000000000000000000000B";
    await fake.ctx.storage.set("session-undo:other", otherRun);
    const reading = Promise.withResolvers(), release = Promise.withResolvers();
    fake.ctx.session.context = async () => { reading.resolve(); await release.promise; return []; };
    await fake.drive({ kind: "event", event: { type: "session.revert.staged", created: Date.now(),
      data: { sessionID: "s-1", revert: { messageID: "start" } } } });
    await reading.promise;
    let timer, edit, relatedEdit, done;
    try {
      const deadline = new Promise((_, reject) => { timer = setTimeout(() => reject(new Error("snapshots waited for undo")), 2000); });
      const [next, status, other, related] = await Promise.race([Promise.all([
        fake.drive({ args: { action: "next" } }),
        fake.drive({ args: { action: "status" } }),
        fake.drive({ session: "other", args: { action: "next", run: otherRun } }),
        fake.drive({ session: "child", parentSession: "s-1", args: { action: "next", run: otherRun } }),
      ]), deadline]);
      assert.equal(next.result.request.op, "next-snapshot");
      assert.equal(status.result.request.op, "status-snapshot");
      assert.equal(other.result.request.op, "next-snapshot");
      assert.equal(related.result.request.op, "next-snapshot");
      edit = fake.drive({ session: "other", tool: "edit", args: { filePath: "note.md" } });
      relatedEdit = fake.drive({ session: "child", tool: "edit", args: { filePath: "related.md" } });
      done = fake.drive({ session: "other", args: { action: "done" } });
      void edit.catch(() => {});
      void relatedEdit.catch(() => {});
      void done.catch(() => {});
      const premature = await Promise.race([
        edit.then(() => "edit"), relatedEdit.then(() => "related edit"), done.then(() => "done"),
        new Promise(resolve => setTimeout(() => resolve(null), 100)),
      ]);
      // A distinct parent chain and a locally remembered run id are not proof of disjoint runs.
      assert.equal(premature, null, "a mutating call passed before the undo event settled");
      assert.ok(!traffic().flat().some(r => r.op === "done" || (r.op === "tool-before" && r.tool === "edit")));
    } finally {
      clearTimeout(timer);
      release.resolve();
    }
    assert.equal((await edit).decision, "allow");
    assert.equal((await relatedEdit).decision, "allow");
    assert.equal((await done).result.ok, true);
    const resumed = await fake.drive({ session: "other", args: { action: "next", run: otherRun } });
    assert.equal(resumed.result.request.op, "next");
  });
});

test("snapshots retry replacement and older cores refuse without bypassing pending undo", async t => {
  for (const mode of ["snapshot-replaced", "snapshot-unsupported", "status-unsupported"]) {
    await exercise(t, mode, async (fake, sent, serveSpawns, _blocked, _polls, _dones, traffic, sentUndo) => {
      assert.equal((await fake.drive({ args: { action: "status" } })).result.ok, true);
      fake.ctx.session.context = async () => [];
      const done = fake.drive({ args: { action: "done" } });
      void done.catch(() => {});
      await sent;
      await fake.drive({ kind: "event", event: { type: "session.revert.staged", created: Date.now(),
        data: { sessionID: "s-1", revert: { messageID: "start" } } } });
      await sentUndo;
      const earlyDone = done.then(() => assert.fail("done returned before the undo snapshots"));
      const replies = await Promise.race([Promise.all([
        fake.drive({ args: { action: "next" } }),
        fake.drive({ args: { action: "status" } }),
      ]), earlyDone]);
      const [next, status] = replies.map(reply => reply.result);
      if (mode === "snapshot-replaced") {
        assert.equal(next.ok, true);
        assert.equal(next.request.op, "next-snapshot");
        assert.equal(status.ok, true);
        assert.equal(status.request.op, "status-snapshot");
        assert.equal(serveSpawns(), 4);
      } else {
        if (mode === "status-unsupported") assert.equal(next.request.op, "next-snapshot");
        else assert.equal(next.refusal.code, "unknown-op");
        assert.equal(status.refusal.code, "unknown-op");
        assert.equal(serveSpawns(), 3);
      }
      const heldNext = await fake.holdCall({ args: { action: "next" } });
      const heldStatus = await fake.holdCall({ args: { action: "status" } });
      const edit = fake.drive({ tool: "edit", args: { filePath: "note.md" } });
      void edit.catch(() => {});
      const waited = await Promise.race([edit.then(() => false), new Promise(resolve => setTimeout(() => resolve(true), 100))]);
      assert.equal(waited, true, "a mutating tool passed before the undo event settled");
      await fake.release("done");
      assert.equal((await done).result.ok, true);
      assert.equal((await edit).decision, "allow");
      heldNext.release();
      heldStatus.release();
      const [laterNext, laterStatus] = (await Promise.all([heldNext.result, heldStatus.result])).map(reply => reply.result);
      if (mode === "snapshot-replaced") {
        assert.equal(laterNext.request.op, "next-snapshot");
        assert.equal(laterStatus.request.op, "status-snapshot");
      } else {
        if (mode === "status-unsupported") assert.equal(laterNext.request.op, "next-snapshot");
        else assert.equal(laterNext.refusal.code, "unknown-op");
        assert.equal(laterStatus.refusal.code, "unknown-op");
      }
      const requests = traffic().flat();
      assert.ok(!requests.some(r => r.op === "next"), JSON.stringify(requests));
      assert.equal(requests.filter(r => r.op === "status").length, 1, JSON.stringify(requests));
    });
  }
});

test("a queued done survives an older usage request's short watchdog", async t => {
  await exercise(t, "slow-usage-before-done", async (fake, sentDone, _spawns, sentUsage) => {
    assert.equal((await fake.drive({ args: { action: "status" } })).result.ok, true);
    const held = await fake.holdCall({ args: { action: "done" } });
    const result = held.result.then(value => value, error => ({ error: error.message }));
    fake.ctx.session.context = async () => [{ type: "assistant", id: "message-a" }];
    const nativeSetTimeout = globalThis.setTimeout;
    const timer = t.mock.method(globalThis, "setTimeout", (fn, ms, ...args) =>
      nativeSetTimeout(fn, ms === 10000 || ms === 60000 ? 150 : ms, ...args));
    try {
      await fake.drive({ kind: "turn" });
      await sentUsage;
      held.release();
      await sentDone;
      const done = await result;
      assert.equal(done.result?.ok, true, JSON.stringify(done));
      // The pending reply counts as delivered: one usage request, applied by done before its check.
      assert.equal(done.result.usageRequests, 1, JSON.stringify(done));
      assert.equal(done.result.drainedBeforeCheck.length, 1, JSON.stringify(done));
    } finally {
      held.release();
      timer.mock.restore();
    }
  });
});

test("a later queued done keeps snapshots read-only when the first done returns", async t => {
  await exercise(t, "slow-done-short", async (fake, budget, _spawns, _blocked, _polls, _dones, _traffic, _undo, sentSecond) => {
    assert.equal((await fake.drive({ args: { action: "status" } })).result.ok, true);
    const run = "T-01J0000000000000000000000A";
    const first = fake.drive({ session: "first", args: { action: "done", run } });
    await budget;
    const second = fake.drive({ session: "second", args: { action: "done", run } });
    await sentSecond;
    await fake.release("done");
    assert.equal((await first).result.ok, true);
    const [next, status] = await Promise.all([
      fake.drive({ args: { action: "next", run } }),
      fake.drive({ args: { action: "status", run } }),
    ]);
    assert.equal(next.result.request.op, "next-snapshot");
    assert.equal(status.result.request.op, "status-snapshot");
    await fake.release("done");
    assert.equal((await second).result.ok, true);
  });
});

test("next does not dispatch when a different active run has a same-run done queued", async t => {
  await exercise(t, "slow-done-short", async (fake, budget, _spawns, _blocked, _polls, _dones, _traffic, _undo, sentSecond) => {
    const activeRun = "T-01J0000000000000000000000A", queuedRun = "T-01J0000000000000000000000B";
    const first = fake.drive({ session: "first", args: { action: "done", run: activeRun } });
    await budget;
    const second = fake.drive({ session: "second", args: { action: "done", run: queuedRun } });
    await sentSecond;
    const earlyFirst = first.then(() => assert.fail("the first done returned before the next snapshot"));
    const next = await Promise.race([fake.drive({ args: { action: "next", run: queuedRun } }), earlyFirst]);
    assert.equal(next.result.request.op, "next-snapshot");
    await fake.release("done");
    assert.equal((await first).result.ok, true);
    await fake.release("done");
    assert.equal((await second).result.ok, true);
  });
});

test("a queued operation does not shorten a budgeted done", async t => {
  await exercise(t, "slow-done-short", async (fake, budget) => {
    assert.equal((await fake.drive({ args: { action: "status" } })).result.ok, true);
    const nativeSetTimeout = globalThis.setTimeout;
    const timer = t.mock.method(globalThis, "setTimeout", (fn, ms, ...args) =>
      nativeSetTimeout(fn, ms === 10000 || ms === 60000 ? 100 : ms, ...args));
    try {
      const done = fake.drive({ args: { action: "done" } });
      await budget;
      const queued = fake.drive({ kind: "command", text: "Add a note" });
      assert.equal((await done).result.ok, true);
      assert.ok((await queued).length > 0);
    } finally {
      timer.mock.restore();
    }
  });
});

test("a long done shows the running check in the title, and its reply restores the title", async t => {
  await exercise(t, "slow-done-titles", async fake => {
    const running = fake.drive({ args: { action: "done" } });
    await fake.pollAnswered("s-1", running);
    await fake.release("done");
    const done = await running;
    assert.equal(done.result.ok, true);
    const titles = (await fake.drive({ kind: "session-updates" })).map(update => update.title);
    assert.ok(titles.length >= 2, JSON.stringify(titles));
    assert.equal(titles[0], "#123 · P4 Build · Mutation 4/14");
    assert.equal(titles.at(-1), "#123 · P4 Build");
    assert.ok(titles.every(title => !title.includes("⏳")), JSON.stringify(titles));
  }, { checkTitlePoll: { after: 200, every: 300 } });
});

test("a cancelled done ends its core through cancel, and the next call starts a new core at once", async t => {
  await exercise(t, "slow-done-cancel", async (fake, budget, serveSpawns) => {
    const cancel = new AbortController();
    const done = fake.drive({ session: "main", args: { action: "done" }, signal: cancel.signal });
    await budget;
    cancel.abort();
    await assert.rejects(done, /^Error: The call was cancelled\. Call next to resume\. Synthetic leftover\. Restore it\.$/);
    assert.equal(serveSpawns(), 2);
    const started = performance.now();
    const status = await fake.drive({ session: "main", args: { action: "status" } });
    assert.equal(status.result.ok, true);
    assert.equal(serveSpawns(), 3);
    assert.ok(performance.now() - started < 2000, "the next call waited for ADLC");
  });
});

test("a stop that ends a running done restarts ADLC, keeps the armed wakes, and the next call starts a new core at once", async t => {
  await exercise(t, "slow-done-stop", async (fake, budget, serveSpawns) => {
    const aborted = [], nudged = Promise.withResolvers();
    fake.ctx.session.abort = async input => { aborted.push(input.sessionID); };
    for (const name of ["prompt", "synthetic"]) {
      const deliver = fake.ctx.session[name];
      fake.ctx.session[name] = async input => { await deliver(input); if (input.text === "Queued turn answered.") nudged.resolve(); };
    }
    // ADLC arms a wake for this turn end. It must reach the new core after the restart.
    assert.deepEqual(await fake.drive({ kind: "turn", session: "main" }), []);
    const done = fake.drive({ session: "main", args: { action: "done" } });
    void done.catch(() => {});
    await budget;
    const stop = await fake.drive({ session: "main", args: { action: "confirm", kind: "stop", params: {}, reason: "Restart" } });
    assert.equal(stop.result.endedCheck.step, "mutation");
    assert.deepEqual(aborted, ["child-a"]);
    await assert.rejects(done);
    const spawned = serveSpawns();
    const started = performance.now();
    const status = await fake.drive({ session: "main", args: { action: "status" } });
    assert.equal(status.result.ok, true);
    assert.equal(serveSpawns(), spawned + 1);
    assert.ok(performance.now() - started < 2000, "the next call waited for ADLC");
    // The armed wake is due 1.5 s after the turn end; wait at most 2 s for its nudge.
    await Promise.race([nudged.promise, new Promise(resolve => setTimeout(resolve, 2000))]);
    const prompts = await fake.drive({ kind: "prompts" });
    assert.ok(prompts.some(prompt => prompt.text === "Queued turn answered."), JSON.stringify(prompts));
  });
});

test("check polls reject another run, call, session or an unqualified snapshot", async t => {
  const run = "T-01J0000000000000000000000B";
  for (const row of [
    { name: "explicit run", mode: "slow-done-titles", run, expected: ["#123 · P4 Build · Mutation 4/14", "#123 · P4 Build"] },
    { name: "wrong explicit run", mode: "slow-done-titles-wrong-run", run, expected: ["#123 · P4 Build"] },
    { name: "implicit other run", mode: "slow-done-titles-implicit-other-run", expected: ["#123 · P4 Build"] },
    { name: "different call on the same run", mode: "slow-done-titles-wrong-call", expected: ["#123 · P4 Build"] },
    { name: "other session's call", mode: "slow-done-titles-other-session", expected: ["#123 · P4 Build"] },
    { name: "old core without call identity", mode: "slow-done-titles-old-core", expected: ["#123 · P4 Build"] },
    { name: "child", mode: "slow-done-titles-child", run, expected: [] },
  ]) {
    await exercise(t, row.mode, async (fake, _signal, _spawns, _unused, polls) => {
      const running = fake.drive({ args: { action: "done", ...(row.run ? { run: row.run } : {}) } });
      await fake.pollAnswered("s-1", running);
      await fake.release("done");
      const done = await running;
      assert.equal(done.result.ok, true, row.name);
      assert.ok(polls().length > 0, row.name);
      assert.ok(polls().every(request => request.run === row.run), row.name);
      const titles = (await fake.drive({ kind: "session-updates" })).map(update => update.title);
      assert.deepEqual(titles, row.expected, row.name);
    }, { checkTitlePoll: { after: 200, every: 300 } });
  }
  await exercise(t, "slow-done-titles", async (fake, _signal, _spawns, _unused, polls, dones) => {
    const first = fake.drive({ session: "root-a", args: { action: "done", run } });
    await new Promise(resolve => setTimeout(resolve, 600));
    const second = fake.drive({ session: "root-b", args: { action: "done", run: "T-01J0000000000000000000000C" } });
    await new Promise(resolve => setTimeout(resolve, 600));
    assert.ok(polls().some(request => request.session === "root-a"), "active run was polled");
    assert.ok(!polls().some(request => request.session === "root-b"), "queued run was polled");
    assert.equal(await fake.drive({ kind: "current-title", session: "root-b" }), undefined, "queued run");
    await fake.release("done");
    await fake.pollAnswered("root-b", second);
    await fake.release("done");
    await Promise.all([first, second]);
    assert.ok(polls().some(request => request.session === "root-b"), "second run was polled once active");
    const ids = dones().map(request => request.checkCallId);
    assert.equal(ids.length, 2);
    assert.ok(ids.every(id => /^[0-9a-f-]{36}$/.test(id)));
    assert.notEqual(ids[0], ids[1]);
  }, { checkTitlePoll: { after: 100, every: 200 } });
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
    await fake.release("turn-ended");
    assert.equal((await replied).ok, true);
    await ended;
  });
});
