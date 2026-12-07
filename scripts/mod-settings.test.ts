import { test, expect } from "bun:test";
import { validateSchema, fitsRow, isRadio, fitsSegmented, describeValue } from "../defaults/frame/settings/schema.js";
import { ModSettingsModel, modPageKey, modIcon } from "../defaults/frame/settings/mod-model.js";

// The schema the sidebar declares in its mod.json (LPT-2278): a described choice and a flag.
const schema = () => ({
  version: 1,
  extension: { id: "project-spaces", title: "Sidebar", description: "How the sidebar looks." },
  sections: [{
    id: "colors", title: "Color highlight", description: "One setting for every colored item.",
    rows: [
      { id: "highlight", label: "Color highlight", type: "enum", default: "both", choices: [
        { value: "icon", label: "Icon only", description: "Only the glyph takes an item's color." },
        { value: "both", label: "Fill + icon", description: "The row fill and the glyph take it." },
        { value: "fill", label: "Fill only", description: "Only the row fill takes it." },
      ] },
      { id: "generated", label: "Tint generated rows", type: "boolean", default: true, description: "Replicas and Previous sessions borrow a color." },
      { id: "rows", label: "Rows", type: "number", integer: true, min: 1, max: 9, default: 3, unit: "rows" },
      { id: "name", label: "Name", type: "string", maxLength: 8, default: "side" },
    ],
  }],
});

const row = (rows: any[], id: string) => rows.find(candidate => candidate.id === id);
const rowsOf = (value: any) => value.sections.flatMap((section: any) => section.rows);

test("a well-formed schema is valid", () => {
  expect(validateSchema(schema())).toEqual({ ok: true, errors: [] });
});

test("validateSchema names what is wrong instead of guessing a control", () => {
  const broken = (change: (value: any) => void) => {
    const value = schema();
    change(value);
    return validateSchema(value);
  };
  expect(validateSchema(null).ok).toBe(false);
  expect(validateSchema("text").ok).toBe(false);
  expect(broken(value => { value.version = 2; }).errors[0]).toContain("version");
  expect(broken(value => { delete value.extension; }).errors[0]).toContain("extension");
  expect(broken(value => { value.extension.title = ""; }).errors[0]).toContain("title");
  expect(broken(value => { value.sections = []; }).errors[0]).toContain("sections");
  expect(broken(value => { value.sections[0].rows = []; }).errors[0]).toContain("rows");
  expect(broken(value => { value.sections[0].id = "1 bad"; }).errors[0]).toContain("id");
  expect(broken(value => { value.sections.push({ ...value.sections[0] }); }).errors.join()).toContain("repeats");
  expect(broken(value => { rowsOf(value)[0].id = "generated"; }).errors.join()).toContain("repeats");
  expect(broken(value => { rowsOf(value)[1].type = "color"; }).errors.join()).toContain("unknown type");
  expect(broken(value => { delete rowsOf(value)[1].default; }).errors.join()).toContain("no default");
  expect(broken(value => { rowsOf(value)[1].default = "yes"; }).errors.join()).toContain("refuses");
  expect(broken(value => { rowsOf(value)[0].default = "all"; }).errors.join()).toContain("refuses");
  expect(broken(value => { rowsOf(value)[0].choices[1].value = "icon"; }).errors.join()).toContain("repeats the choice");
  expect(broken(value => { rowsOf(value)[0].choices = []; }).errors.join()).toContain("choices");
  expect(broken(value => { rowsOf(value)[2].default = 12; }).errors.join()).toContain("refuses");
  expect(broken(value => { rowsOf(value)[2].default = 2.5; }).errors.join()).toContain("refuses");
  expect(broken(value => { rowsOf(value)[2].min = 20; }).errors.join()).toContain("min above its max");
  expect(broken(value => { rowsOf(value)[2].step = 0; }).errors.join()).toContain("step");
  expect(broken(value => { rowsOf(value)[3].default = "much too long"; }).errors.join()).toContain("refuses");
  expect(broken(value => { rowsOf(value)[3].pattern = "("; }).errors.join()).toContain("pattern");
  expect(broken(value => { rowsOf(value)[1].label = "x".repeat(300); }).errors.join()).toContain("label");
  expect(broken(value => { rowsOf(value)[1].description = 5; }).errors.join()).toContain("description");
});

test("fitsRow accepts only values inside the row's own limits", () => {
  const rows = rowsOf(schema());
  expect(fitsRow(row(rows, "highlight"), "fill")).toBe(true);
  expect(fitsRow(row(rows, "highlight"), "all")).toBe(false);
  expect(fitsRow(row(rows, "generated"), false)).toBe(true);
  expect(fitsRow(row(rows, "generated"), "false")).toBe(false);
  expect(fitsRow(row(rows, "rows"), 9)).toBe(true);
  expect(fitsRow(row(rows, "rows"), 10)).toBe(false);
  expect(fitsRow(row(rows, "rows"), 1.5)).toBe(false);
  expect(fitsRow(row(rows, "rows"), Number.NaN)).toBe(false);
  expect(fitsRow(row(rows, "name"), "ok")).toBe(true);
  expect(fitsRow(row(rows, "name"), "123456789")).toBe(false);
  expect(fitsRow(row(rows, "name"), 3)).toBe(false);
});

