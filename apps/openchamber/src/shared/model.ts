// Pure mapping from ADLC runs to the kit's card models and sections. No DOM, no host.
import type { Section } from '../../kit/columns.ts';
import type { CardModel, StateId, Tone } from '../../kit/types.ts';

export type WhySpec = { path?: string; url?: string };

/** The run's spec link from the Why reply, when the path and an https URL are both present. */
export function specChipOf(why: { spec?: WhySpec | null } | null | undefined): { label: string; path: string; url: string } | null {
  const path = why?.spec?.path;
  const url = why?.spec?.url;
  if (typeof path !== 'string' || path.length === 0 || typeof url !== 'string' || !url.startsWith('https://')) return null;
  const label = path.split('/').filter(Boolean).pop();
  return { label: label || 'spec.md', path, url };
}

export type AdlcRun = {
  run: string;
  title?: string | null;
  request?: string | null;
  repo?: string | null;
  commonDir?: string | null;
  branch?: string | null;
  folder?: string | null;
  state: string;
  status?: string;
  label?: string;
  waitingFor?: string | null;
  phase?: string | null;
  phaseName?: string | null;
  percent?: number | null;
  runTime?: string | null;
  inStep?: string | null;
  step?: { index?: number; id?: string; label?: string } | null;
  questions?: Array<{ id?: string; text?: string }>;
  times?: { waitingSince?: number | null; lastEvent?: number | null; started?: number | null; finished?: number | null };
  session?: { open?: string | null; holder?: string | null; leader?: string | null; gone?: boolean | null } | null;
  sessions?: string[];
  canStop?: boolean;
  canResume?: boolean;
  canMessage?: boolean;
  pullRequest?: { url?: string | null; number?: number | null } | null;
  branchUrl?: string | null;
  base?: string | null;
  headSha?: string | null;
  harness?: string | null;
};

export type TranscriptHit = { snippet: string; matchCount: number };

type RunChats = { session?: AdlcRun['session']; sessions?: readonly string[] };

/** The chats of a run: its open chat, its holder and the chats in its sessions list. */
export function runSessions(run: RunChats): string[] {
  const ids: string[] = [];
  if (run.session?.open) ids.push(run.session.open);
  if (run.session?.holder) ids.push(run.session.holder);
  if (Array.isArray(run.sessions)) for (const id of run.sessions) if (typeof id === 'string') ids.push(id);
  return [...new Set(ids)];
}

/** The transcript match for a run: a hit on any of its chats counts, with counts added. Null when
 *  no chat of the run matches. The hits map is keyed by top-level chat. */
export function runTranscriptHit(run: RunChats, hits: ReadonlyMap<string, TranscriptHit>): TranscriptHit | null {
  let snippet = '';
  let matchCount = 0;
  let found = false;
  for (const id of runSessions(run)) {
    const hit = hits.get(id);
    if (!hit) continue;
    found = true;
    matchCount += hit.matchCount;
    if (!snippet) snippet = hit.snippet;
  }
  return found ? { snippet, matchCount } : null;
}

/** OpenChamber searches only a query with a word of three or more characters. */
export function searchableQuery(text: string): boolean {
  return text.trim().split(/\s+/).some((word) => Array.from(word).length >= 3);
}

export type RawTranscriptHit = { sessionId?: unknown; snippet?: unknown; matchCount?: unknown };

/** The transcript hits from the index, keyed by top-level chat: a hit in a subagent counts for
 *  the chat that started it, and counts on one chat add up. */
export function rollUpTranscriptHits(hits: ReadonlyArray<RawTranscriptHit>, parents: ReadonlyMap<string, string | null>): Map<string, TranscriptHit> {
  const rolled = new Map<string, TranscriptHit>();
  for (const hit of hits) {
    if (typeof hit.sessionId !== 'string') continue;
    let id = hit.sessionId;
    for (let depth = 0; depth < 20; depth++) {
      const parent = parents.get(id);
      if (!parent) break;
      id = parent;
    }
    const prior = rolled.get(id);
    const matchCount = typeof hit.matchCount === 'number' ? hit.matchCount : 1;
    rolled.set(id, {
      snippet: prior?.snippet || (typeof hit.snippet === 'string' ? hit.snippet : ''),
      matchCount: (prior?.matchCount ?? 0) + matchCount,
    });
  }
  return rolled;
}

