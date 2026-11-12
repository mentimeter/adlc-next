// A real child process with deliberately broken protocol replies. No model or shell wrapper.
import { createInterface } from "node:readline";
const mode = process.argv[2];
let first = true;
process.send?.("ready");
for await (const line of createInterface({ input: process.stdin })) {
  const r = JSON.parse(line);
  if (mode === "skip-oldest" && first) { first = false; continue; }
  if (mode === "exit") process.exit(0);
  if (mode === "junk") { console.log("not JSON"); continue; }
  if (mode === `silent-${r.op}` || mode === "silent") continue;
  if (mode.startsWith("slow-done") && r.op === "done") {
    process.send?.("slow-done");
    await new Promise(resolve => setTimeout(resolve, 4000));
  }
  if (mode === "slow-done-then-silent" && r.op === "tool-before" && r.tool === "write") continue;
  let reply = { id: r.id, ok: true, decision: "allow", step: "fixture-step", nudge: null, text: "Call adlc_next with action next." };
  if (mode === "null-id") reply.id = null;
  if (mode === "unknown-id") reply.id += 999;
  if (mode === "missing-decision") delete reply.decision;
  if (mode === "unknown-decision") reply.decision = "maybe";
  if (mode === "truthy-ok") reply.ok = "yes";
  if (mode === "missing-ok") delete reply.ok;
  if (mode.startsWith("slow-done") && r.op === "turn-ended") reply.nudge = "Queued turn answered.";
  if (mode === "deny-write" && r.op === "tool-before" && r.tool === "write") {
    reply.decision = "deny"; reply.reason = "This write is outside the step."; reply.next = "Call next to see the allowed paths.";
  }
  console.log(JSON.stringify(reply));
}
