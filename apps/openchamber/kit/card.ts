import states from './states.json' with { type: 'json' };
import { esc, icon } from './icon.ts';
import type { CardModel, StateId, Tone } from './types.ts';

type StatesFile = {
  order: StateId[];
  states: Record<StateId, { label: string; icon: string; tone: Tone }>;
  aux: Record<string, string>;
};

const STATES = states as StatesFile;

export function stateInfo(state: StateId): { label: string; icon: string; tone: Tone } {
  return STATES.states[state] ?? { label: state, icon: 'question-line', tone: 'muted' };
}

export function auxIcon(name: string): string {
  return STATES.aux[name] ?? '';
}

export function stateLabel(state: StateId): string {
  return stateInfo(state).label;
}

export function toneClass(tone: Tone): string {
  return `ct-t-${tone}`;
}

/**
 * One card, shared by every view: state icon and title, meta, the reason, live details,
 * child chats, link chips and the action row. Click handling lives in the controller:
 * anything with `data-act` is an action, the rest of the card follows the `card-click` setting.
 */
export function renderCard(model: CardModel, opts: { compact?: boolean; selected?: boolean; snooze?: boolean; showIcon?: boolean } = {}): string {
  const compact = !!opts.compact;
  // A view that does not manage snoozing passes snooze: false so no dead button is drawn.
  const showSnooze = opts.snooze !== false;
  // State-grouped columns already carry the state icon in the column header; only mixed-state groups ask for it on cards.
  const showIcon = opts.showIcon === true;
  const spin = model.state === 'working' ? ' ct-spin' : '';
  const parts: string[] = [];
  if (showIcon) parts.push(`<span class="ct-card-ico ${toneClass(model.tone)}">${icon(model.icon, spin)}</span>`);
  parts.push(`<span class="ct-card-title">${esc(model.title || 'Untitled chat')}</span>`);
  const archive = model.archive
    ? (() => {
        const label = model.archive.armed ? model.archive.deleteLabel : model.archive.label;
        return `<button type="button" class="ct-card-zz ct-zzbtn ct-archivebtn${model.archive.armed ? ' ct-delete-armed' : ''}" data-act="${esc(model.archive.act ?? 'archive-run')}" data-id="${esc(model.id)}" title="${esc(label)}" aria-label="${esc(label)}">${icon(model.archive.armed ? 'delete-bin-line' : 'archive-line')}</button>`;
      })()
    : null;
  const snooze = archive ?? (model.snoozed
    ? '<span class="ct-card-zz" title="Snoozed">' + icon('zzz-line') + '</span>'
    : showSnooze
      ? `<button type="button" class="ct-card-zz ct-zzbtn" data-act="snooze" data-id="${esc(model.id)}" title="Snooze" aria-label="Snooze ${esc(model.title)}">${icon('zzz-line')}</button>`
      : '');
  // A card whose only chip is Unread shows it in the title row: when the chat is read and the chip
  // goes, the card keeps its height. A card with other chips keeps Unread among them.
  const unreadOnlyChip = !!model.chips?.length && model.chips.every((chip) => chip.kind === 'unread');
  if (unreadOnlyChip) parts.push(`<span class="ct-chip ct-chip-unread ct-chip-top">${icon('sparkles')}<span>Unread</span></span>`);
  parts.push(snooze);
  const accent = model.metaIconColor ? `<span class="ct-card-accent" aria-hidden="true" style="background:${esc(model.metaIconColor)}"></span>` : '';
  let html = `<article class="ct-card${showIcon ? ' ct-card-has-ico' : ''}${opts.selected ? ' ct-selected' : ''}${model.snoozed ? ' ct-snoozed' : ''}${accent ? ' ct-card-accented' : ''}" data-card-id="${esc(model.id)}" tabindex="0" role="button" aria-label="${esc(model.title)}, ${esc(model.stateLabel ?? stateInfo(model.state).label)}">` + accent + `<div class="ct-card-top">${parts.join('')}</div>`;
  const metaIconStyle = model.metaIconColor ? ` style="color:${esc(model.metaIconColor)}"` : '';
  html += `<div class="ct-card-meta">${model.metaIcon ? `<span class="ct-card-meta-ico"${metaIconStyle}>${icon(model.metaIcon)}</span>` : ''}<span class="ct-card-meta-text">${esc(model.meta)}</span></div>`;
  if (model.reason !== undefined) html += `<div class="ct-card-reason ct-reason-${model.reasonTone}">${esc(model.reason)}</div>`;

  if (!compact && model.contextPct != null) {
    const pct = Math.max(0, Math.min(100, model.contextPct));
    const label = model.contextLabel === undefined ? 'context' : model.contextLabel;
    const labelHtml = label ? `<span class="ct-ctx-label">${esc(label)}</span>` : '';
    html += `<div class="ct-ctx">${labelHtml}<i><b style="width:${pct}%"></b></i><span class="ct-ctx-val">${esc(model.live ?? pct + '%')}</span></div>`;
  } else if (!compact && model.live) {
    html += `<div class="ct-ctx"><span class="ct-ctx-val">${esc(model.live)}</span></div>`;
  }
  if (!compact && model.warnings?.length) {
    for (const warning of model.warnings) html += `<div class="ct-warn">${icon('alert-line')}<span>${esc(warning)}</span></div>`;
  }
  if (!compact && model.children?.length) {
    html += `<div class="ct-kids">`;
    for (const child of model.children) {
      html += `<button type="button" class="ct-kid ${toneClass(child.tone)}" data-act="open-session" data-session="${esc(child.id)}" data-state="${esc(child.state)}">${icon(child.icon, child.state === 'working' ? 'ct-spin' : '')}<span class="ct-kid-label">${esc(child.label)}</span><span class="ct-kid-text">${esc(child.text)}</span></button>`;
    }
    html += `</div>`;
  }
  const chips: string[] = [];
  if (model.chips?.length && !unreadOnlyChip) {
    for (const chip of model.chips) {
      const ic = icon(chip.kind === 'change' ? 'git-pull-request-line' : chip.kind === 'unread' ? 'sparkles' : 'record-circle-line');
      if (chip.url) {
        chips.push(`<button type="button" class="ct-chip" data-act="open-url" data-url="${esc(chip.url)}" title="${esc(chip.title ?? chip.label)}">${ic}<span>${esc(chip.label)}</span></button>`);
      } else {
        chips.push(`<span class="ct-chip${chip.kind === 'unread' ? ' ct-chip-unread' : ''}">${ic}<span>${esc(chip.label)}</span></span>`);
      }
    }
  }
  const actions: string[] = [];
  if (model.actions?.length) {
    for (const action of model.actions) {
      const cls = action.icon
        ? (action.tone === 'destructive' ? 'ct-danger' : action.tone === 'primary' ? 'ct-primary' : action.tone === 'positive' ? 'ct-positive' : '')
        : (action.tone === 'destructive' ? 'ct-ghost ct-danger' : action.tone === 'primary' ? 'ct-primary' : action.tone === 'positive' ? 'ct-positive' : '');
      if (action.icon) {
        actions.push(
          `<button type="button" class="ct-btn ct-btn-sm ct-iconbtn ${cls}" data-act="${esc(action.act)}" data-id="${esc(model.id)}"${action.confirm ? ` data-confirm="${esc(action.confirm)}"` : ''} title="${esc(action.label)}" aria-label="${esc(action.label)}">${icon(action.icon)}</button>`,
        );
      } else {
        actions.push(
          `<button type="button" class="ct-btn ct-btn-sm ${cls}" data-act="${esc(action.act)}" data-id="${esc(model.id)}"${action.confirm ? ` data-confirm="${esc(action.confirm)}"` : ''}>${esc(action.label)}</button>`,
        );
      }
    }
  }
  if (model.mainAction) {
    const cls = model.mainAction.act === 'answer' ? 'ct-primary' : '';
    actions.push(
      `<button type="button" class="ct-btn ct-btn-sm ${cls}" data-act="${model.mainAction.act}" data-id="${esc(model.id)}">${esc(model.mainAction.label)}</button>`,
    );
  }
  const chipRow = chips.length ? `<span class="ct-card-chips">${chips.join('')}</span>` : '';
  if (actions.length || chipRow) html += `<div class="ct-card-actions">${actions.join('')}${chipRow}</div>`;
  html += `</article>`;
  return html;
}
