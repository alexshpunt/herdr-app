// The Settings frame owns the page and its Look scroll position. This controller
// owns only the font transaction, specimen, and controls for that page.
import { div, svg } from "gpui-kit";
import { h_flex, v_flex, Input, InputState, Popup, ScrollHandle } from "gpui-base";
import { fontSettings, typography, uiPixels, uiSize, window } from "herdr";
import { CATEGORY, CATEGORIES, FIELD, FontDraft, effective, formatField, ownFields, sizeStep, stepValue, withField, withoutCategory } from "./fonts-model.js";
import { fontsPreview, FONTS_PREVIEW_WIDTH, FONTS_PREVIEW_HEIGHT } from "./fonts-preview.js";

const NOTICE_MS = 5000;
const CONTROLS = ["entry", "back", "close", "reset-all", "fit", "actual", "cancel", "apply", "draft-undo", "apply-undo"];
const CATEGORY_CONTROLS = ["header", "family", "reset-family", "less-size", "more-size", "reset-size",
  "less-line_height", "more-line_height", "reset-line_height", "reset-category"];
const childIds = CATEGORIES.filter(cat => CATEGORY[cat].parent);
const transparent = "#00000000";

const icon = (name, color, size = 14) => svg(`frame/settings/${name}.svg`).size(uiSize(size)).flex_none().text_color(color);
const fill = () => div().flex_1().min_w(0);
const message = error => String(error?.message ?? error);

function face(el, roles, key, family) {
  const role = roles[key];
  return el.font_family(family ?? role.family) // typography-guard: host-value picked installed family
    .text_size(role.sizeDip) // typography-guard: host-value draft roles from typography()/fontSettings preview
    .font_weight(role.weight) // typography-guard: host-value draft roles from typography()/fontSettings preview
    .line_height(`${role.lineHeightDip}px`); // typography-guard: host-value draft roles from typography()/fontSettings preview
}

function label(roles, key, color, value, family) {
  return face(div(), roles, key, family).text_color(color).child(value);
}

function familyLabel(snapshot, cat) {
  const { family, requestedFamily, fallback } = snapshot.categories[cat];
  return { family, text: requestedFamily, tip: fallback && family !== requestedFamily ? `${requestedFamily} is unavailable. Using ${family}.` : requestedFamily };
}

function summaryValues(snapshot, category) {
  const val = snapshot.categories[category];
  const size = formatField("size", val.size, val.sizeUnit);
  return category === "interface" ? size : `${size} · ${formatField("line_height", effective(snapshot, category, "line_height"))}`;
}

export class FontsPage {
  constructor(view, cx) {
    this.view = view;
    // The App's global pane zoom uses this chord; a deeper context owns it only on this page.
    cx.bind_keys([{ keystroke: "ctrl-shift-z", action: "fonts.redo", context: "FontsDraft" }]);
    this.handles = new Map([...CONTROLS, ...CATEGORIES.flatMap(cat => CATEGORY_CONTROLS.map(id => `${cat}-${id}`))]
      .map(id => [id, cx.focus_handle()]));
    this.panelScroll = ScrollHandle.new();
    this.menuScroll = ScrollHandle.new();
    this.familySearch = InputState.new({ placeholder: "Type to search fonts…" });
    this.familySearch.on("change", (_event, kx) => this.filterFamilies(kx));
    this.familySearch.on("submit", (_event, kx) => this.chooseSelectedFamily(kx));
    this.session = null;
    this.notice = null;
  }

  get open() { return this.session !== null; }
  focus(id) { this.handles.get(id)?.focus(); }

  show(cx) {
    if (this.open || this.undoing) return;
    const session = this.session = { selected: "chat", fit: true, stage: null };
    this.notice = null;
    const expansion = fontSettings({ action: "show", open: true });
    this.focus("back");
    cx.notify();
    cx.spawn(async kx => {
      try {
        await expansion;
        if (this.session !== session) return;
        session.environment = this.environment();
        const initial = await fontSettings({ action: "read" });
        if (this.session !== session) return;
        session.model = new FontDraft(initial);
        this.panelScroll.scroll_to_item(0);
        if (this.handles.get("back").is_focused()) this.focus("chat-header");
      } catch (error) {
        session.error = message(error);
      }
      if (this.session === session) kx.notify();
    });
  }

  environment() { return `${typography().revision}/${window()?.scale_factor}`; }

  tick(cx) {
    const session = this.session;
    if (!session?.model || session.applying || session.menu) return;
    const environment = this.environment();
    if (session.environment === environment) return;
    session.environment = environment;
    this.resolve(cx);
  }

  leave(cx, applied = null) {
    const session = this.session;
    if (!session || (session.applying && !applied)) return;
    const dirty = session.model?.changes;
    session.model?.clearPreview();
    this.session = null;
    this.focus("entry"); // The same handle and scroll area remount on the next Look frame.
    const collapse = fontSettings({ action: "show", open: false });
    cx.spawn(async kx => {
      try { await collapse; } catch { /* The owning dialog may already be gone. */ }
      if (applied) await this.view.load();
      kx.notify();
    });
    if (applied) this.announce(cx, { text: "Fonts applied to the App", applied });
    else if (dirty) this.announce(cx, { text: "Font changes discarded" });
    else cx.notify();
  }

