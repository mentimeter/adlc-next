import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { copyFile, mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { fakeContext } from "./fake-context.mjs";

const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const spawn = childProcess.spawn;

for (const [name, pinFile, override, retry] of [
  ["uses the pin for serve and chat approval", true],
  ["prefers the environment override", true, "override-adlc-next"],
  ["falls back to PATH on a missing pin", false],
  ["falls back to PATH on an invalid pin", '"relative/adlc-next"'],
  ["falls back to PATH when the pin points to a directory", "directory"],
  ["falls back to PATH when the pinned binary is gone", "gone"],
  ["falls back to PATH on a dangling pinned symlink", "dangling"],
  ["reads the pin again after a failed start", true, undefined, true],
]) {
  test(name, { skip: pinFile === "dangling" && process.platform === "win32" }, async t => {
    const dir = await mkdtemp(join(tmpdir(), "adlc-plugin-binary-"));
    t.after(() => rm(dir, { recursive: true, force: true }));
    const project = join(dir, "project");
    await mkdir(project);
    const pin = join(dir, "core café", "adlc-next");
    const replacement = join(dir, "replacement");
    const config = join(dir, "binary.json");
    const entry = join(dir, "index.mjs");
    await mkdir(join(dir, "core café"));
    if (pinFile === true) await writeFile(pin, "");
    if (pinFile === "directory") await mkdir(pin);
    if (pinFile === "dangling") await symlink(replacement, pin);
    await copyFile(new URL("../index.ts", import.meta.url), entry);
    await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
    await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
    if (pinFile) await writeFile(config, pinFile === '"relative/adlc-next"' ? pinFile : JSON.stringify(pin));
    // The PATH fallback takes adlc-next from an absolute PATH folder, never a relative one.
    const onPath = join(dir, "bin", process.platform === "win32" ? "adlc-next.exe" : "adlc-next");
    await mkdir(join(dir, "bin"));
    await writeFile(onPath, "");
    await writeFile(join(project, process.platform === "win32" ? "adlc-next.exe" : "adlc-next"), "");

    const before = process.env.ADLC_NEXT_BIN, path = process.env.PATH;
    process.env.PATH = [".", "", join(dir, "bin")].join(process.platform === "win32" ? ";" : ":");
    if (override) process.env.ADLC_NEXT_BIN = override;
    else delete process.env.ADLC_NEXT_BIN;
    const calls = [], closed = [];
    let now = Date.now();
    if (retry) t.mock.method(Date, "now", () => now);
    const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
      calls.push([bin, ...args]);
      if (retry && calls.length === 1) throw new Error("fixture startup failure");
      const child = spawn(process.execPath, [fixture, "allow", ...args], opts);
      closed.push(new Promise(resolve => child.once("close", resolve)));
      return child;
    });
    syncBuiltinESMExports();
    const fake = fakeContext(project);
    let cleanup;
    try {
      const { default: plugin } = await import(pathToFileURL(entry).href);
      cleanup = await plugin.setup(fake.ctx);
      if (retry) {
        await assert.rejects(fake.drive({ kind: "command" }), /adlc-next is unavailable/);
        await writeFile(replacement, "");
        await writeFile(config, JSON.stringify(replacement));
        now += 5000;
      }
      const result = await fake.drive({
        tool: "question",
        args: { questions: [{ header: "Plan approval" }] },
        result: { content: [], output: { answers: [["Approve"]] } },
      });
      assert.equal(result.decision, "allow");
      assert.equal(result.result.content[0].text, 'chat s-1 [["Approve"]]');
      const expected = override ?? (retry ? replacement : pinFile === true ? pin : onPath);
      assert.deepEqual(calls, [...(retry ? [[pin, "serve"]] : []), [expected, "serve"], [expected, "approve", "--chat"]]);
    } finally {
      fake.stop();
      await cleanup?.();
      await Promise.all(closed);
      mock.mock.restore();
      syncBuiltinESMExports();
      if (before === undefined) delete process.env.ADLC_NEXT_BIN;
      else process.env.ADLC_NEXT_BIN = before;
      process.env.PATH = path;
    }
  });
}

test("never runs a bare program name when no absolute PATH folder holds adlc-next", async t => {
  const dir = await mkdtemp(join(tmpdir(), "adlc-plugin-binary-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const project = join(dir, "project");
  await mkdir(project);
  // A file in the working folder is what a bare name would run on Windows.
  await writeFile(join(project, process.platform === "win32" ? "adlc-next.exe" : "adlc-next"), "");
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  await copyFile(new URL("../undo.mjs", import.meta.url), join(dir, "undo.mjs"));
  await copyFile(new URL("../lifecycle.mjs", import.meta.url), join(dir, "lifecycle.mjs"));
  const before = process.env.ADLC_NEXT_BIN, path = process.env.PATH;
  delete process.env.ADLC_NEXT_BIN;
  process.env.PATH = [".", ""].join(process.platform === "win32" ? ";" : ":");
  const calls = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args) => {
    calls.push([bin, ...args]);
    throw new Error("no core may start");
  });
  syncBuiltinESMExports();
  const fake = fakeContext(project);
  let cleanup;
  try {
    const { default: plugin } = await import(pathToFileURL(entry).href);
    cleanup = await plugin.setup(fake.ctx);
    await assert.rejects(fake.drive({ kind: "command" }), /adlc-next is unavailable/);
    assert.deepEqual(calls, []);
  } finally {
    fake.stop();
    await cleanup?.();
    mock.mock.restore();
    syncBuiltinESMExports();
    if (before === undefined) delete process.env.ADLC_NEXT_BIN;
    else process.env.ADLC_NEXT_BIN = before;
    process.env.PATH = path;
  }
});
