import { connectHost, type GuestItem, type GuestSessionRecord, type HostClient, type HostReadyContext } from '@openchamber/sdk';
import { applyHostReady } from '@openchamber/sdk/ui';
import tokens from '../../kit/tokens.css' with { type: 'text' };
import { sectionCount, type Section } from '../../kit/columns.ts';
import { toneClass } from '../../kit/card.ts';
import { esc, icon } from '../../kit/icon.ts';
import { statusLine } from '../../kit/status-line.ts';
import type { CardModel, FormField, StateId, Tone } from '../../kit/types.ts';
import { ADLC_STATES, PHASE_GROUPS, badgeOf, boardScopeOf, buildSections, chatModel, chatSessionOf, columnOf, ARCHIVABLE, defaultView, emojiIconName, isTemplateSetting, mappedState, matchesSetting, newestRunPerChat, placeholderToken, previewValue, repoColorMap, repoNameOf, repoSettingGroups, runModel, runTitle, settingPreview, sortBoardModels, specChipOf, templateProblem, titleMoments, treeActivity } from './model.ts';
import type { BoardCardModel, ColumnId } from './model.ts';
import { renderCardList, renderCardView } from './card-view.ts';
import { connectorPath, isInteractiveBoardTarget, planFlipMove, renderBoardColumns } from './board-view.ts';
import { LONG_PRESS_MS, buildCardMenu, cardMenuSession, menuIndexAfter, menuPlacement, touchMoved } from './card-menu.ts';
import type { CardMenuAct } from './card-menu.ts';
import { emptyTransitionState, extendGhost, expireGhosts, ghostFor, markColumnSeen, markSeen, updateTransitions, visibleTransitions } from './transitions.ts';
import type { BoardCardRef, TransitionState } from './transitions.ts';

export type Surface = 'page' | 'panel';

type AdlcRun = {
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
  health?: string | null;
};

type OpenQuestion = { sessionId: string; formId: string; formKind: 'form' | 'page'; title: string; fields?: FormField[]; since: number };

type Snapshot = {
  ok: boolean;
  version?: number;
  now?: number;
  opencodeConnected?: boolean;
  runs: AdlcRun[];
  // The newest older runs, which ADLC sends when no run is recent.
  recent?: AdlcRun[];
  hidden?: number;
  repos?: Array<{ commonDir?: string; name?: string; found?: boolean; temporary?: boolean }>;
  settingsVersion?: number;
  warnings?: Array<{ code?: string; message?: string }>;
};

type SnapshotReply = { ok: boolean; connected: boolean; version: number; snapshot: Snapshot | null; questions: Record<string, OpenQuestion>; error: string | null };

type SettingDef = {
  key: string;
  title: string;
  meaning?: string;
  summary?: string;
  note?: string;
  current?: unknown;
  default?: unknown;
  source?: string;
  group?: string;
  tags?: string[];
  experimental?: boolean;
  agentic?: boolean;
  lockedBy?: { file?: string } | null;
  options?: Array<{ value: unknown; label: string; description?: string }>;
  phase?: { short?: string; label?: string } | null;
  examples?: string[];
  placeholders?: Array<string | { token?: string; hint?: string }>;
};

type SettingsReply = { ok?: boolean; file?: string; settings?: SettingDef[]; groups?: Array<{ id?: string; title?: string; keys?: string[] }>; error?: string; result?: { ok?: boolean; message?: string } };

type RepoControl = {
  type?: string;
  default?: unknown;
  optional?: boolean;
  options?: Array<{ value: unknown; label: string; description?: string }>;
  min?: number;
  max?: number;
  mono?: boolean;
  placeholder?: string;
  fields?: Array<{ key: string; title?: string; meaning?: string; control?: RepoControl }>;
  item?: RepoControl;
  add?: string;
  title?: string;
  key?: string;
  suggest?: string[];
  value?: RepoControl;
  personal?: boolean;
};

type RepoSetting = {
  key: string;
  title: string;
  meaning?: string;
  value?: unknown;
  default?: unknown;
  source?: string;
  group?: string;
  tags?: string[];
  experimental?: boolean;
  phase?: { short?: string; label?: string } | null;
  control?: RepoControl;
};

type RepoView = { ok?: boolean; name?: string; problem?: string | null; base?: { label?: string; short?: string } | null; worktreeDiffers?: boolean; settings?: RepoSetting[] };

let host: HostClient;
let surface: Surface = 'page';
let root: HTMLElement;
let ready: HostReadyContext | null = null;
let phone = false;
let devicePhone = false;
let userPickedView = false;
let started = false;

let rawSettings: Record<string, string> = {};
let reply: SnapshotReply = { ok: false, connected: false, version: 0, snapshot: null, questions: {}, error: null };
let serviceOnline = true;

let view: 'board' | 'list' | 'settings' = 'board';
let settingsTab: 'you' | 'repo' = 'you';
let selected: string | null = null;
let search = '';
let changedOnly = false;

type ReplayEntry = { at: number; kind: string; text: string; step?: string; durationMs?: number; url?: string };

type WhySignal = { id?: string; from?: string; reason?: string };
type WhyReply = {
  ok?: boolean;
  error?: string;
  step?: { id?: string; label?: string; why?: string } | null;
  spec?: { path?: string; url?: string } | null;
  signals?: WhySignal[];
  addedAfterApproval?: Array<{ signal?: string; reason?: string }>;
  reapprovals?: Array<{ cause?: string; paths?: string[] }>;
  rounds?: Array<{ round?: number; items?: string[]; at?: number }>;
};

let sheet:
  | { kind: 'replay'; runId: string }
  | { kind: 'why'; runId: string }
  | { kind: 'review'; repo: string }
  | { kind: 'rename'; sessionId: string }
  | null = null;
let replay: { loading: boolean; entries: ReplayEntry[]; error: string | null } | null = null;
let replayExporting = false;
let whyData: { loading: boolean; data: WhyReply | null; error: string | null } | null = null;
let renameDialog: { sessionId: string; value: string; saving: boolean; error: string | null } | null = null;

let settingsData: SettingsReply | null = null;
let settingsLoading = false;
let repoChoice: string | null = null;
let repoView: RepoView | null = null;
let repoViewRepo: string | null = null;
let repoDraft: Record<string, unknown> = {};
let review: { loading: boolean; data: any; patch?: Record<string, unknown>; error?: string } | null = null;
let starting = false;

let toastState: { message: string } | null = null;
let toastTimer: number | null = null;
let lastBadge: number | null | undefined = null;
let timers: number[] = [];
let hiddenDone = new Set<string>();
let shiftHeld = false;
const HIDDEN_DONE_KEY = 'hidden-done:v1';
const REPO_FILTER_KEY = 'repo-filter:v1';
const OLDER_RUNS_KEY = 'older-runs:v1';
// The board can show only the runs and chats that OpenChamber marks unread.
const UNREAD_ONLY_KEY = 'unread-only:v1';
let unreadOnly = false;
// Chats this extension marked read, with the chat's last update at that moment. OpenCode records
// the view, but OpenChamber's own copy of the chat may keep it unread until it reloads, so the
// board trusts this until the chat changes again.
const READ_KEY = 'read-marks:v1';
const readMarks = new Map<string, number>();
// Chats this extension archived or deleted, with the chat's last update at that moment. OpenCode
// archives the chat, but OpenChamber's own list can keep it until OpenChamber reloads, so the board
// hides it until the chat changes again.
const ARCHIVED_KEY = 'archived-marks:v1';
const archivedMarks = new Map<string, number>();

function sessionArchived(session: GuestSessionRecord): boolean {
  if (session.archivedAt) return true;
  const mark = archivedMarks.get(session.id);
  return mark !== undefined && mark >= session.updatedAt;
}

function mergeArchivedMarks(marks: unknown): void {
  if (!marks || typeof marks !== 'object') return;
  for (const [id, at] of Object.entries(marks as Record<string, unknown>)) {
    if (typeof at === 'number' && at > (archivedMarks.get(id) ?? -1)) archivedMarks.set(id, at);
  }
}

/** Remember chats as archived here and in the other open frames, and save it for the next load. */
function markChatsArchived(ids: string[]): void {
  if (!ids.length) return;
  const now = Date.now();
  const marks: Record<string, number> = {};
  for (const id of ids) {
    if (now > (archivedMarks.get(id) ?? -1)) archivedMarks.set(id, now);
    marks[id] = archivedMarks.get(id)!;
  }
  const kept = [...archivedMarks].sort((a, b) => b[1] - a[1]).slice(0, 500);
  archivedMarks.clear();
  for (const [id, at] of kept) archivedMarks.set(id, at);
  void host.storage.set(ARCHIVED_KEY, Object.fromEntries(kept) as never).catch(() => {});
  void api('POST', '/archived-marks', { marks });
}

/** Remember hidden run cards here and in the other open frames, and save them for the next load. */
function persistHiddenDone(): void {
  const keys = [...hiddenDone].slice(-500);
  void host.storage.set(HIDDEN_DONE_KEY, keys as never).catch(() => {});
  void api('POST', '/hidden-done', { keys });
}

function sessionUnread(session: GuestSessionRecord): boolean {
  const mark = readMarks.get(session.id);
  return !!session.unread && !(mark !== undefined && mark >= session.updatedAt);
}

function mergeReadMarks(marks: unknown): void {
  if (!marks || typeof marks !== 'object') return;
  for (const [id, at] of Object.entries(marks as Record<string, unknown>)) {
    if (typeof at === 'number' && at > (readMarks.get(id) ?? -1)) readMarks.set(id, at);
  }
}

function saveReadMarks(): void {
  // Keep the newest 500; older marks belong to chats that changed or left long ago.
  const kept = [...readMarks].sort((a, b) => b[1] - a[1]).slice(0, 500);
  readMarks.clear();
  for (const [id, at] of kept) readMarks.set(id, at);
  void host.storage.set(READ_KEY, Object.fromEntries(kept) as never).catch(() => {});
}
const EMPTY_SEED_KEY = 'empty-line-seed:v1';
// Whether the board also shows older finished and stopped runs (ADLC's `all`).
let olderRuns = false;
let olderRunsBusy = false;
const EMPTY_LINES = [
  'ADLC is how we build.',
  'Code is cheap, trust is not.',
  'Proven to ship.',
  'Agents build. You decide what matters.',
  'Evidence over confidence.',
];
// A random seed kept with the extension's storage, so each person sees a different weekly line.
let emptySeed = Math.random().toString(36).slice(2);

function isoWeekKey(date = new Date()): string {
  const day = new Date(Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()));
  const weekday = day.getUTCDay() || 7;
  day.setUTCDate(day.getUTCDate() + 4 - weekday);
  const year = day.getUTCFullYear();
  const start = Date.UTC(year, 0, 1);
  const week = Math.ceil(((day.getTime() - start) / 86400000 + 1) / 7);
  return `${year}-W${String(week).padStart(2, '0')}`;
}

/** One of the empty board lines for this person and this week, the same all week. */
function emptyLineText(): string {
  let hash = 2166136261;
  for (const ch of `${emptySeed}:${isoWeekKey()}`) {
    hash ^= ch.codePointAt(0) ?? 0;
    hash = Math.imul(hash, 16777619);
  }
  return EMPTY_LINES[(hash >>> 0) % EMPTY_LINES.length] ?? EMPTY_LINES[0]!;
}
// The repository that the board and the list show, by its git common folder; empty shows all.
let repoFilter = '';
// The registered repositories whose folder is an OpenChamber project with `.adlc/config.json`,
// in the project order. Null until OpenChamber reports its projects, or on a host without them.
let adlcProjects: Array<{ commonDir: string; name: string }> | null = null;
let projectSignature = '';
// The board shows every OpenChamber chat with the runs among them, or ADLC runs only.
const BOARD_SCOPE_KEY = 'board-scope:v1';
let boardScope: 'runs' | 'chats' = boardScopeOf(null);
// OpenChamber's projects, and the git common folder of each project folder when it has one.
let chatProjects: Array<{ id: string; name: string; directory: string }> = [];
const projectCommonDirs = new Map<string, string | null>();
// The sessions of each project while All chats is on, and the subscriptions that keep them live.
const chatSessions = new Map<string, GuestSessionRecord[]>();
const chatUnsubs = new Map<string, () => void>();
// Idle chats older than this stay off the board unless Older runs is on.
const CHAT_RECENT_MS = 7 * 24 * 60 * 60 * 1000;
// A snapshot redraw waits while a number field is focused, because the browser does not let us
// restore a caret inside a number input.
let snapshotRenderPending = false;
let visibleIds: string[] = [];
// Client-side column transition tracking: Just arrived shelf, directional ghosts and hover spotlight.
let transitions: TransitionState = emptyTransitionState();
let boardHovered = false;
let hoverUpdateQueued = false;
let ghostHover: { id: string; started: number } | null = null;
let ghostTimer: number | null = null;
let spotlightId: string | null = null;
let connectorEl: SVGSVGElement | null = null;


export function boot(which: Surface): void {
  surface = which;
  const el = document.getElementById('root');
  if (!el) return;
  root = el;
  const style = document.createElement('style');
  style.textContent = tokens + ADLC_CSS;
  document.head.appendChild(style);
  host = connectHost();
  // Session actions run in a hidden frame; register before anything else.
  host.onAction(async (item) => {
    if (item.kind !== 'session' || item.action !== 'export-session-json') return;
    const path = await exportSessionJson(item.sessionId);
    await host.toast({ kind: 'success', message: `Exported to ${path}`, copy: { text: path } });
  });
  if (started) return;
  started = true;
  root.addEventListener('click', onClick);
  root.addEventListener('input', onInput);
  root.addEventListener('change', onChange);
  root.addEventListener('mouseover', onHoverOver);
  root.addEventListener('mouseout', onHoverOut);
  // The JSON preview of a repository setting stays open or closed across redraws.
  root.addEventListener(
    'toggle',
    (event) => {
      const el = event.target as HTMLDetailsElement | null;
      if (el?.dataset?.actToggle !== 'repo-preview' || !el.dataset.key) return;
      if (el.open) repoPreviewOpen.add(el.dataset.key);
      else repoPreviewOpen.delete(el.dataset.key);
    },
    true,
  );
  root.addEventListener('keyup', (event) => {
    const el = event.target as HTMLInputElement | null;
    if (el?.dataset?.settingText) rememberSettingCaret(el);
  });
  document.addEventListener('selectionchange', () => {
    const el = document.activeElement as HTMLInputElement | null;
    if (el?.dataset?.settingText) rememberSettingCaret(el);
  });
  document.addEventListener('keydown', onKeydown);
  const modifier = (event: KeyboardEvent | PointerEvent): void => setShift(event.shiftKey);
  const capture = { capture: true, passive: true };
  window.addEventListener('keydown', modifier, capture);
  window.addEventListener('keyup', modifier, capture);
  window.addEventListener('pointermove', modifier, capture);
  window.addEventListener('pointerdown', modifier, capture);
  window.addEventListener('blur', () => setShift(false));
  const refreshConnector = (): void => updateConnector();
  window.addEventListener('scroll', refreshConnector, true);
  window.addEventListener('resize', refreshConnector);
  bindCardMenu();
  host.onReady(onReady);
}

/** Saves `opencode session export <id>` as a JSON file and returns its path. */
async function exportSessionJson(sessionId: string): Promise<string> {
  const res = await api('POST', '/export-session', { sessionId });
  if (res.status === 200 && res.body?.ok) return String(res.body.path ?? '');
  throw new Error(String(res.body?.error ?? 'The export did not answer.'));
}

// The open card menu. It lives outside the root, so a board redraw keeps it open.
let cardMenu: HTMLElement | null = null;
let cardMenuReturn: HTMLElement | null = null;
let longPress: { timer: number; x: number; y: number; cardId: string } | null = null;
// A long press ends with a click; that click must not also open the chat.
let swallowClickUntil = 0;

function bindCardMenu(): void {
  root.addEventListener('contextmenu', (event) => {
    const card = (event.target as HTMLElement | null)?.closest<HTMLElement>('.ct-card[data-card-id]');
    if (!card) return;
    event.preventDefault();
    cancelLongPress();
    // A keyboard menu key reports no pointer position; place the menu under the card.
    const fromKey = event.clientX === 0 && event.clientY === 0;
    openCardMenuFor(card, fromKey ? undefined : { x: event.clientX, y: event.clientY });
  });
  root.addEventListener('pointerdown', (event) => {
    if (event.pointerType !== 'touch') return;
    const target = event.target as HTMLElement | null;
    const card = target?.closest<HTMLElement>('.ct-card[data-card-id]');
    if (!card || target?.closest('[data-act]')) return;
    cancelLongPress();
    const { clientX: x, clientY: y } = event;
    const cardId = card.dataset.cardId as string;
    const timer = window.setTimeout(() => {
      longPress = null;
      const live = root.querySelector<HTMLElement>(`.ct-card[data-card-id="${CSS.escape(cardId)}"]`);
      if (!live) return;
      swallowClickUntil = Date.now() + 800;
      openCardMenuFor(live, { x, y });
    }, LONG_PRESS_MS);
    longPress = { timer, x, y, cardId };
  });
  root.addEventListener('pointermove', (event) => {
    if (longPress && touchMoved(event.clientX - longPress.x, event.clientY - longPress.y)) cancelLongPress();
  });
  root.addEventListener('pointerup', cancelLongPress);
  root.addEventListener('pointercancel', cancelLongPress);
  // A press outside the menu, a scroll, a resize or leaving the window closes it.
  document.addEventListener(
    'pointerdown',
    (event) => {
      if (cardMenu && !cardMenu.contains(event.target as Node)) closeCardMenu(false);
    },
    true,
  );
  window.addEventListener('scroll', () => closeCardMenu(false), true);
  window.addEventListener('resize', () => closeCardMenu(false));
  window.addEventListener('blur', () => closeCardMenu(false));
}

function cancelLongPress(): void {
  if (!longPress) return;
  clearTimeout(longPress.timer);
  longPress = null;
}

function openCardMenuFor(card: HTMLElement, at?: { x: number; y: number }): void {
  closeCardMenu(false);
  const cardId = card.dataset.cardId as string;
  const run = cardId.startsWith('chat:') ? null : runById(cardId);
  const sessionId = cardMenuSession(cardId, run);
  const menu = buildCardMenu(document, cardId, sessionId, run ? { canStop: run.canStop === true, canResume: run.canResume === true, sessionGone: run.session?.gone === true } : null);
  menu.style.visibility = 'hidden';
  document.body.appendChild(menu);
  const rect = card.getBoundingClientRect();
  const point = at ?? { x: rect.left, y: rect.bottom + 4 };
  const place = menuPlacement(point.x, point.y, { width: menu.offsetWidth, height: menu.offsetHeight }, { width: window.innerWidth, height: window.innerHeight });
  menu.style.left = `${place.left}px`;
  menu.style.top = `${place.top}px`;
  menu.style.visibility = '';
  menu.addEventListener('click', (event) => {
    const item = (event.target as HTMLElement | null)?.closest<HTMLElement>('[data-menu-act]');
    if (item) void runCardMenuItem(item);
  });
  cardMenu = menu;
  cardMenuReturn = card;
  menu.querySelector<HTMLElement>('[data-menu-act]')?.focus();
}

function closeCardMenu(returnFocus: boolean): void {
  if (!cardMenu) return;
  cardMenu.remove();
  cardMenu = null;
  const back = cardMenuReturn;
  cardMenuReturn = null;
  if (!returnFocus || !back) return;
  // A redraw may have replaced the card; focus the one that shows now.
  const id = back.dataset.cardId ?? '';
  const live = back.isConnected ? back : root.querySelector<HTMLElement>(`.ct-card[data-card-id="${CSS.escape(id)}"]`);
  live?.focus();
}

function menuActionElement(act: string, cardId: string, confirm?: string): HTMLElement {
  const el = document.createElement('button');
  el.type = 'button';
  el.dataset.act = act;
  el.dataset.id = cardId;
  if (confirm) el.dataset.confirm = confirm;
  return el;
}

async function runCardMenuItem(item: HTMLElement): Promise<void> {
  if (item.getAttribute('aria-disabled') === 'true') {
    closeCardMenu(true);
    toast(item.title);
    render();
    return;
  }
  const sessionId = cardMenu?.dataset.session ?? '';
  const cardId = cardMenu?.dataset.cardId ?? '';
  const act = item.dataset.menuAct as CardMenuAct;
  if (act === 'stop' || act === 'resume') {
    const el = menuActionElement(act, cardId, item.dataset.confirm);
    if (!isConfirmArmed(act, cardId)) {
      await handleAction(el);
      item.dataset.armed = 'true';
      item.setAttribute('aria-label', `${item.textContent ?? ''} — click again to confirm`);
      return;
    }
    closeCardMenu(true);
    await handleAction(el);
    return;
  }
  if (act === 'replay' || act === 'why') {
    closeCardMenu(true);
    await handleAction(menuActionElement(act, cardId));
    return;
  }
  closeCardMenu(true);
  if (act === 'archive' || act === 'delete') {
    await archiveCard(cardId, sessionId, act === 'delete');
    return;
  }
  if (!sessionId) {
    toast('This run has no chat in OpenChamber.');
    render();
    return;
  }
  if (act === 'rename') {
    openRenameDialog(sessionId, chatTitleFor(sessionId, cardId));
    return;
  }
  if (act === 'copy-session-id') {
    try {
      await host.writeClipboard(sessionId);
      toast(`Copied ${sessionId}`);
    } catch {
      toast(`Could not copy. Session ID: ${sessionId}`);
    }
    render();
    return;
  }
  try {
    const path = await exportSessionJson(sessionId);
    try {
      await host.toast({ kind: 'success', message: `Exported to ${path}`, copy: { text: path } });
    } catch {
      toast(`Exported to ${path}`);
      render();
    }
  } catch (error) {
    toast(error instanceof Error && error.message ? error.message : 'Could not export the chat.');
    render();
  }
}

/** The chat title for the rename dialog: from the loaded chat list, else the run's own title. */
function chatTitleFor(sessionId: string, cardId: string): string {
  for (const list of chatSessions.values()) {
    const found = list.find((session) => session.id === sessionId);
    if (found) return found.title || '';
  }
  if (!cardId.startsWith('chat:')) {
    const run = runById(cardId);
    if (run) return runTitle(run);
  }
  return '';
}

function applyLocalRename(sessionId: string, title: string): void {
  for (const [projectId, list] of chatSessions) {
    if (!list.some((session) => session.id === sessionId && session.title !== title)) continue;
    chatSessions.set(projectId, list.map((session) => (session.id === sessionId ? { ...session, title } : session)));
  }
}

function openRenameDialog(sessionId: string, title: string): void {
  sheet = { kind: 'rename', sessionId };
  renameDialog = { sessionId, value: title, saving: false, error: null };
  render();
  const input = root.querySelector<HTMLInputElement>('input[data-input="rename-title"]');
  input?.focus();
  input?.select();
}

function renderRename(): string {
  const dialog = renameDialog;
  if (!dialog) return '';
  return sheetFrame(`<h2>${icon('pencil')}Rename chat</h2><div class="ct-sheet-sub">The new title shows in OpenChamber.</div>
<label class="ct-field-title" for="adlc-rename-title">Chat title</label>
<input class="ct-input adlc-rename-input" id="adlc-rename-title" data-input="rename-title" type="text" value="${esc(dialog.value)}" spellcheck="false" autocomplete="off">
${dialog.error ? `<div class="ct-note ct-note-err adlc-rename-err" role="alert" style="margin:0.571429rem 0">${esc(dialog.error)}</div>` : ''}
<div class="ct-row"><button type="button" class="ct-btn" data-act="rename-cancel">Cancel</button><button type="button" class="ct-btn ct-primary" data-act="rename-save" ${dialog.saving || !dialog.value.trim() ? 'disabled' : ''}>${dialog.saving ? 'Saving…' : 'Save'}</button></div>`);
}

async function saveRename(): Promise<void> {
  const dialog = renameDialog;
  if (!dialog || dialog.saving) return;
  const title = dialog.value.trim();
  if (!title) {
    dialog.error = 'Type a title for the chat.';
    render();
    return;
  }
  dialog.saving = true;
  dialog.error = null;
  render();
  const res = await api('POST', '/chat/rename', { sessionId: dialog.sessionId, title });
  if (sheet?.kind !== 'rename' || renameDialog !== dialog) return;
  if (res.status === 200 && res.body?.ok) {
    applyLocalRename(dialog.sessionId, title);
    sheet = null;
    renameDialog = null;
    toast('✓ Chat renamed.');
    render();
    return;
  }
  dialog.saving = false;
  dialog.error = String(res.body?.message ?? 'OpenChamber could not rename this chat.');
  render();
}

async function archiveCard(cardId: string, sessionId: string, remove: boolean): Promise<void> {
  if (cardId.startsWith('chat:')) {
    await archiveChat(sessionId || cardId.slice(5), remove);
    return;
  }
  const run = runById(cardId);
  if (run?.session?.open && run.session.gone !== true) await archiveRun(cardId, remove);
  else hideRunFromBoard(cardId);
}

async function archiveChat(sessionId: string, remove: boolean): Promise<void> {
  if (!sessionId) return;
  const res = await api('POST', remove ? '/chat/delete' : '/chat/archive', { sessionId });
  if (res.status === 200 && res.body?.ok) {
    markChatsArchived([sessionId]);
    for (const [id, list] of chatSessions) chatSessions.set(id, list.filter((s) => s.id !== sessionId));
    if (selected === `chat:${sessionId}`) selected = null;
    toast(res.body.gone ? '✓ Removed from the board.' : remove ? '✓ Chat deleted in OpenChamber.' : '✓ Chat archived in OpenChamber.');
  } else {
    toast(String(res.body?.message ?? `OpenChamber could not ${remove ? 'delete' : 'archive'} this chat.`));
  }
  render();
}