  apply(cx) {
    const session = this.session;
    const model = session?.model;
    if (!model?.canApply || session.applying) return;
    this.closeMenu(cx, false);
    session.applying = true;
    session.error = null;
    const { before, draft } = model;
    cx.notify();
    cx.spawn(async kx => {
      try {
        await fontSettings({ action: "apply", before, draft });
      } catch (error) {
        session.applying = false;
        session.error = message(error);
        kx.notify();
        return;
      }
      this.leave(kx, { before, draft });
    });
  }

  undoApply(cx, applied) {
    if (this.undoing) return;
    this.undoing = true;
    this.focus("entry");
    cx.notify();
    cx.spawn(async kx => {
      try {
        await fontSettings({ action: "apply", before: applied.draft, draft: applied.before });
        await this.view.load();
        this.announce(kx, { text: "Fonts restored" });
      } catch (error) {
        this.announce(kx, { text: `Could not undo font changes: ${message(error)}`, error: true });
      } finally {
        this.undoing = false;
        kx.notify();
      }
    });
  }

  announce(cx, notice) {
    this.notice = notice;
    cx.notify();
    cx.timer.after(NOTICE_MS, kx => {
      if (this.notice !== notice) return;
      if (this.handles.get("apply-undo").is_focused()) this.focus("entry");
      if (this.handles.get("draft-undo").is_focused()) this.focus(`${this.session?.selected ?? "chat"}-header`);
      this.notice = null;
      kx.notify();
    });
  }

  resolve(cx, candidate) {
    const session = this.session;
    const model = session.model;
    const result = model.resolve(fontSettings, candidate);
    cx.notify();
    cx.spawn(async kx => {
      if (await result && this.session === session) kx.notify();
    });
  }

  edit(cx, next, name) {
    const session = this.session;
    if (!session.model?.commit(next, name)) return false;
    session.error = null;
    this.resolve(cx);
    this.announce(cx, { text: name, draft: true, canUndo: true });
    return true;
  }

  change(cat, field, value, cx) {
    const model = this.session.model;
    const snapshot = model.committed.typography;
    const entry = snapshot.categories[cat];
    const current = ownFields(model.draft, cat)[field] ?? effective(snapshot, cat, field);
    const from = formatField(field, current, field === "size" && Object.hasOwn(ownFields(model.draft, cat), field) ? entry.editSizeUnit : entry.sizeUnit);
    const to = value === undefined
      ? (CATEGORY[cat].parent && field !== "line_height" ? `follows ${CATEGORY[CATEGORY[cat].parent].name} again` : "back to default")
      : `: ${from} → ${formatField(field, value, entry.editSizeUnit)}`;
    return this.edit(cx, withField(model.draft, cat, field, value), `${CATEGORY[cat].name} ${FIELD[field]}${value === undefined ? " " : ""}${to}`);
  }

  history(redo, cx) {
    this.closeMenu(cx);
    const session = this.session;
    const what = session.model?.move(redo);
    if (!what) return;
    if (this.handles.get("draft-undo").is_focused()) this.focus(`${session.selected ?? "chat"}-header`);
    session.error = null;
    this.resolve(cx);
    this.announce(cx, { text: `${redo ? "Redone" : "Undone"}: ${what}`, draft: true, canUndo: redo });
  }

  select(cat, cx, fromSample = false) {
    const session = this.session;
    this.closeMenu(cx, true, false);
    session.selected = !fromSample && session.selected === cat ? null : cat;
    if (fromSample) {
      this.focus(`${cat}-header`);
      this.panelScroll.scroll_to_item(CATEGORIES.indexOf(cat));
    }
    cx.notify();
  }

  hover(cat, entered, cx) {
    const session = this.session;
    if (!session) return;
    const next = entered ? cat : (cat === session.hovered ? null : session.hovered);
    if (session.hovered === next) return;
    session.hovered = next;
    cx.notify();
  }

  focusedCategory() {
    return CATEGORIES.find(cat => CATEGORY_CONTROLS.some(id => this.handles.get(`${cat}-${id}`).is_focused()));
  }

  escape(cx) {
    cx.stop_propagation();
    if (this.session.menu) this.closeMenu(cx);
    else this.leave(cx);
  }

  keyDown(e, cx) {
    const session = this.session;
    if (e.key === "escape") return this.escape(cx);
    if (session.applying) { cx.stop_propagation(); return; }
    if (e.key === "tab") {
      this.closeMenu(cx);
      if (e.modifiers.shift) globalThis.window.focus_prev();
      else globalThis.window.focus_next();
      cx.notify();
    } else if (session.menu) {
      if (e.key === "enter") this.chooseSelectedFamily(cx);
      else if (["up", "down", "pageup", "pagedown"].includes(e.key)) this.stepFamily(e.key, cx);
      else return; // Text editing and its shortcuts belong to the search input.
    } else if (e.key === "z" && (e.modifiers.control || e.modifiers.platform)) {
      if (session.model) this.history(e.modifiers.shift, cx);
    } else if (e.key === "enter") {
      if (!session.model?.canApply) return;
      this.apply(cx);
    } else return;
    cx.stop_propagation();
  }

