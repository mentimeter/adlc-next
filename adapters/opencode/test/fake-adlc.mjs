// A real child process with deliberately broken protocol replies. No model or shell wrapper.
import { readFileSync, unlinkSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
const mode = process.argv[2];
if (process.argv.slice(3, 5).join(" ") === "approve --chat") {
  // One answered question on stdin; echo what ADLC would need, or no text for other questions.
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
const usageLock = { freeAt: undefined, requests: 0, inbox: [], drained: [] };
// Late and overlapping starts: the first start is held or answered late; replies echo the request they carried.
let heldStart, startCount = 0;
const lateRun = "T-01J0000000000000000000000B", lateStart = /^(late-start|overlap-start)/.test(mode);
const sendBudget = (id, replyTimeoutMs, phase) => console.log(JSON.stringify({ id, replyTimeoutMs, phase }));
// A slow reply waits `ms`, or less when the test writes a release file in ADLC's folder. The nth wait of a
// name (counted from 0) ends at `release-<name>-<n>`, so a release that comes after its wait timed out cannot end a
// later wait. A test that releases a reply after the calls it checks needs no fixed wait; other tests keep `ms`.
const holds = new Map();
const hold = (name, ms) => new Promise(resolve => {
  const n = holds.get(name) ?? 0, file = `release-${name}-${n}`;
  holds.set(name, n + 1);
  const end = () => { clearTimeout(timer); clearInterval(poll); resolve(); };
  const timer = setTimeout(end, ms);
  const poll = setInterval(() => { try { unlinkSync(file); end(); } catch { /* Not released yet. */ } }, 10);
});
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
  // `too-old-always`, every run is newer than ADLC from the first request.
  if ((mode === "too-old" && !firstReply) || mode === "too-old-always") {
    firstReply = false;
    console.log(JSON.stringify({ id: r.id, ok: false, refusal: { code: "core-too-old", message: "Synthetic newer run.", next: "Update adlc-next." } }));
    continue;
  }
  if ((mode === "old-snapshot" && ["next-snapshot", "status-snapshot"].includes(r.op)) ||
      (mode === "old-status-only" && r.op === "status-snapshot")) {
    console.log(JSON.stringify({ id: r.id, ok: false, refusal: { code: "unknown-op", message: "Unknown operation.", next: "Update ADLC." } }));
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
    // Each stage waits 0.8 s less than its 1.5 s limit, and the three waits pass that limit by 0.6 s.
    if (mode === "staged-repeats") {
      for (const stage of ["git", "issue", "judge"]) {
        console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 1500, stage }));
        await new Promise(resolve => setTimeout(resolve, 700));
      }
    }
    if (mode === "stage-after-publication") {
      sendBudget(r.id, 600000, "publication");
      console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 600000, stage: "git" }));
    }
    if (mode === "stage-and-phase") console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 600000, stage: "git", phase: "publication" }));
    if (mode === "unknown-stage") console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 600000, stage: "unknown" }));
    if (mode === "progress-for-start") console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 600000, progress: true }));
    const bad = { "budget-zero": 0, "budget-fraction": 10000.5, "budget-overflow": 2147483648, "budget-string": "10000" };
    if (Object.hasOwn(bad, mode)) sendBudget(r.id, bad[mode]);
  }
  // A done that runs until a cancel or a stop on the second process ends this process. As ADLC writes its
  // done marker, the pid is on disk before the budget line, so a cancel sent after that line finds it.
  const endable = (mode === "slow-done-cancel" || mode === "slow-done-stop") && r.op === "done";
  if (endable) writeFileSync("done.pid", String(process.pid));
  if (r.op === "done" && r.replyBudget === true) {
    if (mode === "publication-budget") {
      sendBudget(r.id, 205000);
      sendBudget(r.id, 600000, "publication");
    } else if (mode === "late-budget" || mode === "late-invalid-budget") {
      await new Promise(resolve => setTimeout(resolve, 200));
      sendBudget(r.id, mode === "late-budget" ? 600000 : 0);
      if (mode === "late-budget") await new Promise(resolve => setTimeout(resolve, 800));
    } else if (mode === "progress-done") {
      // Progress frames restart the timer: each gap is shorter than the 60 s limit,
      // while the whole wait is longer than one limit.
      for (let i = 0; i < 4; i++) {
        if (i) await new Promise(resolve => setTimeout(resolve, 250));
        console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 60000, progress: true }));
      }
    } else if (mode === "unknown-progress") {
      console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 600000, progress: "yes" }));
    } else if (mode === "progress-after-publication") {
      sendBudget(r.id, 600000, "publication");
      console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 60000, progress: true }));
    } else if (mode === "progress-and-stage") {
      console.log(JSON.stringify({ id: r.id, replyTimeoutMs: 60000, progress: true, stage: "git" }));
    } else if (!["late-done", "slow-done-unbudgeted", "slow-done-unbudgeted-quick-block", "slow-done-preflight"].includes(mode)) sendBudget(r.id, 600000);
    if (mode === "late-done") await new Promise(resolve => setTimeout(resolve, 250));
  }
  // Another process holds the run lock for 0.6 s from the first usage report, four times the test's shortened
  // 150 ms usage limit. The report waits in the run's inbox and gets a pending reply at once; done waits for
  // the lock and applies the inbox first.
  if (mode === "slow-usage-before-done" && r.op === "usage") {
    usageLock.freeAt ??= Date.now() + 600;
    usageLock.requests++;
    if (Date.now() < usageLock.freeAt) {
      usageLock.inbox.push(`report-${r.id}`);
      console.log(JSON.stringify({ id: r.id, ok: true, pending: true, reportId: `report-${r.id}` }));
      continue;
    }
  }
  if (mode === "slow-usage-before-done" && r.op === "done") {
    await new Promise(resolve => setTimeout(resolve, Math.max(0, (usageLock.freeAt ?? 0) - Date.now())));
    usageLock.drained = usageLock.inbox.splice(0);
  }
  if (mode === "late-approve" && r.op === "approve") await new Promise(resolve => setTimeout(resolve, 250));
  // The slow-confirmation test releases this reply after the plugin's shortened limit passes.
  if (mode === "late-confirm" && r.op === "confirm") await hold("confirm", 3000);
  if (mode === "budgeted-silent-done" && r.op === "done") continue;
  if (endable) continue;
  // A confirmed stop on the second process ends the done, as ADLC does.
  if (mode === "slow-done-stop" && r.op === "confirm") {
    process.kill(Number(readFileSync("done.pid", "utf8")), "SIGKILL");
    console.log(JSON.stringify({ id: r.id, ok: true, status: "stopped", endedCheck: { step: "mutation", endedGroups: [] }, endChildren: ["child-a"] }));
    continue;
  }
  if (mode === "slow-done-cancel" && r.op === "cancel") {
    process.kill(Number(readFileSync("done.pid", "utf8")), "SIGKILL");
    const leftover = { code: "mutant-leftover", message: "Synthetic leftover.", next: "Restore it." };
    console.log(JSON.stringify({ id: r.id, ok: true, cancelled: true, restored: null, session: r.session, leftover }));
    continue;
  }
  if (mode.startsWith("slow-done") && r.op === "done") {
    if (mode.startsWith("slow-done-titles")) writeFileSync("title-check.json", JSON.stringify({
      run: r.run ?? "T-01J0000000000000000000000B", session: r.session, callId: r.checkCallId,
    }));
    process.send?.("slow-done");
    await hold("done", mode === "slow-done-preflight" ? 2000 : mode === "slow-done-short" ? 1000 : 4000);
    if (mode.startsWith("slow-done-titles")) unlinkSync("title-check.json");
  }
  if (mode === "slow-turn-ended" && r.op === "turn-ended") await hold("turn-ended", 4000);
  if (mode === "slow-done-then-silent" && r.op === "tool-before" && r.tool === "write") continue;
  if (["slow-done-quick-block", "slow-done-unbudgeted-quick-block"].includes(mode) && r.op === "tool-before" && r.tool === "write") {
    await hold("write", 2000);
  }
  let reply = { id: r.id, ok: true, decision: "allow", step: "fixture-step", nudge: null, text: "Call adlc_next with action next." };
  if (["slow-done-quick-block", "slow-done-unbudgeted-quick-block"].includes(mode) && r.op === "tool-before" && r.tool === "adlc_next"
      && r.args?.action === "status" && r.session === "denied-status") {
    reply.decision = "deny";
    reply.reason = "Synthetic status denial.";
  }
  if ((mode === "staged-repeats" && r.op === "start") ||
      ((mode.startsWith("slow-done") || ["capture-snapshot", "old-status-only"].includes(mode)) &&
        ["next", "next-snapshot", "status-snapshot"].includes(r.op))) reply.request = r;
  if (mode === "capture" && r.op === "start") reply.capabilities = r.capabilities;
  if (mode === "capture" && ["confirm", "approve"].includes(r.op)) reply.request = r;
  // A stop names the subagents that still work, so the adapter ends them.
  if (mode === "slow-done-capture" && r.op === "confirm") reply.endChildren = ["child-a", "", 7];
  if (mode === "capture" && r.op === "command") reply.text = JSON.stringify(r);
  if (mode === "forward-test" && ["next", "confirm"].includes(r.op)) reply.forward = `forward-${r.id}`;
  if (mode === "refuse-usage" && r.op === "usage") reply = { id: r.id, ok: false, refusal: { code: "usage-run-not-found" } };
  if (mode === "slow-usage-before-done" && r.op === "done") {
    reply.drainedBeforeCheck = usageLock.drained;
    reply.usageRequests = usageLock.requests;
  }
  // A running done: status names the running check in its title; done restores the usual title.
  if (mode.startsWith("slow-done-titles") && ["status", "status-snapshot"].includes(r.op)) {
    let marker;
    try { marker = JSON.parse(readFileSync("title-check.json", "utf8")); } catch { /* No active marker. */ }
    const selected = r.run ?? "T-01J0000000000000000000000B";
    const otherRun = ["slow-done-titles-wrong-run", "slow-done-titles-implicit-other-run"].includes(mode);
    reply.run = otherRun ? "T-01J0000000000000000000000C" : selected;
    if (marker && marker.session === r.session && marker.run === selected) {
      const otherCall = ["slow-done-titles-wrong-call", "slow-done-titles-implicit-other-run", "slow-done-titles-other-session"].includes(mode);
      const otherId = marker.callId && `${marker.callId[0] === "a" ? "b" : "a"}${marker.callId.slice(1)}`;
      const callId = mode === "slow-done-titles-old-core" ? undefined : otherCall ? otherId : marker.callId;
      reply.runningCheck = { step: "mutation", callId, command: { kind: "mutant" }, mutants: { completed: 4, total: 14 } };
      if (mode !== "slow-done-titles-child") reply.sessionTitle = "#123 · P4 Build · Mutation 4/14";
    }
  }
  if (mode.startsWith("slow-done-titles") && r.op === "done") {
    reply.run = r.run ?? "T-01J0000000000000000000000B";
    if (mode !== "slow-done-titles-child") reply.sessionTitle = "#123 · P4 Build";
  }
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
  if (mode === "slow-done-stop" && r.op === "turn-ended" && !r.wake) {
    Object.assign(reply, { nudge: null, wakeAfterMs: 1500, wakeId: r.turnId, wakeGeneration: 0 });
  }
  if (mode === "leader-notice" && r.op === "turn-ended") {
    reply.leaderNotice = {
      session: "leader", wait: "wait-1",
      text: "Run T-1 waits for the owner. Call adlc_next with action status and run T-1 to show the owner's prompt.",
    };
  }
  if (mode === "leader-notice" && r.op === "leader-notice") reply = { id: r.id, ok: true };
  if (mode === "stale-warning" && r.op === "tool-before") reply.warning = "Synthetic run of a newer core. Update adlc-next.";
  if (mode === "subagent-title" && r.op === "tool-before"
      && ["subagent", "task"].includes(r.tool) && r.args?.prompt === "Title this") {
    reply.title = "P1 Plan · Write plan";
  }
  if (mode === "deny-write" && r.op === "tool-before" && r.tool === "write") {
    reply.decision = "deny"; reply.reason = "This write is outside the step."; reply.next = "Call next to see the allowed paths.";
  }
  const delay = latency + (firstReply ? firstReplyLatency : 0) + (replies++ === slowIndex ? slowLatency : 0);
  firstReply = false;
  if (delay) await new Promise(resolve => setTimeout(resolve, delay));
  console.log(JSON.stringify(reply));
}
