// The Pi settings target has two independent scopes: the machine's default Pi and an explicitly selected folder.
// Keep the machine connection while viewing a project: navigation, registry calls and Global-only pages use it.
import { div } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { typography, spawnStream, terminals, focused, uiText, uiSize } from "herdr";
import { HOST_COMMAND } from "./pi-host.js";
import { PiSettingsModel, errorText, PAGE_RESET, projectOverrideCountText } from "./pi-model.js";
import { locateTarget, candidates, machineOf, machineLabel, lastSegment } from "./pi-target.js";
import { PiProjectControls } from "./pi-project-controls.js";
import { SECTION_GAP, INTRO_GAP } from "./schema-controls.js";
import { reloadSummary, extensionIcon } from "./schema.js";
import { PI_SECTION, piSection, isPiSection, piNavGroups } from "./pi-nav.js";

export { PI_SECTION, piSection, isPiSection };
const RELIST_MS = 5000;
const PROJECT_OPS = ["projects.list", "projects.browse", "projects.add", "projects.remove"];
const samePath = (a, b) => a === b || (a && b && /^[A-Za-z]:|^\\\\/.test(a)
  && a.replaceAll("\\", "/").toLowerCase() === b.replaceAll("\\", "/").toLowerCase());

export class PiExtensionsSettings {
  constructor(view, controls) {
    this.view = view;
    this.controls = controls;
    const model = () => new PiSettingsModel({
      open: machine => spawnStream(HOST_COMMAND[0], HOST_COMMAND.slice(1), { on: machine ?? "" }),
      changed: () => { this.dirty = true; },
    });
    this.model = model(); // Global, also the source of the project registry
    this.projectModel = model();
    this.accountTarget = {
      model: model(),
      choose: (choice, cx) => { if (choice) cx.spawn(async kx => { await this.accountTarget.model.select(choice); kx.notify(); }); },
    };
    this.chrome = new PiProjectControls(this);
    this.machine = null;
    this.connecting = null;
    this.projects = [];
    this.selection = null;
    this.revisions = new Map();
    this.listedAt = Date.now();
  }

  owns(section) { return isPiSection(section); }
  navGroups() { return piNavGroups(this.model); }
  get project() { return this.projects.find(item => samePath(item.path, this.selection?.path)) ?? this.selection; }
  get hasProjects() { return PROJECT_OPS.every(op => this.model.supports(op)); }
  get id() { return this.view.section.startsWith("pi:") ? this.view.section.slice(3) : null; }
  get globalPage() { return this.id ? this.model.page(this.id) : null; }
  get projectSlot() { return this.model.phase === "ready" && this.hasProjects && this.globalPage?.schema?.scopes?.includes("project") === true; }
  get editingProject() { return this.projectSlot && Boolean(this.selection); }
  get projectCountPending() {
    const page = this.currentPage;
    if (!page) return false;
    const revision = this.projectModel.store(page, "project")?.revision;
    return revision !== undefined && (Boolean(this.registryRequest) || this.revisions.get(this.id) !== revision);
  }
  get activeModel() { return this.editingProject ? this.projectModel : this.model; }
  get currentPage() {
    const id = this.id;
    const model = this.activeModel;
    return id && model.extensions.some(extension => extension.id === id) ? model.page(id) : null;
  }
  get resetRows() {
    const model = this.activeModel;
    const page = this.currentPage;
    const scope = this.editingProject ? "project" : "global";
    return model.phase === "ready" && page?.status === "ready" && page.scope === scope ? model.resettableRows(page) : [];
  }
  get feedback() {
    if (this.activeModel.phase !== "ready") return null;
    const write = this.activeModel.writeFeedback(this.currentPage);
    if (!write) return null;
    const { kind, label, scope } = write;
    const project = scope === "project";
    if (kind === "reset-page") return `${label} reset to ${project ? "Global" : "defaults"}.`;
    if (kind === "reset-row") return `${label} reset to ${project ? "the global value" : "its default"}.`;
    return `${label} saved ${project ? `for ${this.project.name}` : "in Global"}.`;
  }
  get busy() { return [this.model, this.projectModel].some(m => [...m.pages.values()].some(p => p.pending.size > 0)); }
  get shortcut() {
    if (!this.projectSlot || this.origin?.machine !== this.machine) return null;
    const path = this.origin.target.projectRoot;
    if (!path || samePath(path, this.selection?.path) || (this.editingProject && this.fromFocusedPi)) return null;
    return this.projects.find(item => samePath(item.path, path)) ?? { path, name: lastSegment(path) };
  }