  openMenu(cat, cx) {
    const session = this.session;
    this.familySearch.set_value("");
    session.menu = { cat, index: 0 };
    this.filterFamilies(cx, true);
    this.familySearch.focus();
    if (session.catalog || session.loadingCatalog) return;

    session.loadingCatalog = true;
    session.catalogError = null;
    cx.spawn(async kx => {
      try {
        session.catalog = await fontSettings({ action: "families" });
      } catch (error) {
        session.catalogError = message(error);
      } finally {
        session.loadingCatalog = false;
      }
      if (this.session === session && session.menu) this.filterFamilies(kx, true);
    });
  }

  filterFamilies(cx, preserveOwn = false) {
    const session = this.session;
    const menu = session?.menu;
    if (!menu) return;
    const parent = CATEGORY[menu.cat].parent;
    const inherited = parent ? `Same as ${CATEGORY[parent].name}` : "Herdr default";
    const query = this.familySearch.value().trim().toLowerCase();
    const matches = text => text.toLowerCase().includes(query);
    const options = matches(inherited) ? [{ shown: inherited }] : [];
    for (const [id, group] of [["monospace", "Monospace"], ["other", "Other fonts"]]) {
      const families = session.catalog?.[id]?.filter(matches) ?? [];
      options.push(...families.map((family, i) => ({ family, shown: family, group: i === 0 ? { id, name: group } : null })));
    }
    const own = ownFields(session.model.draft, menu.cat).family;
    menu.options = options;
    menu.index = preserveOwn ? Math.max(0, options.findIndex(item => item.family === own)) : 0;
    this.restoreFamily(cx);
    this.menuScroll.scroll_to_item(menu.index);
    cx.notify();
  }

  stepFamily(key, cx) {
    const menu = this.session.menu;
    const count = menu.options.length;
    if (!count) return;
    const delta = { down: 1, up: -1, pagedown: 8, pageup: -8 }[key];
    menu.index = Math.min(count - 1, Math.max(0, menu.index + delta));
    this.menuScroll.scroll_to_item(menu.index);
    this.tryFamily(menu.options[menu.index].family, cx);
  }

  chooseSelectedFamily(cx) {
    const menu = this.session?.menu;
    const item = menu?.options[menu.index];
    if (item) this.chooseFamily(item.family, cx);
  }

  tryFamily(family, cx) {
    const session = this.session;
    const menu = session.menu;
    if (!menu || (menu.trying && menu.tried === family)) return;
    menu.trying = true;
    menu.tried = family;
    this.resolve(cx, withField(session.model.draft, menu.cat, "family", family));
  }

  restoreFamily(cx) {
    const session = this.session;
    if (!session.menu?.trying) return;
    session.menu.trying = false;
    session.model.clearPreview();
    cx.notify();
  }

  closeMenu(cx, restore = true, focus = true) {
    const session = this.session;
    const menu = session?.menu;
    if (!menu) return;
    if (restore) this.restoreFamily(cx);
    else session.model.clearPreview();
    session.menu = null;
    if (focus) this.focus(`${menu.cat}-family`);
    if (this.notice?.draft) this.notice = null;
    cx.notify();
  }

  chooseFamily(family, cx) {
    const cat = this.session.menu.cat;
    this.closeMenu(cx, false);
    this.change(cat, "family", family, cx);
  }

  control(t, roles, id, name, content, action, { quiet = false, primary = false, selected, title = false } = {}) {
    const focus = this.handles.get(id);
    const active = Boolean(action);
    const ink = !active ? t.dim : primary ? t.solid_foreground : t.foreground;
    return face(h_flex(), roles, "settings.control").id(`fonts-${id}`).flex_none().items_center().justify_center().gap(uiSize(6))
      .min_h(uiSize(26)).px(uiSize(8)).rounded(uiSize(6)).border_1().border_color(quiet || primary ? transparent : t.border)
      .bg(primary && active ? t.solid : selected ? t.raised : quiet ? transparent : t.background).text_color(ink)
      .role(primary ? "default_button" : "button").accessibility_label(name).disabled(!active)
      .track_focus(focus).tab_stop(active)
      .when(selected !== undefined, el => el.selected(selected))
      .when(title, el => el.tooltip(name))
      .when(active, el => el.cursor_pointer().focus_visible(s => s.border_color(t.accent))
        .hover(s => primary ? s.border_color(t.accent) : s.bg(t.hover))
        .on_click((_e, cx) => { focus.focus(); action(cx); })
        .on_key_down((e, cx) => {
          if (e.key !== "enter" && e.key !== "space") return;
          cx.stop_propagation();
          action(cx);
        }))
      .child(content);
  }

