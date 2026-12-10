// The Settings title bar and its popups/sheets. PiExtensionsSettings owns the machine, registry and active page.
import { div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input, Popup } from "gpui-base";
import { machines, settings, typography, uiText, uiSize, uiPixels } from "herdr";
import { AccountControls, I, CONTROL_HEIGHT, ICON } from "./account-controls.js";
import { AccountSheet } from "./account-sheet.js";
import { errorText, projectOverrideCountText, projectRemovalSummary } from "./pi-model.js";
import { machineLabel } from "./pi-target.js";

const MACHINE = "st-machine";
const PROJECT = "pi-project";
const RESET = "pi-reset-page";
const SHORTCUT = "pi-focused-project";
const CLOSE = "st-close";
const TITLE_HANDLES = [MACHINE, PROJECT, RESET, SHORTCUT, CLOSE];
const NO_FILL = "#00000000";
const BUTTON_PAD_X = 6;
// The filter searches every name; bound the rows and focus handles a single render needs.
const BROWSE_ROW_LIMIT = 40;
const FOCUS_RESERVE = 32;
// Budget the visible path in design pixels. Native text truncation handles glyph widths within each slot.
const PATH_GAP = 4;
const PATH_CHEVRON = 12;
const PATH_ELLIPSIS = 24;
const PATH_ANCESTOR_MAX = 128;
const PATH_CURRENT_RESERVE = 144;
const PATH_GLYPH_BUDGET = 10;
const projectId = path => `pi-project-select-${path}`;
const removeId = path => `pi-project-remove-${path}`;
const icon = (name, color, size = ICON) => svg(I(name)).flex_none().size(uiSize(size)).text_color(color);
const filterText = input => input.value().trim().toLowerCase();
const matches = (entry, query) => `${entry.name} ${entry.path}`.toLowerCase().includes(query);

function pathLabelBudget(name) {
  return [...name].length * PATH_GLYPH_BUDGET + BUTTON_PAD_X * 2 + 2; // include the focus border
}

// Keep the root and as much of the contiguous tail as fits after reserving the current folder's label.
function visibleAncestors(breadcrumbs, width) {
  const ancestors = breadcrumbs.slice(0, -1).map((crumb, index) => ({ ...crumb, index, width: Math.min(PATH_ANCESTOR_MAX, pathLabelBudget(crumb.name)) }));
  const current = breadcrumbs.at(-1);
  const budget = width - Math.min(PATH_CURRENT_RESERVE, pathLabelBudget(current.name));
  const cost = part => part.width + PATH_CHEVRON;
  if (ancestors.length <= 1 || ancestors.reduce((sum, part) => sum + cost(part), 0) <= budget) return ancestors;

  const root = ancestors[0];
  const ellipsis = { width: PATH_ELLIPSIS };
  let remaining = budget - cost(root) - cost(ellipsis);
  let first = ancestors.length;
  while (first > 1 && remaining >= cost(ancestors[first - 1])) remaining -= cost(ancestors[--first]);
  return [root, ellipsis, ...ancestors.slice(first)];
}

// A Reset that appears or disappears cannot claim another title-bar control's focus handle.
class ProjectFocus extends AccountControls {
  begin() { super.begin(); this.cursor = TITLE_HANDLES.length; }
  handle(id, behind) {
    if (behind && this.modal) return null;
    const index = TITLE_HANDLES.indexOf(id);
    if (index < 0) return super.handle(id, behind);
    const handle = this.pool[index];
    if (handle) this.handles.set(id, handle);
    return handle;
  }
  ensure(cx, count) { while (this.pool.length < count) this.pool.push(cx.focus_handle()); }
}

export class PiProjectControls {
  constructor(pi) {
    this.pi = pi;
    this.focus = new ProjectFocus();
    this.sheet = new AccountSheet(this.focus);
    this.menu = null;
    this.flow = null;
    this.hovered = null;
  }

  start(cx) {
    this.focus.start(cx);
    this.projectSearch = this.searchState("Search project folders…");
    this.folderSearch = this.searchState("Filter folders…");
  }

  searchState(placeholder) {
    const state = InputState.new({ placeholder });
    state.on("change", (_e, cx) => cx.notify());
    state.on("focus", (_e, cx) => { this.focusedInput = state; cx.notify(); });
    state.on("blur", (_e, cx) => { if (this.focusedInput === state) this.focusedInput = null; cx.notify(); });
    return state;
  }

