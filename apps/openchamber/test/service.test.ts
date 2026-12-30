// Runs the built ADLC extension service against a fake OpenChamber callback, a fake ADLC dashboard
// server, and a fake adlc-next binary that prints the serve-mode JSON line.
import { afterAll, beforeAll, describe, expect, test } from 'bun:test';
import { spawn, type ChildProcess } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createServer } from 'node:net';

const root = join(import.meta.dir, '..');
const serviceFile = join(root, 'build/service/main.js');
const TOKEN = 'test-token-' + Math.random().toString(36).slice(2);
const ADLC_TOKEN = 'adlc-test-token';

let callback: ReturnType<typeof Bun.serve>;
let adlc: ReturnType<typeof Bun.serve>;
let opencode: ReturnType<typeof Bun.serve>;
let index: ReturnType<typeof Bun.serve>;
const indexCalls: URLSearchParams[] = [];
let child: ChildProcess;
let base = '';
let dir = '';
const hostCalls: Array<{ method: string; input: any }> = [];
const adlcCalls: Array<{ method: string; path: string; body: any; origin: string | null; auth: string | null }> = [];
const opencodeCalls: Array<{ method: string; path: string; body: any; auth: string | null }> = [];
let snapshot: any;
let feedback: any;
let why: any;
let serviceSpawnedAt = 0;
let firstSnapshotAt: number | null = null;

function freePort(): Promise<number> {
  return new Promise((resolve) => {
    const srv = createServer();
    srv.listen(0, '127.0.0.1', () => {
      const port = (srv.address() as { port: number }).port;
      srv.close(() => resolve(port));
    });
  });
}

async function waitFor<T>(fn: () => T | undefined | false | Promise<T | undefined | false>, timeoutMs = 8000): Promise<T> {
  const started = Date.now();
  for (;;) {
    const v = await fn();
    if (v) return v as T;
    if (Date.now() - started > timeoutMs) throw new Error('timed out waiting');
    await new Promise((r) => setTimeout(r, 60));
  }
}

async function api(method: string, path: string, body?: unknown, auth = true): Promise<{ status: number; body: any }> {
  const res = await fetch(base + path, {
    method,
    headers: { ...(auth ? { authorization: `Bearer ${TOKEN}` } : {}), ...(body !== undefined ? { 'content-type': 'application/json' } : {}) },
    ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
  });
  return { status: res.status, body: await res.json() };
}

const run1 = () => ({
  run: 'run1',
  title: 'Rate-limit the public API',
  request: 'Rate-limit the public API',
  repo: 'billing-api',
  commonDir: '/repos/billing-api',
  branch: 'feat/rate-limit',
  folder: '/wt/rate-limit',
  state: 'working',
  label: 'Working',
  phase: 'P4',
  phaseName: 'P4 Build',
  percent: 60,
  step: { id: 'build', label: 'P4 Build' },
  session: { open: 'ses_run1' },
  canStop: true,
  canResume: false,
  times: { lastEvent: Date.now() - 1000 },
});
const runDone = () => ({
  run: 'runDone',
  title: 'Archive this one',
  repo: 'billing-api',
  commonDir: '/repos/billing-api',
  branch: 'feat/done',
  state: 'done',
  label: 'Done',
  session: { open: 'ses_done' },
  canStop: false,
  canResume: false,
  times: { finished: Date.now() - 1000 },
});
const runClaude = () => ({
  run: 'run3',
  title: 'Claude Code run',
  repo: 'billing-api',
  commonDir: '/repos/billing-api',
  branch: 'issue-2922',
  state: 'stalled',
  label: 'Stalled',
  harness: 'claude-code',
  session: { open: 'd9a52131-bba0-4eeb-8e48-62d529b400e3', holder: 'd9a52131-bba0-4eeb-8e48-62d529b400e3', busy: false },
  canStop: true,
  canResume: false,
  times: { lastEvent: Date.now() - 11 * 3600 * 1000 },
});
const run2 = () => ({
  run: 'run2',
  title: 'Plan the CSV export',
  repo: 'web-app',
  commonDir: '/repos/web-app',
  branch: 'feat/csv-export',
  state: 'waiting',
  label: 'Needs you',
  phase: 'P1',
  phaseName: 'P1 Plan',
  percent: 20,
  session: { open: 'ses_run2' },
  canStop: false,
  canResume: false,
  times: { lastEvent: Date.now() - 5000 },
});

