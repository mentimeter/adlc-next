import { esc } from './icon.ts';
import type { FormField } from './types.ts';

export type FormValues = Record<string, string | number | boolean | string[]>;

function sameValue(a: unknown, b: unknown): boolean {
  if (Array.isArray(a)) return a.length === 1 && a[0] === b;
  return a === b;
}

/** A field shows only when every `when` condition holds for the current values. */
export function isFieldVisible(field: FormField, values: Record<string, unknown>): boolean {
  return (field.when ?? []).every((cond) => {
    const ok = sameValue(values[cond.key], cond.value);
    return cond.op === 'eq' ? ok : !ok;
  });
}

function hasOptions(field: FormField): boolean {
  return Array.isArray(field.options) && field.options.length > 0;
}

/**
 * Draws a question form (the fields OpenChamber sends with `question-asked`).
 * Every control carries `data-field="<key>"` so `readFormValues` can read it back.
 */
export function renderForm(fields: FormField[], values: Record<string, unknown> = {}): string {
  return `<div class="ct-form-list">${fields.map((field) => renderField(field, values)).join('')}</div>`;
}

function renderField(field: FormField, values: Record<string, unknown>): string {
  const id = `ct-f-${esc(field.key)}`;
  const visible = isFieldVisible(field, values);
  const req = field.required ? '<span class="ct-req" aria-hidden="true">*</span>' : '';
  const desc = field.description ? `<div class="ct-field-desc">${esc(field.description)}</div>` : '';
  const current = values[field.key];
  let control = '';

  if (field.type === 'external') {
    control = `<div class="ct-field-note">Opens outside this card. Use the chat if you need to open it.</div>`;
  } else if (field.type === 'boolean') {
    control = `<label class="ct-check"><input type="checkbox" data-field="${esc(field.key)}" data-type="boolean" ${current === true ? 'checked' : ''}><span>Yes</span></label>`;
  } else if (hasOptions(field) && field.type === 'multiselect') {
    const chosen = Array.isArray(current) ? current.map(String) : [];
    control =
      `<div class="ct-choices" role="group" aria-label="${esc(field.title)}">` +
      field.options!
        .map(
          (o) =>
            `<label class="ct-choice"><input type="checkbox" data-field="${esc(field.key)}" data-type="multiselect" value="${esc(o.value)}" ${chosen.includes(o.value) ? 'checked' : ''}><span>${esc(o.label)}</span></label>`,
        )
        .join('') +
      `</div>` +
      (field.custom
        ? `<input class="ct-input" type="text" data-custom="${esc(field.key)}" placeholder="Other…" aria-label="Other answer for ${esc(field.title)}">`
        : '');
  } else if (hasOptions(field)) {
    const chosen = typeof current === 'string' ? current : '';
    control =
      `<div class="ct-choices" role="radiogroup" aria-label="${esc(field.title)}">` +
      field
        .options!.map(
          (o, i) =>
            `<label class="ct-choice"><input type="radio" name="${id}" data-field="${esc(field.key)}" data-type="choice" value="${esc(o.value)}" ${chosen === o.value ? 'checked' : ''}><span>${esc(o.label)}</span></label>`,
        )
        .join('') +
      `</div>`;
  } else if (field.type === 'number' || field.type === 'integer') {
    const step = field.type === 'integer' ? '1' : 'any';
    control = `<input class="ct-input" id="${id}" type="number" step="${step}" data-field="${esc(field.key)}" data-type="${field.type}" value="${current != null ? esc(current) : ''}">`;
  } else {
    control = `<input class="ct-input" id="${id}" type="text" data-field="${esc(field.key)}" data-type="string" value="${current != null ? esc(current) : ''}">`;
  }

  return `<div class="ct-field${visible ? '' : ' ct-hidden'}" data-when-field="${esc(field.key)}" ${visible ? '' : 'hidden'}>
  <label class="ct-field-title" for="${id}">${esc(field.title)}${req}</label>
  ${desc}
  ${control}
</div>`;
}

/** Shows or hides `when`-dependent fields as values change. */
export function syncFormVisibility(root: ParentNode, fields: FormField[]): void {
  const values = readFormValues(fields, root).values;
  for (const field of fields) {
    if (!field.when || !field.when.length) continue;
    const el = root.querySelector<HTMLElement>(`[data-when-field="${CSS.escape(field.key)}"]`);
    if (!el) continue;
    const show = isFieldVisible(field, values);
    el.hidden = !show;
    el.classList.toggle('ct-hidden', !show);
  }
}

/**
 * Reads the answers from the drawn form. Only visible fields count; required ones are checked.
 * A form reply carries string, number, boolean or string[] values, keyed by field key.
 */
export function readFormValues(
  fields: FormField[],
  root: ParentNode,
): { values: FormValues; missing: string[]; problem: string | null } {
  const els = [...root.querySelectorAll<HTMLInputElement>('[data-field]')];
  const raw: Record<string, unknown> = {};
  for (const el of els) {
    const key = el.dataset.field as string;
    const type = el.dataset.type;
    if (type === 'choice') {
      if (el.checked) raw[key] = el.value;
      continue;
    }
    if (type === 'multiselect') {
      const list = Array.isArray(raw[key]) ? (raw[key] as string[]) : [];
      if (el.checked) list.push(el.value);
      raw[key] = list;
      continue;
    }
    if (type === 'boolean') {
      raw[key] = el.checked;
      continue;
    }
    raw[key] = el.value;
  }
  // Custom multiselect text becomes another value in the list.
  for (const el of root.querySelectorAll<HTMLInputElement>('[data-custom]')) {
    const key = el.dataset.custom as string;
    const text = el.value.trim();
    if (!text) continue;
    const list = Array.isArray(raw[key]) ? (raw[key] as string[]) : [];
    list.push(text);
    raw[key] = list;
  }

  const values: FormValues = {};
  const missing: string[] = [];
  let problem: string | null = null;
  for (const field of fields) {
    if (field.type === 'external') continue;
    if (!isFieldVisible(field, raw)) continue;
    const v = raw[field.key];
    if (field.type === 'boolean') {
      values[field.key] = v === true;
      continue;
    }
    if (field.type === 'multiselect') {
      const list = Array.isArray(v) ? (v as string[]) : [];
      if (field.required && !list.length) missing.push(field.title);
      if (list.length) values[field.key] = list;
      continue;
    }
    const text = typeof v === 'string' ? v.trim() : '';
    if (!text) {
      if (field.required) missing.push(field.title);
      continue;
    }
    if (field.type === 'number' || field.type === 'integer') {
      const n = Number(text);
      if (!Number.isFinite(n) || (field.type === 'integer' && !Number.isInteger(n))) {
        problem = `${field.title} must be ${field.type === 'integer' ? 'a whole number' : 'a number'}.`;
        continue;
      }
      values[field.key] = n;
      continue;
    }
    values[field.key] = text;
  }
  return { values, missing, problem };
}