/** The reason line of a card that matches only in a transcript: the passage, else the match count. */
export function transcriptReason(hit: TranscriptHit): string {
  return hit.snippet || `${hit.matchCount} ${hit.matchCount === 1 ? 'match' : 'matches'} in the chat`;
}

/** The notice that search matches titles only, or null when transcript search is available or the
 *  query is too short to search. */
export function titlesOnlyNotice(serviceOnline: boolean, transcriptAvailable: boolean, query: string): string | null {
  if (!serviceOnline || transcriptAvailable || !searchableQuery(query)) return null;
  return "OpenChamber's message search does not answer, so search matches titles only.";
}

/** ADLC's own states, on top of the kit's five. Same shape as kit/states.json. */
export const ADLC_STATES: Record<string, { label: string; icon: string; tone: Tone }> = {
  needs: { label: 'Needs you', icon: 'question-line', tone: 'warning' },
  failed: { label: 'Failed', icon: 'error-warning-line', tone: 'error' },
  stalled: { label: 'Stalled', icon: 'time-line', tone: 'warning' },
  working: { label: 'Working', icon: 'loader-4-line', tone: 'info' },
  stopped: { label: 'Stopped', icon: 'stop-circle-line', tone: 'muted' },
  done: { label: 'Done', icon: 'checkbox-circle-line', tone: 'success' },
  abandoned: { label: 'Abandoned', icon: 'archive-line', tone: 'muted' },
};

export function mappedState(run: Pick<AdlcRun, 'state'>): { state: StateId; info: { label: string; icon: string; tone: Tone } } {
  switch (run.state) {
    case 'waiting':
      return { state: 'needs', info: ADLC_STATES.needs! };
    case 'failed':
      return { state: 'failed', info: ADLC_STATES.failed! };
    case 'stalled':
      return { state: 'stalled' as StateId, info: ADLC_STATES.stalled! };
    case 'stopped':
      return { state: 'stopped' as StateId, info: ADLC_STATES.stopped! };
    case 'done':
      return { state: 'done' as StateId, info: ADLC_STATES.done! };
    case 'abandoned':
      return { state: 'abandoned' as StateId, info: ADLC_STATES.abandoned! };
    default:
      return { state: 'working', info: ADLC_STATES.working! };
  }
}

/** Twelve distinguishable colours for repository folder icons and card accents. */
export const REPO_COLORS = [
  '#e5484d', '#f76b15', '#d6a312', '#8bbf2f', '#30a46c', '#12a594',
  '#0ea5e9', '#3e63dd', '#6e56cf', '#8e4ec6', '#d6409f', '#ad7f58',
] as const;

/** A deterministic palette colour for a repository key: the same key always gets the same colour. */
export function repoColorFor(key: string): string {
  let hash = 2166136261;
  for (let index = 0; index < key.length; index++) {
    hash ^= key.charCodeAt(index);
    hash = Math.imul(hash, 16777619);
  }
  return REPO_COLORS[(hash >>> 0) % REPO_COLORS.length]!;
}

/** One stable colour per repository key. Other repositories entering or leaving never change it. */
export function repoColorMap(repos: ReadonlyArray<{ key: string; name: string }>): Map<string, string> {
  return new Map(
    [...repos]
      .sort((a, b) => a.key.localeCompare(b.key) || a.name.localeCompare(b.name))
      .map((repo) => [repo.key, repoColorFor(repo.key)]),
  );
}

export function repoNameOf(run: Pick<AdlcRun, 'repo' | 'commonDir'>): string {
  if (run.repo) return run.repo;
  const cd = run.commonDir ?? '';
  return cd.split('/').filter(Boolean).pop()?.replace(/\.git$/, '') ?? '';
}

export function runTitle(run: Pick<AdlcRun, 'title' | 'request' | 'run'>): string {
  return (run.title || run.request || run.run || 'Untitled run').toString();
}