test("an enum whose choices all explain themselves is a radio list, other enums keep their controls", () => {
  const rows = rowsOf(schema());
  expect(isRadio(row(rows, "highlight"))).toBe(true);
  const partly = { ...row(rows, "highlight"), choices: row(rows, "highlight").choices.map((choice: any, index: number) => index ? choice : { value: choice.value, label: choice.label }) };
  expect(isRadio(partly)).toBe(false);
  expect(isRadio(row(rows, "generated"))).toBe(false);
  expect(isRadio({ type: "enum", choices: [{ value: "a", label: "A", description: "Only one." }] })).toBe(false);
  // the Pi pages' rule stays: short plain choices are segmented
  expect(fitsSegmented([{ value: "a", label: "A" }, { value: "b", label: "B" }])).toBe(true);
  expect(describeValue(row(rows, "highlight"), "both")).toBe("Fill + icon");
});

// A fake host: shared state as a map, and the declarations modSettings() lists.
function rig(declarations: any[] = [{ mod: "project-spaces", storage: "sidebar.color-settings", schema: schema() }]) {
  const store = new Map<string, unknown>();
  const writes: [string, unknown][] = [];
  const model = new ModSettingsModel({
    declarations: () => declarations,
    shared: key => store.get(key) ?? null,
    setShared: (key, value) => { writes.push([key, value]); store.set(key, value); return null; },
  });
  return { store, writes, model, declarations };
}
const KEY = "sidebar.color-settings";

test("a declaration becomes a page named by its area, and the same page while it does not change", () => {
  const { model } = rig();
  const { pages, problems } = model.list();
  expect(problems).toEqual([]);
  expect(pages.map(page => [page.key, page.schema.extension.title, page.storage])).toEqual([[modPageKey("project-spaces"), "Sidebar", KEY]]);
  expect(model.list().pages[0]).toBe(pages[0]);
  expect(pages[0].source).toBe(model);
  expect(model.scopes()).toEqual(["global"]);
});

test("a declaration with a schema Herdr cannot draw is a problem, not a page", () => {
  const bad = schema();
  rowsOf(bad)[1].type = "color";
  const { model } = rig([
    { mod: "bad", storage: "bad.settings", schema: bad },
    { mod: "good", storage: "good.settings", schema: schema() },
    { mod: "nothing", storage: 3, schema: schema() },
    null,
  ]);
  const { pages, problems } = model.list();
  expect(pages.map(page => page.id)).toEqual(["good"]);
  expect(problems.map(problem => problem.mod)).toEqual(["bad"]);
  expect(problems[0].message).toContain("unknown type");
});

test("a page follows its declaration: edits make a new page, removal drops it", () => {
  const { model, declarations } = rig();
  const first = model.list().pages[0];
  const edited = schema();
  edited.extension.title = "Tree";
  declarations[0] = { mod: "project-spaces", storage: KEY, schema: edited };
  const second = model.list().pages[0];
  expect(second).not.toBe(first);
  expect(second.schema.extension.title).toBe("Tree");
  declarations.length = 0;
  expect(model.list().pages).toEqual([]);
  expect(model.page("project-spaces")).toBeUndefined();
});

test("a mod on an App without the feature lists nothing", () => {
  const model = new ModSettingsModel({ declarations: () => undefined as any, shared: () => null, setShared: () => null });
  expect(model.list()).toEqual({ pages: [], problems: [] });
});

test("a mod page picks its own icon from the bundled ones, and never borrows another section's", () => {
  expect(modIcon("panel-left")).toBe("panel-left");
  expect(modIcon("layers")).toBe("sliders"); // Workflow's icon
  expect(modIcon(undefined)).toBe("sliders");
  expect(validateSchema({ ...schema(), extension: { ...schema().extension, icon: 3 } }).ok).toBe(false);
  expect(validateSchema({ ...schema(), extension: { ...schema().extension, icon: "panel-left" } }).ok).toBe(true);
});

