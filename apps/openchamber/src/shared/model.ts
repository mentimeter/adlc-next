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
  steps?: string[] | null;
  questions?: Array<{ id?: string; text?: string }>;
  planReview?: { state?: string | null; number?: number | null; url?: string | null } | null;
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

export type RailPhase = 'plan' | 'test' | 'build' | 'review';
export type RailSegmentState = 'done' | 'current' | 'pending' | 'skipped';
export type RailSegment = { phase: RailPhase; label: string; state: RailSegmentState; tone: Tone };
export type PhaseRail = { tone: Tone; tooltip: string; segments: RailSegment[] };
export type RunBottomRow = { kind: 'run'; rail: PhaseRail; phase: string; time: string; timeTone: 'amber' | null; icon?: string };
export type ChatBottomRow = { kind: 'chat'; icon: string; label: string; time: string; timeTone: 'amber' | null };
export type BottomRow = RunBottomRow | ChatBottomRow;
export type PrChip = { kind: 'change'; label: string; url: string };
export type BoardCardModel = CardModel & { bottom: BottomRow; prChip?: PrChip };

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

const PHASE_ORDER: RailPhase[] = ['plan', 'test', 'build', 'review'];
const PHASE_LABEL: Record<RailPhase, string> = { plan: 'Plan', test: 'Test', build: 'Build', review: 'Review' };
const PHASE_BY_NUMBER: Record<string, RailPhase> = { '1': 'plan', '3': 'test', '4': 'build', '5': 'review' };
const STEP_PHASE: Record<string, RailPhase> = {
  plan: 'plan',
  questions: 'plan',
  'plan-approval': 'plan',
  premortem: 'plan',
  'test-first': 'test',
  'base-proof': 'test',
  minimal: 'build',
  build: 'build',
  'static-checks': 'build',
  'removal-check': 'build',
  'advisory-check': 'build',
  mutation: 'build',
  review: 'review',
  'second-opinion': 'review',
  measure: 'review',
  'pull-request': 'review',
};
const STEP_WORDS: Record<string, string> = {
  plan: 'Planning',
  questions: 'Asking questions',
  'plan-approval': 'Waiting for plan approval',
  premortem: 'Checking the plan',
  'test-first': 'Writing tests',
  'base-proof': 'Checking the base',
  minimal: 'Writing code',
  build: 'Writing code',
  'static-checks': 'Running checks',
  'removal-check': 'Removing dead code',
  'advisory-check': 'Checking dependencies',
  mutation: 'Testing the tests',
  review: 'Reviewing the change',
  'second-opinion': 'Getting a second opinion',
  measure: 'Measuring the result',
  'pull-request': 'Opening the pull request',
};
const RAIL_TONE_BY_STATE: Record<string, Tone> = {
  needs: 'warning',
  failed: 'error',
  stalled: 'muted',
  done: 'success',
  working: 'info',
  stopped: 'muted',
  abandoned: 'muted',
};
const RAIL_MEANING: Record<string, string> = {
  needs: 'Needs you: amber, the run waits for you',
  failed: 'Failed: red, the run stopped with an error',
  stalled: 'Stalled: grey, no progress for a while',
  done: 'Done: green, the run finished',
  working: 'Working: blue, the agent is working on this phase',
  stopped: 'Stopped: grey, the run was stopped',
  abandoned: 'Abandoned: grey, the run was abandoned',
};

function firstQuestionText(run: AdlcRun): string | null {
  const text = run.questions?.find((question) => typeof question.text === 'string' && question.text.trim())?.text;
  return text ? String(text).slice(0, 120) : null;
}

