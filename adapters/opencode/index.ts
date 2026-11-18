import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
export default { id: "adlc-next", async setup(ctx) {
  const install = "adlc-next is unavailable. To repair it, install adlc-next, put it on PATH, then run adlc-next doctor.";
  const recover = "adlc-next stopped answering or sent an invalid reply. Run adlc-next doctor, then restart OpenCode.";
  const bin = process.env.ADLC_NEXT_BIN || "adlc-next", cwd = ctx.location.directory;
  const child = spawn(bin, ["serve"], { cwd, stdio: ["pipe", "pipe", "ignore"] });
  const pending = new Map(), calls = new Map(), parents = new Map(), wakes = new Map(), requests = new Map();
  const isRead = tool => ["read", "glob", "grep", "list"].includes(tool), scope = e => JSON.stringify([e.sessionID, e.messageID]);
  const callID = e => JSON.stringify([e.sessionID, e.messageID, e.id, e.tool]), tracked = e => !["adlc_next", "execute"].includes(e.tool);
  const prune = () => { for (const [id, c] of calls) if (!c.admitted && Date.now() - c.at >= 10000) calls.delete(id); };
  const finish = e => { if (!tracked(e)) return; const id = callID(e), c = calls.get(id); if (c && --c.count === 0) calls.delete(id); };
  const abort = new AbortController(); let failure = "", serial = 0, spawned = false, timer;
  const failed = () => { if (failure) return; failure = spawned ? recover : install;
    clearTimeout(timer); for (const t of wakes.values()) clearTimeout(t); wakes.clear();
    for (const p of pending.values()) p.reject(new Error(failure)); pending.clear(); child.kill(); };
  const arm = () => { clearTimeout(timer); const p = pending.values().next().value; if (p) timer = setTimeout(failed, p.timeout); };
  const ready = new Promise(resolve => { child.once("spawn", () => { spawned = true; resolve(); }); child.once("error", () => { failed(); resolve(); }); });
  child.on("exit", failed); child.stdin.on("error", failed); const lines = createInterface({ input: child.stdout }); lines.on("close", failed);
  lines.on("line", line => {
    try { const r = JSON.parse(line), p = pending.get(r?.id), head = pending.keys().next().value; if (!p) return failed();
      pending.delete(r.id); if (r.id === head) arm(); p.resolve(r); }
    catch { failed(); }
  });
  const ask = async (session, op, args = {}) => {
    await ready; if (failure) throw new Error(failure); const id = ++serial;
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject, timeout: op === "done" ? 600000 : 10000 }); if (pending.size === 1) arm();
      child.stdin.write(JSON.stringify({ ...args, id, session, op }) + "\n");
    });
  };
  await ctx.tool.hook("execute.before", async e => {
    prune(); const id = callID(e), entry = calls.get(id) ?? { key: scope(e), at: Date.now(), count: 0, admitted: false };
    if (tracked(e)) { entry.count++; calls.set(id, entry); }
    try {
      await ready;
      if (failure) { if (!isRead(e.tool)) throw new Error(failure); return; }
      if (!parents.has(e.sessionID)) parents.set(e.sessionID, (await ctx.session.get({ sessionID: e.sessionID })).parentID ?? null);
      const r = await ask(e.sessionID, "tool-before", { tool: e.tool, args: e.input, parentSession: parents.get(e.sessionID) });
      if (r.ok !== true || r.decision !== "allow") throw new Error([r.reason ?? r.refusal?.message ?? "The core did not allow this call.",
        r.next ?? r.refusal?.next ?? "Call adlc_next with action next."].join(" "));
      if (tracked(e)) { entry.admitted = true; calls.set(id, entry); }
    } catch (error) { finish(e); if (failure && isRead(e.tool)) return; throw error; }
  });
  // A person's answer to the core's approval prompt goes to `adlc-next approve --chat`; its text replaces the tool result.
  const chat = input => new Promise(resolve => {
    let out = ""; const p = spawn(bin, ["approve", "--chat"], { cwd, stdio: ["pipe", "pipe", "ignore"] }), t = setTimeout(() => p.kill(), 600000);
    p.stdout.on("data", d => { out += d; }); p.on("error", () => resolve(null)); p.stdin.on("error", () => {}); p.stdin.end(JSON.stringify(input));
    p.on("close", () => { clearTimeout(t); try { resolve(JSON.parse(out)); } catch { resolve(null); } }); });
  await ctx.tool.hook("execute.after", async e => { finish(e); if (e.tool !== "question" || e.status !== "completed" || !e.result) return;
    const r = await chat({ session: e.sessionID, input: e.input, answers: e.result.output?.answers });
    if (r?.text) e.result.content = [{ type: "text", text: r.text }]; });
  const capabilities = { toolHook: true, subagents: true, modelPerDispatch: true, turnEnded: true,
    questions: true, notifications: false, commandExpansion: true, approvalPrompt: true };
  await ctx.tool.transform(editor => editor.add({
    name: "adlc_next", options: { codemode: false }, description: "Follow the core's step packet. Relay questions and refusals word for word.",
    input: { type: "object", properties: {
      action: { type: "string", enum: ["start", "next", "done", "answer", "status", "why"] },
      request: { type: "string" }, run: { type: "string" }, step: { type: "string" }, question: { type: "string" }, text: { type: "string" },
    }, required: ["action"], additionalProperties: false },
    execute: async ({ action, ...args }, context) => {
      if (action === "start" && requests.has(context.sessionID)) args.request = requests.get(context.sessionID);
      if (action === "done") { const key = scope(context), until = Date.now() + 120000;
        try { await new Promise(resolve => setTimeout(resolve, 0)); for (;;) {
            prune(); if (![...calls.values()].some(c => c.key === key) || Date.now() >= until) break;
            if (context.signal.aborted) throw new Error("The call was cancelled. Call next to resume.");
            await new Promise(resolve => setTimeout(resolve, 10));
          }
        } finally { for (const [id, c] of calls) if (c.key === key) calls.delete(id); }
      } if (["start", "next"].includes(action)) {
        const session = await ctx.session.get({ sessionID: context.sessionID });
        args.harness = { modelProvider: session.model?.providerID ?? ctx.options?.modelProvider,
          modelNaming: "provider-prefix", agents: ["general"], defaultAgent: "general" };
      }
      const r = await ask(context.sessionID, action, { ...args, ...(action === "start" ? { capabilities } : {}) });
      if (action === "start" && (r.ok === true || r.refusal?.code === "run-open")) requests.delete(context.sessionID);
      return { content: JSON.stringify(r) };
    } }));
  for (const [name, description] of [["adlc-next", "Start or resume a change."], ["adlc-next-settings", "Change personal settings."]])
    await ctx.command.transform(editor => editor.add({ name, description,
    execute: async ({ sessionID, prompt, delivery }) => {
      const r = await ask(sessionID, "command", { arguments: name === "adlc-next-settings" ? "settings" : prompt.text });
      if (r.request != null) requests.set(sessionID, r.request); else requests.delete(sessionID);
      if (!r.ok) throw new Error(`${r.refusal.message} ${r.refusal.next}`);
      await ctx.session.prompt({ ...prompt, sessionID, text: r.text, delivery });
    },
  }));
  const wake = async (sessionID, scheduled = false) => {
      try { clearTimeout(wakes.get(sessionID)); wakes.delete(sessionID);
        const r = await ask(sessionID, "turn-ended", { wake: scheduled }), ms = r.wakeAfterMs;
        if (Number.isFinite(ms) && ms >= 0) wakes.set(sessionID, setTimeout(() => void wake(sessionID, true), ms)); if (r.nudge) {
          try { await ctx.session.synthetic({ sessionID, text: r.nudge, resume: true }); }
          catch { await ctx.session.prompt({ sessionID, text: r.nudge, delivery: "queue" }); }
        }
      } catch { /* The next write reports how to recover the core. */ }
  };
  void (async () => { for await (const e of ctx.event.subscribe({ types: ["session.execution.succeeded"], signal: abort.signal })) await wake(e.data.sessionID);
  })().catch(() => {}); return () => { abort.abort(); failed(); lines.close(); child.kill(); };
} };