test("rows show the saved value, or the default when nothing valid is saved", () => {
  const { model, store } = rig();
  const page = model.list().pages[0];
  const rows = rowsOf(page.schema);
  const state = (id: string) => model.rowState(page, row(rows, id));
  expect(state("highlight")).toMatchObject({ value: "both", overridden: false, origin: "default", fallback: { label: "Default", value: "both" }, pending: false, error: null });
  expect(model.anyOverridden(page)).toBe(false);
  store.set(KEY, { highlight: "icon", generated: false });
  expect(state("highlight")).toMatchObject({ value: "icon", overridden: true, origin: "global" });
  expect(state("generated")).toMatchObject({ value: false, overridden: true });
  expect(model.anyOverridden(page)).toBe(true);
  // a value the row refuses is ignored, as the mod ignores it
  store.set(KEY, { highlight: "all", generated: "no", rows: 99 });
  expect(state("highlight")).toMatchObject({ value: "both", overridden: false });
  expect(state("generated")).toMatchObject({ value: true, overridden: false });
  expect(state("rows")).toMatchObject({ value: 3, overridden: false });
  // storage that is not an object counts as nothing saved
  for (const nonsense of ["text", 4, [1], null]) {
    store.set(KEY, nonsense);
    expect(state("highlight").value).toBe("both");
  }
});

test("set saves one field in the mod's object and keeps the fields it does not list", () => {
  const { model, store, writes } = rig();
  const page = model.list().pages[0];
  store.set(KEY, { keep: "mine" });
  expect(model.set(page, "highlight", "fill")).toBe(true);
  expect(store.get(KEY)).toEqual({ keep: "mine", highlight: "fill" });
  expect(model.set(page, "generated", false)).toBe(true);
  expect(store.get(KEY)).toEqual({ keep: "mine", highlight: "fill", generated: false });
  expect(writes.length).toBe(2);
  // choosing what is already saved writes nothing
  expect(model.set(page, "highlight", "fill")).toBe(false);
  expect(writes.length).toBe(2);
});

test("set refuses what the row refuses, a row that is not there and a read-only row", () => {
  const readOnly = schema();
  rowsOf(readOnly)[1].readOnly = true;
  const { model, writes } = rig([{ mod: "project-spaces", storage: KEY, schema: readOnly }]);
  const page = model.list().pages[0];
  expect(model.set(page, "highlight", "all")).toBe(false);
  expect(model.set(page, "rows", 42)).toBe(false);
  expect(model.set(page, "nope", true)).toBe(false);
  expect(model.set(page, "generated", false)).toBe(false);
  expect(writes).toEqual([]);
});

test("reset removes the page's own value; an emptied object is saved as nothing", () => {
  const { model, store, writes } = rig();
  const page = model.list().pages[0];
  store.set(KEY, { keep: "mine", highlight: "icon", generated: false });
  expect(model.resetRow(page, "highlight")).toBe(true);
  expect(store.get(KEY)).toEqual({ keep: "mine", generated: false });
  expect(model.resetRow(page, "highlight")).toBe(false); // nothing to remove
  expect(model.resetSection(page, "colors")).toBe(true);
  expect(store.get(KEY)).toEqual({ keep: "mine" });
  store.set(KEY, { generated: false });
  expect(model.resetRow(page, "generated")).toBe(true);
  expect(store.get(KEY)).toBeNull();
  expect(model.resetSection(page, "nope")).toBe(false);
  expect(writes.length).toBe(3);
});

test("resetPage returns every row of every group to its default in one write and keeps the mod's other fields", () => {
  const two = schema();
  two.sections.push({ id: "more", title: "More", description: "", rows: [{ id: "flag", label: "Flag", type: "boolean", default: false }] } as any);
  const { model, store, writes } = rig([{ mod: "project-spaces", storage: KEY, schema: two }]);
  const page = model.list().pages[0];
  expect(model.resetPage(page)).toBe(false); // nothing saved, nothing written
  expect(writes).toEqual([]);
  store.set(KEY, { keep: "mine", highlight: "icon", generated: false, flag: true });
  writes.length = 0;
  expect(model.resetPage(page)).toBe(true);
  expect(store.get(KEY)).toEqual({ keep: "mine" });
  expect(writes.length).toBe(1);
  expect(model.anyOverridden(page)).toBe(false);
  store.set(KEY, { highlight: "fill", flag: true });
  expect(model.resetPage(page)).toBe(true);
  expect(store.get(KEY)).toBeNull();
});

test("store reports each row's state under its id, for the page's reset", () => {
  const { model, store } = rig();
  const page = model.list().pages[0];
  store.set(KEY, { generated: false });
  const { values } = model.store(page);
  expect(values.generated).toMatchObject({ value: false, overridden: true });
  expect(values.highlight).toMatchObject({ value: "both", overridden: false });
});

test("only a number or a text row shows its default as a line; the mod page's other rows say it themselves", () => {
  const { model } = rig();
  const page = model.list().pages[0];
  const rows = rowsOf(page.schema);
  expect(page.defaultLine(row(rows, "rows"))).toBe(true);
  expect(page.defaultLine(row(rows, "name"))).toBe(true);
  expect(page.defaultLine(row(rows, "generated"))).toBe(false);
  expect(page.defaultLine(row(rows, "highlight"))).toBe(false);
});
