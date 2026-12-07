// The rules every Settings schema source shares: what a valid schema is, which control a row gets, and how a value
// shows as text. Sources are the Pi settings service (pi-model.js) and the mods that declare settings in their
// mod.json (mod-model.js). No Herdr imports: it runs under `bun test` and in the Settings window.

export const ROW_TYPES = ["boolean", "number", "string", "enum", "list"];

export const LIST_SEPARATORS = ["line", "comma"];
const LIST_DEFAULT_MAX_ITEMS = 200;
const LIST_DEFAULT_ITEM_LENGTH = 400;

const ID = /^[A-Za-z][A-Za-z0-9_.-]{0,63}$/;
const MAX_TITLE = 200;
const MAX_TEXT = 1000;
const MAX_SECTIONS = 32;
const MAX_ROWS = 64;
const MAX_CHOICES = 64;
const SEGMENT_MAX = 3; // most choices a segmented control carries
const SEGMENT_WIDTH = 250; // widest a segmented control may be, in logical pixels, so it never wraps

const isObject = value => value !== null && typeof value === "object" && !Array.isArray(value);
const isText = (value, max) => typeof value === "string" && value.trim() !== "" && value.length <= max;
const isOptionalText = (value, max) => value === undefined || (typeof value === "string" && value.length <= max);
const isFiniteNumber = value => typeof value === "number" && Number.isFinite(value);

/** A segmented control for 2-3 short choices that fit on one line at every width; a dropdown otherwise. The width is
 *  estimated from the labels (about 7.5 px a character, 24 px padding and a 2 px gap a segment). */
export function fitsSegmented(choices) {
  if (choices.length < 2 || choices.length > SEGMENT_MAX) return false;
  const width = choices.reduce((sum, choice) => sum + String(choice.label).length * 7.5 + 24 + 2, 4);
  return width <= SEGMENT_WIDTH;
}

/** Arrow keys inside a group of choices: Left/Right (and Up/Down in a column) give the neighbour to focus, stopping at
 *  the ends; the first or last stays where it is. Any other key is null: the group does not take it. */
export function neighbour(index, count, key, vertical = false) {
  const forward = key === "right" || (vertical && key === "down");
  const backward = key === "left" || (vertical && key === "up");
  if (!forward && !backward) return null;
  return Math.min(count - 1, Math.max(0, index + (forward ? 1 : -1)));
}

/** An enum whose choices all explain themselves is a radio list: the explanations need room a segment lacks. */
export function isRadio(row) {
  return row.type === "enum" && Array.isArray(row.choices) && row.choices.length >= 2
    && row.choices.every(choice => typeof choice.description === "string" && choice.description.trim() !== "");
}

/** A schema row's displayed value for a value a source reported. */
export function describeValue(row, value) {
  if (row.type === "boolean") return value ? "On" : "Off";
  if (row.type === "enum") return row.choices.find(choice => choice.value === value)?.label ?? String(value);
  if (row.type === "number") return `${value}${row.unit ? ` ${row.unit}` : ""}`;
  if (row.type === "list") return Array.isArray(value) && value.length > 0 ? value.join(", ") : "None";
  return value === "" ? "Not set" : String(value);
}

/** The text a list row's field shows: one item per line, or the items separated by a comma and a space. */
export function formatList(row, items) {
  const list = Array.isArray(items) ? items : [];
  return list.join(row.separator === "comma" ? ", " : "\n");
}

/** The items of a list row's field text: split on the row's separator, trimmed, blanks dropped. The service checks the
 *  items; this only turns what was typed into the array it expects (an empty field is an empty list). */
export function parseList(row, text) {
  return String(text ?? "").split(row.separator === "comma" ? /[,\n]/ : /\r?\n/).map(item => item.trim()).filter(item => item !== "");
}

/** Whether two list values are the same items in the same order. */
export function sameList(a, b) {
  return Array.isArray(a) && Array.isArray(b) && a.length === b.length && a.every((item, index) => item === b[index]);
}

/** A row's value as the draft text of its field: what a person types is text, whatever the row's type. */
export function fieldText(row, value) {
  if (row.type === "list") return formatList(row, value);
  return String(value ?? "");
}

/** The rows of a section that the scope offers. A row that names no scopes is offered in every one. */
export function rowsInScope(section, scope) {
  return section.rows.filter(row => !Array.isArray(row.scopes) || row.scopes.includes(scope));
}

/** The sections of a schema that have something to show in the scope, each with only its rows of that scope. */
export function sectionsInScope(schema, scope) {
  return schema.sections.map(section => ({ section, rows: rowsInScope(section, scope) })).filter(entry => entry.rows.length > 0);
}