  start(cx, address) {
    this.chrome.start(cx);
    const wanted = address ?? focused()?.terminal ?? null;
    const record = wanted ? terminals().find(terminal => terminal.address === wanted) : null;
    const located = locateTarget(record);
    this.origin = located.kind === "pi" ? located : null;
    this.accountChoice = this.origin ? candidates({ terminals: [record] })[0] : null;
    this.machine = machineOf(wanted);
    this.show(this.view.section, cx);
  }

  activateAccount(cx) {
    const choice = this.accountChoice;
    this.accountChoice = null;
    if (choice && !this.accountTarget.model.choice) this.accountTarget.choose(choice, cx);
  }

  selectMachine(machine, cx) {
    if (this.busy || this.machine === machine) return;
    this.machine = machine;
    this.connecting = null;
    this.model.close();
    this.model.reset();
    this.selection = null;
    this.fromFocusedPi = false;
    this.projects = [];
    this.registryError = null;
    this.registryLoaded = false;
    this.registryRequest = null;
    this.revisions.clear();
    this.projectModel.close();
    this.controls.forget("pi:");
    this.show(this.view.section, cx);
    cx.notify();
  }

  connectMachine(cx) {
    if (this.connecting) return;
    const machine = this.machine;
    const choice = { id: `default:${machine ?? ""}`, kind: "default", machine, request: {} };
    this.connecting = choice;
    this.registryRequest = null;
    cx.spawn(async kx => {
      if (this.connecting !== choice) return;
      await this.model.select(choice);
      if (this.connecting !== choice) return;
      this.connecting = null;
      if (this.model.phase === "ready") this.show(this.view.section, kx);
      kx.notify();
    });
  }

  selectProject(project, cx, { fromFocusedPi = false, retry = false } = {}) {
    if (this.busy) return;
    this.fromFocusedPi = fromFocusedPi;
    if (!retry && samePath(project?.path, this.selection?.path)) { cx.notify(); return; }
    this.selection = project;
    this.controls.forget("pi:");
    this.revisions.clear();
    if (!project) {
      this.projectModel.close();
      this.show(this.view.section, cx);
      return;
    }
    const choice = { id: project.path, kind: "default", machine: this.machine, request: { projectRoot: project.path } };
    cx.spawn(async kx => {
      await this.projectModel.select(choice);
      if (this.projectModel.choice === choice && this.selection?.path === project.path) await this.loadVisible(kx);
      kx.notify();
    });
  }

  async refreshProjects() {
    if (this.model.phase !== "ready" || !this.hasProjects) return;
    if (this.registryRequest) return this.registryRequest;
    const choice = this.model.choice;
    const generation = this.model.generation;
    this.registryRequest = this.model.listProjects().then(({ projects }) => {
      if (this.model.generation !== generation) return;
      this.projects = projects;
      this.registryLoaded = true;
      this.registryError = null;
    }, error => {
      if (this.model.generation === generation) this.registryError = errorText(error);
    }).finally(() => {
      if (this.model.choice !== choice) return;
      this.registryRequest = null;
      this.dirty = true;
    });
    return this.registryRequest;
  }