  lookCard(t) {
    const snapshot = typography();
    const r = snapshot.roles;
    const overridden = childIds.filter(cat => Object.values(snapshot.categories[cat].provenance)
      .some(p => p.source === "global" && !p.inheritedFrom));
    const inherited = "Chat and Activity follow Interface; Code follows Terminal";
    const own = `Own fonts: ${overridden.map(cat => `${CATEGORY[cat].name} · ${summaryValues(snapshot, cat)}`).join(", ")}`;
    const rootSummary = cat => label(r, "settings.help", t.muted,
      `${CATEGORY[cat].name}: ${familyLabel(snapshot, cat).text} · ${summaryValues(snapshot, cat)}`);
    return this.view.group(t, "Fonts", [h_flex().flex_wrap().w_full().items_center().gap(uiSize(12)).px(uiSize(16)).py(uiSize(12))
      .child(v_flex().flex_grow(1).flex_basis(uiPixels(250)).min_w(0).gap(uiSize(2))
        .child(label(r, "settings.label", t.foreground, "Fonts and text size")).child(rootSummary("interface")).child(rootSummary("terminal"))
        .child(label(r, "settings.help", overridden.length ? t.accent : t.muted, overridden.length ? own : inherited)))
      .child(this.control(t, r, "entry", "Font settings…", h_flex().items_center().gap(uiSize(6))
        .child(icon("font", t.muted)).child("Font settings…"), this.undoing ? null : cx => this.show(cx)))])
      .mb(uiSize(26));
  }

  render(t) {
    const applied = typography();
    const roles = applied.roles;
    const viewport = globalThis.window.viewport_size();
    const width = Math.max(1, (viewport.width - 2) / applied.zoom - uiPixels(32));
    const height = Math.max(1, (viewport.height - 2) / applied.zoom - uiPixels(32));
    const stacked = width < uiPixels(650);
    const session = this.session;
    const model = session.model;
    const close = session.applying ? null : cx => this.leave(cx);
    const reset = !session.applying && model && CATEGORIES.some(cat => Object.keys(ownFields(model.draft, cat)).length)
      ? cx => this.edit(cx, {}, "All fonts back to defaults") : null;
    return v_flex().id("fonts-page").role("dialog").accessibility_label("Settings, Look, Fonts, Global")
      .relative().w_full().h(height).min_h(0).bg(t.background)
      .when(!session.menu, el => el.key_context("FontsDraft"))
      .on_action("fonts.redo", (_e, cx) => { if (!session.applying && session.model) this.history(true, cx); })
      .on_action("overlay.close", (_e, cx) => this.escape(cx)).on_key_down((e, cx) => this.keyDown(e, cx))
      .child(h_flex().id("fonts-titlebar").flex_none().min_h(uiSize(40)).px(uiSize(8)).gap(uiSize(6)).items_center()
        .bg(t.surface).border_b(1).border_color(t.border)
        .child(this.control(t, roles, "back", "Back to Look", icon("chevron-left", t.muted), close, { quiet: true, title: true }))
        .child(label(roles, "settings.source", t.muted, "Settings").flex_none()).child(icon("chevron-right", t.dim, 11))
        .child(label(roles, "settings.source", t.muted, "Look").flex_none()).child(icon("chevron-right", t.dim, 11))
        .child(label(roles, "settings.control", t.foreground, "Fonts").flex_none())
        .child(label(roles, "settings.source", t.dim, "· Global").flex_none()).child(fill())
        .child(this.control(t, roles, "reset-all", "Reset all fonts", h_flex().items_center().gap(uiSize(6))
          .child(icon("refresh", reset ? t.muted : t.dim)).when(!stacked, el => el.child("Reset all fonts")), reset, { quiet: true, title: true }))
        .child(this.control(t, roles, "close", "Close", icon("x", t.muted), close, { quiet: true, title: true })))
      .child((stacked ? v_flex() : h_flex()).flex_1().min_h(0).min_w(0).w_full()
        .child(this.canvas(t, roles, stacked, applied.zoom))
        .child(this.panel(t, roles, stacked, width)));
  }

