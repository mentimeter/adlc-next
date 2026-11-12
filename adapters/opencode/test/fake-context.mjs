// The Promise plugin API: hooks use input, events use data.sessionID.
export function fakeContext(directory) {
  const tools = new Map(), commands = new Map(), hooks = new Map(), prompts = [], parents = new Map();
  let wake, stopped = false;
  const events = [];
  const registration = { dispose: async () => {} };
  const ctx = {
    location: { directory },
    tool: {
      hook: async (name, callback) => { hooks.set(name, callback); return registration; },
      transform: async callback => { callback({ add: tool => tools.set(tool.name, tool) }); return registration; },
    },
    command: { transform: async callback => { callback({ add: command => commands.set(command.name, command) }); return registration; } },
    session: {
      get: async ({ sessionID }) => ({ id: sessionID, parentID: parents.get(sessionID) }),
      prompt: async input => { prompts.push({ kind: "prompt", ...input }); },
      synthetic: async input => { prompts.push({ kind: "synthetic", ...input }); },
    },
    event: { subscribe: ({ signal, types }) => {
      signal.addEventListener("abort", () => { stopped = true; wake?.(); });
      return { async *[Symbol.asyncIterator]() {
        while (!stopped) {
          if (!events.length) await new Promise(resolve => { wake = resolve; });
          while (events.length) { const event = events.shift(); if (types.includes(event.type)) yield event; }
        }
      } };
    } },
  };
  let serial = 0;
  async function call(action) {
    const sessionID = action.session ?? "s-1", tool = action.tool ?? "adlc_next";
    if (tool === "adlc_next" && !tools.has(tool)) throw new Error("adlc_next tool was not registered");
    if (action.parentSession) parents.set(sessionID, action.parentSession);
    const event = { tool, sessionID, agent: "build", messageID: action.messageID ?? "m-1", id: `call-${++serial}`, input: action.args ?? {} };
    await hooks.get("execute.before")?.(event);
    let result;
    try {
      if (action.delay) await new Promise(resolve => setTimeout(resolve, action.delay));
      if (action.write) {
        const { mkdir, writeFile } = await import("node:fs/promises");
        const { dirname } = await import("node:path");
        await mkdir(dirname(action.write), { recursive: true }); await writeFile(action.write, "done\n");
      }
      result = tools.has(tool) ? await tools.get(tool).execute(event.input, { ...event, signal: new AbortController().signal }) : { content: "read" };
      return { decision: "allow", result: typeof result?.content === "string" ? JSON.parse(tool === "adlc_next" ? result.content : "null") : result };
    } finally { await hooks.get("execute.after")?.({ ...event, status: "completed", result }); }
  }
  return { ctx, async drive(action) {
    if (action.kind === "registered") return { tools: [...tools.keys()], commands: [...commands.keys()] };
    if (action.kind === "parallel") return Promise.all(action.actions.map(a => call(a).catch(error => ({ decision: "deny", message: error.message }))));
    if (action.kind === "command") { await commands.get("adlc-next").execute({ sessionID: action.session ?? "s-1", prompt: { text: action.text ?? "" }, delivery: "queue" }); return prompts.splice(0); }
    if (action.kind === "turn") {
      events.push({ type: "session.execution.succeeded", data: { sessionID: action.session ?? "s-1" } }); wake?.();
      await new Promise(resolve => setTimeout(resolve, 100)); return prompts.splice(0);
    }
    if (action.kind === "pause") { await new Promise(resolve => setTimeout(resolve, 100)); return null; }
    return call(action);
  } };
}
