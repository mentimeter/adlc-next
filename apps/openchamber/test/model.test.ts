// Pure mapping from ADLC runs to kit cards and columns.
import { describe, expect, test } from 'bun:test';
import { badgeOf, boardScopeOf, buildSections, chatModel, chatOnBoard, chatSessionOf, columnOf, defaultView, mappedState, matchesSetting, REPO_COLORS, repoColorFor, repoColorMap, repoPatchFrom, repoSettingGroups, rollUpTranscriptHits, runModel, runReason, runSessions, runTitle, runTranscriptHit, searchableQuery, settingPreview, sortBoardModels, specChipOf, templateProblem, titleMoments, titlesOnlyNotice, transcriptReason, treeActivity } from '../src/shared/model.ts';
import type { AdlcRun } from '../src/shared/model.ts';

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
  test('a working run: progress bar, live line, empty reason, Stop action', () => {
    const m = runModel({ ...base, phaseName: 'P4 Build', runTime: '34m', step: { label: 'P4 Build' }, canStop: true }, null, NOW);
    expect(m.state).toBe('working');
    expect(m.contextPct).toBe(50);
    expect(m.contextLabel).toBeNull();
    expect(m.live).toBe('50% · P4 Build');
    expect(m.reason).toBe('');
    expect(m.reasonTone).toBe('default');
    expect(m.meta).toBe('billing-api · 34m');
    expect(m.actions).toEqual([
      { act: 'replay', label: 'Replay', icon: 'time-line' },
      { act: 'why', label: 'Why', icon: 'question-line' },
      { act: 'stop', label: 'Stop', icon: 'stop-circle-line', tone: 'destructive', confirm: 'Stop this run?' },
    ]);
    expect(m.targetId).toBe('ses_open');
    expect(m.mainAction).toBeUndefined();
  });
  test('a waiting run: warning tone and the question as the reason', () => {
    const m = runModel({ ...base, state: 'waiting', label: 'Needs you', questions: [{ text: 'Approve the plan?' }], canStop: true }, null, NOW);
    expect(m.state).toBe('needs');
    expect(m.icon).toBe('question-line');
    expect(m.reason).toBe('Approve the plan?');
    expect(m.reasonTone).toBe('warning');
    expect(m.mainAction).toBeUndefined();
    expect(m.contextPct).toBe(50);
    expect(m.contextLabel).toBeNull();
    expect(m.live).toBe('50%');
    expect(runModel({ ...base, state: 'waiting' }, null, NOW).reason).toBe('Waiting for you');
  });
  test('the open form title beats the run questions list', () => {
    expect(runModel({ ...base, state: 'waiting', questions: [{ text: 'old' }] }, 'Which columns?', NOW).reason).toBe('Which columns?');
  });
  test('failed and stalled runs are red or amber and keep their progress bar', () => {
    const failed = runModel({ ...base, state: 'failed', phaseName: 'P3 Check' }, null, NOW);
    expect(failed.tone).toBe('error');
    expect(failed.reasonTone).toBe('error');
    expect(failed.icon).toBe('error-warning-line');
    expect(failed.contextPct).toBe(50);
    expect(failed.contextLabel).toBeNull();
    expect(failed.live).toBe('50% · P3 Check');
    const stalled = runModel({ ...base, state: 'stalled' }, null, NOW);
    expect(stalled.tone).toBe('warning');
    expect(stalled.icon).toBe('time-line');
    expect(stalled.contextPct).toBe(50);
    expect(columnOf(stalled)).toBe('failed');
    expect(columnOf(failed)).toBe('failed');
  });
  test('a stopped run offers Resume, keeps its progress and leaves the reason empty', () => {
    const m = runModel({ ...base, state: 'stopped', label: 'Stopped', phaseName: 'P4 Build', percent: 40, canStop: false, canResume: true }, null, NOW);
    expect(m.reason).toBe('');
    expect(m.reasonTone).toBe('muted');
    expect(m.contextPct).toBe(40);
    expect(m.live).toBe('40% · P4 Build');
    expect(m.actions).toEqual([
      { act: 'replay', label: 'Replay', icon: 'time-line' },
      { act: 'why', label: 'Why', icon: 'question-line' },
      { act: 'resume', label: 'Resume', icon: 'play-circle-line', tone: 'positive', confirm: 'Resume this run?' },
    ]);
    // A run stopped before progress keeps a small bar at the start phase.
    for (const percent of [0, null, undefined]) {
      const early = runModel({ ...base, state: 'stopped', label: 'Stopped', phaseName: 'P1 Plan', percent, canResume: true }, null, NOW);
      expect(early.contextPct).toBe(1);
      expect(early.live).toBe('1% · P0 Start');
    }
    const unlabelled = runModel({ ...base, state: 'stopped', label: 'Stopped', percent: 25, phaseName: null }, null, NOW);
    expect(unlabelled.live).toBe('25% · Start');
  });
  test('a done run shows full progress and offers archive/delete', () => {
    const m = runModel({ ...base, state: 'done', label: 'Done', runTime: '41m', phaseName: 'P5 Review' }, null, NOW);
    expect(m.reason).toBe('');
    expect(m.contextPct).toBe(100);
    expect(m.contextLabel).toBeNull();
    expect(m.live).toBe('100% · P5 Review');
    expect(runModel({ ...base, state: 'done', label: 'Done', runTime: '41m' }, null, NOW).live).toBe('100%');
    expect(m.archive).toEqual({ label: 'Archive chat', deleteLabel: 'Delete chat', act: 'archive-run' });
    // Every run offers it, live or not; one without a chat only leaves the board.
    const hide = { label: 'Remove from board', deleteLabel: 'Remove from board', act: 'hide-run' };
    for (const [state, archive] of [
      ['stopped', m.archive],
      ['failed', m.archive],
      ['abandoned', m.archive],
      ['working', m.archive],
      ['waiting', m.archive],
      ['stalled', m.archive],
    ] as const) {
      expect(runModel({ ...base, state }, null, NOW).archive as unknown).toEqual(archive);
    }
    expect(runModel({ ...base, state: 'done', session: { open: 'ses_open', gone: true } }, null, NOW).archive).toEqual(hide);
  });
  test('a pull request chip and time-ago meta', () => {
    const m = runModel({ ...base, runTime: null, times: { lastEvent: NOW - 5 * 60000 }, pullRequest: { url: 'https://example.test/pr/57', number: 57 } }, null, NOW);
    expect(m.chips).toEqual([{ kind: 'change', label: '#57', url: 'https://example.test/pr/57' }]);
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
      [{ activity: 'running', tool: { name: 'edit', target: 'src/login.ts' } }, 'working', 'Working…'],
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
    expect(m.meta).toBe('web-app · 5m');
    expect(m.chips).toEqual([{ kind: 'unread', label: 'Unread' }]);
    expect(m.actions).toBeUndefined();
    // Every chat offers archive or delete, whatever its state.
    const archive = { label: 'Archive chat', deleteLabel: 'Delete chat', act: 'archive-chat' };
    for (const [patch, expected] of [
      [{ activity: 'idle', outcome: 'completed' }, archive],
      [{ activity: 'idle', outcome: 'failed' }, archive],
      [{ activity: 'running' }, archive],
      [{ activity: 'waiting-question' }, archive],
    ] as const) {
      expect(chatModel({ ...chat, ...patch }, 'web-app', NOW).archive as unknown).toEqual(expected);
    }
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
      if (state === 'working' || state === 'stopped' || state === 'done') expect(r.reason).toBe('');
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

describe('run transcript hits', () => {
  // Done when 6: a hit on any chat of a run counts for the run, with the counts added.
  const hits = new Map([
    ['ses_open', { snippet: 'open hit', matchCount: 2 }],
    ['ses_blank', { snippet: '', matchCount: 2 }],
    ['ses_zero', { snippet: '', matchCount: 0 }],
    ['ses_holder', { snippet: 'holder hit', matchCount: 1 }],
    ['ses_child', { snippet: 'child hit', matchCount: 4 }],
    ['ses_other', { snippet: 'other hit', matchCount: 1 }],
  ]);
  test.each([
    ['the open chat matches', { session: { open: 'ses_open' } }, { snippet: 'open hit', matchCount: 2 }],
    ['the holder chat matches', { session: { open: 'ses_none', holder: 'ses_holder' } }, { snippet: 'holder hit', matchCount: 1 }],
    ['a listed session matches', { session: { open: 'ses_none' }, sessions: ['ses_child'] }, { snippet: 'child hit', matchCount: 4 }],
    ['hits on several chats of one run add up', { session: { open: 'ses_open', holder: 'ses_holder' } }, { snippet: 'open hit', matchCount: 3 }],
    ['an empty passage falls back to the next chat passage', { session: { open: 'ses_blank', holder: 'ses_holder' } }, { snippet: 'holder hit', matchCount: 3 }],
    ['a zero-count match still counts the run as matched', { session: { open: 'ses_zero' } }, { snippet: '', matchCount: 0 }],
    ['the same chat twice does not add its count twice', { session: { open: 'ses_open', holder: 'ses_open' }, sessions: ['ses_open'] }, { snippet: 'open hit', matchCount: 2 }],
    ['a chat of another run does not match', { session: { open: 'ses_other2' } }, null],
    ['a run with no chats has no hit', { session: null }, null],
  ] as const)('%s', (_name, run, want) => {
    expect(runTranscriptHit(run, hits)).toEqual(want);
  });
  test.each([
    ['open, holder and listed chats are unique', { session: { open: 'ses_a', holder: 'ses_b' }, sessions: ['ses_b', 'ses_c'] }, ['ses_a', 'ses_b', 'ses_c']],
    ['duplicates across open, holder and list keep one', { session: { open: 'ses_a', holder: 'ses_a' }, sessions: ['ses_a', 'ses_b', 'ses_a'] }, ['ses_a', 'ses_b']],
    ['an empty open chat is skipped', { session: { open: '', holder: null }, sessions: ['ses_c'] }, ['ses_c']],
    ['a run without chats has none', { session: null }, []],
    ['a run without a session field has none', {}, []],
  ] as const)('run sessions: %s', (_name, run, want) => {
    expect(runSessions(run)).toEqual([...want]);
  });
  test.each([
    [
      'a subagent hit counts for the chat that started it',
      [{ sessionId: 'ses_sub', snippet: 'passage', matchCount: 2 }],
      new Map([['ses_sub', 'ses_root']]),
      [['ses_root', { snippet: 'passage', matchCount: 2 }]],
    ],
    [
      'a nested child hit counts for its top-level chat',
      [{ sessionId: 'ses_grandchild', snippet: 'deep', matchCount: 1 }],
      new Map([['ses_grandchild', 'ses_child'], ['ses_child', 'ses_root']]),
      [['ses_root', { snippet: 'deep', matchCount: 1 }]],
    ],
    [
      'hits rolled up to one chat add their counts and keep the first passage',
      [{ sessionId: 'ses_a', snippet: '', matchCount: 2 }, { sessionId: 'ses_b', snippet: 'second', matchCount: 3 }, { sessionId: 'ses_a', snippet: 'third', matchCount: 4 }],
      new Map([['ses_a', 'ses_root'], ['ses_b', 'ses_root']]),
      [['ses_root', { snippet: 'second', matchCount: 9 }]],
    ],
    [
      'a hit without a session id is ignored and missing fields get defaults',
      [{ snippet: 'ignored', matchCount: 9 }, { sessionId: 'ses_a', snippet: 7 }, { sessionId: 'ses_b', matchCount: 'two' }],
      new Map(),
      [['ses_a', { snippet: '', matchCount: 1 }], ['ses_b', { snippet: '', matchCount: 1 }]],
    ],
  ] as const)('roll up: %s', (_name, raw, parentList, want) => {
    const rolled = rollUpTranscriptHits([...raw], new Map(parentList));
    expect([...rolled.entries()]).toEqual(want.map(([id, hit]) => [id, { ...hit }]));
  });
});

describe('board search: short queries', () => {
  // Done when 1: a query filters the board only when one of its words has three or more characters.
  test.each([
    ['', false],
    ['   ', false],
    ['ui', false],
    ['a bc', false],
    ['ab cd', false],
    ['éé', false],
    ['abc', true],
    ['fix ui crash', true],
    ['a bc d', false],
    ['ééé', true],
    ['  --  ', false],
  ] as const)('searchableQuery(%j) is %s', (text, want) => {
    expect(searchableQuery(text)).toBe(want);
  });
});

describe('board search: titles only notice', () => {
  // Done when 4: when the index does not answer, the board shows that search matches titles only.
  const notice = "OpenChamber's message search does not answer, so search matches titles only.";
  test.each([
    [true, false, 'login', notice],
    [true, false, 'ui', null],
    [true, false, '', null],
    [true, true, 'login', null],
    [false, false, 'login', null],
  ] as const)('online=%s available=%s query=%j shows %s', (online, available, query, want) => {
    expect(titlesOnlyNotice(online, available, query)).toBe(want);
  });
});

describe('board search: transcript reason', () => {
  // Done when 5: the reason line shows the matching passage, else the number of matches.
  test.each([
    [{ snippet: 'the login page', matchCount: 3 }, 'the login page'],
    [{ snippet: '', matchCount: 1 }, '1 match in the chat'],
    [{ snippet: '', matchCount: 4 }, '4 matches in the chat'],
    [{ snippet: '', matchCount: 0 }, '0 matches in the chat'],
  ] as const)('transcriptReason(%j) is %j', (hit, want) => {
    expect(transcriptReason(hit)).toBe(want);
  });
});

describe('board search: older chats', () => {
  // Done when 7: an idle chat older than a week shows when its transcript matches, and archived chats never match.
  const now = NOW;
  const recent = { activity: 'idle' as const, updatedAt: now - 7 * 24 * 60 * 60 * 1000 };
  const older = { activity: 'idle' as const, updatedAt: now - 7 * 24 * 60 * 60 * 1000 - 1 };
  test.each([
    ['a recent idle chat shows', recent, { now }, true],
    ['an idle chat exactly a week old shows', recent, { now }, true],
    ['an older idle chat stays off without a match', older, { now }, false],
    ['an older idle chat shows with Older runs on', older, { now, olderRuns: true }, true],
    ['an older idle chat shows when its transcript matches', older, { now, transcriptMatch: true }, true],
    ['an older unread idle chat shows', { ...older, unread: true }, { now }, true],
    ['a working chat older than a week still shows', { ...older, activity: 'running' as const }, { now }, true],
    ['an archived chat never shows, even with a transcript match', { ...older, archived: true, unread: true }, { now, olderRuns: true, transcriptMatch: true }, false],
    ['an archived recent chat never shows', { ...recent, archived: true }, { now }, false],
  ] as const)('%s', (_name, chat, options, want) => {
    expect(chatOnBoard(chat, options)).toBe(want);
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