  canvas(t, r, stacked, zoom) {
    const session = this.session;
    const highlight = session.hovered ?? this.focusedCategory() ?? session.selected;
    const pad = uiPixels(16);
    const stage = session.stage;
    const fitScale = stage ? Math.max(0, Math.min(1, (stage.width - 2 * pad) / FONTS_PREVIEW_WIDTH, (stage.height - 2 * pad) / FONTS_PREVIEW_HEIGHT)) : 0;
    const scale = session.fit ? fitScale : 1;
    const model = session.model;
    const preview = scale > 0 && model ? fontsPreview(t, {
      ...model.preview, scale, selected: session.selected,
      hovered: session.hovered ?? this.focusedCategory() ?? null,
      onHover: (cat, entered, cx) => this.hover(cat, entered, cx),
      onSelect: (cat, cx) => { if (!session.applying) this.select(cat, cx, true); },
    }) : null;
    const mode = (id, name, fit) => this.control(t, r, id, name, name, cx => { session.fit = fit; cx.notify(); },
      { quiet: true, selected: session.fit === fit });
    return v_flex().id("fonts-preview-canvas").role("pane").accessibility_label("App preview")
      .min_w(0).min_h(0).bg(t.chrome).border_color(t.border)
      .when(stacked, el => el.w_full().h("37%").flex_none().border_b(1))
      .when(!stacked, el => el.flex_1().h_full().border_r(1))
      .child(h_flex().flex_none().min_h(uiSize(40)).px(uiSize(12)).py(uiSize(6)).gap(uiSize(8)).items_center()
        .when(Boolean(highlight), el => el.child(h_flex().min_w(0).gap(uiSize(6)).items_center()
          .child(div().size(uiSize(10)).flex_none().rounded(uiSize(3)).border_2().border_color(t.accent))
          .child(label(r, "settings.control", t.foreground, CATEGORY[highlight].name).flex_none())
          .child(label(r, "settings.source", t.muted, CATEGORY[highlight].where).min_w(0).truncate())))
        .when(!highlight, el => el.child(label(r, "settings.source", t.muted, "Open or hover a category to see where it appears").min_w(0).truncate()))
        .child(fill())
        .when(Boolean(model?.changes), el => el.child(label(r, "settings.source", t.solid_foreground, "Draft · the App behind is unchanged")
          .id("fonts-draft-badge").role("status").flex_none().bg(t.solid).px(uiSize(8)).py(uiSize(2)).rounded(uiSize(6))))
        .child(h_flex().flex_none().p(uiSize(1)).rounded(uiSize(7)).border_1().border_color(t.border).bg(t.background)
          .child(mode("fit", "Fit", true)).child(mode("actual", "100%", false))))
      .child(div().id("fonts-preview-stage").role("pane").accessibility_label("Preview canvas").flex_1().min_h(0).min_w(0).w_full()
        .on_size_change(({ width, height }, cx) => {
          const old = session.stage;
          const size = { width: width / zoom, height: height / zoom };
          if (old?.width === size.width && old?.height === size.height) return;
          session.stage = size;
          cx.notify();
        })
        .when(session.fit, el => el.overflow_hidden().flex().justify_center())
        .when(!session.fit, el => el.self_start().overflow_scrollbar())
        .when(Boolean(preview), el => el.child(div().flex_none().pt(pad)
          .when(!session.fit, wrapper => wrapper.pl(pad).pr(pad).pb(pad))
          .child(div().id("fonts-preview-frame").w(FONTS_PREVIEW_WIDTH * scale).h(FONTS_PREVIEW_HEIGHT * scale).flex_none()
            .rounded(uiSize(10)).overflow_hidden().shadow_md().child(preview)))));
  }

  panel(t, r, stacked, width) {
    const session = this.session;
    const model = session.model;
    const changes = model?.changes ?? 0;
    const error = session.error ?? model?.error;
    const notice = this.toast(t, r, true);
    const count = changes ? `${changes} unsaved change${changes === 1 ? "" : "s"}` : "No changes yet";
    const footer = h_flex().id("fonts-panel-footer").flex_none().min_h(uiSize(48)).gap(uiSize(8)).px(uiSize(16)).py(uiSize(8))
      .items_center().bg(t.surface).border_t(1).border_color(t.border)
      .child(label(r, "settings.label", t.muted, count).id("fonts-change-count").role("status").flex_1().min_w(0).truncate())
      .child(this.control(t, r, "cancel", "Cancel", "Cancel", session.applying ? null : cx => this.leave(cx)))
      .child(this.control(t, r, "apply", "Apply", session.applying ? "Applying…" : "Apply", model?.canApply && !session.applying ? cx => this.apply(cx) : null, { primary: true }));
    return v_flex().id("fonts-panel").role("pane").accessibility_label("Fonts").min_h(0).min_w(0).bg(t.background)
      .when(stacked, el => el.flex_1().w_full())
      .when(!stacked, el => el.w(Math.min(uiPixels(400), width * 0.53)).h_full().flex_none())
      .child(v_flex().flex_none().px(uiSize(16)).pt(uiSize(16)).pb(uiSize(8)).gap(uiSize(4))
        .child(label(r, "settings.heading", t.foreground, "Fonts"))
        .child(label(r, "settings.help", t.muted, "Hover a category to see where it appears; click the preview to pick one.")))
      .child(v_flex().id("fonts-category-scroll").flex_1().min_h(0).w_full().px(uiSize(16)).pb(uiSize(16))
        .overflow_y_scrollbar().track_scroll(this.panelScroll)
        .when(Boolean(model), el => el.children(CATEGORIES.map((cat, i) => this.category(t, r, cat, i)))
          .child(label(r, "settings.help", t.dim, "Weights and heading sizes derive from these values. Defaults for Interface and Terminal come from Herdr settings.").mt(uiSize(12))))
        .when(!model && !error, el => el.child(label(r, "settings.label", t.muted, "Loading fonts…"))))
      .child(v_flex().flex_none().w_full()
        .when(Boolean(notice), el => el.child(div().relative().w_full().h(0).child(notice)))
        .when(Boolean(error), el => el.child(label(r, "settings.help", t.blocked, error).id("fonts-error").role("alert")
          .accessibility_label(error).px(uiSize(16)).py(uiSize(8)).border_t(1).border_color(t.border)))
        .child(footer));
  }

