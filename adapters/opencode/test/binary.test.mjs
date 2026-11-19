import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { copyFile, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { fakeContext } from "./fake-context.mjs";

const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const spawn = childProcess.spawn;

for (const [name, pinFile, override] of [
  ["uses the pin for serve and chat approval", true],
  ["prefers the environment override", true, "override-adlc-next"],
  ["falls back to PATH on a missing pin", false],
  ["falls back to PATH on an invalid pin", '"relative/adlc-next"'],
]) {
  test(name, async t => {
    const dir = await mkdtemp(join(tmpdir(), "adlc-plugin-binary-"));
    t.after(() => rm(dir, { recursive: true, force: true }));
    const project = join(dir, "project");
    await mkdir(project);
    const pin = join(dir, "core café", "adlc-next");
    const entry = join(dir, "index.mjs");
    await copyFile(new URL("../index.ts", import.meta.url), entry);
    if (pinFile) await writeFile(join(dir, "binary.json"), pinFile === true ? JSON.stringify(pin) : pinFile);

    const before = process.env.ADLC_NEXT_BIN;
    if (override) process.env.ADLC_NEXT_BIN = override;
    else delete process.env.ADLC_NEXT_BIN;
    const calls = [], closed = [];
    const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
      calls.push([bin, ...args]);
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
      const result = await fake.drive({
        tool: "question",
        args: { questions: [{ header: "Plan approval" }] },
        result: { content: [], output: { answers: [["Approve"]] } },
      });
      assert.equal(result.decision, "allow");
      assert.equal(result.result.content[0].text, 'chat s-1 [["Approve"]]');
      const expected = override ?? (pinFile === true ? pin : "adlc-next");
      assert.deepEqual(calls, [[expected, "serve"], [expected, "approve", "--chat"]]);
    } finally {
      fake.stop();
      await cleanup?.();
      await Promise.all(closed);
      mock.mock.restore();
      syncBuiltinESMExports();
      if (before === undefined) delete process.env.ADLC_NEXT_BIN;
      else process.env.ADLC_NEXT_BIN = before;
    }
  });
}