beforeAll(async () => {
  if (!existsSync(serviceFile)) throw new Error('build/service/main.js is missing: run bun run build first');
  dir = mkdtempSync(join(tmpdir(), 'adlc-ext-'));
  callback = Bun.serve({
    port: 0,
    hostname: '127.0.0.1',
    async fetch(req) {
      const body = (await req.json()) as { method: string; input: any };
      hostCalls.push(body);
      if (body.method === 'settings.read') {
        return Response.json({ result: { settings: { 'adlc-path': join(dir, 'adlc-next'), 'alerts-primary': 'true', 'alerts-failed': 'true' } } });
      }
      if (body.method === 'notifications.send') return Response.json({ result: { delivered: true } });
      if (body.method === 'panels.emit') return Response.json({ result: { delivered: true } });
      if (body.method === 'needsConfiguration') return Response.json({ result: { saved: true } });
      if (body.method === 'instructions.set') return Response.json({ result: { saved: true } });
      return Response.json({ error: { code: 'BAD_METHOD', message: body.method } }, { status: 400 });
    },
  });
  opencode = Bun.serve({
    port: 0,
    hostname: '127.0.0.1',
    async fetch(req) {
      const url = new URL(req.url);
      const text = req.method === 'PATCH' || req.method === 'POST' ? await req.text() : '';
      let body: unknown = null;
      try {
        body = text ? JSON.parse(text) : null;
      } catch {
        body = null;
      }
      opencodeCalls.push({ method: req.method, path: url.pathname, body, auth: req.headers.get('authorization') });
      if (req.method === 'GET' && url.pathname === '/api/session/ses_unread') return Response.json({ data: { id: 'ses_unread', time: { idle: 200, viewed: 100 } } });
      if (req.method === 'GET' && url.pathname === '/api/session/ses_seen') return Response.json({ data: { id: 'ses_seen', time: { idle: 200, viewed: 200 } } });
      return Response.json({ data: { id: 'ses_done' } });
    },
  });
  // A stand-in for OpenChamber's message index; the query picks the answer.
  index = Bun.serve({
    port: 0,
    hostname: '127.0.0.1',
    fetch(req) {
      const url = new URL(req.url);
      if (url.pathname !== '/api/openchamber/message-search/sessions') return new Response('no', { status: 404 });
      indexCalls.push(url.searchParams);
      const q = url.searchParams.get('q');
      if (q === 'down') return new Response('busy', { status: 503 });
      if (q === 'ab') return Response.json({ status: 'query-too-short' });
      return Response.json({
        status: 'ok',
        hits: [
          { sessionId: 'ses_hit1', snippet: 'the \uE000login\uE001  page', matchCount: 3 },
          { sessionId: '../x', snippet: 'bad id', matchCount: 1 },
        ],
        next: null,
      });
    },
  });
  mkdirSync(join(dir, '.local', 'state', 'opencode'), { recursive: true });
  writeFileSync(
    join(dir, '.local', 'state', 'opencode', 'service.json'),
    JSON.stringify({ url: `http://127.0.0.1:${opencode.port}`, password: 'test-pass', pid: process.pid }),
  );
  adlc = Bun.serve({
    port: 0,
    hostname: '127.0.0.1',
    async fetch(req) {
      const url = new URL(req.url);
      const text = req.method === 'POST' ? await req.text() : '';
      let parsed: unknown = null;
      try {
        parsed = text ? JSON.parse(text) : null;
      } catch {
        parsed = null;
      }
      if (url.pathname === '/api/snapshot' && firstSnapshotAt === null) firstSnapshotAt = Date.now();
      adlcCalls.push({ method: req.method, path: url.pathname, body: parsed, origin: req.headers.get('origin'), auth: req.headers.get('authorization') });
      if (req.headers.get('authorization') !== `Bearer ${ADLC_TOKEN}`) return Response.json({ error: 'unauthorized' }, { status: 401 });
      if (req.method === 'POST' && req.headers.get('origin') !== new URL(req.url).origin) return Response.json({ error: 'Unknown origin.' }, { status: 403 });
      if (url.pathname === '/api/snapshot') return Response.json(snapshot);
      if (url.pathname === '/api/idle') return Response.json({ ok: true, idle: (parsed as any)?.idle });
      if (url.pathname === '/api/action') {
        const body = parsed as any;
        if (body?.action === 'new') return Response.json({ ok: true, message: 'Started the request.', open: 'openchamber://session/ses_abc?host=local' });
        return Response.json({ ok: true, message: 'Done.' });
      }
      if (url.pathname === '/api/settings/repository/preview') return Response.json({ ok: true, request: 'Update .adlc/config.json in billing-api by merging exactly this change, as a JSON merge patch:', changes: [], problems: [] });
      if (url.pathname === '/api/settings') return Response.json({ ok: true, file: '/x/settings.json', settings: [] });
      if (url.pathname === '/api/replay') return Response.json({ ok: true, run: url.searchParams.get('run'), title: 'Rate-limit the public API', entries: [{ at: 1, kind: 'start', text: 'Run started' }, { at: 2, kind: 'step', step: 'plan', text: 'P1 Plan', durationMs: 60000 }] });
      if (url.pathname === '/api/feedback') return Response.json(feedback);
      if (url.pathname === '/api/why') return Response.json(why);
      return Response.json({ ok: false, error: 'not found' }, { status: 404 });
    },
  });
  snapshot = { ok: true, version: 1, opencodeConnected: true, runs: [run1(), run2(), runClaude()], repos: [{ commonDir: '/repos/billing-api', name: 'billing-api', found: true, temporary: false }], warnings: [] };
  feedback = {
    ok: true,
    pullRequest: { number: 7, url: 'https://github.com/acme/billing-api/pull/7', state: 'open', merged: false, conflict: false, pending: true },
    counts: { ci: 0, review: 0, bot: 0, run: 0, outside: 0 },
    items: [],
    omitted: 0,
    incomplete: [],
  };
  why = {
    ok: true,
    run: 'run1',
    step: { id: 'build', label: 'P4 Build', why: 'The build writes the change.' },
    spec: { path: '.adlc/changes/run1/spec.md', url: 'https://github.com/acme/billing-api/blob/feat/rate-limit/.adlc/changes/run1/spec.md' },
    signals: [{ id: 'behavior-change', from: 'diff', reason: 'Changes the public API.' }],
    addedAfterApproval: [{ signal: 'behavior-change', reason: 'Added after review.' }],
    reapprovals: [],
    rounds: [{ round: 1, items: ['R1'], at: 1 }],
  };

  // A stand-in for `adlc-next dashboard --serve`: prints the one JSON line and waits for input to close.
  const script = `#!/bin/sh\npwd -P > '${join(dir, 'dashboard-cwd')}'\necho '{"url":"http://127.0.0.1:${adlc.port}","token":"${ADLC_TOKEN}"}'\ncat >/dev/null\n`;
  writeFileSync(join(dir, 'adlc-next'), script);
  // A stand-in for \`opencode session export <id>\`: prints the session id it was given.
  mkdirSync(join(dir, 'bin'), { recursive: true });
  writeFileSync(join(dir, 'bin', 'opencode'), `#!/bin/sh\n[ "$1 $2" = "session export" ] || exit 2\nprintf '{"info":{"id":"%s"},"messages":[]}' "$3"\n`);
  chmodSync(join(dir, 'bin', 'opencode'), 0o755);
  // The registered repositories: a gone one first, then a checkout the dashboard can start in.
  mkdirSync(join(dir, 'checkout', '.git'), { recursive: true });
  mkdirSync(join(dir, '.local', 'state', 'adlc'), { recursive: true });
  writeFileSync(
    join(dir, '.local', 'state', 'adlc', 'repos.json'),
    JSON.stringify({ repos: [join(dir, 'gone', '.git'), join(dir, 'checkout', '.git')] }),
  );
  chmodSync(join(dir, 'adlc-next'), 0o755);

  const port = await freePort();
  base = `http://127.0.0.1:${port}`;
  serviceSpawnedAt = Date.now();
  child = spawn(process.execPath, [serviceFile], {
    env: {
      PATH: `${join(dir, 'bin')}:${process.env.PATH ?? ''}`,
      HOME: dir,
      OPENCHAMBER_SERVICE_PORT: String(port),
      OPENCHAMBER_SERVICE_TOKEN: TOKEN,
      OPENCHAMBER_SERVICE_DATA_DIR: join(dir, 'data'),
      OPENCHAMBER_HOST_CALLBACK_URL: `http://127.0.0.1:${callback.port}`,
      OPENCHAMBER_DESKTOP_PORT: String(index.port),
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  for (let i = 0; i < 60; i++) {
    try {
      const r = await api('GET', '/health');
      if (r.status === 200) break;
    } catch {
      /* not yet */
    }
    await new Promise((r) => setTimeout(r, 50));
  }
  // Wait until the fake adlc-next was started, the snapshot is in, and the branch note was set.
  await waitFor(() => hostCalls.some((c) => c.method === 'instructions.set' && c.input?.directory === '/wt/rate-limit'), 10000);
});

afterAll(() => {
  child?.kill('SIGTERM');
  callback?.stop(true);
  adlc?.stop(true);
  opencode?.stop(true);
  index?.stop(true);
  if (dir) rmSync(dir, { recursive: true, force: true });
});

describe('ADLC extension service', () => {
  test('auth is required on every route, including health', async () => {
    expect((await api('GET', '/health', undefined, false)).status).toBe(401);
    expect((await api('GET', '/snapshot', undefined, false)).status).toBe(401);
    expect((await api('POST', '/action', { action: 'stop', runs: ['run1'] }, false)).status).toBe(401);
    expect((await api('GET', '/health')).body).toEqual({ ok: true });
  });

  test('the service spawns the dashboard and polls its snapshot without sidebar marks', async () => {
    const snap = await api('GET', '/snapshot');
    expect(snap.body.connected).toBe(true);
    // Claude Code runs are outside this extension: their chats cannot open in OpenChamber.
    expect(snap.body.snapshot.runs.map((r: any) => r.run)).toEqual(['run1', 'run2']);
    expect(hostCalls.some((c) => c.method === 'marks.set')).toBe(false);
    // ADLC calls carry the token and the Origin header its POST rules require.
    expect(adlcCalls.some((c) => c.path === '/api/snapshot' && c.auth === `Bearer ${ADLC_TOKEN}`)).toBe(true);
  });

  test('the first snapshot is polled at startup without waiting for the 3s timer', () => {
    expect(firstSnapshotAt).not.toBeNull();
    expect(firstSnapshotAt! - serviceSpawnedAt).toBeLessThan(2800);
  });

  test('Work Status rows come from the snapshot and Stop stops the run', async () => {
    const view = await api('GET', '/status?sessionId=ses_run1');
    expect(view.status).toBe(200);
    expect(view.body.summary).toBe('Working P4 · 60%');
    const rows = view.body.rows as any[];
    expect(rows.find((r) => r.id === 'phase').content).toEqual({ kind: 'bar', value: 60, tone: 'info' });
    const actions = rows.find((r) => r.id === 'actions').actions;
    expect(actions[0]).toMatchObject({ kind: 'button', id: 'stop', label: 'Stop', variant: 'destructive', confirm: 'Stop this run?' });
    const stopped = await api('POST', '/status?sessionId=ses_run1', { id: 'stop' });
    expect(stopped.status).toBe(200);
    const call = adlcCalls.find((c) => c.path === '/api/action' && c.body?.action === 'stop');
    expect(call?.body).toEqual({ action: 'stop', runs: ['run1'] });
    expect(call?.origin).toBe(`http://127.0.0.1:${adlc.port}`);
    // A control that does not apply is refused.
    expect((await api('POST', '/status?sessionId=ses_run1', { id: 'resume' })).status).toBe(409);
    expect((await api('POST', '/status?sessionId=ses_none', { id: 'stop' })).status).toBe(400);
    const none = await api('GET', '/status?sessionId=ses_none');
    expect(none.body.rows[0]).toMatchObject({ kind: 'note', text: 'No ADLC run for this chat.' });
  });

  test('a question-asked event shows on the status row and snapshot', async () => {
    const ev = {
      v: 1,
      requestId: 'req_1',
      event: { id: 'evt_1', type: 'question-asked', at: Date.now(), session: { id: 'ses_run2', parentId: null }, project: { directory: '/repos/web-app' }, linked: [], question: { kind: 'form', id: 'frm_1' } },
      content: { type: 'question-asked', sessionTitle: 'Plan the CSV export', ask: { kind: 'form', id: 'frm_1', title: 'Approve the plan?', fields: [{ key: 'choice', type: 'string', title: 'Pick', description: null, required: true, options: [{ value: 'yes', label: 'Approve' }, { value: 'no', label: 'Changes' }] }] } },
    };
    const ack = await api('POST', '/session-events', ev);
    expect(ack.body).toEqual({ ok: true });
    const view = await waitFor(async () => {
      const r = await api('GET', '/status?sessionId=ses_run2');
      const rows = r.body.rows as any[];
      return rows.some((x) => x.id === 'question') ? r.body : undefined;
    });
    expect(view.summary).toBe('Needs you P1 · 20%');
    expect(view.rows.find((r: any) => r.id === 'question').content.text).toBe('Approve the plan?');
    const snap = await api('GET', '/snapshot');
    expect(snap.body.questions.ses_run2.formId).toBe('frm_1');
  });

  test('actions are allowlisted: stop and resume only', async () => {
    const refused = await api('POST', '/action', { action: 'open', runs: ['run1'] });
    expect(refused.status).toBe(400);
    expect(refused.body.ok).toBe(false);
    expect(adlcCalls.some((c) => c.path === '/api/action' && c.body?.action === 'open')).toBe(false);
    const ok = await api('POST', '/action', { action: 'stop', runs: ['run1'] });
    expect(ok.status).toBe(200);
    expect(ok.body.ok).toBe(true);
  });

  test('the dashboard starts in the checkout of a registered repository, so it can read git', () => {
    expect(readFileSync(join(dir, 'dashboard-cwd'), 'utf8').trim()).toBe(realpathSync(join(dir, 'checkout')));
  });

  test('Export JSON writes opencode session export to a file, and refuses what is not a session id', async () => {
    const res = await api('POST', '/export-session', { sessionId: 'ses_abc123' });
    expect(res.status).toBe(200);
    expect(res.body.ok).toBe(true);
    expect(res.body.path.startsWith(join(dir, 'opencode-session-ses_abc123-'))).toBe(true);
    expect(JSON.parse(readFileSync(res.body.path, 'utf8'))).toEqual({ info: { id: 'ses_abc123' }, messages: [] });
    const refused = await api('POST', '/export-session', { sessionId: '--help' });
    expect(refused.status).toBe(400);
  });

  test('Export replay writes the replay JSON to a file, and refuses a missing run id', async () => {
    const res = await api('POST', '/export-replay', { run: 'run1' });
    expect(res.status).toBe(200);
    expect(res.body.ok).toBe(true);
    expect(res.body.path.startsWith(join(dir, 'adlc-replay-run1-'))).toBe(true);
    expect(JSON.parse(readFileSync(res.body.path, 'utf8'))).toEqual({
      ok: true,
      run: 'run1',
      title: 'Rate-limit the public API',
      entries: [
        { at: 1, kind: 'start', text: 'Run started' },
        { at: 2, kind: 'step', step: 'plan', text: 'P1 Plan', durationMs: 60000 },
      ],
    });
    expect((await api('POST', '/export-replay', {})).status).toBe(400);
    expect((await api('POST', '/export-replay', { run: '  ' })).status).toBe(400);
  });

  test('project folders map to their repository and say whether ADLC is set up', async () => {
    const projects = join(dir, 'projects');
    const withAdlc = join(projects, 'with-adlc');
    const plain = join(projects, 'plain');
    const linked = join(projects, 'linked');
    mkdirSync(join(withAdlc, '.git', 'worktrees', 'linked'), { recursive: true });
    mkdirSync(join(withAdlc, '.adlc'), { recursive: true });
    writeFileSync(join(withAdlc, '.adlc', 'config.json'), '{}');
    mkdirSync(join(withAdlc, 'src'), { recursive: true });
    mkdirSync(join(plain, '.git'), { recursive: true });
    mkdirSync(join(linked, '.adlc'), { recursive: true });
    writeFileSync(join(linked, '.adlc', 'config.json'), '{}');
    writeFileSync(join(linked, '.git'), `gitdir: ${join(withAdlc, '.git', 'worktrees', 'linked')}\n`);
    writeFileSync(join(withAdlc, '.git', 'worktrees', 'linked', 'commondir'), '../..\n');
    const res = await api('POST', '/project-repos', { directories: [join(withAdlc, 'src'), plain, linked, join(projects, 'none'), 'relative'] });
    expect(res.status).toBe(200);
    const common = realpathSync(join(withAdlc, '.git'));
    expect(res.body.projects).toEqual([
      { directory: join(withAdlc, 'src'), commonDir: common, adlc: true },
      { directory: plain, commonDir: realpathSync(join(plain, '.git')), adlc: false },
      { directory: linked, commonDir: common, adlc: true },
      { directory: join(projects, 'none'), commonDir: null, adlc: false },
    ]);
  });

  test('a repository request previews first and starts through ADLC new, opening the chat it returns', async () => {
    const preview = await api('POST', '/repo-preview', { repo: '/repos/billing-api', patch: { gate: { mode: 'enforce' } } });
    expect(preview.body.ok).toBe(true);
    const started = await api('POST', '/repo-request', { repo: '/repos/billing-api', patch: { gate: { mode: 'enforce' } } });
    expect(started.status).toBe(200);
    expect(started.body).toMatchObject({ ok: true, sessionId: 'ses_abc' });
    const call = adlcCalls.filter((c) => c.path === '/api/action' && c.body?.action === 'new').pop();
    expect(call?.body.harness).toBe('openchamber');
    expect(call?.body.repo).toBe('/repos/billing-api');
    expect(String(call?.body.text)).toContain('Update .adlc/config.json');
    expect(call?.body.runs).toEqual([]);
  });

  test('an open run leaves a branch note in its folder, removed when the run finishes', async () => {
    const notes = () =>
      hostCalls.filter((c) => c.method === 'instructions.set').map((c) => c.input);
    await waitFor(() => notes().some((n) => n.directory === '/wt/rate-limit' && String(n.text).includes('ADLC run run1')));
    const note = notes().find((n) => n.directory === '/wt/rate-limit' && String(n.text).includes('ADLC run run1'));
    expect(String(note.text)).toContain('owns this folder');
    expect(note.text.length).toBeLessThanOrEqual(4096);
    // A run that has no folder (missing) leaves no note; a finished run's note is cleared.
    snapshot = { ...snapshot, version: 3, runs: [{ ...run1(), status: 'finished', state: 'done', label: 'Done' }, run2()] };
    await waitFor(() => notes().some((n) => n.directory === '/wt/rate-limit' && n.text === ''), 9000);
  }, 20000);

  test('replay is proxied to the dashboard and carries the run timeline', async () => {
    const r = await api('GET', '/replay?run=run1');
    expect(r.status).toBe(200);
    expect(r.body.ok).toBe(true);
    expect(r.body.entries.map((e: any) => e.kind)).toEqual(['start', 'step']);
    const call = adlcCalls.filter((c) => c.path === '/api/replay').pop();
    expect(call?.auth).toBe(`Bearer ${ADLC_TOKEN}`);
  });

  test('why is proxied to the dashboard', async () => {
    const whyReply = await api('GET', '/why?run=run1');
    expect(whyReply.status).toBe(200);
    expect(whyReply.body.step.why).toBe('The build writes the change.');
    expect(whyReply.body.spec.path).toBe('.adlc/changes/run1/spec.md');
    expect(whyReply.body.signals[0]).toEqual({ id: 'behavior-change', from: 'diff', reason: 'Changes the public API.' });
    expect(whyReply.body.rounds[0].items).toEqual(['R1']);
    const call = adlcCalls.filter((c) => c.path === '/api/why').pop();
    expect(call?.auth).toBe(`Bearer ${ADLC_TOKEN}`);
  });

  test('the pr-feedback wait fires once checks settle, a conflict appears or new feedback arrives', async () => {
    const start = await api('POST', '/waits/start', {
      v: 1,
      requestId: 'req-start-1',
      wait: { id: 'w1', type: 'pr-feedback', args: { run: 'run1' }, session: { id: 'ses_run1', directory: null } },
    });
    expect(start.status).toBe(200);
    expect(start.body.ok).toBe(true);
    expect(start.body.state).toMatchObject({ pending: true, conflict: false, seen: [] });
    expect(start.body.label).toContain('Run run1');

    const check = (id: string, state: unknown) =>
      api('POST', '/waits/check', { v: 1, requestId: 'req-check-1', waits: [{ id, type: 'pr-feedback', args: { run: 'run1' }, state }] });

    const still = await check('w1', start.body.state);
    expect(still.body.results[0]).toMatchObject({ id: 'w1', fired: false, state: { pending: true } });

    feedback = {
      ok: true,
      pullRequest: { number: 7, url: 'https://github.com/acme/billing-api/pull/7', state: 'open', merged: false, conflict: false, pending: false },
      counts: { ci: 1, review: 0, bot: 0, run: 0, outside: 0 },
      items: [{ id: 'check-31', group: 'ci', kind: 'check', name: 'rust', conclusion: 'failure', excerpt: 'Expected 1, got 2' }],
      omitted: 0,
      incomplete: [],
    };
    const settled = await check('w1', start.body.state);
    expect(settled.body.results[0].fired).toBe(true);
    expect(settled.body.results[0].summary).toContain('ADLC run run1: PR #7');
    expect(settled.body.results[0].summary).toContain('checks settled');
    expect(settled.body.results[0].summary).toContain('rust');
    expect(settled.body.results[0].summary).toContain('Expected 1, got 2');
    expect(settled.body.results[0].summary.length).toBeLessThanOrEqual(2000);

    feedback = { ...feedback, pullRequest: { ...feedback.pullRequest, conflict: false, pending: true }, items: [] };
    const restarted = await api('POST', '/waits/start', {
      v: 1,
      requestId: 'req-start-2',
      wait: { id: 'w2', type: 'pr-feedback', args: { run: 'run1' }, session: { id: 'ses_run1', directory: null } },
    });
    feedback = { ...feedback, pullRequest: { ...feedback.pullRequest, conflict: true } };
    const conflict = await check('w2', restarted.body.state);
    expect(conflict.body.results[0].fired).toBe(true);
    expect(conflict.body.results[0].summary).toContain('merge conflict');

    feedback = {
      ok: true,
      pullRequest: { number: 7, url: 'https://github.com/acme/billing-api/pull/7', state: 'open', merged: false, conflict: false, pending: true },
      counts: { ci: 0, review: 1, bot: 0, run: 0, outside: 0 },
      items: [{ id: 'review-comment-61', group: 'review', kind: 'review-comment', author: 'reader', path: 'src/lib.rs', line: 3, text: 'This branch is never taken.' }],
      omitted: 0,
      incomplete: [],
    };
    const commentStart = await api('POST', '/waits/start', {
      v: 1,
      requestId: 'req-start-3',
      wait: { id: 'w3', type: 'pr-feedback', args: { run: 'run1' }, session: { id: 'ses_run1', directory: null } },
    });
    feedback = { ...feedback, items: [...feedback.items, { id: 'comment-71', group: 'bot', kind: 'comment', author: 'scanner[bot]', text: 'One finding.' }] };
    const comment = await check('w3', commentStart.body.state);
    expect(comment.body.results[0].fired).toBe(true);
    expect(comment.body.results[0].summary).toContain('1 new feedback item');
    expect(comment.body.results[0].summary).toContain('scanner[bot]');

    feedback = { ok: false, refusal: { code: 'no-pull-request', message: 'Run run1 has no checked pull request.' } };
    const late = await api('POST', '/waits/start', {
      v: 1,
      requestId: 'req-start-4',
      wait: { id: 'w4', type: 'pr-feedback', args: { run: 'run1' }, session: { id: 'ses_run1', directory: null } },
    });
    expect(late.body.ok).toBe(true);
    const waiting = await check('w4', late.body.state);
    expect(waiting.body.results[0].fired).toBe(false);
    const unknown = await api('POST', '/waits/start', {
      v: 1,
      requestId: 'req-start-5',
      wait: { id: 'w5', type: 'pr-feedback', args: { run: 'run404' }, session: { id: 'ses_run1', directory: null } },
    });
    expect(unknown.body.ok).toBe(false);
    expect(unknown.body.error).toContain('No ADLC run run404');
    const malformed = await api('POST', '/waits/check', { v: 1, waits: 'nope' });
    expect(malformed.status).toBe(400);
  });

  const waitOnlyForWork: Array<[string, any, 'quiet' | 'wake' | 'complete' | 'reset', Record<string, any>?, string[]?]> = [
    [
      'settled checks with nothing new stay quiet',
      {
        ok: true,
        pullRequest: { number: 7, url: 'https://github.com/acme/billing-api/pull/7', state: 'open', merged: false, conflict: false, pending: false },
        counts: { ci: 0, review: 0, bot: 0, run: 0, outside: 0 },
        items: [],
        omitted: 0,
        incomplete: [],
      },
      'quiet',
      undefined,
      undefined,
    ],
    [
      'settled checks with a failing check wake',
      {
        ok: true,
        pullRequest: { number: 7, url: 'https://github.com/acme/billing-api/pull/7', state: 'open', merged: false, conflict: false, pending: false },
        counts: { ci: 1, review: 0, bot: 0, run: 0, outside: 0 },
        items: [{ id: 'check-31', group: 'ci', kind: 'check', name: 'rust', conclusion: 'failure', excerpt: 'Expected 1, got 2' }],
        omitted: 0,
        incomplete: [],
      },
      'wake',
      undefined,
      ['checks settled', 'rust'],
    ],
    [
      'a merged pull request ends the wait',
      {
        ok: true,
        pullRequest: { number: 7, url: 'https://github.com/acme/billing-api/pull/7', state: 'open', merged: true, conflict: false, pending: true },
        counts: { ci: 0, review: 0, bot: 0, run: 0, outside: 0 },
        items: [],
        omitted: 0,
        incomplete: [],
      },
      'complete',
      undefined,
      undefined,
    ],
    [
      'a closed pull request ends the wait',
      {
        ok: true,
        pullRequest: { number: 7, url: 'https://github.com/acme/billing-api/pull/7', state: 'closed', merged: false, conflict: false, pending: true },
        counts: { ci: 0, review: 0, bot: 0, run: 0, outside: 0 },
        items: [],
        omitted: 0,
        incomplete: [],
      },
      'complete',
      undefined,
      undefined,
    ],
    [
      'a quiet pull request ends 15 minutes after the last commit',
      {
        ok: true,
        pullRequest: { number: 7, url: 'https://github.com/acme/billing-api/pull/7', state: 'open', merged: false, conflict: false, pending: false },
        counts: { ci: 0, review: 0, bot: 0, run: 0, outside: 0 },
        items: [],
        omitted: 0,
        incomplete: [],
      },
      'complete',
      { since: Date.now() - 16 * 60 * 1000 },
      undefined,
    ],
    [
      'a new commit restarts the 15 minutes',
      {
        ok: true,
        pullRequest: { number: 7, url: 'https://github.com/acme/billing-api/pull/7', state: 'open', merged: false, conflict: false, pending: false, headSha: 'bbb' },
        counts: { ci: 0, review: 0, bot: 0, run: 0, outside: 0 },
        items: [],
        omitted: 0,
        incomplete: [],
      },
      'reset',
      { since: Date.now() - 16 * 60 * 1000, head: 'aaa' },
      undefined,
    ],
    [
      'pending checks do not extend the 15 minutes',
      {
        ok: true,
        pullRequest: { number: 7, url: 'https://github.com/acme/billing-api/pull/7', state: 'open', merged: false, conflict: false, pending: true },
        counts: { ci: 0, review: 0, bot: 0, run: 0, outside: 0 },
        items: [],
        omitted: 0,
        incomplete: [],
      },
      'complete',
      { since: Date.now() - 16 * 60 * 1000 },
      undefined,
    ],
    [
      'fresh feedback after 15 minutes still wakes',
      {
        ok: true,
        pullRequest: { number: 7, url: 'https://github.com/acme/billing-api/pull/7', state: 'open', merged: false, conflict: false, pending: false },
        counts: { ci: 1, review: 0, bot: 0, run: 0, outside: 0 },
        items: [{ id: 'check-88', group: 'ci', kind: 'check', name: 'lint', conclusion: 'failure', excerpt: 'Style error' }],
        omitted: 0,
        incomplete: [],
      },
      'wake',
      { since: Date.now() - 16 * 60 * 1000 },
      ['1 new feedback item'],
    ],
  ];
  test.each(waitOnlyForWork)('the pr-feedback wait wakes only for work: %s', async (_name, nextFeedback, kind, statePatch, summaryContains) => {
    feedback = {
      ok: true,
      pullRequest: { number: 7, url: 'https://github.com/acme/billing-api/pull/7', state: 'open', merged: false, conflict: false, pending: true },
      counts: { ci: 0, review: 0, bot: 0, run: 0, outside: 0 },
      items: [],
      omitted: 0,
      incomplete: [],
    };
    const start = await api('POST', '/waits/start', {
      v: 1,
      requestId: `req-work-start-${kind}-${_name}`,
      wait: { id: 'w-work', type: 'pr-feedback', args: { run: 'run1' }, session: { id: 'ses_run1', directory: null } },
    });
    expect(start.body.ok).toBe(true);
    expect(start.body.state).toMatchObject({ pending: true, conflict: false, seen: [] });
    feedback = nextFeedback;
    const checkedAt = Date.now();
    const checked = await api('POST', '/waits/check', {
      v: 1,
      requestId: `req-work-check-${kind}-${_name}`,
      waits: [{ id: 'w-work', type: 'pr-feedback', args: { run: 'run1' }, state: { ...start.body.state, ...statePatch } }],
    });
    const result = checked.body.results[0];
    if (kind === 'quiet') {
      expect(result).toMatchObject({ id: 'w-work', fired: false, state: { pending: false } });
      expect(result.summary).toBeUndefined();
      expect(result.complete).toBeUndefined();
    } else if (kind === 'wake') {
      expect(result.fired).toBe(true);
      expect(result.complete).toBeUndefined();
      for (const part of summaryContains ?? []) expect(result.summary).toContain(part);
    } else if (kind === 'reset') {
      expect(result.fired).toBe(false);
      expect(result.summary).toBeUndefined();
      expect(result.complete).toBeUndefined();
      expect(result.state).toMatchObject({ pending: false, head: 'bbb' });
      expect(typeof result.state.since).toBe('number');
      expect(result.state.since).toBeGreaterThan(checkedAt - 1000);
    } else {
      expect(result).toEqual({ id: 'w-work', complete: true });
      expect(result.fired).toBeUndefined();
    }
  });

  test('the child-run wait wakes when the child run finishes or fails', async () => {
    snapshot = { ...snapshot, version: 11, runs: [run1(), { ...run2(), run: 'child1', state: 'working', label: 'Working' }] };
    await waitFor(async () => {
      const r = await api('GET', '/snapshot');
      return r.body.snapshot?.runs?.some((x: any) => x.run === 'child1');
    }, 9000);
    const start = await api('POST', '/waits/start', {
      v: 1,
      requestId: 'req-child-1',
      wait: { id: 'c1', type: 'child-run', args: { run: 'child1' }, session: { id: 'ses_leader', directory: null } },
    });
    expect(start.body.ok).toBe(true);
    expect(start.body.state).toMatchObject({ state: 'working' });
    const check = (state: unknown) =>
      api('POST', '/waits/check', { v: 1, requestId: 'req-child-check', waits: [{ id: 'c1', type: 'child-run', args: { run: 'child1' }, state }] });
    expect((await check(start.body.state)).body.results[0].fired).toBe(false);
    snapshot = { ...snapshot, version: 12, runs: [run1(), { ...run2(), run: 'child1', state: 'failed', label: 'Failed', title: 'Plan the CSV export' }] };
    const fired = await waitFor(async () => {
      const r = await check(start.body.state);
      return r.body.results[0].fired ? r.body.results[0] : undefined;
    }, 9000);
    expect(fired.summary).toContain('ADLC child run child1 is now failed');
    expect(fired.summary).toContain('Plan the CSV export');
    const stopped = await api('POST', '/waits/stop', { v: 1, requestId: 'req-stop', wait: { id: 'c1', type: 'child-run', args: { run: 'child1' }, state: start.body.state } });
    expect(stopped.status).toBe(200);
  }, 20000);

  test('a Done run archives its chat, and delete removes it, through the OpenCode v2 session API', async () => {
    snapshot = { ...snapshot, version: 20, runs: [run1(), run2(), runDone()] };
    await waitFor(async () => {
      const r = await api('GET', '/snapshot');
      return r.body.snapshot?.runs?.some((x: any) => x.run === 'runDone');
    }, 9000);
    const archived = await api('POST', '/done/archive', { run: 'runDone' });
    expect(archived.status).toBe(200);
    expect(archived.body).toEqual({ ok: true, action: 'archive' });
    const patch = opencodeCalls.find((c) => c.method === 'PATCH' && c.path === '/api/session/ses_done');
    expect(patch?.body).toEqual({ archived: true });
    expect(patch?.auth).toBe('Basic ' + Buffer.from('opencode:test-pass').toString('base64'));
    const deleted = await api('POST', '/done/delete', { run: 'runDone' });
    expect(deleted.status).toBe(200);
    expect(opencodeCalls.some((c) => c.method === 'DELETE' && c.path === '/api/session/ses_done')).toBe(true);
    // A plain chat archives and deletes through the same API; a bad id is refused.
    expect((await api('POST', '/chat/archive', { sessionId: 'ses_chat1' })).body).toEqual({ ok: true, action: 'archive' });
    expect(opencodeCalls.find((c) => c.method === 'PATCH' && c.path === '/api/session/ses_chat1')?.body).toEqual({ archived: true });
    expect((await api('POST', '/chat/delete', { sessionId: 'ses_chat1' })).status).toBe(200);
    expect(opencodeCalls.some((c) => c.method === 'DELETE' && c.path === '/api/session/ses_chat1')).toBe(true);
    expect((await api('POST', '/chat/archive', { sessionId: '../x' })).status).toBe(400);
    // A chat rename trims the title and writes it through the same session API.
    const renamed = await api('POST', '/chat/rename', { sessionId: 'ses_chat1', title: '  New title  ' });
    expect(renamed.body).toEqual({ ok: true, title: 'New title' });
    expect(opencodeCalls.find((c) => c.method === 'PATCH' && c.path === '/api/session/ses_chat1' && c.body?.title)?.body).toEqual({ title: 'New title' });
    expect((await api('POST', '/chat/rename', { sessionId: 'ses_chat1', title: '   ' })).status).toBe(400);
    expect((await api('POST', '/chat/rename', { sessionId: '../x', title: 'x' })).status).toBe(400);
    // Mark read records a view at the last idle time, and only for a chat with an unseen turn.
    const readReply = await api('POST', '/chat/read', { sessionIds: ['ses_unread', 'ses_seen'] });
    expect(readReply.body).toEqual({ ok: true, read: 2, failed: 0 });
    expect(opencodeCalls.filter((c) => c.method === 'POST' && c.path.endsWith('/view')).map((c) => [c.path, c.body])).toEqual([['/api/session/ses_unread/view', { idle: 200 }]]);
    expect((await api('POST', '/chat/read', { sessionIds: ['../x'] })).status).toBe(400);
    // A run that still works archives its chat too.
    expect((await api('POST', '/done/archive', { run: 'run1' })).status).not.toBe(409);
    // A run that is already gone clears the card instead of refusing.
    const gone = await api('POST', '/done/delete', { run: 'missing' });
    expect(gone.status).toBe(200);
    expect(gone.body).toMatchObject({ ok: true, gone: true });
  });

  for (const [name, q, want] of [
    ['matches come from active chats, with plain snippets and bad ids dropped', 'login', { available: true, hits: [{ sessionId: 'ses_hit1', snippet: 'the login page', matchCount: 3 }] }],
    ['a query the index finds too short has no hits', 'ab', { available: true, hits: [] }],
    ['an index that does not answer is unavailable', 'down', { available: false, hits: [] }],
    ['an empty query asks nothing', '', { available: true, hits: [] }],
  ] as const) {
    test(`transcript search: ${name}`, async () => {
      const before = indexCalls.length;
      expect((await api('GET', `/search?q=${encodeURIComponent(q)}`)).body).toEqual({ ok: true, query: q, ...want });
      const asked = indexCalls.slice(before);
      expect(asked.length).toBe(q ? 1 : 0);
      if (q) expect([asked[0]!.get('lifecycle'), asked[0]!.get('limit')]).toEqual(['active', '100']);
    });
  }

  test('a failed run sends one alert, not one per poll', async () => {
    snapshot = { ...snapshot, version: 2, runs: [{ ...run1(), state: 'failed', label: 'Failed' }, run2()] };
    const alert = await waitFor(() => hostCalls.find((c) => c.method === 'notifications.send' && c.input?.tag === 'run:run1'), 9000);
    expect(alert.input.title).toBe('ADLC run failed: Rate-limit the public API');
    const count = hostCalls.filter((c) => c.method === 'notifications.send' && c.input?.tag === 'run:run1').length;
    await new Promise((r) => setTimeout(r, 3600));
    expect(hostCalls.filter((c) => c.method === 'notifications.send' && c.input?.tag === 'run:run1').length).toBe(count);
  }, 20000);
});
