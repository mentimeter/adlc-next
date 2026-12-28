// Client-side transitions, Just arrived shelf, departure ghosts and directional rendering.
import { describe, expect, test } from 'bun:test';
import { buildSections, runModel } from '../src/shared/model.ts';
import type { AdlcRun } from '../src/shared/model.ts';
import {
  emptyTransitionState,
  expireGhosts,
  extendGhost,
  markColumnSeen,
  markSeen,
  updateTransitions,
  visibleTransitions,
} from '../src/shared/transitions.ts';
import { INTERACTIVE_BOARD_SELECTOR, connectorPath, isInteractiveBoardTarget, planFlipMove, renderBoardColumns, renderGhost } from '../src/shared/board-view.ts';

const NOW = 1_800_000_000_000;
const base = { run: 'r', title: 'A run', request: 'Do the thing', repo: 'billing-api', commonDir: '/repos/billing-api', branch: 'feat/x', state: 'working', label: 'Working', percent: 50, session: { open: 'ses_open' } } as AdlcRun;

describe('transition tracking', () => {
  const cards = (list: Array<[string, 'needs' | 'failed' | 'working' | 'done' | 'stopped']>) =>
    list.map(([id, column]) => ({ id, title: `Run ${id}`, column }));

  test('the first snapshot seeds columns without flooding the shelf or ghosts', () => {
    const state = updateTransitions(emptyTransitionState(), cards([['a', 'working'], ['b', 'done']]), NOW);
    expect(state.initialized).toBe(true);
    expect(state.arrivals).toEqual({});
    expect(state.ghosts).toEqual([]);
  });

  test('a move creates an arrival and a ghost, with direction from the column indexes', () => {
    const start = updateTransitions(emptyTransitionState(), cards([['a', 'working'], ['b', 'working']]), NOW);
    const moved = updateTransitions(start, cards([['a', 'needs'], ['b', 'working']]), NOW + 1000);
    expect(moved.arrivals.a).toMatchObject({ column: 'needs', from: 'working', direction: 'left', at: NOW + 1000 });
    expect(moved.ghosts).toHaveLength(1);
    expect(moved.ghosts[0]).toMatchObject({ id: 'a', from: 'working', to: 'needs', direction: 'left', index: 0, expiresAt: NOW + 1000 + 25_000 });

    const right = updateTransitions(start, cards([['a', 'done'], ['b', 'working']]), NOW + 1000);
    expect(right.arrivals.a).toMatchObject({ column: 'done', from: 'working', direction: 'right' });
    expect(right.ghosts[0]).toMatchObject({ id: 'a', from: 'working', to: 'done', direction: 'right' });
  });

  test('progress updates in the same column never create arrivals or ghosts', () => {
    const start = updateTransitions(emptyTransitionState(), cards([['a', 'working']]), NOW);
    const tick = updateTransitions(start, cards([['a', 'working']]), NOW + 5000);
    expect(tick.arrivals).toEqual({});
    expect(tick.ghosts).toEqual([]);
  });

  test('seen removes the arrival and its ghost; column seen clears the whole shelf', () => {
    const start = updateTransitions(emptyTransitionState(), cards([['a', 'working'], ['b', 'working'], ['c', 'working']]), NOW);
    const next = updateTransitions(start, cards([['a', 'done'], ['b', 'done'], ['c', 'working']]), NOW + 1000);
    const seen = markSeen(next, 'a');
    expect(seen.arrivals.a).toBeUndefined();
    expect(seen.arrivals.b).toBeDefined();
    expect(seen.ghosts.map((ghost) => ghost.id)).toEqual(['b']);
    const cleared = markColumnSeen(next, 'done');
    expect(cleared.arrivals).toEqual({});
    expect(cleared.ghosts).toEqual([]);
  });

  test('ghosts expire after 25 seconds and hovering extends their deadline', () => {
    const start = updateTransitions(emptyTransitionState(), cards([['a', 'working']]), NOW);
    const moved = updateTransitions(start, cards([['a', 'done']]), NOW);
    expect(expireGhosts(moved, NOW + 24_999).ghosts).toHaveLength(1);
    expect(expireGhosts(moved, NOW + 25_000).ghosts).toHaveLength(0);
    const paused = extendGhost(moved, 'a', 8000);
    expect(paused.ghosts[0]!.expiresAt).toBe(NOW + 33_000);
    expect(expireGhosts(paused, NOW + 30_000).ghosts).toHaveLength(1);
    expect(expireGhosts(paused, NOW + 33_000).ghosts).toHaveLength(0);
  });

  test('a busy burst keeps only the newest ghosts per source column', () => {
    let state = updateTransitions(emptyTransitionState(), cards([['a', 'working'], ['b', 'working'], ['c', 'working'], ['d', 'working']]), NOW);
    state = updateTransitions(state, cards([['a', 'done'], ['b', 'working'], ['c', 'working'], ['d', 'working']]), NOW + 100);
    state = updateTransitions(state, cards([['a', 'done'], ['b', 'done'], ['c', 'working'], ['d', 'working']]), NOW + 200);
    state = updateTransitions(state, cards([['a', 'done'], ['b', 'done'], ['c', 'done'], ['d', 'working']]), NOW + 300);
    state = updateTransitions(state, cards([['a', 'done'], ['b', 'done'], ['c', 'done'], ['d', 'done']]), NOW + 400);
    expect(state.ghosts.map((ghost) => ghost.id)).toEqual(['d', 'c', 'b']);
    expect(state.arrivals.d).toBeDefined();
  });

  test('a card that leaves the board drops its arrival and ghost', () => {
    const start = updateTransitions(emptyTransitionState(), cards([['a', 'working'], ['b', 'working']]), NOW);
    const moved = updateTransitions(start, cards([['a', 'done'], ['b', 'working']]), NOW + 1000);
    const gone = updateTransitions(moved, cards([['b', 'working']]), NOW + 2000);
    expect(gone.arrivals.a).toBeUndefined();
    expect(gone.ghosts).toEqual([]);
  });

  test('All-chat project batches seed new ids without arrivals, then track their moves', () => {
    let state = updateTransitions(emptyTransitionState(), [{ id: 'chat:a', title: 'Chat A', column: 'working' }], NOW);
    // A second project's first onSessions batch adds a new chat: no previous column, so no arrival.
    state = updateTransitions(state, [
      { id: 'chat:a', title: 'Chat A', column: 'working' },
      { id: 'chat:b', title: 'Chat B', column: 'done' },
    ], NOW + 100);
    expect(state.arrivals).toEqual({});
    expect(state.ghosts).toEqual([]);
    // Once both are known, moving them between columns creates arrivals and ghosts.
    state = updateTransitions(state, [
      { id: 'chat:a', title: 'Chat A', column: 'done' },
      { id: 'chat:b', title: 'Chat B', column: 'working' },
    ], NOW + 200);
    expect(state.arrivals['chat:a']).toMatchObject({ column: 'done', from: 'working', direction: 'right' });
    expect(state.arrivals['chat:b']).toMatchObject({ column: 'working', from: 'done', direction: 'left' });
    expect(state.ghosts.map((ghost) => ghost.id).sort()).toEqual(['chat:a', 'chat:b']);
  });
});