  tick(cx) {
    if (this.menu === PROJECT && !this.pi.projectSlot) {
      this.closeMenu(cx, false);
      this.pi.view.focusSection(cx);
    }
    const projectRows = this.menu === PROJECT ? Math.min(this.pi.projects.length, BROWSE_ROW_LIMIT) * 2 : 0;
    const folderRows = Math.min(this.flow?.listing?.folders.length ?? 0, BROWSE_ROW_LIMIT);
    this.focus.ensure(cx, Math.max(projectRows, folderRows) + FOCUS_RESERVE);
    this.focus.flush(cx);
    if (this.wantInput) {
      this.wantInput.focus();
      this.wantInput = null;
      cx.notify();
    }
  }

  get escapable() { return Boolean(this.menu || this.flow); }
  get modal() { return Boolean(this.flow); }

  pageChanged() {
    this.menu = null;
    this.wantInput = null;
    this.actionError = null;
  }

  closeMenu(cx, restore = true) {
    const opener = this.menu;
    this.menu = null;
    this.wantInput = null;
    this.hovered = null;
    if (opener && restore) this.focus.restore(opener, cx);
    cx.notify();
  }

  openMenu(id, cx, { filter = "", returnTo } = {}) {
    this.menu = id;
    this.hovered = null;
    if (id === PROJECT) {
      this.projectSearch.set_value(filter);
      this.pi.refreshProjects();
      if (returnTo) this.focus.restore(returnTo, cx);
      else this.wantInput = this.projectSearch;
    } else {
      this.focus.restore(this.machineOption(this.pi.machine), cx);
    }
    cx.notify();
  }

  toggleMenu(id, cx) {
    if (this.menu === id) this.closeMenu(cx);
    else this.openMenu(id, cx);
  }

  closeFlow(cx, { confirm = false } = {}) {
    const flow = this.flow;
    if (!flow || flow.busy) return;
    this.flow = null;
    this.wantInput = null;
    if (!confirm && flow.type !== "reset" && this.pi.projectSlot) {
      this.openMenu(PROJECT, cx, { filter: flow.filter, returnTo: flow.opener });
    } else if (flow.type === "reset" ? confirm || !this.pi.resetRows.length : !this.pi.projectSlot) {
      this.pi.view.focusSection(cx);
    } else {
      this.focus.restore(flow.type === "reset" ? RESET : PROJECT, cx);
    }
    cx.notify();
  }

  keyDown(e, cx) {
    if (!this.escapable) return false;
    if (e.key === "escape") {
      if (this.flow) this.closeFlow(cx);
      else this.closeMenu(cx);
    } else if (["tab", "up", "down"].includes(e.key)) {
      // Tab stays within the popup or modal. Arrows step through menu choices and folder entries.
      if (e.key !== "tab" && !this.arrows?.length) return false;
      const targets = (e.key === "tab" ? this.tabs : this.arrows).filter(target => typeof target !== "string" || this.focus.handles.has(target));
      if (targets.length) {
        const at = targets.findIndex(target => typeof target === "string" ? this.focus.handles.get(target)?.is_focused() : this.focusedInput === target);
        const reverse = e.key === "up" || (e.key === "tab" && e.modifiers.shift);
        const next = targets[at < 0 ? (reverse ? targets.length - 1 : 0) : (at + (reverse ? targets.length - 1 : 1)) % targets.length];
        if (typeof next === "string") this.focus.handles.get(next)?.focus();
        else next.focus();
        cx.notify();
      }
    } else return false;
    cx.stop_propagation();
    return true;
  }

  button(t, id, label, content, act, { behind = true, enabled = true, color = t.foreground, keys = null, title } = {}) {
    const box = h_flex().min_w(0).min_h(uiSize(CONTROL_HEIGHT)).px(uiSize(BUTTON_PAD_X)).gap(uiSize(6)).items_center().rounded(uiSize(7))
      .text_size(uiText.body).text_color(enabled ? color : t.dim).children(content);
    const control = enabled ? this.focus.focusable(t, box, id, act, { behind, keys }).hover(s => s.bg(t.hover)).cursor_pointer() : box.id(id).border_1().border_color(NO_FILL).disabled(true);
    return control.role("button").accessibility_label(label).when(Boolean(title), el => el.tooltip(title));
  }

