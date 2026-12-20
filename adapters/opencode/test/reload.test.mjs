// An install that changes undo.mjs takes effect at the next hook call, without an OpenCode restart.
import assert from "node:assert/strict";
import childProcess from "node:child_process";
import fs from "node:fs";
import { copyFile, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { fakeContext } from "./fake-context.mjs";
import { loadPlugin } from "./load-plugin.mjs";
import { copyLifecycle } from "../lifecycle.mjs";

const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const spawn = childProcess.spawn;
// The loader looks at undo.mjs at most once a second, by Date.now(). A pause moves that clock 1.1 s on, past the
// interval, instead of waiting for it.
const now = Date.now;
let skipped = 0;
Date.now = () => now() + skipped;
const pause = async () => { skipped += 1100; };

test("retired copies close after their calls or at the time limit", t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const owners = new Map(), lifecycle = copyLifecycle(owners), closed = [];
  const copy = (name, busy) => ({ busy, adlc: { close: () => closed.push(name) } });
  const idle = copy("idle", 0), finishing = copy("finishing", 1), overdue = copy("overdue", 1);
  owners.set("first", finishing).set("second", overdue);
  lifecycle.retire(idle);
  lifecycle.retire(finishing);
  lifecycle.retire(overdue);
  assert.deepEqual(closed, ["idle"]);
  lifecycle.release(finishing);
  assert.deepEqual(closed, ["idle", "finishing"]);
  assert.equal(owners.has("first"), false);
  t.mock.timers.tick(600000);
  assert.deepEqual(closed, ["idle", "finishing", "overdue"]);
  assert.equal(owners.size, 0);
  assert.equal(lifecycle.old.size, 0);
  lifecycle.close(overdue);
  assert.equal(closed.length, 3);
});

test("the first load works with older undo code and without a private copy", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-reload-first-"));
  const folder = {}, entry = await loadPlugin(folder), fake = fakeContext(dir);
  const oldUndo = await readFile(join(folder.path, "undo.mjs"), "utf8");
  assert.ok(!oldUndo.includes("export function copyLifecycle"));
  const mock = t.mock.method(fs, "mkdtempSync", () => { throw new Error("no temporary folder"); });
  syncBuiltinESMExports();
  let cleanup;
  try {
    cleanup = await entry.setup(fake.ctx);
    assert.deepEqual((await fake.drive({ kind: "registered" })).commands, ["adlc-next", "adlc-next-update"]);
  } finally {
    fake.stop();
    await cleanup?.();
    mock.mock.restore();
    syncBuiltinESMExports();
    await rm(dir, { recursive: true, force: true });
  }
});

test("a plugin initialization failure is not hidden on first load", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-reload-init-failure-"));
  const folder = {}, entry = await loadPlugin(folder), fake = fakeContext(dir);
  await writeFile(join(folder.path, "undo.mjs"), 'export function plugin() { throw new Error("initialization failed"); }');
  const mock = t.mock.method(fs, "mkdtempSync", () => { throw new Error("no temporary folder"); });
  syncBuiltinESMExports();
  try {
    await assert.rejects(entry.setup(fake.ctx), /initialization failed/);
  } finally {
    fake.stop();
    mock.mock.restore();
    syncBuiltinESMExports();
    await rm(dir, { recursive: true, force: true });
  }
});

test("a missing lifecycle module fails visibly and a repaired install can start", async () => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-reload-missing-"));
  const entry = join(dir, "index.mjs"), fake = fakeContext(dir);
  let cleanup;
  try {
    await copyFile(new URL("../index.ts", import.meta.url), entry);
    await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
    await assert.rejects(import(pathToFileURL(entry).href), { code: "ERR_MODULE_NOT_FOUND" });
    await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
    const repaired = await import(`${pathToFileURL(entry).href}?repaired`);
    cleanup = await repaired.default.setup(fake.ctx);
    assert.deepEqual((await fake.drive({ kind: "registered" })).commands, ["adlc-next", "adlc-next-update"]);
  } finally {
    fake.stop();
    await cleanup?.();
    await rm(dir, { recursive: true, force: true });
  }
});

