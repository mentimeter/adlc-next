// Pure mapping from ADLC runs to kit cards and columns.
import { describe, expect, test } from 'bun:test';
import { badgeOf, boardScopeOf, buildSections, chatModel, chatSessionOf, columnOf, defaultView, mappedState, matchesSetting, newestRunPerChat, pickChatRun, REPO_COLORS, repoColorFor, repoColorMap, repoPatchFrom, repoSettingGroups, runModel, runReason, runTitle, settingPreview, sortBoardModels, specChipOf, templateProblem, titleMoments, treeActivity } from '../src/shared/model.ts';
import type { AdlcRun } from '../src/shared/model.ts';
import { renderCardView } from '../src/shared/card-view.ts';

const NOW = 1_800_000_000_000;
const base = { run: 'r', title: 'A run', request: 'Do the thing', repo: 'billing-api', commonDir: '/repos/billing-api', branch: 'feat/x', state: 'working', label: 'Working', percent: 50, session: { open: 'ses_open' } } as AdlcRun;

describe('ADLC state mapping', () => {
  test('each ADLC state maps to a state, icon and tone', () => {
    expect(mappedState({ state: 'waiting' })).toMatchObject({ state: 'needs', info: { label: 'Needs you', icon: 'question-line', tone: 'warning' } });
    expect(mappedState({ state: 'failed' }).info).toMatchObject({ icon: 'error-warning-line', tone: 'error' });
    expect(mappedState({ state: 'stalled' }).info).toMatchObject({ icon: 'time-line', tone: 'warning' });
    expect(mappedState({ state: 'working' }).info).toMatchObject({ label: 'Working', icon: 'loader-4-line', tone: 'info' });
    expect(mappedState({ state: 'starting' }).state).toBe('working');
    expect(mappedState({ state: 'stopped' }).info).toMatchObject({ icon: 'stop-circle-line', tone: 'muted' });
    expect(mappedState({ state: 'done' }).info).toMatchObject({ icon: 'checkbox-circle-line', tone: 'success' });
    expect(mappedState({ state: 'abandoned' }).info).toMatchObject({ icon: 'archive-line', tone: 'muted' });
  });
  test('title falls back to the request, then the run id', () => {
    expect(runTitle({ run: 'r', title: 'T', request: 'R' })).toBe('T');
    expect(runTitle({ run: 'r', title: null, request: 'R' })).toBe('R');
    expect(runTitle({ run: 'r', title: '', request: '' })).toBe('r');
  });
});