describe('card motion planning', () => {
  const state = (left: number, top: number, column: string, inShelf = false) => ({ left, top, column, inShelf });

  test('sibling shifts and vertical reorders animate; unchanged progress ticks do not', () => {
    const shift = planFlipMove(state(100, 200, 'done'), state(100, 240, 'done'), false);
    expect(shift).toMatchObject({ dx: 0, dy: -40, movedColumn: false, translate: true, landed: false, raise: false });
    const reorder = planFlipMove(state(100, 100, 'needs'), state(100, 160, 'needs'), false);
    expect(reorder).toMatchObject({ translate: true, movedColumn: false, landed: false });
    expect(planFlipMove(state(100, 200, 'working'), state(100, 200, 'working'), false)).toBeNull();
    expect(planFlipMove(state(100, 200, 'done'), state(100, 200.5, 'done'), false)).toBeNull();
  });

  test('column movers glide with landed pulse and raised z-index; shelf folding translates without pulse', () => {
    const leftMove = planFlipMove(state(400, 100, 'working'), state(100, 140, 'needs'), false);
    expect(leftMove).toMatchObject({ movedColumn: true, translate: true, landed: true, raise: true });
    const fold = planFlipMove(state(100, 100, 'done', true), state(100, 260, 'done', false), false);
    expect(fold).toMatchObject({ movedColumn: false, folded: true, translate: true, landed: false, raise: false });
  });

  test('reduced motion fades only column movers and shelf folds, never siblings', () => {
    const changed = planFlipMove(state(400, 100, 'working'), state(100, 140, 'needs'), true);
    expect(changed).toMatchObject({ translate: false, fade: true, landed: false, raise: false });
    const folded = planFlipMove(state(100, 100, 'done', true), state(100, 260, 'done', false), true);
    expect(folded).toMatchObject({ translate: false, fade: true, landed: false, raise: false });
    expect(planFlipMove(state(100, 200, 'done'), state(100, 240, 'done'), true)).toBeNull();
  });
});