  crumb(t, id, label, name, menu, width, enabled) {
    return Popup.new(`${id}-popup`, this.button(t, id, label, [div().min_w(0).truncate().child(name), icon("chevron-down", t.muted, 11)],
      (_e, cx) => this.toggleMenu(id, cx), { enabled, title: name, keys: (e, kx) => {
        if (e.key !== "up" && e.key !== "down") return false;
        if (this.menu !== id) this.openMenu(id, kx);
        return true;
      } }).max_w(uiSize(width)).when(this.menu === id, el => el.bg(t.raised).border_color(t.accent)))
      .anchor("top_left").when(Boolean(menu), el => el.content(menu));
  }

  title(t, { compact, narrow, width, accountModal }) {
    this.focus.begin();
    this.focus.modal = this.modal || accountModal;
    this.tabs = [];
    this.arrows = [];
    const pi = this.pi;
    const name = machineLabel(pi.machine);
    const projectName = pi.editingProject ? pi.project.name : "Global";
    const names = [...new Set([null, ...machines().map(machine => machine.name), pi.machine])];
    const interactive = !this.focus.modal && !pi.busy && !this.shortcutBusy;
    const plain = (id, value) => div().id(id).px(uiSize(6)).min_w(0).truncate().text_size(uiText.body).text_color(t.muted).child(value);
    const maxCrumb = narrow ? Math.max(66, Math.min(118, (width - 166) / 2)) : 156;
    const popupWidth = Math.max(180, Math.min(420, width - 18));
    const machine = names.length > 1 ? this.crumb(t, MACHINE, `Machine: ${name}`, name,
      this.menu === MACHINE ? this.machineMenu(t, names) : null, maxCrumb, interactive)
      : plain(MACHINE, name).max_w(uiSize(maxCrumb));
    const project = pi.projectSlot ? this.crumb(t, PROJECT, `Project: ${projectName}`, projectName,
      this.menu === PROJECT ? this.projectMenu(t, popupWidth) : null, maxCrumb, interactive)
      : plain("pi-project-global", "Global");
    const count = pi.resetRows.length;
    const countType = typography("settings.resetCount");
    const titleType = typography("settings.title");
    const resetLabel = count ? `Reset ${pi.currentPage.schema.extension.title} to ${pi.editingProject ? "Global" : "defaults"}` : null;
    const reset = count ? this.button(t, RESET, `${resetLabel} · ${count}`, [icon("refresh", t.foreground),
      ...(!compact ? [div().whitespace_nowrap().child(resetLabel), div().child("·")] : []),
      div().id("pi-reset-count").flex_none().text_size(countType.sizeDip).font_weight(countType.weight).child(String(count))], (_e, kx) => this.openReset(kx), { enabled: interactive && pi.activeModel.supports("settings.resetPage"), title: compact ? resetLabel : null }) : null;
    const shortcut = pi.shortcut;
    const shortcutLabel = shortcut && `${pi.projects.includes(shortcut) ? "Switch to project" : "Add project"} ${shortcut.name}`;
    return h_flex().id("st-titlebar").w_full().flex_none().min_h(uiSize(39)).px(uiSize(narrow ? 8 : 16)).py(uiSize(4)).gap(uiSize(8)).items_center().bg(t.surface).border_b(1).border_color(t.border)
      .child(div().id("st-title").flex_none().text_size(titleType.sizeDip).font_weight(titleType.weight).text_color(t.foreground).child("Settings"))
      .child(h_flex().id("st-target").flex_1().min_w(0).flex_wrap().gap(uiSize(2)).items_center()
        .child(h_flex().id("st-target-controls").min_w(0).gap(uiSize(6)).items_center()
          .child(h_flex().id("st-target-breadcrumb").min_w(0).gap(uiSize(2)).items_center().child(machine).child(icon("chevron-right", t.dim, 12)).child(project))
          .when(Boolean(reset), el => el.child(reset)))
        .when(pi.editingProject && pi.fromFocusedPi, el => el.child(div().id("pi-focused-origin").px(uiSize(6)).text_size(uiText.body).text_color(t.muted).child("· from the focused Pi")))
        .when(Boolean(shortcut), el => el.child(this.button(t, SHORTCUT, shortcutLabel, [div().min_w(0).truncate().child(shortcutLabel)],
          (_e, kx) => this.useShortcut(shortcut, kx), { title: shortcutLabel, enabled: interactive, color: t.muted }).max_w(uiSize(Math.min(265, width - 112))))))
      .child(this.button(t, CLOSE, "Close Settings", [icon("x", t.muted)], (_e, cx) => pi.view.close(cx), { enabled: !this.focus.modal, title: "Close Settings" }).flex_none());
  }