function needsReason(run: AdlcRun, questionText?: string | null): string {
  if (run.planReview?.state === 'waiting') return 'Waiting for team review';
  if (run.waitingFor === 'engineer') return 'Waiting for an engineer';
  const step = run.step?.id;
  if (step === 'plan-approval') return 'Approve the plan';
  if (step === 'questions') {
    const first = run.questions?.[0]?.text;
    const text = typeof first === 'string' && first.trim() ? first.slice(0, 120) : null;
    if (text) return text;
    return `Answer ${run.questions?.length ?? 0} plan questions`;
  }
  const text = firstQuestionText(run);
  if (text) return text;
  const form = typeof questionText === 'string' ? questionText.trim() : '';
  if (form) return form.slice(0, 120);
  return 'Waiting for you';
}

function currentPhaseOf(run: AdlcRun): RailPhase | null {
  const id = run.step?.id;
  if (id && STEP_PHASE[id]) return STEP_PHASE[id]!;
  for (const label of [run.phase, run.phaseName]) {
    if (!label) continue;
    const match = /^P([1-5])\b/.exec(label.trim());
    if (match && PHASE_BY_NUMBER[match[1]!]) return PHASE_BY_NUMBER[match[1]!]!;
  }
  return null;
}

function railFor(run: AdlcRun, state: string): PhaseRail {
  const tone = RAIL_TONE_BY_STATE[state] ?? 'muted';
  const current = currentPhaseOf(run) ?? 'plan';
  const currentIndex = PHASE_ORDER.indexOf(current);
  const hasTestSteps = Array.isArray(run.steps) && run.steps.some((step) => STEP_PHASE[step] === 'test');
  const segments = PHASE_ORDER.map((phase, index): RailSegment => {
    const label = PHASE_LABEL[phase];
    if (phase === 'test' && Array.isArray(run.steps) && !hasTestSteps) return { phase, label, state: 'skipped', tone: 'muted' };
    if (state === 'done') return { phase, label, state: 'done', tone: 'success' };
    if (index < currentIndex) return { phase, label, state: 'done', tone: 'success' };
    if (index === currentIndex) return { phase, label, state: 'current', tone };
    return { phase, label, state: 'pending', tone: 'muted' };
  });
  const phaseName = state === 'done' ? 'Done' : PHASE_LABEL[current];
  const meaning = RAIL_MEANING[state] ?? state;
  return { tone, tooltip: `${phaseName} · ${meaning}`, segments };
}

function phaseTextFor(run: AdlcRun, state: string): string {
  if (state === 'done') return 'Done';
  const phase = currentPhaseOf(run);
  if (phase) return PHASE_LABEL[phase];
  const phaseName = run.phaseName?.replace(/^P\d+\s*/i, '').trim();
  if (phaseName) return phaseName;
  const stepLabel = run.step?.label?.replace(/^P\d+\s*/i, '').trim();
  return stepLabel || 'Start';
}