test("a changed undo.mjs reaches the next hook call, and a broken one keeps the loaded code", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-reload-"));
  const closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, argv, opts) => {
    const child = spawn(process.execPath, [fixture, "normal", "0", "0", "[]", ...argv], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const folder = {}, fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await loadPlugin(folder)).setup(fake.ctx);
    const status = { args: { action: "status" } };
    assert.equal((await fake.drive(status)).result.reloaded, undefined);

    // An install writes new plugin code: here, code that marks each reply of the agent tool.
    const file = join(folder.path, "undo.mjs"), code = await readFile(file, "utf8");
    const marked = code.replace("return { content: JSON.stringify(r) };", "return { content: JSON.stringify({ ...r, reloaded: true }) };");
    assert.notEqual(marked, code);
    // A write admitted by the old copy stays open across the install. A done in the
    // same message must wait for its after hook; another session must not wait.
    const write = await fake.holdCall({ tool: "write", args: { filePath: "note.md" } });
    try {
      await writeFile(file, marked);
      await pause();
      assert.equal((await fake.drive(status)).result.reloaded, true);
      const done = fake.drive({ args: { action: "done" } });
      const other = await fake.drive({ session: "other", args: { action: "done" } });
      assert.equal(other.result.reloaded, true);
      const otherMessage = await fake.drive({ messageID: "m-2", args: { action: "done" } });
      assert.equal(otherMessage.result.reloaded, true);
      assert.equal(closed.length, 2, "the new copy started while the old write was open");
      assert.equal(await Promise.race([done.then(() => "done"), new Promise(r => setTimeout(() => r("waiting"), 150))]), "waiting");
      write.release();
      await write.result;
      assert.equal((await done).result.reloaded, true);
    } finally { write.release(); await write.result; }
    await pause();
    assert.equal((await fake.drive(status)).result.reloaded, true);
    // The old copy had no call in progress, so it closed and stopped its core.
    await closed[0];
    assert.equal(closed.length, 2);

    // Reload older code with no lifecycle export while the new copy has an open call.
    assert.ok(!code.includes("export function copyLifecycle"));
    const newerWrite = await fake.holdCall({ tool: "write", args: { filePath: "other.md" } });
    try {
      await writeFile(file, code);
      await pause();
      assert.equal((await fake.drive(status)).result.reloaded, undefined);
      const done = fake.drive({ args: { action: "done" } });
      assert.equal(await Promise.race([done.then(() => "done"), new Promise(r => setTimeout(() => r("waiting"), 150))]), "waiting");
      newerWrite.release();
      await newerWrite.result;
      assert.equal((await done).result.reloaded, undefined);
    } finally { newerWrite.release(); await newerWrite.result; }
    await closed[1];
    await writeFile(file, marked);
    await pause();
    assert.equal((await fake.drive(status)).result.reloaded, true);

    // Code that does not load leaves the loaded code in place, with one notice.
    await writeFile(file, `${marked}\nthis is not JavaScript\n`);
    await pause();
    assert.equal((await fake.drive(status)).result.reloaded, true);
    await pause();
    assert.equal((await fake.drive(status)).result.reloaded, true);
    const notices = await fake.drive({ kind: "prompts" });
    assert.equal(notices.length, 1, JSON.stringify(notices));
    assert.equal(notices[0].kind, "synthetic");
    assert.match(notices[0].text, /could not load its new plugin code/);

    // A later load cannot fall back to the source when the private copy fails.
    await writeFile(file, `${marked}\n// private copy failure\n`);
    await pause();
    const writeMock = t.mock.method(fs, "writeFileSync", () => { throw new Error("copy failed"); });
    syncBuiltinESMExports();
    try {
      assert.equal((await fake.drive(status)).result.reloaded, true);
      const copyNotices = await fake.drive({ kind: "prompts" });
      assert.equal(copyNotices.length, 1, JSON.stringify(copyNotices));
      assert.match(copyNotices[0].text, /copy failed/);
    } finally {
      writeMock.mock.restore();
      syncBuiltinESMExports();
    }
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
    await rm(dir, { recursive: true, force: true });
  }
});