export function formatAge(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return 'now';
  const minutes = Math.floor(ms / 60000);
  if (minutes < 1) return 'now';
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h`;
  return `${Math.floor(hours / 24)}d`;
}

/** The reason line and its tone for a run, from its state and its first open question. */
export function runReason(run: AdlcRun, state: string, questionText?: string | null): { reason: string; tone: CardModel['reasonTone'] } {
  const qText = questionText ?? run.questions?.[0]?.text ?? null;
  switch (state) {
    case 'needs':
      return { reason: qText ? String(qText).slice(0, 120) : 'Waiting for you', tone: 'warning' };
    case 'failed':
      return { reason: 'The run failed. Open the chat to see why.', tone: 'error' };
    case 'stalled':
      return { reason: 'Stalled: no progress for a while.', tone: 'warning' };
    case 'stopped':
      return { reason: '', tone: 'muted' };
    case 'done':
      return { reason: '', tone: 'default' };
    case 'abandoned':
      return { reason: 'Abandoned', tone: 'muted' };
    default:
      return { reason: '', tone: 'default' };
  }
}

/** The chat to open for a run: the chat holding an open prompt while the run waits for you,
 *  else the run's leader chat while it waits for you (the leader shows the owner's prompt),
 *  else the run's own chat. */
export function chatSessionOf(
  run: Pick<AdlcRun, 'state' | 'session'>,
  questionSessionId?: string | null,
): string {
  if (run.state === 'waiting') {
    if (questionSessionId) return questionSessionId;
    if (run.session?.leader) return run.session.leader;
  }
  return run.session?.open ?? '';
}

/** One card for a run. `questionText` is the title of the open approval or question form, when there is one. */
export function runModel(run: AdlcRun, questionText?: string | null, now = Date.now(), questionSessionId?: string | null): CardModel {
  const mapped = mappedState(run);
  const { reason, tone } = runReason(run, mapped.state as string, questionText);
  const age = run.times?.lastEvent ? formatAge(now - run.times.lastEvent) : null;
  const repo = repoNameOf(run);
  const meta = [repo, run.runTime ?? age].filter(Boolean).join(' · ') || run.run;
  const targetId = chatSessionOf(run, questionSessionId);
  const actions: NonNullable<CardModel['actions']> = [
    { act: 'replay', label: 'Replay', icon: 'time-line' },
    { act: 'why', label: 'Why', icon: 'question-line' },
  ];
  if (run.canResume) actions.push({ act: 'resume', label: 'Resume', icon: 'play-circle-line', tone: 'positive', confirm: 'Resume this run?' });
  if (run.canStop) actions.push({ act: 'stop', label: 'Stop', icon: 'stop-circle-line', tone: 'destructive', confirm: 'Stop this run?' });
  const chips: NonNullable<CardModel['chips']> = [];
  if (run.pullRequest?.url) chips.push({ kind: 'change', label: `#${run.pullRequest.number ?? ''}`.trim(), url: String(run.pullRequest.url) });
  const done = (mapped.state as string) === 'done';
  const stopped = (mapped.state as string) === 'stopped';
  const progress = done ? 100 : typeof run.percent === 'number' ? run.percent : null;
  const stoppedEarly = stopped && (progress === null || progress <= 0);
  const percent = stoppedEarly ? 1 : progress;
  const showProgress = percent !== null && ['needs', 'failed', 'stalled', 'working', 'stopped', 'done'].includes(mapped.state as string);
  const progressPhase = stoppedEarly
    ? 'P0 Start'
    : (run.phaseName ?? (done ? run.step?.label : null) ?? (stopped ? 'Start' : null));
  // A run that no longer works offers archive, or delete while Shift is held: its chat when it
  // has one, else only its card.
  // Every card offers archive: a run's chat when it has one, else the card only leaves the board.
  const archive = run.session?.open && run.session.gone !== true
      ? { label: 'Archive chat', deleteLabel: 'Delete chat', act: 'archive-run' }
      : { label: 'Remove from board', deleteLabel: 'Remove from board', act: 'hide-run' };
  return {
    id: run.run,
    targetId,
    state: mapped.state,
    stateLabel: mapped.info.label,
    tone: mapped.info.tone,
    icon: mapped.info.icon,
    title: runTitle(run),
    meta,
    ...(repo ? { metaIcon: 'folder-line' } : {}),
    reason,
    reasonTone: tone,
    ...(showProgress ? { contextPct: percent, contextLabel: null, live: progressPhase ? `${percent}% · ${progressPhase}` : `${percent}%` } : {}),
    ...(actions.length ? { actions } : {}),
    ...(chips.length ? { chips } : {}),
    ...(archive ? { archive } : {}),
  };
}

/** The run states whose card offers archive or delete: the run no longer works. */
export const ARCHIVABLE = new Set(['done', 'stopped', 'failed', 'abandoned']);