describe('runModel', () => {
  test('a working run has no progress bar and shows what the agent does', () => {
    const m = runModel({ ...base, phaseName: 'P4 Build', runTime: '34m', inStep: '12m', step: { id: 'build', label: 'P4 Build' }, steps: ['plan', 'build', 'review'], canStop: true }, null, NOW);
    expect(m.state).toBe('working');
    expect(m.contextPct).toBeUndefined();
    expect(m.live).toBeUndefined();
    expect(m.actions).toBeUndefined();
    expect(m.archive).toBeUndefined();
    expect(m.reason).toBe('Writing code');
    expect(m.reasonTone).toBe('default');
    expect(m.meta).toBe('billing-api · 34m');
    expect(m.bottom).toMatchObject({ kind: 'run', phase: 'Build', time: '12m', timeTone: null });
    expect(m.targetId).toBe('ses_open');
    expect(m.mainAction).toBeUndefined();
  });
  test('a waiting run: warning tone, the question as the reason and an amber time', () => {
    const m = runModel({ ...base, state: 'waiting', label: 'Needs you', step: { id: 'plan' }, inStep: '12m', questions: [{ text: 'Approve the plan?' }], canStop: true }, null, NOW);
    expect(m.state).toBe('needs');
    expect(m.icon).toBe('question-line');
    expect(m.reason).toBe('Approve the plan?');
    expect(m.reasonTone).toBe('warning');
    expect(m.mainAction).toBeUndefined();
    expect(m.contextPct).toBeUndefined();
    expect(m.bottom).toMatchObject({ kind: 'run', phase: 'Plan', time: '12m', timeTone: 'amber' });
    expect(runModel({ ...base, state: 'waiting' }, null, NOW).reason).toBe('Waiting for you');
  });
  test('the run question text beats the open form title', () => {
    expect(runModel({ ...base, state: 'waiting', questions: [{ text: 'old' }] }, 'Which columns?', NOW).reason).toBe('old');
    expect(runModel({ ...base, state: 'waiting' }, 'Which columns?', NOW).reason).toBe('Which columns?');
  });
  test('failed and stalled runs are red or amber with the state rail tone', () => {
    const failed = runModel({ ...base, state: 'failed', phaseName: 'P3 Check', step: { id: 'test-first' }, inStep: '3m' }, null, NOW);
    expect(failed.tone).toBe('error');
    expect(failed.reasonTone).toBe('error');
    expect(failed.icon).toBe('error-warning-line');
    expect(failed.contextPct).toBeUndefined();
    expect(failed.bottom).toMatchObject({ kind: 'run', phase: 'Test', time: '3m' });
    if (failed.bottom.kind !== 'run') throw new Error('expected a run bottom row');
    expect(failed.bottom.rail.tone).toBe('error');
    const stalled = runModel({ ...base, state: 'stalled', step: { id: 'build' } }, null, NOW);
    expect(stalled.tone).toBe('warning');
    expect(stalled.icon).toBe('time-line');
    if (stalled.bottom.kind !== 'run') throw new Error('expected a run bottom row');
    expect(stalled.bottom.rail.tone).toBe('muted');
    expect(failed.contextPct).toBeUndefined();
    expect(columnOf(stalled)).toBe('failed');
    expect(columnOf(failed)).toBe('failed');
  });
  test('a stopped run keeps its phase and leaves the reason empty', () => {
    const m = runModel({ ...base, state: 'stopped', label: 'Stopped', phaseName: 'P4 Build', step: { id: 'build' }, inStep: '8m', percent: 40, canStop: false, canResume: true }, null, NOW);
    expect(m.reason).toBe('');
    expect(m.reasonTone).toBe('muted');
    expect(m.contextPct).toBeUndefined();
    expect(m.actions).toBeUndefined();
    expect(m.bottom).toMatchObject({ kind: 'run', phase: 'Build', time: '8m', timeTone: null });
    const unlabelled = runModel({ ...base, state: 'stopped', label: 'Stopped', percent: 25, phaseName: null, step: null }, null, NOW);
    expect(unlabelled.bottom).toMatchObject({ kind: 'run', phase: 'Start' });
  });
  test('a done run shows Done and the run time, with no archive control', () => {
    const m = runModel({ ...base, state: 'done', label: 'Done', runTime: '41m', phaseName: 'P5 Review', step: { id: 'review' } }, null, NOW);
    expect(m.reason).toBe('');
    expect(m.contextPct).toBeUndefined();
    expect(m.archive).toBeUndefined();
    expect(m.bottom).toMatchObject({ kind: 'run', phase: 'Done', time: '41m', timeTone: null });
    if (m.bottom.kind !== 'run') throw new Error('expected a run bottom row');
    expect(m.bottom.rail.segments.every((segment) => segment.state === 'done' && segment.tone === 'success')).toBe(true);
  });
  test('a pull request chip and time-ago meta', () => {
    const m = runModel({ ...base, runTime: null, times: { lastEvent: NOW - 5 * 60000 }, pullRequest: { url: 'https://example.test/pr/57', number: 57 } }, null, NOW);
    expect(m.prChip).toEqual({ kind: 'change', label: '#57', url: 'https://example.test/pr/57' });
    expect(m.chips).toBeUndefined();
    expect(m.meta).toBe('billing-api · 5m');
  });
});

describe('repository colours', () => {
  test('repoColorMap hashes each repository key deterministically into the palette', () => {
    const key = '/repos/billing-api/.git';
    const color = repoColorFor(key);
    expect(REPO_COLORS).toContain(color as (typeof REPO_COLORS)[number]);
    expect(repoColorFor(key)).toBe(color);
    const map = repoColorMap([{ key, name: 'billing-api' }, { key: '/repos/other/.git', name: 'other' }]);
    expect(map.get(key)).toBe(color);
    expect(map.get('/repos/other/.git')).toBe(repoColorFor('/repos/other/.git'));
  });
  test('a repository keeps its colour when other repositories enter or leave the board', () => {
    const alpha = { key: '/repos/zeta/.git', name: 'zeta' };
    const beta = { key: '/repos/alpha/.git', name: 'alpha' };
    const gamma = { key: '/repos/gamma/.git', name: 'gamma' };
    const alone = repoColorMap([alpha]);
    const together = repoColorMap([gamma, alpha, beta]);
    const reversed = repoColorMap([beta, gamma, alpha]);
    expect(together.get(alpha.key)!).toBe(alone.get(alpha.key)!);
    expect([...together]).toEqual([...reversed]);
    for (const entry of together) expect(REPO_COLORS).toContain(entry[1] as (typeof REPO_COLORS)[number]);
  });
});