test("a reloaded plugin keeps an older copy's done read-only", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-reload-done-")), closed = [], sent = Promise.withResolvers();
  const mock = t.mock.method(childProcess, "spawn", (_bin, argv, opts) => {
    const child = spawn(process.execPath, [fixture, "slow-done", ...argv], opts);
    const write = child.stdin.write.bind(child.stdin);
    child.stdin.write = (line, ...rest) => {
      const result = write(line, ...rest);
      if (JSON.parse(line).op === "done") sent.resolve();
      return result;
    };
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const folder = {}, fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await loadPlugin(folder)).setup(fake.ctx);
    assert.equal((await fake.drive({ args: { action: "status" } })).result.ok, true);
    const done = fake.drive({ args: { action: "done" } });
    void done.catch(() => {});
    await sent.promise;
    // Each reload writes code that marks each reply of the agent tool with the copy that served it.
    const file = join(folder.path, "undo.mjs"), code = await readFile(file, "utf8");
    const marked = copy => code.replace("return { content: JSON.stringify(r) };", `return { content: JSON.stringify({ ...r, copy: "${copy}" }) };`);
    assert.notEqual(marked("first"), code);
    await writeFile(file, marked("first"));
    await pause();
    const earlyDone = done.then(() => assert.fail("done returned before the new copy's snapshots"));
    const [next, status] = await Promise.race([Promise.all([
      fake.drive({ args: { action: "next" } }),
      fake.drive({ args: { action: "status" } }),
    ]), earlyDone]);
    assert.equal(next.result.copy, "first");
    assert.equal(status.result.copy, "first");
    assert.equal(next.result.request.op, "next-snapshot");
    assert.equal(status.result.request.op, "status-snapshot");
    const held = await fake.holdCall({ args: { action: "status" } });
    try {
      await writeFile(file, marked("second"));
      await pause();
      // Ends the fake core's slow done now (see `hold` in fake-core.mjs).
      await writeFile(join(dir, "release-done-0"), "");
      const result = (await done).result;
      assert.equal(result.ok, true);
      assert.equal(result.copy, undefined, "the original copy answers its own done");
    } finally {
      held.release();
    }
    const heldStatus = (await held.result).result;
    // The first copy checked the held status; the second copy runs it and keeps it read-only.
    assert.equal(heldStatus.copy, "second");
    assert.equal(heldStatus.request.op, "status-snapshot");
  } finally {
    fake.stop(); await cleanup?.(); await Promise.all(closed);
    mock.mock.restore(); syncBuiltinESMExports();
    await rm(dir, { recursive: true, force: true });
  }
});

test("/adlc-next-update asks the core with op command, through the plugin code that is current", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-reload-command-"));
  const closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, argv, opts) => {
    const child = spawn(process.execPath, [fixture, "capture", "0", "0", "[]", ...argv], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const folder = {}, fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await loadPlugin(folder)).setup(fake.ctx);
    assert.deepEqual((await fake.drive({ kind: "registered" })).commands, ["adlc-next", "adlc-next-update"]);
    // The fake core answers with the request that it got, and the plugin sends that text as the prompt.
    const asked = async text => {
      const prompts = await fake.drive({ kind: "command", name: "adlc-next-update", text });
      assert.equal(prompts.length, 1, JSON.stringify(prompts));
      const { op, name, arguments: args } = JSON.parse(prompts[0].text);
      return { op, name, arguments: args };
    };
    assert.deepEqual(await asked("pr 42"), { op: "command", name: "adlc-next-update", arguments: "pr 42" });

    // New plugin code changes what the registered command does, without a new registration.
    const file = join(folder.path, "undo.mjs"), code = await readFile(file, "utf8");
    const changed = code.replace('{ name: "adlc-next-update", arguments: prompt.text }', '{ name: "adlc-next-update", arguments: `new ${prompt.text}` }');
    assert.notEqual(changed, code);
    assert.ok(!changed.includes("export function copyLifecycle"));
    await writeFile(file, changed);
    await pause();
    assert.deepEqual(await asked("main"), { op: "command", name: "adlc-next-update", arguments: "new main" });
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
    await rm(dir, { recursive: true, force: true });
  }
});