/** An OpenChamber chat, as the session list gives it, for the All chats board. */
export type ChatSession = {
  id: string;
  title: string;
  activity: 'unknown' | 'idle' | 'running' | 'retrying' | 'waiting-permission' | 'waiting-question';
  outcome: 'completed' | 'failed' | null;
  updatedAt: number;
  unread?: boolean;
  tool?: { name: string; target: string | null } | null;
};

type ChatActivity = ChatSession['activity'];
const ACTIVITY_RANK: Record<ChatActivity, number> = { 'waiting-permission': 3, 'waiting-question': 3, running: 2, retrying: 2, idle: 0, unknown: 0 };
export const CHAT_RECENT_MS = 7 * 24 * 60 * 60 * 1000;

/** Whether a chat belongs on the All chats board: archived chats never do. An idle chat older
 *  than a week stays off unless Older runs is on, its transcript matches, or it is unread. */
export function chatOnBoard(
  chat: { activity: ChatActivity; updatedAt: number; archived?: boolean; unread?: boolean },
  options: { olderRuns?: boolean; transcriptMatch?: boolean; now?: number } = {},
): boolean {
  if (chat.archived) return false;
  const idle = chat.activity === 'idle' || chat.activity === 'unknown';
  if (!idle) return true;
  if (options.olderRuns || options.transcriptMatch || chat.unread) return true;
  const now = options.now ?? Date.now();
  return now - chat.updatedAt <= CHAT_RECENT_MS;
}

/**
 * A chat's live activity with the sessions under it at any depth: a subagent or a
 * child run that still works or waits keeps the chat out of Done.
 */
export function treeActivity(rootId: string, sessions: ReadonlyArray<{ id: string; parentId: string | null; activity: ChatActivity }>): ChatActivity {
  const children = new Map<string, Array<(typeof sessions)[number]>>();
  let root: (typeof sessions)[number] | undefined;
  for (const session of sessions) {
    if (session.id === rootId) root = session;
    if (session.parentId) children.set(session.parentId, [...(children.get(session.parentId) ?? []), session]);
  }
  let best: ChatActivity = root?.activity ?? 'unknown';
  const seen = new Set([rootId]);
  const queue = [...(children.get(rootId) ?? [])];
  while (queue.length) {
    const session = queue.shift()!;
    if (seen.has(session.id)) continue;
    seen.add(session.id);
    if (ACTIVITY_RANK[session.activity] > ACTIVITY_RANK[best]) best = session.activity;
    queue.push(...(children.get(session.id) ?? []));
  }
  return best;
}

/** A chat's card in plain words: its column from its live state, and what it does now. */
export function chatModel(session: ChatSession, projectName: string, now = Date.now()): CardModel {
  const waiting = session.activity === 'waiting-question' || session.activity === 'waiting-permission';
  const running = session.activity === 'running' || session.activity === 'retrying';
  const key = waiting ? 'needs' : running ? 'working' : session.outcome === 'failed' ? 'failed' : 'done';
  const info = ADLC_STATES[key]!;
  const reason = waiting
    ? session.activity === 'waiting-permission'
      ? 'Waiting for your permission.'
      : 'Waiting for your answer.'
    : running
      ? 'Working…'
      : key === 'failed'
        ? 'The last turn failed. Open the chat to see why.'
        : '';
  const age = session.updatedAt ? formatAge(now - session.updatedAt) : null;
  return {
    id: `chat:${session.id}`,
    targetId: session.id,
    state: key as StateId,
    stateLabel: info.label,
    tone: info.tone,
    icon: info.icon,
    title: session.title || 'Untitled chat',
    meta: [projectName, age].filter(Boolean).join(' · '),
    ...(projectName ? { metaIcon: 'folder-line' } : {}),
    reason,
    reasonTone: key === 'failed' ? 'error' : waiting ? 'warning' : 'muted',
    ...(session.unread ? { chips: [{ kind: 'unread', label: 'Unread' }] } : {}),
    // Every chat offers archive, or delete while Shift is held, like the sidebar.
    archive: { label: 'Archive chat', deleteLabel: 'Delete chat', act: 'archive-chat' },
  };
}

export type ColumnId = 'needs' | 'failed' | 'working' | 'stopped' | 'done' | 'abandoned';

