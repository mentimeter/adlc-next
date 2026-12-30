// ADLC extension service: keeps `adlc-next dashboard --serve` running, polls its snapshot, sends
// alerts for failed or stalled runs, draws the Work Status rows, and proxies the few actions and
// settings requests the frames need. Built to build/service/main.js (--node).
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http';
import { spawn, type ChildProcess } from 'node:child_process';
import { existsSync, readFileSync, realpathSync, statSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, isAbsolute, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { timingSafeEqual } from 'node:crypto';
import {
  createServiceHost,
  readSessionEventRequest,
  readWaitCheckRequest,
  readWaitStartRequest,
  readWaitStopRequest,
  ServiceHostError,
  type GuestSessionEventResult,
} from '@openchamber/sdk';
import { pickChatRun } from '../src/shared/model.ts';

const PORT = Number(process.env.OPENCHAMBER_SERVICE_PORT ?? '0');
const TOKEN = process.env.OPENCHAMBER_SERVICE_TOKEN ?? '';
const DATA_DIR = process.env.OPENCHAMBER_SERVICE_DATA_DIR ?? '';
const host = createServiceHost({ env: process.env });

const POLL_MS = 3000;
const IDLE_AFTER_MS = 60000;
const SESSION_ID = /^ses_[A-Za-z0-9]+$/;

type Settings = Record<string, string>;

type AdlcRun = {
  run: string;
  title?: string | null;
  request?: string | null;
  repo?: string | null;
  commonDir?: string | null;
  branch?: string | null;
  folder?: string | null;
  state: string;
  status?: string;
  label?: string;
  phase?: string | null;
  phaseName?: string | null;
  percent?: number | null;
  runTime?: string | null;
  step?: { index?: number; id?: string; label?: string } | null;
  questions?: Array<{ id?: string; text?: string }>;
  times?: { waitingSince?: number | null; lastEvent?: number | null; started?: number | null };
  session?: { open?: string | null; holder?: string | null } | null;
  canStop?: boolean;
  canResume?: boolean;
  canMessage?: boolean;
  waitingFor?: string | null;
  pullRequest?: { url?: string | null; number?: number | null } | null;
  branchUrl?: string | null;
  harness?: string | null;
};

type FeedbackItem = {
  id?: string;
  group?: string;
  kind?: string;
  name?: string;
  conclusion?: string;
  author?: string | null;
  url?: string | null;
  text?: string;
  excerpt?: string | null;
  truncated?: boolean;
  path?: string;
  line?: number;
  state?: string;
  severity?: string;
  step?: string;
  problem?: string | null;
  impact?: string | null;
  fix?: string | null;
  replyDraft?: string | null;
};

type FeedbackReply = {
  ok?: boolean;
  error?: string;
  refusal?: { code?: string; message?: string; next?: string };
  pullRequest?: {
    number?: number;
    url?: string;
    state?: string;
    merged?: boolean;
    conflict?: boolean | null;
    pending?: boolean;
    draft?: boolean | null;
    headSha?: string | null;
  };
  counts?: Record<string, number>;
  items?: FeedbackItem[];
  omitted?: number;
  incomplete?: string[];
};

type Snapshot = {
  ok: boolean;
  version?: number;
  now?: number;
  opencodeConnected?: boolean;
  runs: AdlcRun[];
  recent?: AdlcRun[];
  repos?: Array<{ commonDir?: string; name?: string; found?: boolean; temporary?: boolean }>;
  warnings?: Array<{ code?: string; message?: string }>;
};

type OpenQuestion = {
  sessionId: string;
  formId: string;
  formKind: 'form' | 'page';
  title: string;
  fields?: unknown[];
  since: number;
};

type Backend = { url: string; token: string; child: ChildProcess };

let backendSpawning = false;

const state = {
  backend: null as Backend | null,
  restartAt: 0,
  restartDelay: 2000,
  snapshot: null as Snapshot | null,
  version: 0,
  snapshotText: '',
  questions: {} as Record<string, OpenQuestion>,
  instructions: new Map<string, string>(),
  alerted: new Set<string>(),
  lastFrameAt: 0,
  idleSent: true,
  notifyQueue: [] as Array<{ title: string; body: string; tag: string }>,
  notifySentAt: [] as number[],
  notifyDraining: false,
  notifyTimer: null as NodeJS.Timeout | null,
  settings: {} as Settings,
};

async function readSettings(): Promise<Settings> {
  try {
    return await host.readSettings();
  } catch {
    return state.settings;
  }
}

function emitChanged(): void {
  void host.emit('changed', { at: Date.now() }).catch(() => {});
}

// ------------------------------------------------------------------ backend process

function findBinary(settings: Settings): string | null {
  const configured = String(settings['adlc-path'] ?? '').trim();
  if (configured) {
    try {
      if (existsSync(configured) || configured === 'adlc-next') return configured;
    } catch {
      /* fall through */
    }
    return configured;
  }
  const home = homedir();
  const candidates = ['adlc-next', join(home, '.cargo/bin/adlc-next'), '/opt/homebrew/bin/adlc-next', '/usr/local/bin/adlc-next', join(home, '.local/bin/adlc-next')];
  for (const candidate of candidates) {
    if (candidate === 'adlc-next' || existsSync(candidate)) return candidate;
  }
  return null;
}

function stopBackend(): void {
  const backend = state.backend;
  state.backend = null;
  if (backend) {
    try {
      backend.child.stdin?.end();
      backend.child.kill('SIGTERM');
    } catch {
      /* already gone */
    }
  }
}

function scheduleRestart(settings: Settings): void {
  state.restartAt = Date.now() + state.restartDelay;
  state.restartDelay = Math.min(60000, state.restartDelay * 2);
  void settings;
}

// ADLC reads git only from a process whose working directory is inside a git clone, so a
// dashboard started in the home folder cannot read any repository's origin branch. Start it in
// the checkout of a registered repository instead: every repository then reads, whichever one the
// page asks for. Without one, the home folder still serves the runs.
function dashboardFolder(settings: Settings): string {
  const home = homedir();
  const named = String(settings['repos-file'] ?? '').trim();
  const stateDir = String(settings['state-dir'] ?? '').trim() || join(home, '.local', 'state');
  const file = named || join(stateDir, 'adlc', 'repos.json');
  let repos: unknown[] = [];
  try {
    const doc = JSON.parse(readFileSync(file, 'utf8')) as { repos?: unknown };
    if (Array.isArray(doc.repos)) repos = doc.repos;
  } catch {
    return home;
  }
  for (const entry of repos) {
    if (typeof entry !== 'string' || !isAbsolute(entry) || !entry.endsWith('/.git')) continue;
    const top = dirname(entry);
    try {
      if (statSync(join(top, '.git')).isDirectory()) return top;
    } catch {
      /* gone: try the next one */
    }
  }
  return home;
}

async function startBackend(): Promise<void> {
  if (state.backend || backendSpawning) return;
  backendSpawning = true;
  const settings = await readSettings();
  state.settings = settings;
  const binary = findBinary(settings);
  if (!binary) {
    backendSpawning = false;
    void host.needsConfiguration('adlc-next was not found. Install it, or set its path in Settings → Extensions → ADLC.').catch(() => {});
    scheduleRestart(settings);
    return;
  }
  const home = homedir();
  const extraPath = [join(home, '.cargo/bin'), '/opt/homebrew/bin', '/usr/local/bin', join(home, '.local/bin')].join(':');
  const env: Record<string, string> = { ...(process.env as Record<string, string>), PATH: `${extraPath}:${process.env.PATH ?? ''}` };
  // The service gets only PATH and HOME from OpenChamber: pass through what the person set.
  const xdg = String(settings['state-dir'] ?? '').trim();
  if (xdg) env.XDG_STATE_HOME = xdg;
  const repos = String(settings['repos-file'] ?? '').trim();
  if (repos) env.ADLC_NEXT_REPOS = repos;
  let child: ChildProcess;
  try {
    child = spawn(binary, ['dashboard', '--serve', '--port', '0'], { cwd: dashboardFolder(settings), env, stdio: ['pipe', 'pipe', 'pipe'] });
  } catch {
    backendSpawning = false;
    scheduleRestart(settings);
    return;
  }
  const lines = createInterface({ input: child.stdout as NodeJS.ReadableStream });
  let ready = false;
  lines.on('line', (line) => {
    if (ready) return;
    try {
      const info = JSON.parse(line.trim()) as { url?: string; token?: string };
      if (typeof info.url === 'string' && typeof info.token === 'string') {
        ready = true;
        backendSpawning = false;
        state.backend = { url: info.url.replace(/\/+$/, ''), token: info.token, child };
        state.restartDelay = 2000;
        state.idleSent = false;
        void host.needsConfiguration(null).catch(() => {});
        void pollOnce().catch(() => {});
      }
    } catch {
      /* not the JSON line */
    }
  });
  child.on('exit', () => {
    backendSpawning = false;
    if (state.backend?.child === child) state.backend = null;
    scheduleRestart(settings);
  });
  child.on('error', () => {
    backendSpawning = false;
    if (state.backend?.child === child) state.backend = null;
    scheduleRestart(settings);
  });
  child.stderr?.resume();
}

// ------------------------------------------------------------------ session export

const EXPORT_LIMIT = 512 * 1024 * 1024;

/** Where an export goes: the Downloads folder when it exists, else the home folder. */
function exportFolder(): string {
  const downloads = join(homedir(), 'Downloads');
  try {
    if (statSync(downloads).isDirectory()) return downloads;
  } catch {
    /* no Downloads folder */
  }
  return homedir();
}

/** `opencode session export <id>`, written to a JSON file. */
function exportSession(sessionId: string): Promise<{ ok: true; path: string } | { ok: false; error: string }> {
  return new Promise((resolve) => {
    const home = homedir();
    const extraPath = [join(home, '.opencode/bin'), '/opt/homebrew/bin', '/usr/local/bin', join(home, '.local/bin')].join(':');
    let child: ChildProcess;
    try {
      child = spawn('opencode', ['session', 'export', sessionId], {
        cwd: home,
        env: { ...(process.env as Record<string, string>), PATH: `${process.env.PATH ?? ''}:${extraPath}` },
        stdio: ['ignore', 'pipe', 'pipe'],
      });
    } catch {
      resolve({ ok: false, error: 'opencode was not found on PATH.' });
      return;
    }
    const out: Buffer[] = [];
    let size = 0;
    let err = '';
    child.stdout?.on('data', (chunk: Buffer) => {
      size += chunk.length;
      if (size > EXPORT_LIMIT) {
        child.kill('SIGTERM');
        return;
      }
      out.push(chunk);
    });
    child.stderr?.on('data', (chunk: Buffer) => {
      if (err.length < 4000) err += chunk.toString('utf8');
    });
    child.on('error', () => resolve({ ok: false, error: 'opencode was not found on PATH.' }));
    child.on('close', (code) => {
      if (size > EXPORT_LIMIT) {
        resolve({ ok: false, error: 'The export is larger than 512 MB.' });
        return;
      }
      if (code !== 0) {
        const line = err.trim().split('\n').filter(Boolean).pop() ?? '';
        resolve({ ok: false, error: `opencode session export failed${line ? `: ${line}` : '.'}` });
        return;
      }
      const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19);
      const path = join(exportFolder(), `opencode-session-${sessionId}-${stamp}.json`);
      try {
        writeFileSync(path, Buffer.concat(out));
        resolve({ ok: true, path });
      } catch {
        resolve({ ok: false, error: `Could not write ${path}.` });
      }
    });
  });
}

