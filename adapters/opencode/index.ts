import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// The OpenCode plugin of adlc-next: a small loader. It registers the hooks once; undo.mjs beside it holds what each one
// does. When an install changes undo.mjs, the next hook call loads the new code, without an OpenCode restart.
const source = fileURLToPath(new URL("./undo.mjs", import.meta.url));
// How often a hook call may look at undo.mjs, and how long an old copy may finish the calls that it started.
const CHECK = 1000, RETIRE = 600000;

export default {
  id: "adlc-next",
  async setup(ctx) {
    const old = new Set(), owners = new Map(), shared = { calls: new Map() };
    let folder, current, stamp, checked = Date.now(), failed;
    const look = (seen = statSync(source, { throwIfNoEntry: false })) => `${seen?.size}:${seen?.mtimeMs}`;
    const read = (text = readFileSync(source)) => ({ text, hash: createHash("sha256").update(text).digest("hex") });
    // Each load imports a private copy with a new name, so the runtime never returns a cached module.
    const load = async ({ text, hash }) => {
      let file;
      try {
        folder ??= mkdtempSync(join(tmpdir(), "adlc-next-plugin-"));
        file = join(folder, `undo.${hash.slice(0, 32)}.mjs`);
        writeFileSync(file, text, { mode: 0o600 });
      } catch (error) {
        // Without a private copy, only the first load can import undo.mjs itself.
        if (current) throw error;
        file = null;
      }
      const { plugin } = await import(pathToFileURL(file ?? source).href);
      return { hash, file, adlc: plugin(ctx, import.meta.url, shared), busy: 0 };
    };
    const close = copy => {
      if (copy.closed) return;
      copy.closed = true;
      old.delete(copy), clearTimeout(copy.timer);
      for (const [key, owner] of owners) if (owner === copy) owners.delete(key);
      copy.adlc.close();
      if (copy.file) rmSync(copy.file, { force: true });
    };
    // An old copy finishes the calls that it started, then closes; after RETIRE at the latest.
    const release = copy => !--copy.busy && old.has(copy) && close(copy);
    const retire = copy => {
      old.add(copy);
      (copy.timer = setTimeout(close, RETIRE, copy)).unref?.();
      if (!copy.busy) close(copy);
    };
    // The copy for a new call. It looks at undo.mjs at most once a second, and loads it again when its content changed.
    const fresh = async sessionID => {
      if (Date.now() - checked < CHECK) return current;
      checked = Date.now();
      // The size and the modification time decide whether to read the file at all.
      if (stamp === (stamp = look())) return current;
      let next;
      try {
        next = read();
        if (next.hash === current.hash || next.hash === failed) return current;
        const loaded = await load(next);
        retire(current);
        current = loaded;
        loaded.adlc.observe();
      } catch (error) {
        failed = next?.hash;
        const text = `adlc-next could not load its new plugin code (${error?.message ?? error}), so it keeps the code that it loaded `
          + "before. Run adlc-next doctor, and restart OpenCode if this repeats.";
        if (sessionID) void Promise.resolve().then(() => ctx.session.synthetic({ sessionID, text, resume: false })).catch(() => {});
      }
      return current;
    };
    const use = async (sessionID, call, copy) => {
      copy ??= await fresh(sessionID);
      copy.busy++;
      try { return await call(copy.adlc, copy); } finally { release(copy); }
    };
    // A call's after hook goes to the copy that checked the call, which holds the call's records.
    const key = e => JSON.stringify([e.sessionID, e.messageID, e.id, e.tool]);
    const before = e => use(e.sessionID, async (adlc, copy) => {
      await adlc.before(e);
      copy.busy++, owners.set(key(e), copy);
    });
    const after = async e => {
      const copy = owners.get(key(e)) ?? current, owned = owners.delete(key(e));
      try { return await use(null, adlc => adlc.after(e), copy); } finally { if (owned) release(copy); }
    };
    const tool = copy => (copy.tool ??= copy.adlc.tool());
    const commands = copy => (copy.commands ??= copy.adlc.commands?.() ?? [copy.adlc.command()]);
    // Each command runs in the copy for the call, so new plugin code changes what a command does.
    const command = (copy, name) => commands(copy).find(c => c.name === name)
      ?? { execute: () => { throw new Error(`The adlc-next plugin code has no /${name} command now. Restart OpenCode.`); } };
    stamp = look(), current = await load(read());
    await ctx.tool.hook("execute.before", before);
    await ctx.tool.hook("execute.after", after);
    await ctx.tool.transform(e => e.add({ ...tool(current), execute: (args, c) => use(c.sessionID, (_, copy) => tool(copy).execute(args, c)) }));
    await ctx.command.transform(e => {
      for (const c of commands(current)) e.add({ ...c, execute: input => use(input.sessionID, (_, copy) => command(copy, c.name).execute(input)) });
    });
    current.adlc.observe();
    return () => {
      for (const copy of [...old, current]) close(copy); shared.calls.clear(); if (folder) rmSync(folder, { recursive: true, force: true });
    };
  },
};
