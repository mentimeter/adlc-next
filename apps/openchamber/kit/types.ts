// Shared shapes for the kit. Plain data only, so every extension can mirror them on the wire.

export type StateId = 'needs' | 'failed' | 'working' | 'turn' | 'quiet';
export type Tone = 'warning' | 'error' | 'info' | 'accent' | 'muted' | 'success' | 'neutral';

export type FormField = {
  key: string;
  type: 'string' | 'number' | 'integer' | 'boolean' | 'multiselect' | 'external';
  title: string;
  description?: string | null;
  required?: boolean;
  options?: Array<{ value: string; label: string }>;
  custom?: boolean;
  when?: Array<{ key: string; op: 'eq' | 'neq'; value: string | number | boolean }>;
};

export type OpenAsk = {
  sessionId: string;
  kind: 'permission' | 'question';
  /** Epoch ms when the ask was first seen. */
  since: number;
  permission?: { requestId: string; action: string; resources: string[]; message?: string | null };
  question?: { formId: string; formKind: 'form' | 'page'; title?: string; fields?: FormField[] };
};

export type FailureRecord = {
  sessionId: string;
  at: number;
  message: string;
  count: number;
};

export type SnoozeEntry = {
  /** Epoch ms when the snooze ends, or null for "Until it changes". */
  until: number | null;
  createdAt: number;
  /** The derived signature at the time of snoozing: `<state>:<since>`. */
  baseline: string;
};

/** The subset of an OpenChamber session record the kit reads. `GuestSessionRecord` fits it. */
export type SessionLike = {
  id: string;
  title?: string;
  parentId?: string | null;
  archivedAt?: number | null;
  activity?: 'unknown' | 'idle' | 'running' | 'retrying' | 'waiting-permission' | 'waiting-question';
  outcome?: 'completed' | 'failed' | null;
  unread?: boolean;
  inWork?: boolean;
  agent?: string;
  directory?: string;
  projectId?: string;
  createdAt?: number;
  updatedAt?: number;
  tool?: { name: string; target: string | null } | null;
  context?: { tokens: number; limit: number | null } | null;
  tokens?: {
    prompt: number;
    output: number;
    reasoning: number;
    cacheRead: number;
    cacheWrite: number;
    cacheHitPercent: number | null;
  } | null;
  links?: Array<{ title: string; url: string; kind: 'issue' | 'change'; linkedAt: number }>;
  worktree?: { branch: string; directory: string } | null;
};

export type DeriveContext = {
  asks?: Record<string, OpenAsk[]>;
  failures?: Record<string, FailureRecord>;
  snoozes?: Record<string, SnoozeEntry>;
  now?: number;
};

export type Derived = {
  id: string;
  state: StateId;
  label: string;
  tone: Tone;
  icon: string;
  /** The reason line on the card, for example "Working · edit src/a.ts". */
  reason: string;
  /** Epoch ms when this state began (used to order and to wake snoozes). */
  since: number;
  ask?: OpenAsk;
  failure?: FailureRecord;
  snoozed: boolean;
  snoozeUntil?: number | null;
  /** `<state>:<since>`; a snooze taken "Until it changes" ends when this changes. */
  signature: string;
};

export type BoardCard = {
  /** The top-level chat. */
  root: Derived;
  /** The strongest state among the root and its child chats. */
  effective: Derived;
  /** The chat a click opens when the card's strongest state belongs to a child. */
  targetId: string;
  children: Derived[];
};

export type BoardCounts = Record<StateId, number>;

/** What one card shows. Each extension builds these from its own data. */
export type CardChildModel = { id: string; label: string; text: string; state: StateId; tone: Tone; icon: string };

export type CardChip = { kind: string; label: string; url?: string; title?: string };

export type CardAction = { act: string; label: string; icon?: string; tone?: 'primary' | 'default' | 'destructive' | 'positive'; confirm?: string };

export type CardModel = {
  /** The card's own id (a top-level chat id, or a run id in another extension). */
  id: string;
  /** The state's label as a screen reader says it, for states another extension adds to the kit. */
  stateLabel?: string;
  /** The chat a click opens. */
  targetId: string;
  state: StateId;
  tone: Tone;
  icon: string;
  title: string;
  /** "project · branch · 4m" */
  meta: string;
  /** A line icon shown before the meta text, such as the folder of the card's project. */
  metaIcon?: string;
  /** CSS colour for the meta icon; defaults to the kit's warning colour. */
  metaIconColor?: string;
  reason: string;
  reasonTone: 'warning' | 'error' | 'muted' | 'default';
  /** A short live line, for example "62% context · 184k tokens". */
  live?: string;
  contextPct?: number | null;
  /** Label before the meter; omit for "context", null or empty to draw only the meter. */
  contextLabel?: string | null;
  shell?: { id: string; command: string };
  warnings?: string[];
  children?: CardChildModel[];
  chips?: CardChip[];
  mainAction?: { act: 'answer' | 'peek'; label: string };
  snoozed?: boolean;
  snoozeUntil?: number | null;
  /** Extra buttons for the action row (other extensions: Stop, Resume). */
  actions?: CardAction[];
  /** A trailing archive control instead of snooze: archive by default, delete while Shift is held. */
  archive?: { label: string; deleteLabel: string; armed?: boolean; act?: string };
};

export type Board = {
  /** Visible cards (snoozed cards are left out and counted in `snoozed`). */
  cards: BoardCard[];
  counts: BoardCounts;
  /** How many cards are snoozed right now. */
  snoozed: number;
  /** Every visible chat, including children, keyed by id. */
  byId: Record<string, Derived>;
};