  // Registry counts cover every extension, not just this page. Reread them after a confirmed project write.
  refreshCounts() {
    if (!this.selection || this.registryRequest) return;
    let changed = false;
    for (const page of this.projectModel.pages.values()) {
      const revision = this.projectModel.store(page, "project")?.revision;
      if (revision !== undefined && this.revisions.get(page.id) !== revision) {
        this.revisions.set(page.id, revision);
        changed = true;
      }
    }
    if (changed) this.refreshProjects();
  }

  close() {
    this.connecting = null;
    for (const m of [this.model, this.projectModel, this.accountTarget.model]) m.close();
  }

  tick(cx) {
    for (const m of [this.model, this.projectModel, this.accountTarget.model]) m.sweep();
    this.chrome.tick(cx);
    if (this.editingProject) this.refreshCounts();
    if (this.owns(this.view.section) && Date.now() - this.listedAt >= RELIST_MS) {
      this.listedAt = Date.now();
      this.model.relist();
      if (this.view.section === PI_SECTION && this.model.extensions.length) this.view.showSection(piSection(this.model.extensions[0].id), cx);
    }
    if (this.dirty && cx) {
      this.dirty = false;
      cx.notify();
    }
  }

  show(section, cx) {
    if (!this.owns(section)) return;
    if (this.model.phase === "idle") { this.connectMachine(cx); return; }
    if (this.model.phase !== "ready") return;
    if (section === PI_SECTION && this.model.extensions.length) {
      this.view.showSection(piSection(this.model.extensions[0].id), cx);
      return;
    }
    if (section.startsWith("pi:")) {
      const page = this.currentPage;
      if (page) page.feedback = null;
      cx.spawn(kx => this.loadVisible(kx));
    }
  }

  async loadVisible(cx) {
    const id = this.id;
    if (!id || this.model.phase !== "ready" || !this.model.extensions.some(extension => extension.id === id)) return;
    const machine = this.model.generation;
    // The Global schema tells the breadcrumb whether this page even has a project scope.
    if (!this.model.page(id)?.schema || !this.editingProject) await this.model.load(id);
    if (id !== this.id || machine !== this.model.generation) return;
    if (this.projectSlot && !this.registryLoaded) this.refreshProjects();
    const target = this.activeModel;
    const generation = target.generation;
    if (this.editingProject) {
      if (target.phase !== "ready" || !target.extensions.some(extension => extension.id === id)) return;
      await target.load(id);
    }
    if (id !== this.id || generation !== target.generation || target !== this.activeModel) return;
    const page = target.page(id);
    const scope = target === this.projectModel ? "project" : "global";
    if (page && scope === "project") target.setScope(page, scope);
    if (page?.scope === scope) this.controls.prepare(page, cx);
    cx.notify();
  }

  keyDown(event, kx) { return this.controls.keyDown(event, kx); }
  escapable() { return this.controls.escapable(); }

  failed(t, cx, m) {
    const machine = machineLabel(this.machine);
    if (m.error?.code === "UNSUPPORTED_VERSION") return this.controls.message(t, `Update Pierdr on ${machine}`, m.error.message);
    const missing = m.error?.code === "HOST_NOT_INSTALLED";
    return this.controls.message(t, missing ? "The settings service is not installed here" : "Could not reach the settings service",
      missing ? `Install Pierdr's settings host on ${machine}, then try again.` : m.error?.message,
      [this.controls.button(t, "pi-retry", "Try again", cx, (_e, kx) => m === this.projectModel
        ? this.selectProject(this.selection, kx, { fromFocusedPi: this.fromFocusedPi, retry: true }) : this.connectMachine(kx), { primary: true })]);
  }