/** The fixed icon, tone and title of each column, shared by columns, ghosts and pills. */
export const COLUMN_META: Record<ColumnId, { title: string; icon: string; tone: Tone }> = {
  needs: { title: 'Needs you', icon: 'question-line', tone: 'warning' },
  failed: { title: 'Failed', icon: 'error-warning-line', tone: 'error' },
  working: { title: 'Working', icon: 'loader-4-line', tone: 'info' },
  done: { title: 'Done', icon: 'checkbox-circle-line', tone: 'success' },
  stopped: { title: 'Stopped', icon: 'stop-circle-line', tone: 'muted' },
  abandoned: { title: 'Abandoned', icon: 'archive-line', tone: 'muted' },
};

export const COLUMN_ORDER: ColumnId[] = ['needs', 'failed', 'working', 'done', 'stopped', 'abandoned'];

/** The column a card belongs to: Stalled sits in Failed, as the plan maps it. */
export function columnOf(model: Pick<CardModel, 'state'>): ColumnId {
  const s = model.state as string;
  if (s === 'needs') return 'needs';
  if (s === 'failed' || s === 'stalled') return 'failed';
  if (s === 'working') return 'working';
  if (s === 'stopped') return 'stopped';
  if (s === 'done') return 'done';
  return 'abandoned';
}

export type BoardSortTimes = { started?: number | null; updated?: number | null };

/** Stable order inside every column: Working uses the run's start time (id tiebreak), so progress
 *  ticks never move cards. Other columns show the most recent update first. */
export function sortBoardModels<T extends Pick<CardModel, 'id' | 'state'>>(models: readonly T[], times: (model: T) => BoardSortTimes): T[] {
  const rank = new Map<ColumnId, number>(COLUMN_ORDER.map((id, index) => [id, index]));
  const numeric = (value: number | null | undefined) => (typeof value === 'number' && Number.isFinite(value) ? value : 0);
  return [...models].sort((a, b) => {
    const ca = columnOf(a);
    const cb = columnOf(b);
    if (ca !== cb) return (rank.get(ca) ?? 0) - (rank.get(cb) ?? 0);
    const ta = times(a);
    const tb = times(b);
    if (ca === 'working') {
      const started = numeric(tb.started) - numeric(ta.started);
      if (started) return started;
    } else {
      const updated = numeric(tb.updated) - numeric(ta.updated);
      if (updated) return updated;
    }
    return a.id.localeCompare(b.id);
  });
}

/** The columns in the shared names, or ADLC's own name for the working column. Abandoned only when it has cards. */
export function buildSections(models: CardModel[], options: { columns?: 'shared' | 'adlc'; selected?: string | null } = {}): Section[] {
  const groups: Array<{ id: ColumnId; title: string; icon: string; tone: Tone; models: CardModel[] }> = COLUMN_ORDER.map((id) => ({
    id,
    title: id === 'working' && options.columns === 'adlc' ? 'In progress' : COLUMN_META[id].title,
    icon: COLUMN_META[id].icon,
    tone: COLUMN_META[id].tone,
    models: [],
  }));
  for (const model of models) {
    const id = columnOf(model);
    groups.find((g) => g.id === id)?.models.push(model);
  }
  return groups
    .filter((g) => g.id !== 'abandoned' || g.models.length > 0)
    .map((g) => ({ id: g.id, title: g.title, tone: g.tone, icon: g.icon, models: g.models, selected: options.selected ?? null, snooze: false }));
}

/** The phone queue: Needs you, then Failed (with Stalled). */
export function badgeOf(models: CardModel[]): number {
  return models.filter((m) => m.state === 'needs').length;
}

/** The JSON merge patch (RFC 7396) for the repository settings drafts: dotted keys, null removes. */
export function repoPatchFrom(draft: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(draft)) {
    const parts = key.split('.');
    let node = out;
    for (const part of parts.slice(0, -1)) {
      const next = (node[part] as Record<string, unknown>) ?? {};
      node[part] = next;
      node = next;
    }
    node[parts[parts.length - 1] as string] = value;
  }
  return out;
}

/** The board scope a fresh install opens on: All chats. A saved choice wins. */
export function boardScopeOf(stored: unknown): 'runs' | 'chats' {
  return stored === 'runs' || stored === 'chats' ? stored : 'chats';
}

/** The view a freshly opened ADLC page shows: the desktop default (Board or List), and Board on a phone. */
export function defaultView(phone: boolean, preferred: string | null | undefined): 'board' | 'list' {
  if (phone) return 'board';
  return preferred === 'list' ? 'list' : 'board';
}

