// Settings → Account → Extension keys: the credentials that extensions keep for themselves (the Serper key and the
// Catbox hash of Web Search today). The list, the sheets and the words are drawn from what each extension's credentials
// adapter publishes through the settings service; nothing here knows Serper or Catbox. A key typed here goes to the
// service in one request and is never kept: the field is masked and emptied as soon as the key is sent.
import { div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input } from "gpui-base";
import { typography, uiText, uiSize, uiPixels, settings } from "herdr";
import { I, ICON, CONTROL_HEIGHT } from "./account-controls.js";
import { AccountSheet } from "./account-sheet.js";
import { CONNECTION_SHEETS, ConnectionsList } from "./account-connections.js";
import {
  KEYS_PAGE, KEYS_OPERATIONS, KeysModel, FILTERS, filterRows, isConnected, monogram, keyMethod, environmentName, sourceLines, storedSource,
} from "./account-keys-model.js";

// Sizes, in design pixels (uiSize scales them with the interface font).
const MARKER = 32; // a credential's letter box (the mockup's 32)
const FILTER_WIDTH = 150; // the status filter (the mockup's 134, plus room for the arrow)
const TOOLS_GAP = 8; // between the search field and the filter
const TOOLS_BOTTOM = 16; // under the search row
const COPY_GAP = 2; // between the lines of a row's text
const FULL_WIDTH = 470; // the list is at least this wide: a row shows the status words and the key tail
const TEXT_WIDTH = 390; // …at least this wide: the words only; narrower: the mark only (a row never wraps)
const STATE_PAD_X = 6; // the status chip's padding (the mockup's 6)
const SECTION_GAP = 22; // between the list and the lists below it