  category(t, r, cat, index) {
    const session = this.session;
    const model = session.model;
    const snapshot = model.committed.typography;
    const meta = CATEGORY[cat];
    const name = familyLabel(snapshot, cat);
    const values = summaryValues(snapshot, cat);
    const own = ownFields(model.draft, cat);
    const changed = Object.keys(own).length !== 0;
    const open = session.selected === cat;
    const hot = session.hovered === cat || this.focusedCategory() === cat;
    const id = `${cat}-header`;
    const focus = this.handles.get(id);
    const pick = cx => { focus.focus(); this.select(cat, cx); };
    const chip = changed ? (meta.parent ? "Own" : "Changed") : meta.parent ? `Follows ${CATEGORY[meta.parent].name}` : "Herdr default";
    return v_flex().id(`fonts-category-${cat}`).w_full().flex_none().border_x(1).border_t(1).border_color(t.border).bg(t.surface)
      .when(index === 0, el => el.rounded_t(uiSize(10)))
      .when(index === CATEGORIES.length - 1, el => el.border_b(1).rounded_b(uiSize(10)))
      .on_hover((inside, cx) => this.hover(cat, inside, cx))
      .child(h_flex().id(`fonts-${id}`).w_full().min_h(uiSize(50)).gap(uiSize(8)).items_center().relative().flex_none()
        .px(uiSize(12)).py(uiSize(7)).pl(uiSize(meta.parent ? 30 : 12))
        .bg(hot ? t.hover : open ? t.raised : transparent).role("button").selected(open)
        .accessibility_label(`${meta.name}, ${name.text}, ${values}, ${chip}, ${open ? "expanded" : "collapsed"}`)
        .when(!session.applying, el => el.track_focus(focus).tab_stop(true).cursor_pointer().focus_visible(style => style.bg(t.hover))
          .on_click((_e, cx) => pick(cx)).on_key_down((e, cx) => {
            if (e.key !== "enter" && e.key !== "space") return;
            cx.stop_propagation();
            pick(cx);
          }))
        .when(Boolean(meta.parent), el => el.child(div().absolute().left(uiSize(16)).top_0().h("50%").w(uiSize(8))
          .border_l(1).border_b(1).border_color(t.border)))
        .child(v_flex().min_w(0).flex_1().gap(uiSize(1))
          .child(label(r, "settings.control", t.foreground, meta.name))
          .child(h_flex().min_w(0).items_center().gap(uiSize(3))
            .child(label(r, "settings.value", t.muted, name.text).min_w(0).truncate().tooltip(name.tip))
            .child(label(r, "settings.value", t.muted, `· ${values}`).flex_none().whitespace_nowrap())))
        .child(h_flex().flex_none().items_center().gap(uiSize(4)).rounded(uiSize(10)).px(uiSize(6)).py(uiSize(1))
          .when(changed || Boolean(meta.parent), el => el.border_1().border_color(changed ? t.accent : t.border))
          .when(!changed && Boolean(meta.parent), el => el.border_dashed())
          .when(Boolean(meta.parent), el => el.child(icon(changed ? "unlink" : "link", changed ? t.accent : t.dim, 11)))
          .child(label(r, "settings.source", changed ? t.accent : t.dim, chip).whitespace_nowrap()))
        .child(icon(open ? "chevron-down" : "chevron-right", t.dim, 12)))
      .when(open, el => el.child(this.categoryBody(t, r, cat, own)));
  }

  categoryBody(t, r, cat, own) {
    const session = this.session;
    const model = session.model;
    const meta = CATEGORY[cat];
    const parent = CATEGORY[meta.parent]?.name;
    const keys = Object.keys(own);
    const changed = keys.length > 0;
    const follows = cat === "interface" ? `${meta.children} follow it` : `${meta.children} follows it`;
    const explanation = parent
      ? (changed ? `Own ${keys.map(key => FIELD[key]).join(", ")}` : `Follows ${parent}. Change a field to give ${meta.name} its own.`)
      : (changed ? follows : `${meta.name} font in Herdr settings. ${follows}.`);
    const reset = parent ? `Follow ${parent} again` : "Herdr default";
    const category = model.committed.typography.categories[cat];
    const layout = Object.values(category.provenance).find(p => p.source === "layout" && !p.inheritedFrom);
    return v_flex().id(`fonts-${cat}-fields`).w_full().gap(uiSize(8)).px(uiSize(12)).pt(uiSize(4)).pb(uiSize(12)).bg(t.raised)
      .child(label(r, "settings.help", t.dim, meta.where))
      .child(this.field(t, r, cat, "family", own))
      .child(this.field(t, r, cat, "size", own))
      .when(cat !== "interface", el => el.child(this.field(t, r, cat, "line_height", own)))
      .when(Boolean(layout), el => el.child(label(r, "settings.help", t.muted,
        `Layout ${layout.layout ?? "override"} sets its own value. Your Global preference is used by other layouts.`)))
      .child(h_flex().items_center().flex_wrap().gap(uiSize(8)).pt(uiSize(4)).border_t(1).border_color(t.border)
        .child(label(r, "settings.help", t.dim, explanation).flex_grow(1).min_w(0))
        .when(changed, el => el.child(this.control(t, r, `${cat}-reset-category`, reset,
          h_flex().items_center().gap(uiSize(5)).child(icon(parent ? "link" : "refresh", t.muted, 12)).child(reset),
          session.applying ? null : cx => {
            this.focus(`${cat}-header`);
            this.edit(cx, withoutCategory(model.draft, cat), `${meta.name} ${parent ? `follows ${parent} again` : "back to Herdr defaults"}`);
          }))));
  }

