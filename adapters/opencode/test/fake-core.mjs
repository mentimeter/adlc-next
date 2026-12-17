// A real child process with deliberately broken protocol replies. No model or shell wrapper.
import { readFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
const mode = process.argv[2];
if (process.argv.slice(3, 5).join(" ") === "approve --chat") {
  // One answered question on stdin; echo what the core would need, or no text for other questions.
  let input = ""; for await (const chunk of process.stdin) input += chunk;
  const r = JSON.parse(input), header = r.input?.questions?.[0]?.header;
  await new Promise(resolve => setTimeout(resolve, Number(process.argv[5] ?? 0)));
  if (mode === "chat-junk") { console.log("not JSON"); process.exit(0); }
  if (mode === "forward-test" || mode === "late-start-forward") { console.log(JSON.stringify({ ok: true, text: JSON.stringify(r.nonces) })); process.exit(0); }
  if (mode === "capture-envelope") { console.log(JSON.stringify({ ok: true, text: JSON.stringify(r) })); process.exit(0); }
  console.log(JSON.stringify({ ok: true, text: header === "Plan approval" ? `chat ${r.session} ${JSON.stringify(r.answers)}` : r.tool?.endsWith("openchamber_render") ? `page ${r.session} ${JSON.stringify(r.input)} ${JSON.stringify(r.data)}` : header === "Owner confirmation" ? `confirmation ${r.session} ${JSON.stringify(r.answers)}` : null }));
  process.exit(0);
}
// A core that refuses at its launch check: one refusal line with no request id, then exit code 2.
if (mode === "refuse-start") {
  const refusal = { code: "launch-environment", message: "Synthetic launch refusal.", next: "Start OpenCode from a clean shell.", audience: "owner" };
  console.log(JSON.stringify({ ok: false, refusal }));
  // The shim driver waits for "ready" or for this exit before its first call. The plugin can stop this process
  // when it reads the refusal, before "ready" arrives.
  if (process.send) process.send("ready", () => process.exit(2));
  else process.exit(2);
}
const latency = Number(process.argv[3] ?? 0);
const firstReplyLatency = Number(process.argv[4] ?? 0);
// `[n, ms]`: the reply at 0-based position n waits ms more, so a test can make a later reply late.
const [slowIndex, slowLatency] = JSON.parse(process.argv[5] || "[]");
let first = true, firstReply = true, replies = 0;
let awayAsked = false;
let heldDone;
// Late and overlapping starts: the first start is held or answered late; replies echo the request they carried.
let heldStart, startCount = 0;
const lateRun = "T-01J0000000000000000000000B", lateStart = /^(late-start|overlap-start)/.test(mode);
const sendBudget = (id, replyTimeoutMs, phase) => console.log(JSON.stringify({ id, replyTimeoutMs, phase }));
process.send?.("ready");
for await (const line of createInterface({ input: process.stdin })) {
  const r = JSON.parse(line);
  if (mode === "skip-oldest" && first) { first = false; continue; }
  if (mode === "overlap-start" && r.op === "command" && heldStart) {
    // Answer the newer command first, then the start that was sent before it.
    console.log(JSON.stringify({ id: r.id, ok: true, text: "Call adlc_next with action start.", request: r.arguments }));
    console.log(JSON.stringify(heldStart));
    heldStart = undefined;
    continue;
  }
  if (mode === "exit" || (mode === "exit-on-bash" && r.tool === "bash")) process.exit(0);
  if (mode === "crash") process.exit(101);
  // A core whose file a new install replaced after its first reply: it refuses the next request unhandled and stops.
  if (mode === "replaced" && !firstReply) {
    console.log(JSON.stringify({ id: r.id, ok: false, refusal: { code: "core-replaced", message: "Synthetic replaced core.", next: "Start serve again." } }));
    process.exit(0);
  }
  // An old core that runs on after an install: after its first reply, every run is newer than itself. With
  // `too-old-always`, every run is newer than the core from the first request.
  if ((mode === "too-old" && !firstReply) || mode === "too-old-always") {
    firstReply = false;
    console.log(JSON.stringify({ id: r.id, ok: false, refusal: { code: "core-too-old", message: "Synthetic newer run.", next: "Update adlc-next." } }));
    continue;
  }
  if (mode === "junk") { console.log("not JSON"); continue; }
  if (mode === `silent-${r.op}` || mode === "silent") continue;
  if (mode === "phase-without-budget" && r.op === "start") sendBudget(r.id, undefined, "publication");
  if (mode === "publication-for-status" && r.op === "status") sendBudget(r.id, 600000, "publication");
  if (mode === "budget-for-later" && r.op === "done") { heldDone = r.id; process.send?.("slow-done"); continue; }
  if (heldDone !== undefined && mode === "budget-for-later") {
    sendBudget(r.id, 600000);
    console.log(JSON.stringify({ id: heldDone, ok: true, step: "fixture-step" }));
    heldDone = undefined;
  }
  if (r.op === "start") {
    if (mode === "double-budget") { sendBudget(r.id, 600000); sendBudget(r.id, 600000); }
    if (mode === "double-publication-budget") { sendBudget(r.id, 600000, "publication"); sendBudget(r.id, 600000, "publication"); }
    if (mode === "work-after-publication") { sendBudget(r.id, 600000, "publication"); sendBudget(r.id, 600000); }
    if (mode === "unknown-budget-phase") sendBudget(r.id, 600000, "other");
    if (mode === "staged-repeats") {
      for (const stage of ["git", "issue", "judge"]) {
        console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 1500, stage }));
        await new Promise(resolve => setTimeout(resolve, 900));
      }
    }
    if (mode === "stage-after-publication") {
      sendBudget(r.id, 600000, "publication");
      console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 600000, stage: "git" }));
    }
    if (mode === "stage-and-phase") console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 600000, stage: "git", phase: "publication" }));
    if (mode === "unknown-stage") console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 600000, stage: "unknown" }));
    const bad = { "budget-zero": 0, "budget-fraction": 10000.5, "budget-overflow": 2147483648, "budget-string": "10000" };
    if (Object.hasOwn(bad, mode)) sendBudget(r.id, bad[mode]);
  }
  if (r.op === "done" && r.replyBudget === true) {
    if (mode === "publication-budget") {
      sendBudget(r.id, 205000);
      sendBudget(r.id, 600000, "publication");
    } else if (mode === "late-budget" || mode === "late-invalid-budget") {
      await new Promise(resolve => setTimeout(resolve, 200));
      sendBudget(r.id, mode === "late-budget" ? 600000 : 0);
      if (mode === "late-budget") await new Promise(resolve => setTimeout(resolve, 800));
    } else if (mode !== "late-done" && mode !== "slow-done-unbudgeted") sendBudget(r.id, 600000);
    if (mode === "late-done") await new Promise(resolve => setTimeout(resolve, 250));
  }
  if (mode === "late-approve" && r.op === "approve") await new Promise(resolve => setTimeout(resolve, 250));
  // Longer than the shortened limit of the slow-confirmation test, by a wide margin.
  if (mode === "late-confirm" && r.op === "confirm") await new Promise(resolve => setTimeout(resolve, 3000));
  if (mode === "budgeted-silent-done" && r.op === "done") continue;
  // A done that runs until a cancel on the second process ends this process.
  if (mode === "slow-done-cancel" && r.op === "done") {
    writeFileSync("done.pid", String(process.pid));
    continue;
  }
  if (mode === "slow-done-cancel" && r.op === "cancel") {
    process.kill(Number(readFileSync("done.pid", "utf8")), "SIGKILL");
    const leftover = { code: "mutant-leftover", message: "Synthetic leftover.", next: "Restore it." };
    console.log(JSON.stringify({ id: r.id, ok: true, cancelled: true, restored: null, session: r.session, leftover }));
    continue;
  }
  if (mode.startsWith("slow-done") && r.op === "done") {
    process.send?.("slow-done");
    await new Promise(resolve => setTimeout(resolve, 4000));
  }
  if (mode === "slow-turn-ended" && r.op === "turn-ended") {
    await new Promise(resolve => setTimeout(resolve, 4000));
  }
  if (mode === "slow-done-then-silent" && r.op === "tool-before" && r.tool === "write") continue;
  let reply = { id: r.id, ok: true, decision: "allow", step: "fixture-step", nudge: null, text: "Call adlc_next with action next." };
  if (mode === "staged-repeats" && r.op === "start") reply.request = r;
  if (mode === "capture" && r.op === "start") reply.capabilities = r.capabilities;
  if (mode === "capture" && ["confirm", "approve"].includes(r.op)) reply.request = r;
  if (mode === "capture" && r.op === "command") reply.text = JSON.stringify(r);
  if (mode === "forward-test" && ["next", "confirm"].includes(r.op)) reply.forward = `forward-${r.id}`;
  if (mode === "refuse-usage" && r.op === "usage") reply = { id: r.id, ok: false, refusal: { code: "usage-run-not-found" } };
  // A running done: status names the running check in its title; done restores the usual title.
  if (mode === "slow-done-titles" && r.op === "status") {
    reply.sessionTitle = "#123 · P4 Build · Mutation 4/14";
    reply.runningCheck = { step: "mutation", mutants: { completed: 4, total: 14 } };
  }
  if (mode === "slow-done-titles" && r.op === "done") reply.sessionTitle = "#123 · P4 Build";
  if (mode === "session-titles" && r.op !== "tool-before") {
    reply.sessionTitle = {
      start: "#123 · plan", next: "#123 · build", status: "#123 · build",
      done: "#123 · review", answer: "#123 · verify", why: "Not a title update",
      "turn-ended": "#123 · PR #470 · certified",
    }[r.op];
  }
  if ((mode === "away-wake" || mode === "late-away-wake") && r.op === "turn-ended") {
    if (!awayAsked) { reply.wakeAfterMs = 5000; awayAsked = true; }
    else reply.nudge = "Answered while you were away: D1: CSV. Call adlc_next with action next.";
    if (mode === "late-away-wake") await new Promise(resolve => setTimeout(resolve, 250));
  }
  if (lateStart && r.op === "command") reply.request = r.arguments;
  if (lateStart && r.op === "start") {
    reply.run = lateRun; reply.request = r.request ?? null;
    if (startCount++ === 0) {
      if (mode === "overlap-start") { heldStart = reply; process.send?.("slow-done"); continue; }
      const refusal = { "late-start-refused": "run-documents-check", "late-start-run-open": "run-open" }[mode];
      if (refusal) reply = { id: r.id, ok: false, request: reply.request, refusal: { code: refusal, message: "Synthetic refusal.", next: "Call next." } };
      await new Promise(resolve => setTimeout(resolve, 250));
    }
  }
  if (mode === "late-answer" && r.op === "answer") await new Promise(resolve => setTimeout(resolve, 250));
  // A start reply that arrives after the plugin's limit still carries its forward nonce.
  if (mode === "late-start-forward" && r.op === "start") {
    reply.forward = `forward-${r.id}`;
    await new Promise(resolve => setTimeout(resolve, 250));
  }
  if (mode === "null-id") reply.id = null;
  if (mode === "unknown-id") reply.id += 999;
  if (mode === "missing-decision") delete reply.decision;
  if (mode === "unknown-decision") reply.decision = "maybe";
  if (mode === "truthy-ok") reply.ok = "yes";
  if (mode === "missing-ok") delete reply.ok;
  if (mode.startsWith("slow-done") && r.op === "turn-ended") reply.nudge = "Queued turn answered.";
  if (mode === "stale-warning" && r.op === "tool-before") reply.warning = "Synthetic run of a newer core. Update adlc-next.";
  if (mode === "deny-write" && r.op === "tool-before" && r.tool === "write") {
    reply.decision = "deny"; reply.reason = "This write is outside the step."; reply.next = "Call next to see the allowed paths.";
  }
  const delay = latency + (firstReply ? firstReplyLatency : 0) + (replies++ === slowIndex ? slowLatency : 0);
  firstReply = false;
  if (delay) await new Promise(resolve => setTimeout(resolve, delay));
  console.log(JSON.stringify(reply));
}
