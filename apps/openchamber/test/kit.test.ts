// The shared kit's case table, run against the ADLC extension's copy of the kit (parity with Control Tower).
import { describe, expect, test } from 'bun:test';
import cases from '../kit/cases.json' with { type: 'json' };
import { buildBoard, deriveState } from '../kit/derive-state.ts';
import { badgeCount, statusLine } from '../kit/status-line.ts';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import states from '../kit/states.json' with { type: 'json' };
import { renderCard } from '../kit/card.ts';

const now = cases.now;

describe('ADLC kit copy: cases.json', () => {
  for (const row of cases.cases as Array<any>) {
    test(row.name, () => {
      const s = { id: 's', title: 'A chat', parentId: null, archivedAt: null, activity: 'idle', outcome: null, unread: false, tool: null, updatedAt: now - 60000, ...row.session };
      const asks: Record<string, any[]> = {};
      if (row.asks) asks[s.id] = row.asks.map((a: any) => ({ sessionId: s.id, ...a }));
      const failures = row.failures ? Object.fromEntries(Object.entries(row.failures).map(([id, f]: any) => [id, { sessionId: id, ...f }])) : undefined;
      const d = deriveState(s, { asks, failures, snoozes: row.snoozes, now });
      if (row.expect === null) {
        expect(d).toBeNull();
        return;
      }
      const e = row.expect;
      expect(d).not.toBeNull();
      if (e.state !== undefined) expect(d!.state).toBe(e.state);
      if (e.reason !== undefined) expect(d!.reason).toBe(e.reason);
      if (e.reasonLength !== undefined) expect(d!.reason.length).toBeLessThanOrEqual(e.reasonLength);
      if (e.since !== undefined) expect(d!.since).toBe(e.since);
      if (e.snoozed !== undefined) expect(d!.snoozed).toBe(e.snoozed);
      if ('snoozeUntil' in e) expect(d!.snoozeUntil ?? null).toBe(e.snoozeUntil ?? null);
    });
  }
  for (const row of cases.boardCases as Array<any>) {
    test(`board: ${row.name}`, () => {
      const board = buildBoard(row.sessions.map((s: any) => ({ id: 's', title: 'A chat', parentId: null, archivedAt: null, activity: 'idle', outcome: null, unread: false, tool: null, updatedAt: now - 60000, ...s })), { now, childChats: row.childChats });
      expect(board.counts).toEqual(row.expect.counts);
      expect(board.cards.map((c) => c.root.id)).toEqual(row.expect.roots);
    });
  }
  test('status line and badge are the shared ones', () => {
    expect(statusLine({ needs: 2, failed: 1, working: 3 })).toBe('2 need you · 1 failed · 3 working');
    expect(statusLine({ needs: 0, failed: 0, working: 0 })).toBe('All quiet');
    expect(badgeCount({ needs: 2 })).toBe(2);
  });
  test('every icon the kit names is bundled', () => {
    const names = new Set<string>();
    for (const s of Object.values(states.states)) names.add((s as any).icon);
    for (const i of Object.values(states.aux)) names.add(i as string);
    for (const name of names) expect(existsSync(join(import.meta.dir, '..', 'kit', 'icons', `${name}.svg`))).toBe(true);
  });
});

describe('kit card meter label', () => {
  const base = { id: 'r1', targetId: 's1', state: 'working', tone: 'info', icon: 'loader-4-line', title: 'Working run', meta: 'repo · branch', reason: 'Working', reasonTone: 'default' } as any;
  test('shows context by default and no label when contextLabel is null', () => {
    expect(renderCard({ ...base, contextPct: 50, live: '50%' })).toContain('ct-ctx-label');
    const bare = renderCard({ ...base, contextPct: 50, contextLabel: null, live: '50% · P4 Build' });
    expect(bare).not.toContain('ct-ctx-label');
    expect(bare).not.toContain('ct-card-ico');
    expect(bare).toContain('50% · P4 Build');
    expect(renderCard(base, { showIcon: true })).toContain('ct-card-ico');
  });
  test('an empty reason keeps its line so the card keeps its height', () => {
    const bare = renderCard({ ...base, reason: '', contextPct: 50, contextLabel: null, live: '50% · P4 Build' });
    expect(bare).toContain('<div class="ct-card-reason ct-reason-default"></div>');
  });
  test('the meta icon takes its colour from the card model, with the kit default otherwise', () => {
    expect(renderCard({ ...base, metaIcon: 'folder-line' })).toContain('<span class="ct-card-meta-ico">');
    expect(renderCard({ ...base, metaIcon: 'folder-line', metaIconColor: '#e5484d' })).toContain('<span class="ct-card-meta-ico" style="color:#e5484d">');
  });
});

describe('kit card repository colour', () => {
  const model = {
    id: 'r1', targetId: 's1', state: 'done', tone: 'success', icon: 'checkbox-circle-line',
    title: 'Done run', meta: 'billing-api · 2h', metaIcon: 'folder-line', metaIconColor: '#30a46c',
    reason: '', reasonTone: 'default',
  } as any;
  test('the folder icon uses the repository colour and cards carry no left accent bar', () => {
    const html = renderCard(model);
    expect(html).toContain('style="color:#30a46c"');
    expect(html).not.toContain('ct-card-accent');
    expect(html).not.toContain('ct-card-accented');
  });
});