  field(t, r, cat, field, own) {
    const session = this.session;
    const model = session.model;
    const snapshot = model.committed.typography;
    const entry = snapshot.categories[cat];
    const provenance = entry.provenance[field === "line_height" ? "lineHeight" : field];
    const inherited = provenance.inheritedFrom;
    const fieldName = field === "family" ? "Font" : field === "size" ? "Size" : "Line height";
    const ownValue = own[field];
    const source = inherited ? `From ${CATEGORY[inherited].name}`
      : provenance.source === "layout" ? `From layout`
      : ownValue !== undefined ? null : field === "line_height" ? "Default" : "Herdr";
    const resetId = `${cat}-reset-${field}`;
    return h_flex().id(`fonts-${cat}-field-${field}`).w_full().gap(uiSize(8)).items_center()
      .child(label(r, "settings.label", t.muted, fieldName).w(uiSize(78)).flex_none())
      .child(h_flex().flex_1().min_w(0).gap(uiSize(8)).items_center()
        .child(field === "family" ? this.familyControl(t, r, cat, snapshot, inherited)
          : this.stepper(t, r, cat, field, snapshot, ownValue, inherited))
        .when(Boolean(source) && field !== "family", el => el.child(label(r, "settings.source", t.dim, source).min_w(0).truncate())))
      .child(div().flex_none().w(uiSize(26)).when(ownValue !== undefined, el => el.child(this.control(t, r, resetId,
        `Reset ${CATEGORY[cat].name} ${FIELD[field]}`, icon("refresh", t.dim, 12), session.applying ? null : cx => {
          this.focus(`${cat}-${field === "family" ? "family" : `less-${field}`}`);
          this.change(cat, field, undefined, cx);
        }, { quiet: true, title: true }).px(uiSize(5)))));
  }

  stepper(t, r, cat, field, snapshot, own, inherited) {
    const session = this.session;
    const entry = snapshot.categories[cat];
    const value = own ?? effective(snapshot, cat, field);
    const limitName = field === "size" ? (cat === "interface" || cat === "terminal" ? `${cat}Size` : "textSize")
      : cat === "terminal" ? "terminalLine" : "textLine";
    const limits = session.model.limits[limitName];
    const button = dir => {
      const next = field === "size" ? sizeStep(snapshot, session.model.draft, cat, dir, limits) : stepValue(value, 0.05 * dir, limits);
      const name = `${dir < 0 ? "Decrease" : "Increase"} ${CATEGORY[cat].name} ${FIELD[field]}`;
      return this.control(t, r, `${cat}-${dir < 0 ? "less" : "more"}-${field}`, name,
        icon(dir < 0 ? "minus" : "plus", next === undefined ? t.dim : t.muted, 12),
        next === undefined || session.applying ? null : cx => this.change(cat, field, next, cx), { quiet: true, title: true })
        .px(uiSize(5));
    };
    return h_flex().flex_none().items_center().rounded(uiSize(7)).border_1().border_color(t.border).bg(t.background)
      .when(Boolean(inherited), el => el.border_dashed().bg(t.raised))
      .child(button(-1)).child(label(r, "settings.value", inherited ? t.muted : t.foreground,
        formatField(field, value, own === undefined ? entry.sizeUnit : entry.editSizeUnit)).whitespace_nowrap().px(uiSize(3)))
      .child(button(1));
  }

  familyControl(t, r, cat, snapshot, inherited) {
    const session = this.session;
    const name = familyLabel(snapshot, cat);
    const isOpen = session.menu?.cat === cat;
    const trigger = this.control(t, r, `${cat}-family`, `${CATEGORY[cat].name} font: ${name.text}`,
      h_flex().w_full().min_w(0).gap(uiSize(4)).items_center()
        .child(label(r, "settings.value", inherited ? t.muted : t.foreground, name.text, name.family).flex_1().min_w(0).truncate())
        .child(icon("chevron-down", t.dim, 12)), session.applying ? null : cx => isOpen ? this.closeMenu(cx) : this.openMenu(cat, cx))
      .w_full().tooltip(name.tip).when(Boolean(inherited), el => el.border_dashed().bg(t.raised))
      .when(isOpen, el => el.border_color(t.accent));
    return div().w_full().min_w(0).child(Popup.new(`fonts-${cat}-popup`, trigger)
      .when(isOpen, el => el.content(this.familyMenu(t, r, cat, snapshot))));
  }

