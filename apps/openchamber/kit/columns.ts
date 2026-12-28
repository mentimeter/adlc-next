import { esc, icon } from './icon.ts';
import { renderCard, stateInfo, toneClass } from './card.ts';
import type { CardModel, StateId, Tone } from './types.ts';

export type Section = {
  id: string;
  title: string;
  tone?: Tone;
  icon?: string;
  models: CardModel[];
  /** A line under the cards (or in place of them), for example the Quiet note. */
  footer?: string;
  selected?: string | null;
  /** false hides the snooze control (a view that does not offer snoozing). Default true. */
  snooze?: boolean;
  /** true shows each card's state icon (for sections that mix states, such as link groups). Default false. */
  cardIcon?: boolean;
  /** Buttons that act on every card of the section, at the far right of its header, shown on hover. */
  bulk?: Array<{ act: string; label: string; icon: string; confirm?: string; armed?: boolean }>;
};

/** The count of a section, and its bulk buttons when it has any. */
export function sectionCount(section: Section, count: number): string {
  const buttons = count > 0
    ? (section.bulk ?? []).map(
        (b) =>
          `<button type="button" class="ct-col-bulk${b.armed ? ' ct-delete-armed' : ''}" data-act="${esc(b.act)}" data-id="${esc(section.id)}"${b.confirm ? ` data-confirm="${esc(b.confirm)}"` : ''} title="${esc(b.label)}" aria-label="${esc(b.label)}">${icon(b.icon)}</button>`,
      )
    : [];
  return `<span class="ct-col-count">${count}</span>${buttons.length ? `<span class="ct-col-bulks">${buttons.join('')}</span>` : ''}`;
}

export function sectionTitle(section: Section, count: number): string {
  const tone = section.tone ? toneClass(section.tone) : 'ct-t-muted';
  const spin = section.id === 'working' && count > 0 ? ' ct-spin' : '';
  return `<h3 class="ct-col-title"><span class="ct-col-ico ${tone}">${section.icon ? icon(section.icon, spin) : ''}</span><span class="ct-col-name">${esc(section.title)}</span>${sectionCount(section, count)}</h3>`;
}

/** Desktop board: every section side by side. */
export function renderColumns(sections: Section[]): string {
  return (
    `<div class="ct-cols" role="list">` +
    sections
      .map((section) => {
        const count = section.models.length;
        const cards = section.models.map((m) => renderCard(m, { selected: section.selected === m.id, snooze: section.snooze !== false, showIcon: section.cardIcon === true })).join('');
        const foot = section.footer ? `<div class="ct-col-foot">${esc(section.footer)}</div>` : '';
        return `<section class="ct-col" data-col="${esc(section.id)}" role="listitem">${sectionTitle(section, count)}<div class="ct-col-body">${cards}</div>${foot}</section>`;
      })
      .join('') +
    `</div>`
  );
}

/** Desktop list: one section after another. */
export function renderList(sections: Section[]): string {
  return (
    `<div class="ct-list">` +
    sections
      .map((section) => {
        const count = section.models.length;
        const rows = section.models.map((m) => renderCard(m, { compact: true, selected: section.selected === m.id, snooze: section.snooze !== false, showIcon: section.cardIcon === true })).join('');
        const foot = section.footer ? `<div class="ct-col-foot">${esc(section.footer)}</div>` : '';
        return `<section class="ct-list-sec" data-col="${esc(section.id)}">${sectionTitle(section, count)}${rows}${foot}</section>`;
      })
      .join('') +
    `</div>`
  );
}

/** The phone queue: Needs you, then Failed, then Your turn. */
export function renderNextUp(sections: Section[]): string {
  const shown = sections.filter((s) => s.models.length > 0);
  if (!shown.length) return `<div class="ct-nextup ct-empty">Nothing needs you right now.</div>`;
  return (
    `<div class="ct-nextup">` +
    shown
      .map((section) => {
        const cards = section.models.map((m) => renderCard(m, { compact: true, selected: section.selected === m.id, snooze: section.snooze !== false, showIcon: section.cardIcon === true })).join('');
        return `<section class="ct-next-sec" data-col="${esc(section.id)}">${sectionTitle(section, section.models.length)}${cards}</section>`;
      })
      .join('') +
    `</div>`
  );
}

/** Phone board: one column per screen, column names and counts as tabs at the top. */
export function renderPhoneColumns(sections: Section[], active: string, selected: string | null = null): string {
  const current = sections.find((s) => s.id === active) ?? sections[0];
  const tabs = sections
    .map((s) => {
      const on = current && s.id === current.id;
      const tone = s.tone ? toneClass(s.tone) : 'ct-t-muted';
      return `<button type="button" class="ct-ptab${on ? ' ct-ptab-on' : ''}" role="tab" aria-selected="${on ? 'true' : 'false'}" data-act="phone-tab" data-tab="${esc(s.id)}"><span class="${tone}">${s.icon ? icon(s.icon) : ''}</span><span>${esc(s.title)}</span><span class="ct-ptab-count">${s.models.length}</span></button>`;
    })
    .join('');
  if (!current) return `<div class="ct-phone-cols"><div class="ct-ptabs" role="tablist">${tabs}</div></div>`;
  const cards = current.models.length
    ? current.models.map((m) => renderCard(m, { selected: selected === m.id, snooze: current.snooze !== false, showIcon: current.cardIcon === true })).join('')
    : '<div class="ct-empty">Nothing here.</div>';
  const foot = current.footer ? `<div class="ct-col-foot">${esc(current.footer)}</div>` : '';
  return `<div class="ct-phone-cols"><div class="ct-ptabs" role="tablist" aria-label="Columns">${tabs}</div><section class="ct-phone-col" data-col="${esc(current.id)}" role="tabpanel">${cards}${foot}</section></div>`;
}

/** The plain state of one chat, used in the card's details sheet. */
export function stateChip(state: StateId): string {
  const info = stateInfo(state);
  return `<span class="ct-statechip ${toneClass(info.tone)}">${icon(info.icon)}${esc(info.label)}</span>`;
}