// The icons an extension page may ask for with `extension.icon` (the fixed set of the settings contract, drawn from the
// files in this folder). A missing or unknown name gets the plain package icon, so no extension borrows another's.
const EXTENSION_ICONS = new Set(["package", "layers", "keyboard", "palette", "bell", "shield", "server", "integrations"]);
export const extensionIcon = name => (EXTENSION_ICONS.has(name) ? name : "package");

const joinNames = names => names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;

/**
 * What the page says about when changes apply, from the rows' own `reload` levels: "live" rows apply at once, the
 * others after Pi reloads or restarts. A section is named instead of its rows when all of its rows wait or when more
 * than three do. Always a sentence, so the page never promises "Changes apply as you edit" about a row that does not.
 */
export function reloadSummary(schema, scope) {
  const waits = { reload: [], restart: [] };
  let live = 0;
  for (const { section, rows } of sectionsInScope(schema, scope)) {
    const late = rows.filter(row => row.reload === "reload" || row.reload === "restart");
    live += rows.length - late.length;
    if (late.length === 0) continue;
    const names = late.length === rows.length || late.length > 3 ? [section.title] : late.map(row => row.label);
    waits[late.some(row => row.reload === "restart") ? "restart" : "reload"].push(...names);
  }
  const parts = [
    ...(waits.reload.length ? [`${joinNames(waits.reload)} after you reload Pi (/reload)`] : []),
    ...(waits.restart.length ? [`${joinNames(waits.restart)} after you restart Pi`] : []),
  ];
  if (parts.length === 0) return "Changes apply as you edit.";
  if (live === 0 && waits.restart.length === 0) return "Changes apply after you reload Pi (/reload).";
  if (live === 0 && waits.reload.length === 0) return "Changes apply after you restart Pi.";
  return `Changes apply as you edit, except ${parts.join("; ")}.`;
}

/** Whether `value` is a legal value of the row: the right type and inside the row's own limits. */
export function fitsRow(row, value) {
  switch (row.type) {
    case "boolean": return typeof value === "boolean";
    case "number":
      if (!isFiniteNumber(value)) return false;
      if (row.integer === true && !Number.isInteger(value)) return false;
      return (row.min === undefined || value >= row.min) && (row.max === undefined || value <= row.max);
    case "string":
      if (typeof value !== "string") return false;
      if (row.maxLength !== undefined && value.length > row.maxLength) return false;
      if (row.pattern !== undefined && !new RegExp(row.pattern).test(value)) return false;
      return true;
    case "enum": return Array.isArray(row.choices) && row.choices.some(choice => choice.value === value);
    case "list": {
      if (!Array.isArray(value) || !value.every(item => typeof item === "string" && item.trim() !== "")) return false;
      if (value.length < (row.minItems ?? 0) || value.length > (row.maxItems ?? LIST_DEFAULT_MAX_ITEMS)) return false;
      return value.every(item => item.length <= (row.itemMaxLength ?? LIST_DEFAULT_ITEM_LENGTH));
    }
    default: return false;
  }
}

