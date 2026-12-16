// An install that changes undo.mjs takes effect at the next hook call, without an OpenCode restart.
import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { fakeContext } from "./fake-context.mjs";
import { loadPlugin } from "./load-plugin.mjs";

const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const spawn = childProcess.spawn;
// Longer than the loader's one-second check interval.
const pause = () => new Promise(resolve => setTimeout(resolve, 1100));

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
  } finally {
    fake.stop();
    await cleanup?.();
    await Promise.all(closed);
    mock.mock.restore();
    syncBuiltinESMExports();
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
