// Settings → Account → Model providers: every model provider Pi can sign in to, with what is configured and where it
// comes from, and the sheets to connect, replace or remove a credential. Pi does all of it (the settings service drives
// Pi's own ModelRuntime); this page draws what the service says and sends what the person types. A typed key goes into
// one request and is cleared from its field at once (see account-provider-model.js).
import { div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input } from "gpui-base";
import { typography, run, uiText, uiSize } from "herdr";
import { AccountSheet } from "./account-sheet.js";
import { I, ICON } from "./account-controls.js";
import { logoFor } from "./account-logos.js";
import { isAccountSection } from "./account-model.js";
import { ProviderModel, OPERATIONS, FILTERS, monogram, methodSummary, statusView } from "./account-provider-model.js";

// Sizes, in design pixels (uiSize scales them with the interface font).
const MARK = 32; // the provider's marker (the mockup's 32)
const MARK_ICON = 18; // a logo inside the marker
const ROW_MIN = 52; // a provider row's height (the mockup's --row)
const SECTION_GAP = 22; // between groups (the mockup's 22)
const TOOLS_GAP = 8; // between the search field, the filter and reload
const TOOLS_BELOW = 16; // under the tools
const SEARCH_WIDTH = 420; // the search field's widest
const COPY_GAP = 2; // between the lines of a row's text
const NOTICE_MS = 6000; // how long the last thing that happened stays on screen

/** A theme colour at low opacity, for a status chip's fill (theme colours are #rrggbb). */
const tint = (color, alpha = "26") => (typeof color === "string" && color.length === 7 ? color + alpha : color);

const clock = ms => {
  const total = Math.max(0, Math.round(ms / 1000));
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
};

export class ModelProvidersPage {
  static info = { id: "models", title: "Model providers", requires: OPERATIONS };

  constructor(account) {
    this.account = account;
    this.controls = account.controls;
    this.sheetKit = new AccountSheet(account.controls);
    this.model = new ProviderModel({ host: () => account.host(), changed: () => account.repaint() });
    this.search = null;
    this.searchFocused = false;
    this.secret = null; // the one masked field every key and code goes through
    this.plain = null; // the one plain field for text prompts
    this.revealed = false;
    this.copied = 0; // when the device code was copied (milliseconds), for the "Copied" label
    this.shownPrompt = null; // the prompt the fields were last reset for
    this.focusNext = null; // the field that takes the keyboard on the next tick
    this.shownPhase = null; // the sign-in phase the sheet's keyboard focus was last placed for
    this.wasOpen = false; // a sheet was open at the last tick
    this.fieldFocused = false;
    this.shownNotice = null;
    this.lastSecond = null;
  }

  // Life cycle ---------------------------------------------------------------

  /** Settings opened: the inputs cannot be made while rendering, so they are made here. */
  start() {
    this.search = InputState.new({ placeholder: "Find a provider…" });
    this.search.on("change", () => this.model.setSearch(this.search.value()));
    this.search.on("focus", (_e, kx) => { this.searchFocused = true; kx.notify(); });
    this.search.on("blur", (_e, kx) => { this.searchFocused = false; kx.notify(); });
    this.secret = InputState.new({ placeholder: "Paste credential…" });
    this.secret.set_masked(true);
    this.secret.on("submit", (_e, kx) => this.submit(kx));
    this.plain = InputState.new({ placeholder: "" });
    this.plain.on("submit", (_e, kx) => this.submit(kx));
    for (const field of [this.secret, this.plain]) {
      field.on("focus", (_e, kx) => { this.fieldFocused = true; kx.notify(); });
      field.on("blur", (_e, kx) => { this.fieldFocused = false; kx.notify(); });
    }
  }

  show() {
    if (this.model.status === "idle" || this.model.status === "failed") this.model.load();
  }

  hostChanged() {
    this.clearInputs();
    this.model.hostChanged();
  }