/** The reason line and its tone for a run, from its state and its first open question. */
export function runReason(run: AdlcRun, state: string, questionText?: string | null): { reason: string; tone: CardModel['reasonTone'] } {
  switch (state) {
    case 'needs':
      return { reason: needsReason(run, questionText), tone: 'warning' };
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
    case 'working': {
      const words = run.step?.id ? STEP_WORDS[run.step.id] : undefined;
      if (words) return { reason: words, tone: 'default' };
      const text = firstQuestionText(run) ?? (typeof questionText === 'string' && questionText.trim() ? questionText.trim().slice(0, 120) : null);
      return text ? { reason: text, tone: 'warning' } : { reason: 'Working', tone: 'default' };
    }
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
export function runModel(run: AdlcRun, questionText?: string | null, now = Date.now(), questionSessionId?: string | null): BoardCardModel {
  const mapped = mappedState(run);
  const state = mapped.state as string;
  const { reason, tone } = runReason(run, state, questionText);
  const age = run.times?.lastEvent ? formatAge(now - run.times.lastEvent) : null;
  const repo = repoNameOf(run);
  const meta = [repo, run.runTime ?? age].filter(Boolean).join(' · ') || run.run;
  const targetId = chatSessionOf(run, questionSessionId);
  const prChip: PrChip | undefined = run.pullRequest?.url
    ? { kind: 'change', label: `#${run.pullRequest.number ?? ''}`.trim(), url: String(run.pullRequest.url) }
    : undefined;
  const time = state === 'done' ? (run.runTime ?? run.inStep ?? age ?? '') : (run.inStep ?? age ?? '');
  const bottom: RunBottomRow = {
    kind: 'run',
    rail: railFor(run, state),
    phase: phaseTextFor(run, state),
    time,
    timeTone: state === 'needs' ? 'amber' : null,
    ...(state === 'needs' ? { icon: 'hourglass' } : {}),
  };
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
    bottom,
    ...(prChip ? { prChip } : {}),
  };
}

/** The run states whose card offers archive or delete: the run no longer works. */
export const ARCHIVABLE = new Set(['done', 'stopped', 'failed', 'abandoned']);

type ChatRun = Pick<AdlcRun, 'state' | 'session' | 'times'>;

const startedAt = (run: ChatRun): number => run.times?.started ?? 0;

/** The runs to show when several runs use one chat: a stopped or done run leaves the board when a
 *  run that started later uses the same chat. Both cards would carry the chat's title and open the
 *  same chat, so the older one would look like the live run. */
export function newestRunPerChat<T extends ChatRun>(runs: readonly T[]): T[] {
  const newest = new Map<string, number>();
  for (const run of runs) {
    const chat = run.session?.open;
    if (chat) newest.set(chat, Math.max(newest.get(chat) ?? 0, startedAt(run)));
  }
  return runs.filter((run) => {
    const chat = run.session?.open;
    if (!chat || (run.state !== 'stopped' && run.state !== 'done')) return true;
    return startedAt(run) >= (newest.get(chat) ?? 0);
  });
}

/** The run that a chat's status line and actions act on, from the runs that match the chat: the
 *  first run that still works, else the run that started last. */
export function pickChatRun<T extends ChatRun>(runs: readonly T[]): T | undefined {
  const open = runs.find((run) => !ARCHIVABLE.has(run.state));
  if (open) return open;
  let picked: T | undefined;
  for (const run of runs) if (!picked || startedAt(run) > startedAt(picked)) picked = run;
  return picked;
}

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
export function chatModel(session: ChatSession, projectName: string, now = Date.now()): BoardCardModel {
  const waiting = session.activity === 'waiting-question' || session.activity === 'waiting-permission';
  const running = session.activity === 'running' || session.activity === 'retrying';
  const key = waiting ? 'needs' : running ? 'working' : session.outcome === 'failed' ? 'failed' : 'done';
  const info = ADLC_STATES[key]!;
  const tool = session.tool;
  const toolText = tool?.name ? `${tool.name}${tool.target ? ` ${tool.target}` : ''}` : null;
  const reason = waiting
    ? session.activity === 'waiting-permission'
      ? 'Waiting for your permission.'
      : 'Waiting for your answer.'
    : running
      ? toolText ? `Working · ${toolText}` : 'Working…'
      : key === 'failed'
        ? 'The last turn failed. Open the chat to see why.'
        : '';
  const age = session.updatedAt ? formatAge(now - session.updatedAt) : null;
  const label = waiting
    ? session.activity === 'waiting-permission'
      ? 'Permission'
      : 'Question'
    : running
      ? 'Working'
      : key === 'failed'
        ? 'Failed'
        : session.unread
          ? 'Unread'
          : 'Done';
  return {
    id: `chat:${session.id}`,
    targetId: session.id,
    state: key as StateId,
    stateLabel: info.label,
    tone: info.tone,
    icon: info.icon,
    title: session.title || 'Untitled chat',
    meta: projectName,
    ...(projectName ? { metaIcon: 'folder-line' } : {}),
    reason,
    reasonTone: key === 'failed' ? 'error' : waiting ? 'warning' : 'muted',
    bottom: { kind: 'chat', icon: 'chat-1-line', label, time: age ?? '', timeTone: waiting ? 'amber' : null },
    ...(session.unread ? { chips: [{ kind: 'unread', label: 'Unread' }] } : {}),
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
