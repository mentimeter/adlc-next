import states from './states.json' with { type: 'json' };
import type {
  Board,
  BoardCard,
  BoardCounts,
  SessionLike,
  DeriveContext,
  Derived,
  OpenAsk,
  SnoozeEntry,
  StateId,
} from './types.ts';

type StateMeta = { label: string; icon: string; tone: string };

const ORDER = states.order as StateId[];
const STATES = states.states as Record<StateId, StateMeta>;

export function stateMeta(state: StateId): { label: string; icon: string; tone: string } {
  return STATES[state];
}

export function stateOrder(state: StateId): number {
  return ORDER.indexOf(state);
}

/** The stronger of two states by the shared order Needs you > Failed > Working > Your turn > Quiet. */
export function strongest(a: StateId, b: StateId): StateId {
  return stateOrder(a) <= stateOrder(b) ? a : b;
}

function clip(text: string, max = 120): string {
  const clean = text.replace(/\s+/g, ' ').trim();
  return clean.length > max ? clean.slice(0, max - 1) + '…' : clean;
}

function currentAsk(asks: OpenAsk[] | undefined, kind: OpenAsk['kind']): OpenAsk | undefined {
  if (!asks || !asks.length) return undefined;
  const matching = asks.filter((ask) => ask.kind === kind);
  if (!matching.length) return undefined;
  // The one that has waited longest.
  return matching.reduce((a, b) => (b.since < a.since ? b : a));
}

export function permissionReason(ask?: OpenAsk): string {
  if (!ask || !ask.permission) return 'Waiting for your permission';
  const { action, message, resources } = ask.permission;
  const detail = message?.trim() || (resources && resources[0] ? resources[0] : '');
  return clip(detail ? `Asks for permission: ${action} · ${detail}` : `Asks for permission: ${action}`);
}

export function questionReason(ask?: OpenAsk): string {
  if (!ask || !ask.question) return 'Waiting for your answer';
  const { title, formKind } = ask.question;
  if (formKind === 'page') return clip(title ? `Shows a page to answer: ${title}` : 'Shows a page to answer');
  return clip(title ? `Asks a question: ${title}` : 'Waiting for your answer');
}

/**
 * One chat's state from OpenChamber's session record plus what the service knows
 * (open asks, journalled failures) and the person's snoozes. Null for archived chats.
 */
export function deriveState(session: SessionLike, ctx: DeriveContext = {}): Derived | null {
  if (session.archivedAt != null) return null;
  const now = ctx.now ?? Date.now();
  const asks = ctx.asks?.[session.id];
  const failure = ctx.failures?.[session.id];
  const activity = session.activity ?? 'unknown';

  let state: StateId;
  let reason: string;
  let since: number;
  let ask: OpenAsk | undefined;

  if (activity === 'waiting-permission') {
    state = 'needs';
    ask = currentAsk(asks, 'permission');
    reason = permissionReason(ask);
    since = ask?.since ?? session.updatedAt ?? now;
  } else if (activity === 'waiting-question') {
    state = 'needs';
    ask = currentAsk(asks, 'question');
    reason = questionReason(ask);
    since = ask?.since ?? session.updatedAt ?? now;
  } else if (session.outcome === 'failed') {
    state = 'failed';
    reason = failure ? clip(failure.message || 'The last turn failed') : 'The last turn failed';
    since = failure?.at ?? session.updatedAt ?? now;
  } else if (failure) {
    // The host forgets outcomes on restart; the journal keeps the failure until a new turn starts.
    state = 'failed';
    reason = clip(failure.message || 'The last turn failed');
    since = failure.at;
  } else if (activity === 'running' || activity === 'retrying') {
    state = 'working';
    const tool = session.tool;
    reason = tool ? clip(`Working · ${tool.name}${tool.target ? ' ' + tool.target : ''}`) : activity === 'retrying' ? 'Retrying' : 'Working';
    since = session.updatedAt ?? now;
  } else if (activity === 'idle' && session.unread === true) {
    state = 'turn';
    reason = 'Finished';
    since = session.updatedAt ?? now;
  } else {
    state = 'quiet';
    reason = activity === 'idle' ? 'Idle' : 'No activity yet';
    since = session.updatedAt ?? now;
  }

  const meta = STATES[state];
  const derived: Derived = {
    id: session.id,
    state,
    label: meta.label,
    tone: meta.tone as Derived['tone'],
    icon: meta.icon,
    reason,
    since,
    ...(ask ? { ask } : {}),
    ...(failure && state === 'failed' ? { failure } : {}),
    snoozed: false,
    signature: `${state}:${since}`,
  };

  return applySnooze(derived, ctx.snoozes?.[session.id], now);
}

