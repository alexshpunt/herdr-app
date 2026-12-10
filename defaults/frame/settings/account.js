// Settings → Account: the credentials of one chosen Pi's machine, on pages (Model providers, later Extension keys and
// Linear connections) that share one frame: the title, the machine the credentials belong to, the tabs and the
// states of the settings service. A page draws only its own content; this file knows no credential.
//
// Account keeps its own target: the Pi of the pane Settings opened from, else one picked in the list below.
// Its credential session does not follow the Pi extension settings breadcrumb. Pages call the host through
// `account.host()`.
//
// A page is a class listed in PAGES. It is built with the account (`new Page(account)`) and has:
//   static info        { id, title, requires } (see account-model.js); `requires` lists the host operations it calls
//   start(cx)          Settings opened (optional)
//   show(cx)           the page became visible, or the host is a new one: load what it shows
//   hostChanged()      the Pi or its host changed: forget everything about the old one (optional)
//   render(t, cx)      the page's items, drawn under the tabs
//   overlay(t, cx)     a sheet drawn over the whole window, or null (optional)
//   keyDown(e, cx)     a key the page handles: return true (optional)
//   tick(cx)           every 300 ms, for timers (optional)
//   close()            Settings closes (optional)
import { div } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { typography, terminals, spaces, machines, uiText, uiSize } from "herdr";
import { candidates } from "./pi-target.js";
import { AccountControls } from "./account-controls.js";
import { ModelProvidersPage } from "./account-providers.js";
import { ExtensionKeysPage } from "./account-keys.js";
import { ACCOUNT_SECTION, accountSection, isAccountSection, resolvePage, offeredPages, missingOperations, frameState } from "./account-model.js";

// One page per line, so a page that lands next to this one only adds a line.
const PAGES = [
  ModelProvidersPage,
  ExtensionKeysPage,
];

// Sizes, in design pixels (uiSize scales them with the interface font).
const HEADER_GAP = 4; // between the title and its description
const INTRO_GAP = 16; // under the page title and under the machine bar (the mockup's 16)
const TABS_GAP = 12; // between the tabs and the page (the mockup's 12)
const COPY_GAP = 2; // between the lines of a row's text

export { ACCOUNT_SECTION, isAccountSection };

/** Whether this build has an Account page: with none, the section does not exist. */
export const hasAccountPages = () => PAGES.length > 0;

export class AccountSettings {
  /** @param view the Settings view @param pi the Account target selector: its model says which Pi is chosen */
  constructor(view, pi, pageClasses = PAGES) {
    this.view = view;
    this.pi = pi;
    this.cx = null;
    this.dirty = false;
    this.controls = new AccountControls();
    this.pages = pageClasses.map(Page => new Page(this));
    this.last = null; // the page shown last (the bare "account" returns to it)
    this.seenClient = null; // the host the pages were told about
    this.choosing = false; // the machine list is open although a Pi is chosen
  }

  /** The section is this source's. */
  owns(section) { return isAccountSection(section); }

  /** Whether there is anything to show: a build with no Account page hides the section. */
  get available() { return this.pages.length > 0; }

  // What the pages use ----------------------------------------------------

  /** The settings service of the chosen Pi once it answers, else null. */
  host() {
    const model = this.pi.model;
    if (frameState(model) !== "ready") return null;
    return { client: model.client, hello: model.client.hello, target: model.target, machine: model.machine, resolved: model.resolved, choice: model.choice };
  }

  /** Ask for a repaint at the next tick (a stored context cannot always notify after its turn). */
  repaint() { this.dirty = true; }

  // The section ----------------------------------------------------------------

  /** The navigation: one entry, or none when no page exists. */
  navGroups() {
    return this.available ? [{ entries: [{ id: ACCOUNT_SECTION, title: "Account", icon: "user" }] }] : [];
  }

  start(cx) {
    this.cx = cx;
    this.controls.start(cx);
    for (const page of this.pages) page.start?.(cx);
  }

  /** The offered pages' infos for the service that answered, else all of them. */
  offered() {
    const host = this.host();
    const infos = this.pages.map(page => page.constructor.info);
    return host ? offeredPages(infos, host.hello) : infos;
  }

  current(section) {
    const ids = this.offered().map(info => info.id);
    const id = resolvePage(ids, section, this.last);
    return this.pages.find(page => page.constructor.info.id === id) ?? null;
  }