  machineOption(machine) { return `st-machine-option-${machine ?? "local"}`; }

  popup(t, id, width) {
    return v_flex().id(id).w(uiSize(width)).p(uiSize(8)).gap(uiSize(6)).rounded(uiSize(10)).border_1().border_color(t.border).bg(t.background).shadow_md()
      .on_mouse_down_out((_e, kx) => this.closeMenu(kx, false));
  }

  machineMenu(t, names) {
    const ids = names.map(machine => this.machineOption(machine));
    this.tabs = this.arrows = ids;
    return this.popup(t, "st-machine-menu", 190).role("menu").accessibility_label("Choose a machine").children(names.map((machine, i) => {
      const selected = this.pi.machine === machine;
      return this.button(t, ids[i], machineLabel(machine), [div().flex_1().min_w(0).truncate().child(machineLabel(machine)), ...(selected ? [icon("check", t.accent)] : [])], (_e, cx) => {
        this.closeMenu(cx);
        if (!selected) this.pi.selectMachine(machine, cx);
      }).when(selected, el => el.bg(t.raised)).selected(selected);
    }));
  }

  search(t, id, input, label) {
    return h_flex().w_full().gap(uiSize(6)).items_center().px(uiSize(8)).h(uiSize(CONTROL_HEIGHT)).rounded(uiSize(7)).border_1()
      .border_color(this.focusedInput === input ? t.accent : t.border).bg(t.background)
      .child(icon("search", t.muted)).child(Input.new(input).id(id).accessibility_label(label).role("search_input").flex_1().min_w(0)
        .h(uiSize(CONTROL_HEIGHT - 2)).text_size(uiText.body).text_color(t.foreground).bg(NO_FILL).border_color(NO_FILL));
  }

  projectMenu(t, width) {
    const pi = this.pi;
    const selected = pi.project;
    const query = filterText(this.projectSearch);
    const found = pi.projects.filter(entry => matches(entry, query));
    const global = "pi-project-select-global";
    const add = "pi-project-add";
    this.tabs = [this.projectSearch, global, add];
    this.arrows = this.tabs;
    const choose = (entry, cx) => {
      this.closeMenu(cx);
      pi.selectProject(entry, cx);
    };
    const entries = found.slice(0, BROWSE_ROW_LIMIT).map(entry => {
      const id = projectId(entry.path);
      const remove = removeId(entry.path);
      const on = selected?.path === entry.path;
      this.tabs.push(id, remove);
      const showTrash = this.hovered === entry.path || [id, remove].some(key => this.focus.handles.get(key)?.is_focused());
      const count = projectOverrideCountText(entry.overrideCount);
      const chooseRow = this.button(t, id, `${entry.name}, ${count}`, [
        v_flex().flex_1().min_w(0).child(div().font_weight(typography("weights").label).truncate().child(entry.name))
          .child(div().text_size(uiText.secondary).text_color(t.muted).truncate().tooltip(entry.path).child(entry.path)),
        ...(on ? [icon("check", t.accent)] : []),
      ], (_e, cx) => choose(entry, cx)).flex_1().min_h(uiSize(42)).when(on, el => el.bg(t.raised)).selected(on);
      const trash = this.button(t, remove, `Remove ${entry.name}`, [icon("trash", t.blocked)], (_e, cx) => this.openRemoval(entry, remove, cx),
        { color: t.blocked }).flex_none().opacity(showTrash ? 1 : 0).focus_visible(s => s.opacity(1));
      return h_flex().id(`pi-project-entry-${entry.path}`).gap(uiSize(4)).items_center().on_hover((over, cx) => {
        if (over) this.hovered = entry.path;
        else if (this.hovered === entry.path) this.hovered = null;
        cx.notify();
      }).child(chooseRow).child(div().flex_none().text_size(uiText.secondary).text_color(t.muted).child(count)).child(trash);
    });
    const empty = pi.registryRequest ? "Loading projects…" : pi.projects.length ? "No matching projects."
      : "No added projects. Choose Add project to set overrides for a folder.";
    return this.popup(t, "pi-project-menu", width).role("dialog").accessibility_label("Choose a project")
      .child(this.search(t, "pi-project-search", this.projectSearch, "Search project folders"))
      .child(v_flex().id("pi-project-options").max_h(uiSize(250)).overflow_y_scrollbar()
        .child(this.button(t, global, "Global", [div().flex_1().font_weight(typography("weights").label).child("Global"), ...(!selected ? [icon("check", t.accent)] : [])], (_e, cx) => choose(null, cx))
          .when(!selected, el => el.bg(t.raised)).selected(!selected))
        .child(this.button(t, add, "Add project…", [icon("plus", t.accent), div().child("Add project…")], (_e, kx) => this.openFolder(kx), { color: t.accent }))
        .child(v_flex().mt(uiSize(4)).pt(uiSize(4)).border_t(1).border_color(t.border)
          .children(entries.length ? entries : [this.copy(t, empty).p(uiSize(8))])))
      .when(Boolean(pi.registryError), el => el.child(this.copy(t, pi.registryError, t.blocked)))
      .when(entries.length > 0, el => el.child(this.copy(t, found.length > entries.length
        ? `Showing ${entries.length} of ${found.length} projects. Refine the search to see others.`
        : `${entries.length} ${entries.length === 1 ? "project" : "projects"}`).px(uiSize(8))));
  }