/**
 * Snooze rules: hidden until the time passes; "Until it changes" also ends when the
 * state changes; a new Needs you or Failed (begun after the snooze) ends it early.
 */
export function applySnooze(derived: Derived, entry: SnoozeEntry | undefined, now: number): Derived {
  if (!entry) return derived;
  if (entry.until !== null && now >= entry.until) return derived;
  if ((derived.state === 'needs' || derived.state === 'failed') && derived.since > entry.createdAt) return derived;
  if (entry.until === null && derived.signature !== entry.baseline) return derived;
  return { ...derived, snoozed: true, snoozeUntil: entry.until };
}

/**
 * The whole board: one card per top-level chat, child chats folded under their root.
 * A card's column is the strongest state of its root and its children.
 */
export function buildBoard(
  sessions: SessionLike[],
  ctx: DeriveContext & { childChats?: boolean } = {},
): Board {
  const childChats = ctx.childChats !== false;
  const derivedById = new Map<string, Derived>();
  for (const session of sessions) {
    const derived = deriveState(session, ctx);
    if (derived) derivedById.set(session.id, derived);
  }

  const parentOf = new Map<string, string>();
  for (const session of sessions) {
    if (session.parentId && derivedById.has(session.parentId) && derivedById.has(session.id)) {
      parentOf.set(session.id, session.parentId);
    }
  }

  const rootOf = (id: string): string => {
    let at = id;
    for (let i = 0; i < 16 && parentOf.has(at); i++) at = parentOf.get(at) as string;
    return at;
  };

  const cards = new Map<string, BoardCard>();
  for (const derived of derivedById.values()) {
    const isChild = parentOf.has(derived.id) && rootOf(derived.id) !== derived.id;
    if (isChild && !childChats) continue;
    const rootId = rootOf(derived.id);
    if (rootId === derived.id) {
      cards.set(derived.id, { root: derived, effective: derived, targetId: derived.id, children: [] });
    }
  }
  for (const derived of derivedById.values()) {
    const rootId = rootOf(derived.id);
    if (rootId === derived.id) continue;
    const card = cards.get(rootId);
    if (!card) continue;
    if (!childChats) {
      // Minimal view: child chats are not shown at all.
      continue;
    }
    card.children.push(derived);
    if (!derived.snoozed && stateOrder(derived.state) < stateOrder(card.effective.state)) {
      card.effective = derived;
    }
  }

  const counts: BoardCounts = { needs: 0, failed: 0, working: 0, turn: 0, quiet: 0 };
  let snoozed = 0;
  const visible: BoardCard[] = [];
  for (const card of cards.values()) {
    card.targetId = card.effective.state === 'needs' || card.effective.state === 'failed' ? card.effective.id : card.root.id;
    card.children.sort((a, b) => stateOrder(a.state) - stateOrder(b.state) || a.since - b.since);
    if (card.effective.snoozed) {
      snoozed += 1;
      continue;
    }
    counts[card.effective.state] += 1;
    visible.push(card);
  }
  visible.sort((a, b) => {
    const d = stateOrder(a.effective.state) - stateOrder(b.effective.state);
    if (d !== 0) return d;
    const s = a.effective.state;
    // Waiting states: longest first. Others: newest first.
    if (s === 'needs' || s === 'failed') return a.effective.since - b.effective.since;
    return b.effective.since - a.effective.since;
  });

  const byId: Record<string, Derived> = {};
  for (const derived of derivedById.values()) byId[derived.id] = derived;
  return { cards: visible, counts, snoozed, byId };
}