describe('kit card unread', () => {
  const model = {
    id: 'r1', targetId: 's1', state: 'done', tone: 'success', icon: 'checkbox-circle-line',
    title: 'Done run', meta: 'repo · branch', reason: '', reasonTone: 'default',
  } as any;
  const css = readFileSync(join(import.meta.dir, '..', 'kit', 'tokens.css'), 'utf8');
  const dotRule = css.match(/\.ct-unread-dot\s*\{[^}]*\}/)?.[0] ?? '';
  const pulseKeyframes = css.match(/@keyframes\s+ct-unread-pulse\s*\{(?:[^{}]|\{[^{}]*\})*\}/)?.[0] ?? '';
  const reducedMotion = css.match(/@media\s*\(prefers-reduced-motion:\s*reduce\)\s*\{\s*\.ct-unread-dot\s*\{[^}]*\}\s*\}/)?.[0] ?? '';
  test('the unread dot fades slowly', () => {
    expect(dotRule).toMatch(/animation:[^;]*\bct-unread-pulse\b/);
    expect(dotRule).toMatch(/animation:[^;]*\b3\.2s\b/);
    expect(dotRule).toMatch(/animation:[^;]*\bease-in-out\b/);
    expect(dotRule).toMatch(/animation:[^;]*\binfinite\b/);
    expect(pulseKeyframes).toMatch(/0%,\s*100%\s*\{\s*opacity:\s*1\s*;\s*\}/);
    expect(pulseKeyframes).toMatch(/50%\s*\{\s*opacity:\s*0\.45\s*;\s*\}/);
  });
  test('the unread dot stays still under reduced motion', () => {
    expect(reducedMotion).toMatch(/@media\s*\(prefers-reduced-motion:\s*reduce\)/);
    expect(reducedMotion).toMatch(/\.ct-unread-dot\s*\{[^}]*animation:\s*none\s*;?[^}]*\}/);
  });
  test('the bundles carry the unread dot rules', () => {
    expect(dotRule).not.toBe('');
    expect(pulseKeyframes).not.toBe('');
    expect(reducedMotion).not.toBe('');
    for (const surface of ['page', 'panel']) {
      // adlc-lint-ignore test-reads-source-file -- The test checks that the built page and panel bundles embed the shared kit styles.
      const bundle = readFileSync(join(import.meta.dir, '..', 'ui', surface, 'main.js'), 'utf8');
      expect(bundle).toContain(dotRule);
      expect(bundle).toContain(pulseKeyframes);
      expect(bundle).toContain(reducedMotion);
    }
  });
  test('a card whose only chip is Unread shows a dot before the title and no Unread chip', () => {
    const html = renderCard({ ...model, chips: [{ kind: 'unread', label: 'Unread' }] });
    const dot = html.match(/<span class="ct-unread-dot"[^>]*>/)?.[0] ?? '';
    expect(dot).toContain('role="img"');
    expect(dot).toContain('aria-label="Unread"');
    expect(html).not.toContain('ct-chip');
    const dotAt = html.indexOf('ct-unread-dot');
    const titleAt = html.indexOf('ct-card-title');
    expect(dotAt).toBeGreaterThan(-1);
    expect(titleAt).toBeGreaterThan(dotAt);
  });
  test('a card with other chips keeps Unread among them and shows no dot', () => {
    const html = renderCard({
      ...model,
      chips: [
        { kind: 'unread', label: 'Unread' },
        { kind: 'change', label: '#12', url: 'https://example.test/pr/12' },
      ],
    });
    expect(html).not.toContain('ct-unread-dot');
    expect(html).toContain('ct-chip ct-chip-unread');
    expect(html).toContain('<span>Unread</span>');
    expect(html).toContain('#12');
  });
});

describe('kit card archive control', () => {
  const model = {
    id: 'r1', targetId: 's1', state: 'done', tone: 'success', icon: 'checkbox-circle-line',
    title: 'Done run', meta: 'repo · branch · 2h', reason: 'Done in 2h', reasonTone: 'default',
    archive: { label: 'Archive chat', deleteLabel: 'Delete chat', act: 'archive-run' },
  } as any;
  test('Done cards show an archive button and no snooze', () => {
    const html = renderCard(model);
    expect(html).toContain('data-act="archive-run"');
    expect(html).toContain('aria-label="Archive chat"');
    expect(html).toContain('M3 10H2V4.00293');
    expect(html).not.toContain('data-act="snooze"');
    expect(html).not.toContain('zzz-line');
  });
  test('holding Shift arms the button as a red delete', () => {
    const html = renderCard({ ...model, archive: { ...model.archive, armed: true } });
    expect(html).toContain('ct-delete-armed');
    expect(html).toContain('M17 6H22V8H20V21');
    expect(html).toContain('aria-label="Delete chat"');
  });
});
