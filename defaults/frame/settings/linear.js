// Settings → Account → Linear: the named Linear connections of the chosen Pi's machine, and the sheets that add one
// (a personal key, or signing in at Linear in a browser), look at one and remove one. What each connection is and what
// removing it does stays in the Linear extension, behind the settings service; see linear-model.js for the state and
// docs/settings-service/account-extensions.md (pierdr repository) for the contract.
//
// A key or a pasted address lives only in its field: it is read when sent and cleared when the sheet closes or the
// connection is added. It is never kept in the model, written to a log or put in a tooltip.
import { div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState } from "gpui-base";
import { typography, uiText, uiSize } from "herdr";
import { I } from "./account-controls.js";
import { AccountSheet } from "./account-sheet.js";
import { LinearModel, LINEAR_OPERATIONS, summaryLine } from "./linear-model.js";

// Sizes, in design pixels (uiSize scales them with the interface font).
const MARK = 28; // the provider mark in a row
const ROW_GAP = 12;
const COPY_GAP = 2;
const CHIP_RADIUS = 5;
const SPIN_SIZE = 13;
const SPIN_MS = 900;

const KEY_HELP = "Create a personal API key in Linear under Settings → Security & access.";

const clock = ms => {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
};

/**
 * The Linear connections sheet, opened from the Linear row of Settings → Account → Extension keys. The page that draws the
 * row owns one of these (`new LinearConnections(account)`) and hands it the sheet's life:
 *   show(cx)            the page became visible or the host is a new one: load the connections (cheap, repeatable)
 *   hostChanged()       forget everything about the old host
 *   summary()           { state: "loading"|"unavailable"|"attention"|"connected"|"empty", count, text } for the row's status
 *   open(kx, openerId)  Manage / Connect: open the sheet; the keyboard returns to `openerId` when it closes
 *   sheetOpen           true while any Linear sheet shows (the page sets its controls modal from it)
 *   overlay(t, cx)      the sheet to draw over the window, or null
 *   closeSheet(kx)      Escape or a close button: one step back (remove, manage, then the list, then closed)
 *   keyDown(e, kx)      true when it handled the key
 *   tick(cx)            from the 300 ms timer (spinner, waiting time, keyboard hand-over)
 *   close()             Settings closes
 * `LINEAR_OPERATIONS` lists the host operations it calls (a page's `requires`).
 */
export class LinearConnections {
  static operations = LINEAR_OPERATIONS;

  constructor(account) {
    this.account = account;
    this.model = new LinearModel({ host: () => account.host(), changed: () => this.changed() });
    this.sheet = new AccountSheet(account.controls);
    this.fields = null; // text inputs, made on first use
    this.focused = null; // the field that has the keyboard
    this.reveal = false; // the key / address is shown instead of dots
    this.listOpen = false; // the list sheet shows (a step sheet over it replaces it while a flow runs)
    this.listOpener = null; // the control that opened the list: gets the keyboard back when it closes
    this.opener = null; // the control inside the list that opened a step sheet: gets the keyboard back when the list returns
    this.pendingFocus = null; // { input } or { id }: where the keyboard goes once the sheet has been drawn
    this.stage = ""; // the sheet's current step, to move the keyboard when it changes
    this.copied = false;
  }

  // Window ---------------------------------------------------------------------

  start() {
    if (this.fields) return;
    const make = (placeholder, masked = false) => {
      const input = InputState.new({ placeholder });
      if (masked) input.set_masked(true);
      return input;
    };
    this.fields = {
      name: make("Optional, e.g. Work"),
      key: make("lin_api_…", true),
      browserName: make("Optional, e.g. Personal"),
      callback: make("http://127.0.0.1:…/oauth/callback?code=…", true),
    };
    for (const [id, input] of Object.entries(this.fields)) {
      input.on("focus", (_e, kx) => { this.focused = id; kx.notify(); });
      input.on("blur", (_e, kx) => { if (this.focused === id) this.focused = null; kx.notify(); });
    }
    this.fields.key.on("submit", (_e, kx) => this.submitKey(kx));
    this.fields.name.on("submit", () => this.fields.key.focus());
    this.fields.browserName.on("submit", (_e, kx) => this.startBrowser(kx));
    this.fields.callback.on("submit", (_e, kx) => this.paste(kx));
  }

  show() { this.model.load(); }

  hostChanged() {
    this.model.forget();
    this.scrub();
    this.listOpen = false;
    this.account.repaint();
  }

  close() {
    this.model.forget();
    this.scrub();
    this.listOpen = false;
  }

