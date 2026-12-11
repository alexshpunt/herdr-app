// Sparse editor state. The host resolves all effective values, including inheritance.

export const CATEGORIES = ["interface", "chat", "activity", "terminal", "code"];
export const CATEGORY = {
  interface: { name: "Interface", where: "Sidebar, tabs, pane headers, Settings", children: "Chat and Activity" },
  chat: { name: "Chat", where: "Messages, Markdown and the composer", parent: "interface" },
  activity: { name: "Activity", where: "Activity rows, notes and tool output text", parent: "interface" },
  terminal: { name: "Terminal", where: "The terminal grid", children: "Code" },
  code: { name: "Code", where: "Inline and fenced code, tool names, shell output", parent: "terminal" },
};

export const FIELD = Object.fromEntries([["family", "font"], ["size", "size"], ["line_height", "line height"]]);
const ROOT = {
  interface: { family: "ui_font", size: "ui_font_size" },
  terminal: Object.fromEntries([
    ["family", "font"], ["size", "font_size"], ["line_height", "terminal_line_height"],
    ["weight", "font_weight"], ["bold_weight", "font_weight_bold"], ["cell_width", "terminal_cell_width"],
  ]),
};

export function ownFields(preferences, category) {
  const keys = ROOT[category];
  if (!keys) return preferences.typography?.[category] ?? {};
  return Object.fromEntries(Object.entries(keys).filter(([, key]) => Object.hasOwn(preferences, key))
    .map(([field, key]) => [field, preferences[key]]));
}

export function withField(preferences, category, field, value) {
  const next = { ...preferences };
  const key = ROOT[category]?.[field];
  if (key) {
    if (value === undefined) delete next[key];
    else next[key] = value;
    return next;
  }
  const overrides = { ...preferences.typography };
  const fields = { ...overrides[category] };
  if (value === undefined) delete fields[field];
  else fields[field] = value;
  if (Object.keys(fields).length) overrides[category] = fields;
  else delete overrides[category];
  if (Object.keys(overrides).length) next.typography = overrides;
  else delete next.typography;
  return next;
}

export function withoutCategory(preferences, category) {
  return Object.keys(ownFields(preferences, category))
    .reduce((next, field) => withField(next, category, field, undefined), preferences);
}

export function countChanges(a, b) {
  let count = 0;
  for (const cat of CATEGORIES) {
    const left = ownFields(a, cat);
    const right = ownFields(b, cat);
    for (const key of new Set([...Object.keys(left), ...Object.keys(right)])) {
      if (left[key] !== right[key]) count++;
    }
  }
  return count;
}

export function effective(snapshot, category, field) {
  const entry = snapshot.categories[category];
  if (field === "family") return entry.requestedFamily;
  if (field === "size") return entry.size;
  return category === "terminal" ? snapshot.terminalGrid.lineFactor : entry.lineHeight;
}

export function formatField(field, value, unit) {
  if (field === "family") return value;
  if (field === "line_height") return value.toFixed(2);
  return `${Number(value.toFixed(2))} ${unit === "pt" ? "pt" : "px"}`;
}

export function sizeStep(snapshot, draft, category, direction, limits) {
  const { size, sizeUnit, editSizeUnit } = snapshot.categories[category];
  const own = ownFields(draft, category).size;
  // Inheritance can cross units, e.g. Chat following Interface on Linux. Use
  // the host's converted DIP value when the edit and inherited units differ.
  const current = own ?? (sizeUnit === editSizeUnit ? size : snapshot.categories[category].sizeDip);
  return stepValue(current, 0.5 * direction, limits);
}

export function stepValue(current, delta, [min, max]) {
  // Older preferences can be outside today's edit range. An inward step takes
  // the value to the nearest supported bound; an outward step does nothing.
  const next = Math.min(max, Math.max(min, Math.round((current + delta) * 100) / 100));
  return (delta < 0 ? next < current : next > current) ? next : undefined;
}

export class FontDraft {
  constructor(initial) {
    this.before = this.draft = initial.preferences;
    this.committed = initial;
    this.hoverPreview = null;
    this.limits = initial.limits;
    this.past = [];
    this.future = [];
    this.generation = 0;
    this.hoverGeneration = 0;
    this.validated = this.draft;
    this.error = null;
  }

  get preview() { return this.hoverPreview ?? this.committed; }
  get changes() { return countChanges(this.before, this.draft); }
  get canApply() { return this.changes > 0 && this.validated === this.draft; }

  commit(next, label) {
    if (!countChanges(this.draft, next)) return false;
    this.past.push({ draft: this.draft, label });
    this.future = [];
    this.draft = next;
    return true;
  }

  move(redo) {
    const from = redo ? this.future : this.past;
    const to = redo ? this.past : this.future;
    const entry = from.pop();
    if (!entry) return null;
    to.push({ draft: this.draft, label: entry.label });
    this.draft = entry.draft;
    return entry.label;
  }

  // A hover may hide the specimen, but must never cancel validation of the draft.
  async resolve(request, candidate = this.draft) {
    if (candidate !== this.draft) {
      const id = ++this.hoverGeneration;
      try {
        const result = await request({ action: "preview", draft: candidate });
        if (id !== this.hoverGeneration) return false;
        this.hoverPreview = result;
      } catch {
        if (id !== this.hoverGeneration) return false;
        this.hoverPreview = null;
      }
      return true;
    }

    const id = ++this.generation;
    this.clearPreview();
    this.error = null;
    try {
      const result = await request({ action: "preview", draft: candidate });
      if (id !== this.generation) return false;
      this.committed = result;
      this.validated = candidate;
    } catch (error) {
      if (id !== this.generation) return false;
      this.validated = null;
      this.error = String(error?.message ?? error);
    }
    return true;
  }

  clearPreview() {
    this.hoverGeneration++;
    this.hoverPreview = null;
  }
}