  /** The section was shown: tell the page to load. */
  show(section, cx) {
    this.cx = cx;
    this.choosing = false;
    const page = this.current(section);
    if (!page) return;
    this.last = page.constructor.info.id;
    this.seenClient = this.host()?.client ?? null;
    if (this.seenClient) page.show(cx);
  }

  /** The window's timer: follow the host, tick the pages and repaint what changed. */
  tick(cx) {
    this.cx = cx;
    if (isAccountSection(this.view.section)) {
      const client = this.host()?.client ?? null;
      if (client !== this.seenClient) {
        this.seenClient = client;
        for (const page of this.pages) page.hostChanged?.();
        const page = this.current(this.view.section);
        if (client && page) {
          this.last = page.constructor.info.id;
          page.show(cx);
        }
        this.dirty = true;
      }
    }
    if (cx) this.controls.flush(cx);
    for (const page of this.pages) page.tick?.(cx);
    if (this.dirty && cx) {
      this.dirty = false;
      cx.notify();
    }
  }

  close() { for (const page of this.pages) page.close?.(); }

  /** True while Escape has something to close before Settings itself: the machine list or a page's sheet. */
  escapable() { return isAccountSection(this.view.section) && (this.choosing || this.sheetOpen); }

  /** Keys: Escape closes the open list of machines, else a page's sheet; a page takes the rest. */
  keyDown(event, kx) {
    if (!isAccountSection(this.view.section)) return false;
    if (event.key === "escape" && this.choosing) {
      this.choosing = false;
      this.view.handle.focus();
      kx.notify();
      kx.stop_propagation();
      return true;
    }
    if (event.key === "escape" && this.sheetOpen) {
      this.closeSheet(kx);
      kx.stop_propagation();
      return true;
    }
    return this.current(this.view.section)?.keyDown?.(event, kx) === true;
  }

  /** What the Escape key (the window's `overlay.close` action) has to close before Settings itself. */
  get sheetOpen() { return this.controls.menu !== null || this.pageSheetOpen; }

  /** The page has a sheet open (what is behind it stops being a tab stop). */
  get pageSheetOpen() { return this.current(this.view.section)?.sheetOpen === true; }

  /** Escape (the window's `overlay.close` action): close an open dropdown, else the page's sheet. */
  closeSheet(kx) {
    if (this.controls.menu !== null) this.controls.menu = null;
    else this.current(this.view.section)?.closeSheet?.(kx);
    kx.notify();
  }

  /** A sheet drawn over the window, or null. */
  overlay(t, cx) {
    if (!isAccountSection(this.view.section) || !this.host()) return null;
    return this.current(this.view.section)?.overlay?.(t, cx) ?? null;
  }

  // Pieces ----------------------------------------------------------------

  title(t, text, about) {
    return v_flex().gap(uiSize(HEADER_GAP))
      .child(div().text_size(uiText.title).font_weight(typography("weights").label).text_color(t.foreground).child(text))
      .when(Boolean(about), el => el.child(div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(about)));
  }

  message(t, title, body, actions = []) {
    return v_flex().w_full().gap(uiSize(8)).p(uiSize(16)).rounded(uiSize(11)).border_1().border_color(t.border).bg(t.surface)
      .child(div().text_size(uiText.body).font_weight(typography("weights").medium).text_color(t.foreground).child(title))
      .when(Boolean(body), el => el.child(div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(t.muted).child(body)))
      .when(actions.length > 0, el => el.child(h_flex().gap(uiSize(8)).pt(uiSize(4)).children(actions)));
  }

  /** Where credentials are saved, and the way to change it. */
  machineBar(t) {
    const model = this.pi.model;
    const choice = model.choice;
    const place = choice.machine ?? "this computer";
    const detail = [model.resolved?.agentDir, choice.title].filter(Boolean).join(" · ");
    return h_flex().w_full().gap(uiSize(12)).items_center().flex_wrap().px(uiSize(16)).py(uiSize(10)).rounded(uiSize(11)).border_1().border_color(t.border).bg(t.surface)
      .child(v_flex().flex_grow(1).flex_basis(160).min_w(0).gap(uiSize(COPY_GAP))
        .child(div().text_size(uiText.body).font_weight(typography("weights").medium).text_color(t.foreground).truncate().child(`Credentials are saved on ${place}`))
        .child(div().id("account-target-detail").text_size(uiText.secondary).text_color(t.muted).truncate().tooltip(detail).child(detail)))
      .child(this.controls.button(t, "account-change", "Change…", (_e, kx) => { this.cx = kx; this.choosing = !this.choosing; kx.notify(); }, { behind: true }));
  }