/** The run's replay as pretty JSON, written to the same folder as a session export. */
async function exportReplay(run: string): Promise<{ ok: true; path: string } | { ok: false; status: number; error: string }> {
  const res = await adlcFetch('GET', `/api/replay?run=${encodeURIComponent(run)}`);
  if (!res) return { ok: false, status: 503, error: 'The ADLC dashboard did not answer.' };
  if (res.status !== 200 || res.body?.ok !== true) {
    return { ok: false, status: 502, error: String(res.body?.error ?? `The ADLC dashboard answered ${res.status}.`) };
  }
  const safe = run.replace(/[^A-Za-z0-9._-]+/g, '_').replace(/^\.+/, '').slice(0, 80) || 'run';
  const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19);
  const path = join(exportFolder(), `adlc-replay-${safe}-${stamp}.json`);
  try {
    writeFileSync(path, `${JSON.stringify(res.body, null, 2)}\n`);
    return { ok: true, path };
  } catch {
    return { ok: false, status: 502, error: `Could not write ${path}.` };
  }
}

// ------------------------------------------------------------------ ADLC HTTP calls

async function adlcFetch(method: string, path: string, body?: unknown, timeoutMs = 20000): Promise<{ status: number; body: any } | null> {
  const backend = state.backend;
  if (!backend) return null;
  try {
    const res = await fetch(`${backend.url}${path}`, {
      method,
      headers: {
        Authorization: `Bearer ${backend.token}`,
        // ADLC refuses a POST without the server's own origin.
        ...(method === 'POST' ? { Origin: backend.url, 'Content-Type': 'application/json' } : {}),
      },
      ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
      signal: AbortSignal.timeout(timeoutMs),
    });
    const text = await res.text();
    let parsed: unknown = null;
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = null;
    }
    return { status: res.status, body: parsed };
  } catch {
    return null;
  }
}

// ------------------------------------------------------------------ finished chat archive/delete

function opencodeRegistrationFiles(): string[] {
  const files: string[] = [];
  const configured = String(state.settings['state-dir'] ?? '').trim();
  if (configured) files.push(join(configured, 'opencode', 'service.json'));
  const xdg = String(process.env.XDG_STATE_HOME ?? '').trim();
  if (xdg) files.push(join(xdg, 'opencode', 'service.json'));
  files.push(join(homedir(), '.local', 'state', 'opencode', 'service.json'));
  return [...new Set(files)];
}

function loopbackOrigin(raw: unknown): string | null {
  if (typeof raw !== 'string') return null;
  try {
    const url = new URL(raw);
    if (url.protocol !== 'http:') return null;
    const host = url.hostname;
    if (host !== '127.0.0.1' && host !== 'localhost' && host !== '[::1]') return null;
    return url.origin;
  } catch {
    return null;
  }
}

/** Archive or delete a chat through OpenCode's v2 session API, using the loopback server's own
 *  registration file. The password travels only in the Authorization header to that loopback. */