  render(t, section, cx) {
    const controls = this.controls;
    controls.begin(cx);
    const m = this.activeModel;
    if (this.model.phase === "failed") return [this.failed(t, cx, this.model)];
    if (m.phase === "idle" || m.phase === "connecting") return [controls.message(t, "Connecting…", `Starting the settings service on ${machineLabel(this.machine)}.`)];
    if (m.phase === "failed") return [this.failed(t, cx, m)];
    if (section === PI_SECTION) return [controls.message(t, "Pi extensions", "No installed extensions on this machine publish settings that Herdr can draw.")];
    const extension = this.model.extensions.find(candidate => candidate.id === this.id);
    if (!extension) return [controls.message(t, "This extension is not available", "It is not installed or enabled for this Pi any more.")];
    if (this.editingProject && !m.extensions.some(candidate => candidate.id === this.id)) {
      return [controls.message(t, `${extension.title} is not available in this project`, "It is not installed or enabled for this project.")];
    }
    const page = this.currentPage;
    if (page?.status === "failed") {
      return [controls.message(t, `Could not load ${extension.title}`, page.error, [controls.button(t, "pi-reload", "Try again", cx, (_e, kx) => this.show(section, kx), { primary: true })])];
    }
    if (this.editingProject && page?.schema && !m.scopes(page).includes("project")) {
      return [controls.message(t, `${extension.title} is not available in this project`, "It only offers Global settings here.")];
    }
    // While the model loads the selected scope, nothing from Global should appear under the Project breadcrumb.
    if (!page || page.status === "loading" || (this.editingProject && page.scope !== "project")) {
      return [controls.message(t, `Loading ${extension.title}…`, null)];
    }
    const schema = page.schema;
    const project = this.editingProject ? this.project : null;
    const lock = m.locked(page);
    const explanation = project ? "Project settings override Global." + (lock ? "" : " Only what you change here is saved for this project.")
      : `Global settings apply to every project on ${machineLabel(this.machine)}${this.projectSlot ? " unless a project overrides them" : ""}.`;
    // The row changes as soon as its write is confirmed; the cross-extension total is a separate read.
    const counting = project && this.projectCountPending;
    const count = counting || this.registryError ? null : project?.overrideCount;
    const overrideSummary = counting ? "Updating override count…" : projectOverrideCountText(count);
    const intro = v_flex().id("pi-page-intro").gap(uiSize(4)).mb(uiSize(INTRO_GAP))
      .child(controls.titleLine(t, schema.extension.title, extensionIcon(extension.icon ?? schema.extension.icon)))
      .child(controls.about(t, schema.extension.description))
      .child(div().id("pi-scope-explanation").mt(uiSize(4)).child(controls.about(t, explanation)))
      .when(Boolean(project), el => el.child(h_flex().id("pi-project-summary").mt(uiSize(4)).gap(uiSize(8)).items_center().flex_wrap()
        .child(div().text_size(uiText.body).font_weight(typography("weights").label).text_color(t.foreground).child(project.name))
        .child(div().id("pi-project-count").role("label").accessibility_label(overrideSummary).child(controls.about(t, overrideSummary)))))
      .when(Boolean(project) && count === 0 && !lock, el => el.child(controls.about(t,
        "The settings host found no managed overrides. Change a value to override Global.")));
    const items = [intro];
    if (page.status === "stale") {
      const title = lock?.kind === "unreadable" ? lock.title : "Showing the last values read";
      items.push(controls.message(t, title, page.error, [controls.button(t, "pi-refresh", "Reload", cx, (_e, kx) => this.show(section, kx))]).mb(uiSize(SECTION_GAP)));
    }
    if (lock?.kind === "untrusted" || lock?.kind === "project-read-only") items.push(controls.message(t, lock.title, lock.body).mb(uiSize(SECTION_GAP)));
    if (page.rowErrors[PAGE_RESET]) items.push(controls.message(t, "Could not reset settings", page.rowErrors[PAGE_RESET]).mb(uiSize(SECTION_GAP)));
    items.push(...controls.groups(t, page, cx));
    const footer = [schema.extension.storage ? `Saved in ${schema.extension.storage}.` : null, reloadSummary(schema, page.scope), m.reloadNotice(page)].filter(Boolean).join(" ");
    if (footer) items.push(controls.about(t, footer));
    return items;
  }
}