  close() { this.model.dropFlow(); this.clearInputs(); }

  get sheetOpen() { return this.model.flow !== null; }

  clearInputs() {
    this.secret?.set_value("");
    this.plain?.set_value("");
    this.secret?.set_masked(true);
    this.revealed = false;
    this.fieldFocused = false;
    this.shownPrompt = null;
  }

  /** Close the sheet: nothing typed is kept, the keyboard goes back to the button that opened it. */
  closeSheet(kx) {
    const opener = this.model.close();
    this.clearInputs();
    if (opener) this.controls.restore(opener, kx);
  }

  keyDown(event, kx) {
    if (!this.sheetOpen || event.key !== "escape") return false;
    this.closeSheet(kx);
    kx.notify();
    kx.stop_propagation();
    return true;
  }

  /** The window's timer: expire a device code, move the keyboard into a new question, repaint what moves. */
  tick() {
    const model = this.model;
    model.tick();
    // Only the page that is on screen moves the keyboard or asks for repaints.
    if (!isAccountSection(this.account.view.section) || this.account.current(this.account.view.section) !== this) return;
    if (this.focusNext) {
      const field = this.focusNext;
      this.focusNext = null;
      if (this.sheetOpen) { field.focus(); this.fieldFocused = true; this.account.repaint(); }
    }
    const prompt = model.view()?.prompts[0] ?? null;
    const key = prompt ? `${model.flow.operation.id}:${prompt.requestId}` : null;
    if (key !== this.shownPrompt) {
      // A new question: the fields start empty, and the keyboard goes to the one that answers it.
      this.secret.set_value("");
      this.plain.set_value("");
      this.secret.set_masked(true);
      this.revealed = false;
      this.shownPrompt = key;
      if (prompt) this.controls.wanted = null; // the sheet's first button no longer wants the keyboard
      // A field can take the keyboard only once it has been drawn: do it on the next tick, after the repaint below.
      if (prompt?.promptType === "secret" || prompt?.promptType === "manual_code") this.focusNext = this.secret;
      else if (prompt?.promptType === "text") this.focusNext = this.plain;
      else if (prompt) this.controls.restore(`acct-opt-${prompt.options?.[0]?.id}`);
      else if (this.sheetOpen) this.controls.restore("acct-sheet-first"); // the question went away: so did what had the keyboard
      this.account.repaint();
    }
    // The sheet went away without a click on its own close (a sign-in connected, a key was removed): the keyboard goes
    // back to the button that opened it.
    if (this.wasOpen && !this.sheetOpen && model.lastOpener) this.controls.restore(model.lastOpener);
    this.wasOpen = this.sheetOpen;
    const phase = model.phase();
    if (this.sheetOpen && phase !== this.shownPhase && !prompt) this.controls.restore("acct-sheet-first"); // failed, expired, cancelled, connected
    this.shownPhase = this.sheetOpen ? phase : null;
    const moving = phase === "waiting" || phase === "starting" || (this.copied && model.now() - this.copied < 2000);
    const second = moving ? Math.floor(model.now() / 1000) : null;
    if (second !== this.lastSecond) { this.lastSecond = second; this.account.repaint(); }
    const notice = model.currentNotice(NOTICE_MS);
    if (notice !== this.shownNotice) { this.shownNotice = notice; this.account.repaint(); }
  }

  /** Enter in a field, or the sheet's main button: send what is typed for the first open question. */
  submit(kx) {
    const model = this.model;
    const prompt = model.view()?.prompts[0];
    if (!prompt) return;
    const secret = prompt.promptType === "secret" || prompt.promptType === "manual_code";
    const field = secret ? this.secret : this.plain;
    const value = field.value();
    if (value.trim() === "" && prompt.promptType !== "text") return;
    field.set_value(""); // out of the window before it is sent
    this.revealed = false;
    this.secret.set_masked(true);
    model.respond(prompt.requestId, secret ? value.trim() : value);
    kx.notify();
  }