  /** What the Extension keys row says about Linear. */
  summary() {
    const { phase, connections } = this.model;
    if (phase === "idle" || phase === "loading") return { state: "loading", count: 0, text: "Checking…" };
    if (phase !== "ready") return { state: "unavailable", count: 0, text: "Unavailable" };
    const count = connections.length;
    if (count === 0) return { state: "empty", count, text: "Not connected" };
    if (!connections.some(item => item.state === "connected")) return { state: "attention", count, text: "Needs attention" };
    return { state: "connected", count, text: count === 1 ? "Connected" : `${count} connections` };
  }

  /** Open the sheet from the control `openerId`. */
  open(kx, openerId) {
    this.start();
    this.listOpener = openerId;
    this.listOpen = true;
    if (this.model.phase === "idle") this.model.load();
    kx.notify();
  }

  /** The model changed: clear what no sheet needs any more, and repaint. */
  changed() {
    this.scrub();
    this.account.repaint();
  }

  /** Secrets leave their fields as soon as nothing needs them. */
  scrub() {
    if (!this.fields) return;
    const flow = this.model.flow;
    const adding = flow?.kind === "add";
    if (!(adding && flow.step === "key")) { this.fields.key.set_value(""); }
    if (!(adding && flow.step === "waiting")) this.fields.callback.set_value("");
    if (!adding) { this.fields.name.set_value(""); this.fields.browserName.set_value(""); this.reveal = false; }
  }

  tick(cx) {
    const flow = this.model.flow;
    if (flow?.kind === "add" && flow.step === "waiting") this.account.repaint();
    const stage = flow ? `${flow.kind}:${flow.step ?? flow.id ?? ""}` : this.listOpen ? "list" : "";
    if (stage !== this.stage) {
      this.stage = stage;
      if (flow) this.pendingFocus = this.firstFocus(flow);
      else if (this.listOpen) {
        // Back in the list: the keyboard returns to the control that opened the step, else to "Add connection".
        if (this.opener) this.account.controls.restore(this.opener, cx);
        else this.pendingFocus = { id: "linear-add" };
        this.opener = null;
      } else if (this.listOpener) { this.account.controls.restore(this.listOpener, cx); this.listOpener = null; }
    }
    if (this.pendingFocus) {
      const target = this.pendingFocus;
      const handle = target.id ? this.account.controls.handles.get(target.id) : null;
      if (target.input) { target.input.focus(); this.pendingFocus = null; this.account.repaint(); }
      else if (handle) { handle.focus(); this.pendingFocus = null; this.account.repaint(); }
    }
  }

  /** Where the keyboard goes when a step of a sheet appears: its first field, else its main button. */
  firstFocus(flow) {
    if (flow.kind === "add") {
      if (flow.step === "key") return { input: this.fields.name };
      if (flow.step === "browser") return { input: this.fields.browserName };
      if (flow.step === "waiting") return flow.automatic ? { id: "linear-sheet-open" } : { input: this.fields.callback };
      if (flow.step === "failed") return { id: "linear-sheet-again" };
      return { id: "linear-choose-key" };
    }
    if (flow.kind === "remove") return { id: "linear-sheet-cancel" };
    return { id: "linear-sheet-close" };
  }

  // Keyboard -------------------------------------------------------------------

  get sheetOpen() { return this.listOpen || this.model.flow !== null; }

  /** Escape: one step back out of a sheet (a step sheet returns to the list); a request in flight cannot be closed. */
  closeSheet(kx) {
    const flow = this.model.flow;
    if (flow) {
      if (this.model.busy) return;
      if (flow.kind === "remove") this.model.openManage(flow.id);
      else this.model.closeFlow();
    } else if (this.listOpen) this.listOpen = false;
    else return;
    kx.stop_propagation();
    kx.notify();
  }

  keyDown() { return false; }

  // Actions --------------------------------------------------------------------

  openAdd(id, kx) { this.opener = id; this.model.openAdd(); kx.notify(); }

  submitKey(kx) {
    this.model.submitKey({ name: this.fields.name.value(), key: this.fields.key.value() }).then(() => this.account.repaint());
    kx.notify();
  }

  startBrowser(kx) {
    const name = this.fields.browserName.value();
    // The answer comes after the event is over: open the address from the task's own context, not the event's.
    kx.spawn(async task => {
      const url = await this.model.startBrowser({ name });
      if (url) { this.copied = false; task.open_url(url); }
      task.notify();
    });
    kx.notify();
  }