describe('interactive hover pause targets', () => {
  const matching = (classes: string[]) => ({
    closest: (selector: string) => (classes.some((name) => selector.includes(`.${name}`)) ? {} : null),
  });
  test('only cards, ghosts and the Mark seen button pause the board, not the empty column background', () => {
    expect(INTERACTIVE_BOARD_SELECTOR).toBe('.ct-card, .adlc-ghost, .adlc-shelf-seen');
    expect(isInteractiveBoardTarget(matching(['ct-card']))).toBe(true);
    expect(isInteractiveBoardTarget(matching(['adlc-ghost']))).toBe(true);
    expect(isInteractiveBoardTarget(matching(['adlc-shelf-seen']))).toBe(true);
    expect(isInteractiveBoardTarget(matching(['ct-cols', 'ct-col-body']))).toBe(false);
    expect(isInteractiveBoardTarget(null)).toBe(false);
  });
});

describe('directional ghost and shelf rendering', () => {
  const doneModel = runModel({ ...base, run: 'done1', state: 'done', label: 'Done', title: 'Ship it' }, null, NOW);
  const olderDone = runModel({ ...base, run: 'old1', state: 'done', label: 'Done', title: 'Older win' }, null, NOW - 60000);
  const workingModel = runModel({ ...base, run: 'work1', state: 'working', title: 'Still working' }, null, NOW);

  function movedDone() {
    const start = updateTransitions(emptyTransitionState(), [
      { id: 'done1', title: 'Ship it', column: 'working' },
      { id: 'work1', title: 'Still working', column: 'working' },
    ], NOW);
    return updateTransitions(start, [
      { id: 'done1', title: 'Ship it', column: 'done' },
      { id: 'work1', title: 'Still working', column: 'working' },
    ], NOW + 1000);
  }

  test('rightward ghosts put the destination icon and arrow on the right edge, with Moved to text', () => {
    const state = movedDone();
    const ghost = state.ghosts[0]!;
    const html = renderGhost(ghost, NOW + 1000);
    expect(html).toContain('adlc-ghost-right');
    expect(html).toContain('data-ghost-direction="right"');
    expect(html).toContain('title="Moved to Done"');
    expect(html).toContain('aria-label="Moved to Done"');
    const titleAt = html.indexOf('adlc-ghost-title');
    const cueAt = html.indexOf('adlc-ghost-cue');
    expect(titleAt).toBeLessThan(cueAt);
    const iconAt = html.indexOf('<svg', cueAt);
    const arrowAt = html.indexOf('→', cueAt);
    expect(iconAt).toBeGreaterThan(cueAt);
    expect(arrowAt).toBeGreaterThan(iconAt);
    expect(html).toContain('animation-duration:25000ms');
  });

  test('leftward ghosts put the arrow and destination icon on the left edge', () => {
    const start = updateTransitions(emptyTransitionState(), [{ id: 'r', title: 'Needs input', column: 'working' }], NOW);
    const state = updateTransitions(start, [{ id: 'r', title: 'Needs input', column: 'needs' }], NOW + 1000);
    const html = renderGhost(state.ghosts[0]!, NOW + 1000);
    expect(html).toContain('adlc-ghost-left');
    expect(html).toContain('title="Moved to Needs you"');
    const cueAt = html.indexOf('adlc-ghost-cue');
    const titleAt = html.indexOf('adlc-ghost-title');
    expect(cueAt).toBeLessThan(titleAt);
    const arrowAt = html.indexOf('←', cueAt);
    const iconAt = html.indexOf('<svg', cueAt);
    expect(arrowAt).toBeGreaterThan(cueAt);
    expect(iconAt).toBeGreaterThan(arrowAt);
  });

  test('the Just arrived shelf holds new cards above an Earlier divider, with a Mark seen button and pill', () => {
    const state = movedDone();
    const sections = buildSections([doneModel, olderDone, workingModel]);
    const html = renderBoardColumns(sections, { transitions: state, now: NOW + 1000 + 3 * 60000, selected: null });
    expect(html).toContain('Just arrived');
    expect(html).toContain('data-act="mark-seen"');
    expect(html).toContain('Mark seen');
    expect(html).toContain('M3.5 10.5 4.8 6l2 .6.7 3.2 3.8 1L10.4 4.8l2.2.6 3.1 6.5');
    expect(html).toContain('<path d="M3 19.5h18"/>');
    expect(html).not.toContain('m12 3 1.8 4.7L18.5 9.5');
    expect(html).toContain('data-shelf="done"');
    expect(html).toContain('from Working →');
    expect(html).toContain('>3m</span>');
    expect(html).toContain('data-arrival-id="done1"');
    expect(html).toContain('data-ghost-id="done1"');
    expect(html).toContain('>Earlier<');
    expect(html).toContain('Older win');
    expect(html).toContain('Still working');
  });

  test('the Earlier divider is omitted when the column has no older cards', () => {
    const state = movedDone();
    const onlySection = buildSections([doneModel]).filter((section) => section.id === 'done');
    const html = renderBoardColumns(onlySection, { transitions: state, now: NOW + 1000 });
    expect(html).toContain('Just arrived');
    expect(html).not.toContain('>Earlier<');
  });

  test('leftward arrivals show the left arrow pill', () => {
    const waiting = runModel({ ...base, run: 'w1', state: 'waiting', label: 'Needs you', title: 'Your call' }, null, NOW);
    const start = updateTransitions(emptyTransitionState(), [{ id: 'w1', title: 'Your call', column: 'working' }], NOW);
    const state = updateTransitions(start, [{ id: 'w1', title: 'Your call', column: 'needs' }], NOW + 1000);
    const html = renderBoardColumns(buildSections([waiting]), { transitions: state, now: NOW + 1000 });
    expect(html).toContain('← from Working');
  });

  test('the connector path leaves the ghost edge toward the card facing edge', () => {
    const ghost = { left: 500, right: 600, top: 100, height: 40 };
    const card = { left: 100, right: 200, top: 200, height: 50 };
    expect(connectorPath(ghost, card, 'right')).toMatch(/^M 600\.0 120\.0 C /);
    expect(connectorPath(ghost, card, 'right')).toMatch(/ 100\.0 225\.0$/);
    expect(connectorPath(ghost, card, 'left')).toMatch(/^M 500\.0 120\.0 C /);
    expect(connectorPath(ghost, card, 'left')).toMatch(/ 200\.0 225\.0$/);
  });
});