async function archiveRun(runId: string, remove: boolean): Promise<void> {
  if (!runId) return;
  const res = await api('POST', remove ? '/done/delete' : '/done/archive', { run: runId });
  if ((res.status === 200 && res.body?.ok) || res.status === 404) {
    hiddenDone.add(hiddenKey(runId));
    persistHiddenDone();
    if (selected === runId) selected = null;
    const gone = res.status === 404 || res.body?.gone === true;
    toast(gone ? '✓ Removed from the board.' : remove ? '✓ Chat deleted in OpenChamber.' : '✓ Chat archived in OpenChamber.');
    if (gone) {
      reply = { ...reply, version: -1 };
      void refreshSnapshot();
    }
    render();
  } else {
    toast(String(res.body?.message ?? `OpenChamber could not ${remove ? 'delete' : 'archive'} this chat.`));
    render();
  }
}

function hideRunFromBoard(runId: string): void {
  if (!runId) return;
  hiddenDone.add(hiddenKey(runId));
  persistHiddenDone();
  if (selected === runId) selected = null;
  toast('✓ Removed from the board.');
  render();
}

/** Keys while the card menu is open. Returns true when the menu took the key. */
function cardMenuKey(event: KeyboardEvent): boolean {
  if (!cardMenu) return false;
  const items = [...cardMenu.querySelectorAll<HTMLElement>('[data-menu-act]')];
  if (event.key === 'Escape' || event.key === 'Tab') {
    event.preventDefault();
    closeCardMenu(true);
    return true;
  }
  if (event.key === 'Enter' || event.key === ' ') {
    const item = items.find((el) => el === document.activeElement);
    if (!item) return false;
    event.preventDefault();
    void runCardMenuItem(item);
    return true;
  }
  const next = menuIndexAfter(event.key, items.indexOf(document.activeElement as HTMLElement), items.length);
  if (next === null) return false;
  event.preventDefault();
  items[next]?.focus();
  return true;
}

function setShift(next: boolean): void {
  if (next === shiftHeld) return;
  shiftHeld = next;
  syncArchiveButtons();
}

function syncArchiveButtons(): void {
  if (!root) return;
  for (const btn of root.querySelectorAll<HTMLButtonElement>('.ct-col-bulk[data-act="bulk-archive"]')) {
    const head = btn.closest('.ct-col-title');
    const title = head?.querySelector('.ct-col-name')?.textContent ?? '';
    const count = Number(head?.querySelector('.ct-col-count')?.textContent ?? 0);
    const text = bulkText(title, count, shiftHeld);
    btn.classList.toggle('ct-delete-armed', shiftHeld);
    btn.dataset.confirm = text.confirm;
    if (!btn.classList.contains('ct-armed')) {
      btn.title = text.label;
      btn.setAttribute('aria-label', text.label);
    }
    btn.innerHTML = icon(shiftHeld ? 'delete-bin-line' : 'archive-line');
  }
}

const ADLC_CSS = `
.adlc-cmenu { position: fixed; z-index: 70; min-width: 13rem; padding: 0.285714rem; display: flex; flex-direction: column; background: var(--ct-panel); color: var(--ct-fg); border: 0.071429rem solid var(--ct-border); border-radius: 0.857143rem; box-shadow: 0 0.571429rem 1.714286rem rgba(0, 0, 0, .5); font-family: var(--ct-font); }
.adlc-cmenu-item { all: unset; box-sizing: border-box; display: flex; align-items: center; gap: 0.714286rem; width: 100%; padding: 0.5rem 0.714286rem; border-radius: 0.5rem; cursor: pointer; font-size: 0.928571rem; white-space: nowrap; }
.adlc-cmenu-item .ct-i { width: 1.142857rem; height: 1.142857rem; color: var(--ct-muted); flex: none; }
.adlc-cmenu-item:hover, .adlc-cmenu-item:focus-visible, .adlc-cmenu-item:focus { background: var(--ct-card2); outline: none; }
.adlc-cmenu-item.adlc-cmenu-danger { color: var(--ct-err); }
.adlc-cmenu-item.adlc-cmenu-danger .ct-i { color: var(--ct-err); }
.adlc-cmenu-item.adlc-cmenu-danger:hover, .adlc-cmenu-item.adlc-cmenu-danger:focus-visible, .adlc-cmenu-item.adlc-cmenu-danger:focus { background: color-mix(in srgb, var(--ct-err) 14%, transparent); }
.adlc-cmenu-item[aria-disabled="true"] { color: var(--ct-muted); cursor: default; }
.adlc-cmenu-item[aria-disabled="true"]:hover { background: transparent; }
.adlc-rename-input { width: 100%; box-sizing: border-box; margin-top: 0.428571rem; }
.ct-card { -webkit-touch-callout: none; }
/* Calm cards: one menu button, a bottom row on every card and a minimum height for the board. */
.ct-card.adlc-card { -webkit-touch-callout: none; min-height: 7.25rem; display: flex; flex-direction: column; }
.adlc-card-menu { all: unset; cursor: pointer; flex: none; width: 1.571429rem; height: 1.571429rem; display: inline-flex; align-items: center; justify-content: center; border-radius: 0.428571rem; color: var(--ct-muted); font-size: 1rem; line-height: 1; }
.adlc-card-menu:hover, .adlc-card-menu:focus-visible { background: var(--ct-card2); color: var(--ct-fg); }
.adlc-card-menu:focus-visible { outline: 0.142857rem solid var(--ct-accent); outline-offset: 0.071429rem; }
.ct-card.ct-card-needs { border-color: var(--ct-warn); }
.adlc-card-bottom { display: flex; align-items: center; gap: 0.357143rem; margin-top: auto; padding-top: 0.428571rem; min-height: 1.428571rem; color: var(--ct-muted); font-size: 0.785714rem; }
.adlc-needs-ico, .adlc-chat-ico { display: inline-flex; flex: none; color: var(--ct-muted); }
.adlc-needs-ico { color: var(--ct-warn); }
.adlc-needs-ico .ct-i, .adlc-chat-ico .ct-i { width: 0.928571rem; height: 0.928571rem; }
.adlc-rail { display: inline-flex; align-items: center; gap: 0.142857rem; flex: none; }
.adlc-seg { display: block; width: 0.857143rem; height: 0.285714rem; border-radius: 0.142857rem; background: currentColor; }
.adlc-seg-pending { opacity: 0.32; }
/* A skipped phase keeps its slot as a thin line in the run tone, so it reads as passed through. */
.adlc-seg-skipped { height: 0.071429rem; opacity: 0.6; }
.adlc-bottom-text { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.adlc-time-amber { color: var(--ct-warn); }
.adlc-card-row2 { display: flex; align-items: center; gap: 0.357143rem; margin-top: 0.428571rem; min-height: 1.5rem; }
.adlc-card-row2 .ct-chip { flex: none; }
.adlc-replay { list-style: none; margin: 0.714286rem 0 0; padding: 0; display: flex; flex-direction: column; gap: 0.428571rem; }
.adlc-replay li { display: grid; grid-template-columns: 4.571429rem 1.285714rem 1fr; gap: 0.571429rem; align-items: start; font-size: 0.892857rem; padding: 0.428571rem 0.142857rem; border-bottom: 0.071429rem solid var(--ct-border); }
.adlc-replay li:last-child { border-bottom: 0; }
.adlc-replay-time { color: var(--ct-muted); font-variant-numeric: tabular-nums; font-size: 0.821429rem; padding-top: 0.142857rem; white-space: nowrap; }
.adlc-replay-ico { display: inline-flex; padding-top: 0.142857rem; }
.adlc-replay-text b { font-weight: 600; margin-right: 0.285714rem; }
.adlc-replay-phase { display: grid; grid-template-columns: 7.428571rem minmax(0, 1fr); gap: 0.571429rem; align-items: start; }
.adlc-replay-phase > b { display: block; margin-right: 0; white-space: nowrap; }
.adlc-replay-steps { display: flex; flex-direction: column; gap: 0.285714rem; color: var(--ct-muted); font-size: inherit; min-width: 0; }
.adlc-replay-step { font-weight: 400; }
.adlc-replay-fail { display:inline-flex; align-items:center; vertical-align:middle; color:var(--ct-err); margin-left:0.285714rem; }
.adlc-replay-fail .ct-i { width:0.857143rem; height:0.857143rem; }
.adlc-replay-foot { display:flex; align-items:center; justify-content:space-between; gap:0.571429rem; flex-wrap:wrap; margin-top:0.857143rem; padding-top:0.714286rem; border-top:0.071429rem solid var(--ct-border); color:var(--ct-muted); font-size:0.821429rem; }
.adlc-replay-foot .ct-btn { padding:0.285714rem 0.642857rem; font-size:0.821429rem; }
.adlc-replay-foot .ct-i { width:0.928571rem; height:0.928571rem; }
.adlc-tabs { display:flex; gap:0.428571rem; align-items:center; flex-wrap:wrap; padding:0.428571rem 1rem 0; }
.adlc-opts { display:grid; grid-template-columns:repeat(2, minmax(0, 1fr)); grid-auto-rows:1fr; gap:0.357143rem; margin-top:0.571429rem; }
@media (max-width: 560px) { .adlc-opts { grid-template-columns:minmax(0, 1fr); } }
.adlc-opt { all:unset; box-sizing:border-box; cursor:pointer; display:grid; width:100%; min-height:3.6rem; grid-template-columns:1.142857rem 1fr; gap:0.571429rem; align-items:start; border:0.071429rem solid var(--ct-border); background:var(--ct-card); border-radius:0.642857rem; padding:0.5rem 0.714286rem; font-size:0.892857rem; }
.adlc-opt > span:last-child { min-width:0; }
.adlc-opt-title { display:flex; align-items:center; justify-content:space-between; gap:0.428571rem; }
.adlc-dots { color:var(--ct-muted); font-weight:500; letter-spacing:0.04em; white-space:nowrap; }
.adlc-reset { all:unset; cursor:pointer; width:1.714286rem; height:1.714286rem; display:inline-flex; align-items:center; justify-content:center; border-radius:50%; color:var(--ct-muted); flex:none; }
.adlc-reset:hover { background:var(--ct-card2); color:var(--ct-fg); }
.adlc-reset-i { width:1.071429rem; height:1.071429rem; flex:none; }
.adlc-select { position:relative; display:inline-flex; align-items:center; }
.ct-bar .ct-input, .adlc-select .ct-sel { height:2.285714rem; box-sizing:border-box; }
.adlc-select .ct-sel { appearance:none; -webkit-appearance:none; padding:0 1.857143rem 0 0.642857rem; font-size:0.928571rem; }
.adlc-select::after { content:""; position:absolute; right:0.642857rem; top:50%; width:0.428571rem; height:0.428571rem; border-right:0.071429rem solid var(--ct-muted); border-bottom:0.071429rem solid var(--ct-muted); transform:translateY(-65%) rotate(45deg); pointer-events:none; }
/* The search spinner takes the place of the browser's clear button at the input's end, so
   showing it moves nothing. */
.adlc-searchbox { position:relative; display:inline-flex; flex:1; min-width:10rem; }
.adlc-searchbox .ct-search { flex:1; min-width:0; width:100%; }
.adlc-search-spin { position:absolute; right:0.642857rem; top:50%; transform:translateY(-50%); display:inline-flex; color:var(--ct-muted); pointer-events:none; opacity:0; transition:opacity .12s ease; }
.adlc-search-spin .ct-i { width:0.928571rem; height:0.928571rem; }
.adlc-searching .adlc-search-spin { opacity:1; }
/* The spinner stands in for the browser's clear button while it shows. */
.adlc-searching .ct-search::-webkit-search-cancel-button { visibility:hidden; }
.adlc-sfoot { display:flex; align-items:center; gap:0.571429rem; flex-wrap:wrap; margin:1.142857rem 1rem 0.714286rem; color:var(--ct-muted); font-size:0.821429rem; }
.adlc-sfoot .ct-btn .adlc-reset-i { width:0.928571rem; height:0.928571rem; }
.adlc-sfoot code { background:var(--ct-card2); border-radius:0.285714rem; padding:0.071429rem 0.357143rem; }
.adlc-settings-head { padding:0.857143rem 1rem 0; }
.adlc-rfields { display:grid; gap:0; margin-top:0.428571rem; }
.adlc-rfield { padding:0.714286rem 0; border-top:0.071429rem solid var(--ct-border); }
.adlc-rfield:first-child { border-top:0; padding-top:0; }
.adlc-rflabel { margin-bottom:0.428571rem; }
.adlc-rflabel b { display:block; font-size:0.928571rem; font-weight:600; }
.adlc-rflabel small { display:block; color:var(--ct-muted); font-size:0.821429rem; margin-top:0.071429rem; }
.adlc-rfields .adlc-rfields { margin-top:0.285714rem; padding-left:0.857143rem; border-left:0.142857rem solid var(--ct-border); }
.adlc-rfields .adlc-rfields .adlc-rfield { border-top:0; padding:0.428571rem 0; }
.adlc-ritems { display:grid; gap:0.571429rem; margin-top:0.428571rem; }
.adlc-ritem { background:var(--ct-card); border-radius:0.857143rem; padding:0.714286rem 0.857143rem; }
.adlc-ritemh { display:flex; align-items:center; justify-content:space-between; gap:0.571429rem; margin-bottom:0.428571rem; }
.adlc-ritemh b { font-size:0.928571rem; font-family:var(--ct-mono); font-weight:600; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
.adlc-ritem .adlc-rfield { border-top:0; padding:0.428571rem 0; }
.adlc-rmap { display:grid; gap:0.428571rem; margin-top:0.428571rem; }
.adlc-rrow { display:grid; grid-template-columns:minmax(8rem, 32%) minmax(0, 1fr) 2rem; gap:0.571429rem; align-items:start; }
.adlc-rrow .adlc-rkey { width:100%; font-size:0.857143rem; font-family:var(--ct-mono); }
.adlc-rval { min-width:0; }
.adlc-rdel { all:unset; cursor:pointer; width:2rem; height:2rem; display:inline-flex; align-items:center; justify-content:center; border-radius:50%; color:var(--ct-muted); }
.adlc-rdel:hover { background:var(--ct-card2); color:var(--ct-fg); }
.adlc-rdel .ct-i { width:0.928571rem; height:0.928571rem; }
.adlc-radd { all:unset; cursor:pointer; display:inline-flex; align-items:center; gap:0.285714rem; color:var(--ct-muted); font-size:0.892857rem; padding:0.285714rem 0.571429rem; border-radius:0.642857rem; justify-self:start; }
.adlc-radd:hover { background:var(--ct-card2); color:var(--ct-fg); }
.adlc-rrole { display:grid; grid-template-columns:minmax(0, 2fr) minmax(0, 1fr) minmax(0, 2fr); gap:0.428571rem; }
.adlc-rpart { display:grid; gap:0.214286rem; min-width:0; }
.adlc-rpart span { font-size:0.785714rem; color:var(--ct-muted); }
.adlc-rtextarea { width:100%; min-height:4.714286rem; resize:vertical; padding:0.714286rem 0.857143rem; font-family:var(--ct-mono); font-size:0.857143rem; line-height:1.45; }
.adlc-mono { font-family:var(--ct-mono); font-size:0.857143rem; }
.adlc-rfields .ct-input, .adlc-ritem .ct-input, .adlc-rval .ct-input, .adlc-rfields .adlc-stextbox { width:100%; }
.adlc-rnum { width:8rem; max-width:100%; }
.adlc-rnum .ct-input { width:100%; height:2.285714rem; box-sizing:border-box; }
.adlc-rline { display:flex; align-items:center; gap:0.571429rem; flex-wrap:wrap; padding-top:0.5rem; }
.adlc-rline > .ct-input { flex:1 1 14rem; height:2.285714rem; box-sizing:border-box; }
.adlc-ractions { display:flex; align-items:center; gap:0.428571rem; flex-wrap:wrap; }
.adlc-rline .ct-btn { height:2rem; padding:0 0.642857rem; }
.adlc-rpers { margin-bottom:0.571429rem; color:var(--ct-muted); font-size:0.857143rem; }
.adlc-rtools { display:flex; align-items:flex-start; justify-content:space-between; gap:0.857143rem; margin-top:0.857143rem; flex-wrap:wrap; }
.adlc-rprev { flex:1; min-width:15rem; }
.adlc-rprev summary { cursor:pointer; font-size:0.892857rem; color:var(--ct-muted); font-weight:600; }
.adlc-pre { margin:0.428571rem 0 0; background:var(--ct-bg); border:0.071429rem solid var(--ct-border); border-radius:0.642857rem; padding:0.571429rem 0.714286rem; font-family:var(--ct-mono); font-size:0.785714rem; white-space:pre-wrap; overflow-wrap:anywhere; }
.adlc-opts.adlc-sm-opts { grid-template-columns:repeat(auto-fill, minmax(8.5rem, 13rem)); grid-auto-rows:1fr; }
.adlc-opts.adlc-sm-opts .adlc-opt { min-height:10.75rem; }
.adlc-rmap.adlc-roles .adlc-rrow { grid-template-columns:minmax(8.571429rem, 22%) minmax(0, 1fr) 2rem; align-items:center; }
.adlc-rmap.adlc-roles .adlc-rrole { grid-template-columns:minmax(0, 3fr) minmax(0, 1fr) minmax(0, 2fr); }
.adlc-rmap.adlc-roles .adlc-rpart span { display:none; }
.adlc-rmap.adlc-roles .ct-input { height:2.285714rem; box-sizing:border-box; }
.adlc-rhead { font-size:0.785714rem; color:var(--ct-muted); }
.adlc-rhead > span, .adlc-rhead .adlc-rrole span { padding-left:0.285714rem; }
@media (max-width: 760px) { .adlc-rmap.adlc-roles .adlc-rrow { grid-template-columns:1fr 2rem; } .adlc-rhead { display:none !important; } .adlc-rmap.adlc-roles .adlc-rpart span { display:block; } }
@media (max-width: 760px) { .adlc-rrow { grid-template-columns:1fr 2rem; } .adlc-rrow .adlc-rval { grid-column:1 / -1; grid-row:2; } .adlc-rrole { grid-template-columns:1fr; } }
.adlc-settings-head h2 { margin:0; font-size:1.071429rem; font-weight:600; }
.adlc-settings-head div { color:var(--ct-muted); font-size:0.892857rem; margin-top:0.142857rem; }
.adlc-grouphead { display:flex; align-items:center; gap:0.428571rem; padding:0.428571rem 1rem 0; }
.adlc-grouphead b { font-size:0.857143rem; color:var(--ct-muted); }
.adlc-set-ico { display:inline-flex; align-items:center; justify-content:center; width:1.142857rem; height:1.142857rem; flex:none; color:var(--ct-fg); opacity:.75; }
.adlc-set-ico .ct-i { width:1.071429rem; height:1.071429rem; }
.adlc-grouphead .adlc-set-ico { width:0.928571rem; height:0.928571rem; }
.adlc-grouphead .adlc-set-ico .ct-i { width:0.857143rem; height:0.857143rem; }
.adlc-color-dot { display:inline-block; width:0.5rem; height:0.5rem; border-radius:50%; margin-right:0.321429rem; vertical-align:middle; }
.adlc-color-red { background:var(--ct-err); }
.adlc-color-orange { background:var(--ct-warn); }
.adlc-color-yellow { background:color-mix(in srgb, var(--ct-warn) 55%, var(--ct-ok)); }
.adlc-groupreset { all:unset; cursor:pointer; display:inline-flex; align-items:center; gap:0.285714rem; margin-left:auto; padding:0.142857rem 0.428571rem; border-radius:71.357143rem; color:var(--ct-muted); font-size:0.821429rem; }
.adlc-groupreset:hover { background:var(--ct-card2); color:var(--ct-fg); }
.adlc-groupreset .adlc-reset-i { width:0.857143rem; height:0.857143rem; }
.adlc-confirm { display:flex; align-items:center; gap:0.571429rem; flex-wrap:wrap; margin:0.714286rem 1rem; padding:0.571429rem 0.714286rem; border:0.071429rem solid color-mix(in srgb, var(--ct-warn) 45%, var(--ct-border)); border-radius:0.642857rem; background:color-mix(in srgb, var(--ct-warn) 14%, transparent); color:var(--ct-warn); font-size:0.892857rem; }
.adlc-confirm-text { flex:1; min-width:12rem; }
.adlc-neg { background:var(--ct-err); border-color:var(--ct-err); color:#fff; font-weight:600; }
.adlc-neg:hover { border-color:var(--ct-err); opacity:.9; }
.adlc-opt[aria-checked="true"] { border-color:var(--ct-accent); background:color-mix(in srgb, var(--ct-accent) 10%, transparent); }
.adlc-opt.implied[aria-checked="true"] { border-style:dashed; background:var(--ct-card); }
.adlc-json .jk { color:var(--ct-accent); }
.adlc-json .js { color:var(--ct-ok); }
.adlc-json .jd { color:var(--ct-info, #6aa6e8); }
.adlc-json .jb { color:var(--ct-warn); }
.adlc-json .jn { color:var(--ct-muted); }
.adlc-diff .add { color:var(--ct-ok); }
.adlc-diff .rem { color:var(--ct-err); }
.ct-note.ct-note-err { color:var(--ct-err); border-color:color-mix(in srgb, var(--ct-err) 45%, var(--ct-border)); background:color-mix(in srgb, var(--ct-err) 10%, transparent); }
.adlc-panel-top.adlc-scope-row { display:flex; }
.adlc-scope-ask { display:inline-flex; color:var(--ct-warn); }
/* The board switch sets the height; the Unread chip matches it. */
.adlc-scope-row { display:inline-flex; align-items:stretch; gap:0.428571rem; }
.adlc-unread { display:inline-flex; gap:0.214286rem; }
/* Nothing unread and the filter off: the chip takes the plain control colours. While the filter is
   on it stays yellow, so the filter is visible even at zero. */
button.ct-chip.ct-chip-unread.adlc-unread-none { background:var(--ct-panel); border-color:var(--ct-border); color:var(--ct-muted); }
button.ct-chip.ct-chip-unread.adlc-unread-none:hover { border-color:var(--ct-muted); color:var(--ct-fg); }
.adlc-unread > * { height:auto !important; min-height:0 !important; }
.adlc-scope-ask-off { visibility:hidden; }
.adlc-panel-top .ct-seg { flex:1; }
.adlc-panel-top .ct-seg button { flex:1; justify-content:center; }
.adlc-panel-empty { flex:1; display:flex; flex-direction:column; align-items:center; justify-content:center; text-align:center; gap:0.428571rem; padding:4.857143rem 0.857143rem 1.428571rem; color:var(--ct-muted); font-size:0.928571rem; line-height:1.45; }
/* Narrow frames give buttons a taller touch size; this one keeps the page's size. */
.adlc-panel-empty .ct-btn { min-height:0; }
/* The extra top room puts the side panel's empty state level with the page's, which sits below the column headers. */
.adlc-panel-empty b { color:var(--ct-fg); font-size:1.071429rem; font-weight:600; }
.ct-panel .ct-nextup { flex:1; display:flex; flex-direction:column; }
.adlc-empty { display:flex; flex-direction:column; align-items:center; text-align:center; gap:0.428571rem; margin:2.857143rem auto 1.428571rem; max-width:32rem; padding:0 1rem; color:var(--ct-muted); font-size:0.928571rem; line-height:1.45; }
.adlc-empty b { color:var(--ct-fg); font-size:1.071429rem; font-weight:600; }
.adlc-empty-ico { display:inline-flex; width:2.285714rem; height:2.285714rem; align-items:center; justify-content:center; border-radius:50%; background:var(--ct-card2); color:var(--ct-accent); margin-bottom:0.142857rem; }
.adlc-empty-ico .ct-i { width:1.142857rem; height:1.142857rem; }
.adlc-empty-cmd { font-family:var(--ct-mono); font-size:0.857143rem; background:var(--ct-card2); border-radius:0.428571rem; padding:0.214286rem 0.571429rem; color:var(--ct-fg); }
.adlc-empty-acts { display:flex; gap:0.428571rem; flex-wrap:wrap; justify-content:center; margin-top:0.285714rem; }
.adlc-rnumwrap { display:flex; flex-direction:column; gap:0.214286rem; }
.adlc-rnum.bad .ct-input { border-color:var(--ct-err); box-shadow:0 0 0 0.071429rem var(--ct-err); }
.adlc-rnumwrap .adlc-serr { margin-top:0; min-height:0; }
.adlc-opt .rd { width:1rem; height:1rem; border-radius:50%; border:0.107143rem solid var(--ct-muted); margin-top:0.142857rem; display:grid; place-items:center; }
.adlc-opt[aria-checked="true"] .rd { border-color:var(--ct-accent); }
.adlc-opt[aria-checked="true"] .rd::after { content:""; width:0.5rem; height:0.5rem; border-radius:50%; background:var(--ct-accent); }
.adlc-card { background:var(--ct-panel); border:0.071429rem solid var(--ct-border); border-radius:0.714286rem; margin-bottom:0.428571rem; overflow:hidden; }
.adlc-card[data-setting], .adlc-card[data-repo-setting] { margin-left:1rem; margin-right:1rem; }
.adlc-card-head { display:flex; gap:0.571429rem; align-items:center; padding:0.642857rem 0.785714rem; cursor:pointer; }
.adlc-card-head:hover { background:var(--ct-card); }
.adlc-card-head b { font-size:0.928571rem; display:block; }
.adlc-card-head small { display:block; color:var(--ct-muted); font-size:0.821429rem; margin-top:0.142857rem; }
.adlc-card-head small.adlc-prev { margin-top:0.428571rem; }
.adlc-prev-val { color:var(--ct-muted); font-weight:400; }
.adlc-code { font-family:var(--ct-mono); font-size:0.785714rem; }
.adlc-exp { color:var(--ct-muted); border-style:dashed; }
.adlc-expnote { display:flex; gap:0.571429rem; align-items:baseline; font-size:0.892857rem; color:var(--ct-muted); background:var(--ct-card2); border-radius:0.857143rem; padding:0.571429rem 0.857143rem; margin-top:0.571429rem; }
.adlc-expnote b { color:var(--ct-fg); font-weight:600; }
.adlc-serr { min-height:1.285714rem; line-height:1.285714rem; font-size:0.857143rem; color:var(--ct-err); white-space:nowrap; overflow:hidden; text-overflow:ellipsis; margin-top:0.428571rem; }
.adlc-stextrow { display:flex; gap:0.571429rem; align-items:center; margin-top:0.428571rem; flex-wrap:wrap; }
.adlc-stextbox { flex:1; min-width:12rem; display:flex; align-items:center; gap:0.571429rem; height:2.571429rem; padding:0 0.857143rem; border-radius:0.857143rem; background:var(--ct-bg); border:0.071429rem solid var(--ct-border); }
.adlc-stextbox:focus-within { border-color:var(--ct-accent); }
.adlc-stextbox.bad { border-color:var(--ct-err); box-shadow:0 0 0 0.071429rem var(--ct-err); }
.adlc-stextbox input { flex:1; min-width:0; height:100%; border:0; background:transparent; outline:none; color:var(--ct-fg); font-size:0.928571rem; font-family:inherit; }
.adlc-spark { font-size:1rem; line-height:1; user-select:none; }
.adlc-sprev { font-size:0.857143rem; color:var(--ct-muted); margin-top:0.571429rem; }
.adlc-moments { display:grid; gap:0.285714rem; margin-top:0.571429rem; }
.adlc-mom { display:grid; grid-template-columns:9.285714rem minmax(0, 1fr); gap:0.714286rem; align-items:baseline; }
.adlc-mom span { color:var(--ct-muted); font-size:0.857143rem; }
.adlc-mom b { font-weight:600; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
.adlc-chipsrow { display:flex; gap:0.428571rem; flex-wrap:wrap; align-items:center; margin-top:0.571429rem; }
.adlc-chipsrow > span { font-size:0.821429rem; color:var(--ct-muted); }
.adlc-token { all:unset; cursor:pointer; display:inline-flex; align-items:center; min-height:2rem; padding:0 0.714286rem; border-radius:71.357143rem; background:var(--ct-card2); border:0.071429rem solid var(--ct-border); color:var(--ct-fg); font-size:0.892857rem; line-height:1; }
.adlc-token:hover { border-color:var(--ct-muted); }
.adlc-token:disabled { opacity:.5; cursor:default; }
.adlc-token.maybe { border-style:dashed; background:transparent; color:var(--ct-muted); }
.adlc-token.active { border-color:var(--ct-accent); background:color-mix(in srgb, var(--ct-accent) 10%, transparent); }
.adlc-chipsrow .adlc-token[data-act="setting-placeholder"] { font-family:var(--ct-mono); font-size:0.857143rem; }
.adlc-note { color:var(--ct-muted); font-size:0.892857rem; margin-top:0.571429rem; }
.adlc-note code { background:var(--ct-card2); border-radius:0.428571rem; padding:0.071429rem 0.357143rem; }
.adlc-card-val { margin-left:auto; text-align:right; font-size:0.857143rem; font-weight:600; white-space:nowrap; max-width:14.285714rem; overflow:hidden; text-overflow:ellipsis; }
.adlc-pill { font-size:0.714286rem; padding:0 0.428571rem; border-radius:71.357143rem; border:0.071429rem solid var(--ct-border); color:var(--ct-muted); font-weight:400; margin-left:0.428571rem; }
.adlc-pill.ch { color:var(--ct-accent); border-color:#d9825b66; }
.adlc-body { padding:0.142857rem 2.928571rem 0.857143rem 2.571429rem; border-top:0.071429rem solid var(--ct-border); }
.adlc-body .ct-field-title { margin-top:0.571429rem; }
.adlc-stephead { display:flex; align-items:center; gap:0.571429rem; margin:1rem 0 0.142857rem; }
.adlc-stephead .ct-field-title { margin:0; }
.adlc-specchip { all:unset; cursor:pointer; margin-left:auto; display:inline-flex; align-items:center; gap:0.285714rem; height:1.5rem; padding:0 0.571429rem; box-sizing:border-box; border-radius:0.5rem; background:var(--ct-card2); border:0.071429rem solid var(--ct-border); color:var(--ct-muted); font-size:0.785714rem; line-height:1; white-space:nowrap; }
.adlc-specchip .ct-i { width:0.821429rem; height:0.821429rem; }
.adlc-specchip:hover { color:var(--ct-fg); border-color:var(--ct-accent); }
.adlc-specchip:hover .ct-i { color:var(--ct-accent); }
.adlc-specchip:focus-visible { outline:0.142857rem solid var(--ct-accent); outline-offset:0.142857rem; }
.adlc-bar { position:sticky; top:0; z-index:20; display:flex; align-items:center; gap:0.571429rem; padding:0.714286rem 1rem; background:var(--ct-panel); border-bottom:0.071429rem solid var(--ct-accent); flex-wrap:wrap; }
.adlc-bar .s { color:var(--ct-muted); font-size:0.857143rem; }
.adlc-change { display:grid; grid-template-columns:1.571429rem 1fr; gap:0.428571rem; margin-bottom:0.428571rem; font-size:0.857143rem; }
.adlc-change .v { color:var(--ct-muted); }
/* Updates wait while the pointer rests on the board, so cards never dodge a click. */
.adlc-queue-ind { position:fixed; right:0.857143rem; bottom:0.857143rem; z-index:55; padding:0.285714rem 0.642857rem; border:0.071429rem solid var(--ct-border); border-radius:71.357143rem; background:var(--ct-panel); color:var(--ct-muted); font-size:0.785714rem; box-shadow:0 0.285714rem 0.857143rem rgba(0,0,0,.35); pointer-events:none; }
/* Just arrived shelf + tinted zone + arrival glow */
.adlc-shelf { display:flex; flex-direction:column; gap:0.428571rem; padding:0.428571rem; border:0.071429rem dashed color-mix(in srgb, var(--ct-accent) 40%, var(--ct-border)); border-radius:0.785714rem; background:color-mix(in srgb, var(--ct-accent) 6%, transparent); }
.adlc-shelf-head { display:flex; align-items:center; gap:0.428571rem; padding:0.071429rem 0.142857rem; }
.adlc-shelf-title { display:inline-flex; align-items:center; gap:0.285714rem; color:var(--ct-accent); font-size:0.785714rem; font-weight:600; letter-spacing:.02em; }
.adlc-shelf-title .ct-i { width:0.857143rem; height:0.857143rem; }
.adlc-shelf-seen { all:unset; cursor:pointer; margin-left:auto; padding:0.142857rem 0.5rem; border:0.071429rem solid var(--ct-border); border-radius:71.357143rem; color:var(--ct-muted); font-size:0.785714rem; }
.adlc-shelf-seen:hover { color:var(--ct-fg); border-color:var(--ct-muted); }
.adlc-shelf-cards { display:flex; flex-direction:column; gap:0.5rem; }
.adlc-arrived { display:flex; flex-direction:column; gap:0.214286rem; }
.adlc-arrived > .ct-card { border-color:color-mix(in srgb, var(--ct-accent) 42%, var(--ct-border)); box-shadow:0 0 0 0.071429rem color-mix(in srgb, var(--ct-accent) 12%, transparent), 0 0 1.142857rem color-mix(in srgb, var(--ct-accent) 14%, transparent); }
.adlc-arrived > .ct-card.adlc-landed { animation:adlc-land-pulse 700ms ease-out 1; }
.adlc-arrival-pill { display:flex; align-items:center; gap:0.357143rem; padding:0 0.142857rem; font-size:0.785714rem; color:var(--ct-muted); min-height:1.285714rem; }
.adlc-arrival-pill-text { overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
.adlc-arrival-age { margin-left:auto; opacity:.75; font-variant-numeric:tabular-nums; white-space:nowrap; }
.adlc-earlier { display:flex; align-items:center; gap:0.428571rem; color:var(--ct-muted); font-size:0.785714rem; margin:0.142857rem 0 0; }
.adlc-earlier::before, .adlc-earlier::after { content:""; flex:1; height:0.071429rem; background:var(--ct-border); }
@keyframes adlc-land-pulse { 0% { box-shadow:0 0 0 0.214286rem color-mix(in srgb, var(--ct-accent) 42%, transparent); } 100% { box-shadow:0 0 0 0.071429rem color-mix(in srgb, var(--ct-accent) 12%, transparent); } }
/* Departure ghost stubs: one dashed line, destination icon on the edge it moved toward. */
.adlc-ghost { --adlc-ghost-color:var(--ct-muted); position:relative; display:flex; align-items:center; gap:0.357143rem; min-height:1.5rem; padding:0.142857rem 0.428571rem; border:0.071429rem dashed var(--ct-border); border-radius:0.5rem; color:var(--ct-muted); font-size:0.75rem; cursor:default; overflow:hidden; transition:border-color .15s ease, opacity .15s ease; }
.adlc-ghost-to-needs { --adlc-ghost-color:var(--ct-warn); }
.adlc-ghost-to-failed { --adlc-ghost-color:var(--ct-err); }
.adlc-ghost-to-working { --adlc-ghost-color:var(--ct-info); }
.adlc-ghost-to-done { --adlc-ghost-color:var(--ct-ok); }
.adlc-ghost-left { border-left:0.071429rem solid color-mix(in srgb, var(--adlc-ghost-color) 45%, var(--ct-border)); padding-left:0.428571rem; }
.adlc-ghost-right { border-right:0.071429rem solid color-mix(in srgb, var(--adlc-ghost-color) 45%, var(--ct-border)); padding-right:0.428571rem; }
.adlc-ghost-left:hover { border-left-color:color-mix(in srgb, var(--adlc-ghost-color) 70%, var(--ct-border)); }
.adlc-ghost-right:hover { border-right-color:color-mix(in srgb, var(--adlc-ghost-color) 70%, var(--ct-border)); }
.adlc-ghost-cue { display:inline-flex; align-items:center; gap:0.142857rem; flex:none; font-size:0.821429rem; line-height:1; }
.adlc-ghost-cue .ct-i { width:0.857143rem; height:0.857143rem; }
.adlc-ghost-arrow { font-weight:500; line-height:1; }
.adlc-ghost-title { flex:1; min-width:0; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
.adlc-ghost-decay { position:absolute; left:0; bottom:0; height:0.071429rem; width:100%; background:color-mix(in srgb, var(--adlc-ghost-color) 30%, transparent); transform-origin:left center; animation-name:adlc-ghost-decay; animation-timing-function:linear; animation-fill-mode:forwards; }
.adlc-ghost:hover .adlc-ghost-decay { animation-play-state:paused; }
@keyframes adlc-ghost-decay { from { transform:scaleX(1); } to { transform:scaleX(0); } }
/* Hover-linked ghost and arrived card pair */
.ct-cols.adlc-spotlighting .ct-card:not(.adlc-spot), .ct-cols.adlc-spotlighting .adlc-ghost:not(.adlc-spot) { opacity:.55; }
.ct-card.adlc-spot { box-shadow:0 0 0 0.142857rem color-mix(in srgb, var(--ct-accent) 65%, transparent); }
.adlc-ghost.adlc-spot { box-shadow:0 0 0 0.142857rem color-mix(in srgb, var(--ct-accent) 45%, transparent); border-color:color-mix(in srgb, var(--ct-accent) 55%, var(--ct-border)); }
.adlc-connector { position:fixed; inset:0; width:100vw; height:100vh; pointer-events:none; z-index:35; }
.adlc-connector path { fill:none; stroke:var(--ct-accent); stroke-width:1.4; stroke-dasharray:4 4; stroke-linecap:round; opacity:.65; }
@media (prefers-reduced-motion: reduce) {
  .adlc-arrived > .ct-card.adlc-landed, .adlc-ghost-decay { animation:none; }
  .adlc-arrived > .ct-card { animation:none; }
}
`;

