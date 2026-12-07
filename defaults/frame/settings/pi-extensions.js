// Settings → Pi extensions: the settings of the Pi extensions (Stereo View, ...) of one chosen Pi, drawn from the schema
// each extension publishes through the Pierdr settings service. Nothing here knows an extension: the rows are drawn by
// the shared schema controls (schema-controls.js), and every value, default, rule and file belongs to the extension's
// adapter. This file is the Pi flow around them: finding the Pi, the picker, the scope switch and the service's states.
import { div } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { spawnStream, terminals, spaces, machines, focused, uiText, uiSize } from "herdr";
import { HOST_COMMAND } from "./pi-host.js";
import { PiSettingsModel } from "./pi-model.js";
import { locateTarget, candidates } from "./pi-target.js";
import { SECTION_GAP, INTRO_GAP } from "./schema-controls.js";
import { reloadSummary, extensionIcon } from "./schema.js";

const COPY_GAP = 2; // between the lines of a row's text (the mockup's 2)
const RELIST_MS = 5000; // how often a shown Pi page lists the extensions again

export const PI_SECTION = "pi";
export const piSection = id => `pi:${id}`;
export const isPiSection = section => section === PI_SECTION || String(section).startsWith("pi:");

export class PiExtensionsSettings {
  constructor(view, controls) {
    this.view = view;
    this.controls = controls;
    this.cx = null;
    this.dirty = false;
    this.model = new PiSettingsModel({
      open: machine => spawnStream(HOST_COMMAND[0], HOST_COMMAND.slice(1), { on: machine ?? "" }),
      // The window's timer repaints what changed (a stored context may not be able to notify after its turn).
      changed: () => { this.dirty = true; },
    });
    this.origin = null; // the Pi that had the keyboard when Settings opened, or why none did
    this.choosing = false; // the picker is open although a Pi is chosen
    this.confirmReset = null;
    this.listedAt = Date.now();
  }

  /** The section is one of this source's pages. */
  owns(section) { return isPiSection(section); }

  // Start ---------------------------------------------------------------

  /** Settings opened: pick up the Pi in the focused pane, if there is one. `address` comes from the opener, else focused(). */
  start(cx, address) {
    this.cx = cx;
    let found = { kind: "none", reason: "no-pane" };
    const wanted = address ?? focused()?.terminal ?? null;
    if (wanted) {
      const record = terminals().find(terminal => terminal.address === wanted);
      found = record ? locateTarget(record) : { kind: "none", reason: "terminal-gone" };
    }
    this.origin = found;
    if (found.kind !== "pi") return;
    const [entry] = candidates({ terminals: terminals().filter(terminal => terminal.address === found.terminal) });
    this.choose(entry, cx);
  }

  choose(choice, cx) {
    if (!choice) return;
    this.cx = cx;
    this.choosing = false;
    this.controls.forget("pi:");
    cx.spawn(async cx => {
      this.cx = cx;
      await this.model.select(choice);
      // Opened onto "the Pi extensions" with a Pi found: show its first extension rather than the picker.
      if (this.view.section === PI_SECTION && !this.choosing && this.model.phase === "ready" && this.model.extensions.length) {
        this.view.section = piSection(this.model.extensions[0].id);
      }
      // Settings may have been opened straight onto one extension's page.
      if (this.view.section.startsWith("pi:")) {
        await this.model.load(this.view.section.slice(3));
        this.prepare(this.view.section.slice(3));
      }
      cx.notify();
    });
  }

  /** The window closes or reloads: stop the host process. */
  close() { this.model.close(); }

  /** The window's timer: time out unanswered requests and repaint what the service changed. */
  tick(cx) {
    this.model.sweep();
    // Looked at: while a Pi page or the picker is shown, a package installed or broken since Settings opened appears
    // within a few seconds (the listing is one cheap call, and a quiet one when nothing changed).
    if (this.owns(this.view.section) && Date.now() - this.listedAt >= RELIST_MS) { this.listedAt = Date.now(); this.model.relist(); }
    if (this.dirty && cx) {
      this.dirty = false;
      cx.notify();
    }
  }

  // What the navigation needs ----------------------------------------------

  /** Entries under the "Pi extensions" heading: the Pi's extensions, or one entry that leads to choosing a Pi. */
  navEntries() {
    if (this.model.phase === "ready") {
      // An extension the service could not read has no page: it is listed muted, with the service's own sentence under
      // it, and cannot be opened. It never hides the extensions that work.
      return [
        ...this.model.extensions.map(extension => ({ id: piSection(extension.id), title: extension.title, icon: extensionIcon(extension.icon) })),
        ...this.model.problems.map(problem => ({ id: `pi-problem:${problem.package}`, title: problem.package, icon: "package", disabled: true, hint: problem.message })),
      ];
    }
    return [{ id: PI_SECTION, title: this.model.phase === "connecting" ? "Connecting…" : "Choose a Pi", icon: "package" }];
  }