describe('moves of filtered cards', () => {
  // Done when 8: a hidden card draws no ghost and no arrival, and the move returns when shown again.
  // 'a' moved from Working to Done, so it has an arrival and a ghost.
  const start = updateTransitions(emptyTransitionState(), [{ id: 'a', title: 'A', column: 'working' }, { id: 'b', title: 'B', column: 'done' }], NOW);
  const moved = updateTransitions(start, [{ id: 'a', title: 'A', column: 'done' }, { id: 'b', title: 'B', column: 'done' }], NOW + 1000);
  const both = updateTransitions(
    updateTransitions(emptyTransitionState(), [{ id: 'a', title: 'A', column: 'working' }, { id: 'b', title: 'B', column: 'working' }], NOW),
    [{ id: 'a', title: 'A', column: 'done' }, { id: 'b', title: 'B', column: 'done' }],
    NOW + 1000,
  );
  test.each([
    ['the moved card shows', ['a', 'b'], ['a'], ['a']],
    ['a search that hides the moved card hides its ghost and arrival', ['b'], [], []],
    ['nothing on screen draws no move', [], [], []],
  ] as const)('%s', (_name, shown, ghosts, arrivals) => {
    const state = visibleTransitions(moved, new Set(shown));
    expect(state.ghosts.map((g) => g.id)).toEqual([...ghosts]);
    expect(Object.keys(state.arrivals)).toEqual([...arrivals]);
    // The tracker keeps the move, so clearing the filter shows it again.
    expect(moved.ghosts.map((g) => g.id)).toEqual(['a']);
    expect(Object.keys(moved.arrivals)).toEqual(['a']);
  });
  test.each([
    ['a hidden mover leaves a visible mover on screen', ['b'], ['b'], ['b']],
    ['all shown cards keep both moves', ['a', 'b'], ['a', 'b'], ['a', 'b']],
    ['no shown cards leave no move', [], [], []],
  ] as const)('two movers: %s', (_name, shown, ghosts, arrivals) => {
    const state = visibleTransitions(both, new Set(shown));
    expect(state.ghosts.map((g) => g.id)).toEqual([...ghosts]);
    expect(Object.keys(state.arrivals)).toEqual([...arrivals]);
    // Neither the tracker nor the other card's move changes when the filter changes.
    expect(both.ghosts.map((g) => g.id)).toEqual(['a', 'b']);
    expect(Object.keys(both.arrivals)).toEqual(['a', 'b']);
  });
  test('clearing the search shows the hidden move again', () => {
    const hidden = visibleTransitions(both, new Set(['a']));
    expect(hidden.ghosts.map((g) => g.id)).toEqual(['a']);
    expect(Object.keys(hidden.arrivals)).toEqual(['a']);
    const cleared = visibleTransitions(both, new Set(['a', 'b']));
    expect(cleared.ghosts.map((g) => g.id)).toEqual(['a', 'b']);
    expect(Object.keys(cleared.arrivals)).toEqual(['a', 'b']);
    expect(cleared).toBe(both);
  });
});
