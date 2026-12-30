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
    const menu = buildCardMenu(doc, 'chat:ses_card', sessionId);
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

  test('card menu lists run actions', () => {
    const doc = new Window().document as unknown as Document;
    const labels = (menu: HTMLElement): Array<[string, string]> =>
      [...menu.querySelectorAll('[role="menuitem"]')].map((item) => [item.getAttribute('data-menu-act') ?? '', item.textContent ?? '']);
    const tail: Array<[string, string]> = [
      ['rename', 'Rename'],
      ['export-json', 'Export JSON'],
      ['copy-session-id', 'Copy session ID'],
      ['archive', 'Archive'],
      ['delete', 'Delete'],
    ];
    const cases: Array<[{ canStop?: boolean; canResume?: boolean }, Array<[string, string]>]> = [
      [{ canStop: true, canResume: false }, [['stop', 'Stop'], ['replay', 'Replay'], ['why', 'Why']]],
      [{ canStop: false, canResume: true }, [['resume', 'Resume'], ['replay', 'Replay'], ['why', 'Why']]],
      [{ canStop: true, canResume: true }, [['stop', 'Stop'], ['resume', 'Resume'], ['replay', 'Replay'], ['why', 'Why']]],
      [{}, [['replay', 'Replay'], ['why', 'Why']]],
    ];
    for (const [abilities, head] of cases) {
      const menu = buildCardMenu(doc, 'T-1', 'ses_run', abilities);
      expect(labels(menu)).toEqual([...head, ...tail]);
    }
    // Chat card menus do not change.
    expect(labels(buildCardMenu(doc, 'chat:ses_chat', 'ses_chat', { canStop: true, canResume: true }))).toEqual(tail);
    // Stop and Resume ask before they act, and run actions need no chat.
    const confirm = buildCardMenu(doc, 'T-1', '', { canStop: true, canResume: true });
    const byAct = new Map([...confirm.querySelectorAll<HTMLElement>('[role="menuitem"]')].map((item) => [item.dataset.menuAct, item]));
    expect(byAct.get('stop')?.dataset.confirm).toBe('Stop this run?');
    expect(byAct.get('resume')?.dataset.confirm).toBe('Resume this run?');
    for (const [act, item] of byAct) {
      const needsChat = ['rename', 'export-json', 'copy-session-id'].includes(act ?? '');
      expect(item.getAttribute('aria-disabled')).toBe(needsChat ? 'true' : null);
    }
  });

  const goneTitle = "This run's chat is gone";
  const goneDisabled = ['rename', 'export-json'];
  const allMenus = ['stop', 'resume', 'replay', 'why', 'rename', 'export-json', 'copy-session-id', 'archive', 'delete'];
  test.each([
    ['gone chat disables Rename and Export JSON', true, goneDisabled, goneDisabled],
    ['gone chat keeps the other items enabled', true, allMenus.filter((act) => !goneDisabled.includes(act)), []],
    ['live chat keeps every item enabled', false, allMenus, []],
  ] as const)('%s', (_name, sessionGone, checkedActs, disabledActs) => {
    const doc = new Window().document as unknown as Document;
    const menu = buildCardMenu(doc, 'T-1', 'ses_run', { canStop: true, canResume: true, sessionGone });
    const byAct = new Map(
      [...menu.querySelectorAll<HTMLElement>('[role="menuitem"]')].map((item) => [item.dataset.menuAct ?? '', item]),
    );
    for (const act of checkedActs) {
      const item = byAct.get(act);
      const disabled = (disabledActs as readonly string[]).includes(act);
      expect(item?.getAttribute('aria-disabled')).toBe(disabled ? 'true' : null);
      expect(item?.title).toBe(disabled ? goneTitle : '');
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