  /** The navigation groups this source adds: one heading over the Pi's extensions. */
  navGroups() { return [{ heading: "Pi extensions", entries: this.navEntries() }]; }

  /** The section was shown: load its page. */
  show(section, cx) {
    this.cx = cx;
    this.confirmReset = null;
    this.choosing = section === PI_SECTION && this.model.choice != null;
    if (this.model.phase === "ready") { this.listedAt = Date.now(); this.model.relist(); }
    if (!section.startsWith("pi:") || this.model.phase !== "ready") return;
    const id = section.slice(3);
    this.refreshSession();
    cx.spawn(async cx => {
      this.cx = cx;
      await this.model.load(id);
      this.prepare(id);
      cx.notify();
    });
  }

  /** The Pi may have started another session since this one was chosen (/new, /resume); its label says which one it is
   *  in now. Pages that show what only the session overrides read it with the next request. */
  refreshSession() {
    const choice = this.model.choice;
    if (choice?.kind !== "pi") return;
    const record = terminals().find(terminal => terminal.address === choice.terminal);
    const located = record ? locateTarget(record) : null;
    if (located?.kind === "pi" && located.target.pi.pid === choice.request.pi?.pid) choice.request = located.target;
  }

  /** Make the input states of a page's number and text rows once its schema has arrived. */
  prepare(pageId, cx = this.cx) {
    this.controls.prepare(this.model.page(pageId), cx);
  }

  /** Keys while a dropdown is open. */
  keyDown(event, kx) { return this.controls.keyDown(event, kx); }

  /** True while Escape has something to give up (see SchemaControls.escapable). */
  escapable() { return this.controls.escapable(); }

  // Pieces ----------------------------------------------------------------

  /** Which Pi is edited, and the way to change it. */
  targetHeader(t, cx) {
    const m = this.model;
    const choice = m.choice;
    const detail = [choice.machine ?? "This computer", m.resolved?.agentDir, m.resolved?.projectRoot ? `project ${m.resolved.projectRoot}` : null].filter(Boolean).join(" · ");
    return h_flex().w_full().gap(uiSize(12)).items_center().flex_wrap().px(uiSize(16)).py(uiSize(10)).rounded(uiSize(11)).border_1().border_color(t.border).bg(t.surface)
      .child(v_flex().flex_grow(1).flex_basis(160).min_w(0).gap(uiSize(2))
        .child(div().text_size(uiText.body).font_medium().text_color(t.foreground).truncate().child(`Editing ${choice.title}`))
        .child(div().id("pi-target-detail").text_size(uiText.secondary).text_color(t.muted).truncate().tooltip(detail).child(detail)))
      .child(this.controls.button(t, "pi-change", "Change…", cx, (_e, kx) => { this.cx = kx; this.view.showSection(PI_SECTION, kx); }));
  }

  // The picker: every Pi that reports itself, then each machine's default Pi. Never a silent guess.
  picker(t, cx) {
    const m = this.model;
    const entries = candidates({ terminals: terminals(), spaces: spaces(), machines: machines() });
    const row = entry => {
      const current = m.choice?.id === entry.id;
      return h_flex().w_full().min_h(uiSize(52)).px(uiSize(16)).py(uiSize(10)).gap(uiSize(12)).items_center().flex_wrap()
        .child(v_flex().flex_grow(1).flex_basis(160).min_w(0).gap(uiSize(COPY_GAP))
          .child(div().text_size(uiText.body).text_color(t.foreground).truncate().child(entry.title))
          .child(div().text_size(uiText.secondary).text_color(t.muted).truncate().child(entry.detail)))
        .child(current
          ? div().text_size(uiText.secondary).text_color(t.muted).child("Editing")
          : this.controls.button(t, `pi-pick-${entry.id}`, "Edit", cx, (_e, kx) => this.choose(entry, kx)));
    };
    const running = entries.filter(entry => entry.kind === "pi").map(row);
    const defaults = entries.filter(entry => entry.kind === "default").map(row);
    return v_flex().w_full().gap(uiSize(SECTION_GAP))
      .child(this.controls.title(t, "Pi extensions", "Choose which Pi these settings belong to. Settings follow the Pi of the pane you opened them from; with none in focus, choose one here."))
      .when(m.phase === "failed", el => el.child(this.failed(t, cx)))
      .child(this.view.group(t, "Running Pis", running.length ? running
        : [this.view.row(t, "No Pi reports its settings", "A Pi appears here when it runs the Pierdr target extension (Pi 1.8.0 or newer).", div())]))
      .child(this.view.group(t, "Default Pi of a machine", defaults, "Edits the global settings of the machine's default agent folder. Project folders come from your open spaces."))
      .when(m.problems.length > 0, el => el.child(this.view.group(t, "Extensions that could not be read",
        m.problems.map(problem => this.view.row(t, problem.package, problem.message, div())))));
  }