/** The line icon for each emoji that config titles and groups use. */
export const EMOJI_ICONS: Record<string, string> = {
  '⏭': 'skip', '⏰': 'clock', '⏳': 'hourglass', '☑': 'check-circle', '⚙': 'gear', '⚠': 'alert',
  '⚡': 'bolt', '✅': 'check-circle', '✏': 'pencil', '⬆': 'upload', '🌍': 'globe', '🌐': 'globe',
  '🌳': 'tree', '🌿': 'branch', '🎓': 'cap', '🎯': 'target', '🏛': 'institution', '🏷': 'tag',
  '👥': 'users', '👷': 'worker', '💬': 'chat', '💵': 'money', '📁': 'folder', '📄': 'file',
  '📌': 'pin', '📝': 'note', '📡': 'signal', '📦': 'package', '📸': 'camera', '🔁': 'repeat',
  '🔂': 'repeat-one', '🔍': 'search', '🔏': 'key', '🔔': 'bell', '🔕': 'bell-off', '🔗': 'link',
  '🔤': 'letters', '🔧': 'wrench', '🖼': 'image', '🗂': 'scopes', '🗃': 'box', '🗺': 'map',
  '🙋': 'question', '🚀': 'rocket', '🚦': 'gate', '🚪': 'door', '🛂': 'shield', '🤖': 'bot',
  '🤝': 'replies', '🧑‍⚖': 'scales', '🧑‍🤝‍🧑': 'users', '🧠': 'brain', '🧩': 'puzzle', '🧪': 'flask',
  '🧬': 'dna', '🧰': 'toolbox', '🧷': 'commit', '🧾': 'receipt', '🪞': 'mirror', '✨': 'sparkles',
  '🖥': 'screen', '🏁': 'flag', '🔨': 'hammer', '🔹': 'sparkles', '·': 'help',
};

/** The icon name for a config emoji, or undefined when it has none. */
export function emojiIconName(emoji: string): string | undefined {
  return EMOJI_ICONS[emoji.replace(/\uFE0F/g, '')];
}

/** Phase groups for repository settings, in the order a run passes through them (matches the dashboard). */
export const PHASE_GROUPS: Array<{ id: string; match: string; title: string; keys?: string[] }> = [
  { id: 'phase:Any', match: 'Any', title: '✨ Any phase' },
  { id: 'phase:UI', match: 'UI', title: '🖥️ App & UI', keys: ['session.titleRule', 'task.nameRule', 'notify.waiting'] },
  { id: 'phase:P0', match: 'P0', title: '🏁 P0 • Start', keys: ['worktree.mode', 'branch.nameRule', 'commit.subjectRule'] },
  { id: 'phase:P1', match: 'P1', title: '🗺️ P1 • Plan', keys: ['questions.level', 'approval.express', 'questions.agentAnswers', 'owner.away', 'planReview.showSpec', 'planReview.diagram', 'humanGates.level', 'planReview.team'] },
  { id: 'phase:P3', match: 'P3', title: '🧪 P3 • Test' },
  { id: 'phase:P4', match: 'P4', title: '🔨 P4 • Build' },
  { id: 'phase:P5', match: 'P5', title: '🚀 P5 • Review', keys: ['review.autofix', 'pullRequest.hold', 'pullRequest.draft', 'pullRequest.artifacts', 'pullRequest.description', 'pullRequest.titleRule', 'pullRequest.descriptionRule', 'pullRequest.issueComment'] },
];

/** Repository settings that show first in their phase: the essential ones, then the ones teams change most. */
export const REPO_ORDER: string[] = [
  'models', 'signing', 'rounds.perCause', 'rounds.perRun', 'rounds.maxCostUsd', 'publication.pushRunBranch',
  'commit.subjectPattern', 'harnessOwned', 'links.publicHosts', 'policy', 'publication.branchMirror',
  'signals', 'gate.allowExpress', 'planReview.diagram', 'humanGates', 'planReview.team', 'links.allowedHosts', 'planReview.reviewers',
  'test.broadTests', 'test.ciChecks', 'staticChecks', 'repositoryChecks', 'packs.use', 'mutation.mode', 'mutation.workers', 'mutation.runawayMinutes',
  'gate.mode', 'review.autofix', 'pullRequest.earlyDraft', 'pullRequest.titleRule', 'pullRequest.titlePattern', 'pullRequest.artifacts',
  'review.reviewers', 'pullRequest.feedbackRounds', 'gate.exemptPaths', 'gate.botAccounts', 'screenshots.comment', 'pullRequest.skipTokens',
  'learn.gate', 'review.rounds',
];