async function api(method: 'GET' | 'POST', path: string, body?: unknown): Promise<{ status: number; body: any }> {
  try {
    const res = await host.serviceRequest({ method, path, ...(body !== undefined ? { body: JSON.stringify(body) } : {}) });
    let parsed: unknown = res.body;
    if (typeof res.body === 'string') {
      try {
        parsed = JSON.parse(res.body);
      } catch {
        parsed = null;
      }
    }
    serviceOnline = true;
    return { status: res.status, body: parsed };
  } catch {
    serviceOnline = false;
    return { status: 0, body: null };
  }
}

function rawSetting(id: string, fallback: string): string {
  const v = rawSettings[id];
  return v === undefined || v === null || v === '' ? fallback : String(v);
}

function toast(message: string): void {
  toastState = { message };
  if (toastTimer != null) clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => {
    toastState = null;
    render();
  }, 3600);
}

function detectPhone(): boolean {
  // A hidden page frame can report a zero width while it mounts. Only a real narrow
  // viewport counts as a phone; the host's device form factor is the other source.
  const narrow = typeof window !== 'undefined' && window.innerWidth > 0 && window.innerWidth <= 600;
  return devicePhone || narrow;
}

function preferredView(): 'board' | 'list' {
  return defaultView(phone, rawSetting('default-view', 'board'));
}

function syncPhone(): void {
  const next = detectPhone();
  if (next === phone) return;
  phone = next;
  if (!userPickedView && view !== 'settings') view = preferredView();
  render();
}

async function onReady(ctx: HostReadyContext): Promise<void> {
  ready = ctx;
  applyHostReady({ theme: ctx.theme, surface: ctx.surface }, document.documentElement);
  devicePhone = ctx.device?.formFactor === 'phone';
  phone = detectPhone();
  if (!rawSettings || Object.keys(rawSettings).length === 0) rawSettings = ctx.settings ?? {};
  if (!startedOnce) {
    startedOnce = true;
    userPickedView = false;
    view = preferredView();
    window.addEventListener('resize', syncPhone);
    // The frame may mount hidden, before its real width exists; check again after layout.
    window.setTimeout(syncPhone, 0);
    host.onSettings((s) => {
      rawSettings = s ?? {};
      if (!userPickedView && view !== 'settings') view = preferredView();
      backgroundRender();
    });
    host.onServiceEvent((event) => {
      if (event.topic === 'changed') void refreshSnapshot();
      if (event.topic === 'read-marks') {
        mergeReadMarks((event.data as { marks?: unknown } | null)?.marks);
        backgroundRender();
      }
      if (event.topic === 'archived-marks') {
        mergeArchivedMarks((event.data as { marks?: unknown } | null)?.marks);
        backgroundRender();
      }
      if (event.topic === 'hidden-done') {
        const keys = (event.data as { keys?: unknown } | null)?.keys;
        if (Array.isArray(keys)) {
          for (const key of keys) if (typeof key === 'string') hiddenDone.add(key);
          backgroundRender();
        }
      }
      if (event.topic === 'repo-filter') {
        const value = (event.data as { value?: unknown } | null)?.value;
        if (typeof value === 'string' && value !== repoFilter) {
          repoFilter = value;
          backgroundRender();
        }
      }
      if (event.topic === 'older-runs') {
        const on = (event.data as { on?: unknown } | null)?.on;
        if (typeof on === 'boolean' && on !== olderRuns) {
          olderRuns = on;
          backgroundRender();
        }
      }
      if (event.topic === 'unread-only') {
        const on = (event.data as { on?: unknown } | null)?.on;
        if (typeof on === 'boolean' && on !== unreadOnly) {
          unreadOnly = on;
          backgroundRender();
        }
      }
      if (event.topic === 'board-scope') {
        const scope = (event.data as { scope?: unknown } | null)?.scope;
        if ((scope === 'runs' || scope === 'chats') && scope !== boardScope) void setBoardScope(scope, false);
      }
    });
    root.addEventListener('focusout', (event) => {
      if (event.target instanceof HTMLSelectElement && selectRenderPending) {
        window.setTimeout(() => {
          if (selectRenderPending && !selectFocused()) render();
        }, 0);
      }
      const el = event.target as HTMLElement | null;
      if (!snapshotRenderPending || !el?.matches?.('input[type="number"][data-repo-key]')) return;
      const next = (event as FocusEvent).relatedTarget as Node | null;
      if (next && root?.contains(next)) return;
      window.setTimeout(() => {
        if (snapshotRenderPending && !repoNumberFocused()) {
          snapshotRenderPending = false;
          render();
        }
      }, 150);
    });
    host.onItem((item) => void handleItem(item));
    void host.storage
      .get(BOARD_SCOPE_KEY)
      .then((stored) => {
        const scope = boardScopeOf(stored);
        if (scope !== boardScope) void setBoardScope(scope, false);
      })
      .catch(() => {});
    void host.storage
      .get(ARCHIVED_KEY)
      .then((stored) => {
        mergeArchivedMarks(stored);
        render();
      })
      .catch(() => {});
    void host.storage
      .get(READ_KEY)
      .then((stored) => {
        mergeReadMarks(stored);
        render();
      })
      .catch(() => {});
    void host.storage
      .get(UNREAD_ONLY_KEY)
      .then((stored) => {
        if (stored === true) void setUnreadOnly(true, false);
      })
      .catch(() => {});
    void host.storage
      .get(OLDER_RUNS_KEY)
      .then((stored) => {
        if (stored === true) void setOlderRuns(true, false);
      })
      .catch(() => {});
    void host.storage
      .get(REPO_FILTER_KEY)
      .then((stored) => {
        if (typeof stored === 'string' && stored) {
          repoFilter = stored;
          render();
        }
      })
      .catch(() => {});
    watchProjects();
    void host.storage
      .get(HIDDEN_DONE_KEY)
      .then((stored) => {
        if (Array.isArray(stored)) {
          hiddenDone = new Set(stored.filter((id): id is string => typeof id === 'string'));
          render();
        }
      })
      .catch(() => {});
    void host.storage
      .get(EMPTY_SEED_KEY)
      .then((stored) => {
        if (typeof stored === 'string' && stored) {
          emptySeed = stored;
          render();
        } else {
          void host.storage.set(EMPTY_SEED_KEY, emptySeed as never).catch(() => {});
        }
      })
      .catch(() => {});
    timers.push(window.setInterval(() => void refreshSnapshot(), 5000));
    timers.push(window.setInterval(() => backgroundRender(), 30000));
    await refreshSnapshot();
  }
  render();
}
let startedOnce = false;

// OpenChamber pushes its project list; the service checks each folder once and caches it, so a
// list that does not change costs nothing.
function watchProjects(): void {
  if (typeof host.onProjects !== 'function') return;
  host
    .onProjects((snapshot) => {
      if (snapshot.state !== 'ready') return;
      chatProjects = snapshot.projects.map((p) => ({ id: p.id, name: p.name, directory: p.directory }));
      syncChatSubscriptions();
      const projects = snapshot.projects.map((p) => ({ name: p.name, directory: p.directory }));
      const signature = JSON.stringify(projects);
      if (signature === projectSignature) return;
      projectSignature = signature;
      void api('POST', '/project-repos', { directories: projects.map((p) => p.directory) }).then((res) => {
        if (signature !== projectSignature || res.status !== 200 || !Array.isArray(res.body?.projects)) return;
        const seen = new Set<string>();
        const found: Array<{ commonDir: string; name: string }> = [];
        res.body.projects.forEach((entry: { directory?: string; commonDir?: string | null; adlc?: boolean }, index: number) => {
          if (entry.directory) projectCommonDirs.set(entry.directory, entry.commonDir ?? null);
          if (!entry.adlc || !entry.commonDir || seen.has(entry.commonDir)) return;
          seen.add(entry.commonDir);
          found.push({ commonDir: entry.commonDir, name: projects[index]?.name || repoNameOf({ commonDir: entry.commonDir }) });
        });
        adlcProjects = found;
        backgroundRender();
      });
    })
    .catch(() => {});
}

/** Keep one live session subscription per project. In ADLC runs too, so the All switch can show
 *  that a chat outside the runs needs the person. */
function syncChatSubscriptions(): void {
  const wanted = typeof host.onSessions === 'function' ? new Set(chatProjects.map((p) => p.id)) : new Set<string>();
  for (const [id, stop] of [...chatUnsubs]) {
    if (wanted.has(id)) continue;
    try {
      stop();
    } catch {
      /* already released */
    }
    chatUnsubs.delete(id);
    chatSessions.delete(id);
  }
  for (const id of wanted) {
    if (chatUnsubs.has(id)) continue;
    // A placeholder keeps a second sync from subscribing again while the first registers.
    chatUnsubs.set(id, () => {});
    host
      .onSessions(id, (snapshot) => {
        const before = boardScope === 'chats' || chatNeedsYou();
        chatSessions.set(id, snapshot.sessions);
        if (boardScope === 'chats') syncTransitions();
        // In ADLC runs, a chat change redraws only when the All switch's needs-you mark changes.
        if (boardScope === 'chats' || before !== chatNeedsYou()) backgroundRender();
      })
      .then((stop) => {
        if (chatUnsubs.has(id)) chatUnsubs.set(id, stop);
        else stop();
      })
      .catch(() => chatUnsubs.delete(id));
  }
}

async function setBoardScope(next: 'runs' | 'chats', save = true): Promise<void> {
  boardScope = next;
  if (save) {
    // Saved for the next load, and sent to the other open frames (the page and the side panel).
    void host.storage.set(BOARD_SCOPE_KEY, next as never).catch(() => {});
    void api('POST', '/board-scope', { scope: next });
  }
  syncChatSubscriptions();
  syncTransitions();
  render();
}

/** The repository key of a project folder: its git common folder, else the folder itself. */
function projectRepoKey(directory: string): string {
  return projectCommonDirs.get(directory) || directory;
}

/** The chats for the All chats board: top-level, not archived, and not the chats of an ADLC run.
 *  Idle chats older than a week stay off unless Older runs is on, or their transcript matches the
 *  search (`also`). */
function listedChats(anyScope = false, also: ReadonlyMap<string, TranscriptHit> = new Map()): Array<{ session: GuestSessionRecord; project: { id: string; name: string; directory: string } }> {
  if (boardScope !== 'chats' && !anyScope) return [];
  const runChats = new Set<string>();
  for (const run of allRuns()) for (const id of runSessions(run)) runChats.add(id);
  const now = Date.now();
  const everySession = [...chatSessions.values()].flat().filter((session) => !sessionArchived(session));
  const out: Array<{ session: GuestSessionRecord; project: { id: string; name: string; directory: string } }> = [];
  for (const project of chatProjects) {
    for (const listed of chatSessions.get(project.id) ?? []) {
      if (listed.parentId || sessionArchived(listed) || runChats.has(listed.id)) continue;
      // The card follows the chat's subagents and child runs too, so it stays out of Done while they work.
      const session = { ...listed, activity: treeActivity(listed.id, everySession) };
      const idle = session.activity === 'idle' || session.activity === 'unknown';
      if (idle && !olderRuns && !also.has(session.id) && !sessionUnread(session) && now - session.updatedAt > CHAT_RECENT_MS) continue;
      out.push({ session, project });
    }
  }
  return out;
}

function chatModels(repo = '', searchText = shownQuery()): BoardCardModel[] {
  const query = searchText.trim().toLowerCase();
  const hits = query ? transcriptHitsFor(searchText) : new Map<string, TranscriptHit>();
  const colors = repoColorMap(runRepos());
  const out: BoardCardModel[] = [];
  for (const { session, project } of listedChats(false, hits)) {
    if (repo && projectRepoKey(project.directory) !== repo) continue;
    const model = chatModel({ ...session, unread: sessionUnread(session) }, project.name);
    const color = colors.get(projectRepoKey(project.directory));
    let card: BoardCardModel = color ? { ...model, metaIconColor: color } : model;
    if (query && !`${card.title} ${card.meta} ${card.reason}`.toLowerCase().includes(query)) {
      // Only the transcript matches: the reason line shows where.
      const hit = hits.get(session.id);
      if (!hit) continue;
      card = { ...card, reason: hit.snippet || `${hit.matchCount} ${hit.matchCount === 1 ? 'match' : 'matches'} in the chat`, reasonTone: 'muted' };
    }
    out.push(card);
  }
  return out;
}

// ------------------------------------------------------------------ transcript search

type TranscriptHit = { snippet: string; matchCount: number };

// The last answer from OpenChamber's message index, for one query. `available` is false when the
// index cannot be reached; search then matches card text only.
let transcript: { query: string; hits: Map<string, TranscriptHit>; available: boolean } = { query: '', hits: new Map(), available: true };
let transcriptTimer: number | null = null;
let transcriptAsked = '';

/** OpenChamber searches only a query with a word of three or more characters. */
function searchableQuery(text: string): boolean {
  return text
    .trim()
    .split(/\s+/)
    .some((word) => Array.from(word).length >= 3);
}

/** The transcript hits for the query on screen, keyed by top-level chat. */
function transcriptHitsFor(text: string): Map<string, TranscriptHit> {
  return transcript.query === text.trim() ? transcript.hits : new Map();
}

/** A hit in a subagent's session counts for the chat that started it. */
function topLevelChat(sessionId: string): string {
  const parents = new Map<string, string | null>();
  for (const list of chatSessions.values()) for (const s of list) parents.set(s.id, s.parentId ?? null);
  let id = sessionId;
  for (let depth = 0; depth < 20; depth++) {
    const parent = parents.get(id);
    if (!parent) return id;
    id = parent;
  }
  return id;
}

// The query the cards follow. While a message search runs, the board keeps the last finished
// results, so cards do not jump on every keystroke; the search box shows a spinner instead.
let lastShownQuery = '';

function shownQuery(): string {
  // Like OpenChamber's own search, a query filters once a word has three characters, so the first
  // letters typed never empty the board.
  if (!searchableQuery(search)) {
    lastShownQuery = '';
    return '';
  }
  if (transcriptPending()) return lastShownQuery;
  lastShownQuery = search;
  return search;
}

/** Whether the message search for the query on screen has not answered yet. */
function transcriptPending(): boolean {
  const query = search.trim();
  return serviceOnline && searchableQuery(query) && transcript.query !== query;
}

/** Ask the service for transcript matches once typing pauses. */
function scheduleTranscriptSearch(): void {
  if (transcriptTimer != null) clearTimeout(transcriptTimer);
  const query = search.trim();
  if (view === 'settings' || !searchableQuery(query)) {
    transcriptAsked = '';
    lastShownQuery = '';
    transcript = { query: '', hits: new Map(), available: transcript.available };
    return;
  }
  transcriptTimer = window.setTimeout(() => {
    transcriptTimer = null;
    void runTranscriptSearch(query);
  }, 250);
}