  paste(kx) {
    const address = this.fields.callback.value();
    this.model.pasteCallback(address).then(() => this.account.repaint());
    kx.notify();
  }

  // Pieces ---------------------------------------------------------------------

  mark(t, size = MARK) {
    return div().flex_none().w(uiSize(size)).h(uiSize(size)).rounded(uiSize(7)).bg(t.raised).border_1().border_color(t.border)
      .flex().items_center().justify_center().text_size(uiText.body).font_weight(typography("weights").label).text_color(t.foreground).child("L");
  }

  toneColor(t, tone) {
    return tone === "good" ? t.done : tone === "warn" ? t.working : tone === "error" ? t.blocked : t.dim;
  }

  chip(t, text, tone) {
    const color = this.toneColor(t, tone);
    return div().flex_none().px(uiSize(6)).py(uiSize(2)).rounded(uiSize(CHIP_RADIUS)).border_1().border_color(color).text_size(uiText.caption)
      .text_color(color).whitespace_nowrap().child(text);
  }

  /** The mockup's good status: a green check and the word on a green tint (as the Extension keys row). */
  connectedChip(t, connection) {
    const green = /^#[0-9a-f]{6}$/iu.test(t.ansi2) ? `${t.ansi2}26` : t.ansi2;
    return h_flex().id(`linear-ok-${connection.id}`).flex_none().gap(uiSize(4)).items_center().px(uiSize(6)).py(uiSize(2)).rounded(uiSize(CHIP_RADIUS))
      .bg(green).text_color(t.ansi2).text_size(uiText.secondary).whitespace_nowrap()
      .child(svg(I("check")).size(uiSize(11)).flex_none())
      .child(connection.stateLabel);
  }

  spinner(t) {
    return svg("mods/workspace-chrome/spinner.svg").size(uiSize(SPIN_SIZE)).flex_none().text_color(t.working).spin(SPIN_MS);
  }

  hint(t, text, tone = "dim") {
    const color = tone === "error" ? t.blocked : tone === "ok" ? t.done : tone === "warn" ? t.working : t.muted;
    return div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(color).child(text);
  }

  // The list ---------------------------------------------------------------------

  connectionRow(t, connection) {
    const controls = this.account.controls;
    const summary = summaryLine(connection);
    const state = connection.state === "connected" ? this.connectedChip(t, connection) : this.chip(t, connection.stateLabel, connection.tone);
    return h_flex().w_full().min_h(uiSize(52)).px(uiSize(12)).py(uiSize(10)).gap(uiSize(ROW_GAP)).items_center()
      .child(h_flex().flex_grow(1).flex_basis(200).min_w(0).gap(uiSize(ROW_GAP)).items_center()
        .child(this.mark(t))
        .child(v_flex().flex_grow(1).min_w(0).gap(uiSize(COPY_GAP))
          .child(h_flex().gap(uiSize(8)).items_center().min_w(0)
            .child(div().id(`linear-name-${connection.id}`).min_w(0).text_size(uiText.body).font_weight(typography("weights").medium).text_color(t.foreground).truncate().tooltip(connection.name).child(connection.name))
            .child(state)
            .when(connection.isDefault, el => el.child(this.chip(t, "Default", "dim"))))
          .child(div().id(`linear-sum-${connection.id}`).text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(summary || connection.method))))
      .child(h_flex().flex_none().gap(uiSize(ROW_GAP)).items_center()
        .child(controls.button(t, `linear-manage-${connection.id}`, "Manage", (_e, kx) => { this.opener = `linear-manage-${connection.id}`; this.model.openManage(connection.id); kx.notify(); }, { wide: true })));
  }