export type SearchableSetting = {
  key: string;
  title: string;
  meaning?: string | null;
  summary?: string | null;
  tags?: string[] | null;
  group?: string | null;
  experimental?: boolean;
  phase?: { short?: string; label?: string } | null;
  control?: { type?: string; options?: Array<{ label?: string; description?: string }>; default?: unknown } | null;
  default?: unknown;
  value?: unknown;
  current?: unknown;
  source?: string;
  options?: Array<{ label?: string; description?: string }> | null;
};


const PREVIEW_SAMPLES: Record<string, string> = {
  '{repo}': 'widgets',
  '{git-username}': 'rebelliard',
  '{whoami}': 'rafael',
  '{ticket-id}': 'REB-1234',
  '{type}': 'feat',
  '{scope}': 'dashboard',
  '{emoji}': '✨',
};

type TitleMoment = { name: string; parts: Record<string, string>; checking?: boolean };

const TITLE_MOMENTS: TitleMoment[] = [
  { name: 'Planning', parts: { '{phase-value}': 'Plan', '{phase-key}': 'P1', '{status}': '', '{flag}': '', '{pr}': '' } },
  { name: 'Waiting for you', parts: { '{phase-value}': 'Test', '{phase-key}': 'P3', '{status}': 'Waiting for you', '{flag}': '⏳', '{pr}': '' } },
  { name: 'A check runs', parts: { '{phase-value}': 'Build', '{phase-key}': 'P4', '{status}': 'Running tests 3/12', '{flag}': '', '{pr}': '' }, checking: true },
  { name: 'A reopened step', parts: { '{phase-value}': 'Build', '{phase-key}': 'P4', '{status}': 'Round 2', '{flag}': '', '{pr}': '#470' } },
  { name: 'Done', parts: { '{phase-value}': 'Review', '{phase-key}': 'P5', '{status}': '', '{flag}': '☑️', '{pr}': '#470' } },
  { name: 'Stopped', parts: { '{phase-value}': 'Test', '{phase-key}': 'P3', '{status}': '', '{flag}': '⚠️', '{pr}': '' } },
];

const TITLE_SEPARATORS = ['·', '•', '|', '-', '–', '—', '/'];

function titlePreview(rule: string, moment: TitleMoment): string {
  const parts: Record<string, string> = { '{ticket-id}': 'REB-1234', '{repo}': 'widgets', '{id}': 'T-01ABC', ...moment.parts };
  parts['{title}'] = moment.checking ? '' : 'Export rows';
  let out = rule.replace(/\}\{/g, '} {');
  for (const [token, sample] of Object.entries(parts)) if (token.startsWith('{')) out = out.split(token).join(sample);
  out = out.replace(/\[\s*\]|\(\s*\)/g, '').replace(/[ \t]+/g, ' ').trim();
  const words: string[] = [];
  for (const word of out.split(' ').filter(Boolean)) {
    const sep = TITLE_SEPARATORS.includes(word);
    if (sep && (!words.length || TITLE_SEPARATORS.includes(words[words.length - 1]!) || (words.length === 1 && ['⏳', '☑️', '⚠️'].includes(words[0]!)))) continue;
    words.push(word);
  }
  while (words.length && TITLE_SEPARATORS.includes(words[words.length - 1]!)) words.pop();
  return words.join(' ');
}

export function previewValue(key: string, value: string): string {
  const title = 'add a filter for closed runs on the dashboard page and remember the chosen status across reloads in the runs panel';
  const branch = key === 'branch.nameRule';
  const capped = (n: number) => {
    let out = '';
    const sep = branch ? '-' : ' ';
    for (const word of title.split(' ')) {
      const next = out ? `${out}${sep}${word}` : word;
      if (next.length > n) break;
      out = next;
    }
    return out || title.slice(0, n);
  };
  let out = value.replace(/\{title-(\d+)\}/g, (_, n: string) => capped(Number(n)));
  if (branch) {
    for (const [token, sample] of Object.entries(PREVIEW_SAMPLES)) out = out.split(token).join(sample);
    return out.replace(/\s+/g, '-');
  }
  if (key === 'session.titleRule' || key === 'task.nameRule') return titlePreview(value, TITLE_MOMENTS[1]!);
  for (const [token, sample] of Object.entries(PREVIEW_SAMPLES)) out = out.split(token).join(sample);
  return out;
}

