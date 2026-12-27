import type { SnoozeEntry } from './types.ts';

/** Instance storage key (follows the person on every device). */
export const SNOOZE_STORAGE_KEY = 'snooze:v1';

export type SnoozeChoice = { id: '1h' | 'evening' | 'tomorrow' | 'changes'; label: string; until: number | null };

/** The four snooze choices, shared by both extensions. */
export function snoozeChoices(now: number): SnoozeChoice[] {
  const evening = new Date(now);
  evening.setHours(18, 0, 0, 0);
  // From 17:00 on, "This evening" becomes three hours from now so it is still ahead.
  const eveningAt = new Date(now).getHours() < 17 ? evening.getTime() : now + 3 * 3600000;
  const tomorrow = new Date(now);
  tomorrow.setHours(9, 0, 0, 0);
  if (tomorrow.getTime() <= now) tomorrow.setDate(tomorrow.getDate() + 1);
  return [
    { id: '1h', label: '1 hour', until: now + 3600000 },
    { id: 'evening', label: 'This evening', until: eveningAt },
    { id: 'tomorrow', label: 'Tomorrow 9:00', until: tomorrow.getTime() },
    { id: 'changes', label: 'Until it changes', until: null },
  ];
}

export function makeSnoozeEntry(until: number | null, baseline: string, now: number): SnoozeEntry {
  return { until, createdAt: now, baseline };
}

/** Drops timed snoozes that are already over. */
export function cleanSnoozes(map: Record<string, SnoozeEntry>, now: number): Record<string, SnoozeEntry> {
  const out: Record<string, SnoozeEntry> = {};
  for (const [id, entry] of Object.entries(map || {})) {
    if (!entry || typeof entry.createdAt !== 'number' || typeof entry.baseline !== 'string') continue;
    if (entry.until !== null && now >= entry.until) continue;
    out[id] = entry;
  }
  return out;
}

export function snoozeLabel(until: number | null, now: number): string {
  if (until === null) return 'Snoozed until it changes';
  const minutes = Math.max(1, Math.round((until - now) / 60000));
  if (minutes < 60) return `Snoozed for ${minutes}m`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `Snoozed for ${hours}h`;
  return `Snoozed until ${new Date(until).toLocaleString([], { weekday: 'short', hour: '2-digit', minute: '2-digit' })}`;
}
