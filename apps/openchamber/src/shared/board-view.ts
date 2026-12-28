// Directional board rendering: repo accents, the Just arrived shelf, Earlier divider and ghost stubs.
import { toneClass } from '../../kit/card.ts';
import { sectionTitle } from '../../kit/columns.ts';
import type { Section } from '../../kit/columns.ts';
import { esc, icon } from '../../kit/icon.ts';
import type { CardModel } from '../../kit/types.ts';
import { renderCardView } from './card-view.ts';
import { COLUMN_META, formatAge } from './model.ts';
import type { BoardCardModel, ColumnId } from './model.ts';
import {
  GHOST_TTL_MS,
  arrivalPillText,
  arrivalsInColumn,
  ghostLabel,
  ghostsInColumn,
  isShelfColumn,
} from './transitions.ts';
import type { Arrival, Ghost, TransitionState } from './transitions.ts';

export type BoardRenderOptions = {
  transitions: TransitionState;
  now: number;
  selected?: string | null;
};

function cardHtml(model: CardModel, section: Section, options: BoardRenderOptions): string {
  return renderCardView(model as BoardCardModel, {
    selected: options.selected === model.id,
    showIcon: section.cardIcon === true,
  });
}

/** One card on the shelf: soft glow, directional transition pill with relative age. */
export function renderArrivalCard(model: CardModel, arrival: Arrival, section: Section, options: BoardRenderOptions): string {
  const source = COLUMN_META[arrival.from];
  const age = formatAge(options.now - arrival.at);
  const pill = arrivalPillText(arrival.from, arrival.direction);
  return `<div class="adlc-arrived" data-arrival-id="${esc(model.id)}" data-arrival-from="${esc(arrival.from)}" data-arrival-direction="${arrival.direction}">
  <div class="adlc-arrival-pill ${toneClass(source.tone)}" title="Moved from ${esc(source.title)}"><span class="adlc-arrival-pill-text">${esc(pill)}</span><span class="adlc-arrival-age" aria-label="${esc(age)} old">${esc(age)}</span></div>
  ${cardHtml(model, section, options)}
</div>`;
}

/** Option B departure stub: arrow plus the destination column's icon at the edge it moved toward. */
export function renderGhost(ghost: Ghost, now: number): string {
  const destination = COLUMN_META[ghost.to];
  const label = ghostLabel(ghost);
  const cueText = ghost.direction === 'left'
    ? `<span class="adlc-ghost-arrow" aria-hidden="true">←</span>${icon(destination.icon)}`
    : `${icon(destination.icon)}<span class="adlc-ghost-arrow" aria-hidden="true">→</span>`;
  const cue = `<span class="adlc-ghost-cue ${toneClass(destination.tone)}" aria-hidden="true">${cueText}</span>`;
  const title = `<span class="adlc-ghost-title">${esc(ghost.title)}</span>`;
  const body = ghost.direction === 'left' ? `${cue}${title}` : `${title}${cue}`;
  const elapsed = Math.max(0, Math.min(GHOST_TTL_MS, now - ghost.at));
  return `<div class="adlc-ghost adlc-ghost-${ghost.direction} adlc-ghost-to-${ghost.to}" data-ghost-id="${esc(ghost.id)}" data-ghost-from="${esc(ghost.from)}" data-ghost-to="${esc(ghost.to)}" data-ghost-direction="${ghost.direction}" data-ghost-dest="${esc(destination.title)}" role="note" title="${esc(label)}" aria-label="${esc(label)}">${body}<span class="adlc-ghost-decay" aria-hidden="true" style="animation-duration:${GHOST_TTL_MS}ms;animation-delay:-${elapsed}ms"></span></div>`;
}

type SlotEntry<T> = { kind: 'model'; model: T } | { kind: 'ghost'; ghost: Ghost };

function slotEntries(models: CardModel[], ghosts: Ghost[]): SlotEntry<CardModel>[] {
  const at = new Map<number, Ghost[]>();
  for (const ghost of ghosts) {
    const slot = Math.max(0, Math.min(ghost.index, models.length));
    const list = at.get(slot) ?? [];
    list.push(ghost);
    at.set(slot, list);
  }
  const entries: SlotEntry<CardModel>[] = [];
  for (let slot = 0; slot <= models.length; slot++) {
    for (const ghost of (at.get(slot) ?? []).sort((a, b) => b.at - a.at || a.id.localeCompare(b.id))) {
      entries.push({ kind: 'ghost', ghost });
    }
    if (slot < models.length) entries.push({ kind: 'model', model: models[slot]! });
  }
  return entries;
}