async function opencodeSessionAction(action: 'archive' | 'delete', sessionId: string): Promise<{ status: number; body: any } | null> {
  if (!/^[A-Za-z0-9_-]{1,512}$/.test(sessionId) || sessionId.startsWith('-')) return null;
  for (const file of opencodeRegistrationFiles()) {
    try {
      if (!existsSync(file)) continue;
      const registration = JSON.parse(readFileSync(file, 'utf8')) as { url?: unknown; password?: unknown };
      const origin = loopbackOrigin(registration.url);
      if (!origin) continue;
      const headers: Record<string, string> = { Accept: 'application/json' };
      if (typeof registration.password === 'string' && registration.password) {
        headers.Authorization = 'Basic ' + Buffer.from(`opencode:${registration.password}`).toString('base64');
      }
      if (action === 'archive') headers['Content-Type'] = 'application/json';
      const res = await fetch(`${origin}/api/session/${encodeURIComponent(sessionId)}`, {
        method: action === 'archive' ? 'PATCH' : 'DELETE',
        headers,
        ...(action === 'archive' ? { body: JSON.stringify({ archived: true }) } : {}),
        signal: AbortSignal.timeout(8000),
      });
      const text = await res.text();
      let body: unknown = null;
      try {
        body = text ? JSON.parse(text) : null;
      } catch {
        body = null;
      }
      return { status: res.status, body };
    } catch {
      /* try the next registration file */
    }
  }
  return null;
}

/** One request to the local OpenCode server, or null when no registered server answers. */
async function opencodeRequest(method: string, path: string, body?: unknown): Promise<{ status: number; body: any } | null> {
  for (const file of opencodeRegistrationFiles()) {
    try {
      if (!existsSync(file)) continue;
      const registration = JSON.parse(readFileSync(file, 'utf8')) as { url?: unknown; password?: unknown };
      const origin = loopbackOrigin(registration.url);
      if (!origin) continue;
      const headers: Record<string, string> = { Accept: 'application/json' };
      if (typeof registration.password === 'string' && registration.password) {
        headers.Authorization = 'Basic ' + Buffer.from(`opencode:${registration.password}`).toString('base64');
      }
      if (body !== undefined) headers['Content-Type'] = 'application/json';
      const res = await fetch(`${origin}${path}`, { method, headers, ...(body !== undefined ? { body: JSON.stringify(body) } : {}), signal: AbortSignal.timeout(8000) });
      const text = await res.text();
      let parsed: unknown = null;
      try {
        parsed = text ? JSON.parse(text) : null;
      } catch {
        parsed = null;
      }
      return { status: res.status, body: parsed };
    } catch {
      /* try the next registration file */
    }
  }
  return null;
}

/** Mark a chat read the way OpenChamber does: record a view at the chat's last idle time. */
async function markChatRead(sessionId: string): Promise<boolean> {
  const path = `/api/session/${encodeURIComponent(sessionId)}`;
  const got = await opencodeRequest('GET', path);
  if (!got || got.status < 200 || got.status >= 300) return false;
  const time = (got.body?.data ?? got.body)?.time as { idle?: unknown; viewed?: unknown } | undefined;
  const idle = typeof time?.idle === 'number' ? time.idle : null;
  if (idle === null) return true;
  if (typeof time?.viewed === 'number' && time.viewed >= idle) return true;
  const viewed = await opencodeRequest('POST', `${path}/view`, { idle });
  return !!viewed && viewed.status >= 200 && viewed.status < 300;
}

// ------------------------------------------------------------------ transcript search

// OpenChamber's own message index, the one its sidebar search reads. It is not part of the
// extension SDK: the desktop app serves it on loopback at the port it records in its settings. When
// the port, the route or the answer's shape changes, search falls back to card text in the frames.
const SEARCH_LIMIT = 100;

function openchamberOrigin(): string | null {
  const port =
    (process.env.OPENCHAMBER_DESKTOP_PORT ?? '').trim() ||
    (() => {
      try {
        const settings = JSON.parse(readFileSync(join(homedir(), '.config', 'openchamber', 'settings.json'), 'utf8')) as { desktopLocalPort?: unknown };
        return String(settings.desktopLocalPort ?? '');
      } catch {
        return '';
      }
    })();
  return /^\d{2,5}$/.test(port) ? `http://127.0.0.1:${port}` : null;
}

type SearchHit = { sessionId: string; snippet: string; matchCount: number };

/** The chats whose transcript matches, at most one hit per chat, archived chats left out. */
async function searchTranscripts(query: string): Promise<{ available: boolean; hits: SearchHit[] }> {
  const origin = openchamberOrigin();
  if (!origin) return { available: false, hits: [] };
  try {
    const params = new URLSearchParams({ q: query, lifecycle: 'active', limit: String(SEARCH_LIMIT) });
    const res = await fetch(`${origin}/api/openchamber/message-search/sessions?${params}`, { signal: AbortSignal.timeout(8000) });
    if (!res.ok) return { available: false, hits: [] };
    const body = (await res.json()) as { status?: unknown; hits?: unknown };
    if (body.status === 'query-too-short') return { available: true, hits: [] };
    if (body.status !== 'ok' || !Array.isArray(body.hits)) return { available: false, hits: [] };
    const hits: SearchHit[] = [];
    for (const raw of body.hits as Array<Record<string, unknown>>) {
      if (typeof raw.sessionId !== 'string' || !SESSION_ID.test(raw.sessionId)) continue;
      // The index marks each match with U+E000 … U+E001; the card shows plain text.
      const snippet =
        typeof raw.snippet === 'string'
          ? raw.snippet
              .replace(/[\uE000\uE001]/g, '')
              .replace(/\s+/g, ' ')
              .trim()
              .slice(0, 300)
          : '';
      hits.push({ sessionId: raw.sessionId, snippet, matchCount: typeof raw.matchCount === 'number' ? raw.matchCount : 1 });
    }
    return { available: true, hits };
  } catch {
    return { available: false, hits: [] };
  }
}

// ------------------------------------------------------------------ branch note

/**
 * Tells agents that open a folder in another chat that an open ADLC run owns it: work on that
 * run goes through its own chat or a feedback round, not through unrelated edits in the folder.
 * The note is removed when the run finishes, stops, or leaves the snapshot.
 */
async function syncInstructions(runs: AdlcRun[]): Promise<void> {
  const next = new Map<string, string>();
  for (const run of runs) {
    if (run.harness && run.harness !== 'opencode' && run.harness !== 'openchamber') continue;
    if (run.status !== undefined && run.status !== 'open') continue;
    if (!run.folder) continue;
    if (run.state === 'done' || run.state === 'stopped' || run.state === 'abandoned') continue;
    const title = String(run.title || run.request || run.run || '').slice(0, 120);
    const text = `ADLC run ${run.run} ("${title}") owns this folder. Work on this run only through that run's chat; do not edit files here for other requests. If the owner asks for a change to this run, use its feedback round.`;
    next.set(run.folder, text.slice(0, 4096));
  }
  for (const [dir, text] of next) {
    if (state.instructions.get(dir) === text) continue;
    try {
      await host.setInstructions(dir, text);
      state.instructions.set(dir, text);
    } catch {
      /* instructions not granted or an older host */
    }
  }
  for (const dir of [...state.instructions.keys()]) {
    if (next.has(dir)) continue;
    try {
      await host.setInstructions(dir, '');
    } catch {
      /* the host may not support it */
    }
    state.instructions.delete(dir);
  }
}

// ------------------------------------------------------------------ alerts

async function drainNotify(): Promise<void> {
  if (state.notifyDraining) return;
  state.notifyDraining = true;
  try {
    while (state.notifyQueue.length) {
      const now = Date.now();
      state.notifySentAt = state.notifySentAt.filter((at) => now - at < 60000);
      if (state.notifySentAt.length >= 5) {
        if (!state.notifyTimer) {
          state.notifyTimer = setTimeout(() => {
            state.notifyTimer = null;
            void drainNotify();
          }, 15000);
          state.notifyTimer.unref?.();
        }
        return;
      }
      const next = state.notifyQueue.shift() as { title: string; body: string; tag: string };
      try {
        await host.notify({ title: next.title.slice(0, 120), body: next.body.slice(0, 500), tag: next.tag.slice(0, 128), showWhenFocused: false });
        state.notifySentAt.push(Date.now());
      } catch (error) {
        const code = error instanceof ServiceHostError ? error.code : '';
        const status = error instanceof ServiceHostError ? error.status : 0;
        if (code === 'TOO_MANY_NOTIFICATIONS' || status === 429) {
          state.notifyQueue.unshift(next);
          return;
        }
        /* not granted or muted: drop it rather than loop */
      }
    }
  } finally {
    state.notifyDraining = false;
  }
}

