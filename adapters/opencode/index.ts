import { spawn } from "node:child_process";
import { createInterface } from "node:readline";

export default { id: "adlc-next", async setup(ctx) {
  const install = "adlc-next is unavailable. To repair it, install adlc-next, put it on PATH, then run adlc-next doctor.";
  const child = spawn(process.env.ADLC_NEXT_BIN || "adlc-next", ["serve"], { cwd: ctx.location.directory, stdio: ["pipe", "pipe", "ignore"] });
  const pending = new Map(), calls = new Map(), parents = new Map();
  const isRead = tool => ["read", "glob", "grep", "list"].includes(tool);
  const scope = e => JSON.stringify([e.sessionID, e.messageID]);
  const callID = e => JSON.stringify([e.sessionID, e.messageID, e.id, e.tool]);
  const tracked = e => !["adlc_next", "execute"].includes(e.tool);
  const prune = () => { for (const [id, c] of calls) if (Date.now() - c.at >= 10000) calls.delete(id); };
  const finish = e => { if (!tracked(e)) return; const id = callID(e), c = calls.get(id); if (c && --c.count === 0) calls.delete(id); };
  const abort = new AbortController();
  let missing = false, serial = 0;
  const failed = () => { if (missing) return; missing = true; for (const p of pending.values()) { clearTimeout(p.timer); p.reject(new Error(install)); } pending.clear(); child.kill(); };
  const ready = new Promise(resolve => { child.once("spawn", resolve); child.once("error", () => { failed(); resolve(); }); });
  child.on("exit", failed); child.stdin.on("error", failed);
  const lines = createInterface({ input: child.stdout });
  lines.on("close", failed);
  lines.on("line", line => {
    try { const r = JSON.parse(line), p = pending.get(r?.id); if (!p) return failed(); clearTimeout(p.timer); pending.delete(r.id); p.resolve(r); }
    catch { failed(); }
  });
  const ask = async (session, op, args = {}) => {
    await ready;
    if (missing) throw new Error(install);
    const id = ++serial;
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject, timer: setTimeout(failed, op === "done" ? 600000 : 10000) });
      child.stdin.write(JSON.stringify({ ...args, id, session, op }) + "\n");
    });
  };
  const parent = async sessionID => {
    if (!parents.has(sessionID)) parents.set(sessionID, (await ctx.session.get({ sessionID })).parentID ?? null);
    return parents.get(sessionID);
  };
  await ctx.tool.hook("execute.before", async e => {
    prune();
    if (tracked(e)) { const id = callID(e), c = calls.get(id); calls.set(id, { key: scope(e), at: Date.now(), count: (c?.count ?? 0) + 1 }); }
    try {
      await ready;
      if (missing) { if (!isRead(e.tool)) throw new Error(install); return; }
      const r = await ask(e.sessionID, "tool-before", { tool: e.tool, args: e.input, parentSession: await parent(e.sessionID) });
      if (r.ok !== true || r.decision !== "allow") throw new Error(`${r.reason ?? r.refusal?.message ?? "The core did not allow this call."} ${r.next ?? r.refusal?.next ?? "Call adlc_next with action next, then follow its packet."}`);
    } catch (error) { finish(e); if (missing && isRead(e.tool)) return; throw error; }
  });
  await ctx.tool.hook("execute.after", finish);
  const capabilities = { toolHook: true, subagents: true, modelPerDispatch: true, turnEnded: true, questions: true, notifications: false, commandExpansion: true };
  await ctx.tool.transform(editor => editor.add({
    name: "adlc_next", options: { codemode: false }, description: "Follow the core's step packet. Relay questions and refusals word for word.",
    input: { type: "object", properties: {
      action: { type: "string", enum: ["start", "next", "done", "answer", "status", "why"] },
      request: { type: "string" }, run: { type: "string" }, step: { type: "string" }, question: { type: "string" }, text: { type: "string" },
    }, required: ["action"], additionalProperties: false },
    execute: async ({ action, ...args }, context) => {
      if (action === "done") {
        const key = scope(context), until = Date.now() + 120000;
        try {
          await new Promise(resolve => setTimeout(resolve, 0));
          for (;;) {
            prune();
            if (![...calls.values()].some(c => c.key === key) || Date.now() >= until) break;
            if (context.signal.aborted) throw new Error("The call was cancelled. Call next to resume.");
            await new Promise(resolve => setTimeout(resolve, 10));
          }
        } finally { for (const [id, c] of calls) if (c.key === key) calls.delete(id); }
      }
      return { content: JSON.stringify(await ask(context.sessionID, action, { ...args, ...(action === "start" ? { capabilities } : {}) })) };
    },
  }));
  await ctx.command.transform(editor => editor.add({
    name: "adlc-next", description: "Start or resume a change.",
    execute: async ({ sessionID, prompt, delivery }) => {
      const r = await ask(sessionID, "command", { arguments: prompt.text });
      if (!r.ok) throw new Error(`${r.refusal.message} ${r.refusal.next}`);
      await ctx.session.prompt({ ...prompt, sessionID, text: r.text, delivery });
    },
  }));
  void (async () => {
    for await (const event of ctx.event.subscribe({ types: ["session.execution.succeeded"], signal: abort.signal })) {
      try {
        const sessionID = event.data.sessionID, r = await ask(sessionID, "turn-ended");
        if (r.nudge) {
          try { await ctx.session.synthetic({ sessionID, text: r.nudge, resume: true }); }
          catch { await ctx.session.prompt({ sessionID, text: r.nudge, delivery: "queue" }); }
        }
      } catch { /* A stopped core cannot supply a nudge. The next write reports how to install it. */ }
    }
  })().catch(() => {});
  return () => { abort.abort(); failed(); lines.close(); child.kill(); };
} };