function renderBoardSection(section: Section, options: BoardRenderOptions): string {
  const column = section.id as ColumnId;
  const count = section.models.length;
  const shelfAllowed = isShelfColumn(column);
  const arrivals = shelfAllowed ? arrivalsInColumn(options.transitions, column) : [];
  const byId = new Map(section.models.map((model) => [model.id, model]));
  const arrived = arrivals.flatMap((arrival) => {
    const model = byId.get(arrival.id);
    return model ? [{ arrival, model }] : [];
  });
  const arrivedIds = new Set(arrived.map(({ model }) => model.id));
  const rest = section.models.filter((model) => !arrivedIds.has(model.id));
  const ghosts = ghostsInColumn(options.transitions, column);

  const landingPlane = '<svg class="ct-i" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3.5 10.5 4.8 6l2 .6.7 3.2 3.8 1L10.4 4.8l2.2.6 3.1 6.5 3.6 1a1.55 1.55 0 0 1 1.05 1.9c-.22.8-1.05 1.25-1.85 1.03L4.3 12a1.15 1.15 0 0 1-.8-1.5Z"/><path d="M3 19.5h18"/></svg>';
  const shelf = arrived.length
    ? `<div class="adlc-shelf" data-shelf="${esc(column)}">
  <div class="adlc-shelf-head"><span class="adlc-shelf-title">${landingPlane}<span>Just arrived</span></span><button type="button" class="adlc-shelf-seen" data-act="mark-seen" data-id="${esc(column)}" aria-label="Mark Just arrived in ${esc(section.title)} as seen">Mark seen</button></div>
  <div class="adlc-shelf-cards">${arrived.map(({ arrival, model }) => renderArrivalCard(model, arrival, section, options)).join('')}</div>
</div>`
    : '';
  const earlier = arrived.length && rest.length ? `<div class="adlc-earlier" role="separator"><span>Earlier</span></div>` : '';
  const body = slotEntries(rest, ghosts)
    .map((entry) => (entry.kind === 'ghost' ? renderGhost(entry.ghost, options.now) : cardHtml(entry.model, section, options)))
    .join('');
  const foot = section.footer ? `<div class="ct-col-foot">${esc(section.footer)}</div>` : '';
  return `<section class="ct-col" data-col="${esc(section.id)}" role="listitem">${sectionTitle(section, count)}<div class="ct-col-body">${shelf}${earlier}${body}</div>${foot}</section>`;
}

export function renderBoardColumns(sections: Section[], options: BoardRenderOptions): string {
  return `<div class="ct-cols" role="list">${sections.map((section) => renderBoardSection(section, options)).join('')}</div>`;
}

export type RectLike = { left: number; right: number; top: number; height: number };

/** The dashed Bezier path from the ghost's departing edge to the card's facing edge. */
export function connectorPath(ghost: RectLike, card: RectLike, direction: 'left' | 'right'): string {
  const left = direction === 'left';
  const x1 = left ? ghost.left : ghost.right;
  const y1 = ghost.top + ghost.height / 2;
  const x2 = left ? card.right : card.left;
  const y2 = card.top + card.height / 2;
  const bend = Math.max(24, Math.abs(x2 - x1) * 0.45);
  const c1 = x1 + (left ? -bend : bend);
  const c2 = x2 + (left ? bend : -bend);
  return `M ${x1.toFixed(1)} ${y1.toFixed(1)} C ${c1.toFixed(1)} ${y1.toFixed(1)}, ${c2.toFixed(1)} ${y2.toFixed(1)}, ${x2.toFixed(1)} ${y2.toFixed(1)}`;
}

/** Interactive board items pause live redraws while the pointer rests on them. */
export const INTERACTIVE_BOARD_SELECTOR = '.ct-card, .adlc-ghost, .adlc-shelf-seen';

export function isInteractiveBoardTarget(target: { closest?: (selector: string) => unknown } | null | undefined): boolean {
  return Boolean(target?.closest?.(INTERACTIVE_BOARD_SELECTOR));
}

export type FlipCardState = { left: number; top: number; column: string; inShelf: boolean };
export type FlipMovePlan = {
  dx: number;
  dy: number;
  movedColumn: boolean;
  folded: boolean;
  translate: boolean;
  fade: boolean;
  landed: boolean;
  raise: boolean;
};

/** Decide the FLIP motion for one card: any moved sibling/reorder glides; progress ticks stay still. */
export function planFlipMove(before: FlipCardState, after: FlipCardState, reducedMotion: boolean): FlipMovePlan | null {
  const dx = before.left - after.left;
  const dy = before.top - after.top;
  const movedColumn = before.column !== after.column && !!before.column && !!after.column;
  const folded = !movedColumn && before.inShelf !== after.inShelf;
  const moved = Math.abs(dx) > 1 || Math.abs(dy) > 1;
  if (reducedMotion) {
    if (!movedColumn && !folded) return null;
    return { dx, dy, movedColumn, folded, translate: false, fade: true, landed: false, raise: false };
  }
  if (!moved && !movedColumn) return null;
  return {
    dx,
    dy,
    movedColumn,
    folded,
    translate: moved,
    fade: false,
    landed: movedColumn,
    raise: movedColumn && moved,
  };
}
