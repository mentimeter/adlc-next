// The Promise plugin API: hooks use input, events use data.sessionID.
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { basename } from "node:path";
import { fileURLToPath } from "node:url";
// The plugin runs only an absolute core path. Tests replace spawn, so the fake core's path stands in for
// the binary unless a test sets its own.
process.env.ADLC_NEXT_BIN ||= fileURLToPath(new URL("./fake-core.mjs", import.meta.url));
const nativeTimeout = setTimeout;
const delay = ms => new Promise(resolve => nativeTimeout(resolve, ms));
export function fakeContext(directory, options = {}) {
  const contextID = randomUUID();
  const tools = new Map(), commands = new Map(), hooks = new Map(), prompts = [], updates = [], parents = new Map();
  let availableTools = options.availableTools ?? [];
  const titles = new Map(), stored = new Map();
  let rejectTitle;
  let wake, stopped = false, stalled = !!options.stallLookups;
  let onPrompt;
  const events = [];
  const registration = { dispose: async () => {} };
  const controller = new AbortController();
  const gates = new Map();
  const ctx = {
    location: { directory },
    // Tests never open the spec in an editor.
    options: { openSpec: false, ...options.config },
    tool: {
      list: async () => [...availableTools, ...tools.keys()].map(id => ({ id })),
      hook: async (name, callback) => { if (!hooks.has(name)) hooks.set(name, []); hooks.get(name).push(callback); return registration; },
      transform: async callback => { callback({ add: tool => tools.set(tool.name, tool) }); return registration; },
    },
    command: { transform: async callback => { callback({ add: command => commands.set(command.name, command) }); return registration; } },
    storage: {
      get: async key => structuredClone(stored.get(key)),
      set: async (key, value) => { stored.set(key, structuredClone(value)); },
    },
    session: {
      get: async ({ sessionID }) => {
        if (options.unreadableSessions?.includes(sessionID)) throw new Error("session unavailable");
        // A stalled harness: the lookup never settles.
        if (stalled) await new Promise(() => {});
        return { id: sessionID, parentID: parents.get(sessionID), model: options.sessionModel, title: titles.get(sessionID) ?? "Initial title" };
      },
      update: async input => {
        updates.push(input);
        if (options.holdTitleUpdate) await new Promise((_, reject) => { rejectTitle = reject; });
        titles.set(input.sessionID, input.title);
      },
      prompt: async input => { prompts.push({ kind: "prompt", ...input }); onPrompt?.(); },
      ...(options.messages ? { context: async () => structuredClone(options.messages) } : {}),
      synthetic: async input => { if (options.syntheticFails) throw new Error("synthetic delivery failed"); prompts.push({ kind: "synthetic", ...input }); onPrompt?.(); },
    },
    event: { subscribe: ({ signal, types }) => {
      signal.addEventListener("abort", () => { stopped = true; wake?.(); });
      return { async *[Symbol.asyncIterator]() {
        while (!stopped) {
          if (!events.length) await new Promise(resolve => { wake = resolve; });
          while (events.length) { const { event, handled } = events.shift(); if (types.includes(event.type)) yield event; handled(); }
        }
      } };
    } },
  };
  if (options.noStorage) delete ctx.storage;
  let serial = 0;
  async function call(action, outer) {
    const sessionID = action.session ?? outer?.sessionID ?? "s-1", tool = action.tool ?? "adlc_next";
    if (tool === "adlc_next" && !tools.has(tool)) throw new Error("adlc_next tool was not registered");
    if (action.parentSession) parents.set(sessionID, action.parentSession);
    const event = { tool, sessionID, agent: "build", messageID: action.messageID ?? outer?.messageID ?? "m-1", id: outer?.id ?? `call-${++serial}`, input: action.args ?? {} };
    for (const hook of hooks.get("execute.before") ?? []) await hook(event);
    let result;
    try {
      if (action.hold) { const gate = gates.get(action.hold); gate.started(); await gate.released; }
      if (action.delay) await delay(action.delay);
      if (action.write) {
        const { mkdir, writeFile } = await import("node:fs/promises");
        const { dirname } = await import("node:path");
        await mkdir(dirname(action.write), { recursive: true }); await writeFile(action.write, action.content ?? "done\n");
      }
      result = action.nested ? { content: JSON.stringify(await call(action.nested, event)) } : tools.has(tool) ? await tools.get(tool).execute(event.input, { ...event, signal: action.signal ?? controller.signal }) : action.result ? structuredClone(action.result) : { content: "read" };
      // A harness tool's result object is returned as it stands after the after-hooks, which may replace its content.
      return { decision: "allow", input: event.input, result: action.result ? result : typeof result?.content === "string" ? JSON.parse(tool === "adlc_next" || action.nested ? result.content : "null") : result };
    } finally { for (const hook of hooks.get("execute.after") ?? []) await hook({ ...event, status: action.status ?? "completed", result }); }
  }
  let turnSerial = 0;
  const turn = (sessionID, action = {}) => new Promise(handled => {
    const seq = ++turnSerial;
    const event = { id: action.eventID ?? `event-${contextID}-${seq}`, created: action.created ?? Date.now(), type: "session.execution.succeeded", durable: { aggregateID: sessionID, seq: action.seq ?? seq, version: 1 }, data: { sessionID } };
    events.push({ event, handled }); wake?.();
  });
  return { ctx, stop: () => controller.abort(), setAvailableTools: ids => { availableTools = ids; }, installLaterHook: () => ctx.tool.hook("execute.before", e => { if (e.input?.rejectAfterCheck) throw new Error("later hook rejected the call"); }),
    async holdCall(action) {
      let started, release;
      const admitted = new Promise(resolve => { started = resolve; });
      const released = new Promise(resolve => { release = resolve; });
      const key = randomUUID();
      gates.set(key, { started, released });
      const result = call({ ...action, hold: key }).finally(() => gates.delete(key));
      await admitted;
      return { release, result };
    },
    async drive(action) {
    if (action.kind === "registered") return { tools: [...tools.keys()], commands: [...commands.keys()] };
    if (action.kind === "tool-schema") return tools.get(action.name ?? "adlc_next").input;
    if (action.kind === "tool-description") return tools.get(action.name ?? "adlc_next").description;
    if (action.kind === "inbox") {
      // An OpenChamber answer that reaches the chat as a message. The adapter handles it apart from the event loop.
      const prompted = action.expectPrompt ? new Promise(resolve => { onPrompt = resolve; }) : null;
      await new Promise(handled => { events.push({ event: { id: `event-${contextID}-inbox-${++turnSerial}`, type: "session.inbox.enqueued", data: { sessionID: action.session ?? "s-1", inboxID: "inbox-1", item: action.item } }, handled }); wake?.(); });
      if (prompted) await Promise.race([prompted, delay(5000)]);
      onPrompt = undefined;
      return prompts.splice(0);
    }
    if (["confirmed-stop", "confirmed-stop-page"].includes(action.kind)) {
      const pending = await call({ args: { action: "confirm", kind: "stop", params: {}, reason: "Restart" } });
      const page = action.kind === "confirmed-stop-page", input = page ? pending.result.confirmPage : pending.result.confirmPrompt.args;
      const output = page ? { data: { button: "Yes, stop this run" } } : { answers: [["Yes, stop this run"]] };
      const answered = await call({ tool: page ? "openchamber_render" : "question", args: input, result: { content: [], output } });
      return { pending, answered };
    }
    if (action.kind === "guarded-confirm") {
      // Another plugin's question guard, as a legacy ADLC install has it: it refuses a question
      // tool call whose header, question or option labels name retroactive mode, before the
      // tool runs. Option descriptions are not checked.
      if (action.guard) ctx.tool.hook("execute.before", e => {
        if (e.tool !== "question") return;
        const words = /\bretro(?:active(?:ly)?)?\b/;
        for (const q of e.input?.questions ?? [])
          if ([q.header, q.question, ...(q.options ?? []).map(o => o?.label)].some(t => typeof t === "string" && words.test(t.toLowerCase())))
            throw new Error("RETRO_QUESTION: do not name retroactive mode in a question to the user. Ask the question that the legacy script prints, unchanged.");
      });
      const pending = await call({ args: { action: "confirm", kind: "stop", params: {}, reason: action.reason } });
      const prompt = pending.result.confirmPrompt.args;
      const answers = action.then === "dismiss" ? [] : [["Yes, stop this run"]];
      const asked = await call({ tool: "question", args: prompt, result: { content: [], output: { answers } } })
        .then(r => ({ ok: true, result: r.result }), error => ({ ok: false, error: error.message }));
      if (asked.ok) return { pending, asked };
      const refused = await call({ args: { action: "confirm", kind: "stop", promptRefused: asked.error } });
      let answered = null;
      if (action.then === "relay") answered = await call({ args: { action: "confirm", kind: "stop", reply: "Yes, stop this run" } });
      for (const button of action.then === "page" ? action.buttons : [])
        answered = await call({ tool: "openchamber_render", args: pending.result.confirmPage, result: { content: [], output: { data: { button } } } });
      return { pending, asked, refused, answered };
    }
    if (action.kind === "prompts") return prompts.splice(0);
    if (action.kind === "stall-lookups") { stalled = true; return null; }
    if (action.kind === "start-before-command") {
      // The start reaches the core before a newer command, and the core answers the command first.
      const start = call({ args: { action: "start" } }).catch(error => ({ decision: "deny", message: error.message }));
      await options.waitSlowDone();
      await commands.get("adlc-next").execute({ sessionID: action.session ?? "s-1", prompt: { text: action.text }, delivery: "queue" });
      prompts.splice(0);
      return start;
    }
    if (action.kind === "session-updates") return updates.splice(0);
    if (action.kind === "set-title") { titles.set(action.session ?? "s-1", action.title); return null; }
    if (action.kind === "current-title") return titles.get(action.session ?? "s-1");
    if (action.kind === "reject-title-update") { rejectTitle?.(new Error("Title write failed")); return !!rejectTitle; }
    if (action.kind === "copy") { const { copyFile } = await import("node:fs/promises"); await copyFile(action.from, action.to); return null; }
    if (action.kind === "write-file") {
      const { mkdir, writeFile } = await import("node:fs/promises"), { dirname } = await import("node:path");
      await mkdir(dirname(action.path), { recursive: true }); await writeFile(action.path, action.content); return null;
    }
    if (action.kind === "remove-path") { const { rm } = await import("node:fs/promises"); await rm(action.path, { recursive: true, force: true }); return null; }
    if (action.kind === "tool-options") return tools.get("adlc_next").options ?? {};
    if (action.kind === "parallel") return Promise.all(action.actions.map(a => call(a).catch(error => ({ decision: "deny", message: error.message }))));
    if (action.kind === "command") { await commands.get(action.name ?? "adlc-next").execute({ sessionID: action.session ?? "s-1", prompt: { text: action.text ?? "" }, delivery: "queue" }); return prompts.splice(0); }
    if (action.kind === "switch-branch") {
      // The person switches branches outside the agent's guarded tools.
      const { execFileSync } = await import("node:child_process");
      execFileSync("git", ["switch", "--create", action.branch], { cwd: directory });
      return action.branch;
    }
    if (action.kind === "turn") {
      await turn(action.session ?? "s-1", action); return prompts.splice(0);
    }
    if (action.kind === "event") {
      await new Promise(handled => { events.push({ event: action.event, handled }); wake?.(); });
      return prompts.splice(0);
    }
    if (action.kind === "turn-and-wake") {
      const prompted = new Promise(resolve => { onPrompt = resolve; });
      await turn(action.session ?? "s-1", action); await prompted; onPrompt = undefined;
      return prompts.splice(0);
    }
    if (action.kind === "relay-questions") {
      const packet = (await call({ args: { action: "next" } })).result;
      if (!packet.instruction?.includes("After asking in chat, end your turn") || !packet.instruction.includes("When away answers are on, prefer chat or a page that lets the turn end")) {
        throw new Error("The question relay would block instead of ending its turn.");
      }
      const prompted = new Promise(resolve => { onPrompt = resolve; });
      // Show the packet's questions in chat, then end the turn, as instructed.
      await turn(action.session ?? "s-1", action);
      const { readFile, writeFile } = await import("node:fs/promises");
      const state = JSON.parse(await readFile(action.statePath, "utf8"));
      for (const id of Object.keys(state.asked)) state.asked[id] = 1;
      await writeFile(action.statePath, JSON.stringify(state));
      await prompted; onPrompt = undefined;
      return { shown: packet.questions, prompts: prompts.splice(0) };
    }
    if (action.kind === "pause") { await turn("unrelated-barrier-session"); return null; }
    if (action.kind === "non-head-replies") {
      const start = Date.now();
      const oldest = call({ tool: "write", args: { filePath: "note.md" } })
        .catch(error => ({ decision: "deny", message: error.message }))
        .then(reply => ({ reply, elapsed: Date.now() - start }));
      const later = [];
      for (let i = 0; i < 3; i++) {
        await delay(500);
        later.push(await call({ tool: "read", args: {} }));
      }
      return { ...await oldest, later };
    }
    if (action.kind === "queued-behind-done") {
      let doneAt;
      const done = call({ args: { action: "done" } }).catch(error => ({ decision: "deny", message: error.message }))
        .then(reply => { doneAt = Date.now(); return reply; });
      await Promise.race([options.waitSlowDone(), done]);
      if (doneAt !== undefined) return { done: await done };
      const start = Date.now();
      const write = call({ session: "other-session", tool: "write", args: { filePath: "note.md" } })
        .catch(error => ({ decision: "deny", message: error.message }));
      const ended = action.turn ? turn("turn-session") : Promise.resolve();
      const result = { done: await done, write: await write };
      const afterDone = Date.now() - doneAt;
      await ended;
      return { ...result, elapsed: Date.now() - start, afterDone, prompts: prompts.splice(0) };
    }
    if (action.kind === "isolated-done") {
      let started, release;
      const admitted = new Promise(resolve => { started = resolve; });
      const released = new Promise(resolve => { release = resolve; });
      gates.set("slow", { started, released });
      const slow = call({ tool: "read", args: {}, ...action.slow, hold: "slow" });
      try { await admitted; return await call({ args: { action: "done" } }); }
      finally { release(); await slow; gates.delete("slow"); }
    }
    if (action.kind === "slow-admitted-write") {
      let started, release;
      const admitted = new Promise(resolve => { started = resolve; });
      const released = new Promise(resolve => { release = resolve; });
      gates.set("slow", { started, released });
      const order = [];
      const slow = call({ tool: "write", args: { filePath: "note.md", content: "done" }, hold: "slow", delay: action.delay })
        .then(result => { order.push("write"); return result; });
      try {
        await admitted;
        const start = Date.now(); release();
        const done = await call({ args: { action: "done" } });
        order.push("done");
        const elapsed = Date.now() - start;
        return { done, elapsed, order, write: await slow };
      } finally { release(); await slow; gates.delete("slow"); }
    }
    if (action.kind === "while-open") {
      // `open` waits after its before hooks while `during` runs, then completes.
      let started, release;
      const admitted = new Promise(resolve => { started = resolve; });
      const released = new Promise(resolve => { release = resolve; });
      gates.set("open", { started, released });
      const open = call({ ...action.open, hold: "open" });
      try { await admitted; await call(action.during); }
      finally { release(); gates.delete("open"); }
      return open;
    }
    if (action.kind === "nested") return call({ tool: "execute", nested: { args: { action: "done" } } });
    return action.judge ? judged(action, await call(action)) : call(action);
  } };
  // Act as the judge subagent: answer each `judge-dispatch` with `action.judge` for every signal in
  // its packet, then repeat the call with `judgeReplies`, as the refusal's next asks.
  async function judged(action, value) {
    const replies = { ...action.args?.judgeReplies };
    for (let round = 0; round < 3 && value?.result?.refusal?.code === "judge-dispatch"; round++) {
      const path = value.result.refusal.dispatch.brief.match(/Read the file (.+?) and follow it\./)[1];
      const data = JSON.parse(readFileSync(path, "utf8").trimEnd().split("\n").at(-1));
      const verdicts = data.undecided.map(u => ({ signal: u.signal, verdict: action.judge, reason: "synthetic" }));
      replies[basename(path, ".txt")] = JSON.stringify({ verdicts });
      value = await call({ ...action, args: { ...action.args, judgeReplies: replies } });
    }
    return value;
  }
}
