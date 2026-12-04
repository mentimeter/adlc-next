import { lstatSync, readFileSync, readdirSync, realpathSync, statSync } from "node:fs";
import { dirname, isAbsolute, join, resolve } from "node:path";
// Forward OpenCode's revert evidence. The core decides whether it proves an undo.
// Also forward OpenChamber answers that arrive as messages; the core decides whether one answers its form.
export function observe(ctx, signal, wake, reportTurn, undo, chat, nonces) {
  void (async () => {
    for await (const event of ctx.event.subscribe({
      types: ["session.execution.succeeded", "session.revert.staged", "session.revert.committed", "session.inbox.enqueued"], signal,
    })) {
      if (event.type === "session.execution.succeeded") {
        await wake(event.data.sessionID, false, event.id);
        reportTurn(event.data.sessionID);
      } else if (event.type === "session.inbox.enqueued") void answer(ctx, chat, nonces, event.data).catch(() => {});
      else void undo.event(event).catch(() => {});
    }
  })().catch(() => {});
}

// A synthetic message with metadata may be an inline or later form answer. An inline
// answer names the assistant message that holds the form, so send that message too.
async function answer(ctx, chat, nonces, { sessionID, item }) {
  const metadata = item?.payload?.metadata;
  if (item?.type !== "synthetic" || !metadata) return;
  const id = metadata.openchamberUiBlockAnswer?.messageId;
  const message = id ? (await ctx.session.context({ sessionID })).find(entry => entry.id === id) : undefined;
  const reply = await chat({ session: sessionID, inbox: item, message, nonces: [...nonces] });
  if (reply?.text) await ctx.session.synthetic({ sessionID, text: reply.text, resume: false });
}

export function sessionTitles(ctx, signal) {
  const titles = new Map(), writes = new Map(), active = new Map();
  const apply = (sessionID, title, run, check = false) => {
    if (signal.aborted || (!check && typeof title !== "string")) return;
    const key = `session-title:${sessionID}`;
    writes.set(sessionID, (writes.get(sessionID) ?? Promise.resolve()).then(async () => {
      const stored = run ? await ctx.storage?.get(key) : undefined;
      const last = stored?.released ? stored : titles.get(sessionID) ?? stored ?? await ctx.storage?.get(key);
      const owner = run ?? last?.run;
      if (owner && active.has(sessionID) && active.get(sessionID) !== owner) return;
      if (owner && stored?.run && stored.run !== owner && active.get(sessionID) !== owner) return;
      if ((last?.released && (!owner || last.run === owner)) || last?.locked ||
          (check ? !last?.grace || last.run !== owner : last?.title === title && last.run === owner)) return;
      if (check) title = last.title;
      const { title: current } = await ctx.session.get({ sessionID });
      const changed = last && current !== last.title;
      const locked = !check && changed && Date.now() >= last.grace;
      if (!locked && (!check || changed)) await ctx.session.update({ sessionID, title });
      const saved = locked ? { ...last, locked } : {
        title, run: owner, previous: last ? last.previous ?? "New session" : current,
        grace: check || changed ? 0 : last?.grace ?? Date.now() + 30000,
      };
      titles.set(sessionID, saved);
      if (!last) setTimeout(() => apply(sessionID, null, owner, true), 30000).unref();
      await ctx.storage?.set(key, saved);
    }).catch(() => {}));
  };
  const release = (sessionID, run) => {
    const key = `session-title:${sessionID}`;
    const job = (writes.get(sessionID) ?? Promise.resolve()).then(async () => {
      if (!run || (active.has(sessionID) && active.get(sessionID) !== run)) return true;
      const last = await ctx.storage?.get(key) ?? titles.get(sessionID);
      if (last?.run && last.run !== run) return true;
      if (last?.released) return true;
      if (last) {
        const { title: current } = await ctx.session.get({ sessionID });
        if (active.has(sessionID) && active.get(sessionID) !== run) return true;
        if (!last.locked && current === last.title) {
          await ctx.session.update({ sessionID, title: last.previous ?? "New session" });
        }
      }
      const saved = { released: true, run };
      titles.set(sessionID, saved);
      await ctx.storage?.set(key, saved);
      return true;
    }).catch(() => false);
    writes.set(sessionID, job);
    return job;
  };
  const begin = (sessionID, run) => {
    if (run) active.set(sessionID, run);
    const key = `session-title:${sessionID}`;
    const job = (writes.get(sessionID) ?? Promise.resolve()).then(async () => {
      const last = await ctx.storage?.get(key) ?? titles.get(sessionID);
      if (last?.released && last.run !== run) {
        titles.delete(sessionID);
        await ctx.storage?.set(key, null);
      }
    });
    writes.set(sessionID, job.catch(() => {}));
    return job;
  };
  return { apply, release, begin };
}