  // The list -----------------------------------------------------------------

  marker(t, provider) {
    const logo = logoFor(provider.id);
    return div().w(uiSize(MARK)).h(uiSize(MARK)).flex_none().flex().items_center().justify_center().rounded(uiSize(7))
      .border_1().border_color(t.border).bg(t.raised).text_color(t.muted)
      .child(logo
        ? svg(I(logo)).size(uiSize(MARK_ICON)).text_color(t.muted)
        : div().text_size(uiText.secondary).font_weight(typography("weights").label).child(monogram(provider)));
  }

  statusCell(t, provider) {
    const view = statusView(provider);
    if (view.kind === "none") return div().text_size(uiText.body).text_color(t.muted).whitespace_nowrap().child(view.label);
    if (!view.good) return div().text_size(uiText.body).text_color(t.muted).whitespace_nowrap().child(view.label);
    return h_flex().gap(uiSize(6)).items_center().justify_end().flex_wrap()
      .child(h_flex().gap(uiSize(4)).items_center().px(uiSize(6)).py(uiSize(2)).rounded(uiSize(5)).bg(tint(t.done)).text_color(t.done).whitespace_nowrap().text_size(uiText.body)
        .child(svg(I("check")).size(uiSize(ICON - 2)).flex_none())
        .child(view.label))
      .when(view.unverified, el => el.child(div().text_size(uiText.secondary).text_color(t.muted).whitespace_nowrap().tooltip("Pi stores the key without checking it with the provider.").child("Unverified")));
  }

  row(t, provider) {
    const configured = provider.status?.configured === true;
    const id = `acct-prov-${provider.id}`;
    const act = (_e, kx) => { this.model.open(provider.id, id); this.controls.restore("acct-sheet-first", kx); kx.notify(); };
    return h_flex().w_full().min_h(uiSize(ROW_MIN)).px(uiSize(16)).py(uiSize(10)).gap(uiSize(12)).items_center().flex_wrap()
      .child(h_flex().flex_grow(1).flex_basis(190).min_w(0).gap(uiSize(12)).items_center()
        .child(this.marker(t, provider))
        .child(v_flex().min_w(0).gap(uiSize(COPY_GAP))
          .child(div().text_size(uiText.body).font_weight(typography("weights").label).text_color(t.foreground).truncate().child(provider.name))
          .child(div().text_size(uiText.secondary).text_color(t.muted).truncate().child(methodSummary(provider)))))
      .child(div().flex_none().max_w_full().child(this.statusCell(t, provider)))
      .child(this.controls.button(t, id, configured ? "Manage" : "Connect", act, { wide: true }));
  }

  group(t, title, providers) {
    return v_flex().w_full()
      .child(this.account.view.heading(t, title, providers.length))
      .child(this.account.view.card(t, providers.map(provider => this.row(t, provider))));
  }

  tools(t) {
    const find = h_flex().flex_grow(1).flex_basis(120).min_w(0).max_w(uiSize(SEARCH_WIDTH)).h(uiSize(30)).px(uiSize(8)).gap(uiSize(6)).items_center()
      .rounded(uiSize(6)).border_1().border_color(this.searchFocused ? t.accent : t.border).bg(t.background)
      .child(svg(I("search")).size(uiSize(ICON)).flex_none().text_color(t.muted))
      .child(Input.new(this.search).flex_1().min_w(0).text_size(uiText.body).text_color(t.foreground));
    return h_flex().w_full().gap(uiSize(TOOLS_GAP)).items_center().flex_wrap().mb(uiSize(TOOLS_BELOW))
      .child(find)
      .child(this.controls.segmented(t, "acct-filter", FILTERS, this.model.filter, (value, kx) => { this.model.setFilter(value); kx.notify(); }))
      .child(this.controls.iconButton(t, "acct-reload", "refresh", "Reload providers: reads Pi's configuration and extensions again", (_e, kx) => { this.model.load({ refresh: true }); kx.notify(); }));
  }