export type Placeholder = string | { token?: string; hint?: string };

export function placeholderToken(placeholder: Placeholder): string {
  return typeof placeholder === 'string' ? placeholder : String(placeholder.token ?? '');
}

export function isTemplateSetting(x: { placeholders?: Placeholder[] | null }): boolean {
  return (x.placeholders?.length ?? 0) > 0;
}

export function templateProblem(x: { placeholders?: Placeholder[] | null }, value: string): string {
  const allowed = (x.placeholders ?? []).map(placeholderToken).filter(Boolean);
  const titleAllowed = allowed.some((token) => token.startsWith('{title-'));
  let rest = value;
  for (;;) {
    const at = rest.search(/[{}]/);
    if (at < 0) return '';
    const end = rest.indexOf('}', at);
    if (end < 0) return `Unclosed placeholder ${rest.slice(at)}.`;
    const token = rest.slice(at, end + 1);
    const title = titleAllowed && /^\{title-\d+\}$/.test(token) && (() => {
      const n = Number(token.slice(7, -1));
      return n >= 1 && n <= 200;
    })();
    if (!allowed.includes(token) && !title) return `Unknown placeholder ${token}.`;
    rest = rest.slice(end + 1);
  }
}

export function titleMoments(rule: string): Array<{ name: string; value: string }> {
  return TITLE_MOMENTS.map((moment) => ({ name: moment.name, value: titlePreview(rule, moment) }));
}

/** The "Looks like" line for a collapsed template setting, or null for other settings. */
export function settingPreview(x: { key: string; current?: unknown; default?: unknown; placeholders?: Placeholder[] | null }): string | null {
  if (!isTemplateSetting(x)) return null;
  const saved = x.current === '' ? '' : String(x.current || x.default || '');
  return (saved && previewValue(x.key, saved)) || '(off)';
}

/** Matches every word of `query` against a setting's title, meaning, key, tags, group, phase
 *  and options. Tags and controls count too, so "diagram" or "map" finds its settings. */
export function matchesSetting(x: SearchableSetting, groupTitle: string, query: string): boolean {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return true;
  const options = [
    ...(x.control?.options ?? []),
    ...(x.options ?? []),
  ];
  const optionText = options.map((o) => `${o.label ?? ''} ${o.description ?? ''}`).join(' ');
  const scalar = (v: unknown) => (v === undefined || v === null ? '' : typeof v === 'object' ? JSON.stringify(v) : String(v));
  const hay = [
    x.title, x.meaning ?? '', x.summary ?? '', x.key, (x.tags ?? []).join(' '), groupTitle, x.group ?? '',
    x.phase?.short ?? '', x.phase?.label ?? '', x.experimental ? 'experimental beta' : '',
    x.control?.type ?? '', optionText, scalar(x.default), scalar(x.current), scalar(x.value),
  ].join(' ').toLowerCase();
  return words.every((word) => hay.includes(word));
}

/** One repository settings section and its cards. */
export function repoSettingGroups<T extends SearchableSetting>(
  settings: T[],
  query: string,
  changedOnly: boolean,
  hasDraft: (key: string) => boolean,
): Array<{ id: string; title: string; settings: T[] }> {
  const groups = [...PHASE_GROUPS, { id: 'phase:Other', match: 'Other', title: '🗃️ Not used by adlc-next' }];
  const rank = (x: T) => {
    const at = REPO_ORDER.indexOf(x.key);
    return at < 0 ? REPO_ORDER.length : at;
  };
  const result: Array<{ id: string; title: string; settings: T[] }> = [];
  for (const group of groups) {
    const matched = settings
      .filter((x) => ((x.phase?.short) || 'Other') === group.match)
      .filter((x) => matchesSetting(x, group.title, query))
      .filter((x) => !changedOnly || x.source === 'repository' || hasDraft(x.key))
      .map((x, index) => ({ x, index }))
      .sort((a, b) => rank(a.x) - rank(b.x) || a.index - b.index)
      .map(({ x }) => x);
    if (matched.length) result.push({ id: group.id, title: group.title, settings: matched });
  }
  return result;
}
