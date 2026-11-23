import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { randomBytes } from "node:crypto";
import { copyFile, mkdtemp, rm } from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { fakeContext } from "./fake-context.mjs";

const fixture = fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const spawn = childProcess.spawn;

async function exercise(t, mode, run = fake => fake.drive({ args: { action: "start", request: "Edit README.md" } })) {
  const dir = await mkdtemp(join(tmpdir(), "adlc-phased-budget-"));
  const entry = join(dir, "index.mjs");
  await copyFile(new URL("../index.ts", import.meta.url), entry);
  const closed = [];
  const mock = t.mock.method(childProcess, "spawn", (bin, args, opts) => {
    const child = spawn(process.execPath, [fixture, mode, ...args], opts);
    closed.push(new Promise(resolve => child.once("close", resolve)));
    return child;
  });
  syncBuiltinESMExports();
  const fake = fakeContext(dir);
  let cleanup;
  try {
    cleanup = await (await import(pathToFileURL(entry).href)).default.setup(fake.ctx);
    return await run(fake, closed);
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
});

for (const mode of ["stage-after-publication", "stage-and-phase", "unknown-stage", "double-budget"]) {
  test(`${mode} stops the core`, async t => {
    await assert.rejects(exercise(t, mode), /stopped or sent an invalid reply/);
  });
}

test("an existing-work answer accepts publication and keeps the core", async t => {
  const question = `existing-work-choice-${randomBytes(32).toString("hex")}`;
  await exercise(t, "answer-publication", async (fake, closed) => {
    const answer = await fake.drive({ args: { action: "answer", question, text: "These commits" } });
    assert.equal(answer.result.ok, true);
    assert.equal(answer.result.request.question, question);
    assert.equal(answer.result.request.text, "These commits");
    assert.equal(answer.result.request.replyBudget, true);
    assert.equal(answer.result.request.replyPhases, true);
    const status = await fake.drive({ args: { action: "status" } });
    assert.equal(status.result.ok, true);
    assert.equal(closed.length, 1);
  });
});

test("publication stops the core for unrelated or malformed answers", async t => {
  const nonce = randomBytes(32).toString("hex");
  for (const question of ["D1", "existing-work-choice-", `existing-work-choice-${nonce.slice(1)}`,
    `existing-work-choice-${nonce}0`, `existing-work-choice-${nonce}\n`, `existing-work-choice-${"g".repeat(64)}`,
    `existing-work-choice-${"A".repeat(64)}`, undefined, null, 42]) {
    await assert.rejects(exercise(t, "answer-publication", fake =>
      fake.drive({ args: { action: "answer", question, text: "These commits" } })), /stopped or sent an invalid reply/);
  }
});

test("a matching question does not permit publication for another operation", async t => {
  const question = `existing-work-choice-${randomBytes(32).toString("hex")}`;
  await assert.rejects(exercise(t, "publication-for-status", fake =>
    fake.drive({ args: { action: "status", question } })), /stopped or sent an invalid reply/);
});

for (const mode of ["answer-publication-twice", "answer-publication-then-stage"]) {
  test(`${mode} stops the core`, async t => {
    const question = `existing-work-choice-${randomBytes(32).toString("hex")}`;
    await assert.rejects(exercise(t, mode, fake =>
      fake.drive({ args: { action: "answer", question, text: "These commits" } })), /stopped or sent an invalid reply/);
  });
}