  copy(t, text, color = t.muted) { return div().text_size(uiText.body).text_color(color).child(text); }

  async useShortcut(entry, cx) {
    if (this.pi.projects.includes(entry)) { this.pi.selectProject(entry, cx, { fromFocusedPi: true }); return; }
    this.shortcutBusy = true;
    this.actionError = null;
    cx.notify();
    cx.spawn(async kx => {
      try {
        const { project } = await this.pi.model.addProject(entry.path);
        this.pi.selectProject(project, kx, { fromFocusedPi: true });
        await this.pi.refreshProjects();
        this.focus.restore(PROJECT, kx);
      } catch (error) { this.actionError = errorText(error); }
      finally { this.shortcutBusy = false; kx.notify(); }
    });
  }

  openFolder(cx) {
    const flow = { type: "folder", opener: "pi-project-add", filter: this.projectSearch.value(), listing: null };
    this.closeMenu(cx, false);
    this.flow = flow;
    this.browse(this.pi.project?.path ?? this.pi.shortcut?.path, cx, { parent: true });
  }

  browse(path, cx, { parent = false } = {}) {
    const flow = this.flow;
    flow.loading = true;
    flow.error = null;
    cx.notify();
    cx.spawn(async kx => {
      try {
        const read = target => this.pi.model.browseProjects(target);
        let listing;
        try { listing = await read(path); }
        catch (error) { if (!parent || !path) throw error; listing = await read(); }
        if (this.flow !== flow) return;
        if (parent && path && listing.parent && !flow.listing) listing = await read(listing.parent);
        if (this.flow !== flow) return;
        this.focus.ensure(kx, Math.min(listing.folders.length, BROWSE_ROW_LIMIT) + FOCUS_RESERVE);
        flow.listing = listing;
        this.folderSearch.set_value("");
        this.wantInput = this.folderSearch;
      } catch (error) { if (this.flow === flow) flow.error = errorText(error); }
      finally { if (this.flow === flow) { flow.loading = false; kx.notify(); } }
    });
  }

