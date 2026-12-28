// The card menu: a right-click, a long press or the menu key on a card opens it.
export type CardMenuAct = 'rename' | 'export-json' | 'copy-session-id' | 'archive' | 'delete';

/** A long press of this length on a touch screen opens the menu. */
export const LONG_PRESS_MS = 500;
/** A finger that moves farther than this scrolls the board instead. */
export const LONG_PRESS_SLOP_PX = 8;
/** The menu keeps this gap from the edges of the window. */
const EDGE_GAP_PX = 8;

// Remixicon pencil-ai-line, download-line, file-copy-line, archive-line and delete-bin-line, drawn like kit icons.
const MENU_ICONS: Record<CardMenuAct, string> = {
  rename:
    'M16.4356 3.21188C16.8261 2.82185 17.4592 2.82157 17.8496 3.21188L20.6777 6.04099C21.0681 6.43152 21.0682 7.06457 20.6777 7.45505L7.2422 20.8896H3.00001V16.6475L16.4356 3.21188ZM5.00001 17.4756V18.8896H6.41407L15.7276 9.57615L14.3135 8.16208L5.00001 17.4756ZM4.5293 1.3193C4.70583 0.893505 5.29418 0.893508 5.47071 1.3193L5.72364 1.93063C6.15555 2.97342 6.96155 3.80613 7.97462 4.2568L8.69239 4.57614C9.10267 4.75896 9.10262 5.35616 8.69239 5.53903L7.93263 5.87692C6.94497 6.3162 6.15339 7.11943 5.71387 8.1279L5.4668 8.69334C5.28636 9.10747 4.71366 9.10747 4.53321 8.69334L4.28614 8.1279C3.84661 7.11943 3.05506 6.3162 2.06739 5.87692L1.30762 5.53903C0.897483 5.35617 0.897435 4.75896 1.30762 4.57614L2.0254 4.2568C3.03845 3.80614 3.84446 2.97344 4.27637 1.93063L4.5293 1.3193ZM15.7276 6.74802L17.1426 8.16208L18.5567 6.74802L17.1426 5.33395L15.7276 6.74802Z',
  'export-json': 'M3 19H21V21H3V19ZM13 13.1716L19.0711 7.1005L20.4853 8.51472L12 17L3.51472 8.51472L4.92893 7.1005L11 13.1716V2H13V13.1716Z',
  'copy-session-id':
    'M6.9998 6V3C6.9998 2.44772 7.44752 2 7.9998 2H19.9998C20.5521 2 20.9998 2.44772 20.9998 3V17C20.9998 17.5523 20.5521 18 19.9998 18H16.9998V20.9991C16.9998 21.5519 16.5499 22 15.993 22H4.00666C3.45059 22 3 21.5554 3 20.9991L3.0026 7.00087C3.0027 6.44811 3.45264 6 4.00942 6H6.9998ZM5.00242 8L5.00019 20H14.9998V8H5.00242ZM8.9998 6H16.9998V16H18.9998V4H8.9998V6Z',
  archive:
    'M3 10H2V4.00293C2 3.44903 2.45531 3 2.9918 3H21.0082C21.556 3 22 3.43788 22 4.00293V10H21V20.0015C21 20.553 20.5551 21 20.0066 21H3.9934C3.44476 21 3 20.5525 3 20.0015V10ZM19 10H5V19H19V10ZM4 5V8H20V5H4ZM9 12H15V14H9V12Z',
  delete:
    'M17 6H22V8H20V21C20 21.5523 19.5523 22 19 22H5C4.44772 22 4 21.5523 4 21V8H2V6H7V3C7 2.44772 7.44772 2 8 2H16C16.5523 2 17 2.44772 17 3V6ZM18 8H6V20H18V8ZM9 11H11V17H9V11ZM13 11H15V17H13V11ZM9 4V6H15V4H9Z',
};

const MENU_ITEMS: Array<{ act: CardMenuAct; label: string; needsChat?: boolean; danger?: boolean }> = [
  { act: 'rename', label: 'Rename', needsChat: true },
  { act: 'export-json', label: 'Export JSON', needsChat: true },
  { act: 'copy-session-id', label: 'Copy session ID', needsChat: true },
  { act: 'archive', label: 'Archive' },
  { act: 'delete', label: 'Delete', danger: true },
];

/** The chat that the menu acts on: a chat card's own chat, or the run's own chat. Empty when there is none. */
export function cardMenuSession(cardId: string, run?: { session?: { open?: string | null } | null } | null): string {
  if (cardId.startsWith('chat:')) return cardId.slice(5);
  return run?.session?.open ?? '';
}

const SVG_NS = 'http://www.w3.org/2000/svg';

/** The menu for one card, built from DOM nodes so no text goes through HTML. Without a chat, the chat items show but do nothing. */
export function buildCardMenu(doc: Document, cardId: string, sessionId: string): HTMLElement {
  const menu = doc.createElement('div');
  menu.className = 'adlc-cmenu';
  menu.setAttribute('role', 'menu');
  menu.setAttribute('aria-label', 'Card actions');
  menu.dataset.cardId = cardId;
  menu.dataset.session = sessionId;
  for (const item of MENU_ITEMS) {
    const button = doc.createElement('button');
    button.type = 'button';
    button.className = item.danger ? 'adlc-cmenu-item adlc-cmenu-danger' : 'adlc-cmenu-item';
    button.setAttribute('role', 'menuitem');
    button.tabIndex = -1;
    button.dataset.menuAct = item.act;
    if (!sessionId && item.needsChat) {
      button.setAttribute('aria-disabled', 'true');
      button.title = 'No chat for this run';
    }
    const svg = doc.createElementNS(SVG_NS, 'svg');
    svg.setAttribute('class', 'ct-i');
    svg.setAttribute('viewBox', '0 0 24 24');
    svg.setAttribute('fill', 'currentColor');
    svg.setAttribute('aria-hidden', 'true');
    const path = doc.createElementNS(SVG_NS, 'path');
    path.setAttribute('d', MENU_ICONS[item.act]);
    svg.appendChild(path);
    const label = doc.createElement('span');
    label.textContent = item.label;
    button.append(svg, label);
    menu.appendChild(button);
  }
  return menu;
}

/** Where the menu goes: at the pointer, moved back inside the window when it would cross an edge. */
export function menuPlacement(
  x: number,
  y: number,
  menu: { width: number; height: number },
  view: { width: number; height: number },
): { left: number; top: number } {
  const maxLeft = Math.max(EDGE_GAP_PX, view.width - menu.width - EDGE_GAP_PX);
  const maxTop = Math.max(EDGE_GAP_PX, view.height - menu.height - EDGE_GAP_PX);
  return {
    left: Math.min(Math.max(EDGE_GAP_PX, x), maxLeft),
    top: Math.min(Math.max(EDGE_GAP_PX, y), maxTop),
  };
}

/** The item that an arrow, Home or End key moves to. Null for any other key. */
export function menuIndexAfter(key: string, current: number, count: number): number | null {
  if (count <= 0) return null;
  if (key === 'ArrowDown') return current < 0 ? 0 : (current + 1) % count;
  if (key === 'ArrowUp') return current < 0 ? count - 1 : (current - 1 + count) % count;
  if (key === 'Home') return 0;
  if (key === 'End') return count - 1;
  return null;
}

/** True when a touch moved far enough to be a scroll, not a long press. */
export function touchMoved(dx: number, dy: number): boolean {
  return Math.hypot(dx, dy) > LONG_PRESS_SLOP_PX;
}
