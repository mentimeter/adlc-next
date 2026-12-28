// Pure client-side tracking of column moves, unseen arrivals and departure ghosts.
import { COLUMN_META, COLUMN_ORDER } from './model.ts';
import type { ColumnId } from './model.ts';

export const GHOST_TTL_MS = 25_000;
export const GHOST_MAX_PER_COLUMN = 3;
export const SHELF_COLUMNS: ReadonlySet<ColumnId> = new Set<ColumnId>(['needs', 'failed', 'done', 'stopped']);

export type ColumnDirection = 'left' | 'right';

export type BoardCardRef = { id: string; title: string; column: ColumnId };

export type Arrival = {
  id: string;
  title: string;
  column: ColumnId;
  from: ColumnId;
  direction: ColumnDirection;
  at: number;
};

export type Ghost = {
  id: string;
  title: string;
  from: ColumnId;
  to: ColumnId;
  direction: ColumnDirection;
  at: number;
  expiresAt: number;
  /** The card's slot in its previous column, so the stub stays where the card was. */
  index: number;
};

export type TransitionState = {
  initialized: boolean;
  columns: Record<string, ColumnId>;
  order: Partial<Record<ColumnId, string[]>>;
  arrivals: Record<string, Arrival>;
  ghosts: Ghost[];
};

const COLUMN_RANK = new Map<ColumnId, number>(COLUMN_ORDER.map((id, index) => [id, index]));

export function emptyTransitionState(): TransitionState {
  return { initialized: false, columns: {}, order: {}, arrivals: {}, ghosts: [] };
}

/** Left means the card went to a lower-indexed column (Working -> Needs you); right means higher. */
export function columnDirection(from: ColumnId, to: ColumnId): ColumnDirection {
  return (COLUMN_RANK.get(to) ?? 0) < (COLUMN_RANK.get(from) ?? 0) ? 'left' : 'right';
}

export function isShelfColumn(column: ColumnId): boolean {
  return SHELF_COLUMNS.has(column);
}

/** Compare the board's cards with the previous snapshot. The first snapshot only seeds state. */
export function updateTransitions(
  state: TransitionState,
  cards: ReadonlyArray<BoardCardRef>,
  now: number,
  options: { ttlMs?: number; maxPerColumn?: number } = {},
): TransitionState {
  const ttlMs = options.ttlMs ?? GHOST_TTL_MS;
  const maxPerColumn = options.maxPerColumn ?? GHOST_MAX_PER_COLUMN;
  const columns: Record<string, ColumnId> = {};
  const order: Partial<Record<ColumnId, string[]>> = {};
  const arrivals: Record<string, Arrival> = {};
  let ghosts = state.ghosts.filter((ghost) => ghost.expiresAt > now);

  if (!state.initialized) {
    for (const card of cards) {
      columns[card.id] = card.column;
      (order[card.column] ??= []).push(card.id);
    }
    return { initialized: true, columns, order, arrivals, ghosts: [] };
  }

  const previousColumns = state.columns;
  const present = new Set<string>();
  for (const card of cards) {
    present.add(card.id);
    const previous = previousColumns[card.id];
    columns[card.id] = card.column;
    (order[card.column] ??= []).push(card.id);
    if (!previous) continue;
    const existing = state.arrivals[card.id];
    if (existing && existing.column === card.column) {
      arrivals[card.id] = { ...existing, title: card.title };
      continue;
    }
    if (previous === card.column) continue;
    const direction = columnDirection(previous, card.column);
    arrivals[card.id] = { id: card.id, title: card.title, column: card.column, from: previous, direction, at: now };
    const oldIndex = state.order[previous]?.indexOf(card.id) ?? -1;
    ghosts = ghosts.filter((ghost) => ghost.id !== card.id);
    ghosts.push({
      id: card.id,
      title: card.title,
      from: previous,
      to: card.column,
      direction,
      at: now,
      expiresAt: now + ttlMs,
      index: oldIndex < 0 ? 0 : oldIndex,
    });
  }

  // Cards that left the board entirely stop being tracked, including their arrival and ghost.
  const gone = new Set<string>();
  for (const id of Object.keys(previousColumns)) if (!present.has(id)) gone.add(id);
  for (const id of gone) {
    delete arrivals[id];
    ghosts = ghosts.filter((ghost) => ghost.id !== id);
  }

  // Keep the newest few ghosts per source column so a busy burst stays tidy.
  const counts = new Map<ColumnId, number>();
  const kept: Ghost[] = [];
  for (const ghost of [...ghosts].sort((a, b) => b.at - a.at || a.id.localeCompare(b.id))) {
    const count = counts.get(ghost.from) ?? 0;
    if (count >= maxPerColumn) continue;
    counts.set(ghost.from, count + 1);
    kept.push(ghost);
  }
  ghosts = kept.sort((a, b) => b.at - a.at || a.id.localeCompare(b.id));

  return { initialized: true, columns, order, arrivals, ghosts };
}

