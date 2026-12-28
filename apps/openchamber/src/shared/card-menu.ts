// The card menu: a right-click, a long press or the menu key on a card opens it.
export type CardMenuAct = 'export-json' | 'copy-session-id';

/** A long press of this length on a touch screen opens the menu. */
export const LONG_PRESS_MS = 500;
/** A finger that moves farther than this scrolls the board instead. */
export const LONG_PRESS_SLOP_PX = 8;
/** The menu keeps this gap from the edges of the window. */
const EDGE_GAP_PX = 8;

// Remixicon download-line and file-copy-line, drawn like kit icons. The kit icon set does not have them.
const MENU_ICONS: Record<CardMenuAct, string> = {
  'export-json': 'M3 19H21V21H3V19ZM13 13.1716L19.0711 7.1005L20.4853 8.51472L12 17L3.51472 8.51472L4.92893 7.1005L11 13.1716V2H13V13.1716Z',
  'copy-session-id':
    'M6.9998 6V3C6.9998 2.44772 7.44752 2 7.9998 2H19.9998C20.5521 2 20.9998 2.44772 20.9998 3V17C20.9998 17.5523 20.5521 18 19.9998 18H16.9998V20.9991C16.9998 21.5519 16.5499 22 15.993 22H4.00666C3.45059 22 3 21.5554 3 20.9991L3.0026 7.00087C3.0027 6.44811 3.45264 6 4.00942 6H6.9998ZM5.00242 8L5.00019 20H14.9998V8H5.00242ZM8.9998 6H16.9998V16H18.9998V4H8.9998V6Z',
};

const MENU_ITEMS: Array<{ act: CardMenuAct; label: string }> = [
  { act: 'export-json', label: 'Export JSON' },
  { act: 'copy-session-id', label: 'Copy session ID' },
];

/** The chat that the menu acts on: a chat card's own chat, or the run's own chat. Empty when there is none. */
export function cardMenuSession(cardId: string, run?: { session?: { open?: string | null } | null } | null): string {
  if (cardId.startsWith('chat:')) return cardId.slice(5);
  return run?.session?.open ?? '';
}

const SVG_NS = 'http://www.w3.org/2000/svg';

/** The menu for one card, built from DOM nodes so no text goes through HTML. Without a chat, the items show but do nothing. */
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
    button.className = 'adlc-cmenu-item';
    button.setAttribute('role', 'menuitem');
    button.tabIndex = -1;
    button.dataset.menuAct = item.act;
    if (!sessionId) {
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