  failed(t, cx) {
    const m = this.model;
    const machine = m.choice?.machine ?? "this computer";
    const missing = m.error?.code === "HOST_NOT_INSTALLED";
    // The service answered, but speaks another version: trying again cannot help, updating Pierdr there can.
    if (m.error?.code === "UNSUPPORTED_VERSION") return this.controls.message(t, `Update Pierdr on ${machine}`, m.error.message);
    return this.controls.message(t, missing ? "The settings service is not installed here" : "Could not reach the settings service",
      missing ? `${m.error.message} Run the Pierdr installer on ${machine} (node settings-host/scripts/install.mjs in the Pierdr repository), then try again.` : m.error?.message,
      [this.controls.button(t, "pi-retry", "Try again", cx, (_e, kx) => this.choose(m.choice, kx), { primary: true })]);
  }

  // Pages -----------------------------------------------------------------

  /** The page items of the section; main.js wraps each in the body's padding. */
  render(t, section, cx) {
    this.cx = cx;
    this.controls.begin(cx);
    const controls = this.controls;
    const m = this.model;
    if (section === PI_SECTION || !m.choice || this.choosing) return [this.picker(t, cx)];
    const header = this.targetHeader(t, cx).mb(uiSize(INTRO_GAP));
    if (m.phase === "connecting") return [header, controls.message(t, "Connecting…", `Starting the settings service on ${m.choice.machine ?? "this computer"}.`)];
    if (m.phase === "failed") return [header, this.failed(t, cx)];
    const id = section.slice(3);
    const extension = m.extensions.find(candidate => candidate.id === id);
    if (!extension) return [header, controls.message(t, "This extension is not available", "It is not installed or enabled for this Pi any more.")];
    const page = m.page(id);
    if (!page || page.status === "loading") return [header, controls.message(t, `Loading ${extension.title}…`, null)];
    if (page.status === "failed") {
      return [header, controls.message(t, `Could not load ${extension.title}`, page.error, [controls.button(t, "pi-reload", "Try again", cx, (_e, kx) => this.show(section, kx), { primary: true })])];
    }
    const schema = page.schema;
    const scopes = m.scopes(page);
    const resetLabel = page.scope === "project" ? "Clear project overrides" : "Reset section";
    const sectionIds = schema.sections.map(candidate => candidate.id);
    const actions = h_flex().gap(uiSize(8)).items_center().flex_wrap()
      .when(scopes.length > 1, el => el.child(controls.segmented(t, `pi-${id}-scope`,
        scopes.map(scope => ({ value: scope, label: scope === "global" ? "Global" : "Project" })), page.scope, cx, scope => m.setScope(page, scope))))
      .child(this.confirmReset === id
        ? h_flex().gap(uiSize(8)).items_center()
          .child(controls.button(t, "pi-reset-confirm", resetLabel, cx, (_e, kx) => { this.cx = kx; this.confirmReset = null; this.resetAll(page, sectionIds); }, { primary: true }))
          .child(controls.button(t, "pi-reset-cancel", "Cancel", cx, (_e, kx) => { this.confirmReset = null; kx.notify(); }))
        : controls.button(t, "pi-reset-page", resetLabel, cx, (_e, kx) => { this.confirmReset = id; kx.notify(); }, { enabled: m.anyOverridden(page) && !m.locked(page) }));
    const intro = controls.pageHeader(t, { text: schema.extension.title, about: schema.extension.description, icon: extensionIcon(extension.icon ?? schema.extension.icon), actions });
    const items = [header, intro];
    const lock = m.locked(page);
    if (page.status === "stale") {
      // With no read that ever worked there are no "last values": say so, and the rows below stay unchanged-able.
      const title = lock?.kind === "unreadable" ? lock.title : "Showing the last values read";
      items.push(controls.message(t, title, page.error, [controls.button(t, "pi-refresh", "Reload", cx, (_e, kx) => this.show(section, kx))]).mb(uiSize(SECTION_GAP)));
    }
    // A project that is not trusted in Pi can be read here, never changed: one notice instead of an error per click.
    if (lock?.kind === "untrusted") items.push(controls.message(t, lock.title, lock.body).mb(uiSize(SECTION_GAP)));
    items.push(...controls.groups(t, page, cx));
    // When changes apply comes from the rows' own reload levels; what the service said a write still needs follows it.
    const footer = [schema.extension.storage ? `Saved in ${schema.extension.storage}.` : null,
      page.scope === "project" ? "Project values take priority." : null, reloadSummary(schema, page.scope), m.reloadNotice(page)].filter(Boolean).join(" ");
    items.push(div().px(uiSize(2)).text_size(uiText.secondary).line_height(uiSize(17)).text_color(t.muted).child(footer));
    return items;
  }

  /** "Reset section": each group in turn, so the service resets every group in one step. */
  resetAll(page, sectionIds) {
    const m = this.model;
    const store = m.store(page);
    const rows = new Map(page.schema.sections.map(section => [section.id, section.rows]));
    for (const id of sectionIds) {
      if (rows.get(id).some(row => store.values[row.id]?.overridden)) m.resetSection(page, id);
    }
  }
}