  familyMenu(t, r, cat, snapshot) {
    const session = this.session;
    const menu = session.menu;
    const parent = CATEGORY[cat].parent;
    const own = ownFields(session.model.draft, cat).family;
    const canFilter = Boolean(session.catalog);
    return v_flex().id("fonts-family-menu").role("group").accessibility_label(`${CATEGORY[cat].name} fonts`).w(uiSize(260)).rounded(uiSize(8)).border_1().border_color(t.border).bg(t.popover).shadow_md()
      .on_mouse_down_out((_e, cx) => this.closeMenu(cx)).on_hover((inside, cx) => { if (!inside) this.restoreFamily(cx); })
      .on_key_down((e, cx) => this.keyDown(e, cx)).on_action("overlay.close", (_e, cx) => this.escape(cx))
      .child(face(div(), r, "settings.value").px(uiSize(8)).py(uiSize(6)).border_b(1).border_color(t.border)
        .child(Input.new(this.familySearch).id("fonts-family-search").accessibility_label("Search installed fonts")
          .h(uiSize(28)).text_color(t.foreground)))
      .child(v_flex().id("fonts-family-options").role("list_box").accessibility_label(`Choose ${CATEGORY[cat].name} font`)
        .max_h(uiSize(270)).min_h(0).overflow_y_scrollbar().track_scroll(this.menuScroll).p(uiSize(4))
        .on_scroll_wheel((_e, cx) => cx.stop_propagation())
        .children(menu.options.map(({ family, shown, group }, i) => {
          const note = family === undefined && parent ? familyLabel(snapshot, parent).text : null;
          return v_flex().flex_none()
            .when(Boolean(group), el => el.child(label(r, "settings.source", t.muted, group.name)
              .id(`fonts-family-group-${group.id}`).role("heading").accessibility_label(group.name).px(uiSize(6)).pt(uiSize(6))))
            .child(h_flex().id(`fonts-family-option-${i}`).role("list_box_option").accessibility_label(shown).aria_selected(own === family)
              .when(menu.index === i, el => el.aria_active_descendant().bg(t.raised))
              .min_h(uiSize(26)).flex_none().gap(uiSize(6)).px(uiSize(6)).py(uiSize(2)).rounded(uiSize(5)).items_center().cursor_pointer()
              .hover(style => style.bg(t.hover))
              .on_hover((entered, cx) => { if (entered) { menu.index = i; this.tryFamily(family, cx); } })
              .on_click((_e, cx) => this.chooseFamily(family, cx))
              .child(label(r, "settings.value", t.foreground, shown, family).flex_1().min_w(0).truncate().tooltip(shown))
              .when(Boolean(note), el => el.child(label(r, "settings.source", t.dim, note).max_w(uiSize(96)).truncate()))
              .when(own === family, el => el.child(icon("check", t.accent, 12))));
        }))
        .when(canFilter && !menu.options.length, el => el.child(label(r, "settings.help", t.muted, "No matching installed fonts.").p(uiSize(6))))
        .when(session.loadingCatalog, el => el.child(label(r, "settings.help", t.muted, "Loading installed fonts…").p(uiSize(6))))
        .when(Boolean(session.catalogError), el => el.child(label(r, "settings.help", t.blocked, session.catalogError).role("alert").p(uiSize(6)))))
      .child(label(r, "settings.help", t.dim, "Hover or use ↑↓ to try a font live · Esc keeps the current one")
        .px(uiSize(8)).py(uiSize(5)).border_t(1).border_color(t.border));
  }

  lookToast(t) { return this.toast(t, typography().roles, false); }

  toast(t, roles, draft) {
    const n = this.notice;
    if (!n || Boolean(n.draft) !== draft) return null;
    const undo = draft ? n.canUndo && !this.session.applying : n.applied && !this.undoing;
    return h_flex().id(draft ? "fonts-draft-toast" : "fonts-look-toast").absolute().right(uiSize(16)).bottom(uiSize(16))
      .max_w_full().gap(uiSize(8)).items_center().px(uiSize(10)).py(uiSize(5)).rounded(uiSize(8)).bg(t.popover)
      .border_1().border_color(t.border).shadow_md().role(n.error ? "alert" : "status").accessibility_label(n.text)
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_mouse_up("left", (_e, cx) => cx.stop_propagation())
      .on_click((_e, cx) => cx.stop_propagation())
      .child(label(roles, "settings.label", n.error ? t.blocked : t.foreground, n.text).min_w(0))
      .when(Boolean(undo), el => el.child(this.control(t, roles, draft ? "draft-undo" : "apply-undo", "Undo", "Undo",
        cx => draft ? this.history(false, cx) : this.undoApply(cx, n.applied))));
  }
}