function checkRow(row, where, problems) {
  if (!isObject(row)) return void problems.push(`${where} is not an object`);
  if (typeof row.id !== "string" || !ID.test(row.id)) problems.push(`${where} has no valid id`);
  const name = `${where} (${row.id})`;
  if (!isText(row.label, MAX_TITLE)) problems.push(`${name} needs a label of at most ${MAX_TITLE} characters`);
  if (!isOptionalText(row.description, MAX_TEXT)) problems.push(`${name} has a description that is not text of at most ${MAX_TEXT} characters`);
  if (row.readOnly !== undefined && typeof row.readOnly !== "boolean") problems.push(`${name} has a readOnly that is not true or false`);
  if (!ROW_TYPES.includes(row.type)) return void problems.push(`${name} has the unknown type ${JSON.stringify(row.type)}`);
  if (!("default" in row)) return void problems.push(`${name} has no default`);
  switch (row.type) {
    case "number":
      for (const key of ["min", "max", "step"]) if (row[key] !== undefined && !isFiniteNumber(row[key])) problems.push(`${name} has a ${key} that is not a number`);
      if (row.step !== undefined && !(row.step > 0)) problems.push(`${name} needs a step above 0`);
      if (isFiniteNumber(row.min) && isFiniteNumber(row.max) && row.min > row.max) problems.push(`${name} has a min above its max`);
      if (row.unit !== undefined && !isOptionalText(row.unit, 24)) problems.push(`${name} has a unit that is not short text`);
      if (row.integer !== undefined && typeof row.integer !== "boolean") problems.push(`${name} has an integer that is not true or false`);
      break;
    case "string":
      if (row.maxLength !== undefined && !(Number.isInteger(row.maxLength) && row.maxLength > 0)) problems.push(`${name} has a maxLength that is not a positive whole number`);
      if (row.pattern !== undefined) {
        try { new RegExp(row.pattern); } catch { problems.push(`${name} has a pattern that is not a valid expression`); }
      }
      break;
    case "enum": {
      if (!Array.isArray(row.choices) || row.choices.length < 1 || row.choices.length > MAX_CHOICES) {
        problems.push(`${name} needs between 1 and ${MAX_CHOICES} choices`);
        return;
      }
      const seen = new Set();
      for (const [index, choice] of row.choices.entries()) {
        if (!isObject(choice) || !["string", "number", "boolean"].includes(typeof choice.value)) problems.push(`${name} choice ${index + 1} has no text, number or yes/no value`);
        else if (seen.has(choice.value)) problems.push(`${name} repeats the choice ${JSON.stringify(choice.value)}`);
        else seen.add(choice.value);
        if (!isObject(choice)) continue;
        if (!isText(choice.label, MAX_TITLE)) problems.push(`${name} choice ${index + 1} needs a label`);
        if (!isOptionalText(choice.description, MAX_TEXT)) problems.push(`${name} choice ${index + 1} has a description that is not text`);
      }
      break;
    }
    case "list":
      if (!LIST_SEPARATORS.includes(row.separator)) problems.push(`${name} needs a separator of "line" or "comma"`);
      for (const key of ["minItems", "maxItems", "itemMaxLength"]) {
        if (row[key] !== undefined && !(Number.isInteger(row[key]) && row[key] >= (key === "minItems" ? 0 : 1))) problems.push(`${name} has a ${key} that is not a whole number`);
      }
      if (Number.isInteger(row.minItems) && Number.isInteger(row.maxItems) && row.minItems > row.maxItems) problems.push(`${name} has a minItems above its maxItems`);
      if (!Array.isArray(row.default) || !row.default.every(item => typeof item === "string")) problems.push(`${name} has a default that is not a list of text items`);
      break;
    default:
  }
  if (problems.some(problem => problem.startsWith(name))) return;
  if (!fitsRow(row, row.default)) problems.push(`${name} has a default that the row itself refuses`);
}

/** Check a schema before anything draws it. A mod's schema comes from a file anyone may edit, with no host in
 *  front, so a page is drawn only when every row is known and every default fits its row.
 *  @param {unknown} schema @returns {{ ok: boolean, errors: string[] }} */
export function validateSchema(schema) {
  const problems = [];
  if (!isObject(schema)) return { ok: false, errors: ["the schema is not an object"] };
  if (schema.version !== 1) problems.push(`the schema version ${JSON.stringify(schema.version)} is not supported`);
  if (!isObject(schema.extension)) problems.push("the schema has no extension");
  else {
    if (!isText(schema.extension.id, 200)) problems.push("the extension needs an id");
    if (!isText(schema.extension.title, MAX_TITLE)) problems.push(`the extension needs a title of at most ${MAX_TITLE} characters`);
    if (!isOptionalText(schema.extension.description, MAX_TEXT)) problems.push("the extension description is not text");
    if (!isOptionalText(schema.extension.storage, MAX_TEXT)) problems.push("the extension storage is not text");
    if (!isOptionalText(schema.extension.icon, 64)) problems.push("the extension icon is not text");
  }
  if (!Array.isArray(schema.sections) || schema.sections.length < 1 || schema.sections.length > MAX_SECTIONS) problems.push(`the schema needs between 1 and ${MAX_SECTIONS} sections`);
  else {
    const sections = new Set();
    const rows = new Set();
    for (const [index, section] of schema.sections.entries()) {
      const where = `section ${index + 1}`;
      if (!isObject(section)) { problems.push(`${where} is not an object`); continue; }
      if (typeof section.id !== "string" || !ID.test(section.id)) problems.push(`${where} has no valid id`);
      else if (sections.has(section.id)) problems.push(`${where} repeats the id ${section.id}`);
      else sections.add(section.id);
      if (!isText(section.title, MAX_TITLE)) problems.push(`${where} needs a title of at most ${MAX_TITLE} characters`);
      if (!isOptionalText(section.description, MAX_TEXT)) problems.push(`${where} has a description that is not text of at most ${MAX_TEXT} characters`);
      if (section.advanced !== undefined && typeof section.advanced !== "boolean") problems.push(`${where} has an advanced that is not true or false`);
      if (!Array.isArray(section.rows) || section.rows.length < 1 || section.rows.length > MAX_ROWS) { problems.push(`${where} needs between 1 and ${MAX_ROWS} rows`); continue; }
      for (const [rowIndex, row] of section.rows.entries()) {
        checkRow(row, `${where} row ${rowIndex + 1}`, problems);
        if (isObject(row) && typeof row.id === "string") {
          if (rows.has(row.id)) problems.push(`${where} row ${rowIndex + 1} repeats the id ${row.id}`);
          rows.add(row.id);
        }
      }
    }
  }
  return { ok: problems.length === 0, errors: problems };
}