function snapshot(messages) {
  const compaction = messages.findLast(message => message.type === "compaction" && message.status === "completed");
  const ids = messages.map(message => message.id);
  const valid = ids.length <= 512 && ids.every(id => typeof id === "string" && id.trim() && Buffer.byteLength(id) <= 512)
    && new Set(ids).size === ids.length;
  return { ...(valid ? { messages: ids } : {}), compaction: compaction?.id ?? null };
}

export function undoReports(ctx, ask, titles) {
  const known = new Map(), notified = new Set(), notifying = new Set(), gates = new Map(), events = new Map();
  const pending = new Map(), retrying = new Set(), storageJobs = new Map();
  // A start refused with judge-dispatch is repeated with the judge's reply. It keeps its start identity, and an
  // undo seen before the repeat applies to the run that the repeat opens.
  const judged = new Map();
  const key = sessionID => `session-undo:${sessionID}`;
  const releaseKey = sessionID => `session-undo-release:${sessionID}`;
  const store = (sessionID, job) => {
    const next = (storageJobs.get(sessionID) ?? Promise.resolve()).then(job).catch(() => {});
    storageJobs.set(sessionID, next);
  };
  const clearTracking = (sessionID, run) => {
    if (!run || known.get(sessionID) !== run) return;
    known.delete(sessionID);
    store(sessionID, async () => {
      if (!known.has(sessionID) && await ctx.storage?.get(key(sessionID)) === run) await ctx.storage?.set(key(sessionID), false);
    });
  };
  const retryRelease = (sessionID, run) => {
    if (!run || retrying.has(sessionID)) return;
    retrying.add(sessionID);
    void titles.release(sessionID, run).then(done => {
      if (!done || pending.get(sessionID) !== run) return;
      pending.delete(sessionID);
      store(sessionID, async () => {
        if (await ctx.storage?.get(releaseKey(sessionID)) === run) await ctx.storage?.set(releaseKey(sessionID), null);
      });
    }).finally(() => retrying.delete(sessionID));
  };
  const capture = async context => {
    const startedAt = Date.now();
    try {
      const messages = await ctx.session.context({ sessionID: context.sessionID });
      const assistant = messages.findIndex(message => message.id === context.messageID && message.type === "assistant");
      if (assistant < 0) return {};
      const before = messages.slice(0, assistant), start = before.findLastIndex(message => message.type === "user");
      if (start < 0) return {};
      const startMessage = before[start].id;
      if (typeof startMessage !== "string" || !startMessage.trim() || Buffer.byteLength(startMessage) > 512) return {};
      const initial = snapshot(before.slice(Math.max(0, start - 511), start + 1));
      const full = snapshot(before.slice(0, start + 1));
      const held = judged.get(context.sessionID);
      return { startMessage, startedAt: held && held.startMessage === startMessage ? held.startedAt : startedAt,
        ...(initial.messages ? { startContext: initial.messages, startCompaction: full.compaction } : {}) };
    } catch { return {}; }
  };
  const starting = sessionID => {
    let finish;
    const gate = new Promise(resolve => { finish = resolve; });
    const group = gates.get(sessionID) ?? new Set();
    group.add(gate); gates.set(sessionID, group);
    return run => { group.delete(gate); if (!group.size) gates.delete(sessionID); finish(run); };
  };
  const judging = (sessionID, captured) => {
    if (!captured.startMessage) return;
    const held = judged.get(sessionID);
    judged.set(sessionID, held && held.startMessage === captured.startMessage ? held
      : { startMessage: captured.startMessage, startedAt: captured.startedAt, reverts: [] });
  };
  const started = (sessionID, captured, run) => {
    const held = judged.get(sessionID);
    judged.delete(sessionID);
    if (typeof run !== "string") return;
    if (held && held.startMessage === captured.startMessage)
      for (const { boundary, at } of held.reverts) track(sessionID, report(sessionID, boundary, at, true, run));
    void titles.begin(sessionID, run).catch(() => {});
    notified.delete(sessionID);
    if (!captured.startMessage) return;
    known.set(sessionID, run);
    store(sessionID, () => ctx.storage?.set(key(sessionID), run));
  };
  const report = async (sessionID, boundary, eventAt, event = false, run) => {
    try {
      const generation = known.get(sessionID);
      let facts;
      try { facts = snapshot(await ctx.session.context({ sessionID })); }
      catch { if (boundary == null) return; }
      const reply = await ask(sessionID, "session-reverted", {
        message: boundary ?? null, ...facts, ...(eventAt == null ? {} : { eventAt }), event, ...(run ? { run } : {}),
      });
      if (reply.releaseTitle && typeof reply.run === "string") {
        const released = reply.run;
        pending.set(sessionID, released);
        store(sessionID, () => ctx.storage?.set(releaseKey(sessionID), released));
        retryRelease(sessionID, released);
        clearTracking(sessionID, released);
      } else if (reply.tracking === false) clearTracking(sessionID, generation);
      if (typeof reply.manualStop === "string" && !notified.has(sessionID) && !notifying.has(sessionID)) {
        notifying.add(sessionID);
        void Promise.resolve().then(() => ctx.session.synthetic({ sessionID, text: reply.manualStop, resume: false }))
          .then(() => notified.add(sessionID)).catch(() => {}).finally(() => notifying.delete(sessionID));
      }
    } catch { /* An unavailable context or core is not proof of undo. */ }
  };
  const before = async sessionID => {
    try {
      await Promise.allSettled([...(events.get(sessionID) ?? [])]);
      const saved = pending.get(sessionID) ?? await ctx.storage?.get(releaseKey(sessionID));
      if (typeof saved === "string") { pending.set(sessionID, saved); retryRelease(sessionID, saved); }
      let run = known.get(sessionID);
      if (!run) {
        run = await ctx.storage?.get(key(sessionID));
        if (typeof run !== "string") return;
        known.set(sessionID, run);
      }
      // A stalled lookup must not hold the tool call; it keeps the normal guard instead.
      const session = await new Promise((ok, no) => {
        AbortSignal.timeout(5000).onabort = () => no(new Error("The session lookup timed out."));
        ctx.session.get({ sessionID }).then(ok, no);
      });
      await report(sessionID, session.revert?.messageID);
    } catch { /* Keep the normal guard when reconciliation is unavailable. */ }
  };
  const event = e => {
    const sessionID = e.data.sessionID;
    const job = (async () => {
      const boundary = e.type === "session.revert.staged" ? e.data.revert?.messageID : e.data.to;
      if (typeof boundary !== "string") return;
      const runs = (await Promise.all([...(gates.get(sessionID) ?? [])])).filter(run => typeof run === "string");
      if (!runs.length) judged.get(sessionID)?.reverts.push({ boundary, at: e.created });
      await report(sessionID, boundary, e.created, true, runs.length === 1 ? runs[0] : undefined);
    })();
    return track(sessionID, job);
  };
  const track = (sessionID, job) => {
    const group = events.get(sessionID) ?? new Set();
    group.add(job); events.set(sessionID, group);
    void job.finally(() => { group.delete(job); if (!group.size) events.delete(sessionID); }).catch(() => {});
    return job;
  };
  const resumes = (action, args) => action === "answer" && typeof args.question === "string" &&
    args.question.startsWith("existing-work-choice-");
  return { capture, starting, judging, started, before, event, resumes, current: sessionID => known.get(sessionID) };
}