/** Drop ghosts whose time ran out. */
export function expireGhosts(state: TransitionState, now: number): TransitionState {
  if (!state.ghosts.some((ghost) => ghost.expiresAt <= now)) return state;
  return { ...state, ghosts: state.ghosts.filter((ghost) => ghost.expiresAt > now) };
}

/** Keep a hovered ghost for the time it is paused. */
export function extendGhost(state: TransitionState, id: string, milliseconds: number): TransitionState {
  if (milliseconds <= 0 || !state.ghosts.some((ghost) => ghost.id === id)) return state;
  return { ...state, ghosts: state.ghosts.map((ghost) => (ghost.id === id ? { ...ghost, expiresAt: ghost.expiresAt + milliseconds } : ghost)) };
}

/** A card was opened or marked seen: it leaves the shelf and its ghost goes at once. */
export function markSeen(state: TransitionState, id: string): TransitionState {
  if (!(id in state.arrivals) && !state.ghosts.some((ghost) => ghost.id === id)) return state;
  const arrivals = { ...state.arrivals };
  delete arrivals[id];
  return { ...state, arrivals, ghosts: state.ghosts.filter((ghost) => ghost.id !== id) };
}

/** Mark every arrived card in one column as seen; its ghost leaves at once too. */
export function markColumnSeen(state: TransitionState, column: ColumnId): TransitionState {
  const ids = new Set<string>();
  const arrivals: Record<string, Arrival> = {};
  for (const [id, arrival] of Object.entries(state.arrivals)) {
    if (arrival.column === column) ids.add(id);
    else arrivals[id] = arrival;
  }
  const ghosts = state.ghosts.filter((ghost) => !ids.has(ghost.id) && ghost.to !== column);
  if (!ids.size && ghosts.length === state.ghosts.length) return state;
  return { ...state, arrivals, ghosts };
}

export function arrivalsInColumn(state: TransitionState, column: ColumnId): Arrival[] {
  return Object.values(state.arrivals)
    .filter((arrival) => arrival.column === column)
    .sort((a, b) => b.at - a.at || a.id.localeCompare(b.id));
}

/** The moves to draw for the cards on screen: a card that the filters hide shows no ghost and no
 *  arrival. The tracker itself keeps them, so they come back when the filter is cleared. */
export function visibleTransitions(state: TransitionState, shownIds: ReadonlySet<string>): TransitionState {
  const arrivals = Object.fromEntries(Object.entries(state.arrivals).filter(([id]) => shownIds.has(id)));
  const ghosts = state.ghosts.filter((ghost) => shownIds.has(ghost.id));
  if (ghosts.length === state.ghosts.length && Object.keys(arrivals).length === Object.keys(state.arrivals).length) return state;
  return { ...state, arrivals, ghosts };
}

export function ghostsInColumn(state: TransitionState, column: ColumnId): Ghost[] {
  return state.ghosts.filter((ghost) => ghost.from === column);
}

export function ghostFor(state: TransitionState, id: string): Ghost | undefined {
  return state.ghosts.find((ghost) => ghost.id === id);
}

export function ghostLabel(ghost: Pick<Ghost, 'to'>): string {
  return `Moved to ${COLUMN_META[ghost.to].title}`;
}

export function arrivalPillText(from: ColumnId, direction: ColumnDirection): string {
  const source = COLUMN_META[from].title;
  return direction === 'left' ? `← from ${source}` : `from ${source} →`;
}