  folderPath(t, id, flow, tab) {
    const { listing } = flow;
    const { breadcrumbs, path } = listing;
    const enabled = !flow.loading && !flow.busy;
    const ancestors = visibleAncestors(breadcrumbs, flow.pathWidth ?? 0);
    const current = breadcrumbs.at(-1);
    const up = `${id}-up`;
    tab.push(up);
    const trail = h_flex().id(`${id}-path`).role("navigation").accessibility_label("Current folder path")
      .flex_1().min_w(0).items_center().overflow_hidden().text_size(uiText.body)
      .on_size_change(({ width }, cx) => {
        if (this.flow !== flow) return;
        const designWidth = Math.floor(width / settings().zoom / uiPixels(1));
        if (flow.pathWidth !== designWidth) { flow.pathWidth = designWidth; cx.notify(); }
      })
      .children(ancestors.flatMap(crumb => {
        let element;
        if (crumb.index === undefined) {
          element = div().id(`${id}-path-ellipsis`).role("label").accessibility_label("Intermediate folders hidden. Use Up to reach them.")
            .flex_none().w(uiSize(crumb.width)).text_center().text_color(t.muted).child("…");
        } else {
          const part = `${id}-path-${crumb.index}`;
          tab.push(part);
          element = this.button(t, part, crumb.name, [div().min_w(0).truncate().child(crumb.name)], (_e, cx) => this.browse(crumb.path, cx),
            { behind: false, enabled, title: crumb.path }).flex_none().max_w(uiSize(crumb.width));
        }
        return [element, icon("chevron-right", t.dim, PATH_CHEVRON)];
      }))
      .child(div().id(`${id}-current`).role("label").accessibility_label(path).min_w(0).px(uiSize(BUTTON_PAD_X)).truncate()
        .font_weight(typography("weights").label).text_color(t.foreground).tooltip(path).child(current.name));
    return h_flex().w_full().gap(uiSize(PATH_GAP)).items_center()
      .child(this.button(t, up, "Up", [icon("up", t.muted), div().child("Up")],
        (_e, cx) => this.browse(listing.parent, cx), { behind: false, enabled: Boolean(listing.parent && enabled) }).flex_none())
      .child(trail);
  }

  folderSheet(t, flow, height) {
    const id = "pi-folder";
    const listing = flow.listing;
    const tab = [`${id}-close`];
    const choices = [];
    const cancel = this.confirmButton(t, `${id}-cancel`, "Cancel", (_e, kx) => this.closeFlow(kx), { enabled: !flow.busy });
    const existing = listing && this.pi.projects.find(entry => entry.path === listing.path);
    const add = this.confirmButton(t, `${id}-confirm`, existing ? "Select project" : "Add this folder", (_e, kx) => {
      this.submit(flow, kx, async sx => {
        const project = existing ?? (await this.pi.model.addProject(listing.path)).project;
        this.pi.selectProject(project, sx);
        await this.pi.refreshProjects();
      });
    }, { primary: true, enabled: Boolean(listing?.parent && !flow.loading && !flow.busy) });
    const body = [];
    if (listing) {
      body.push(this.folderPath(t, id, flow, tab));
      tab.push(this.folderSearch);
      body.push(this.search(t, `${id}-filter`, this.folderSearch, "Filter folders"));
      const query = filterText(this.folderSearch);
      const folders = listing.folders.filter(entry => matches(entry, query));
      body.push(v_flex().id(`${id}-list`).h(Math.max(uiPixels(50), Math.min(uiPixels(200), height - uiPixels(228)))).overflow_y_scrollbar()
        .border_1().border_color(t.border).rounded(uiSize(7)).bg(t.surface).p(uiSize(4)).children(folders.slice(0, BROWSE_ROW_LIMIT).map(entry => {
          const row = `${id}-open-${entry.path}`;
          tab.push(row);
          choices.push(row);
          return this.button(t, row, entry.git ? `${entry.name}, Git repository` : entry.name, [icon("folder", t.muted),
            div().flex_1().min_w(0).truncate().child(entry.name), ...(entry.git ? [icon("git-branch", t.muted), div().text_size(uiText.secondary).text_color(t.muted).child("Git")] : []),
          ], (_e, kx) => this.browse(entry.path, kx), { behind: false, enabled: !flow.loading && !flow.busy });
        })).when(!folders.length, el => el.child(this.copy(t, "No matching folders.").p(uiSize(8)))));
      if (folders.length > BROWSE_ROW_LIMIT) body.push(this.copy(t, `Showing ${BROWSE_ROW_LIMIT} of ${folders.length} folders. Refine the filter to see others.`));
    }
    if (flow.loading) body.push(this.copy(t, "Reading folders…"));
    if (flow.error) body.push(this.copy(t, flow.error, t.blocked));
    if (!listing && !flow.loading) {
      tab.push(`${id}-retry`);
      body.push(this.confirmButton(t, `${id}-retry`, "Try again", (_e, cx) => this.browse(undefined, cx)));
    }
    this.arrows = listing ? [this.folderSearch, ...choices] : [];
    this.tabs = [...tab, `${id}-cancel`, `${id}-confirm`];
    return this.sheet.render(t, { id, title: `Add project on ${machineLabel(this.pi.machine)}`, icon: "folder", body,
      actions: [cancel, add], onClose: kx => this.closeFlow(kx), dialog: true, width: 520 });
  }