  /** What just happened, in place, for a few seconds. */
  noticeLine(t) {
    const text = this.model.currentNotice(NOTICE_MS);
    if (!text) return null;
    return h_flex().id("acct-notice").w_full().gap(uiSize(8)).items_center().px(uiSize(12)).py(uiSize(8)).mb(uiSize(TOOLS_BELOW)).rounded(uiSize(8)).bg(t.surface).border_1().border_color(t.border)
      .child(svg(I("check")).size(uiSize(ICON)).flex_none().text_color(t.done))
      .child(div().flex_1().min_w(0).text_size(uiText.body).text_color(t.foreground).child(text));
  }

  warningLine(t) {
    if (!this.model.warnings.includes("EXTENSIONS_FAILED_TO_LOAD")) return null;
    return div().w_full().px(uiSize(12)).py(uiSize(8)).mb(uiSize(TOOLS_BELOW)).rounded(uiSize(8)).bg(t.surface).border_1().border_color(t.border).text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted)
      .child("An extension failed to load, so the providers it adds are missing. Pi's own providers are listed.");
  }

  render(t) {
    const model = this.model;
    const items = [];
    if (model.status === "idle" || model.status === "loading") {
      items.push(this.account.message(t, "Loading providers…", "Asking Pi on this machine which providers it can sign in to."));
      return items;
    }
    if (model.status === "failed") {
      items.push(this.account.message(t, "Could not list the providers", model.error?.text,
        [this.controls.button(t, "acct-retry", "Try again", (_e, kx) => { model.load(); kx.notify(); }, { primary: true })]));
      return items;
    }
    items.push(this.tools(t));
    const notice = this.noticeLine(t);
    if (notice) items.push(notice);
    const warning = this.warningLine(t);
    if (warning) items.push(warning);
    const { groups } = model.visible;
    if (groups.length === 0) {
      items.push(this.account.message(t, "No matching providers", model.search || model.filter !== "all" ? "Try a different search, or show all providers." : "Pi lists no providers."));
    }
    groups.forEach((group, index) => items.push(this.group(t, group.title, group.providers).mb(index === groups.length - 1 ? 0 : uiSize(SECTION_GAP))));
    return items;
  }

  // The sheet ----------------------------------------------------------------

  /** The sheet over the whole window while a provider is being connected, managed or signed out. */
  overlay(t, cx) {
    const flow = this.model.flow;
    if (!flow) return null;
    const provider = this.model.provider(flow.providerId);
    if (!provider) return null;
    const close = (_e, kx) => { this.closeSheet(kx); kx.notify(); };
    const spec = this.sheetSpec(t, provider, flow, close, cx);
    return this.sheetKit.render(t, { id: "acct-sheet", title: spec.title, icon: spec.icon, body: spec.body, actions: spec.actions, onClose: kx => close(null, kx) });
  }

  text(t, content, { muted = true } = {}) {
    return div().text_size(uiText.body).line_height(typography("settings.label").lineHeight).text_color(muted ? t.muted : t.foreground).child(content);
  }

  errorText(t, text) {
    return div().id("acct-sheet-error").text_size(uiText.body).line_height(typography("settings.label").lineHeight).text_color(t.blocked).child(text);
  }

  cancel(t, close, label = "Cancel") {
    return this.controls.button(t, "acct-sheet-first", label, close, { behind: false });
  }

  waiting(t, text, since) {
    const elapsed = since ? ` ${clock(this.model.now() - since)}` : "";
    return h_flex().gap(uiSize(8)).items_center().text_size(uiText.body).text_color(t.muted)
      .child(svg(I("refresh")).size(uiSize(ICON)).flex_none())
      .child(div().id("acct-waiting").child(`${text}${elapsed}`));
  }

  card(t, ...children) {
    return v_flex().w_full().gap(uiSize(6)).p(uiSize(12)).rounded(uiSize(7)).border_1().border_color(t.border).bg(t.surface).children(children);
  }

  sheetSpec(t, provider, flow, close, cx) {
    const model = this.model;
    const view = statusView(provider);
    const name = provider.name;
    const back = (_e, kx) => { model.back(); this.controls.restore("acct-sheet-first", kx); kx.notify(); };
    const error = flow.error ? [this.errorText(t, flow.error)] : [];
    switch (flow.mode) {
      case "manage": {
        const remove = provider.canLogout
          ? [this.controls.button(t, "acct-remove", view.kind === "stored-key" ? "Remove key" : "Sign out", (_e, kx) => { model.askRemove(); this.controls.restore("acct-sheet-first", kx); kx.notify(); }, { danger: true, behind: false })]
          : [];
        return {
          title: name, icon: "user",
          body: [this.card(t, div().child(this.statusCell(t, provider)), this.text(t, view.note))],
          actions: [this.cancel(t, close, "Done"), ...remove,
            this.controls.button(t, "acct-change", view.kind === "outside" ? "Add stored credential" : "Replace or change method", (_e, kx) => { model.change(); this.controls.restore("acct-sheet-first", kx); kx.notify(); }, { primary: true, behind: false })],
        };
      }
      case "methods":
        return {
          title: name, icon: "user",
          body: [
            this.text(t, `Choose how to connect to ${name}.${view.kind !== "none" ? " The existing connection stays until the new credential is saved." : ""}`),
            ...error,
            ...(provider.methods.length === 0 ? [this.text(t, "Pi lists no sign-in method for this provider.")] : []),
            ...provider.methods.map((method, index) => this.methodButton(t, method, index)),
          ],
          actions: [flow.mode === "methods" && view.kind !== "none" ? this.cancel(t, back, "Back") : this.cancel(t, close)],
        };
      case "remove": {
        const key = view.kind === "stored-key";
        const label = key ? "Remove key" : "Sign out";
        return {
          title: key ? "Remove saved key" : `Sign out of ${name}`, icon: "shield",
          body: [this.text(t, `Pi removes the stored ${key ? "key" : "connection"} from this machine. Environment variables and model configuration stay as they are. Access at the provider is not revoked.`), ...error],
          actions: [this.cancel(t, back, "Cancel"),
            flow.busy
              ? this.controls.button(t, "acct-removing", "Removing…", () => {}, { enabled: false, why: "Removing…" })
              : this.controls.button(t, "acct-confirm-remove", label, (_e, kx) => { model.remove(); kx.notify(); }, { primary: true, behind: false })],
        };
      }
      default:
        return this.signInSpec(t, provider, flow, close, back, cx);
    }
  }

  methodButton(t, method, index) {
    const icon = method.type === "api_key" ? "key" : "external-link";
    const hint = method.type === "api_key" ? "API key" : "Browser or device sign-in";
    const act = (_e, kx) => { this.model.begin(method); this.controls.restore("acct-sheet-first", kx); kx.notify(); };
    const body = h_flex().w_full().gap(uiSize(8)).p(uiSize(8)).items_center()
      .child(svg(I(icon)).size(uiSize(ICON)).flex_none().text_color(method.canLogin ? t.accent : t.dim))
      .child(v_flex().flex_1().min_w(0).gap(uiSize(COPY_GAP))
        .child(div().text_size(uiText.body).text_color(method.canLogin ? t.foreground : t.dim).child(method.name || hint))
        .child(div().text_size(uiText.secondary).text_color(t.muted).child(method.canLogin ? hint : "Pi lists this method but gives Herdr nothing to run for it")))
      .child(svg(I("chevron-right")).size(uiSize(ICON)).flex_none().text_color(t.dim));
    const id = `acct-method-${index}`;
    if (!method.canLogin) return body.rounded(uiSize(7)).border_1().border_color(t.border).opacity(0.6);
    return this.controls.focusable(t, body, id, act, { behind: false }).rounded(uiSize(7)).border_color(t.border).cursor_pointer().hover(s => s.bg(t.hover));
  }

  /** The step of an open sign-in, from what Pi has asked or shown so far. */
  signInSpec(t, provider, flow, close, back, cx) {
    const model = this.model;
    const phase = model.phase();
    const name = provider.name;
    const isKey = flow.method?.type === "api_key";
    const title = isKey ? name : `Sign in to ${name}`;
    const icon = isKey ? "key" : "user";
    const retry = (_e, kx) => { model.begin(flow.method); this.controls.restore("acct-sheet-first", kx); kx.notify(); };
    const tryAgain = () => this.controls.button(t, "acct-retry-signin", "Try again", retry, { primary: true, behind: false });
    if (!flow.operation) {
      return { title, icon, body: [...(flow.error ? [this.errorText(t, flow.error)] : [this.waiting(t, "Starting…")])], actions: [this.cancel(t, back, "Back"), ...(flow.error ? [tryAgain()] : [])] };
    }
    const operation = flow.operation;
    const view = model.view();
    if (phase === "starting") return { title, icon, body: [this.waiting(t, "Starting…", operation.startedAt)], actions: [this.cancel(t, close)] };
    if (phase === "failed") {
      return { title, icon, body: [this.errorText(t, operation.outcome?.message || "The sign-in failed. Check the provider and try again."), ...(flow.error ? [this.errorText(t, flow.error)] : [])], actions: [this.cancel(t, close, "Close"), tryAgain()] };
    }
    if (phase === "expired") {
      return { title, icon, body: [this.errorText(t, "This sign-in attempt expired. Start a new one to get a fresh link or code.")], actions: [this.cancel(t, close, "Close"), tryAgain()] };
    }
    if (phase === "cancelled") {
      return { title, icon, body: [this.text(t, "This sign-in was cancelled. Nothing was saved and any existing connection is unchanged.")], actions: [this.cancel(t, close, "Close"), tryAgain()] };
    }
    const body = [];
    for (const info of view.info) body.push(this.text(t, info.message));
    if (view.authUrl) body.push(this.linkCard(t, view.authUrl));
    if (view.device) body.push(this.deviceCard(t, view.device));
    const prompt = view.prompts[0];
    const actions = [this.cancel(t, close)];
    if (prompt) {
      body.push(...this.promptBody(t, prompt, flow));
      if (prompt.promptType !== "select") {
        const label = isKey && prompt.promptType === "secret" ? "Save key" : "Continue";
        actions.push(this.controls.button(t, "acct-submit", label, (_e, kx) => this.submit(kx), { primary: true, behind: false }));
      }
    } else {
      body.push(this.waiting(t, view.device ? "Waiting for device authorization…" : view.authUrl ? "Waiting for the browser…" : (view.progress || "Working…"), operation.startedAt));
    }
    if (flow.error) body.push(this.errorText(t, flow.error));
    return { title, icon, body, actions };
  }

  /** The link to open and what to do with it. */
  linkCard(t, auth) {
    const open = this.controls.button(t, "acct-open-browser", "Open browser", () => run("link.open", { target: auth.url, system: true }), { primary: true, behind: false, icon: "external-link" });
    const copy = this.controls.iconButton(t, "acct-copy-link", "copy", "Copy the link", (_e, kx) => { kx.write_to_clipboard(auth.url); }, { behind: false });
    return this.card(t,
      this.text(t, auth.instructions || "Finish signing in in your browser.", { muted: false }),
      div().text_size(uiText.secondary).text_color(t.muted).truncate().tooltip(auth.url).child(auth.url),
      h_flex().gap(uiSize(8)).items_center().child(open).child(copy));
  }

  /** The device code, how long it lasts and where to enter it. */
  deviceCard(t, device) {
    const left = device.expiresAt ? Date.parse(device.expiresAt) - this.model.now() : null;
    const copied = this.copied && this.model.now() - this.copied < 1500;
    const code = h_flex().w_full().gap(uiSize(8)).items_center().justify_between()
      .child(div().id("acct-device-code").text_size(uiText.heading).font_weight(typography("weights").label).text_color(t.foreground).child(device.userCode.split("").join(" ")))
      .child(this.controls.iconButton(t, "acct-copy-code", copied ? "check" : "copy", copied ? "Copied" : "Copy the code",
        (_e, kx) => { kx.write_to_clipboard(device.userCode); this.copied = this.model.now(); kx.notify(); }, { behind: false }));
    const open = this.controls.button(t, "acct-open-site", "Open the sign-in page", () => run("link.open", { target: device.verificationUri, system: true }), { behind: false, icon: "external-link" });
    return this.card(t,
      this.text(t, "Enter this code on the provider's sign-in page. The provider tells Pi when you have confirmed.", { muted: false }),
      code,
      div().text_size(uiText.secondary).text_color(t.muted).truncate().tooltip(device.verificationUri).child(device.verificationUri),
      h_flex().gap(uiSize(8)).items_center().flex_wrap().child(open)
        .when(left !== null, el => el.child(div().text_size(uiText.secondary).text_color(t.muted).child(left > 0 ? `Expires in ${clock(left)}` : "Expired")))
    );
  }

  /** The field or the choices for the question Pi is waiting on. */
  promptBody(t, prompt, flow) {
    const message = prompt.message || (prompt.promptType === "manual_code" ? "Authorization code" : "Value");
    if (prompt.promptType === "select") {
      return [this.text(t, message, { muted: false }), ...(prompt.options ?? []).map(option => {
        const body = h_flex().w_full().gap(uiSize(8)).p(uiSize(8)).items_center()
          .child(div().flex_1().min_w(0).text_size(uiText.body).text_color(t.foreground).child(option.label))
          .child(svg(I("chevron-right")).size(uiSize(ICON)).flex_none().text_color(t.dim));
        return this.controls.focusable(t, body, `acct-opt-${option.id}`, (_e, kx) => { this.model.respond(prompt.requestId, option.id); kx.notify(); }, { behind: false })
          .rounded(uiSize(7)).border_color(t.border).cursor_pointer().hover(s => s.bg(t.hover));
      })];
    }
    const secret = prompt.promptType === "secret" || prompt.promptType === "manual_code";
    const state = secret ? this.secret : this.plain;
    const label = prompt.promptType === "manual_code" ? "Redirect URL or authorization code" : message;
    const help = prompt.promptType === "manual_code" ? "Use this if the browser can't reach Pi: paste the address or code the provider shows." : prompt.placeholder ? null : null;
    const field = Input.new(state).flex_1().min_w(0).text_size(uiText.body).text_color(t.foreground);
    const box = h_flex().w_full().h(uiSize(30)).px(uiSize(8)).gap(uiSize(6)).items_center().rounded(uiSize(6)).border_1().border_color(flow.error ? t.blocked : this.fieldFocused ? t.accent : t.border).bg(t.background)
      .child(field)
      .when(secret, el => el.child(this.controls.iconButton(t, "acct-reveal", this.revealed ? "eye-off" : "eye", this.revealed ? "Hide what you typed" : "Show what you typed",
        (_e, kx) => { this.revealed = !this.revealed; this.secret.set_masked(!this.revealed); kx.notify(); }, { behind: false })));
    return [
      v_flex().w_full().gap(uiSize(4))
        .child(div().text_size(uiText.body).font_weight(typography("weights").label).text_color(t.foreground).child(label))
        .when(Boolean(help), el => el.child(div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(help)))
        .child(box)
        .when(secret && flow.method?.type === "api_key", el => el.child(div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted)
          .child("Pi stores it on this machine and does not check it with the provider.")))];
  }
}