// The facts that the outage rule of contract section 8 reads while the core is down or late.

// The core binary: ADLC_NEXT_BIN, else the absolute path in `binary.json` beside the plugin at
// `plugin` (its module URL), else adlc-next in the first absolute PATH folder that holds it. A bare name
// is never run: Windows looks for one in the working folder first. Throws when no core is found.
export function coreBinary(plugin) {
  try {
    const path = process.env.ADLC_NEXT_BIN || pinned(new URL("./binary.json", plugin));
    if (path) return path;
  } catch {
    // A missing or unreadable pin falls back to PATH.
  }
  const windows = process.platform === "win32";
  for (const folder of (process.env.PATH || "").split(windows ? ";" : ":")) {
    if (!isAbsolute(folder)) continue;
    const file = join(folder, windows ? "adlc-next.exe" : "adlc-next");
    if (statSync(file, { throwIfNoEntry: false })?.isFile()) return file;
  }
  throw new Error("adlc-next is not on PATH");
}

function pinned(pin) {
  const path = JSON.parse(text(pin));
  return typeof path === "string" && isAbsolute(path) && statSync(path, { throwIfNoEntry: false })?.isFile() && path;
}

function text(path) {
  if (!statSync(path).isFile()) throw new Error("Not a file");
  return readFileSync(path, "utf8").trim();
}

// True when a run entry exists in the repository that holds `start`, or when the check cannot prove
// that none does. The first `.git` entry above `start` must lead to a real Git folder, one with a
// HEAD file; an empty folder or a `.git` file that names no Git folder fails closed.
export function runEntry(start) {
  const present = path => !!lstatSync(path, { throwIfNoEntry: false });
  const directory = (base, path) => {
    if (!path) throw new Error("Missing Git directory");
    const dir = realpathSync(resolve(base, path));
    if (!statSync(dir).isDirectory()) throw new Error("Not a Git directory");
    return dir;
  };
  try {
    if (process.env.GIT_DIR !== undefined || process.env.GIT_COMMON_DIR !== undefined) return true;
    let dir = realpathSync(start), dot = join(dir, ".git");
    while (!present(dot)) {
      const up = dirname(dir);
      if (up === dir) return false;
      dir = up;
      dot = join(dir, ".git");
    }
    const git = directory(dir, statSync(dot).isDirectory() ? dot : /^gitdir: (.+)$/.exec(text(dot))?.[1]);
    if (!statSync(join(git, "HEAD")).isFile()) return true;
    const common = join(git, "commondir"), runs = join(present(common) ? directory(git, text(common)) : git, "adlc-next", "runs");
    return present(runs) && readdirSync(runs).some(name => /^T-[0-7][0-9A-HJKMNP-TV-Z]{25}$/.test(name));
  } catch {
    return true;
  }
}