async function checkAlerts(runs: AdlcRun[]): Promise<void> {
  const settings = state.settings;
  if (settings['alerts-primary'] === 'false' || settings['alerts-failed'] === 'false') return;
  for (const run of runs) {
    if (!shownRun(run)) continue;
    if (run.state !== 'failed' && run.state !== 'stalled') continue;
    const key = `run:${run.run}:${run.state}:${run.times?.lastEvent ?? 0}`;
    if (state.alerted.has(key)) continue;
    state.alerted.add(key);
    if (state.alerted.size > 500) state.alerted = new Set([...state.alerted].slice(-300));
    const what = run.state === 'stalled' ? 'stalled' : 'failed';
    const title = run.title || run.request || run.run;
    const detail = run.request ? String(run.request).slice(0, 200) : run.step?.label ? `At ${run.step.label}` : '';
    state.notifyQueue.push({ tag: `run:${run.run}`, title: `ADLC run ${what}: ${title}`, body: detail });
  }
  await drainNotify();
}

// ------------------------------------------------------------------ polling

let polling = false;

async function pollOnce(): Promise<void> {
  if (polling) return;
  polling = true;
  try {
    const now = Date.now();
    if (!state.backend) {
      if (!backendSpawning && now >= state.restartAt) await startBackend();
      return;
    }
    // Idle: slow ADLC's background collection while no ADLC view has asked for anything for a minute.
    const idle = now - state.lastFrameAt > IDLE_AFTER_MS;
    if (idle !== state.idleSent) {
      state.idleSent = idle;
      const res = await adlcFetch('POST', '/api/idle', { idle });
      if (res && res.status === 200) refreshIdleFrames();
    }
    const res = await adlcFetch('GET', '/api/snapshot');
    if (!res || res.status !== 200 || !res.body || res.body.ok !== true) return;
    const text = JSON.stringify(res.body);
    if (text === state.snapshotText) return;
    state.snapshotText = text;
    state.snapshot = res.body as Snapshot;
    state.version += 1;
    await syncInstructions(state.snapshot.runs ?? []);
    await checkAlerts(state.snapshot.runs ?? []);
    emitChanged();
  } finally {
    polling = false;
  }
}

// Frames that ask for anything count as an ADLC view being open.
function frameSeen(): void {
  state.lastFrameAt = Date.now();
  if (state.idleSent) void pollOnce().catch(() => {});
}

// ------------------------------------------------------------------ /status (host-drawn Work Status rows)

function runSessions(run: AdlcRun): string[] {
  const ids: string[] = [];
  if (run.session?.open) ids.push(run.session.open);
  const watch = (run as { sessions?: unknown }).sessions;
  if (Array.isArray(watch)) for (const id of watch) if (typeof id === 'string') ids.push(id);
  return ids;
}

function waitingLabel(run: AdlcRun): string {
  if (run.state === 'waiting') return run.waitingFor === undefined || run.label === 'Needs you' ? 'You' : 'You';
  switch (run.state) {
    case 'working':
    case 'starting':
      return 'Agent';
    case 'stalled':
      return 'You (the run stalled)';
    case 'failed':
      return 'You (the run failed)';
    default:
      return run.status === 'open' ? 'Agent' : '—';
  }
}

const STATE_TONE: Record<string, string> = {
  waiting: 'warning',
  failed: 'error',
  stalled: 'warning',
  starting: 'info',
  working: 'info',
  stopped: 'muted',
  done: 'success',
  abandoned: 'muted',
};

function statusView(snapshot: Snapshot | null, sessionId: string | null, question: OpenQuestion | null): Record<string, unknown> {
  const runs = snapshot?.runs ?? [];
  const run = sessionId ? pickChatRun(runs.filter((r) => runSessions(r).includes(sessionId))) : undefined;
  if (!run) {
    return { rows: [{ kind: 'note', id: 'none', text: 'No ADLC run for this chat.', tone: 'muted' }] };
  }
  const tone = STATE_TONE[run.state] ?? 'info';
  const percent = typeof run.percent === 'number' ? run.percent : 0;
  const phaseLabel = run.phaseName || run.phase || run.label || run.state;
  const summary = `${run.label ?? phaseLabel}${run.phase && run.phase !== run.label ? ' ' + run.phase : ''} · ${percent}%`.slice(0, 60);
  const rows: Array<Record<string, unknown>> = [];
  rows.push({
    kind: 'line',
    id: 'phase',
    label: 'ADLC run',
    icon: 'flashlight',
    dot: tone,
    content: { kind: 'bar', value: percent, tone },
    value: `${percent}%`,
  });
  rows.push({ kind: 'line', id: 'step', label: 'Step', content: { kind: 'text', text: (run.step?.label ?? '—').slice(0, 120) } });
  rows.push({ kind: 'line', id: 'waiting', label: 'Waiting on', value: waitingLabel(run).slice(0, 60) });
  if (question) {
    rows.push({ kind: 'line', id: 'question', label: 'Needs you', content: { kind: 'text', text: question.title.slice(0, 120), tone: 'warning' } });
  }
  const pr = run.pullRequest;
  if (pr && pr.url) {
    rows.push({ kind: 'line', id: 'pr', label: 'Pull request', content: { kind: 'chips', chips: [{ id: 'pr', label: `#${pr.number ?? 'PR'}`, tone: 'info', url: String(pr.url) }] } });
  }
  const actions: Array<Record<string, unknown>> = [];
  if (run.canStop) actions.push({ kind: 'button', id: 'stop', label: 'Stop', variant: 'destructive', confirm: 'Stop this run?' });
  if (run.canResume) actions.push({ kind: 'button', id: 'resume', label: 'Resume' });
  if (actions.length) rows.push({ kind: 'line', id: 'actions', label: 'Run', actions });
  return { summary, rows };
}

function shownRun(run: AdlcRun): boolean {
  return run.harness !== 'claude-code';
}

function runForSession(sessionId: string | null): AdlcRun | undefined {
  if (!sessionId) return undefined;
  return pickChatRun((state.snapshot?.runs ?? []).filter((r) => shownRun(r) && runSessions(r).includes(sessionId)));
}

// ------------------------------------------------------------------ waits and feedback

const WAIT_TERMINAL = new Set(['waiting', 'failed', 'stalled', 'done', 'stopped', 'abandoned']);
const PR_FEEDBACK_WINDOW_MS = 15 * 60 * 1000;

async function readFeedback(run: string): Promise<FeedbackReply | null> {
  const res = await adlcFetch('GET', `/api/feedback?run=${encodeURIComponent(run)}`);
  if (!res || res.status !== 200 || !res.body || typeof res.body !== 'object') return null;
  return res.body as FeedbackReply;
}

function waitRunId(args: Record<string, unknown>): string {
  const run = typeof args.run === 'string' ? args.run.trim() : '';
  return /^[A-Za-z0-9_.-]{1,80}$/.test(run) ? run : '';
}

function feedbackIds(reply: FeedbackReply | null): string[] {
  if (!reply || reply.ok !== true || !Array.isArray(reply.items)) return [];
  // Keep the stored wait state well under OpenChamber's 4,096-character limit.
  return reply.items
    .map((item) => (typeof item.id === 'string' ? item.id.slice(0, 48) : ''))
    .filter(Boolean)
    .slice(-60);
}