  noticeBar(t) {
    const notice = this.model.notice;
    if (!notice) return null;
    const color = notice.tone === "ok" ? t.done : notice.tone === "warn" ? t.working : t.blocked;
    return h_flex().w_full().gap(uiSize(ROW_GAP)).items_start().px(uiSize(16)).py(uiSize(10)).rounded(uiSize(11)).border_1().border_color(color).bg(t.surface)
      .child(div().flex_grow(1).flex_basis(160).min_w(0).text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.foreground).child(notice.text))
      .child(this.account.controls.iconButton(t, "linear-notice-close", "x", "Dismiss", (_e, kx) => { this.model.dismissNotice(); kx.notify(); }));
  }

  /** The list sheet: the named connections (or why they cannot be shown), the notice of the last change, Add connection. */
  listSheet(t) {
    const { model } = this;
    const controls = this.account.controls;
    const close = this.button(t, "linear-list-done", "Close", (_e, kx) => this.closeSheet(kx));
    const retry = this.button(t, "linear-retry", "Try again", (_e, kx) => { model.load(); kx.notify(); }, { primary: true });
    const problem = (title, text) => this.frame(t, "Linear connections", [
      div().text_size(uiText.body).font_weight(typography("weights").medium).text_color(t.foreground).child(title), this.hint(t, text),
    ], [close, retry], "linear-list");
    if (model.phase === "idle" || model.phase === "loading") {
      return this.frame(t, "Linear connections", [this.pending(t, "Reading Linear connections…")], [close], "linear-list");
    }
    if (model.phase === "failed") return problem("Could not read the Linear connections", model.problem?.message);
    if (model.phase === "missing") {
      return problem("Linear is not set up for this Pi",
        "This Pi has no Linear extension that manages connections here. Install the pi-agent-linear extension in this Pi's agent folder, then try again.");
    }
    if (model.phase === "broken") {
      return problem("The Linear extension cannot be used here", `${model.problem?.message ?? "Its connection manager could not be loaded."} Update the Linear extension on this machine.`);
    }
    if (model.phase === "unavailable") return problem("Linear's connections cannot be read", model.problem?.message ?? "Linear's connection files on this machine cannot be read.");
    const rows = model.connections;
    const list = rows.length
      ? rows.map(connection => this.connectionRow(t, connection))
      : [h_flex().w_full().min_h(uiSize(52)).px(uiSize(12)).py(uiSize(12)).gap(uiSize(ROW_GAP)).items_center()
        .child(this.mark(t))
        .child(v_flex().flex_grow(1).min_w(0).gap(uiSize(COPY_GAP))
          .child(div().text_size(uiText.body).text_color(t.foreground).child("No Linear connections yet"))
          .child(this.hint(t, "Add one so Pi can read and update your Linear issues.")))];
    const box = v_flex().w_full().rounded(uiSize(9)).border_1().border_color(t.border).bg(t.surface)
      .children(list.map((row, at) => (at === 0 ? row : v_flex().w_full().border_t(1).border_color(t.border).child(row))));
    const notice = this.noticeBar(t);
    return this.frame(t, "Linear connections", [
      ...(notice ? [notice] : []),
      box,
      this.hint(t, `Saved on ${this.place}. Each Pi session selects one connection; removing a connection never changes which one another session selected.`),
    ], [close, controls.button(t, "linear-add", "Add connection", (_e, kx) => this.openAdd("linear-add", kx), { primary: true, icon: "plus", behind: false })], "linear-list");
  }

  // Sheets -----------------------------------------------------------------------

  /** The sheet over the whole window (the shared AccountSheet: scrim, panel, header, body, actions). */
  overlay(t) {
    if (!this.sheetOpen) return null;
    this.start();
    const flow = this.model.flow;
    if (!flow) return this.listSheet(t);
    return flow.kind === "add" ? this.addSheet(t, flow) : flow.kind === "remove" ? this.removeSheet(t, flow) : this.manageSheet(t, flow);
  }

  get place() { return this.account.pi.model.choice?.machine ?? "this computer"; }

  /** One panel of the sheet: its title, the body's items and the buttons. The close button does what Escape does. */
  frame(t, title, body, actions, id = "linear-sheet", icon = "user") {
    return this.sheet.render(t, { id, title, icon, body, actions, onClose: kx => this.closeSheet(kx) });
  }

  button(t, id, label, act, options = {}) { return this.account.controls.button(t, id, label, act, { behind: false, ...options }); }

  /** A labelled text field; `eye` adds the show/hide toggle of a secret; the error sits right under the field it is about. */
  fieldBlock(t, { id, label, input, error = null, eye = false, help = null }) {
    const controls = this.account.controls;
    return v_flex().w_full().gap(uiSize(4))
      .child(div().text_size(uiText.secondary).text_color(t.muted).child(label))
      .child(h_flex().w_full().gap(uiSize(4)).items_center()
        .child(div().flex_grow(1).min_w(0).child(controls.field(t, input, { error: Boolean(error), focused: this.focused === id })))
        .when(eye, el => el.child(controls.iconButton(t, `linear-eye-${id}`, this.reveal ? "eye-off" : "eye", this.reveal ? "Hide" : "Show", (_e, kx) => {
          this.reveal = !this.reveal;
          this.fields.key.set_masked(!this.reveal);
          this.fields.callback.set_masked(!this.reveal);
          kx.notify();
        }, { behind: false }))))
      .when(Boolean(error), el => el.child(this.hint(t, error, "error")))
      .when(Boolean(help) && !error, el => el.child(this.hint(t, help)));
  }

  pending(t, text) {
    return h_flex().gap(uiSize(8)).items_center().child(this.spinner(t)).child(this.hint(t, text));
  }

  option(t, id, title, about, act) {
    return this.account.controls.focusable(t, h_flex().w_full().gap(uiSize(8)).p(uiSize(8)).items_center().rounded(uiSize(7)).bg(t.raised).cursor_pointer()
      .hover(s => s.bg(t.hover))
      .child(v_flex().flex_grow(1).min_w(0).gap(uiSize(COPY_GAP))
        .child(div().text_size(uiText.body).text_color(t.foreground).child(title))
        .child(div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(about)))
      .child(svg(I("chevron-right")).size(uiSize(14)).flex_none().text_color(t.muted)), id, act, { behind: false })
      .border_color(t.border);
  }

  addSheet(t, flow) {
    const { model } = this;
    const back = this.button(t, "linear-sheet-back", "Back", (_e, kx) => { model.backToChoice(); kx.notify(); }, { icon: "chevron-left", enabled: !flow.busy });
    const cancel = this.button(t, "linear-sheet-cancel", "Cancel", (_e, kx) => this.closeSheet(kx));
    if (flow.step === "choose") {
      return this.frame(t, "Add a Linear connection", [
        this.hint(t, `Choose how to connect. The connection is saved on ${this.place}.`),
        this.option(t, "linear-choose-key", "Personal API key", "Paste a key you created in Linear.", (_e, kx) => { model.chooseMethod("key"); kx.notify(); }),
        this.option(t, "linear-choose-browser", "Sign in with Linear", "Approve access in your browser; Linear sends you back here.", (_e, kx) => { model.chooseMethod("browser"); kx.notify(); }),
      ], [cancel]);
    }
    if (flow.step === "key") {
      return this.frame(t, "Add a personal API key", [
        this.hint(t, KEY_HELP),
        this.fieldBlock(t, { id: "name", label: "Name", input: this.fields.name, help: "Shown in the list. Left empty, it is taken from your Linear workspace." }),
        this.fieldBlock(t, { id: "key", label: "Personal API key", input: this.fields.key, eye: true, error: flow.error }),
        ...(flow.busy ? [this.pending(t, "Checking the key with Linear…")] : [this.hint(t, `The key is checked with Linear, then saved on ${this.place}. It is not shown again.`)]),
      ], [back, this.button(t, "linear-sheet-submit", flow.busy ? "Checking…" : "Add connection", (_e, kx) => this.submitKey(kx), { primary: true, enabled: !flow.busy })], "linear-sheet", "key");
    }
    if (flow.step === "browser") {
      return this.frame(t, "Sign in with Linear", [
        this.fieldBlock(t, { id: "browserName", label: "Name", input: this.fields.browserName, help: "Shown in the list. Left empty, it is taken from your Linear workspace.", error: flow.error }),
        ...(flow.busy ? [this.pending(t, "Starting the sign-in…")]
          : [this.hint(t, "Your browser opens Linear's approval page. If it opens on a different computer than the one Pi runs on, copy the address it ends on and paste it here.")]),
      ], [back, this.button(t, "linear-sheet-submit", flow.busy ? "Starting…" : "Open browser", (_e, kx) => this.startBrowser(kx), { primary: true, enabled: !flow.busy })]);
    }
    if (flow.step === "waiting") {
      const waited = clock(model.now() - flow.startedAt);
      return this.frame(t, "Sign in with Linear", [
        flow.automatic
          ? this.pending(t, `Waiting for the browser… ${waited}`)
          : this.hint(t, "The return page cannot reach this computer's sign-in listener. Approve access in your browser, then paste the address it ends on."),
        h_flex().gap(uiSize(8)).flex_wrap()
          .child(this.button(t, "linear-sheet-open", "Open browser again", (_e, kx) => kx.open_url(flow.url)))
          .child(this.button(t, "linear-sheet-copy", this.copied ? "Link copied" : "Copy link", (_e, kx) => { kx.write_to_clipboard(flow.url); this.copied = true; kx.notify(); })),
        this.fieldBlock(t, {
          id: "callback", label: flow.automatic ? "The browser did not come back? Paste the address it ends on" : "Address the browser ends on",
          input: this.fields.callback, eye: true, error: flow.error,
          help: "It starts with http and contains the code Linear issued. Both stay on this machine.",
        }),
        ...(flow.pasting ? [this.pending(t, "Checking the address with Linear…")] : []),
      ], [cancel, this.button(t, "linear-sheet-submit", flow.pasting ? "Checking…" : "Use address", (_e, kx) => this.paste(kx), { primary: !flow.automatic, enabled: !flow.pasting })]);
    }
    return this.frame(t, "Sign-in did not finish", [this.hint(t, flow.error, "error"), this.hint(t, "Your existing connections are unchanged.")],
      [this.button(t, "linear-sheet-done", "Close", (_e, kx) => this.closeSheet(kx)),
        this.button(t, "linear-sheet-again", "Try again", (_e, kx) => { model.tryAgain(); kx.notify(); }, { primary: true })]);
  }

  line(t, label, value) {
    return h_flex().w_full().gap(uiSize(ROW_GAP)).items_start()
      .child(div().flex_none().w(uiSize(96)).text_size(uiText.secondary).text_color(t.muted).child(label))
      .child(div().flex_grow(1).min_w(0).text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.foreground).child(value));
  }

  manageSheet(t, flow) {
    const connection = this.model.connection(flow.id);
    const close = this.button(t, "linear-sheet-done", "Close", (_e, kx) => this.closeSheet(kx));
    if (!connection) return this.frame(t, "Connection", [this.hint(t, "This connection is no longer on this machine.")], [close]);
    const capabilities = connection.capabilities.map(item => h_flex().gap(uiSize(8)).items_center()
      .child(svg(item.on ? "mods/workspace-chrome/check.svg" : "mods/workspace-chrome/minus.svg").size(uiSize(13)).flex_none().text_color(item.on ? t.done : t.dim))
      .child(div().text_size(uiText.secondary).text_color(item.on ? t.foreground : t.dim).child(item.label)));
    return this.frame(t, connection.name, [
      v_flex().w_full().gap(uiSize(6))
        .child(this.line(t, "Account", connection.person ?? "Not known"))
        .child(this.line(t, "Workspace", connection.workspace ?? "Not known"))
        .child(this.line(t, "Method", connection.method))
        .child(this.line(t, "Status", connection.stateLabel))
        .when(connection.isDefault, el => el.child(this.line(t, "Default", "Used by new sessions that do not choose a connection"))),
      v_flex().w_full().gap(uiSize(4)).p(uiSize(12)).rounded(uiSize(7)).border_1().border_color(t.border).bg(t.surface)
        .child(div().text_size(uiText.secondary).font_weight(typography("weights").medium).text_color(t.muted).pb(uiSize(2)).child("What it can do"))
        .children(capabilities),
    ], [this.button(t, "linear-remove", "Remove…", (_e, kx) => { this.model.askRemove(connection.id); kx.notify(); }, { danger: true }), close]);
  }

  removeSheet(t, flow) {
    const connection = this.model.connection(flow.id);
    const cancel = this.button(t, "linear-sheet-cancel", "Cancel", (_e, kx) => this.closeSheet(kx), { enabled: !flow.busy });
    if (!connection) return this.frame(t, "Remove connection", [this.hint(t, "This connection is no longer on this machine.")], [cancel]);
    const revoke = flow.mode === "revoke";
    return this.frame(t, `Remove “${connection.name}”?`, [
      this.hint(t, `It is removed from ${this.place}. A session that selected it stops working until it selects another connection; no session's selection is changed.`),
      ...(connection.canRevoke ? [this.account.controls.segmented(t, "linear-remove-mode",
        [{ value: "forget", label: "Remove here only" }, { value: "revoke", label: "Also revoke at Linear" }], flow.mode,
        (value, kx) => { this.model.setRemoveMode(value); kx.notify(); }, { behind: false })] : []),
      this.hint(t, revoke
        ? "Linear is asked to revoke the access first. If it refuses or does not answer, the connection is still removed here and you are told."
        : "Access at the provider is not revoked: the key or token keeps working until you revoke it in Linear."),
      ...(flow.busy ? [this.pending(t, revoke ? "Revoking and removing…" : "Removing…")] : []),
      ...(flow.error ? [this.hint(t, flow.error, "error")] : []),
    ], [cancel, this.button(t, "linear-sheet-submit", flow.busy ? "Removing…" : "Remove", (_e, kx) => { this.model.confirmRemove().then(() => this.account.repaint()); kx.notify(); }, { danger: true, enabled: !flow.busy })], "linear-sheet", "shield");
  }
}