  confirmButton(t, id, label, act, options = {}) {
    return this.focus.button(t, id, label, act, { behind: false, ...options }).role("button").accessibility_label(label).disabled(options.enabled === false);
  }

  openRemoval(entry, opener, cx) {
    this.flow = { type: "remove", entry, opener, filter: this.projectSearch.value() };
    this.closeMenu(cx, false);
    this.focus.restore("pi-remove-cancel", cx);
  }

  openReset(cx) {
    const { activeModel: model, currentPage: page, resetRows, editingProject, project } = this.pi;
    if (!page || !resetRows.length) return;
    this.flow = { type: "reset", model, page, revision: model.store(page).revision, count: resetRows.length, project: editingProject ? project : null };
    this.closeMenu(cx, false);
    this.focus.restore("pi-reset-cancel", cx);
  }

  submit(flow, cx, write) {
    if (flow.busy) return;
    flow.busy = true;
    flow.error = null;
    cx.notify();
    cx.spawn(async kx => {
      try {
        await write(kx);
        flow.busy = false;
        this.closeFlow(kx, { confirm: true });
      } catch (error) {
        const completed = error.details?.partial ? error.details.reset?.length : 0;
        flow.error = completed ? `${completed} ${completed === 1 ? "override was" : "overrides were"} removed. The project is still listed. ${errorText(error)}`
          : flow.type === "remove" && error.code === "TARGET_UNTRUSTED" ? "Trust this folder in Pi before removing its project overrides." : errorText(error);
        flow.busy = false;
        if (flow.type === "remove") {
          await this.pi.refreshProjects();
          const updated = this.pi.projects.find(entry => entry.path === flow.entry.path);
          if (updated) flow.entry = updated;
        }
        kx.notify();
      }
    });
  }

  overlay(t, height) {
    const flow = this.flow;
    if (!flow) return null;
    if (flow.type === "folder") return this.folderSheet(t, flow, height);
    const isReset = flow.type === "reset";
    const id = isReset ? "pi-reset" : "pi-remove";
    const machine = machineLabel(this.pi.machine);
    const count = isReset ? flow.count : flow.entry.overrideCount;
    const extension = isReset ? flow.page.schema.extension.title : null;
    const title = isReset ? (flow.project ? `Reset ${extension} in ${flow.project.name} to Global?` : `Reset ${extension} to defaults on ${machine}?`)
      : `Remove ${flow.entry.name} from ${machine}?`;
    const consequence = isReset ? (flow.project
      ? `${count === 1 ? "One override is" : `${count} overrides are`} removed. ${count === 1 ? "This setting follows" : "These settings follow"} Global again. The project stays in the list; other extensions keep their overrides.`
      : `${count === 1 ? "One changed setting goes back to its default" : `${count} changed settings go back to their defaults`}. Projects inherit the reset values unless they override them. Other extensions are unchanged.`)
      : `${projectRemovalSummary(flow.entry)} Global and other projects stay as they are. The folder and its files are not deleted.`;
    const cancel = this.confirmButton(t, `${id}-cancel`, "Cancel", (_e, kx) => this.closeFlow(kx), { enabled: !flow.busy });
    const confirm = this.confirmButton(t, `${id}-confirm`, isReset ? "Reset" : "Remove project", (_e, kx) => this.submit(flow, kx, async sx => {
      if (isReset) {
        await flow.model.resetPage(flow.page, flow.revision);
        this.pi.refreshCounts();
      } else {
        await this.pi.model.removeProject(flow.entry.path, flow.entry.revision);
        this.pi.selectProject(null, sx);
        await this.pi.refreshProjects();
      }
    }), { primary: isReset, danger: !isReset, enabled: !flow.busy && (isReset || (count != null && typeof flow.entry.revision === "string")) });
    this.tabs = [`${id}-close`, `${id}-cancel`, `${id}-confirm`];
    return this.sheet.render(t, { id, title, icon: isReset ? "refresh" : "trash", dialog: true,
      body: [this.copy(t, consequence), ...(flow.error ? [this.copy(t, flow.error, t.blocked)] : [])], actions: [cancel, confirm], onClose: kx => this.closeFlow(kx) });
  }
}