function stateObject(raw: unknown): Record<string, any> | null {
  return raw && typeof raw === 'object' && !Array.isArray(raw) ? (raw as Record<string, any>) : null;
}

function feedbackItemLine(item: FeedbackItem): string {
  const author = item.author ? `${item.author} ` : '';
  const where = item.path ? ` (${item.path}${typeof item.line === 'number' ? `:${item.line}` : ''})` : '';
  const kind = item.name ? (item.kind && item.kind !== item.name ? `${item.kind} ${item.name}` : item.name) : (item.kind ?? 'item');
  const text = String(item.excerpt || item.problem || item.text || item.name || item.conclusion || '')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, 200);
  return `${author}${kind}${where}${text ? `: ${text}` : ''}`;
}

function feedbackSummary(run: string, reply: FeedbackReply, fresh: FeedbackItem[], flags: { conflict: boolean; settled: boolean }): string {
  const pr = reply.pullRequest?.number ? `PR #${reply.pullRequest.number}` : 'Pull request';
  const parts: string[] = [];
  if (flags.conflict) parts.push('has a merge conflict');
  if (flags.settled) parts.push('checks settled');
  if (fresh.length) parts.push(`${fresh.length} new feedback ${fresh.length === 1 ? 'item' : 'items'}`);
  let text = `ADLC run ${run}: ${pr} ${parts.join(', ')}.`;
  if (reply.pullRequest?.pending) text += ' Checks are still running.';
  if (fresh.length) text += ` ${fresh.slice(0, 3).map(feedbackItemLine).join('; ')}${fresh.length > 3 ? `; and ${fresh.length - 3} more` : ''}.`;
  return text.slice(0, 2000);
}

function waitLabel(run: string): string {
  const row = (state.snapshot?.runs ?? []).find((r) => r.run === run);
  return `Run ${run}${row?.title ? `: ${String(row.title).slice(0, 50)}` : ''}`.slice(0, 80);
}

async function waitStart(text: string): Promise<{ status: number; body: unknown }> {
  const req = readWaitStartRequest(text);
  if (!req) return { status: 400, body: { ok: false, error: 'not a wait request' } };
  const type = req.wait.type;
  const run = waitRunId(req.wait.args);
  if (!run) return { status: 200, body: { ok: false, error: 'Pass args.run: an ADLC run id.' } };
  const known = (state.snapshot?.runs ?? []).find((r) => r.run === run);
  if (!known) return { status: 200, body: { ok: false, error: `No ADLC run ${run} is in the snapshot yet.` } };
  if (type === 'pr-feedback' || type === 'adlc/pr-feedback') {
    const reply = await readFeedback(run);
    const ok = reply?.ok === true;
    const head = typeof reply?.pullRequest?.headSha === 'string' && reply.pullRequest.headSha ? reply.pullRequest.headSha : null;
    return {
      status: 200,
      body: {
        ok: true,
        state: {
          v: 1,
          seen: feedbackIds(reply),
          conflict: ok && reply?.pullRequest?.conflict === true,
          pending: ok ? reply?.pullRequest?.pending === true : null,
          head,
          since: Date.now(),
        },
        label: waitLabel(run),
      },
    };
  }
  if (type === 'child-run' || type === 'adlc/child-run') {
    return { status: 200, body: { ok: true, state: { v: 1, state: known.state }, label: waitLabel(run) } };
  }
  return { status: 200, body: { ok: false, error: `Unknown wait type ${type}.` } };
}

async function checkPrFeedback(wait: { id: string; args: Record<string, unknown>; state: unknown }): Promise<Record<string, unknown>> {
  const run = waitRunId(wait.args);
  if (!run) return { id: wait.id, fired: false };
  const now = Date.now();
  const reply = await readFeedback(run);
  const previous = stateObject(wait.state);
  if (!reply || reply.ok !== true) {
    // No pull request record yet, or ADLC is busy: keep waiting with the same state until the window ends.
    if (!previous) {
      return { id: wait.id, fired: false, state: { v: 1, seen: [], conflict: false, pending: null, head: null, since: now } };
    }
    const since = typeof previous.since === 'number' ? previous.since : now;
    if (now - since >= PR_FEEDBACK_WINDOW_MS) return { id: wait.id, complete: true };
    return { id: wait.id, fired: false, state: { ...previous, since } };
  }
  if (reply.pullRequest?.merged === true || reply.pullRequest?.state === 'closed') {
    return { id: wait.id, complete: true };
  }
  const head = typeof reply.pullRequest?.headSha === 'string' && reply.pullRequest.headSha ? reply.pullRequest.headSha : null;
  const items = Array.isArray(reply.items) ? reply.items : [];
  const conflict = reply.pullRequest?.conflict === true;
  const pending = reply.pullRequest?.pending === true;
  if (!previous || !Array.isArray(previous.seen)) {
    const since = typeof previous?.since === 'number' ? previous.since : now;
    return { id: wait.id, fired: false, state: { v: 1, seen: feedbackIds(reply), conflict, pending, head, since } };
  }
  const seen = new Set(previous.seen.map(String));
  const fresh = items.filter((item) => typeof item.id === 'string' && !seen.has(item.id));
  const newConflict = conflict && previous.conflict !== true;
  const settled = previous.pending === true && !pending;
  if (fresh.length || newConflict) {
    return { id: wait.id, fired: true, summary: feedbackSummary(run, reply, fresh, { conflict: newConflict, settled }) };
  }
  const previousHead = typeof previous.head === 'string' && previous.head ? previous.head : null;
  const since = previousHead !== head || typeof previous.since !== 'number' ? now : previous.since;
  if (now - since >= PR_FEEDBACK_WINDOW_MS) {
    return { id: wait.id, complete: true };
  }
  return { id: wait.id, fired: false, state: { v: 1, seen: previous.seen, conflict, pending, head, since } };
}

function checkChildRun(wait: { id: string; args: Record<string, unknown>; state: unknown }): Record<string, unknown> {
  const run = waitRunId(wait.args);
  if (!run) return { id: wait.id, fired: false };
  const row = (state.snapshot?.runs ?? []).find((r) => r.run === run);
  const previous = stateObject(wait.state);
  if (!row) return { id: wait.id, fired: false, state: previous ?? { v: 1, state: '' } };
  if (!previous || typeof previous.state !== 'string' || !previous.state) {
    return { id: wait.id, fired: false, state: { v: 1, state: row.state } };
  }
  if (row.state !== previous.state && WAIT_TERMINAL.has(row.state)) {
    const summary = `ADLC child run ${run} is now ${row.state}${row.label ? ` (${row.label})` : ''}: ${String(row.title || row.request || run).slice(0, 160)}.`;
    return { id: wait.id, fired: true, summary: summary.slice(0, 2000) };
  }
  return { id: wait.id, fired: false, state: { v: 1, state: row.state } };
}

async function waitCheck(text: string): Promise<{ status: number; body: unknown }> {
  const req = readWaitCheckRequest(text);
  if (!req) return { status: 400, body: { error: 'not a wait request' } };
  const results: Array<Record<string, unknown>> = [];
  for (const wait of req.waits) {
    if (wait.type === 'pr-feedback' || wait.type === 'adlc/pr-feedback') results.push(await checkPrFeedback(wait));
    else if (wait.type === 'child-run' || wait.type === 'adlc/child-run') results.push(checkChildRun(wait));
    else results.push({ id: wait.id, fired: false });
  }
  return { status: 200, body: { results } };
}

