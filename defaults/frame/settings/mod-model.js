// Settings pages that mods declare in their mod.json (`"settings": { "storage", "schema" }`, listed by `modSettings()`).
// The mod owns the meaning of its settings and the App owns where they show: a page is the declared schema, and each
// value is one field of the object saved under the declaration's `storage` key in shared state (`setShared`), the
// storage every mod already reads and re-renders on. A field that is missing, of the wrong type or outside its row's
// limits means the row's default, so the mod and this page always agree on what is in effect.
// No Herdr imports: the Settings window passes `shared`, `setShared` and `modSettings` in, and `bun test` passes fakes.
import { validateSchema, fitsRow, sameList } from "./schema.js";

const isObject = value => value !== null && typeof value === "object" && !Array.isArray(value);

/** @typedef {{ mod: string, storage: string, schema: object }} Declaration */

/** The page id of a mod: what the section id and every element id are built from. */
export const modPageKey = mod => `mod:${mod}`;
// The icons a mod page may ask for with `extension.icon` (files in this folder); anything else gets the plain one, so
// no page borrows another section's icon by accident.
const MOD_ICONS = new Set(["panel-left", "sliders"]);
export const modIcon = name => (MOD_ICONS.has(name) ? name : "sliders");

/** @implements {import("./pi-model.js").SettingsSource} */
export class ModSettingsModel {
  /** @param {{ declarations: () => Declaration[], shared: (key: string) => unknown, setShared: (key: string, value: unknown) => unknown }} host */
  constructor({ declarations, shared, setShared }) {
    this.declarations = declarations;
    this.read = shared;
    this.write = setShared;
    this.cache = new Map(); // page key -> { signature, page }
  }

  /** Every valid declaration as a page, and the ones that cannot be drawn with the reason. Page objects stay the
   *  same while their declaration does, so inputs made for a page keep working. */
  list() {
    const pages = [];
    const problems = [];
    const seen = new Set();
    for (const declaration of this.declarations() ?? []) {
      if (!isObject(declaration) || typeof declaration.mod !== "string" || typeof declaration.storage !== "string") continue;
      const key = modPageKey(declaration.mod);
      if (seen.has(key)) continue;
      seen.add(key);
      const checked = validateSchema(declaration.schema);
      if (!checked.ok) {
        problems.push({ mod: declaration.mod, message: checked.errors[0] });
        continue;
      }
      const signature = JSON.stringify([declaration.storage, declaration.schema]);
      let entry = this.cache.get(key);
      if (!entry || entry.signature !== signature) {
        entry = { signature, page: {
          id: declaration.mod, key, source: this, mod: declaration.mod, storage: declaration.storage, schema: declaration.schema,
          status: "ready", error: null, scope: "global", notice: null,
          // A switch or a choice shows its state itself and a described row says what it does; only a number or a
          // text needs the line that names its default.
          defaultLine: row => row.type === "number" || row.type === "string",
        } };
        this.cache.set(key, entry);
      }
      pages.push(entry.page);
    }
    for (const key of [...this.cache.keys()]) if (!seen.has(key)) this.cache.delete(key);
    return { pages, problems };
  }

  page(mod) { return this.list().pages.find(page => page.id === mod); }

  /** The object saved under the page's storage key; anything else counts as nothing saved. */
  saved(page) {
    const value = this.read(page.storage);
    return isObject(value) ? value : {};
  }

  rows(page) { return page.schema.sections.flatMap(section => section.rows); }

  scopes() { return ["global"]; }

  setScope() {}

  /** The effective view of one row. A saved field that does not fit its row is ignored, as the mod ignores it. */
  rowState(page, row) {
    const saved = this.saved(page);
    const own = Object.hasOwn(saved, row.id) && fitsRow(row, saved[row.id]);
    // A saved value equal to the default is not an override: Reset has nothing to bring back, as for an unsaved row.
    const changed = own && !Object.is(saved[row.id], row.default);
    return {
      value: own ? saved[row.id] : row.default,
      overridden: changed,
      origin: changed ? "global" : "default",
      fallback: { label: "Default", value: row.default },
      error: null,
      pending: false,
      note: null,
      draft: undefined,
    };
  }

  /** A mod's page never refuses a value after the fact, so there is no draft to drop. */
  discardDraft() {}

  /** What `resetAll` and the page header read: each row's state under its id. */
  store(page) {
    const values = {};
    for (const row of this.rows(page)) {
      const { value, origin, overridden } = this.rowState(page, row);
      values[row.id] = { value, origin, overridden };
    }
    return { revision: "", values };
  }

  anyOverridden(page) { return this.rows(page).some(row => this.rowState(page, row).overridden); }

  /** Save one row. A value the row refuses, a read-only row and a value that is already saved write nothing. */
  set(page, rowId, value) {
    const row = this.rows(page).find(candidate => candidate.id === rowId);
    if (!row || row.readOnly === true || !fitsRow(row, value)) return false;
    const saved = this.saved(page);
    if (Object.hasOwn(saved, rowId) && (Object.is(saved[rowId], value) || sameList(saved[rowId], value))) return false;
    this.write(page.storage, { ...saved, [rowId]: value });
    return true;
  }

  /** Remove the page's own value of some rows, so they fall back to their defaults. Fields the mod keeps in the
   *  same object (the declaration lists only the rows Settings shows) stay. */
  clear(page, rowIds) {
    const saved = this.saved(page);
    const next = { ...saved };
    let changed = false;
    for (const id of rowIds) if (Object.hasOwn(next, id)) { delete next[id]; changed = true; }
    if (!changed) return false;
    this.write(page.storage, Object.keys(next).length ? next : null);
    return true;
  }

  resetRow(page, rowId) { return this.clear(page, [rowId]); }

  /** "Reset section" of the page header: every row of every group back to its default, in one write so the mod sees
   *  one change. Fields the mod keeps in the same object stay. */
  resetPage(page) { return this.clear(page, this.rows(page).map(row => row.id)); }

  resetSection(page, sectionId) {
    const section = page.schema.sections.find(candidate => candidate.id === sectionId);
    return section ? this.clear(page, section.rows.map(row => row.id)) : false;
  }
}