  /** The machines and Pis credentials can be managed for: every Pi that reports itself, then each machine's default
   *  Pi. Never a silent guess. */
  picker(t) {
    const model = this.pi.model;
    const entries = candidates({ terminals: terminals(), spaces: spaces(), machines: machines() });
    const row = entry => {
      const current = model.choice?.id === entry.id;
      return h_flex().w_full().min_h(uiSize(52)).px(uiSize(16)).py(uiSize(10)).gap(uiSize(12)).items_center().flex_wrap()
        .child(v_flex().flex_grow(1).flex_basis(160).min_w(0).gap(uiSize(COPY_GAP))
          .child(div().text_size(uiText.body).text_color(t.foreground).truncate().child(entry.title))
          .child(div().text_size(uiText.secondary).text_color(t.muted).truncate().child(entry.detail)))
        .child(current
          ? div().text_size(uiText.secondary).text_color(t.muted).child("Selected")
          : this.controls.button(t, `account-pick-${entry.id}`, "Use", (_e, kx) => { this.cx = kx; this.choosing = false; this.pi.choose(entry, kx); kx.notify(); }));
    };
    const running = entries.filter(entry => entry.kind === "pi").map(row);
    const defaults = entries.filter(entry => entry.kind === "default").map(row);
    return v_flex().w_full().gap(uiSize(INTRO_GAP))
      .child(this.view.group(t, "Running Pis", running.length ? running
        : [this.view.row(t, "No Pi reports its settings", "A Pi appears here when it runs the Pierdr target extension (Pi 1.8.0 or newer).", div())]))
      .child(this.view.group(t, "Default Pi of a machine", defaults, "Manages the credentials of the machine's default agent folder."));
  }

  failed(t) {
    const model = this.pi.model;
    const missing = model.error?.code === "HOST_NOT_INSTALLED";
    return this.message(t, missing ? "The settings service is not installed here" : "Could not reach the settings service",
      missing ? `${model.error.message} Run the Pierdr installer on ${model.choice?.machine ?? "this computer"} (node settings-host/scripts/install.mjs in the Pierdr repository), then try again.` : model.error?.message,
      [this.controls.button(t, "account-retry", "Try again", (_e, kx) => { this.cx = kx; this.pi.choose(model.choice, kx); }, { primary: true })]);
  }

  /** The page items of the section; main.js wraps each in the body's padding. */
  render(t, section, cx) {
    this.cx = cx;
    this.controls.begin();
    this.controls.modal = this.pageSheetOpen;
    const intro = this.title(t, "Account", "Manage the credentials Pi and its extensions use.").mb(uiSize(INTRO_GAP));
    const model = this.pi.model;
    const state = frameState(model);
    if (state === "no-target") {
      return [intro, this.message(t, "Choose where to manage credentials",
        "Account follows the Pi of the pane you opened Settings from. With none in focus, choose a machine or a Pi below.").mb(uiSize(INTRO_GAP)), this.picker(t)];
    }
    const bar = this.machineBar(t).mb(uiSize(INTRO_GAP));
    if (this.choosing) return [intro, bar, this.picker(t)];
    if (state === "connecting") return [intro, bar, this.message(t, "Connecting…", `Starting the settings service on ${model.choice.machine ?? "this computer"}.`)];
    if (state === "failed") return [intro, bar, this.failed(t)];
    if (state === "stopped") {
      return [intro, bar, this.message(t, "The settings service stopped", "Credentials cannot be managed until it runs again.",
        [this.controls.button(t, "account-restart", "Try again", (_e, kx) => { this.cx = kx; this.pi.choose(model.choice, kx); }, { primary: true })])];
    }
    const host = this.host();
    const page = this.current(section);
    if (!page) {
      const missing = [...new Set(this.pages.flatMap(candidate => missingOperations(candidate.constructor.info, host.hello)))];
      return [intro, bar, this.message(t, "Pierdr is out of date on this machine",
        `Its settings service lacks ${missing.length ? missing.join(", ") : "the account operations"}. Update Pierdr on ${model.choice.machine ?? "this computer"} (node settings-host/scripts/install.mjs), then try again.`)];
    }
    const infos = this.offered();
    const items = [intro, bar];
    if (infos.length > 1) {
      items.push(this.controls.tabs(t, "account-tab", infos, page.constructor.info.id, (id, kx) => {
        this.last = id;
        this.view.showSection(accountSection(id), kx);
      }).mb(uiSize(TABS_GAP)));
    }
    items.push(...page.render(t, cx));
    return items;
  }
}
