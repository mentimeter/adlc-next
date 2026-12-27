import type { BoardCounts } from './types.ts';

export const STATUS_LINE_MAX = 60;

type LineCounts = Partial<Pick<BoardCounts, 'needs' | 'failed' | 'working'>>;

/**
 * The one-line summary shared by the Work Status section and the panel header:
 * "2 need you · 1 failed · 3 working". No zeros. "All quiet" when nothing is active. At most 60 characters.
 */
export function statusLine(counts: LineCounts): string {
  const parts: string[] = [];
  const needs = counts.needs ?? 0;
  const failed = counts.failed ?? 0;
  const working = counts.working ?? 0;
  if (needs > 0) parts.push(`${needs} ${needs === 1 ? 'needs' : 'need'} you`);
  if (failed > 0) parts.push(`${failed} failed`);
  if (working > 0) parts.push(`${working} working`);
  if (!parts.length) return 'All quiet';
  while (parts.length > 1 && parts.join(' · ').length > STATUS_LINE_MAX) parts.pop();
  return parts.join(' · ').slice(0, STATUS_LINE_MAX);
}

/** The rail badge counts unsnoozed Needs you cards only. */
export function badgeCount(counts: Pick<BoardCounts, 'needs'>): number | null {
  return counts.needs > 0 ? counts.needs : null;
}