/** `#rrggbb` with an alpha channel, for the tint behind a good status. */
const tint = (color, alpha) => (/^#[0-9a-f]{6}$/iu.test(color) ? `${color}${alpha}` : color);

export class ExtensionKeysPage {
  static info = { ...KEYS_PAGE, requires: KEYS_OPERATIONS };

  /** @param account the Account frame (AccountSettings) */
  constructor(account) {
    this.account = account;
    this.controls = account.controls;
    this.sheet = new AccountSheet(this.controls);
    this.model = new KeysModel({ changed: () => account.repaint() });
    this.search = null; // the search field's text state, made at start
    this.searching = false; // the search field has the keyboard
    this.filter = "all";
    this.fields = null; // the open form's text states: [{ id, state, secret, masked }]
    this.opener = null; // the control that opened the sheet; the keyboard returns to it
    this.listWidth = 0; // the list's width in pixels, 0 until it was laid out
    this.sheets = new Map(); // row key → the connections sheet of that credential
    this.sheetWasOpen = false;
  }

  // Frame hooks ---------------------------------------------------------

  start(cx) {
    this.search = InputState.new({ placeholder: "Find an extension credential…" });
    this.search.on("change", () => this.account.repaint());
    this.search.on("focus", (_e, fx) => { this.searching = true; fx.notify(); });
    this.search.on("blur", (_e, fx) => { this.searching = false; fx.notify(); });
  }

  show(cx) {
    this.closeFields();
    const host = this.account.host();
    if (host) this.model.load(host);
  }

  hostChanged() {
    this.closeFields();
    this.model.reset();
    this.opener = null;
    for (const sheet of this.sheets.values()) sheet.hostChanged?.();
    this.sheets.clear();
  }

  close() {
    this.closeFields();
    for (const sheet of this.sheets.values()) sheet.close?.();
  }

  // The sheets of connections credentials (see account-connections.js) are the extensions' own; at most one is open.
  openSheet() { return [...this.sheets.values()].find(sheet => sheet.sheetOpen) ?? null; }

  /** The extension's connections sheet for a row, made on first use. */
  connectionsSheet(row, cx) {
    let sheet = this.sheets.get(row.key);
    if (!sheet) {
      const make = CONNECTION_SHEETS[row.extensionId];
      sheet = make ? make(this.account, this) : new ConnectionsList(this.account, this, row.key);
      this.sheets.set(row.key, sheet);
      sheet.show?.(cx);
    }
    return sheet;
  }

  get sheetOpen() { return this.model.flow !== null || this.openSheet() !== null; }

  /** Escape: close the sheet (a change in flight finishes first). */
  closeSheet(kx) {
    const own = this.openSheet();
    if (own) { own.closeSheet(kx); this.reloadAfter(); return; }
    if (!this.model.close()) return;
    this.closeFields();
    if (this.opener) this.controls.restore(this.opener, kx);
    this.opener = null;
  }

  /** The connections may have changed while their sheet was open: read the list again once it is closed. */
  reloadAfter() {
    const host = this.account.host();
    if (host && !this.openSheet()) this.model.load(host);
  }

  tick(cx) {
    const open = this.openSheet();
    for (const sheet of this.sheets.values()) sheet.tick?.(cx);
    if (this.sheetWasOpen && !open) this.reloadAfter();
    this.sheetWasOpen = open !== null;
  }

  keyDown(event, kx) {
    const own = this.openSheet();
    if (own?.keyDown?.(event, kx) === true) return true;
    return this.controls.menuKey(event, kx);
  }

  // Sheet state -----------------------------------------------------------

  closeFields() {
    for (const field of this.fields ?? []) field.state.release();
    this.fields = null;
  }

  /** Make the form's text states (a state cannot be made while rendering) and put the keyboard in the first one. */
  openForm(row, kx) {
    this.closeFields();
    const method = keyMethod(row.credential);
    this.fields = method.fields.map((field, index) => {
      const state = InputState.new({ placeholder: field.secret ? "Paste credential…" : `${field.label}…` });
      if (field.secret) state.set_masked(true);
      state.on("submit", (_e, sx) => this.save(sx));
      // An edit answers the last complaint: the red border and the message go as soon as the key changes.
      state.on("change", () => { if (this.model.flow?.error && state.value() !== "") this.model.flow.error = null; this.account.repaint(); });
      const entry = { id: field.id, label: field.label, state, secret: field.secret, masked: field.secret, index, focused: index === 0 }; // the first field takes the keyboard when the form opens
      state.on("focus", (_e, fx) => { entry.focused = true; fx.notify(); });
      state.on("blur", (_e, fx) => { entry.focused = false; fx.notify(); });
      return entry;
    });
    this.model.to("form");
    kx.spawn(async sx => { this.fields?.[0]?.state.focus(); sx.notify(); });
  }

  open(row, kx, openerId) {
    if (row.credential.kind === "connections") {
      this.model.notice = null;
      this.connectionsSheet(row, kx).open(kx, openerId);
      kx.notify();
      return;
    }
    this.opener = openerId;
    this.closeFields();
    this.model.open(row.key);
    if (this.model.flow?.step === "form") this.openForm(row, kx);
    else this.controls.restore("keys-sheet-done", kx); // the keyboard goes into the sheet
    kx.notify();
  }

  async save(kx) {
    const host = this.account.host();
    if (!host || !this.fields) return;
    const values = Object.fromEntries(this.fields.map(field => [field.id, field.state.value()]));
    // The key is on its way: the field never keeps it (the service says why when it refused the format).
    const result = this.model.save(host, values);
    const typed = this.fields;
    const outcome = await result;
    if (outcome.ok || outcome.error?.code !== "INVALID_VALUE") for (const field of typed) field.state.set_value("");
    if (outcome.ok) {
      this.closeFields();
      if (this.opener) this.controls.restore(this.opener, kx);
      this.opener = null;
    } else {
      kx.spawn(async sx => { this.fields?.[0]?.state.focus(); sx.notify(); });
    }
    kx.notify();
  }

  async remove(kx) {
    const host = this.account.host();
    if (!host) return;
    const outcome = await this.model.remove(host);
    if (outcome.ok) {
      if (this.opener) this.controls.restore(this.opener, kx);
      this.opener = null;
    }
    kx.notify();
  }

  // Pieces ----------------------------------------------------------------

  place() { return this.account.host()?.machine ?? "this computer"; }

  /** How much of a row's status fits: "full" (text and key tail), "text" (no tail) or "icon" (the mark only). */
  fit() {
    if (!this.listWidth) return "full";
    const width = this.listWidth / settings().zoom;
    return width >= uiPixels(FULL_WIDTH) ? "full" : width >= uiPixels(TEXT_WIDTH) ? "text" : "icon";
  }

  /** The list's width changed: repaint when it crosses a threshold. */
  listSized(size, kx) {
    const before = this.fit();
    this.listWidth = size.width;
    if (this.fit() !== before) kx.notify();
  }

  /** The status of one credential, as the mockup's chip: green for a saved key, plain text for the rest. `fit` drops the
   *  key tail first and then the words, so a row stays on one line; the words stay as the mark's tooltip. */
  statusChip(t, status, fit = "full") {
    const good = status.kind === "saved" || status.kind === "connected";
    const attention = status.kind === "attention";
    const bad = status.kind === "unavailable" || attention;
    // An attention status (a connection to sign in again or to fix) is a tinted amber or red pill without the green check.
    const alert = attention ? (status.tone === "error" ? t.blocked : t.working) : null;
    const full = [status.label, status.mask].filter(Boolean).join(" ");
    const code = status.mask && fit === "full" ? typography("settings.code") : null;
    if (fit === "icon") {
      const tile = div().w(uiSize(ICON + 6)).h(uiSize(ICON + 6)).flex().items_center().justify_center();
      const mark = good
        ? tile.rounded(uiSize(5)).bg(tint(t.ansi2, "26")).text_color(t.ansi2).child(svg(I("check")).size(uiSize(ICON - 3)))
        : attention
          ? tile.rounded(uiSize(5)).bg(tint(alert, "26")).text_color(alert).text_size(uiText.secondary).font_weight(typography("weights").label).child("!")
          : tile.child(div().w(uiSize(8)).h(uiSize(8)).rounded(uiSize(4)).border_1().border_color(bad ? t.blocked : t.muted));
      return mark.id(`keys-status-${status.kind}`).flex_none().tooltip(full);
    }
    return h_flex().gap(uiSize(6)).items_center().justify_end().min_w(0).flex_shrink(1)
      .child(h_flex().gap(uiSize(4)).items_center().whitespace_nowrap().flex_none().text_size(uiText.secondary)
        .when(good, el => el.px(uiSize(STATE_PAD_X)).py(uiSize(2)).rounded(uiSize(5)).bg(tint(t.ansi2, "26")).text_color(t.ansi2)
          .child(svg(I("check")).size(uiSize(ICON - 3)).flex_none()))
        .when(attention, el => el.px(uiSize(STATE_PAD_X)).py(uiSize(2)).rounded(uiSize(5)).bg(tint(alert, "26")).text_color(alert))
        .when(!good && !attention, el => el.text_color(bad ? t.blocked : t.muted))
        .child(status.label))
      .when(Boolean(code), el => el.child(div().min_w(0).truncate().tooltip(full)
        .font_family(code.family).text_size(code.sizeDip).font_weight(code.weight)
        .text_color(t.muted).child(status.mask)));
  }

  marker(t, label) {
    return div().w(uiSize(MARKER)).h(uiSize(MARKER)).flex_none().flex().items_center().justify_center().rounded(uiSize(7))
      .border_1().border_color(t.border).bg(t.raised).text_size(uiText.secondary).font_weight(typography("weights").label).text_color(t.muted).child(monogram(label));
  }

  listRow(t, row) {
    const connected = isConnected(row.status);
    const id = `keys-manage-${row.key}`;
    const name = `${connected ? "Manage" : "Connect"}`;
    return h_flex().w_full().min_h(uiSize(52)).px(uiSize(16)).py(uiSize(10)).gap(uiSize(12)).items_center()
      .child(h_flex().flex_1().min_w(0).gap(uiSize(12)).items_center()
        .child(this.marker(t, row.credential.label))
        .child(v_flex().min_w(0).gap(uiSize(COPY_GAP))
          .child(div().text_size(uiText.body).font_weight(typography("weights").label).text_color(t.foreground).truncate().child(row.credential.label))
          .child(div().text_size(uiText.secondary).text_color(t.muted).truncate().child(row.note))))
      .child(this.statusChip(t, row.status, this.fit()))
      .child(this.controls.button(t, id, name, (_e, kx) => this.open(row, kx, id), { wide: true }));
  }

  tools(t) {
    const box = h_flex().flex_grow(1).flex_basis(195).min_w(0).h(uiSize(CONTROL_HEIGHT)).px(uiSize(8)).gap(uiSize(6)).items_center()
      .rounded(uiSize(7)).border_1().border_color(this.searching ? t.accent : t.border).bg(t.background)
      .child(svg(I("search")).size(uiSize(ICON)).flex_none().text_color(t.muted))
      .child(Input.new(this.search).flex_1().min_w(0).h(uiSize(CONTROL_HEIGHT - 2)).text_size(uiText.body).text_color(t.foreground).bg("#00000000").border_color("#00000000"));
    return h_flex().w_full().gap(uiSize(TOOLS_GAP)).items_center().flex_wrap().mb(uiSize(TOOLS_BOTTOM))
      .child(box)
      .child(this.controls.dropdown(t, "keys-filter", FILTERS, this.filter, (value, kx) => { this.filter = value; kx.notify(); },
        { width: FILTER_WIDTH, focusWindow: () => this.account.view.handle.focus() }));
  }

  /** What the last change said. */
  notice(t) {
    const notice = this.model.notice;
    if (!notice) return null;
    return h_flex().w_full().gap(uiSize(8)).items_center().px(uiSize(12)).py(uiSize(8)).mb(uiSize(TOOLS_BOTTOM)).rounded(uiSize(7))
      .bg(tint(t.done, "1f")).text_color(t.done).text_size(uiText.secondary)
      .child(svg(I("check")).size(uiSize(ICON)).flex_none())
      .child(div().flex_1().min_w(0).line_height(typography("settings.help").lineHeight).child(notice.text))
      .child(this.controls.iconButton(t, "keys-notice-dismiss", "x", "Dismiss", (_e, kx) => { this.model.notice = null; kx.notify(); }));
  }

  // The page --------------------------------------------------------------

  render(t, cx) {
    const items = [];
    const model = this.model;
    const notice = this.notice(t);
    if (notice) items.push(notice);
    if (model.phase === "idle" || model.phase === "loading") {
      items.push(this.account.message(t, "Loading extension keys…", null));
      return items;
    }
    if (model.phase === "failed") {
      items.push(this.account.message(t, "Could not read the extension keys", model.error?.message,
        [this.controls.button(t, "keys-retry", "Try again", (_e, kx) => { this.show(kx); }, { primary: true })]));
      return items;
    }
    const all = model.rows();
    if (all.length === 0) {
      items.push(this.account.message(t, "No installed extension keeps credentials here",
        "An extension appears here when its package declares a credentials adapter for Herdr Settings."));
    } else {
      const rows = filterRows(all, this.search.value(), this.filter);
      items.push(this.tools(t));
      items.push(rows.length === 0
        ? this.account.message(t, "No matching connections", "Try a different search or show all connections.")
        : v_flex().w_full().on_size_change((size, kx) => this.listSized(size, kx))
          .child(this.account.view.heading(t, "Extension credentials", rows.length))
          .child(this.account.view.card(t, rows.map(row => this.listRow(t, row)))));
    }
    if (model.problems.length > 0) {
      items.push(div().h(uiSize(SECTION_GAP)));
      items.push(this.account.view.group(t, "Extensions that could not be read",
        model.problems.map(problem => this.account.view.row(t, problem.package, problem.message, div()))));
    }
    return items;
  }

  // Sheets ----------------------------------------------------------------

  overlay(t, cx) {
    const own = this.openSheet();
    if (own) return own.overlay(t, cx);
    const flow = this.model.flow;
    const row = flow && this.model.row(flow.key);
    if (!row) return null;
    const id = "keys-sheet";
    const close = kx => this.closeSheet(kx);
    const error = flow.error ? div().id(`${id}-error`).text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.blocked).child(flow.error) : null;
    const button = (name, label, act, options) => this.controls.button(t, `${id}-${name}`, label, act, { behind: false, ...options });
    switch (flow.step) {
      case "manage": return this.sheet.render(t, { id, title: row.credential.label, icon: "key", onClose: close, body: this.manageBody(t, row, error), actions: this.manageActions(row, button, close) });
      case "form": return this.sheet.render(t, { id, title: row.credential.label, icon: "key", onClose: close, body: this.formBody(t, row, error),
        actions: [button("cancel", "Cancel", (_e, kx) => close(kx)), button("save", `Save ${keyMethod(row.credential).label}`, (_e, kx) => this.save(kx), { primary: true })] });
      case "saving": return this.sheet.render(t, { id, title: row.credential.label, icon: "key", onClose: close, body: [this.waiting(t, "Saving the key…")] });
      case "remove": return this.sheet.render(t, { id, title: "Remove saved key", icon: "shield", onClose: close, body: this.removeBody(t, row, error),
        actions: [button("cancel", "Cancel", (_e, kx) => { this.model.to("manage"); this.controls.restore("keys-sheet-done", kx); kx.notify(); }), button("confirm", "Remove key", (_e, kx) => this.remove(kx), { primary: true })] });
      case "removing": return this.sheet.render(t, { id, title: "Remove saved key", icon: "shield", onClose: close, body: [this.waiting(t, "Removing the key…")] });
      default: return null;
    }
  }

  waiting(t, text) {
    return div().text_size(uiText.body).text_color(t.muted).child(text);
  }

  paragraph(t, text) {
    return div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(text);
  }

  manageBody(t, row, error) {
    const { credential, status } = row;
    const lead = status.kind === "saved" ? `${credential.label} uses the key saved on ${this.place()}. The saved value can't be revealed here.`
      : status.kind === "external" ? (status.source.kind === "environment"
        ? `${credential.label} uses ${status.source.label}. A key saved here is not used while that variable is set.`
        : `${credential.label} takes its key from the project's file. Edit that file by hand; nothing is written into a project.`)
      : status.kind === "idle" ? `A key is saved on ${this.place()}, but ${credential.label} does not use it right now.`
      : `No key is configured for ${credential.label}.`;
    const preview = v_flex().w_full().gap(uiSize(6)).p(uiSize(12)).rounded(uiSize(7)).border_1().border_color(t.border).bg(t.surface)
      .child(this.statusChip(t, status).justify_start())
      .child(this.paragraph(t, lead));
    const lines = sourceLines(credential, this.place());
    const sources = v_flex().w_full().gap(uiSize(6))
      .children(lines.map(line => v_flex().gap(uiSize(COPY_GAP))
        .child(h_flex().gap(uiSize(8)).justify_between().text_size(uiText.secondary)
          .child(div().min_w(0).truncate().text_color(t.foreground).child(line.name))
          .child(div().flex_none().whitespace_nowrap().text_color(line.active ? t.ansi2 : t.muted).child(line.state)))
        .when(Boolean(line.detail), el => el.child(this.paragraph(t, line.detail)))));
    const body = [preview, sources];
    if (credential.validation?.description) body.push(this.paragraph(t, credential.validation.description));
    for (const note of credential.state?.notes ?? []) body.push(this.paragraph(t, note));
    if (credential.store?.scope === "user") body.push(this.paragraph(t, "This store is shared by every Pi of this user on this machine."));
    if (error) body.push(error);
    return body;
  }

  manageActions(row, button, close) {
    const stored = storedSource(row.credential);
    const actions = [button("done", "Done", (_e, kx) => close(kx))];
    if (stored) actions.push(button("remove", "Remove key", (_e, kx) => { this.model.to("remove"); this.controls.restore("keys-sheet-cancel", kx); kx.notify(); }, { danger: true }));
    actions.push(button("replace", stored ? "Replace key" : "Add a stored key", (_e, kx) => { this.openForm(row, kx); kx.notify(); }, { primary: true }));
    return actions;
  }

  formBody(t, row, error) {
    const { credential } = row;
    const stored = storedSource(credential);
    const env = environmentName(credential);
    const what = keyMethod(credential).fields[0]?.label ?? "key"; // the extension's own words: "Serper API key", "Catbox user hash"
    const body = [this.paragraph(t, stored ? `Paste a new ${what}. The saved one stays until the new one is saved.` : `Paste your ${what}.`)];
    for (const field of this.fields ?? []) {
      const invalid = Boolean(error) && field.index === 0;
      const input = this.controls.field(t, field.state, { error: invalid, focused: field.focused || field.index === 0 });
      body.push(v_flex().w_full().gap(uiSize(6))
        .child(div().text_size(uiText.body).font_weight(typography("weights").label).text_color(t.foreground).child(field.label))
        .child(h_flex().w_full().gap(uiSize(4)).items_center()
          .child(div().flex_1().min_w(0).child(input))
          .when(field.secret, el => el.child(this.controls.iconButton(t, `keys-reveal-${field.id}`, field.masked ? "eye" : "eye-off",
            field.masked ? "Show typed key" : "Hide typed key", (_e, kx) => { field.masked = !field.masked; field.state.set_masked(field.masked); kx.notify(); }, { behind: false })))));
    }
    if (error) body.push(error);
    if (env) body.push(this.paragraph(t, `Environment fallback: ${env}`));
    if (credential.validation?.description) body.push(this.paragraph(t, credential.validation.description));
    return body;
  }

  removeBody(t, row, error) {
    const others = row.credential.state.sources.filter(source => source.present && !source.writable);
    const names = others.map(source => source.label);
    const body = [this.paragraph(t, `Pi removes the stored key from ${this.place()}. ${names.length ? `${names.join(" and ")} stays as it is, so ${row.credential.label} keeps working through it.` : `${row.credential.label} stops working until a key is set again.`}`)];
    if (error) body.push(error);
    return body;
  }
}