describe('stable board ordering', () => {
  const card = (run: string, state: string) => runModel({ ...base, run, state }, null, NOW);
  test('Working sorts by started time with an id tiebreaker and ignores progress-tick updates', () => {
    const models = [card('old', 'working'), card('b', 'working'), card('a', 'working')];
    const times: Record<string, { started: number; updated: number }> = {
      old: { started: 100, updated: 900 },
      b: { started: 300, updated: 100 },
      a: { started: 300, updated: 200 },
    };
    const order = (nextTimes: typeof times) => sortBoardModels(models, (m) => nextTimes[m.id]!).map((m) => m.id);
    expect(order(times)).toEqual(['a', 'b', 'old']);
    // A progress tick raises only updated: the column order must not jump.
    const ticked = { ...times, old: { started: 100, updated: 9999 }, a: { started: 300, updated: 9999 } };
    expect(order(ticked)).toEqual(['a', 'b', 'old']);
  });
  test('other columns show the most recently updated card first, with an id tiebreaker', () => {
    const models = [card('old', 'done'), card('new', 'done'), card('b', 'failed'), card('a', 'failed')];
    const times: Record<string, { started: number; updated: number }> = {
      old: { started: 500, updated: 100 },
      new: { started: 100, updated: 400 },
      b: { started: 100, updated: 300 },
      a: { started: 100, updated: 300 },
    };
    const sorted = sortBoardModels(models, (m) => times[m.id]!).map((m) => m.id);
    expect(sorted.filter((id) => id === 'new' || id === 'old')).toEqual(['new', 'old']);
    expect(sorted.filter((id) => id === 'a' || id === 'b')).toEqual(['a', 'b']);
  });
});

describe('columns and names', () => {
  const models = [
    runModel({ ...base, run: 'a', state: 'waiting', label: 'Needs you' }, null, NOW),
    runModel({ ...base, run: 'b', state: 'failed' }, null, NOW),
    runModel({ ...base, run: 'c', state: 'working' }, null, NOW),
    runModel({ ...base, run: 'd', state: 'stopped' }, null, NOW),
    runModel({ ...base, run: 'e', state: 'done' }, null, NOW),
  ];
  test('shared column names by default; In progress with ADLC names', () => {
    const shared = buildSections(models);
    expect(shared.map((s) => s.title)).toEqual(['Needs you', 'Failed', 'Working', 'Done', 'Stopped']);
    const adlc = buildSections(models, { columns: 'adlc' });
    expect(adlc.find((s) => s.id === 'working')!.title).toBe('In progress');
    expect(adlc.map((s) => s.id)).not.toContain('abandoned');
    expect(buildSections([...models, runModel({ ...base, run: 'f', state: 'abandoned' }, null, NOW)]).map((s) => s.id)).toContain('abandoned');
  });
  test('Stalled sits in Failed', () => {
    const s = buildSections([runModel({ ...base, state: 'stalled' }, null, NOW)]);
    expect(s.find((x) => x.id === 'failed')!.models.map((m) => m.id)).toEqual(['r']);
  });
  test('the badge counts Needs you', () => {
    expect(badgeOf(models)).toBe(1);
  });
});

describe('parity after the kit v1.0.1 sync', () => {
  test('a sibling state carries its own accessible label and no section offers snooze', () => {
    const stalled = runModel({ ...base, state: 'stalled' }, null, NOW);
    expect(stalled.stateLabel).toBe('Stalled');
    const s = buildSections([stalled]);
    expect(s.every((x) => x.snooze === false)).toBe(true);
  });
});