function waitStop(text: string): { status: number; body: unknown } {
  const req = readWaitStopRequest(text);
  if (!req) return { status: 400, body: { ok: false } };
  return { status: 200, body: { ok: true } };
}

// ------------------------------------------------------------------ HTTP helpers

// Which OpenChamber project folders hold an ADLC repository: the git common folder that names the
// repository, and whether its checkout has `.adlc/config.json`. Each folder is read from disk at
// most once per PROJECT_TTL_MS, so the page can ask whenever its project list changes.
const PROJECT_TTL_MS = 10 * 60 * 1000;
type ProjectRepo = { commonDir: string | null; adlc: boolean };
const projectCache = new Map<string, { at: number; value: ProjectRepo }>();

function readProjectRepo(directory: string): ProjectRepo {
  let top = resolve(directory);
  for (;;) {
    const dotGit = join(top, '.git');
    if (existsSync(dotGit)) {
      try {
        let commonDir: string;
        if (statSync(dotGit).isDirectory()) {
          commonDir = dotGit;
        } else {
          // A linked worktree: `.git` is a file that names its git folder, whose `commondir`
          // names the shared one.
          const line = /^gitdir:\s*(.+)$/m.exec(readFileSync(dotGit, 'utf8'))?.[1]?.trim() ?? '';
          const gitDir = isAbsolute(line) ? line : resolve(top, line);
          const common = join(gitDir, 'commondir');
          commonDir = existsSync(common) ? resolve(gitDir, readFileSync(common, 'utf8').trim()) : gitDir;
        }
        return { commonDir: realpathSync(commonDir), adlc: existsSync(join(top, '.adlc', 'config.json')) };
      } catch {
        return { commonDir: null, adlc: false };
      }
    }
    const up = dirname(top);
    if (up === top) return { commonDir: null, adlc: false };
    top = up;
  }
}

function projectRepo(directory: string, now: number): ProjectRepo {
  const hit = projectCache.get(directory);
  if (hit && now - hit.at < PROJECT_TTL_MS) return hit.value;
  const value = readProjectRepo(directory);
  projectCache.set(directory, { at: now, value });
  return value;
}

function send(res: ServerResponse, status: number, body: unknown): void {
  const text = JSON.stringify(body);
  res.writeHead(status, { 'content-type': 'application/json; charset=utf-8', 'content-length': Buffer.byteLength(text) });
  res.end(text);
}

function authorized(req: IncomingMessage): boolean {
  const header = req.headers.authorization ?? '';
  if (!TOKEN) return false;
  const given = Buffer.from(header);
  const expected = Buffer.from(`Bearer ${TOKEN}`);
  return given.length === expected.length && timingSafeEqual(given, expected);
}

function readBody(req: IncomingMessage, limit = 1_000_000): Promise<string> {
  return new Promise((resolve, reject) => {
    let size = 0;
    const chunks: Buffer[] = [];
    req.on('data', (chunk: Buffer) => {
      size += chunk.length;
      if (size > limit) {
        reject(new Error('too large'));
        req.destroy();
        return;
      }
      chunks.push(chunk);
    });
    req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
    req.on('error', reject);
  });
}

function json<T>(text: string): T | null {
  try {
    return JSON.parse(text) as T;
  } catch {
    return null;
  }
}

async function forwardAction(action: string, runs: string[]): Promise<{ ok: boolean; status: number; body: any }> {
  const res = await adlcFetch('POST', '/api/action', { action, runs });
  if (!res) return { ok: false, status: 503, body: { ok: false, message: 'The ADLC dashboard is not running. Retry in a moment.' } };
  return { ok: res.status === 200 && res.body?.ok === true, status: res.status, body: res.body };
}

const ALLOWED_ACTIONS = new Set(['stop', 'resume', 'delete']);

