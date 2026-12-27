import { ICON_PATHS } from './icons.ts';

export function esc(value: unknown): string {
  return String(value ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c] as string));
}

/** A Remixicon glyph bundled in kit/icons. Unknown names render nothing. */
export function icon(name: string, className = ''): string {
  const path = ICON_PATHS[name];
  if (!path) return '';
  return `<svg class="ct-i${className ? ' ' + className : ''}" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">${path}</svg>`;
}

export function hasIcon(name: string): boolean {
  return Object.prototype.hasOwnProperty.call(ICON_PATHS, name);
}