async function runTranscriptSearch(query: string): Promise<void> {
  transcriptAsked = query;
  const res = await api('GET', `/search?q=${encodeURIComponent(query)}`);
  // A newer query was typed meanwhile: drop this answer.
  if (transcriptAsked !== query || search.trim() !== query) return;
  const hits = new Map<string, TranscriptHit>();
  const available = res.status === 200 && res.body?.available === true;
  if (available && Array.isArray(res.body.hits)) {
    for (const hit of res.body.hits as Array<{ sessionId?: unknown; snippet?: unknown; matchCount?: unknown }>) {
      if (typeof hit.sessionId !== 'string') continue;
      const id = topLevelChat(hit.sessionId);
      const prior = hits.get(id);
      const matchCount = (typeof hit.matchCount === 'number' ? hit.matchCount : 1) + (prior?.matchCount ?? 0);
      hits.set(id, { snippet: prior?.snippet || (typeof hit.snippet === 'string' ? hit.snippet : ''), matchCount });
    }
  }
  transcript = { query, hits, available };
  render();
}

function repoNumberFocused(): boolean {
  const active = document.activeElement;
  return (
    !!root &&
    active instanceof HTMLInputElement &&
    active.type === 'number' &&
    !!active.dataset.repoKey &&
    root.contains(active)
  );
}

async function refreshSnapshot(): Promise<void> {
  const res = await api('GET', '/snapshot');
  if (res.status === 200 && res.body?.ok) {
    const next = res.body as SnapshotReply;
    let stopped = false;
    if (stopping.size) {
      const runs = next.snapshot?.runs ?? [];
      for (const id of [...stopping]) {
        const run = runs.find((item) => item.run === id);
        if (!run || run.canStop !== true) {
          stopping.delete(id);
          stopped = true;
        }
      }
    }
    const changed = next.version !== reply.version || JSON.stringify(next.questions) !== JSON.stringify(reply.questions);
    reply = next;
    if (changed || stopped || !transitions.initialized) syncTransitions();
    const nextSettings = next.snapshot?.settingsVersion;
    if (typeof nextSettings === 'number' && nextSettings !== settingsVersion) {
      const first = settingsVersion === null;
      settingsVersion = nextSettings;
      if (!first && settingsData) void reloadYouFromElsewhere();
    }
    if (changed || stopped) {
      if (repoNumberFocused()) snapshotRenderPending = true;
      else if (boardHoverActive()) queueHoverUpdate();
      else render();
    } else if (!serviceOnline) render();
  } else {
    if (serviceOnline) {
      serviceOnline = false;
      render();
    }
  }
}

// ------------------------------------------------------------------ models

function questionFor(run: AdlcRun & { sessions?: string[] }): OpenQuestion | null {
  for (const id of runSessions(run)) {
    const q = reply.questions[id];
    if (q) return q;
  }
  if (run.state === 'waiting' && run.session?.leader) {
    const q = reply.questions[run.session.leader];
    if (q) return q;
  }
  return null;
}

function targetSessionOf(run: AdlcRun): string {
  return chatSessionOf(run, questionFor(run)?.sessionId ?? null);
}

function runSessions(run: AdlcRun & { sessions?: string[] }): string[] {
  const ids: string[] = [];
  if (run.session?.open) ids.push(run.session.open);
  if (run.session?.holder) ids.push(run.session.holder);
  if (Array.isArray(run.sessions)) for (const id of run.sessions) if (typeof id === 'string') ids.push(id);
  return [...new Set(ids)];
}

/** An archived or deleted card stays off the board: a finished run while it does not work again,
 *  a live run while it keeps the state it had when it was archived. */
function isHiddenDone(run: AdlcRun): boolean {
  return (hiddenDone.has(run.run) && ARCHIVABLE.has(run.state as string)) || hiddenDone.has(`${run.run}@${run.state}`);
}

/** The key that hides a run's card: its id when finished, else its id with its current state. */
function hiddenKey(runId: string): string {
  const run = runById(runId);
  return !run || ARCHIVABLE.has(run.state as string) ? runId : `${runId}@${run.state}`;
}

function shownRun(run: AdlcRun): boolean {
  // Claude Code runs are outside this extension's first version: they have no OpenChamber chat to open.
  return run.harness !== 'claude-code';
}

function canOpenChat(run: AdlcRun): boolean {
  const target = targetSessionOf(run);
  return shownRun(run) && !!target && (run.session?.gone !== true || target !== run.session?.open);
}

function listedRuns(): AdlcRun[] {
  // A stopped or done run whose chat a newer run uses leaves first, so archiving the newer run
  // does not bring the older one back.
  return newestRunPerChat(allRuns().filter(shownRun)).filter((run) => !isHiddenDone(run));
}

function runRepoKey(run: AdlcRun): string {
  return run.commonDir || repoNameOf(run);
}

/** The repositories of the runs on the board, for the repository filter, by name. */
function runRepos(): Array<{ key: string; name: string }> {
  const names = new Map<string, string>();
  for (const run of listedRuns()) {
    const key = runRepoKey(run);
    if (key && !names.has(key)) names.set(key, repoNameOf(run) || key);
  }
  // In All chats, the projects that have a chat on the board are choices too.
  for (const { project } of listedChats()) {
    const key = projectRepoKey(project.directory);
    if (!names.has(key)) names.set(key, project.name);
  }
  return [...names].map(([key, name]) => ({ key, name })).sort((a, b) => a.name.localeCompare(b.name));
}

/** The filter that applies: a repository with no run left on the board shows all again. */
function activeRepoFilter(): string {
  return repoFilter && runRepos().some((r) => r.key === repoFilter) ? repoFilter : '';
}

/** The transcript hit of a run through any of its chats. */
function runTranscriptHit(run: AdlcRun, hits: ReadonlyMap<string, TranscriptHit>): TranscriptHit | undefined {
  for (const id of runSessions(run)) {
    const hit = hits.get(topLevelChat(id));
    if (hit) return hit;
  }
  return undefined;
}

function allModels(repo = '', searchText = shownQuery()): BoardCardModel[] {
  const runs = listedRuns().filter((run) => !repo || runRepoKey(run) === repo);
  const colors = repoColorMap(runRepos());
  const query = searchText.trim().toLowerCase();
  const hits = query ? transcriptHitsFor(searchText) : new Map<string, TranscriptHit>();
  return runs.flatMap((run) => {
    const q = questionFor(run);
    const model = runModel(run, q?.title ?? null, Date.now(), q?.sessionId ?? null);
    const color = colors.get(runRepoKey(run));
    let card: BoardCardModel = color ? { ...model, metaIconColor: color } : model;
    // A run whose chat OpenChamber marks unread carries the Unread chip, like a plain chat.
    if (runUnread(run)) card = { ...card, chips: [...(card.chips ?? []), { kind: 'unread', label: 'Unread' }] };
    if (query && !`${card.title} ${card.meta} ${card.reason}`.toLowerCase().includes(query)) {
      // Only the transcript matches: the reason line shows where.
      const hit = runTranscriptHit(run, hits);
      if (!hit) return [];
      card = { ...card, reason: hit.snippet || `${hit.matchCount} ${hit.matchCount === 1 ? 'match' : 'matches'} in the chat`, reasonTone: 'muted' };
    }
    return [card];
  });
}

/** Whether OpenChamber marks one of the run's chats unread. */
function runUnread(run: AdlcRun): boolean {
  const ids = new Set(runSessions(run));
  if (!ids.size) return false;
  for (const list of chatSessions.values()) for (const session of list) if (sessionUnread(session) && ids.has(session.id)) return true;
  return false;
}

// Every column can archive all its cards at once, or delete them with Shift.

function bulkText(title: string, count: number, remove: boolean): { label: string; confirm: string } {
  const what = `${count} ${count === 1 ? 'card' : 'cards'} in ${title}`;
  return remove
    ? { label: `Delete all ${count} in ${title}`, confirm: `Delete the chats of all ${what}?` }
    : { label: `Archive all ${count} in ${title}`, confirm: `Archive the chats of all ${what}?` };
}

function sections(models: CardModel[]): Section[] {
  return buildSections(models, { selected }).map((section) => {
    const count = section.models.length;
    if (!count) return section;
    const unread = section.models.filter(isUnread).length;
    const read = unread ? [{ act: 'column-read', icon: 'check-line', label: `Mark ${unread} in ${section.title} as read` }] : [];
    return { ...section, bulk: [...read, { act: 'bulk-archive', icon: shiftHeld ? 'delete-bin-line' : 'archive-line', armed: shiftHeld, ...bulkText(section.title, count, shiftHeld) }] };
  });
}

/** The cards of the current view, as the page and the side panel both show them. */
function panelModels(): BoardCardModel[] {
  const q = shownQuery().trim().toLowerCase();
  return boardModels(activeRepoFilter()).filter((m) => !q || `${m.title} ${m.meta} ${m.reason}`.toLowerCase().includes(q));
}

/** Archive, or delete, the chats of every card in one column of the view the person sees. */
async function bulkArchive(column: string, remove: boolean): Promise<void> {
  const section = sections(panelModels()).find((s) => s.id === column);
  const targets = section?.models ?? [];
  if (!targets.length) return;
  let done = 0;
  let failed = 0;
  for (const model of targets) {
    const isChat = model.id.startsWith('chat:');
    const run = isChat ? undefined : runById(model.id);
    const act = isChat ? 'archive-chat' : run?.session?.open && run.session.gone !== true ? 'archive-run' : 'hide-run';
    if (act === 'hide-run') {
      hiddenDone.add(hiddenKey(model.id));
      done++;
      continue;
    }
    if (act === 'archive-chat') {
      const sessionId = model.id.replace(/^chat:/, '');
      const res = await api('POST', remove ? '/chat/delete' : '/chat/archive', { sessionId });
      if (res.status === 200 && res.body?.ok) {
        markChatsArchived([sessionId]);
        for (const [id, list] of chatSessions) chatSessions.set(id, list.filter((s) => s.id !== sessionId));
        done++;
      } else failed++;
      continue;
    }
    const res = await api('POST', remove ? '/done/delete' : '/done/archive', { run: model.id });
    if ((res.status === 200 && res.body?.ok) || res.status === 404) {
      hiddenDone.add(hiddenKey(model.id));
      done++;
    } else failed++;
  }
  persistHiddenDone();
  if (selected && targets.some((m) => m.id === selected)) selected = null;
  const verb = remove ? 'Deleted' : 'Archived';
  toast(failed ? `${verb} ${done}; ${failed} could not be ${remove ? 'deleted' : 'archived'}.` : `✓ ${verb} ${done} ${done === 1 ? 'card' : 'cards'} in ${section?.title ?? column}.`);
  reply = { ...reply, version: -1 };
  void refreshSnapshot();
  render();
}

/** The unread chats behind the unread cards of one column of the view the person sees. */
function columnUnreadIds(column: string): string[] {
  const section = sections(panelModels()).find((s) => s.id === column);
  const ids = new Set<string>();
  const unread = new Map<string, boolean>();
  for (const list of chatSessions.values()) for (const session of list) if (sessionUnread(session)) unread.set(session.id, true);
  for (const model of (section?.models ?? []).filter(isUnread)) {
    if (model.id.startsWith('chat:')) ids.add(model.id.slice(5));
    const run = runById(model.id);
    if (run) for (const id of runSessions(run)) if (unread.has(id)) ids.add(id);
  }
  return [...ids];
}

function counts() {
  const s = sections(allModels());
  const count = (id: string) => s.find((x) => x.id === id)?.models.length ?? 0;
  return { needs: count('needs'), failed: count('failed'), working: count('working') };
}

// ------------------------------------------------------------------ render

type FocusSnapshot = { selector: string; text: boolean; value?: string; start?: number | null; end?: number | null };

function fieldSelector(el: Element): string | null {
  if (el.id) return `#${CSS.escape(el.id)}`;
  for (const attr of ['data-setting-text', 'data-repo-text', 'data-repo-number', 'data-input', 'data-field', 'data-custom', 'data-repoint-text']) {
    const value = el.getAttribute(attr);
    if (value !== null) return `[${attr}="${CSS.escape(value)}"]`;
  }
  const name = el.getAttribute('name');
  return name ? `[name="${CSS.escape(name)}"]` : null;
}

/** Remember the focused field and its caret before a full redraw replaces the DOM. */
function captureFocus(): FocusSnapshot | null {
  const active = document.activeElement as HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement | null;
  if (!active || !root.contains(active) || !active.matches('input, textarea, select')) return null;
  const selector = fieldSelector(active);
  if (!selector) return null;
  const tag = active.tagName;
  const input = active as HTMLInputElement;
  const text = tag !== 'SELECT' && !['checkbox', 'radio', 'button', 'submit'].includes(input.type);
  return {
    selector,
    text,
    value: text ? active.value : undefined,
    start: text ? input.selectionStart : null,
    end: text ? input.selectionEnd : null,
  };
}

function restoreFocus(snapshot: FocusSnapshot | null): void {
  if (!snapshot || !root) return;
  const el = root.querySelector<HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement>(snapshot.selector);
  if (!el) return;
  if (snapshot.text && snapshot.value !== undefined && el.value !== snapshot.value) el.value = snapshot.value;
  try {
    el.focus({ preventScroll: true });
  } catch {
    el.focus();
  }
  if (snapshot.text && snapshot.start != null && typeof (el as HTMLInputElement).setSelectionRange === 'function') {
    try {
      (el as HTMLInputElement).setSelectionRange(snapshot.start, snapshot.end ?? snapshot.start);
    } catch {
      /* not every input supports selection ranges */
    }
  }
}

type ScrollSnapshot = {
  windowX: number;
  windowY: number;
  elements: Array<{ selector: string; index: number; top: number; left: number }>;
};

function scrollSelector(el: Element): string {
  if (el.id) return `#${CSS.escape(el.id)}`;
  const tag = el.tagName.toLowerCase();
  const classes = [...el.classList].map((name) => `.${CSS.escape(name)}`).join('');
  return tag + classes;
}

/** Keep a scrolled board, list, sheet or panel in place when fresh data redraws the DOM. */
function captureScroll(): ScrollSnapshot {
  const snapshot: ScrollSnapshot = { windowX: window.scrollX, windowY: window.scrollY, elements: [] };
  if (!root) return snapshot;
  for (const el of root.querySelectorAll<HTMLElement>('*')) {
    if (!el.scrollTop && !el.scrollLeft) continue;
    const selector = scrollSelector(el);
    const index = [...root.querySelectorAll(selector)].indexOf(el);
    snapshot.elements.push({ selector, index, top: el.scrollTop, left: el.scrollLeft });
  }
  return snapshot;
}

function restoreScroll(snapshot: ScrollSnapshot): void {
  if (!root) return;
  for (const item of snapshot.elements) {
    const el = root.querySelectorAll<HTMLElement>(item.selector)[item.index];
    if (!el) continue;
    el.scrollTop = item.top;
    el.scrollLeft = item.left;
  }
  if (snapshot.windowX || snapshot.windowY) window.scrollTo(snapshot.windowX, snapshot.windowY);
}

// A redraw replaces a dropdown that the person holds open, which closes it. While a dropdown has
// focus, a background redraw waits until it loses focus.
let selectRenderPending = false;

function selectFocused(): boolean {
  const active = document.activeElement;
  return !!root && active instanceof HTMLSelectElement && root.contains(active);
}

type CardPlacement = { rect: DOMRect; column: string; inShelf: boolean };

function captureCardPlacements(): Map<string, CardPlacement> {
  const placements = new Map<string, CardPlacement>();
  if (!root) return placements;
  for (const el of root.querySelectorAll<HTMLElement>('[data-card-id]')) {
    const id = el.dataset.cardId;
    if (!id) continue;
    placements.set(id, {
      rect: el.getBoundingClientRect(),
      column: el.closest<HTMLElement>('[data-col]')?.dataset.col ?? '',
      inShelf: !!el.closest('.adlc-shelf'),
    });
  }
  return placements;
}

