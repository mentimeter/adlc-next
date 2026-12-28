// Draws ADLC board cards itself: the card menu button, the bottom row and the pull request row.
import { toneClass } from '../../kit/card.ts';
import { sectionTitle } from '../../kit/columns.ts';
import type { Section } from '../../kit/columns.ts';
import { esc, icon } from '../../kit/icon.ts';
import type { BoardCardModel } from './model.ts';

export type CardViewOptions = {
  selected?: boolean;
  compact?: boolean;
  showIcon?: boolean;
};

function bottomRow(model: BoardCardModel): string {
  const bottom = model.bottom;
  if (bottom.kind === 'chat') {
    const time = bottom.time
      ? `<span class="adlc-sep"> · </span><span class="${bottom.timeTone === 'amber' ? 'adlc-time adlc-time-amber' : 'adlc-time'}">${esc(bottom.time)}</span>`
      : '';
    const label = `${bottom.label}${bottom.time ? ` · ${bottom.time}` : ''}`;
    return `<div class="adlc-card-bottom adlc-chat-bottom" title="${esc(label)}"><span class="adlc-chat-ico">${icon(bottom.icon)}</span><span class="adlc-bottom-text"><span class="adlc-phase">${esc(bottom.label)}</span>${time}</span></div>`;
  }
  const rail = bottom.rail;
  const segments = rail.segments
    .map((segment) => `<i class="adlc-seg adlc-seg-${segment.state} ${toneClass(segment.tone)}" data-phase="${esc(segment.phase)}"></i>`)
    .join('');
  const needsIcon = bottom.icon ? `<span class="adlc-needs-ico">${icon(bottom.icon)}</span>` : '';
  const railLabel = rail.segments.map((segment) => `${segment.label} ${segment.state}`).join(', ');
  const time = bottom.time
    ? `<span class="adlc-sep"> · </span><span class="${bottom.timeTone === 'amber' ? 'adlc-time adlc-time-amber' : 'adlc-time'}">${esc(bottom.time)}</span>`
    : '';
  return `<div class="adlc-card-bottom adlc-run-bottom">${needsIcon}<span class="adlc-rail ${toneClass(rail.tone)}" role="img" aria-label="${esc(railLabel)}">${segments}</span><span class="adlc-bottom-text"><span class="adlc-phase">${esc(bottom.phase)}</span>${time}</span></div>`;
}

function prRow(model: BoardCardModel): string {
  const chip = model.prChip;
  if (!chip) return '';
  return `<div class="adlc-card-row2 adlc-pr-row"><a class="ct-chip" href="${esc(chip.url)}" data-act="open-url" data-url="${esc(chip.url)}" title="${esc(chip.label)}">${icon('git-pull-request-line')}<span>${esc(chip.label)}</span></a></div>`;
}

/** One card: state icon (when asked), title and menu button, meta, reason, bottom row and PR row. */
export function renderCardView(model: BoardCardModel, options: CardViewOptions = {}): string {
  const spin = model.state === 'working' ? ' ct-spin' : '';
  const showIcon = options.showIcon === true;
  const unread = model.chips?.find((chip) => chip.kind === 'unread');
  // Unread is a dot before the title, so a narrow card keeps its title readable.
  const unreadHtml = unread ? `<span class="ct-unread-dot" role="img" title="${esc(unread.label)}" aria-label="${esc(unread.label)}"></span>` : '';
  const stateIcon = showIcon ? `<span class="ct-card-ico ${toneClass(model.tone)}">${icon(model.icon, spin)}</span>` : '';
  const menuButton = `<button type="button" class="adlc-card-menu" data-act="card-menu" data-id="${esc(model.id)}" title="Card actions" aria-label="Card actions" aria-haspopup="menu">⋯</button>`;
  const metaIconStyle = model.metaIconColor ? ` style="color:${esc(model.metaIconColor)}"` : '';
  const metaIcon = model.metaIcon ? `<span class="ct-card-meta-ico"${metaIconStyle}>${icon(model.metaIcon)}</span>` : '';
  const className = [
    'ct-card',
    'adlc-card',
    `adlc-card-${model.state}`,
    model.state === 'needs' ? 'ct-card-needs' : '',
    showIcon ? 'ct-card-has-ico' : '',
    options.selected ? 'ct-selected' : '',
    options.compact ? 'adlc-compact' : '',
  ]
    .filter(Boolean)
    .join(' ');
  return `<article class="${className}" data-card-id="${esc(model.id)}" tabindex="0" role="button" aria-label="${esc(model.title || 'Untitled chat')}, ${esc(model.stateLabel ?? model.state)}">` +
    `<div class="ct-card-top">${stateIcon}${unreadHtml}<span class="ct-card-title">${esc(model.title || 'Untitled chat')}</span>${menuButton}</div>` +
    `<div class="ct-card-meta">${metaIcon}<span class="ct-card-meta-text">${esc(model.meta)}</span></div>` +
    `<div class="ct-card-reason ct-reason-${model.reasonTone}">${esc(model.reason)}</div>` +
    bottomRow(model) +
    prRow(model) +
    `</article>`;
}

/** List view: one section after another, with the same cards as the board. */
export function renderCardList(sections: Section[], options: { selected?: string | null } = {}): string {
  return (
    `<div class="ct-list">` +
    sections
      .map((section) => {
        const rows = section.models
          .map((model) =>
            renderCardView(model as BoardCardModel, {
              compact: true,
              selected: options.selected === model.id,
              showIcon: section.cardIcon === true,
            }),
          )
          .join('');
        const foot = section.footer ? `<div class="ct-col-foot">${esc(section.footer)}</div>` : '';
        return `<section class="ct-list-sec" data-col="${esc(section.id)}">${sectionTitle(section, section.models.length)}${rows}${foot}</section>`;
      })
      .join('') +
    `</div>`
  );
}
