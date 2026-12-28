// The card menu: which chat it acts on, what it draws, where it goes and how keys move in it.
import { describe, expect, test } from 'bun:test';
import { Window } from 'happy-dom';
import { buildCardMenu, cardMenuSession, menuIndexAfter, menuPlacement, touchMoved } from '../src/shared/card-menu.ts';

describe('card menu', () => {
  test.each([
    ['a chat card uses its own chat', 'chat:ses_chat', null, 'ses_chat'],
    ['a run card uses the run chat', 'T-1', { session: { open: 'ses_run' } }, 'ses_run'],
    ['a waiting run still uses the run chat, not the leader', 'T-2', { session: { open: 'ses_run', leader: 'ses_lead' } }, 'ses_run'],
    ['a run without a chat has none', 'T-3', { session: null }, ''],
    ['an unknown run has none', 'T-4', undefined, ''],
  ] as const)('%s', (_name, cardId, run, want) => {
    expect(cardMenuSession(cardId, run)).toBe(want);
  });

  test.each([
    ['with a chat', 'ses_x', false],
    ['without a chat', '', true],
  ] as const)('draws the five items in order %s', (_name, sessionId, disabled) => {
    const doc = new Window().document as unknown as Document;
    const menu = buildCardMenu(doc, 'T-1', sessionId);
    expect(menu.getAttribute('role')).toBe('menu');
    expect(menu.getAttribute('data-session')).toBe(sessionId);
    const items = [...menu.querySelectorAll('[role="menuitem"]')];
    expect(items.map((item) => [item.getAttribute('data-menu-act'), item.textContent])).toEqual([
      ['rename', 'Rename'],
      ['export-json', 'Export JSON'],
      ['copy-session-id', 'Copy session ID'],
      ['archive', 'Archive'],
      ['delete', 'Delete'],
    ]);
    const chatActs = new Set(['rename', 'export-json', 'copy-session-id']);
    for (const item of items) {
      const needsChat = chatActs.has(item.getAttribute('data-menu-act') ?? '');
      expect(item.getAttribute('aria-disabled')).toBe(needsChat && disabled ? 'true' : null);
    }
  });

  const menu = { width: 200, height: 80 };
  const view = { width: 800, height: 600 };
  test.each([
    ['at the pointer', 100, 100, { left: 100, top: 100 }],
    ['moved left at the right edge', 750, 100, { left: 592, top: 100 }],
    ['moved up at the bottom edge', 100, 590, { left: 100, top: 512 }],
    ['kept off the top left corner', -20, 2, { left: 8, top: 8 }],
  ] as const)('places the menu %s', (_name, x, y, want) => {
    expect(menuPlacement(x, y, menu, view)).toEqual(want);
  });

  test.each([
    ['ArrowDown', -1, 0],
    ['ArrowDown', 0, 1],
    ['ArrowDown', 1, 0],
    ['ArrowUp', -1, 1],
    ['ArrowUp', 0, 1],
    ['Home', 1, 0],
    ['End', 0, 1],
    ['a', 0, null],
  ] as const)('%s from item %d goes to %p', (key, from, want) => {
    expect(menuIndexAfter(key, from, 2)).toBe(want);
  });

  test.each([
    [3, 4, false],
    [6, 6, true],
  ] as const)('a touch that moves %d,%d scrolls: %p', (dx, dy, want) => {
    expect(touchMoved(dx, dy)).toBe(want);
  });
});