function prefersReducedMotion(): boolean {
  return typeof window !== 'undefined' && typeof window.matchMedia === 'function' && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/** FLIP with getBoundingClientRect: 420ms cross-column glides and shelf folds, never progress ticks. */
function animateCardMoves(placements: Map<string, CardPlacement>): void {
  if (!root || !placements.size) return;
  const reduce = prefersReducedMotion();
  const moves: Array<{ el: HTMLElement; plan: NonNullable<ReturnType<typeof planFlipMove>> }> = [];
  for (const el of root.querySelectorAll<HTMLElement>('[data-card-id]')) {
    const id = el.dataset.cardId;
    const before = id ? placements.get(id) : null;
    if (!id || !before) continue;
    const after = el.getBoundingClientRect();
    const plan = planFlipMove(
      { left: before.rect.left, top: before.rect.top, column: before.column, inShelf: before.inShelf },
      { left: after.left, top: after.top, column: el.closest<HTMLElement>('[data-col]')?.dataset.col ?? '', inShelf: !!el.closest('.adlc-shelf') },
      reduce,
    );
    if (plan) moves.push({ el, plan });
  }
  for (const { el, plan } of moves) {
    if (plan.landed) el.classList.add('adlc-landed');
    if (typeof el.animate !== 'function') continue;
    if (plan.fade) {
      el.animate([{ opacity: 0.35 }, { opacity: 1 }], { duration: 140, easing: 'ease-out' });
      continue;
    }
    if (!plan.translate) continue;
    const previousZ = el.style.zIndex;
    if (plan.raise) el.style.zIndex = '20';
    const animation = el.animate(
      [{ transform: `translate(${plan.dx}px, ${plan.dy}px)` }, { transform: 'translate(0, 0)' }],
      { duration: 420, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' },
    );
    if (plan.raise) {
      const clear = (): void => {
        if (el.style.zIndex === '20') el.style.zIndex = previousZ;
      };
      animation.onfinish = clear;
      animation.oncancel = clear;
    }
  }
}

function render(): void {
  if (!root) return;
  if (selectFocused()) {
    selectRenderPending = true;
    return;
  }
  selectRenderPending = false;
  // A redraw replaces the DOM; let go of hover-only spotlight state first.
  if (ghostHover) {
    const elapsed = Date.now() - ghostHover.started;
    transitions = extendGhost(transitions, ghostHover.id, elapsed);
    ghostHover = null;
  }
  setSpotlight(null);
  let html: string;
  if (surface === 'panel') html = renderPanel();
  else html = view === 'settings' ? renderSettings() : renderPage();
  const focus = captureFocus();
  const scroll = captureScroll();
  const placements = captureCardPlacements();
  root.innerHTML = html + overlays();
  restoreFocus(focus);
  restoreScroll(scroll);
  animateCardMoves(placements);
  focusReview();
  syncArchiveButtons();
  syncArmedButtons();
  syncStoppingButtons();
  visibleIds = [...root.querySelectorAll<HTMLElement>('[data-card-id]')].map((el) => el.dataset.cardId as string);
  hoverUpdateQueued = false;
  syncQueueIndicator();
  scheduleGhostExpiry();
  const badge = counts().needs;
  if (surface === 'page' && badge !== lastBadge) {
    lastBadge = badge;
    void host.setBadge(badge > 0 ? badge : null).catch(() => {});
  }
}

/** True while the pointer rests over the live board columns. */
function boardHoverActive(): boolean {
  return boardHovered && surface === 'page' && view === 'board';
}

function queueHoverUpdate(): void {
  hoverUpdateQueued = true;
  syncQueueIndicator();
}

function syncQueueIndicator(): void {
  if (!root) return;
  let el = root.querySelector<HTMLElement>('.adlc-queue-ind');
  if (hoverUpdateQueued && boardHoverActive()) {
    if (!el) {
      el = document.createElement('div');
      el.className = 'adlc-queue-ind';
      el.setAttribute('role', 'status');
      el.setAttribute('aria-live', 'polite');
      el.textContent = 'Updates waiting · move pointer away to refresh';
      root.appendChild(el);
    }
  } else {
    el?.remove();
  }
}

/** A background redraw that waits while the pointer is on the board, then flushes on leave. */
function backgroundRender(): void {
  if (boardHoverActive()) {
    queueHoverUpdate();
    return;
  }
  render();
}

function setBoardHovered(next: boolean): void {
  if (next === boardHovered) return;
  boardHovered = next;
  if (!next && hoverUpdateQueued) {
    hoverUpdateQueued = false;
    syncQueueIndicator();
    syncTransitions();
    render();
  } else {
    syncQueueIndicator();
  }
}

function closestSpot(target: EventTarget | null): HTMLElement | null {
  if (!(target instanceof Element)) return null;
  return target.closest<HTMLElement>('[data-ghost-id], .ct-card[data-card-id]');
}

function spotIdOf(el: HTMLElement): { id: string; kind: 'ghost' | 'card' } | null {
  if (el.dataset.ghostId) return { id: el.dataset.ghostId, kind: 'ghost' };
  const id = el.dataset.cardId;
  if (!id || !ghostFor(transitions, id)) return null;
  return { id, kind: 'card' };
}

function clearConnector(): void {
  connectorEl?.remove();
  connectorEl = null;
}

function updateConnector(): void {
  if (!spotlightId || !root) {
    clearConnector();
    return;
  }
  const ghost = root.querySelector<HTMLElement>(`[data-ghost-id="${CSS.escape(spotlightId)}"]`);
  const card = root.querySelector<HTMLElement>(`.ct-card[data-card-id="${CSS.escape(spotlightId)}"]`);
  if (!ghost || !card) {
    clearConnector();
    return;
  }
  const direction = ghost.dataset.ghostDirection === 'left' ? 'left' : 'right';
  const path = connectorPath(ghost.getBoundingClientRect(), card.getBoundingClientRect(), direction);
  if (!connectorEl) {
    connectorEl = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    connectorEl.setAttribute('class', 'adlc-connector');
    connectorEl.setAttribute('aria-hidden', 'true');
    const pathEl = document.createElementNS('http://www.w3.org/2000/svg', 'path');
    connectorEl.appendChild(pathEl);
    document.body.appendChild(connectorEl);
  }
  const pathEl = connectorEl.querySelector('path');
  if (pathEl) pathEl.setAttribute('d', path);
}

function setSpotlight(id: string | null): void {
  if (spotlightId === id) {
    if (id) updateConnector();
    return;
  }
  if (spotlightId) {
    for (const el of root?.querySelectorAll<HTMLElement>('.adlc-spot') ?? []) el.classList.remove('adlc-spot');
    root?.querySelector('.ct-cols')?.classList.remove('adlc-spotlighting');
  }
  clearConnector();
  spotlightId = null;
  if (!id || !root) return;
  const ghost = root.querySelector<HTMLElement>(`[data-ghost-id="${CSS.escape(id)}"]`);
  const card = root.querySelector<HTMLElement>(`.ct-card[data-card-id="${CSS.escape(id)}"]`);
  if (!ghost || !card) return;
  spotlightId = id;
  root.querySelector('.ct-cols')?.classList.add('adlc-spotlighting');
  ghost.classList.add('adlc-spot');
  card.classList.add('adlc-spot');
  updateConnector();
}

function startGhostHover(id: string): void {
  if (ghostHover?.id === id) return;
  endGhostHover();
  ghostHover = { id, started: Date.now() };
  if (ghostTimer != null) {
    clearTimeout(ghostTimer);
    ghostTimer = null;
  }
}

function endGhostHover(): void {
  if (!ghostHover) return;
  const { id, started } = ghostHover;
  ghostHover = null;
  transitions = extendGhost(transitions, id, Date.now() - started);
  scheduleGhostExpiry();
}

function scheduleGhostExpiry(): void {
  if (ghostTimer != null) {
    clearTimeout(ghostTimer);
    ghostTimer = null;
  }
  const now = Date.now();
  const active = transitions.ghosts.filter((ghost) => ghost.id !== ghostHover?.id);
  if (!active.length) return;
  const next = Math.min(...active.map((ghost) => ghost.expiresAt));
  const delay = Math.max(0, Math.min(next - now, 2_000_000_000));
  ghostTimer = window.setTimeout(() => {
    ghostTimer = null;
    const nextState = expireGhosts(transitions, Date.now());
    if (nextState !== transitions) {
      transitions = nextState;
      if (spotlightId && !ghostFor(transitions, spotlightId)) setSpotlight(null);
      backgroundRender();
    }
    scheduleGhostExpiry();
  }, delay);
}

function onHoverOver(event: MouseEvent): void {
  const target = event.target as Element | null;
  if (!target) return;
  if (isInteractiveBoardTarget(target)) setBoardHovered(true);
  const ghost = target.closest<HTMLElement>('[data-ghost-id]');
  if (ghost?.dataset.ghostId) startGhostHover(ghost.dataset.ghostId);
  else endGhostHover();
  const spotEl = closestSpot(target);
  const spot = spotEl ? spotIdOf(spotEl) : null;
  setSpotlight(spot?.id ?? null);
}

function onHoverOut(event: MouseEvent): void {
  const target = event.target as Element | null;
  if (!target) return;
  const next = event.relatedTarget instanceof Element ? event.relatedTarget : null;
  if (isInteractiveBoardTarget(target) && !isInteractiveBoardTarget(next)) setBoardHovered(false);
  const ghost = target.closest<HTMLElement>('[data-ghost-id]');
  if (ghost && !(next && next.closest('[data-ghost-id]') === ghost)) endGhostHover();
  const spotEl = closestSpot(target);
  if (spotEl) {
    const nextEl = next ? closestSpot(next) : null;
    const nextSpot = nextEl ? spotIdOf(nextEl) : null;
    if (nextSpot?.id !== spotlightId) setSpotlight(nextSpot?.id ?? null);
  }
}

function offlineNote(): string {
  if (serviceOnline && !transcript.available && searchableQuery(search))
    return `<div class="ct-note ct-note-warn">OpenChamber's message search does not answer, so search matches card text only.</div>`;
  if (!serviceOnline) return `<div class="ct-note ct-note-warn">Service not running. Retry from the board. <button type="button" class="ct-btn ct-btn-sm ct-ghost" data-act="retry">Retry</button></div>`;
  if (reply.snapshot && reply.snapshot.opencodeConnected === false) {
    return `<div class="ct-note ct-note-warn">ADLC cannot reach its OpenCode server (OpenChamber may be running its own). Runs still show, but chat titles, busy state and opening a chat may not work.</div>`;
  }
  return '';
}

function viewSwitch(): string {
  const items = [
    { view: 'board', label: 'Board', iconName: 'layout-column-line' },
    { view: 'list', label: 'List', iconName: 'list-unordered' },
    { view: 'settings', label: 'Settings', iconName: 'layout-column-line' },
  ] as const;
  return `<div class="ct-seg" role="group" aria-label="View">${items
    .map((item) => `<button type="button" data-act="view" data-view="${item.view}" aria-pressed="${view === item.view}">${icon(item.iconName)}${item.label}</button>`)
    .join('')}</div>`;
}

async function setOlderRuns(on: boolean, save = true): Promise<void> {
  if (olderRunsBusy) return;
  olderRuns = on;
  olderRunsBusy = true;
  if (save) {
    void host.storage.set(OLDER_RUNS_KEY, on as never).catch(() => {});
    // The other open frame (page or side panel) shows the same cards.
    void api('POST', '/older-runs', { on });
  }
  render();
  try {
    await api('POST', '/prefs', { all: on });
    reply = { ...reply, version: -1 };
    await refreshSnapshot();
  } finally {
    olderRunsBusy = false;
    render();
  }
}

/** What the board shows when it has no card: why, and what to do next. */
function emptyBoard(): string {
  const query = shownQuery().trim();
  const filtered = !!query || !!activeRepoFilter();
  if (unreadActive() && !filtered) {
    return `<div class="adlc-empty"><span class="adlc-empty-ico">${icon('sparkles')}</span><b>All caught up</b><span>Nothing unread.</span><div class="adlc-empty-acts"><button type="button" class="ct-btn ct-btn-sm" data-act="unread-only">Show everything</button></div></div>`;
  }
  if (filtered) {
    return `<div class="adlc-empty"><b>No run matches</b><span>${query ? `Nothing matches “${esc(query)}”` : 'Nothing in this repository'}${olderRuns ? '' : ' among the current runs'}.</span><div class="adlc-empty-acts"><button type="button" class="ct-btn ct-btn-sm" data-act="clear-filters">Clear filters</button>${olderRuns ? '' : `<button type="button" class="ct-btn ct-btn-sm ct-ghost" data-act="older-runs" ${olderRunsBusy ? 'disabled' : ''}>Show older runs</button>`}</div></div>`;
  }
  if (boardScope === 'chats') {
    return `<div class="adlc-empty"><span class="adlc-empty-ico">${icon('chat-1-line')}</span><b>No chats yet</b><span>Start a chat in any project, or describe a change with <code>/adlc-next</code>.</span><div class="adlc-empty-acts">${olderRuns ? '' : `<button type="button" class="ct-btn ct-btn-sm ct-ghost" data-act="older-runs" ${olderRunsBusy ? 'disabled' : ''}>Show older chats</button>`}</div></div>`;
  }
  return `<div class="adlc-empty"><span class="adlc-empty-ico">${icon('flashlight-line')}</span><b>${esc(emptyLineText())}</b><span>Describe a change. ADLC plans it, builds it, reviews it and opens the pull request.</span><code class="adlc-empty-cmd">/adlc-next &lt;what to change&gt;</code><div class="adlc-empty-acts">${olderRuns ? '' : `<button type="button" class="ct-btn ct-btn-sm ct-ghost" data-act="older-runs" ${olderRunsBusy ? 'disabled' : ''}>Show older runs</button>`}</div></div>`;
}

function repoFilterPicker(): string {
  const repos = runRepos();
  const active = activeRepoFilter();
  return `<span class="adlc-select"><select class="ct-sel" data-input="repo-filter" aria-label="Repository">${[{ key: '', name: boardScope === 'chats' ? 'Projects shown' : 'All repositories' }, ...repos]
    .map((r) => `<option value="${esc(r.key)}"${r.key === active ? ' selected' : ''}>${esc(r.name)}</option>`)
    .join('')}</select></span>`;
}

function renderPage(): string {
  const repo = activeRepoFilter();
  const models = boardModels(repo);
  let body: string;
  if (reply.error && !reply.snapshot) {
    body = `<div class="ct-empty">${esc(reply.error)}</div>`;
  } else if (view === 'board') {
    body = renderBoardColumns(sections(models), { transitions: visibleTransitions(transitions, new Set(models.map((m) => m.id))), now: Date.now(), selected }) + (models.length ? '' : emptyBoard());
  } else {
    body = renderCardList(sections(models), { selected }) + (models.length ? '' : emptyBoard());
  }
  return `<div class="ct-app ct-surface-page" data-surface="page">
  <header class="ct-top">
    <h1 class="ct-brand">${icon('flashlight-line')}<span>ADLC</span></h1>
    <span class="ct-sp"></span>
    ${viewSwitch()}
  </header>
  <div class="ct-bar">
    <span class="adlc-scope-row">${scopeSwitch()}${unreadChip(repo)}</span>
    ${repoFilterPicker()}
    <span class="adlc-searchbox${transcriptPending() ? ' adlc-searching' : ''}"><input class="ct-input ct-search" type="search" data-input="search" placeholder="Search runs, branches, requests and messages…" aria-label="Search runs, branches, requests and messages" aria-busy="${transcriptPending()}" value="${esc(search)}"><span class="adlc-search-spin" aria-hidden="true">${icon('loader-4-line', 'ct-spin')}</span></span>
    <label class="ct-lbl" title="Also show older finished and stopped runs"><input type="checkbox" data-input="older-runs" ${olderRuns ? 'checked' : ''} ${olderRunsBusy ? 'disabled' : ''}>Older runs</label>
  </div>
  ${offlineNote()}
  <main>${body}</main>
</div>`;
}

/** The board's switch between ADLC runs and every OpenChamber chat. */
function scopeSwitch(): string {
  // A question mark shows where something needs the person: on ADLC for a run, on All only for a
  // chat outside the runs, since ADLC already shows the runs.
  // The mark's space is kept when it is hidden, so the switch does not change size.
  const mark = (on: boolean, what: string) =>
    on
      ? `<span class="adlc-scope-ask" title="${what} needs you" aria-label="${what} needs you">${icon('question-line')}</span>`
      : `<span class="adlc-scope-ask adlc-scope-ask-off" aria-hidden="true">${icon('question-line')}</span>`;
  const runsNeed = counts().needs > 0;
  return `<div class="ct-seg" role="group" aria-label="Board"><button type="button" data-act="board-scope" data-scope="runs" aria-pressed="${boardScope === 'runs'}" title="ADLC runs">ADLC${mark(runsNeed, 'A run')}</button><button type="button" data-act="board-scope" data-scope="chats" aria-pressed="${boardScope === 'chats'}" title="All chats">All${mark(chatNeedsYou(), 'A chat')}</button></div>`;
}

/** Whether a chat outside the ADLC runs waits for the person's answer or permission. */
function chatNeedsYou(): boolean {
  return listedChats(true).some(({ session }) => session.activity === 'waiting-question' || session.activity === 'waiting-permission');
}

/** The cards of the board: runs, and chats in All chats. Working keeps a stable order by start
 *  time so progress ticks never move cards; other columns show the most recent update first. */
function boardModels(repo = '', unreadFilter = true): BoardCardModel[] {
  const started = new Map<string, number>();
  const updated = new Map<string, number>();
  for (const run of allRuns()) {
    started.set(run.run, run.times?.started ?? 0);
    updated.set(run.run, run.times?.lastEvent ?? 0);
  }
  for (const { session } of listedChats()) {
    const createdAt = (session as { createdAt?: number }).createdAt;
    started.set(`chat:${session.id}`, typeof createdAt === 'number' ? createdAt : 0);
    updated.set(`chat:${session.id}`, session.updatedAt ?? 0);
  }
  const models = sortBoardModels([...allModels(repo), ...chatModels(repo)], (model) => ({
    started: started.get(model.id) ?? 0,
    updated: updated.get(model.id) ?? 0,
  }));
  return unreadFilter && unreadActive() ? models.filter(isUnread) : models;
}

/** The cards used by transition tracking: every card on the current board scope, without search. */
function transitionModels(): BoardCardRef[] {
  return [...allModels('', ''), ...chatModels('', '')].map((model) => ({
    id: model.id,
    title: model.title,
    column: columnOf(model),
  }));
}

/** Compare the latest snapshot's columns with the previous one. First load only seeds the tracker. */
function syncTransitions(): void {
  if (boardHoverActive()) {
    queueHoverUpdate();
    return;
  }
  const now = Date.now();
  const next = updateTransitions(transitions, transitionModels(), now);
  if (next === transitions) return;
  transitions = next;
  if (spotlightId && !ghostFor(transitions, spotlightId)) setSpotlight(null);
  scheduleGhostExpiry();
}

function isUnread(model: CardModel): boolean {
  return !!model.chips?.some((chip) => chip.kind === 'unread');
}

/** Whether the board and the side panel show only unread cards. */
function unreadActive(): boolean {
  return unreadOnly;
}

/** The toolbar chip that shows only unread chats, with how many there are. */
function unreadChip(repo: string): string {
  const count = boardModels(repo, false).filter(isUnread).length;
  const label = unreadOnly ? 'Show everything' : 'Show only unread';
  return `<span class="adlc-unread"><button type="button" class="ct-chip ct-chip-unread${count || unreadOnly ? '' : ' adlc-unread-none'}" data-act="unread-only" aria-pressed="${unreadOnly}" title="${label}" aria-label="${label}">${icon('sparkles')}<span>Unread</span><span class="ct-col-count">${count}</span></button></span>`;
}

async function setUnreadOnly(on: boolean, save = true): Promise<void> {
  unreadOnly = on;
  if (save) {
    void host.storage.set(UNREAD_ONLY_KEY, on as never).catch(() => {});
    void api('POST', '/unread-only', { on });
  }
  render();
}

function renderPanel(): string {
  // The panel shows the same cards as the page: same view, repository filter, Unread filter and search.
  const models = panelModels();
  const all = sections(models);
  const count = (id: string) => all.find((x) => x.id === id)?.models.length ?? 0;
  const nums = { needs: count('needs'), failed: count('failed'), working: count('working') };
  const line = statusLine(nums);
  const list = all.filter((s) => s.models.length > 0);
  const body = list.length
    ? list
        .map((section) => {
          const spin = section.id === 'working' && section.models.length > 0 ? ' ct-spin' : '';
          return `<section class="ct-next-sec" data-col="${esc(section.id)}"><h3 class="ct-col-title"><span class="ct-col-ico ${toneClass(section.tone ?? 'muted')}">${icon(section.icon ?? '', spin)}</span><span class="ct-col-name">${esc(section.title)}</span>${sectionCount(section, section.models.length)}</h3>${section.models.map((m) => renderCompact(m as BoardCardModel)).join('')}</section>`;
        })
        .join('')
    : unreadActive()
      ? `<div class="adlc-panel-empty"><span class="adlc-empty-ico">${icon('sparkles')}</span><b>All caught up</b><span>Nothing unread.</span><button type="button" class="ct-btn ct-btn-sm" data-act="unread-only">Show everything</button></div>`
    : boardScope === 'chats'
      ? `<div class="adlc-panel-empty"><span class="adlc-empty-ico">${icon('chat-1-line')}</span><b>No chats yet</b><span>Start a chat in any project, or describe a change with <code>/adlc-next</code>.</span></div>`
      : `<div class="adlc-panel-empty"><span class="adlc-empty-ico">${icon('flashlight-line')}</span><b>${esc(emptyLineText())}</b><span>Describe a change. ADLC plans it, builds it, reviews it and opens the pull request.</span><code class="adlc-empty-cmd">/adlc-next &lt;what to change&gt;</code></div>`;
  return `<div class="ct-app ct-surface-panel" data-surface="panel">
  <div class="ct-panel">
    <div class="adlc-panel-top adlc-scope-row">${scopeSwitch()}${unreadChip('')}</div>
    <div class="ct-panel-line">${esc(line)}</div>
    <div class="ct-nextup">${body}</div>
    <div class="ct-panel-line">${nums.working} working · ${nums.needs} needs you</div>
  </div>
</div>`;
}

function renderCompact(m: BoardCardModel): string {
  return renderCardView(m, { compact: true, selected: selected === m.id });
}

function overlays(): string {
  let html = '';
  if (sheet?.kind === 'replay') html += renderReplay(sheet.runId);
  if (sheet?.kind === 'why') html += renderWhy(sheet.runId);
  if (sheet?.kind === 'review') html += renderReview(sheet.repo);
  if (sheet?.kind === 'rename') html += renderRename();
  if (toastState) html += `<div class="ct-toast" role="status">${esc(toastState.message)}</div>`;
  return html;
}

function sheetFrame(inner: string): string {
  return `<div class="ct-scrim" data-act="scrim"><div class="ct-sheet" role="dialog" aria-modal="true" tabindex="-1">${inner}</div></div>`;
}

function runById(id: string): AdlcRun | undefined {
  return allRuns().find((r) => r.run === id);
}

/** The snapshot's runs, then the newest older runs that ADLC adds when none is recent. */
function allRuns(): AdlcRun[] {
  const runs = reply.snapshot?.runs ?? [];
  const seen = new Set(runs.map((run) => run.run));
  return [...runs, ...(reply.snapshot?.recent ?? []).filter((run) => !seen.has(run.run))];
}

function formatDuration(ms: number): string {
  const minutes = Math.max(0, Math.round(ms / 60000));
  if (minutes < 1) return 'under 1m';
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest ? `${hours}h ${rest}m` : `${hours}h`;
}

const REPLAY_PHASE_ICON: Record<string, string> = {
  P1: 'map-2-line',
  P3: 'flask-line',
  P4: 'hammer-line',
  P5: 'search-eye-line',
};

const DOWNLOAD_ICON = `<svg class="ct-i" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3v12m0 0 4-4m-4 4-4-4M4 20h16"/></svg>`;

function replayIcon(e: Pick<ReplayEntry, 'kind' | 'text'>): { name: string; tone?: Tone } {
  switch (e.kind) {
    case 'start':
      return { name: 'play-circle-line' };
    case 'approval':
      return { name: 'checkbox-circle-line' };
    case 'pr':
      return { name: 'git-pull-request-line' };
    case 'ready':
      return { name: 'eye-line', tone: 'info' };
    case 'end':
      return e.text === 'Done'
        ? { name: 'checkbox-circle-line', tone: 'success' }
        : { name: 'stop-circle-line', tone: 'muted' };
    case 'step': {
      const key = /^(P\d+)\b/.exec(e.text)?.[1];
      return { name: (key && REPLAY_PHASE_ICON[key]) || 'record-circle-line' };
    }
    default:
      return { name: 'record-circle-line' };
  }
}

function renderReplay(runId: string): string {
  const run = runById(runId);
  let body: string;
  if (!replay || replay.loading) body = `<div class="ct-empty">Reading the run's timeline…</div>`;
  else if (replay.error) body = `<div class="ct-pre">${esc(replay.error)}</div>`;
  else if (!replay.entries.length) body = `<div class="ct-empty">This run has no recorded steps yet.</div>`;
  else {
    const timeOf = (e: ReplayEntry) => new Date(e.at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    const failMark = `<span class="adlc-replay-fail" title="Failed here" aria-label="Failed here">${icon('close-line')}</span>`;
    const linkOf = (e: ReplayEntry) => (e.url ? ` <button type="button" class="ct-chip" data-act="open-url" data-url="${esc(e.url)}">${icon('external-link-line')}<span>Open</span></button>` : '');
    const icoOf = (e: ReplayEntry, toneOverride?: Tone) => {
      const ic = replayIcon(e);
      const tone = toneOverride ?? ic.tone;
      return `<span class="adlc-replay-ico${tone ? ' ' + toneClass(tone) : ''}">${icon(ic.name)}</span>`;
    };
    const single = (e: ReplayEntry, toneOverride?: Tone) => {
      if (e.kind === 'pr') {
        const num = /#(\d+)/.exec(e.text)?.[1] ?? (run?.pullRequest?.number ? String(run.pullRequest.number) : '');
        const label = num ? `Open #${num}` : 'Open';
        const action = e.url
          ? `<button type="button" class="ct-chip" data-act="open-url" data-url="${esc(e.url)}">${icon('external-link-line')}<span>${esc(label)}</span></button>`
          : num
            ? `<span class="ct-muted">#${esc(num)}</span>`
            : '';
        const opened = /^Draft/i.test(e.text) ? 'Draft PR opened' : 'PR opened';
        return `<li data-kind="pr"><span class="adlc-replay-time">${esc(timeOf(e))}</span>${icoOf(e)}<span class="adlc-replay-text adlc-replay-phase"><b>${opened}</b><div class="adlc-replay-steps">${action ? `<div class="adlc-replay-step">${action}</div>` : ''}</div></span></li>`;
      }
      const dur = typeof e.durationMs === 'number' && e.kind === 'step' ? ` · ${formatDuration(e.durationMs)}` : '';
      const step = e.kind === 'step' && e.step && e.step !== e.text ? ` <span class="ct-muted">${esc(e.step)}</span>` : '';
      return `<li data-kind="${esc(e.kind)}"><span class="adlc-replay-time">${esc(timeOf(e))}</span>${icoOf(e, toneOverride)}<span class="adlc-replay-text"><b>${esc(e.text)}</b>${step}<span class="ct-muted">${esc(dur)}</span>${toneOverride === 'error' ? failMark : ''}${linkOf(e)}</span></li>`;
    };
    const phaseLabel = (text: string) => text.replace(/^(P\d+)\s+(.+)$/, '$1 · $2');
    const phase = (entries: ReplayEntry[], toneOverride?: Tone) => {
      const first = entries[0]!;
      const rows = entries
        .map((e) => {
          const name = e.step && e.step !== e.text ? e.step : '';
          const dur = typeof e.durationMs === 'number' ? `${name ? ' · ' : ''}${formatDuration(e.durationMs)}` : '';
          const mark = toneOverride === 'error' && e === entries[entries.length - 1] ? failMark : '';
          return `<div class="adlc-replay-step">${esc(name)}${esc(dur)}${mark}${linkOf(e)}</div>`;
        })
        .join('');
      return `<li data-kind="step"><span class="adlc-replay-time">${esc(timeOf(first))}</span>${icoOf(first, toneOverride)}<span class="adlc-replay-text adlc-replay-phase"><b>${esc(phaseLabel(first.text))}</b><div class="adlc-replay-steps">${rows}</div></span></li>`;
    };
    const groups: Array<{ phase: string | null; entries: ReplayEntry[] }> = [];
    for (const e of replay.entries) {
      const last = groups[groups.length - 1];
      const samePhase = e.kind === 'step' && last?.phase !== null && last?.entries[0]?.kind === 'step' && last.entries[0]!.text === e.text;
      if (samePhase) last!.entries.push(e);
      else groups.push({ phase: e.kind === 'step' ? e.text : null, entries: [e] });
    }
    let lastStepGroup = -1;
    for (let i = 0; i < groups.length; i++) if (groups[i]!.phase !== null) lastStepGroup = i;
    const failed = run?.state === 'failed' || (run?.state === 'stopped' && run.health === 'error');
    body =
      `<ol class="adlc-replay">` +
      groups
        .map((g, idx) => {
          if (g.phase === null) return g.entries.map((e) => single(e)).join('');
          const tone: Tone | undefined = failed && idx === lastStepGroup ? 'error' : undefined;
          const first = g.entries[0]!;
          if (g.entries.length === 1 && (!first.step || first.step === first.text)) return single(first, tone);
          return phase(g.entries, tone);
        })
        .join('') +
      `</ol>`;
  }
  const foot =
    replay && !replay.loading && !replay.error
      ? `<div class="adlc-replay-foot"><span>${replay.entries.length} ${replay.entries.length === 1 ? 'event' : 'events'} · oldest first</span><button type="button" class="ct-btn" data-act="export-replay" data-run="${esc(runId)}"${replayExporting ? ' disabled' : ''}>${DOWNLOAD_ICON}<span>${replayExporting ? 'Exporting…' : 'Export JSON'}</span></button></div>`
      : '';
  return sheetFrame(`<h2>${icon('time-line')}Replay · ${esc(run ? runTitle(run) : 'Run')}</h2><div class="ct-sheet-sub">The run's steps, oldest first.</div>${body}${foot}`);
}

async function openReplay(runId: string): Promise<void> {
  sheet = { kind: 'replay', runId };
  replay = { loading: true, entries: [], error: null };
  replayExporting = false;
  render();
  const res = await api('GET', `/replay?run=${encodeURIComponent(runId)}`);
  if (sheet?.kind !== 'replay' || sheet.runId !== runId) return;
  if (res.status === 200 && res.body?.ok) {
    replay = { loading: false, entries: Array.isArray(res.body.entries) ? (res.body.entries as ReplayEntry[]) : [], error: null };
  } else {
    replay = { loading: false, entries: [], error: String(res.body?.error ?? 'The replay did not answer.') };
  }
  render();
}

function renderWhy(runId: string): string {
  const run = runById(runId);
  const title = run ? runTitle(run) : 'Run';
  let body: string;
  if (!whyData || whyData.loading) body = `<div class="ct-empty">Reading why the run is here…</div>`;
  else if (whyData.error) body = `<div class="ct-pre">${esc(whyData.error)}</div>`;
  else if (!whyData.data || whyData.data.ok !== true) body = `<div class="ct-empty">${esc(whyData.data?.error ?? 'The run did not say why.')}</div>`;
  else {
    const data = whyData.data;
    const parts: string[] = [];
    if (data.step) {
      const spec = specChipOf(data);
      const heading = spec
        ? `<div class="adlc-stephead"><div class="ct-field-title">Open step</div><button type="button" class="adlc-specchip" data-act="open-url" data-url="${esc(spec.url)}" title="${esc(spec.path)}" aria-label="Open ${esc(spec.path)}">${icon('file')}<span>${esc(spec.label)}</span></button></div>`
        : `<div class="ct-field-title">Open step</div>`;
      parts.push(`${heading}<div class="ct-field-desc"><b>${esc(String(data.step.label ?? data.step.id ?? ''))}</b> — ${esc(String(data.step.why ?? ''))}</div>`);
    }
    const signals = Array.isArray(data.signals) ? data.signals : [];
    parts.push(
      `<div class="ct-field-title">Signals</div>` +
        (signals.length
          ? `<ul class="ct-kidlist">${signals.map((x) => `<li><b>${esc(String(x.id ?? ''))}</b>${x.from ? ` <span class="ct-muted">from ${esc(String(x.from))}</span>` : ''}<div class="ct-field-desc">${esc(String(x.reason ?? ''))}</div></li>`).join('')}</ul>`
          : `<div class="ct-field-desc">No signals recorded.</div>`),
    );
    const added = Array.isArray(data.addedAfterApproval) ? data.addedAfterApproval : [];
    if (added.length) {
      parts.push(`<div class="ct-field-title">Added after approval</div><ul class="ct-kidlist">${added.map((x) => `<li><b>${esc(String(x.signal ?? ''))}</b><div class="ct-field-desc">${esc(String(x.reason ?? ''))}</div></li>`).join('')}</ul>`);
    }
    const reapprovals = Array.isArray(data.reapprovals) ? data.reapprovals : [];
    if (reapprovals.length) {
      parts.push(
        `<div class="ct-field-title">Reopened approvals</div><ul class="ct-kidlist">${reapprovals
          .map((x) => `<li><b>${esc(String(x.cause ?? ''))}</b>${Array.isArray(x.paths) && x.paths.length ? `<div class="ct-field-desc">${esc(x.paths.join(', '))}</div>` : ''}</li>`)
          .join('')}</ul>`,
      );
    }
    const rounds = Array.isArray(data.rounds) ? data.rounds : [];
    if (rounds.length) {
      parts.push(
        `<div class="ct-field-title">Feedback rounds</div><ul class="ct-kidlist">${rounds
          .map((x) => `<li><b>Round ${esc(String(x.round ?? ''))}</b>${Array.isArray(x.items) && x.items.length ? `<div class="ct-field-desc">${esc(x.items.join(', '))}</div>` : ''}</li>`)
          .join('')}</ul>`,
      );
    }
    body = parts.join('');
  }
  return sheetFrame(`<h2>${icon('question-line')}Why · ${esc(title)}</h2><div class="ct-sheet-sub">Why the run is at its step, and what changed its course.</div>${body}`);
}

async function openWhy(runId: string): Promise<void> {
  sheet = { kind: 'why', runId };
  whyData = { loading: true, data: null, error: null };
  render();
  const res = await api('GET', `/why?run=${encodeURIComponent(runId)}`);
  if (sheet?.kind !== 'why' || sheet.runId !== runId) return;
  if (res.body && typeof res.body === 'object') whyData = { loading: false, data: res.body as WhyReply, error: null };
  else whyData = { loading: false, data: null, error: 'The run did not say why.' };
  render();
}

// ------------------------------------------------------------------ settings: You

/** Settings changed outside this page: reload them, and name the open cards that changed. */
async function reloadYouFromElsewhere(): Promise<void> {
  const before = settingsData;
  await loadYou(true);
  if (!before || view !== 'settings' || settingsTab !== 'you') return;
  const changed = (settingsData?.settings ?? []).filter((x) => {
    const old = (before.settings ?? []).find((y) => y.key === x.key);
    return old && !sameValue(old.current, x.current) && openSettings.has(x.key) && justSaved !== x.key;
  });
  justSaved = null;
  if (changed.length) toast(`Changed elsewhere, updated: ${changed.map((x) => splitTitle(x.title)[1]).join(', ')}.`);
}
let justSaved: string | null = null;

async function loadYou(force = false): Promise<void> {
  if (settingsData && !force) return;
  if (settingsLoading && !force) return;
  settingsLoading = true;
  render();
  const res = await api('GET', '/settings');
  settingsLoading = false;
  if (res.status === 200 && res.body) settingsData = res.body as SettingsReply;
  else settingsData = { ok: false, error: res.body?.error ?? 'Could not load your settings.' };
  render();
}

function splitTitle(title: string): [string, string] {
  const match = /^(\S+)\s+(.*)$/.exec(title.trim());
  if (match) {
    const iconName = emojiIconName(match[1] ?? '');
    if (iconName) return [iconName, match[2] as string];
    if (/\p{Extended_Pictographic}/u.test(match[1] ?? '')) return ['', title];
  }
  return ['', title];
}

function sameValue(a: unknown, b: unknown): boolean {
  return JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
}

function splitMeter(label: string): { name: string; dots: string } {
  const match = /^([●○]+)\s*(.*)$/.exec(label);
  return match ? { dots: match[1]!, name: match[2]! } : { dots: '', name: label };
}

function meterRight(label: string): string {
  const { name, dots } = splitMeter(label);
  return dots ? `${name} ${dots}` : name;
}

function optionTitle(label: string, isDefault = false): string {
  const { name: rawName, dots } = splitMeter(label);
  const colored = /^(🔴|🟠|🟡)\s*(.*)$/.exec(rawName);
  const color = colored ? (colored[1] === '🔴' ? 'red' : colored[1] === '🟠' ? 'orange' : 'yellow') : '';
  const name = colored ? (colored[2] as string) : rawName;
  const dot = color ? `<span class="adlc-color-dot adlc-color-${color}" aria-hidden="true"></span>` : '';
  const pill = isDefault ? ' <span class="adlc-pill">Default</span>' : '';
  const dotsHtml = dots ? `<span class="adlc-dots" aria-hidden="true">${esc(dots)}</span>` : '';
  return `<b class="adlc-opt-title"><span>${dot}${esc(name)}${pill}</span>${dotsHtml}</b>`;
}

function optionLabel(x: SettingDef, value: unknown): string {
  const found = (x.options ?? []).find((o) => sameValue(o.value, value));
  const label = found ? found.label : String(value ?? '');
  return meterRight(label);
}

function settingCurrent(x: SettingDef): string {
  if (!x.options?.length) return x.current === '' || x.current === null || x.current === undefined ? '(empty)' : String(x.current);
  return optionLabel(x, x.current);
}

function settingDefault(x: SettingDef): string {
  if (!x.options?.length) return x.default === '' || x.default === null || x.default === undefined ? '(empty)' : String(x.default);
  const found = (x.options ?? []).find((o) => sameValue(o.value, x.default));
  return meterRight(found ? found.label : String(x.default ?? ''));
}

const RESET_ICON = '<svg class="adlc-reset-i" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 8a5 5 0 1 0 1.5-3.6"/><path d="M3 2.5v2.8h2.8"/></svg>';

let openSettings = new Set<string>();
// Drafts of the other repositories, so switching repository keeps them.
const repoDraftsByRepo: Record<string, Record<string, unknown>> = {};
// Structured repository settings edited as raw JSON, and the text typed there.
const repoRaw = new Set<string>();
const repoRawText: Record<string, string> = {};
// JSON previews that the owner opened.
const repoPreviewOpen = new Set<string>();
let settingsVersion: number | null = null;
let resetArmed: string | null = null;
let settingDrafts: Record<string, string> = {};
let settingErrors: Record<string, string> = {};
let settingCaret: Record<string, [number, number]> = {};

function settingByKey(key: string): SettingDef | undefined {
  return (settingsData?.settings ?? []).find((setting) => setting.key === key);
}

function settingCurrentText(x: SettingDef): string {
  return x.current === null || x.current === undefined ? '' : String(x.current);
}

function settingDefaultText(x: SettingDef): string {
  return x.default === null || x.default === undefined ? '' : String(x.default);
}

function settingDraft(x: SettingDef): string {
  return Object.prototype.hasOwnProperty.call(settingDrafts, x.key) ? settingDrafts[x.key]! : settingCurrentText(x);
}

function rememberSettingCaret(el: HTMLInputElement): void {
  const key = el.dataset.settingText;
  if (!key || typeof el.selectionStart !== 'number') return;
  settingCaret[key] = [el.selectionStart, el.selectionEnd ?? el.selectionStart];
}

function focusSettingInput(key: string, at?: number): void {
  const box = root?.querySelector<HTMLInputElement>(`[data-setting-text="${CSS.escape(key)}"]`);
  if (!box) return;
  box.focus({ preventScroll: true });
  const pos = at ?? box.value.length;
  try {
    box.setSelectionRange(pos, pos);
  } catch {
    /* selection not supported */
  }
}

function renderSettings(): string {
  if (settingsTab === 'you') void loadYou();
  else void ensureRepo();
  const seg = `<div class="ct-seg" role="group" aria-label="Settings"><button type="button" data-act="settings-tab" data-tab="you" aria-pressed="${settingsTab === 'you'}">${icon('user-line')}You</button><button type="button" data-act="settings-tab" data-tab="repo" aria-pressed="${settingsTab === 'repo'}">${icon('folder-line')}Repository</button></div>`;
  const header = `<header class="ct-top"><h1 class="ct-brand">${icon('flashlight-line')}<span>ADLC</span></h1>${seg}<span class="ct-sp"></span>${viewSwitch()}</header>`;
  const intro =
    settingsTab === 'you'
      ? `<div class="adlc-settings-head"><h2>Personal settings</h2><div>Your personal choices. They apply to every run you start.</div></div>`
      : `<div class="adlc-settings-head"><h2>Repository settings</h2><div>Changed through a pull request.</div></div>`;
  const body = settingsTab === 'you' ? renderYouBody() : renderRepoBody();
  const bar = settingsTab === 'repo' ? `<div data-repo-bar>${Object.keys(repoDraft).length ? repoBar() : ''}</div>` : '';
  return `<div class="ct-app ct-surface-page" data-surface="page">${header}${intro}${bar}${body}</div>`;
}

function renderYouBody(): string {
  if (settingsLoading && !settingsData) return `<div class="ct-empty">Loading your settings…</div>`;
  if (!settingsData) return `<div class="ct-empty">Loading your settings…</div>`;
  if (settingsData.ok === false && !settingsData.settings) {
    return `<div class="ct-empty">${esc(settingsData.error ?? 'Could not load your settings.')} <button type="button" class="ct-btn ct-btn-sm" data-act="retry">Retry</button></div>`;
  }
  const all = settingsData.settings ?? [];
  const backendKeys = (settingsData.groups ?? []).flatMap((g) => g.keys ?? []);
  const knownPhases = new Set(PHASE_GROUPS.map((g) => g.match));
  const extraPhases: Array<{ id: string; match: string; title: string; keys?: string[] }> = [];
  for (const x of all) {
    const short = x.phase?.short;
    if (short && !knownPhases.has(short)) {
      knownPhases.add(short);
      extraPhases.push({ id: `phase:${short}`, match: short, title: `🔹 ${x.phase?.label || short}` });
    }
  }
  const groups = [...PHASE_GROUPS, ...extraPhases].map((group) => ({ ...group, keys: group.keys ? [...group.keys, ...backendKeys] : backendKeys }));
  const available = all.filter((x) => !changedOnly || (x.source === 'personal' && !sameValue(x.current, x.default)));
  const resettable = all.filter((x) => x.source === 'personal' && !x.lockedBy);
  const resetBar = (list: SettingDef[], what: string): string => {
    if (!list.length) return '';
    return `<div class="adlc-confirm" role="alertdialog" aria-label="Confirm reset"><span class="adlc-confirm-text">Reset ${esc(what)} to the defaults?</span><button type="button" class="ct-btn ct-btn-sm adlc-neg" data-act="reset-all-yes">Reset</button><button type="button" class="ct-btn ct-btn-sm" data-act="reset-all-no">Keep</button></div>`;
  };
  const html = groups
    .map((group) => {
      const baseAll = all.filter((x) => (x.phase?.short || '') === group.match);
      const mine = baseAll.filter((x) => x.source === 'personal' && !x.lockedBy);
      const base = available.filter((x) => (x.phase?.short || '') === group.match);
      const rank = (x: SettingDef) => {
        const at = group.keys.indexOf(x.key);
        return at < 0 ? Number.MAX_SAFE_INTEGER : at;
      };
      const list = base
        .filter((x) => matchesSetting(x, group.title, search))
        .map((x, index) => ({ x, index }))
        .sort((a, b) => rank(a.x) - rank(b.x) || a.index - b.index)
        .map(({ x }) => x);
      if (!list.length) return '';
      const [groupIcon, groupTitle] = splitTitle(group.title);
      const head = `<div class="adlc-grouphead">${groupIcon ? `<span class="adlc-set-ico">${icon(groupIcon)}</span>` : ''}<b>${esc(groupTitle)}</b>${mine.length ? `<button type="button" class="adlc-groupreset" data-act="reset-group" data-scope="${esc(group.id)}" title="Reset this section to the defaults">${RESET_ICON}Reset</button>` : ''}</div>`;
      const confirm = resetArmed === group.id ? resetBar(mine, `the ${splitTitle(group.title)[1]} section`) : '';
      return `${head}${confirm}${list.map(renderSettingCard).join('')}`;
    })
    .join('');
  const confirmAll = resetArmed === 'all' ? resetBar(resettable, 'all your settings') : '';
  const foot = settingsData.file || resettable.length
    ? `<div class="adlc-sfoot">${settingsData.file ? `<span class="ct-muted">Saved in <code>${esc(settingsData.file)}</code></span>` : ''}<span class="ct-sp"></span>${resettable.length ? `<button type="button" class="ct-btn ct-btn-sm" data-act="reset-all">${RESET_ICON}Reset all</button>` : ''}</div>`
    : '';
  return `<div class="ct-bar">
  <input class="ct-input ct-search" type="search" data-input="search" placeholder="Search settings: try “grill”, “draft”, “branch”…" value="${esc(search)}" aria-label="Search settings">
  <label class="ct-lbl"><input type="checkbox" data-input="changed-only" ${changedOnly ? 'checked' : ''}>Changed only</label>
</div>
${html || `<div class="ct-empty">${search.trim() ? `No setting matches “${esc(search)}”${changedOnly ? ' among the changed ones' : ''}.` : changedOnly ? 'Every setting has its default.' : 'No setting matches.'}</div>`}
${confirmAll}
${foot}`;
}

function renderSettingCard(x: SettingDef): string {
  const [emoji, title] = splitTitle(x.title);
  const open = openSettings.has(x.key);
  const isText = !(x.options && x.options.length);
  const locked = !!x.lockedBy;
  const mine = x.source === 'personal';
  const isDefault = sameValue(x.current, x.default);
  const badge = locked
    ? `<span class="adlc-pill">${icon('shield-keyhole-line')} Locked by policy</span>`
    : mine && !isDefault
      ? `<span class="adlc-pill ch">Changed</span>`
      : `<span class="adlc-pill">Default</span>`;
  let body = '';
  if (open) {
    if (isText) {
      const draft = settingDraft(x);
      const template = isTemplateSetting(x);
      const problem = template && !locked ? templateProblem(x, draft) : '';
      const error = locked ? '' : problem || settingErrors[x.key] || '';
      const currentText = settingCurrentText(x);
      const defaultText = settingDefaultText(x);
      const changed = draft !== currentText;
      const isTitle = x.key === 'session.titleRule' || x.key === 'task.nameRule';
      const previewText = template ? previewValue(x.key, draft || defaultText) : '';
      const moments = template && isTitle ? titleMoments(draft || defaultText) : [];
      const examples = x.examples ?? [];
      const placeholders = x.placeholders ?? [];
      const sometimesEmpty = new Set(['{flag}', '{ticket-id}', '{status}', '{pr}', '{title}']);
      const placeholderButtons = placeholders
        .map((placeholder) => {
          const token = placeholderToken(placeholder);
          if (!token) return '';
          const hint = typeof placeholder === 'string' ? '' : String(placeholder.hint ?? '');
          const maybe = isTitle && sometimesEmpty.has(token);
          const tip = `${hint}${maybe ? `${hint ? '. ' : ''}Sometimes empty: its separator then goes too.` : ''}`;
          return `<button type="button" class="adlc-token${maybe ? ' maybe' : ''}" data-act="setting-placeholder" data-key="${esc(x.key)}" data-text="${esc(token)}"${tip ? ` title="${esc(tip)}"` : ''} ${locked ? 'disabled' : ''}>${esc(token)}</button>`;
        })
        .join('');
      body = `<div class="adlc-serr" role="alert" title="${esc(error)}">${esc(error)}</div>
      <div class="adlc-stextrow">
        <label class="adlc-stextbox${error ? ' bad' : ''}">${x.agentic ? '<span class="adlc-spark" aria-hidden="true">✨</span>' : ''}<input data-setting-text="${esc(x.key)}" value="${esc(draft)}" placeholder="${esc(defaultText ? `Default: ${defaultText}` : 'Type a rule, or pick an example')}" aria-invalid="${error ? 'true' : 'false'}" aria-label="${esc(title)}" ${locked ? 'disabled' : ''}></label>
        <button type="button" class="ct-btn ct-btn-sm" data-act="setting-cancel" data-key="${esc(x.key)}" ${locked || !changed ? 'disabled' : ''}>Cancel</button>
        <button type="button" class="ct-btn ct-btn-sm ct-primary" data-act="setting-save" data-key="${esc(x.key)}" ${locked || !changed || !!problem ? 'disabled' : ''}>Save</button>
      </div>
      ${
        template
          ? isTitle
            ? `<div class="adlc-moments">${moments.map((moment) => `<div class="adlc-mom"><span>${esc(moment.name)}</span><b>${esc(moment.value || '(empty)')}</b></div>`).join('')}</div>`
            : `<div class="adlc-sprev">Looks like: <span class="adlc-prev-val">${esc(previewText || '(empty)')}</span></div>`
          : ''
      }
      ${
        examples.length
          ? `<div class="adlc-chipsrow"><span>Presets</span>${examples
              .map((example) => `<button type="button" class="adlc-token${example === draft ? ' active' : ''}" data-act="setting-example" data-key="${esc(x.key)}" data-text="${esc(example)}" aria-pressed="${example === draft}" ${locked ? 'disabled' : ''}>${esc(example)}</button>`)
              .join('')}</div>`
          : ''
      }
      ${template ? `<div class="adlc-chipsrow"><span>Placeholders</span>${placeholderButtons}</div>` : ''}`;
    } else {
      body = `<div class="adlc-opts">${(x.options ?? [])
        .map((o) => {
          const on = sameValue(o.value, x.current);
          const isDef = sameValue(o.value, x.default);
          const implied = !mine && on;
          const tip = implied ? 'The default. It applies because nothing is set; pick it to set it yourself.' : isDef ? 'The default' : '';
          return `<button type="button" class="adlc-opt${implied ? ' implied' : ''}" role="radio" aria-checked="${on}" data-act="setting-set" data-key="${esc(x.key)}" data-value='${esc(JSON.stringify(o.value))}'${tip ? ` title="${esc(tip)}"` : ''} ${locked ? 'disabled' : ''}><span class="rd"></span><span>${optionTitle(o.label, isDef)}${o.description ? `<br><span class="ct-muted" style="font-size:0.857143rem">${esc(o.description)}</span>` : ''}</span></button>`;
        })
        .join('')}</div>`;
    }
    if (x.note) body += `<div class="adlc-note">${esc(x.note)}</div>`;
    if (locked && x.lockedBy?.file) body += `<div class="adlc-note">Locked by the organisation policy at <code>${esc(x.lockedBy.file)}</code>.</div>`;
  }
  const draftValue = Object.prototype.hasOwnProperty.call(settingDrafts, x.key) ? settingDrafts[x.key] : x.current;
  const preview = isText && !open ? settingPreview({ ...x, current: draftValue }) : null;
  const reset = mine && !locked
    ? `<button type="button" class="adlc-reset" data-act="setting-reset" data-key="${esc(x.key)}" title="${isDefault ? 'Clear: it is the default anyway' : `Reset to default (${esc(settingDefault(x))})`}" aria-label="Reset ${esc(title)} to its default">${RESET_ICON}</button>`
    : '';
  return `<div class="adlc-card" data-setting="${esc(x.key)}">
  <div class="adlc-card-head" data-act="setting-toggle" data-key="${esc(x.key)}">
    <span class="adlc-set-ico">${emoji ? icon(emoji) : ''}</span>
    <span style="flex:1;min-width:0"><b>${esc(title)}${x.experimental ? ' <span class="adlc-pill adlc-exp" title="Experimental: it may change in a later version">Experimental</span>' : ''}</b><small>${esc(x.summary ?? x.meaning ?? '')}</small>${preview ? `<small class="adlc-prev">Looks like: <span class="adlc-prev-val">${esc(preview)}</span></small>` : ''}</span>
    <span class="adlc-card-val${isText ? ' adlc-code' : ''}">${esc(settingCurrent(x))}${badge}</span>
    ${reset}
  </div>
  ${open ? `<div class="adlc-body">${x.experimental && x.key === 'mutation.mode' ? `<div class="adlc-expnote">🐢 <span><b>Experimental.</b> This is currently slower than it should be.</span></div>` : ''}${body}</div>` : ''}
</div>`;
}

// ------------------------------------------------------------------ settings: Repository

function registeredRepos(): Array<{ commonDir: string; name: string }> {
  return (reply.snapshot?.repos ?? [])
    .filter((r) => r.found && !r.temporary && r.commonDir)
    .map((r) => ({ commonDir: String(r.commonDir), name: String(r.name ?? r.commonDir) }));
}

/**
 * The repositories that repository settings can open: the OpenChamber projects with ADLC set up,
 * in the project order. ADLC opens only the repositories it knows, so the list keeps those. Without
 * a match, or before OpenChamber reports its projects, every known repository shows.
 */
function usableRepos(): Array<{ commonDir: string; name: string }> {
  const registered = registeredRepos();
  if (!adlcProjects) return registered;
  const known = new Set(registered.map((r) => r.commonDir));
  const projects = adlcProjects.filter((p) => known.has(p.commonDir));
  return projects.length ? projects : registered;
}

let repoLoading = false;

async function ensureRepo(): Promise<void> {
  const repos = usableRepos();
  if (!repoChoice || !repos.some((r) => r.commonDir === repoChoice)) repoChoice = repos[0]?.commonDir ?? null;
  if (!repoChoice) return;
  if (repoView && repoViewRepo === repoChoice) return;
  if (repoLoading && repoViewRepo === repoChoice) return;
  repoLoading = true;
  repoViewRepo = repoChoice;
  repoView = null;
  const res = await api('GET', `/repo-view?repo=${encodeURIComponent(repoChoice)}`);
  repoLoading = false;
  if (repoViewRepo !== repoChoice) return;
  repoView = res.status === 200 && res.body ? (res.body as RepoView) : { problem: res.body?.error ?? 'Could not load the repository settings.', settings: [] };
  render();
}

function repoDiffPatch(a: unknown, b: unknown): unknown {
  const plain = (v: unknown): v is Record<string, unknown> => !!v && typeof v === 'object' && !Array.isArray(v);
  if (!plain(a) || !plain(b)) return b === undefined ? null : b;
  const out: Record<string, unknown> = {};
  for (const k of Object.keys(a)) if (!(k in b)) out[k] = null;
  for (const k of Object.keys(b)) if (!sameValue(a[k], b[k])) out[k] = repoDiffPatch(a[k], b[k]);
  return out;
}

function repoPatch(): Record<string, unknown> {
  const patch: Record<string, unknown> = {};
  for (const x of repoView?.settings ?? []) {
    if (!repoChanged(x)) continue;
    const parts = x.key.split('.');
    let node = patch;
    for (const part of parts.slice(0, -1)) {
      const next = (node[part] as Record<string, unknown>) ?? {};
      node[part] = next;
      node = next;
    }
    const draft = repoDraft[x.key];
    node[parts[parts.length - 1] as string] =
      draft === null || draft === undefined ? null : repoDiffPatch(repoSavedValue(x), draft);
  }
  return patch;
}

function repoDirty(): boolean {
  return Object.keys(repoDraft).length > 0;
}

function repoBar(): string {
  const n = Object.keys(repoDraft).length;
  const name = usableRepos().find((r) => r.commonDir === repoChoice)?.name ?? 'this repository';
  return `<div class="adlc-bar"><b>${n} ${n === 1 ? 'change' : 'changes'}</b><span class="s">to ${esc(name)}</span><span class="ct-sp"></span><button type="button" class="ct-btn ct-btn-sm" data-act="repo-discard">Discard</button><button type="button" class="ct-btn ct-btn-sm ct-primary" data-act="repo-review">Review and request…</button></div>`;
}

function renderRepoBody(): string {
  const repos = usableRepos();
  if (!repos.length) return `<div class="ct-empty">No registered repository to show. Run <code>adlc-next dashboard</code> once, or register repositories.</div>`;
  const name = repos.find((r) => r.commonDir === repoChoice)?.name ?? repos[0]?.name;
  const picker = `<span class="adlc-select"><select class="ct-sel" data-input="repo-choice" aria-label="Repository">${repos.map((r) => `<option value="${esc(r.commonDir)}"${r.commonDir === repoChoice ? ' selected' : ''}>${esc(r.name)}</option>`).join('')}</select></span>`;
  const base = repoView?.base ? `<div class="ct-note">Values from <code>${esc(repoView.base.label ?? '')}</code> at <code>${esc(repoView.base.short ?? '')}</code>, which runs read.${repoView.worktreeDiffers ? ' Your checkout differs from origin; this page and its requests use origin&apos;s values.' : ''}</div>` : '';
  const problem = repoView?.problem ? `<div class="ct-note ct-note-warn">${esc(repoView.problem)}</div>` : '';
  if (!repoView) return `<div class="ct-bar">${picker}</div><div class="ct-empty">Loading the repository settings…</div>`;
  const groups = repoSettingGroups(repoView.settings ?? [], search, changedOnly, (key) => key in repoDraft);
  const cards = groups
    .map(
      (g) =>
        (() => {
          const [groupIcon, groupTitle] = splitTitle(g.title);
          return `<div class="adlc-grouphead">${groupIcon ? `<span class="adlc-set-ico">${icon(groupIcon)}</span>` : ''}<b>${esc(groupTitle)}</b></div>`;
        })() +
        g.settings.map((x) => renderRepoCard(x)).join(''),
    )
    .join('');
  const none = search.trim()
    ? `No setting matches “${esc(search)}”${changedOnly ? ' among the changed ones' : ''}.`
    : changedOnly
      ? 'The repository changes no setting yet.'
      : 'No repository setting matches.';
  return `<div class="ct-bar">${picker}<input class="ct-input ct-search" type="search" data-input="search" placeholder="Search repository settings…" value="${esc(search)}" aria-label="Search repository settings"><label class="ct-lbl"><input type="checkbox" data-input="changed-only" ${changedOnly ? 'checked' : ''}>Changed only</label></div>${base}${problem}${cards || `<div class="ct-empty">${none}</div>`}`;
}
function cloneValue<T>(value: T): T {
  return value === undefined ? value : (JSON.parse(JSON.stringify(value)) as T);
}

function repoSettingByKey(key: string): RepoSetting | undefined {
  return (repoView?.settings ?? []).find((setting) => setting.key === key);
}

function repoSavedValue(x: RepoSetting): unknown {
  return x.source === 'repository' ? (x.value ?? null) : null;
}

function repoHasDraft(x: RepoSetting): boolean {
  return x.key in repoDraft;
}

function repoWorkingValue(x: RepoSetting): unknown {
  return repoHasDraft(x) ? cloneValue(repoDraft[x.key]) : cloneValue(repoSavedValue(x));
}

function repoChanged(x: RepoSetting): boolean {
  return repoHasDraft(x) && !sameValue(repoDraft[x.key], repoSavedValue(x));
}

function repoEmpty(value: unknown): boolean {
  return value === undefined || value === null || value === '' || (Array.isArray(value) && value.length === 0);
}

function repoGetAt(root: unknown, path: Array<string | number>): unknown {
  return path.reduce<unknown>((node, part) => (node && typeof node === 'object' ? (node as Record<string | number, unknown>)[part] : undefined), root);
}

function repoSetAt(root: unknown, path: Array<string | number>, value: unknown): unknown {
  if (!path.length) return repoEmpty(value) ? null : value;
  const top: any = root && typeof root === 'object' ? root : typeof path[0] === 'number' ? [] : {};
  let node = top;
  for (let i = 0; i < path.length - 1; i++) {
    const part = path[i]!;
    if (node[part] == null || typeof node[part] !== 'object') node[part] = typeof path[i + 1] === 'number' ? [] : {};
    node = node[part];
  }
  const last = path[path.length - 1]!;
  if (repoEmpty(value) && !Array.isArray(node)) delete node[last];
  else node[last] = value;
  return top;
}

function repoAutoControl(value: unknown): RepoControl {
  if (Array.isArray(value)) {
    if (value.length && value.every((item) => item && typeof item === 'object' && !Array.isArray(item))) {
      return { type: 'items', item: { type: 'auto' }, add: 'Add an entry' };
    }
    return { type: 'list' };
  }
  if (value && typeof value === 'object') return { type: 'map', key: 'Key', value: { type: 'auto' }, add: 'Add a key' };
  if (typeof value === 'number') return { type: 'number' };
  if (typeof value === 'boolean') return { type: 'options', options: [{ value: false, label: 'Off' }, { value: true, label: 'On' }] };
  return { type: 'text' };
}

function repoResolve(control: RepoControl | undefined, value: unknown): RepoControl {
  if (!control || control.type === 'auto') return repoAutoControl(value);
  const shaped = value !== null && typeof value === 'object';
  if (shaped && ['text', 'number', 'options'].includes(control.type ?? '')) return repoAutoControl(value);
  return control;
}

const REPO_STRENGTHS = ['cheap', 'mid', 'frontier'];

function repoRoleParts(value: unknown): { choice: string; effort: string; fallback: string } {
  if (typeof value === 'string') return { choice: value, effort: '', fallback: '' };
  const v = value && typeof value === 'object' ? (value as Record<string, unknown>) : {};
  return {
    choice: String(v.strength ?? v.model ?? ''),
    effort: String(v.effort ?? ''),
    fallback: v.fallback === undefined ? '' : String(v.fallback),
  };
}

function repoRoleValue(choice: string, effort: string, fallback: string): unknown {
  choice = choice.trim();
  effort = effort.trim();
  fallback = fallback.trim();
  if (!choice && !effort && !fallback) return undefined;
  if (!effort && !fallback) return choice;
  const out: Record<string, unknown> = REPO_STRENGTHS.includes(choice) ? { strength: choice } : { model: choice };
  if (effort) out.effort = effort;
  if (fallback) out.fallback = fallback === 'true' ? true : fallback === 'false' ? false : fallback;
  return out;
}

function repoFieldId(key: string, path: Array<string | number>, part?: string): string {
  const raw = `${key}.${path.join('.')}${part ? '.' + part : ''}`.replace(/[^A-Za-z0-9_-]/g, '_');
  return `r-${raw}`;
}

function editRepoDraft(x: RepoSetting, fn: (root: unknown) => unknown): void {
  const next = fn(cloneValue(repoWorkingValue(x)));
  setDraft(x.key, next === undefined ? null : next);
}

/** Set the draft of a structured setting from its raw JSON without redrawing the text box. */
function editRepoDraftQuiet(x: RepoSetting, value: unknown): void {
  editRepoNumberQuiet(x, () => value);
  const card = root?.querySelector<HTMLElement>(`[data-repo-setting="${CSS.escape(x.key)}"]`);
  const prev = card?.querySelector<HTMLElement>('[data-repo-prev]');
  if (prev) prev.innerHTML = jsonHtml(repoPreviewText(x));
}

/** Update the card around a focused number input without replacing the input itself. */
function editRepoNumberQuiet(x: RepoSetting, fn: (root: unknown) => unknown): void {
  const next = fn(cloneValue(repoWorkingValue(x)));
  const value = next === undefined ? null : next;
  if (sameValue(value, x.value ?? null) || (x.value === undefined && value === null)) delete repoDraft[x.key];
  else repoDraft[x.key] = value;
  const card = root?.querySelector<HTMLElement>(`[data-repo-setting="${CSS.escape(x.key)}"]`);
  if (card) {
    const val = card.querySelector<HTMLElement>('.adlc-card-val');
    const changed = repoChanged(x);
    const badge = changed ? `<span class="adlc-pill ch">Changed</span>` : x.source === 'repository' ? '' : `<span class="adlc-pill">Default</span>`;
    if (val) val.innerHTML = `${esc(repoValueText(x, repoWorkingValue(x)))}${badge}`;
    card.querySelector<HTMLButtonElement>('[data-act="repo-cancel"]')?.toggleAttribute('disabled', !repoHasDraft(x));
  }
  const bar = root?.querySelector<HTMLElement>('[data-repo-bar]');
  if (bar) bar.innerHTML = Object.keys(repoDraft).length ? repoBar() : '';
}

function numberProblem(c: { min?: number | null; max?: number | null }, text: string): string {
  if (!String(text).trim()) return '';
  const n = Number(text);
  if (!Number.isFinite(n)) return 'Type a number.';
  if (c.min !== undefined && c.min !== null && n < c.min) return `Use ${c.min} or more.`;
  if (c.max !== undefined && c.max !== null && n > c.max) return `Use ${c.max} or less.`;
  return '';
}

/** JSON text as HTML, each token coloured: keys, strings, numbers, true, false and null. */
function jsonHtml(text: string): string {
  return esc(text).replace(/(&quot;(?:[^&]|&(?!quot;))*?&quot;)(\s*:)?|\b(true|false|null)\b|-?\b\d+(?:\.\d+)?(?:[eE][+-]?\d+)?\b/g, (m, str, colon, word) => {
    if (str) return colon ? `<span class="jk">${str}</span>${colon}` : `<span class="js">${str}</span>`;
    if (word) return `<span class="${word === 'null' ? 'jn' : 'jb'}">${m}</span>`;
    return `<span class="jd">${m}</span>`;
  });
}

/** The request text, with its JSON code block coloured like the other JSON views. */
function requestHtml(text: string): string {
  const match = /^([\s\S]*?```json\n)([\s\S]*?)(\n```[\s\S]*)$/.exec(text);
  return match ? `${esc(match[1])}${jsonHtml(match[2] ?? '')}${esc(match[3])}` : esc(text);
}

function repoPreviewText(x: RepoSetting): string {
  const value = repoWorkingValue(x);
  if (value === null || value === undefined) return '(left out: the default applies)';
  const nested = x.key
    .split('.')
    .reverse()
    .reduce<Record<string, unknown>>((inner, part) => ({ [part]: inner }), value as Record<string, unknown>);
  return JSON.stringify(nested, null, 2);
}

function repoValueText(x: RepoSetting, value: unknown): string {
  // A key adlc-next does not read shows its JSON value, not an option label such as "On".
  if (!x.phase || x.phase.short === 'Other') {
    const raw = JSON.stringify(value);
    return raw === undefined ? 'Default' : raw;
  }
  const c = repoResolve(x.control, value);
  const optionLabelFor = (control: RepoControl, candidate: unknown): string | null => {
    const chosen = candidate === undefined || candidate === null ? control.default : candidate;
    const o = (control.options ?? []).find((option) => sameValue(option.value, chosen));
    return o ? meterRight(String(o.label)) : null;
  };
  if (c.type === 'options') return optionLabelFor(c, value) ?? String(x.default ?? 'Default');
  if (c.type === 'fields') {
    const level = (c.fields ?? []).find((field) => field.key === 'level' && field.control?.type === 'options');
    if (level && value && typeof value === 'object') {
      const label = optionLabelFor(level.control!, (value as Record<string, unknown>).level);
      if (label) return label;
    }
  }
  if (value === undefined || value === null) return x.default === undefined || x.default === null ? 'Default' : String(x.default);
  if (typeof value === 'boolean') return value ? 'On' : 'Off';
  if (Array.isArray(value)) {
    if (value.every((item) => typeof item !== 'object')) {
      if (value.length <= 2) return value.map(String).join(', ');
      return `${String(value[0])} and ${value.length - 1} more`;
    }
    return `${value.length} ${value.length === 1 ? 'entry' : 'entries'}`;
  }
  if (typeof value === 'object') {
    const n = Object.keys(value as Record<string, unknown>).length;
    return `${n} ${n === 1 ? 'key' : 'keys'}`;
  }
  return String(value);
}

function renderRepoNode(x: RepoSetting, control: RepoControl | undefined, value: unknown, path: Array<string | number>, implied: boolean): string {
  const c = repoResolve(control, value);
  const id = repoFieldId(x.key, path);
  const attrs = `data-repo-key="${esc(x.key)}" data-repo-path='${esc(JSON.stringify(path))}'`;
  if (c.type === 'options') {
    const chosen = value === undefined || value === null ? (c.optional ? null : c.default) : value;
    return `<div class="adlc-opts${path.length ? ' adlc-sm-opts' : ''}">${(c.options ?? [])
      .map((o) => {
        const pressed = sameValue(o.value, chosen);
        const isDef = c.default !== undefined && sameValue(o.value, c.default);
        const tip = pressed && (value === undefined || value === null) && implied ? 'The default. It applies because nothing is set; pick it to set it yourself.' : isDef ? 'The default' : '';
        const dashed = pressed && (value === undefined || value === null) && implied;
        return `<button type="button" class="adlc-opt${dashed ? ' implied' : ''}" role="radio" aria-checked="${pressed}" data-act="repo-option" data-key="${esc(x.key)}" data-path='${esc(JSON.stringify(path))}' data-value='${esc(JSON.stringify(o.value))}'${tip ? ` title="${esc(tip)}"` : ''}><span class="rd"></span><span>${optionTitle(o.label, isDef)}${o.description ? `<br><span class="ct-muted" style="font-size:0.857143rem">${esc(o.description)}</span>` : ''}</span></button>`;
      })
      .join('')}</div>`;
  }
  if (c.type === 'fields') {
    return `<div class="adlc-rfields">${(c.fields ?? [])
      .map(
        (field) =>
          `<div class="adlc-rfield"><div class="adlc-rflabel"><b>${esc(field.title ?? field.key)}</b>${field.meaning ? `<small>${esc(field.meaning)}</small>` : ''}</div>${renderRepoNode(x, field.control, value && typeof value === 'object' && !Array.isArray(value) ? (value as Record<string, unknown>)[field.key] : undefined, [...path, field.key], implied)}</div>`,
      )
      .join('')}</div>`;
  }
  if (c.type === 'items') {
    const list = Array.isArray(value) ? value : [];
    const titleOf = (item: unknown, index: number): string => {
      const t = item && typeof item === 'object' && c.title ? (item as Record<string, unknown>)[c.title] : null;
      if (Array.isArray(t)) return t.join(', ');
      return t ? String(t) : `Entry ${index + 1}`;
    };
    return `<div class="adlc-ritems">${list
      .map(
        (item, index) =>
          `<div class="adlc-ritem"><div class="adlc-ritemh"><b>${esc(titleOf(item, index))}</b><button type="button" class="adlc-rdel" data-act="repo-del" data-key="${esc(x.key)}" data-path='${esc(JSON.stringify([...path, index]))}' title="Remove" aria-label="Remove ${esc(titleOf(item, index))}">${icon('close-line')}</button></div>${renderRepoNode(x, c.item, item, [...path, index], false)}</div>`,
      )
      .join('')}<button type="button" class="adlc-radd" data-act="repo-add" data-kind="items" data-key="${esc(x.key)}" data-path='${esc(JSON.stringify(path))}'>${icon('add-line')}${esc(c.add ?? 'Add')}</button></div>`;
  }
  if (c.type === 'map') {
    const object = value && typeof value === 'object' && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
    const listId = `${id}-keys`;
    const suggest = (c.suggest ?? []).filter((key) => !(key in object));
    const roles = c.value?.type === 'role';
    const head = roles && Object.keys(object).length
      ? '<div class="adlc-rrow adlc-rhead" aria-hidden="true"><span>Role</span><div class="adlc-rrole"><span>Model or strength</span><span>Effort</span><span>Fallback, reviewers only</span></div><span></span></div>'
      : '';
    return `<div class="adlc-rmap${roles ? ' adlc-roles' : ''}">${head}${Object.keys(object)
      .map(
        (key) =>
          `<div class="adlc-rrow"><input class="ct-input adlc-rkey" id="${esc(repoFieldId(x.key, [...path, '#', key]))}" ${attrs} data-repo-kind="key" data-repo-old="${esc(key)}" value="${esc(key)}" placeholder="${esc(c.key ?? 'Key')}" list="${esc(listId)}" spellcheck="false"><div class="adlc-rval">${renderRepoNode(x, c.value, object[key], [...path, key], false)}</div><button type="button" class="adlc-rdel" data-act="repo-del" data-key="${esc(x.key)}" data-path='${esc(JSON.stringify([...path, key]))}' title="Remove" aria-label="Remove ${esc(key)}">${icon('close-line')}</button></div>`,
      )
      .join('')}<datalist id="${esc(listId)}">${suggest.map((key) => `<option value="${esc(key)}"></option>`).join('')}</datalist><button type="button" class="adlc-radd" data-act="repo-add" data-kind="map" data-key="${esc(x.key)}" data-path='${esc(JSON.stringify(path))}'>${icon('add-line')}${esc(c.add ?? 'Add')}</button></div>`;
  }
  if (c.type === 'role') {
    const parts = repoRoleParts(value);
    const role = String(path[path.length - 1] ?? '');
    const reviewer = role === 'reviewer' || role === 'second-opinion' || role.startsWith('reviewer.');
    const part = (name: 'choice' | 'effort' | 'fallback', label: string, placeholder: string) =>
      `<label class="adlc-rpart"><span>${label}</span><input class="ct-input adlc-mono" id="${esc(repoFieldId(x.key, path, name))}" ${attrs} data-repo-kind="role" data-repo-part="${name}" value="${esc(parts[name])}" placeholder="${esc(placeholder)}" spellcheck="false"></label>`;
    return `<div class="adlc-rrole">${part('choice', 'Model or strength', 'mid or vendor/model')}${part('effort', 'Effort', 'high')}${reviewer ? part('fallback', 'Fallback', 'vendor/model') : ''}</div>`;
  }
  if (c.type === 'list') {
    const lines = Array.isArray(value) ? value.map(String) : value === null || value === undefined ? [] : [String(value)];
    const text = lines.join('\n');
    return `<textarea class="ct-input adlc-rtextarea" id="${esc(id)}" ${attrs} data-repo-kind="list" rows="${Math.min(10, Math.max(2, lines.length + 1))}" placeholder="${esc(`One per line${c.placeholder ? `, such as ${c.placeholder}` : ''}`)}" spellcheck="false">${esc(text)}</textarea>`;
  }
  const resolved = value === undefined || value === null ? c.default : value;
  const text = resolved === undefined || resolved === null ? '' : String(resolved);
  if (c.type === 'number') {
    const problem = numberProblem(c, value === undefined || value === null ? '' : String(value));
    return `<div class="adlc-rnumwrap"><div class="adlc-rnum${problem ? ' bad' : ''}"><input class="ct-input" type="number" id="${esc(id)}" ${attrs} data-repo-kind="number" ${c.min !== undefined ? `min="${c.min}"` : ''} ${c.max !== undefined && c.max !== null ? `max="${c.max}"` : ''} value="${esc(text)}" placeholder="${esc(c.placeholder ?? (c.default !== undefined && c.default !== null ? `Default: ${c.default}` : ''))}" spellcheck="false" aria-invalid="${problem ? 'true' : 'false'}"></div><div class="adlc-serr" data-repo-err="${esc(id)}" role="alert">${esc(problem)}</div></div>`;
  }
  const placeholder = c.placeholder ?? (!path.length && x.default !== undefined && x.default !== null && x.default !== '' ? `Default: ${String(x.default)}` : '');
  return `<input class="ct-input${c.mono ? ' adlc-mono' : ''}" id="${esc(id)}" ${attrs} data-repo-kind="text" value="${esc(text)}" placeholder="${esc(placeholder)}" spellcheck="false">`;
}

function renderRepoCard(x: RepoSetting): string {
  const [emoji, title] = splitTitle(x.title);
  const open = openSettings.has(`repo:${x.key}`);
  const working = repoWorkingValue(x);
  const ctl = x.control ?? {};
  const personal = ctl.personal === true;
  const structured = ['fields', 'items', 'map', 'auto'].includes(ctl.type ?? '');
  const changed = repoChanged(x);
  const removed = repoHasDraft(x) && repoDraft[x.key] === null && x.source === 'repository';
  const badge = changed ? `<span class="adlc-pill ch">Changed</span>` : x.source === 'repository' ? '' : `<span class="adlc-pill">Default</span>`;
  const resettable = x.source === 'repository' && !removed;
  const unknown = !x.phase || x.phase.short === 'Other';
  let body = '';
  if (open && unknown) {
    const nested = x.key
      .split('.')
      .reverse()
      .reduce<unknown>((inner, part) => ({ [part]: inner }), repoSavedValue(x));
    const actions = removed
      ? `<span class="adlc-rpers" style="margin:0">🗑️ The request removes this key.</span><span class="ct-sp"></span><button type="button" class="ct-btn ct-btn-sm" data-act="repo-cancel" data-key="${esc(x.key)}">Keep it</button>`
      : `<span class="ct-sp"></span><button type="button" class="ct-btn ct-btn-sm" data-act="repo-remove" data-key="${esc(x.key)}">${icon('close-line')}Remove the key</button>`;
    body = `<div class="adlc-body"><pre class="adlc-pre adlc-json">${jsonHtml(JSON.stringify(nested, null, 2))}</pre><div class="ct-row ct-row-start" style="margin-top:0.714286rem">${actions}</div></div>`;
  } else if (open) {
    const raw = structured && repoRaw.has(x.key);
    let node: string;
    if (raw) {
      const text = x.key in repoRawText ? (repoRawText[x.key] as string) : JSON.stringify(working ?? {}, null, 2);
      let problem = '';
      try {
        if (text.trim()) JSON.parse(text);
      } catch {
        problem = 'This is not valid JSON. Fix it to go back to the form.';
      }
      const rawId = repoFieldId(x.key, ['raw']);
      node = `<div class="adlc-serr" data-repo-err="${esc(rawId)}" role="alert">${esc(problem)}</div><textarea class="ct-input adlc-rtextarea" id="${esc(rawId)}" data-repo-key="${esc(x.key)}" data-repo-path='[]' data-repo-kind="raw" rows="${Math.min(16, Math.max(4, text.split('\n').length + 1))}" spellcheck="false">${esc(text)}</textarea>`;
    } else {
      node = renderRepoNode(x, x.control, working, [], x.source === 'default' && !repoHasDraft(x));
    }
    const preview = raw
      ? '<span></span>'
      : `<details class="adlc-rprev" data-act-toggle="repo-preview" data-key="${esc(x.key)}"${repoPreviewOpen.has(x.key) ? ' open' : ''}><summary>JSON preview</summary><pre class="adlc-pre adlc-json" data-repo-prev>${jsonHtml(repoPreviewText(x))}</pre></details>`;
    const tools = structured
      ? `<div class="adlc-rtools">${preview}<button type="button" class="ct-btn ct-btn-sm ct-ghost" data-act="repo-raw" data-key="${esc(x.key)}">${raw ? 'Edit as a form' : 'Edit as JSON'}</button></div>`
      : '';
    const reset = resettable ? `<button type="button" class="ct-btn ct-btn-sm ct-ghost" data-act="repo-remove" data-key="${esc(x.key)}">${RESET_ICON}Reset to default</button>` : '';
    const cancel = `<button type="button" class="ct-btn ct-btn-sm" data-act="repo-cancel" data-key="${esc(x.key)}" ${repoHasDraft(x) || x.key in repoRawText ? '' : 'disabled'}>Cancel</button>`;
    const inline = !removed && (ctl.type === 'number' || ctl.type === 'text');
    const editor = inline
      ? `<div class="adlc-rline">${node}<div class="adlc-ractions">${reset}${cancel}</div></div>`
      : `${removed ? '<div class="adlc-rpers">This request removes the key, so the default applies.</div>' : node}${tools}<div class="ct-row ct-row-start" style="margin-top:0.714286rem">${reset}<span class="ct-sp"></span>${cancel}</div>`;
    body = `<div class="adlc-body">${personal ? '<div class="adlc-rpers">👤 Each person can also set this in their personal settings, and their choice wins.</div>' : ''}${editor}</div>`;
  }
  return `<div class="adlc-card" data-repo-setting="${esc(x.key)}">
  <div class="adlc-card-head" data-act="repo-toggle" data-key="${esc(x.key)}">
    <span class="adlc-set-ico">${emoji ? icon(emoji) : ''}</span>
    <span style="flex:1;min-width:0"><b>${esc(title)}${x.experimental ? ' <span class="adlc-pill adlc-exp" title="Experimental: it may change in a later version">Experimental</span>' : ''}</b>${unknown ? '' : `<small>${esc(x.meaning ?? '')}</small>`}</span>
    <span class="adlc-card-val">${esc(repoValueText(x, working))}${badge}</span>
  </div>
  ${open ? body : ''}
</div>`;
}

/** Focus moves into the review dialog: Start when it can, else Back to editing. */
function focusReview(): void {
  if (sheet?.kind !== 'review' || !review || review.loading) return;
  const dialog = root.querySelector<HTMLElement>('.ct-sheet');
  if (!dialog || dialog.contains(document.activeElement)) return;
  const target =
    dialog.querySelector<HTMLElement>('[data-act="repo-start"]:not([disabled])') ??
    dialog.querySelector<HTMLElement>('[data-act="close"]') ??
    dialog;
  target.focus({ preventScroll: true });
}

function renderReview(repo: string): string {
  const r = review;
  let body = '';
  if (!r || r.loading) body = `<div class="ct-empty">Checking the change against origin…</div>`;
  else if (r.error) body = `<div class="ct-note ct-note-err" style="margin:0.571429rem 0">${esc(r.error)}</div>`;
  else {
    const d = r.data ?? {};
    const problems = (d.problems ?? []).map((p: string) => `<li>${esc(p)}</li>`).join('');
    const diff = (d.diff ?? []).map((line: any) => `<span class="${line.op === '+' ? 'add' : line.op === '-' ? 'rem' : ''}">${esc(`${line.op} ${line.text}`)}</span>`).join('\n');
    body = `<div class="ct-sheet-sub">${esc(repoName(repo))}${d.base?.short ? ` · compared with ${esc(String(d.base.label ?? ''))} at ${esc(d.base.short)}` : ''}</div>
${problems ? `<div class="ct-note ct-note-warn" style="margin:0.571429rem 0"><b>Fix these before you send the request:</b><ul>${problems}</ul></div>` : ''}
<div class="ct-note ct-note-warn" style="margin:0.571429rem 0">${icon('alert-line')} This changes <code>.adlc/config.json</code> for the team.</div>
<div class="ct-note" style="margin:0.571429rem 0">${icon('info')} The new values apply to runs after the pull request merges and each clone fetches it. Open runs pick them up at their next step.</div>
${d.worktreeDiffers ? `<div class="ct-note" style="margin:0.571429rem 0">${icon('info')} Your checkout's <code>.adlc/config.json</code> differs from origin. The request changes the file on origin's default branch.</div>` : ''}
<div class="ct-field-title">Diff object sent</div><pre class="ct-pre adlc-json">${jsonHtml(JSON.stringify(r.patch ?? {}, null, 2))}</pre>
${diff ? `<details><summary class="ct-muted">.adlc/config.json after the change</summary><pre class="ct-pre adlc-diff">${diff}</pre></details>` : ''}
${d.request ? `<div class="ct-field-title">Request</div><pre class="ct-pre adlc-json">${requestHtml('/adlc-next ' + d.request)}</pre>` : ''}`;
  }
  const ok = !!r && !r.loading && r.data?.ok === true;
  return sheetFrame(`<h2>${icon('git-pull-request-line')}Request these repository changes</h2>${body}
<div class="ct-row"><button type="button" class="ct-btn" data-act="close">Back to editing</button><button type="button" class="ct-btn ct-primary" data-act="repo-start" ${ok && !starting ? '' : 'disabled'}>${starting ? 'Starting…' : 'Start request'}</button></div>`);
}

function repoName(commonDir: string): string {
  return usableRepos().find((r) => r.commonDir === commonDir)?.name ?? 'this repository';
}

// ------------------------------------------------------------------ items and links

async function handleItem(item: GuestItem | null): Promise<void> {
  if (!item) return;
  if (item.kind === 'tool' && (item as { tool?: string }).tool === 'adlc_next') {
    const runId = String((item as { value?: string }).value ?? '');
    if (runId && runById(runId)) await cardClick(runId);
  }
}

// ------------------------------------------------------------------ events

function onInput(event: Event): void {
  const el = event.target as HTMLInputElement | null;
  if (!el?.dataset) return;
  if (el.dataset.repoKey) {
    const x = repoSettingByKey(el.dataset.repoKey);
    if (!x) return;
    const kind = el.dataset.repoKind;
    if (kind === 'key') return;
    if (kind === 'raw') {
      repoRawText[x.key] = el.value;
      let problem = '';
      try {
        const parsed = el.value.trim() ? JSON.parse(el.value) : null;
        editRepoDraftQuiet(x, parsed);
      } catch {
        problem = 'This is not valid JSON. Fix it to go back to the form.';
      }
      const err = root.querySelector<HTMLElement>(`[data-repo-err="${CSS.escape(el.id)}"]`);
      if (err) err.textContent = problem;
      return;
    }
    const path = JSON.parse(el.dataset.repoPath || '[]') as Array<string | number>;
    if (kind === 'number') {
      const problem = numberProblem({ min: el.min === '' ? null : Number(el.min), max: el.max === '' ? null : Number(el.max) }, el.value);
      const err = root.querySelector<HTMLElement>(`[data-repo-err="${CSS.escape(el.id)}"]`);
      if (err) err.textContent = problem;
      el.closest('.adlc-rnum')?.classList.toggle('bad', !!problem);
      el.setAttribute('aria-invalid', problem ? 'true' : 'false');
      const text = el.value.trim();
      const value = text === '' ? undefined : Number(text);
      editRepoNumberQuiet(x, (root) => repoSetAt(root, path, Number.isFinite(value as number) ? value : undefined));
      return;
    }
    if (kind === 'list') {
      const lines = el.value
        .split('\n')
        .map((line) => line.trim())
        .filter(Boolean);
      let value: unknown = lines;
      if (lines.length === 1 && typeof repoGetAt(repoSavedValue(x), path) === 'string') value = lines[0];
      editRepoDraft(x, (root) => repoSetAt(root, path, value));
      return;
    }
    if (kind === 'role') {
      const box = el.closest('.adlc-rrole');
      const part = (name: string): string =>
        (box?.querySelector(`[data-repo-part="${name}"]`) as HTMLInputElement | null)?.value ?? '';
      const value = repoRoleValue(part('choice'), part('effort'), part('fallback'));
      editRepoDraft(x, (root) => repoSetAt(root, path, value));
      return;
    }
    editRepoDraft(x, (root) => repoSetAt(root, path, el.value));
    return;
  }
  if (el.dataset.input === 'rename-title') {
    if (renameDialog) {
      renameDialog.value = el.value;
      if (renameDialog.error) renameDialog.error = null;
      const save = root.querySelector<HTMLButtonElement>('[data-act="rename-save"]');
      if (save) save.disabled = renameDialog.saving || !el.value.trim();
      const error = root.querySelector<HTMLElement>('.adlc-rename-err');
      error?.remove();
    }
    return;
  }
  if (el.dataset.settingText) {
    const key = el.dataset.settingText;
    settingDrafts[key] = el.value;
    delete settingErrors[key];
    rememberSettingCaret(el);
    render();
    return;
  }
  if (el.dataset.input === 'search') {
    search = el.value;
    scheduleTranscriptSearch();
    render();
  }
}

function onChange(event: Event): void {
  const el = event.target as HTMLInputElement | HTMLSelectElement | null;
  if (!el) return;
  if (!el.dataset) return;
  // A choice is made: the dropdown lets go of focus so the page can redraw with it.
  if (el instanceof HTMLSelectElement) el.blur();
  if (el.dataset.input === 'changed-only') {
    changedOnly = (el as HTMLInputElement).checked;
    render();
  }
  if (el.dataset.repoKey && el.dataset.repoKind === 'key') {
    const x = repoSettingByKey(el.dataset.repoKey);
    if (!x) return;
    const path = JSON.parse(el.dataset.repoPath || '[]') as Array<string | number>;
    const old = String(el.dataset.repoOld ?? path[path.length - 1] ?? '');
    const name = el.value.trim();
    if (!name || name === old) {
      el.value = old;
      return;
    }
    const parentPath = path.slice(0, -1);
    editRepoDraft(x, (root) => {
      const parent = repoGetAt(root, parentPath);
      const object = parent && typeof parent === 'object' && !Array.isArray(parent) ? (parent as Record<string, unknown>) : {};
      if (name in object) return root;
      const renamed: Record<string, unknown> = {};
      for (const [key, value] of Object.entries(object)) renamed[key === old ? name : key] = value;
      return repoSetAt(root, parentPath, renamed);
    });
    return;
  }
  if (el.dataset.input === 'older-runs') {
    void setOlderRuns((el as HTMLInputElement).checked);
    return;
  }
  if (el.dataset.input === 'repo-filter') {
    repoFilter = el.value;
    void host.storage.set(REPO_FILTER_KEY, repoFilter as never).catch(() => {});
    void api('POST', '/repo-filter', { value: repoFilter });
    render();
    return;
  }
  if (el.dataset.input === 'repo-choice') {
    if (repoChoice) repoDraftsByRepo[repoChoice] = repoDraft;
    repoChoice = el.value;
    repoDraft = repoDraftsByRepo[repoChoice] ?? {};
    repoRaw.clear();
    for (const key of Object.keys(repoRawText)) delete repoRawText[key];
    repoView = null;
    void ensureRepo().then(() => render());
  }
}

const stopping = new Set<string>();
let confirmArmed: { key: string; until: number } | null = null;
let confirmTimer: number | null = null;

function confirmKey(el: HTMLElement): string {
  return `${el.dataset.act ?? ''}:${el.dataset.id ?? ''}`;
}

function isConfirmArmed(act: string | undefined, id: string | undefined): boolean {
  if (!confirmArmed) return false;
  if (Date.now() > confirmArmed.until) {
    confirmArmed = null;
    return false;
  }
  return confirmArmed.key === `${act ?? ''}:${id ?? ''}`;
}

function needsConfirm(el: HTMLElement): boolean {
  const message = el.dataset.confirm;
  if (!message) return false;
  const now = Date.now();
  const key = confirmKey(el);
  if (confirmArmed && confirmArmed.key === key && confirmArmed.until > now) {
    confirmArmed = null;
    if (confirmTimer != null) {
      clearTimeout(confirmTimer);
      confirmTimer = null;
    }
    return false;
  }
  confirmArmed = { key, until: now + 5000 };
  if (confirmTimer != null) clearTimeout(confirmTimer);
  confirmTimer = window.setTimeout(() => {
    confirmTimer = null;
    if (confirmArmed?.key === key && Date.now() >= confirmArmed.until) {
      confirmArmed = null;
      render();
    }
  }, 5000);
  toast(message + ' Click the button again to confirm.');
  render();
  return true;
}

function syncArmedButtons(): void {
  if (!root) return;
  for (const el of root.querySelectorAll<HTMLElement>('[data-confirm]')) {
    const armed = isConfirmArmed(el.dataset.act, el.dataset.id);
    el.classList.toggle('ct-armed', armed);
    if (armed) {
      const message = el.dataset.confirm ?? '';
      el.title = message;
      el.setAttribute('aria-label', `${message} Click again to confirm.`);
    }
  }
}

function syncStoppingButtons(): void {
  if (!root) return;
  for (const el of root.querySelectorAll<HTMLButtonElement>('[data-act="stop"][data-id]')) {
    const id = el.dataset.id ?? '';
    if (!stopping.has(id)) continue;
    el.classList.add('ct-busy');
    el.disabled = true;
    el.title = 'Stopping the run…';
    el.setAttribute('aria-label', 'Stopping the run');
    el.setAttribute('aria-busy', 'true');
    el.innerHTML = icon('loader-4-line', 'ct-spin');
  }
}

function onClick(event: MouseEvent): void {
  const target = event.target as HTMLElement | null;
  if (!target) return;
  if (Date.now() < swallowClickUntil) {
    swallowClickUntil = 0;
    event.preventDefault();
    return;
  }
  const actEl = target.closest<HTMLElement>('[data-act]');
  const card = target.closest<HTMLElement>('[data-card-id]');
  if (
    resetArmed &&
    !target.closest('.adlc-confirm') &&
    !target.closest('[data-act="reset-group"]') &&
    !target.closest('[data-act="reset-all"]')
  ) {
    resetArmed = null;
    window.setTimeout(() => render(), 0);
  }
  if (actEl) {
    if (actEl.dataset.act === 'scrim') {
      if (event.target === actEl) closeSheet();
      return;
    }
    void handleAction(actEl, event);
    return;
  }
  if (card) void cardClick(card.dataset.cardId as string);
}

function closeSheet(): void {
  sheet = null;
  review = null;
  replay = null;
  replayExporting = false;
  whyData = null;
  renameDialog = null;
  starting = false;
  host.reportPageDirty({ dirty: false });
  render();
}

async function cardClick(runId: string): Promise<void> {
  selected = runId;
  const seen = markSeen(transitions, runId);
  if (seen !== transitions) {
    transitions = seen;
    if (spotlightId === runId) setSpotlight(null);
    if (!ghostFor(transitions, runId)) setSpotlight(null);
    render();
  }
  if (runId.startsWith('chat:')) {
    await openSession(runId.slice(5));
    return;
  }
  const run = runById(runId);
  if (!run) return;
  if (!canOpenChat(run)) {
    toast('This run has no chat to open in OpenChamber.');
    render();
    return;
  }
  await openSession(targetSessionOf(run));
}

/** Hosts with the chat side-panel surface open a session beside the page. */
type SidePanelChat = (surfaceId: 'chat', options: { sessionId: string }) => Promise<void>;

async function openSession(sessionId: string): Promise<boolean> {
  if (!sessionId) {
    toast('This run has no chat to open in OpenChamber.');
    render();
    return false;
  }
  try {
    if (surface === 'page') {
      try {
        await (host.openSurface as unknown as SidePanelChat)('chat', { sessionId });
        return true;
      } catch {
        // Hosts before the chat surface do not accept a session there. Fall back to the main chat.
      }
    }
    await host.openSession(sessionId);
    return true;
  } catch (error) {
    const message = error instanceof Error ? error.message : '';
    const unavailable = /not available|NO_SESSION|not found/i.test(message);
    toast(unavailable ? 'This chat is not available in OpenChamber.' : 'Could not open the chat.' + (message ? ' ' + message : ''));
    render();
    return false;
  }
}

async function handleAction(el: HTMLElement, event?: MouseEvent): Promise<void> {
  const act = el.dataset.act as string;
  switch (act) {
    case 'card-menu': {
      const card = el.closest<HTMLElement>('.ct-card[data-card-id]');
      if (card) {
        const rect = el.getBoundingClientRect();
        openCardMenuFor(card, { x: rect.left, y: rect.bottom + 4 });
      }
      return;
    }
    case 'view': {
      userPickedView = true;
      view = (el.dataset.view as typeof view) ?? 'board';
      if (view === 'settings') {
        settingsData = null;
        repoView = null;
        repoViewRepo = null;
        openSettings.clear();
      }
      scheduleTranscriptSearch();
      render();
      return;
    }
    case 'settings-tab': {
      settingsTab = el.dataset.tab === 'repo' ? 'repo' : 'you';
      render();
      return;
    }
    case 'retry': {
      void refreshSnapshot();
      if (view === 'settings') {
        settingsData = null;
        void loadYou(true);
      }
      return;
    }
    case 'close': {
      closeSheet();
      return;
    }
    case 'open-session': {
      const session = el.dataset.session;
      if (session) {
        const ok = await openSession(session);
        if (ok && sheet) {
          sheet = null;
          render();
        }
      }
      return;
    }
    case 'hide-run': {
      hideRunFromBoard(el.dataset.id as string);
      return;
    }
    case 'rename-save': {
      await saveRename();
      return;
    }
    case 'rename-cancel': {
      closeSheet();
      return;
    }
    case 'archive-chat': {
      const sessionId = String(el.dataset.id ?? '').replace(/^chat:/, '');
      if (!sessionId) return;
      await archiveChat(sessionId, shiftHeld || !!event?.shiftKey);
      return;
    }
    case 'archive-run': {
      const runId = el.dataset.id as string;
      if (!runId) return;
      await archiveRun(runId, shiftHeld || !!event?.shiftKey);
      return;
    }
    case 'bulk-archive': {
      if (needsConfirm(el)) return;
      await bulkArchive(String(el.dataset.id ?? ''), shiftHeld || !!event?.shiftKey);
      return;
    }
    case 'mark-seen': {
      const column = String(el.dataset.id ?? '') as ColumnId;
      const next = markColumnSeen(transitions, column);
      if (next !== transitions) {
        transitions = next;
        setSpotlight(null);
        render();
      }
      return;
    }
    case 'column-read': {
      const ids = columnUnreadIds(String(el.dataset.id ?? ''));
      if (!ids.length) return;
      const res = await api('POST', '/chat/read', { sessionIds: ids });
      if (res.status === 200 && res.body?.ok) {
        // Remember each chat as read at its current update, here and in the other open frames.
        const read = new Set(ids);
        const marks: Record<string, number> = {};
        for (const list of chatSessions.values()) for (const s of list) if (read.has(s.id)) marks[s.id] = s.updatedAt;
        mergeReadMarks(marks);
        saveReadMarks();
        void api('POST', '/read-marks', { marks });
        toast(res.body.failed ? `Marked ${res.body.read} read; ${res.body.failed} could not be marked.` : `✓ Marked ${res.body.read} as read.`);
      } else {
        toast(String(res.body?.message ?? 'Could not mark the chats read. Check that OpenCode is running, then try again.'));
      }
      render();
      return;
    }
    case 'stop': {
      if (needsConfirm(el)) return;
      const id = el.dataset.id as string;
      if (!id || stopping.has(id)) return;
      stopping.add(id);
      render();
      window.setTimeout(() => {
        if (stopping.delete(id)) render();
      }, 15000);
      const ok = await doRunAction('stop', [id]);
      if (!ok && stopping.delete(id)) render();
      return;
    }
    case 'resume': {
      if (needsConfirm(el)) return;
      render();
      await doRunAction('resume', [el.dataset.id as string]);
      return;
    }
    case 'replay': {
      const runId = (el.dataset.run ?? el.dataset.id) as string;
      if (runId) void openReplay(runId);
      return;
    }
    case 'why': {
      const runId = (el.dataset.run ?? el.dataset.id) as string;
      if (runId) void openWhy(runId);
      return;
    }
    case 'export-replay': {
      const runId = el.dataset.run as string;
      if (!runId || replayExporting) return;
      replayExporting = true;
      render();
      const res = await api('POST', '/export-replay', { run: runId });
      replayExporting = false;
      if (res.status === 200 && res.body?.ok) {
        const path = String(res.body.path ?? '');
        if (sheet?.kind === 'replay' && sheet.runId === runId) render();
        try {
          await host.toast({ kind: 'success', message: `Exported to ${path}`, copy: { text: path } });
        } catch {
          toast(`Exported to ${path}`);
          render();
        }
      } else {
        toast(String(res.body?.error ?? 'Could not export the replay.'));
        render();
      }
      return;
    }
    case 'chat': {
      const run = runById(el.dataset.id as string);
      if (run) {
        const ok = await openSession(targetSessionOf(run));
        if (ok && sheet) {
          sheet = null;
          render();
        }
      }
      return;
    }
    case 'open-url': {
      event?.preventDefault();
      const url = el.dataset.url;
      if (url) void host.openUrl(url).catch(() => {});
      return;
    }
    case 'setting-toggle': {
      const key = el.dataset.key as string;
      if (openSettings.has(key)) openSettings.delete(key);
      else openSettings.add(key);
      render();
      return;
    }
    case 'setting-set': {
      const key = el.dataset.key as string;
      const value = JSON.parse(el.dataset.value ?? 'null');
      await saveSetting(key, value);
      return;
    }
    case 'setting-save': {
      const key = el.dataset.key as string;
      await saveTextSetting(key);
      return;
    }
    case 'setting-cancel': {
      const key = el.dataset.key as string;
      delete settingDrafts[key];
      delete settingErrors[key];
      delete settingCaret[key];
      render();
      return;
    }
    case 'setting-example': {
      const key = el.dataset.key as string;
      const text = el.dataset.text ?? '';
      const x = settingByKey(key);
      if (!x || x.lockedBy) return;
      settingDrafts[key] = text;
      delete settingErrors[key];
      settingCaret[key] = [text.length, text.length];
      render();
      focusSettingInput(key, text.length);
      return;
    }
    case 'setting-placeholder': {
      const key = el.dataset.key as string;
      const x = settingByKey(key);
      if (!x || x.lockedBy) return;
      const token = el.dataset.text ?? '';
      const input = root.querySelector<HTMLInputElement>(`[data-setting-text="${CSS.escape(key)}"]`);
      const base = input ? input.value : settingDraft(x);
      const active = document.activeElement === input && input && typeof input.selectionStart === 'number';
      const [start, end] = active
        ? [input.selectionStart ?? base.length, input.selectionEnd ?? input.selectionStart ?? base.length]
        : (settingCaret[key] ?? [base.length, base.length]);
      const next = base.slice(0, start) + token + base.slice(end);
      const at = start + token.length;
      settingDrafts[key] = next;
      settingErrors[key] = '';
      delete settingErrors[key];
      settingCaret[key] = [at, at];
      render();
      focusSettingInput(key, at);
      return;
    }
    case 'setting-reset': {
      const key = el.dataset.key as string;
      delete settingDrafts[key];
      delete settingErrors[key];
      delete settingCaret[key];
      await saveSetting(key, null);
      return;
    }
    case 'reset-all': {
      resetArmed = 'all';
      render();
      return;
    }
    case 'reset-group': {
      resetArmed = el.dataset.scope ?? null;
      render();
      return;
    }
    case 'reset-all-no': {
      resetArmed = null;
      render();
      return;
    }
    case 'reset-all-yes': {
      const scope = resetArmed;
      resetArmed = null;
      const short = scope && scope.startsWith('phase:') ? scope.slice(6) : null;
      const keys = (settingsData?.settings ?? [])
        .filter((x) => x.source === 'personal' && !x.lockedBy && (scope === 'all' || !short || (x.phase?.short || '') === short))
        .map((x) => x.key);
      let failed = '';
      for (const key of keys) {
        const res = await api('POST', '/settings', { key, value: null });
        if (!(res.status === 200 && res.body?.ok) && !failed) {
          failed = String(res.body?.result?.message ?? res.body?.error ?? 'Could not reset a setting.');
        }
        delete settingDrafts[key];
        delete settingErrors[key];
        delete settingCaret[key];
      }
      if (scope === 'all') {
        settingDrafts = {};
        settingErrors = {};
        settingCaret = {};
      }
      settingsData = null;
      await loadYou(true);
      const sectionName = short ? splitTitle(PHASE_GROUPS.find((group) => group.id === scope)?.title ?? '')[1] : '';
      toast(failed || (scope === 'all' || !sectionName ? '✓ Every setting is back to its default.' : `✓ The ${sectionName} section is back to its defaults.`));
      render();
      return;
    }
    case 'repo-toggle': {
      const key = `repo:${el.dataset.key}`;
      if (openSettings.has(key)) openSettings.delete(key);
      else openSettings.add(key);
      render();
      return;
    }
    case 'repo-option': {
      const x = repoSettingByKey(el.dataset.key as string);
      if (!x) return;
      const path = JSON.parse(el.dataset.path || '[]') as Array<string | number>;
      const value = JSON.parse(el.dataset.value ?? 'null');
      editRepoDraft(x, (root) => repoSetAt(root, path, value));
      return;
    }
    case 'repo-del': {
      const x = repoSettingByKey(el.dataset.key as string);
      if (!x) return;
      const path = JSON.parse(el.dataset.path || '[]') as Array<string | number>;
      if (!path.length) return;
      editRepoDraft(x, (root) => {
        const parentPath = path.slice(0, -1);
        const last = path[path.length - 1]!;
        const parent = cloneValue(repoGetAt(root, parentPath));
        if (Array.isArray(parent)) parent.splice(Number(last), 1);
        else if (parent && typeof parent === 'object') delete (parent as Record<string | number, unknown>)[last];
        return repoSetAt(root, parentPath, parent);
      });
      return;
    }
    case 'repo-add': {
      const x = repoSettingByKey(el.dataset.key as string);
      if (!x) return;
      const path = JSON.parse(el.dataset.path || '[]') as Array<string | number>;
      editRepoDraft(x, (root) => {
        const here = repoGetAt(root, path);
        if (el.dataset.kind === 'items') return repoSetAt(root, path, [...(Array.isArray(here) ? here : []), {}]);
        const object = here && typeof here === 'object' && !Array.isArray(here) ? { ...(here as Record<string, unknown>) } : {};
        let name = 'new-key';
        for (let n = 2; name in object; n++) name = `new-key-${n}`;
        object[name] = '';
        return repoSetAt(root, path, object);
      });
      return;
    }
    case 'repo-cancel': {
      const key = el.dataset.key as string;
      delete repoDraft[key];
      delete repoRawText[key];
      render();
      return;
    }
    case 'repo-raw': {
      const key = el.dataset.key as string;
      if (repoRaw.has(key)) {
        const text = repoRawText[key];
        let ok = true;
        try {
          if (text !== undefined && text.trim()) JSON.parse(text);
        } catch {
          ok = false;
        }
        const area = root.querySelector<HTMLTextAreaElement>(`#${CSS.escape(repoFieldId(key, ['raw']))}`);
        if (!ok) {
          // Stay in the JSON editor and point at the problem.
          area?.scrollIntoView({ block: 'nearest' });
          area?.focus();
          return;
        }
        repoRaw.delete(key);
        delete repoRawText[key];
        render();
        return;
      }
      repoRaw.add(key);
      render();
      const area = root.querySelector<HTMLTextAreaElement>(`#${CSS.escape(repoFieldId(key, ['raw']))}`);
      area?.scrollIntoView({ block: 'nearest' });
      area?.focus({ preventScroll: true });
      return;
    }
    case 'repo-remove': {
      setDraft(el.dataset.key as string, null);
      return;
    }
    case 'repo-discard': {
      repoDraft = {};
      for (const key of Object.keys(repoRawText)) delete repoRawText[key];
      render();
      return;
    }
    case 'board-scope': {
      await setBoardScope(el.dataset.scope === 'chats' ? 'chats' : 'runs');
      return;
    }
    case 'older-runs': {
      await setOlderRuns(true);
      return;
    }
    case 'unread-only': {
      await setUnreadOnly(!unreadOnly);
      return;
    }
    case 'clear-filters': {
      search = '';
      scheduleTranscriptSearch();
      repoFilter = '';
      if (unreadOnly) void setUnreadOnly(false);
      void host.storage.set(REPO_FILTER_KEY, '' as never).catch(() => {});
      render();
      return;
    }
    case 'repo-review': {
      void openReview();
      return;
    }
    case 'repo-start': {
      void startRequest();
      return;
    }
    default:
      return;
  }
}

function setDraft(key: string, value: unknown): void {
  const x = repoView?.settings?.find((s) => s.key === key);
  // Back to the value the file already has: drop the draft entry.
  if (x && sameValue(value, x.value ?? null)) delete repoDraft[key];
  else repoDraft[key] = value;
  if (x && x.value === undefined && value === null) delete repoDraft[key];
  render();
}

async function doRunAction(action: string, runs: string[]): Promise<boolean> {
  const res = await api('POST', '/action', { action, runs });
  if (res.status === 200 && res.body?.ok) {
    toast(action === 'stop' ? 'Stopping the run…' : action === 'resume' ? '✓ Resuming the run.' : '✓ Done.');
    reply = { ...reply, version: -1 };
    void refreshSnapshot();
    return true;
  }
  toast(String(res.body?.message ?? 'ADLC did not accept that. Retry in a moment.'));
  render();
  return false;
}

async function saveSetting(key: string, value: unknown): Promise<void> {
  const definition = settingByKey(key);
  const isText = !!definition && !(definition.options?.length);
  const res = await api('POST', '/settings', { key, value });
  if (res.status === 200 && res.body) {
    const body = res.body as SettingsReply;
    if (body.ok === false) {
      const message = String(body.result?.message ?? body.error ?? 'ADLC did not accept that value.');
      if (isText) {
        settingErrors[key] = message;
        render();
      } else {
        toast(message);
        render();
      }
      return;
    }
    const raw = body.settings as unknown;
    if (raw && typeof raw === 'object' && !Array.isArray(raw) && Array.isArray((raw as SettingsReply).settings)) {
      settingsData = raw as SettingsReply;
    } else if (Array.isArray(raw)) {
      settingsData = { ...(settingsData ?? {}), file: settingsData?.file, settings: raw as SettingDef[] };
    } else {
      settingsData = null;
      await loadYou(true);
    }
    delete settingDrafts[key];
    delete settingErrors[key];
    delete settingCaret[key];
    toast('✓ Saved.');
    render();
    return;
  }
  const message = String(res.body?.error ?? 'Could not save the setting.');
  if (isText) settingErrors[key] = message;
  else toast(message);
  render();
}

async function saveTextSetting(key: string): Promise<void> {
  justSaved = key;
  const x = settingByKey(key);
  if (!x || x.lockedBy) return;
  const input = root.querySelector<HTMLInputElement>(`[data-setting-text="${CSS.escape(key)}"]`);
  const value = input ? input.value : settingDraft(x);
  if (isTemplateSetting(x)) {
    const problem = templateProblem(x, value);
    if (problem) {
      settingErrors[key] = problem;
      render();
      return;
    }
  }
  if (value === settingCurrentText(x)) return;
  settingDrafts[key] = value;
  await saveSetting(key, value.trim() === '' ? null : value);
}

// ------------------------------------------------------------------ repository request

async function openReview(): Promise<void> {
  if (!repoChoice) return;
  const repo = repoChoice;
  const patch = repoPatch();
  sheet = { kind: 'review', repo };
  review = { loading: true, data: null, patch };
  render();
  const res = await api('POST', '/repo-preview', { repo, patch });
  if (sheet?.kind !== 'review') return;
  review =
    res.status === 200 && res.body
      ? { loading: false, data: res.body, patch }
      : { loading: false, data: null, patch, error: 'The preview did not reach the dashboard. Check that adlc-next dashboard still runs.' };
  render();
}

async function startRequest(): Promise<void> {
  if (starting || !repoChoice) return;
  const repo = repoChoice;
  const patch = repoPatch();
  starting = true;
  render();
  const res = await api('POST', '/repo-request', { repo, patch });
  starting = false;
  if (res.status === 200 && res.body?.ok) {
    repoDraft = {};
    sheet = null;
    review = null;
    const sessionId = res.body.sessionId ?? null;
    toast(String(res.body.message ?? 'Request started.'));
    reply = { ...reply, version: -1 };
    void refreshSnapshot();
    render();
    if (sessionId) await openSession(sessionId);
    return;
  }
  toast(String(res.body?.message ?? (res.body?.problems ?? []).join(' ') ?? 'ADLC did not start the request.'));
  render();
}

// ------------------------------------------------------------------ keyboard

async function activateSelected(): Promise<void> {
  if (!selected) return;
  await cardClick(selected);
}

function onKeydown(event: KeyboardEvent): void {
  const target = event.target as HTMLElement | null;
  const typing = !!target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.tagName === 'SELECT' || target.isContentEditable);
  if (cardMenuKey(event)) return;
  // The menu key or Shift+F10 on a focused card opens its menu.
  if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
    const card = target?.closest<HTMLElement>('.ct-card[data-card-id]');
    if (card) {
      event.preventDefault();
      openCardMenuFor(card);
      return;
    }
  }
  // While the review dialog is open, Tab stays inside it.
  if (event.key === 'Tab' && sheet?.kind === 'review') {
    const dialog = root.querySelector<HTMLElement>('.ct-sheet');
    const items = dialog
      ? [...dialog.querySelectorAll<HTMLElement>('button:not([disabled]), select, summary, [href], input, textarea')].filter((n) => n.offsetParent !== null)
      : [];
    if (dialog && items.length) {
      const first = items[0]!;
      const last = items[items.length - 1]!;
      if (!dialog.contains(document.activeElement)) {
        event.preventDefault();
        first.focus();
      } else if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    }
    return;
  }
  if (event.key === 'Enter' && target instanceof HTMLInputElement && target.dataset.input === 'rename-title') {
    event.preventDefault();
    void saveRename();
    return;
  }
  if (event.key === 'Enter' && target instanceof HTMLInputElement && target.dataset.settingText) {
    event.preventDefault();
    void saveTextSetting(target.dataset.settingText);
    return;
  }
  if (event.key === 'Escape') {
    if (target instanceof HTMLInputElement && target.dataset.settingText) {
      const key = target.dataset.settingText;
      delete settingDrafts[key];
      delete settingErrors[key];
      delete settingCaret[key];
      render();
      return;
    }
    if (resetArmed) {
      resetArmed = null;
      render();
      return;
    }
    if (sheet) closeSheet();
    else if (view === 'settings') {
      if (typing && target) {
        target.blur();
        return;
      }
      if (search) {
        search = '';
        render();
        return;
      }
      view = 'board';
      render();
    }
    return;
  }
  if (typing || event.metaKey || event.ctrlKey || event.altKey) return;
  const key = event.key;
  if (key === '/' && view !== 'settings') {
    event.preventDefault();
    const input = root.querySelector<HTMLInputElement>('.ct-search');
    if (input) input.focus();
    return;
  }
  if (view === 'settings' || sheet) return;
  if (key === 'j' || key === 'ArrowDown' || key === 'k' || key === 'ArrowUp') {
    if (!visibleIds.length) return;
    event.preventDefault();
    const at = selected ? visibleIds.indexOf(selected) : -1;
    const next = key === 'j' || key === 'ArrowDown' ? Math.min(visibleIds.length - 1, at + 1) : Math.max(0, at < 0 ? 0 : at - 1);
    selected = visibleIds[next] ?? null;
    render();
    return;
  }
  if (key === 'Enter' && selected) {
    event.preventDefault();
    void activateSelected();
    return;
  }
  if (/^[1-6]$/.test(key)) {
    // Same order as the columns: Needs you, Failed, Working, Done, Stopped, Abandoned.
    const order = ['needs', 'failed', 'working', 'done', 'stopped', 'abandoned'];
    const id = order[Number(key) - 1] as string;
    const models = allModels();
    const first = buildSections(models, { selected }).find((s) => s.id === id)?.models[0]?.id ?? null;
    if (first) {
      selected = first;
      render();
    }
  }
}