describe('All chats cards', () => {
  test('the board opens on All chats and keeps a saved scope', () => {
    for (const [stored, scope] of [
      [null, 'chats'],
      [undefined, 'chats'],
      ['other', 'chats'],
      ['chats', 'chats'],
      ['runs', 'runs'],
    ] as const) {
      expect(boardScopeOf(stored)).toBe(scope);
    }
  });
  const chat = { id: 'ses_1', title: 'Fix the login page', activity: 'idle' as const, outcome: 'completed' as const, updatedAt: NOW - 5 * 60000 };
  test('each chat state maps to a column and a plain reason', () => {
    for (const [patch, column, reason] of [
      [{ activity: 'waiting-question' }, 'needs', 'Waiting for your answer.'],
      [{ activity: 'waiting-permission' }, 'needs', 'Waiting for your permission.'],
      [{ activity: 'running', tool: { name: 'edit', target: 'src/login.ts' } }, 'working', 'Working · edit src/login.ts'],
      [{ activity: 'retrying', tool: null }, 'working', 'Working…'],
      [{ activity: 'idle', outcome: 'failed' }, 'failed', 'The last turn failed. Open the chat to see why.'],
      [{ activity: 'idle', outcome: 'completed' }, 'done', ''],
    ] as const) {
      const m = chatModel({ ...chat, ...patch }, 'web-app', NOW);
      expect([columnOf(m), m.reason]).toEqual([column, reason]);
    }
    const m = chatModel({ ...chat, unread: true }, 'web-app', NOW);
    expect(m.id).toBe('chat:ses_1');
    expect(m.targetId).toBe('ses_1');
    expect(m.meta).toBe('web-app');
    expect(m.chips).toEqual([{ kind: 'unread', label: 'Unread' }]);
    expect(m.actions).toBeUndefined();
    expect(m.archive).toBeUndefined();
    expect(m.bottom).toMatchObject({ kind: 'chat', label: 'Unread', time: '5m' });
  });
  test('a chat takes the strongest activity of the sessions under it, at any depth', () => {
    const tree = (child: string, grandchild: string, root = 'idle') => [
      { id: 'ses_root', parentId: null, activity: root },
      { id: 'ses_run', parentId: 'ses_root', activity: child },
      { id: 'ses_builder', parentId: 'ses_run', activity: grandchild },
      { id: 'ses_other', parentId: null, activity: 'running' },
    ] as Parameters<typeof treeActivity>[1];
    for (const [sessions, expected] of [
      [tree('idle', 'idle'), 'idle'],
      [tree('idle', 'running'), 'running'],
      [tree('retrying', 'idle'), 'retrying'],
      [tree('running', 'waiting-permission'), 'waiting-permission'],
      [tree('running', 'idle', 'waiting-question'), 'waiting-question'],
      [[{ id: 'ses_root', parentId: null, activity: 'idle' }, { id: 'ses_loop', parentId: 'ses_loop', activity: 'running' }], 'idle'],
    ] as const) {
      expect(treeActivity('ses_root', sessions)).toBe(expected);
    }
    expect(columnOf(chatModel({ ...chat, activity: treeActivity('ses_root', tree('idle', 'running')) }, 'web-app', NOW))).toBe('working');
  });
});

describe('repository patch', () => {
  test('dotted keys become a nested JSON merge patch; null removes', () => {
    expect(repoPatchFrom({ 'gate.mode': 'enforce', 'rounds.perRun': 12, 'test.command': null })).toEqual({ gate: { mode: 'enforce' }, rounds: { perRun: 12 }, test: { command: null } });
    expect(repoPatchFrom({})).toEqual({});
  });
});

describe('reasons', () => {
  test('every mapped state has a tone, and only the states with a message have a reason', () => {
    for (const state of ['needs', 'failed', 'stalled', 'stopped', 'done', 'abandoned', 'working']) {
      const r = runReason(base, state);
      if (state === 'stopped' || state === 'done') expect(r.reason).toBe('');
      else expect(r.reason.length).toBeGreaterThan(0);
      expect(['warning', 'error', 'muted', 'default']).toContain(r.tone);
    }
  });
});