function parseSessionId(open: unknown): string | null {
  if (typeof open !== 'string') return null;
  const match = /[?&/]?(?:openchamber|opencode):\/\/session\/([^/?#]+)/.exec(open) ?? /session\/([A-Za-z0-9_-]+)/.exec(open);
  return match ? match[1] ?? null : null;
}

const server = createServer(async (req, res) => {
  try {
    if (!authorized(req)) {
      send(res, 401, { ok: false, error: 'unauthorized' });
      return;
    }
    const url = new URL(req.url ?? '/', 'http://127.0.0.1');
    const path = url.pathname;
    const method = req.method ?? 'GET';
    if (path !== '/health') frameSeen();

    if (method === 'GET' && path === '/health') {
      send(res, 200, { ok: true });
      return;
    }

    if (method === 'POST' && path === '/session-events') {
      const ev = readSessionEventRequest(await readBody(req));
      if (!ev) {
        send(res, 400, { ok: false, error: 'not a session event' });
        return;
      }
      const result: GuestSessionEventResult = { ok: true };
      send(res, 200, result);
      const sid = ev.event.session.id;
      const content = ev.content;
      if (ev.event.type === 'question-asked') {
        const kind = ev.event.question?.kind ?? (content?.type === 'question-asked' ? content.ask.kind : 'form');
        const id = ev.event.question?.id ?? (content?.type === 'question-asked' ? content.ask.id : '');
        const title = content?.type === 'question-asked' && content.ask.title ? content.ask.title : 'Question from the run';
        const fields = content?.type === 'question-asked' && content.ask.kind === 'form' ? (content.ask.fields as unknown[]) : undefined;
        state.questions[sid] = { sessionId: sid, formId: id, formKind: kind, title, fields, since: ev.event.at };
      } else if (ev.event.type === 'turn-started' || ev.event.type === 'turn-finished') {
        delete state.questions[sid];
      }
      emitChanged();
      return;
    }

    if (method === 'GET' && path === '/snapshot') {
      const snapshot = state.snapshot
        ? { ...state.snapshot, runs: (state.snapshot.runs ?? []).filter(shownRun) }
        : null;
      send(res, 200, {
        ok: true,
        connected: !!state.backend,
        version: state.version,
        snapshot,
        questions: state.questions,
        error: state.snapshot ? null : state.backend ? 'Starting adlc-next…' : 'adlc-next is not running. Check its path in Settings → Extensions → ADLC.',
      });
      return;
    }

    if (method === 'POST' && path === '/action') {
      const doc = json<{ action?: string; runs?: string[] }>(await readBody(req));
      const action = String(doc?.action ?? '');
      const runs = Array.isArray(doc?.runs) ? doc!.runs.filter((r) => typeof r === 'string').slice(0, 50) : [];
      if (!ALLOWED_ACTIONS.has(action) || (action !== 'delete' && runs.length === 0)) {
        send(res, 400, { ok: false, message: 'That action is not offered here.' });
        return;
      }
      const result = await forwardAction(action, runs);
      send(res, result.ok ? 200 : result.status === 200 ? 502 : result.status, result.body);
      return;
    }

    if (method === 'GET' && path === '/settings') {
      const repo = url.searchParams.get('repo');
      const backend = state.backend;
      if (!backend) {
        send(res, 503, { ok: false, error: 'The ADLC dashboard is not running. Retry in a moment.' });
        return;
      }
      const res2 = await adlcFetch('GET', repo ? `/api/settings?repo=${encodeURIComponent(repo)}` : '/api/settings');
      if (!res2) {
        send(res, 503, { ok: false, error: 'The ADLC dashboard did not answer.' });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false, error: 'Empty answer from the dashboard.' });
      return;
    }

    if (method === 'POST' && path === '/settings') {
      const doc = json<{ key?: string; value?: unknown }>(await readBody(req));
      if (!doc || typeof doc.key !== 'string') {
        send(res, 400, { ok: false, error: 'Missing setting key.' });
        return;
      }
      const body = doc.value === null || doc.value === undefined ? { key: doc.key, value: null } : { key: doc.key, value: doc.value };
      const res2 = await adlcFetch('POST', '/api/settings', body);
      if (!res2) {
        send(res, 503, { ok: false, error: 'The ADLC dashboard did not answer.' });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false, error: 'Empty answer from the dashboard.' });
      return;
    }

    // Chats one frame archived or deleted, and run cards it hid: every open frame hides them too.
    if (method === 'POST' && path === '/archived-marks') {
      const doc = json<{ marks?: unknown }>(await readBody(req));
      const marks: Record<string, number> = {};
      if (doc?.marks && typeof doc.marks === 'object') {
        for (const [id, at] of Object.entries(doc.marks as Record<string, unknown>).slice(0, 500)) {
          if (/^ses_[A-Za-z0-9]+$/.test(id) && typeof at === 'number') marks[id] = at;
        }
      }
      void host.emit('archived-marks', { marks }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }
    if (method === 'POST' && path === '/hidden-done') {
      const doc = json<{ keys?: unknown }>(await readBody(req));
      const keys = Array.isArray(doc?.keys) ? doc.keys.filter((k): k is string => typeof k === 'string' && k.length <= 300).slice(-500) : [];
      void host.emit('hidden-done', { keys }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }

    // Chats one frame marked read: every open frame shows them read too.
    if (method === 'POST' && path === '/read-marks') {
      const doc = json<{ marks?: unknown }>(await readBody(req));
      const marks: Record<string, number> = {};
      if (doc?.marks && typeof doc.marks === 'object') {
        for (const [id, at] of Object.entries(doc.marks as Record<string, unknown>).slice(0, 500)) {
          if (/^ses_[A-Za-z0-9]+$/.test(id) && typeof at === 'number') marks[id] = at;
        }
      }
      void host.emit('read-marks', { marks }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }

    // The board's filters: every open frame follows the one that changed them.
    if (method === 'POST' && path === '/repo-filter') {
      const doc = json<{ value?: unknown }>(await readBody(req));
      void host.emit('repo-filter', { value: typeof doc?.value === 'string' ? doc.value.slice(0, 500) : '' }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }
    if (method === 'POST' && path === '/older-runs') {
      const doc = json<{ on?: unknown }>(await readBody(req));
      void host.emit('older-runs', { on: doc?.on === true }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }
    if (method === 'POST' && path === '/unread-only') {
      const doc = json<{ on?: unknown }>(await readBody(req));
      void host.emit('unread-only', { on: doc?.on === true }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }

    // The board's ADLC runs | All chats choice: every open frame follows the one that changed it.
    if (method === 'POST' && path === '/board-scope') {
      const doc = json<{ scope?: unknown }>(await readBody(req));
      if (doc?.scope !== 'runs' && doc?.scope !== 'chats') {
        send(res, 400, { ok: false, error: 'scope must be runs or chats.' });
        return;
      }
      void host.emit('board-scope', { scope: doc.scope }).catch(() => {});
      send(res, 200, { ok: true });
      return;
    }

    if (method === 'GET' && path === '/search') {
      const query = (url.searchParams.get('q') ?? '').trim().slice(0, 200);
      send(res, 200, { ok: true, query, ...(query ? await searchTranscripts(query) : { available: true, hits: [] }) });
      return;
    }

    if (method === 'POST' && path === '/prefs') {
      const doc = json<{ all?: unknown }>(await readBody(req));
      if (typeof doc?.all !== 'boolean') {
        send(res, 400, { ok: false, error: 'all must be true or false.' });
        return;
      }
      const res2 = await adlcFetch('POST', '/api/prefs', { all: doc.all });
      if (!res2) {
        send(res, 503, { ok: false, error: 'The ADLC dashboard did not answer.' });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false });
      return;
    }

    if (method === 'POST' && path === '/export-session') {
      const doc = json<{ sessionId?: unknown }>(await readBody(req));
      const sessionId = typeof doc?.sessionId === 'string' ? doc.sessionId : '';
      if (!/^ses_[A-Za-z0-9]+$/.test(sessionId)) {
        send(res, 400, { ok: false, error: 'Not a session id.' });
        return;
      }
      const result = await exportSession(sessionId);
      send(res, result.ok ? 200 : 502, result);
      return;
    }

    if (method === 'POST' && path === '/export-replay') {
      const doc = json<{ run?: unknown }>(await readBody(req));
      const run = typeof doc?.run === 'string' ? doc.run.trim() : '';
      if (!run || run.length > 200) {
        send(res, 400, { ok: false, error: 'Not a run id.' });
        return;
      }
      const result = await exportReplay(run);
      send(res, result.ok ? 200 : result.status, result);
      return;
    }

    if (method === 'POST' && path === '/project-repos') {
      const doc = json<{ directories?: unknown }>(await readBody(req));
      const directories = Array.isArray(doc?.directories)
        ? doc.directories.filter((d): d is string => typeof d === 'string' && isAbsolute(d)).slice(0, 200)
        : [];
      const now = Date.now();
      send(res, 200, { ok: true, projects: directories.map((directory) => ({ directory, ...projectRepo(directory, now) })) });
      return;
    }

    if (method === 'GET' && path === '/repo-view') {
      const repo = url.searchParams.get('repo') ?? '';
      const res2 = await adlcFetch('GET', `/api/settings/repository?repo=${encodeURIComponent(repo)}`);
      if (!res2) {
        send(res, 503, { ok: false, error: 'The ADLC dashboard did not answer.' });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false, error: 'Empty answer from the dashboard.' });
      return;
    }

    if (method === 'GET' && path === '/replay') {
      const run = url.searchParams.get('run') ?? '';
      const res2 = await adlcFetch('GET', `/api/replay?run=${encodeURIComponent(run)}`);
      if (!res2) {
        send(res, 503, { ok: false, error: 'The ADLC dashboard did not answer.' });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false, error: 'Empty answer from the dashboard.' });
      return;
    }

    if (method === 'GET' && path === '/why') {
      const run = url.searchParams.get('run') ?? '';
      const res2 = await adlcFetch('GET', `/api/why?run=${encodeURIComponent(run)}`);
      if (!res2) {
        send(res, 503, { ok: false, error: 'The ADLC dashboard did not answer.' });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false, error: 'Empty answer from the dashboard.' });
      return;
    }

    // Mark chats read, as opening them in OpenChamber does.
    if (method === 'POST' && path === '/chat/read') {
      const doc = json<{ sessionIds?: unknown }>(await readBody(req));
      const ids = Array.isArray(doc?.sessionIds) ? doc.sessionIds.filter((id): id is string => typeof id === 'string' && /^ses_[A-Za-z0-9]+$/.test(id)).slice(0, 500) : [];
      if (!ids.length) {
        send(res, 400, { ok: false, message: 'No chat ids.' });
        return;
      }
      let read = 0;
      for (const id of ids) if (await markChatRead(id)) read++;
      send(res, 200, { ok: true, read, failed: ids.length - read });
      return;
    }

    // A plain OpenChamber chat on the All chats board: archive or delete it like the sidebar does.
    if (method === 'POST' && (path === '/chat/archive' || path === '/chat/delete')) {
      const doc = json<{ sessionId?: unknown }>(await readBody(req));
      const sessionId = typeof doc?.sessionId === 'string' ? doc.sessionId : '';
      if (!/^ses_[A-Za-z0-9]+$/.test(sessionId)) {
        send(res, 400, { ok: false, message: 'Not a chat id.' });
        return;
      }
      const action = path === '/chat/delete' ? 'delete' : 'archive';
      const reply = await opencodeSessionAction(action, sessionId);
      if (!reply) {
        send(res, 503, { ok: false, message: 'OpenCode is not reachable. Check that it is running, then try again.' });
        return;
      }
      // A chat someone already deleted is off the board too.
      if (reply.status === 404) {
        send(res, 200, { ok: true, action, gone: true });
        return;
      }
      if (reply.status < 200 || reply.status >= 300) {
        send(res, 502, { ok: false, message: `OpenCode answered ${reply.status}.` });
        return;
      }
      send(res, 200, { ok: true, action });
      return;
    }

    // Rename a chat through OpenCode's v2 session API.
    if (method === 'POST' && path === '/chat/rename') {
      const doc = json<{ sessionId?: unknown; title?: unknown }>(await readBody(req));
      const sessionId = typeof doc?.sessionId === 'string' ? doc.sessionId : '';
      const title = typeof doc?.title === 'string' ? doc.title.trim() : '';
      if (!/^ses_[A-Za-z0-9]+$/.test(sessionId)) {
        send(res, 400, { ok: false, message: 'Not a chat id.' });
        return;
      }
      if (!title) {
        send(res, 400, { ok: false, message: 'Type a title for the chat.' });
        return;
      }
      const reply = await opencodeRequest('PATCH', `/api/session/${encodeURIComponent(sessionId)}`, { title });
      if (!reply) {
        send(res, 503, { ok: false, message: 'OpenCode is not reachable. Check that it is running, then try again.' });
        return;
      }
      if (reply.status === 404) {
        send(res, 404, { ok: false, message: 'The chat is not in OpenCode anymore.' });
        return;
      }
      if (reply.status < 200 || reply.status >= 300) {
        send(res, 502, { ok: false, message: `OpenCode answered ${reply.status}.` });
        return;
      }
      send(res, 200, { ok: true, title });
      return;
    }

    if (method === 'POST' && (path === '/done/archive' || path === '/done/delete')) {
      const doc = json<{ run?: string }>(await readBody(req));
      const runId = typeof doc?.run === 'string' ? doc.run : '';
      const run = [...(state.snapshot?.runs ?? []), ...(state.snapshot?.recent ?? [])].find((r) => r.run === runId);
      // Someone deleted the run already: it is off the board, so the card clears too.
      if (!run || !shownRun(run)) {
        send(res, 200, { ok: true, action: path === '/done/delete' ? 'delete' : 'archive', gone: true });
        return;
      }
      const sessionId = run.session?.open || run.session?.holder || '';
      const action = path === '/done/delete' ? 'delete' : 'archive';
      const reply = await opencodeSessionAction(action, sessionId);
      if (!reply) {
        send(res, 503, { ok: false, message: 'OpenCode is not reachable. Check that it is running, then try again.' });
        return;
      }
      if (reply.status < 200 || reply.status >= 300) {
        send(res, 502, { ok: false, message: `OpenCode answered ${reply.status}.` });
        return;
      }
      send(res, 200, { ok: true, action });
      return;
    }

    if (method === 'POST' && path === '/waits/start') {
      const result = await waitStart(await readBody(req));
      send(res, result.status, result.body);
      return;
    }

    if (method === 'POST' && path === '/waits/check') {
      const result = await waitCheck(await readBody(req));
      send(res, result.status, result.body);
      return;
    }

    if (method === 'POST' && path === '/waits/stop') {
      const result = waitStop(await readBody(req));
      send(res, result.status, result.body);
      return;
    }

    if (method === 'POST' && path === '/repo-preview') {
      const doc = json<{ repo?: string; patch?: unknown }>(await readBody(req));
      if (!doc?.repo || !doc.patch || typeof doc.patch !== 'object') {
        send(res, 400, { ok: false, problems: ['A repository and a change are needed.'] });
        return;
      }
      const res2 = await adlcFetch('POST', '/api/settings/repository/preview', { repo: doc.repo, patch: doc.patch });
      if (!res2) {
        send(res, 503, { ok: false, problems: ['The ADLC dashboard did not answer.'] });
        return;
      }
      send(res, res2.status, res2.body ?? { ok: false, problems: ['Empty answer from the dashboard.'] });
      return;
    }

    if (method === 'POST' && path === '/repo-request') {
      const doc = json<{ repo?: string; patch?: unknown }>(await readBody(req));
      if (!doc?.repo || !doc.patch || typeof doc.patch !== 'object') {
        send(res, 400, { ok: false, message: 'A repository and a change are needed.' });
        return;
      }
      // ADLC checks the change first: only a preview with no problem starts a request.
      const preview = await adlcFetch('POST', '/api/settings/repository/preview', { repo: doc.repo, patch: doc.patch });
      if (!preview || preview.status !== 200) {
        send(res, 502, { ok: false, message: 'The preview did not answer.' });
        return;
      }
      if (preview.body?.ok !== true) {
        send(res, 200, { ok: false, message: 'Fix the problems before you send the request.', problems: preview.body?.problems ?? [] });
        return;
      }
      const requestText = String(preview.body.request ?? '');
      // ADLC starts the request (its own fresh-checkout step, then the chat), and we open that chat.
      const started = await adlcFetch('POST', '/api/action', { action: 'new', runs: [], text: requestText, repo: doc.repo, harness: 'openchamber' });
      if (!started || started.status !== 200) {
        send(res, 502, { ok: false, message: 'ADLC did not accept the request. Retry in a moment.' });
        return;
      }
      const body = started.body ?? {};
      if (body.ok !== true) {
        send(res, 200, { ok: false, message: String(body.message ?? 'ADLC did not start the request.') });
        return;
      }
      const sessionId = parseSessionId(body.open);
      send(res, 200, { ok: true, sessionId, open: body.open ?? null, message: body.message ?? 'Request started.' });
      return;
    }

    if (method === 'GET' && path === '/status') {
      const sessionId = url.searchParams.get('sessionId');
      const question = sessionId ? state.questions[sessionId] ?? null : null;
      send(res, 200, statusView(state.snapshot, sessionId, question));
      return;
    }

    if (method === 'POST' && path === '/status') {
      const doc = json<{ id?: string }>(await readBody(req));
      const sessionId = url.searchParams.get('sessionId');
      const run = runForSession(sessionId);
      const id = String(doc?.id ?? '');
      if (!run || (id !== 'stop' && id !== 'resume')) {
        send(res, 400, { ok: false, message: 'That control does not apply now.' });
        return;
      }
      if (id === 'stop' && !run.canStop) {
        send(res, 409, { message: 'This run cannot stop now.' });
        return;
      }
      if (id === 'resume' && !run.canResume) {
        send(res, 409, { message: 'This run cannot resume now.' });
        return;
      }
      const result = await forwardAction(id, [run.run]);
      if (!result.ok) {
        send(res, 502, { message: String(result.body?.message ?? 'ADLC did not accept the action.') });
        return;
      }
      emitChanged();
      send(res, 200, { ok: true });
      return;
    }

    send(res, 404, { ok: false, error: 'not found' });
  } catch (error) {
    try {
      send(res, 500, { ok: false, error: error instanceof Error ? error.message : 'failed' });
    } catch {
      /* socket gone */
    }
  }
});

server.listen(PORT, '127.0.0.1', () => {
  void (async () => {
    state.settings = await readSettings();
    await startBackend();
    void pollOnce().catch(() => {});
  })();
  const timer = setInterval(() => void pollOnce().catch(() => {}), POLL_MS);
  timer.unref?.();
});

function refreshIdleFrames(): void {
  /* idle changes are driven by pollOnce; frames call frameSeen() on each request */
}
