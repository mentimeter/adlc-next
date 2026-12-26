import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import test from "node:test";
import { fakeContext } from "./fake-context.mjs";
import { loadPlugin } from "./load-plugin.mjs";

test("a lead chat answers a child question through the plugin", { timeout: 30000 }, async () => {
  assert.ok(process.env.ADLC_NEXT_BIN, "ADLC_NEXT_BIN must name the core binary");
  const run = process.env.ADLC_RUN;
  assert.ok(run, "ADLC_RUN must name the waiting run");
  const fake = fakeContext(process.cwd(), { availableTools: ["question", "openchamber_render"] });
  const originalGet = fake.ctx.session.get;
  const sessions = new Map([
    ["holder", { metadata: { openchamber: { kind: "operator-child", parentID: "remote" } } }],
    ["remote", {}],
  ]);
  fake.ctx.session.get = async input => ({ ...await originalGet(input), ...sessions.get(input.sessionID) });
  const cleanup = await (await loadPlugin()).setup(fake.ctx);
  try {
    // The child's tool call carries OpenChamber operator-child metadata. The plugin reports
    // the leader link to the core before the tool runs.
    await fake.drive({ session: "holder", tool: "read", args: {} });
    // The child's turn end posts the core's leader notice to the lead chat.
    const prompts = await fake.drive({
      kind: "turn", session: "holder", eventID: "event-child", seq: 1, created: 1700000000000,
    });
    const wake = prompts.find(prompt =>
      prompt.kind === "synthetic" && prompt.sessionID === "remote" && prompt.text.includes(run));
    assert.ok(wake, `no wake in ${JSON.stringify(prompts)}`);
    assert.equal(
      wake.text,
      `Run ${run} waits for the owner. Call adlc_next with action status and run ${run} to show the owner's prompt.`,
    );
    // The lead calls status and gets the child's question prompt.
    const status = await fake.drive({ session: "remote", args: { action: "status", run } });
    assert.equal(status.result.ok, true, JSON.stringify(status));
    assert.equal(status.result.leaderWait.run, run, JSON.stringify(status));
    assert.equal(status.result.leaderWait.holder, "holder", JSON.stringify(status));
    assert.equal(status.result.questionPrompt.tool, "question", JSON.stringify(status));
    assert.equal(status.result.questionPrompt.args.questions[0].header, "D1", JSON.stringify(status));
    // The completed form goes through the plugin to the real core.
    const form = await fake.drive({
      session: "remote", tool: "question", args: status.result.questionPrompt.args,
      result: { content: [], output: { answers: [["CSV"]] } },
    });
    assert.equal(form.decision, "allow", JSON.stringify(form));
    assert.match(form.result.content[0]?.text ?? "", /recorded the owner's answers/);
    // The plugin reported the wake delivery to the core.
    const log = (await readFile(join(process.cwd(), ".git", "adlc-next", "runs", run, "log.jsonl"), "utf8")).trim().split("\n");
    const delivered = log.find(line => line.includes("\"leader-notice\"") && line.includes("\"delivered\":true"));
    assert.ok(delivered, "the core log holds no leader-notice delivery report");
  } finally {
    fake.stop();
    await cleanup?.();
  }
});