describe('setting previews', () => {
  test('template settings show what their value looks like, and other settings do not', () => {
    expect(settingPreview({ key: 'pullRequest.titleRule', placeholders: ['{type}', '{scope}', '{title-50}'], default: '{type}({scope}): {title-50}' })).toBe('feat(dashboard): add a filter for closed runs on the dashboard page');
    expect(settingPreview({ key: 'branch.nameRule', placeholders: ['{git-username}', '{ticket-id}'], current: '{git-username}/{ticket-id}-{title-30}' })).toBe('rebelliard/REB-1234-add-a-filter-for-closed-runs');
    expect(settingPreview({ key: 'session.titleRule', placeholders: ['{flag}', '{phase-key}', '{status}', '{title}'], current: '{flag}{phase-key} · {status} · {title}' })).toBe('⏳ P3 · Waiting for you · Export rows');
    expect(settingPreview({ key: 'pullRequest.description', current: 'keep' })).toBeNull();
    expect(settingPreview({ key: 'pullRequest.titleRule', placeholders: ['{type}'], current: '' })).toBe('(off)');
  });
  test('template placeholders are validated and title moments previewed', () => {
    const rule = { placeholders: [{ token: '{ticket-id}', hint: 'Ticket' }, { token: '{phase-key}', hint: 'Phase' }, { token: '{title-N}', hint: 'Title' }] };
    expect(templateProblem(rule, '{ticket-id} · {phase-key} · {title-50}')).toBe('');
    expect(templateProblem(rule, '{ticket-id} · {nope}')).toBe('Unknown placeholder {nope}.');
    expect(templateProblem(rule, '{ticket-id')).toBe('Unclosed placeholder {ticket-id.');
    expect(titleMoments('{flag}{ticket-id} · {phase-key} · {title}').map((m) => m.value)).toContain('⏳ REB-1234 · P3 · Export rows');
  });
});

describe('chat target for led runs', () => {
  test('a waiting led run opens the chat holding the prompt (or its leader); other states open the run chat', () => {
    const led = { state: 'waiting', session: { open: 'ses_child', leader: 'ses_leader' } };
    expect(chatSessionOf(led)).toBe('ses_leader');
    expect(chatSessionOf(led, 'ses_form')).toBe('ses_form');
    expect(chatSessionOf({ ...led, state: 'working' })).toBe('ses_child');
    expect(chatSessionOf({ ...led, state: 'done' })).toBe('ses_child');
    expect(runModel({ ...base, ...led }, 'Approve?', NOW).targetId).toBe('ses_leader');
  });
});

describe('newest run per chat', () => {
  const run = (id: string, state: string, chat: string | null, started?: number | null): AdlcRun => ({
    run: id,
    state,
    session: chat === null ? null : { open: chat },
    ...(started === undefined ? {} : { times: { started } }),
  });
  test('hides an older stopped or done run when a newer run uses the same chat', () => {
    for (const [name, runs, kept] of [
      ['older stopped, newer working', [run('old', 'stopped', 'ses_a', 100), run('new', 'working', 'ses_a', 200)], ['new']],
      ['two stopped', [run('old', 'stopped', 'ses_a', 100), run('new', 'stopped', 'ses_a', 200)], ['new']],
      ['older done, newer working', [run('old', 'done', 'ses_a', 100), run('new', 'working', 'ses_a', 200)], ['new']],
      ['one run', [run('only', 'done', 'ses_a', 100)], ['only']],
      ['older working, newer stopped', [run('old', 'working', 'ses_a', 100), run('new', 'stopped', 'ses_a', 200)], ['old', 'new']],
      ['different chats', [run('old', 'stopped', 'ses_a', 100), run('new', 'working', 'ses_b', 200)], ['old', 'new']],
      ['same start time', [run('old', 'stopped', 'ses_a', 100), run('new', 'working', 'ses_a', 100)], ['old', 'new']],
      ['missing start time counts as 0', [run('old', 'stopped', 'ses_a'), run('new', 'working', 'ses_a', 1)], ['new']],
      ['older stop with missing newer start stays', [run('old', 'stopped', 'ses_a', 1), run('new', 'working', 'ses_a')], ['old', 'new']],
      ['no chat never hides', [run('old', 'stopped', null, 100), run('new', 'stopped', null, 200)], ['old', 'new']],
    ] as Array<[string, AdlcRun[], string[]]>) {
      expect([name, newestRunPerChat(runs).map((r) => r.run)]).toEqual([name, kept]);
    }
  });
});

describe('chat lookup prefers the open run', () => {
  const run = (id: string, state: string, started?: number | null): AdlcRun => ({
    run: id,
    state,
    session: { open: 'ses_a' },
    ...(started === undefined ? {} : { times: { started } }),
  });
  test('selects the open run before a finished run, else the newest run', () => {
    for (const [name, runs, picked] of [
      ['open older than stopped', [run('open', 'working', 100), run('stopped', 'stopped', 200)], 'open'],
      ['open waiting older than done', [run('done', 'done', 200), run('open', 'waiting', 100)], 'open'],
      ['two finished runs', [run('older', 'stopped', 100), run('newer', 'done', 200)], 'newer'],
      ['failed and abandoned are finished', [run('older', 'done', 100), run('newer', 'failed', 200)], 'newer'],
      ['no matching run', [], undefined],
    ] as Array<[string, AdlcRun[], string | undefined]>) {
      expect([name, pickChatRun(runs)?.run]).toEqual([name, picked]);
    }
  });
});

describe('Why spec chip', () => {
  test('names the spec file and needs an https URL', () => {
    expect(specChipOf({ spec: { path: '.adlc/changes/t-8m4q2x/spec.md', url: 'https://github.com/acme/app/blob/topic/.adlc/changes/t-8m4q2x/spec.md' } })).toEqual({
      label: 'spec.md',
      path: '.adlc/changes/t-8m4q2x/spec.md',
      url: 'https://github.com/acme/app/blob/topic/.adlc/changes/t-8m4q2x/spec.md',
    });
    expect(specChipOf({ spec: { path: 'spec.md', url: 'http://example.invalid/spec.md' } })).toBeNull();
    expect(specChipOf({ spec: { path: '', url: 'https://example.invalid/spec.md' } })).toBeNull();
    expect(specChipOf({})).toBeNull();
  });
});

describe('calm board cards', () => {
  const chatBase = { id: 'ses_1', title: 'Fix the login page', activity: 'idle' as const, outcome: 'completed' as const, updatedAt: NOW - 5 * 60000 };

  test('only button is the card menu', () => {
    const models = [
      runModel({ ...base, state: 'working', step: { id: 'build' }, inStep: '12m' }, null, NOW),
      runModel({ ...base, state: 'waiting', step: { id: 'plan-approval' }, inStep: '1m' }, null, NOW),
      runModel({ ...base, state: 'done', step: { id: 'review' }, runTime: '41m' }, null, NOW),
      runModel({ ...base, state: 'failed', step: { id: 'build' }, pullRequest: { url: 'https://example.test/pr/1', number: 1 } }, null, NOW),
      chatModel({ ...chatBase, activity: 'running', tool: { name: 'edit', target: 'src/a.ts' } }, 'web-app', NOW),
      chatModel({ ...chatBase, unread: true }, 'web-app', NOW),
    ];
    for (const model of models) {
      const html = renderCardView(model);
      const buttons = html.match(/<button\b[^>]*>/g) ?? [];
      expect(buttons).toHaveLength(1);
      expect(buttons[0]).toContain('data-act="card-menu"');
      expect(html).toContain('⋯');
      expect(html).not.toContain('data-act="stop"');
      expect(html).not.toContain('data-act="resume"');
      expect(html).not.toContain('data-act="replay"');
      expect(html).not.toContain('data-act="why"');
      expect(html).not.toContain('ct-archivebtn');
    }
  });

  test('run card bottom row shows the phase rail', () => {
    const model = runModel({ ...base, state: 'working', step: { id: 'build', label: 'P4 Build' }, phaseName: 'P4 Build', steps: ['plan', 'build', 'review'], inStep: '12m' }, null, NOW);
    expect(model.contextPct).toBeUndefined();
    expect(model.live).toBeUndefined();
    expect(model.bottom).toMatchObject({ kind: 'run', phase: 'Build', time: '12m', timeTone: null });
    if (model.bottom.kind !== 'run') throw new Error('expected a run bottom row');
    expect(model.bottom.rail.segments.map((segment) => [segment.phase, segment.label, segment.state, segment.tone])).toEqual([
      ['plan', 'Plan', 'done', 'success'],
      ['test', 'Test', 'skipped', 'success'],
      ['build', 'Build', 'current', 'info'],
      ['review', 'Review', 'pending', 'muted'],
    ]);
    const html = renderCardView(model);
    expect(html).not.toContain('ct-ctx');
    expect(html).not.toContain('%');
    expect(html).toContain('adlc-rail');
    expect(html).toContain('adlc-seg-skipped');
    expect(html).toContain('Build');
    expect(html).toContain('12m');
    expect(html.indexOf('adlc-rail')).toBeLessThan(html.indexOf('12m'));
  });

  test('rail tone follows the run state', () => {
    const step = { id: 'build', label: 'P4 Build' };
    for (const [state, tone] of [
      ['waiting', 'warning'],
      ['failed', 'error'],
      ['stalled', 'muted'],
      ['done', 'success'],
    ] as const) {
      const model = runModel({ ...base, state, step, phaseName: 'P4 Build', steps: ['plan', 'test-first', 'build', 'review'], inStep: '5m' }, null, NOW);
      if (model.bottom.kind !== 'run') throw new Error('expected a run bottom row');
      expect(model.bottom.rail.tone).toBe(tone);
      if (state === 'done') {
        expect(model.bottom.rail.segments.every((segment) => segment.state === 'done' && segment.tone === 'success')).toBe(true);
      } else {
        expect(model.bottom.rail.segments.find((segment) => segment.state === 'current')?.tone).toBe(tone);
      }
      const html = renderCardView(model);
      expect(html).toContain(`adlc-rail ct-t-${tone}`);
      const railLabel = model.bottom.rail.segments.map((segment) => `${segment.label} ${segment.state}`).join(', ');
      expect(html).toContain(`aria-label="${railLabel}"`);
      // The bottom text already names the phase, so the run's bottom row has no tooltip.
      expect(html).not.toMatch(/adlc-run-bottom"[^>]*title=/);
      expect(html).toContain('adlc-seg');
    }
  });

  test('skipped phase ahead of the run stays muted in the phase rail', () => {
    const ahead = runModel({ ...base, state: 'working', step: { id: 'plan' }, steps: ['plan', 'build'] }, null, NOW);
    if (ahead.bottom.kind !== 'run') throw new Error('expected a run bottom row');
    expect(ahead.bottom.rail.segments.find((segment) => segment.phase === 'test')).toMatchObject({ state: 'skipped', tone: 'muted' });
    expect(renderCardView(ahead)).toContain('adlc-seg-skipped ct-t-muted');
    const passed = runModel({ ...base, state: 'working', step: { id: 'build' }, steps: ['plan', 'build'] }, null, NOW);
    if (passed.bottom.kind !== 'run') throw new Error('expected a run bottom row');
    expect(passed.bottom.rail.segments.find((segment) => segment.phase === 'test')).toMatchObject({ state: 'skipped', tone: 'success' });
    expect(renderCardView(passed)).toContain('adlc-seg-skipped ct-t-success');
  });

  test('unread card shows a dot before the title and no Unread chip', () => {
    const html = renderCardView(chatModel({ ...chatBase, unread: true }, 'web-app', NOW));
    const dot = html.match(/<span class="ct-unread-dot"[^>]*>/)?.[0] ?? '';
    expect(dot).toContain('role="img"');
    expect(dot).toContain('aria-label="Unread"');
    expect(html).not.toContain('ct-chip');
    const dotAt = html.indexOf('ct-unread-dot');
    const titleAt = html.indexOf('ct-card-title');
    expect(dotAt).toBeGreaterThan(-1);
    expect(titleAt).toBeGreaterThan(dotAt);
  });

  test('working run says what the agent does', () => {
    for (const [step, words] of [
      ['plan', 'Planning'],
      ['test-first', 'Writing tests'],
      ['build', 'Writing code'],
      ['static-checks', 'Running checks'],
      ['review', 'Reviewing the change'],
      ['pull-request', 'Opening the pull request'],
    ] as const) {
      const model = runModel({ ...base, state: 'working', step: { id: step }, steps: ['plan', step] }, null, NOW);
      expect(model.reason).toBe(words);
    }
    const question = runModel({ ...base, state: 'working', step: { id: 'unknown' }, questions: [{ text: 'Which theme?' }] }, null, NOW);
    expect(question.reason).toBe('Which theme?');
    expect(runModel({ ...base, state: 'working', step: { id: 'unknown' } }, null, NOW).reason).toBe('Working');
  });

  test('chat card bottom row', () => {
    for (const [patch, label, reason, timeTone] of [
      [{ activity: 'waiting-permission' }, 'Permission', 'Waiting for your permission.', 'amber'],
      [{ activity: 'waiting-question' }, 'Question', 'Waiting for your answer.', 'amber'],
      [{ activity: 'running', tool: { name: 'edit', target: 'src/login.ts' } }, 'Working', 'Working · edit src/login.ts', null],
      [{ activity: 'running', tool: null }, 'Working', 'Working…', null],
      [{ activity: 'idle', outcome: 'failed' }, 'Failed', 'The last turn failed. Open the chat to see why.', null],
      [{ activity: 'idle', outcome: 'completed' }, 'Done', '', null],
      [{ activity: 'idle', outcome: 'completed', unread: true }, 'Unread', '', null],
    ] as const) {
      const model = chatModel({ ...chatBase, ...patch }, 'web-app', NOW);
      expect(model.meta).toBe('web-app');
      expect(model.bottom).toEqual({ kind: 'chat', icon: 'chat-1-line', label, time: '5m', timeTone });
      expect(model.reason).toBe(reason);
    }
    const html = renderCardView(chatModel({ ...chatBase, activity: 'running', tool: { name: 'edit', target: 'src/login.ts' } }, 'web-app', NOW));
    expect(html).toContain('adlc-chat-ico');
    expect(html).not.toContain('adlc-rail');
    expect(html).toContain('Working');
    expect(html).toContain('5m');
    expect(html).not.toContain('web-app · 5m');
    const waitingHtml = renderCardView(chatModel({ ...chatBase, activity: 'waiting-permission' }, 'web-app', NOW));
    expect(waitingHtml).toContain('adlc-time adlc-time-amber');
    expect((waitingHtml.match(/adlc-time-amber/g) ?? [])).toHaveLength(1);
  });

  test('needs-you card shows a line icon and an amber time', () => {
    const model = runModel({ ...base, state: 'waiting', step: { id: 'plan', label: 'P1 Plan' }, phaseName: 'P1 Plan', steps: ['plan', 'build'], inStep: '12m' }, null, NOW);
    expect(model.reasonTone).toBe('warning');
    expect(model.bottom).toMatchObject({ kind: 'run', phase: 'Plan', time: '12m', timeTone: 'amber', icon: 'hourglass' });
    const html = renderCardView(model);
    expect(html).toContain('ct-card-needs');
    expect(html).toMatch(/<span class="adlc-needs-ico"><svg/);
    expect(html).not.toContain('⏳');
    expect(html).toContain('<span class="adlc-phase">Plan</span>');
    expect(html).toContain('adlc-time adlc-time-amber');
    expect((html.match(/adlc-time-amber/g) ?? [])).toHaveLength(1);
    expect(html).toContain('12m');
  });

  test('needs-you reason prefers the run wait', () => {
    const waiting = (patch: Partial<AdlcRun>, formTitle?: string | null) => runModel({ ...base, state: 'waiting', ...patch }, formTitle ?? null, NOW).reason;
    expect(waiting({ step: { id: 'plan-approval' }, questions: [{ text: 'Approve plan 123?' }] }, 'Chat form: Approve the plan')).toBe('Approve the plan');
    expect(waiting({ step: { id: 'questions' }, questions: [{ text: 'Which database?' }, { text: 'Which region?' }] }, 'Form title')).toBe('Which database?');
    expect(waiting({ step: { id: 'questions' }, questions: [{ id: 'q1' }, { id: 'q2' }] }, 'Form title')).toBe('Answer 2 plan questions');
    expect(waiting({ step: { id: 'questions' }, questions: [{ id: 'q1' }, { text: 'Which region?' }] }, 'Form title')).toBe('Answer 2 plan questions');
    expect(waiting({ step: { id: 'plan-approval' }, planReview: { state: 'waiting' }, questions: [{ text: 'Approve?' }] }, 'Form')).toBe('Waiting for team review');
    expect(waiting({ waitingFor: 'engineer', step: { id: 'review' } }, 'Form')).toBe('Waiting for an engineer');
    expect(waiting({ questions: [{ text: 'Ship it now?' }] }, 'Which columns?')).toBe('Ship it now?');
    expect(waiting({}, 'Which columns?')).toBe('Which columns?');
    expect(waiting({}, null)).toBe('Waiting for you');
  });

  test('pull request chip sits on a second row', () => {
    const model = runModel({ ...base, state: 'working', step: { id: 'review' }, pullRequest: { url: 'https://example.test/pr/57', number: 57 } }, null, NOW);
    expect(model.prChip).toEqual({ kind: 'change', label: '#57', url: 'https://example.test/pr/57' });
    const html = renderCardView(model);
    const bottomAt = html.indexOf('adlc-card-bottom');
    const prAt = html.indexOf('adlc-card-row2');
    expect(bottomAt).toBeGreaterThan(-1);
    expect(prAt).toBeGreaterThan(bottomAt);
    expect(html).toContain('href="https://example.test/pr/57"');
    expect(html).toContain('#57');
    expect(html.match(/<button\b/g) ?? []).toHaveLength(1);
  });
});
