import { div, svg } from "gpui-kit";
import { v_flex, h_flex, Button, Radio, InputState, Input, TextareaState, Textarea, Popup, Scrollbar } from "gpui-base";
import { typography, workflow, machines, spaces, uiText, uiSize, uiPixels } from "herdr";
import { modelChoices, currentModelLabel } from "./models.js";

const icon = name => `frame/settings/${name}.svg`;
const thinkingLevels = ["off", "minimal", "low", "medium", "high", "xhigh"]
  .map(id => ({ id, name: id === "xhigh" ? "Extra high" : id[0].toUpperCase() + id.slice(1) }));
// Prompt line height and room for the mode row, caption, and field padding.
const PROMPT_MIN_ROWS = 8;
const PROMPT_CHROME_HEIGHT = 108;
const EDITOR_GAP = 10;
const PROMPT_SCROLL_ITEM = 1;
const blankPrompt = text => /^[\s\u0085]*$/u.test(text ?? "");
const promptModes = [
  { id: "none", name: "None", help: "Use Pi’s normal system prompt. Saved text is not sent." },
  { id: "append", name: "Append", help: "Add the role text without removing Pi’s existing instructions." },
  { id: "replace", name: "Replace", help: "Replace Pi’s base instructions. Project instructions, skills, Herdr context, and tools still apply." },
];
const errorText = error => String(error?.message ?? error).replace(/^`herdr\.workflow`:\s*/, "");

export class WorkflowSettings {
  constructor(settings) {
    this.settings = settings;
    this.caption = settings.caption.bind(settings);
    this.card = settings.card.bind(settings);
    this.button = (t, id, label, onClick) => Button.new(id)
      .px(uiSize(12)).py(uiSize(5)).rounded(uiSize(7)).border_1().border_color(t.border)
      .bg(t.raised).text_size(uiText.body).text_color(onClick ? t.foreground : t.dim)
      .disabled(!onClick).accessibility_label(label).focus_visible(s => s.border_color(t.accent))
      .when(Boolean(onClick), el => el.cursor_pointer().hover(s => s.bg(t.hover)).on_click(onClick))
      .child(label);
    this.config = null;
    this.draft = null;
    this.original = null;
    this.confirmation = null;
    this.busy = false;
    this.loading = false;
    this.error = null;
    this.picking = null;
    this.machine = null; // null follows the selected space; "" is explicitly local
    this.catalog = null;
    this.catalogGeneration = 0;
    this.query = "";
    this.selected = 0;
    this.search = InputState.new({ placeholder: "Search or enter provider/model" });
    this.search.on("change", (_e, cx) => { this.query = this.search.value(); this.selected = 0; cx.notify(); });
    this.search.on("submit", (_e, cx) => this.chooseSelected(cx));
    this.inputs = {
      name: InputState.new({ placeholder: "Role name" }),
      description: InputState.new({ placeholder: "When to use this role" }),
    };
    for (const input of Object.values(this.inputs)) input.on("change", (_e, cx) => cx.notify());
    this.prompt = TextareaState.new({ placeholder: "Write instructions for this role…", rows: PROMPT_MIN_ROWS });
    this.promptRows = PROMPT_MIN_ROWS;
    this.promptFocused = false;
    this.prompt.on("focus", (_e, cx) => { this.promptFocused = true; cx.notify(); });
    this.prompt.on("blur", (_e, cx) => { this.promptFocused = false; cx.notify(); });
    this.prompt.on("change", (_e, cx) => {
      if (this.promptError && !blankPrompt(this.prompt.value())) this.promptError = null;
      cx.notify();
    });
  }

  refresh(cx) {
    if (this.loading || this.busy || this.draft) return;
    this.loading = true;
    this.error = null;
    cx.spawn(async cx => {
      try {
        const [config, defaults] = await Promise.all([workflow("get", null, true), workflow("defaults", null, true)]);
        this.config = config;
        this.defaults = defaults;
      }
      catch (error) { this.error = errorText(error); }
      finally { this.loading = false; cx.notify(); }
    });
  }

  catalogMachine() { return this.machine ?? spaces().find(space => space.active)?.machine ?? ""; }

  refreshCatalog(cx) {
    const generation = ++this.catalogGeneration;
    const machine = this.catalogMachine();
    if (machine !== this.loadedMachine) this.catalog = null;
    this.loadedMachine = machine;
    cx.spawn(async cx => {
      let catalog;
      try { catalog = await workflow("models", { machine }); }
      catch (error) { catalog = { models: [], error: errorText(error) }; }
      if (generation !== this.catalogGeneration) return;
      this.catalog = catalog;
      cx.notify();
    });
  }

  edit(profile, cx) {
    this.original = profile;
    this.restoring = false;
    this.draft = { systemPromptMode: "none", ...(profile ?? { name: "", description: "", model: "", fallbackModel: null, thinking: "high" }) };
    this.promptError = null;
    this.prompt.set_value(this.draft.systemPrompt ?? "");
    this.prompt.set_selected_range({ start: 0, end: 0 });
    this.error = null;
    this.confirmation = null;
    this.picking = null;
    for (const [field, input] of Object.entries(this.inputs)) input.set_value(this.draft[field] ?? "");
    this.initialFields = this.fields();
    if (!profile) this.inputs.name.focus();
    else this.settings.handle.focus();
    this.settings.bodyScroll.scroll_to_item(0);
    this.refreshCatalog(cx);
    cx.notify();
  }

  fields() {
    return {
      name: this.inputs.name.value(),
      description: this.inputs.description.value() || null,
      model: this.draft.model,
      fallbackModel: this.draft.fallbackModel ?? null,
      thinking: this.draft.thinking,
      systemPromptMode: this.draft.systemPromptMode,
      systemPrompt: this.prompt.value() || null,
    };
  }

  changes(fields) {
    return Object.fromEntries(Object.entries(fields).filter(([field, value]) => value !== this.initialFields[field]));
  }

  dirty() { return Boolean(this.draft && (this.restoring || Object.keys(this.changes(this.fields())).length)); }

  revert(cx) {
    if (this.busy || this.confirmation || !this.draft) return;
    const fields = this.initialFields;
    this.restoring = false;
    this.draft = { ...this.draft, ...fields };
    for (const [field, input] of Object.entries(this.inputs)) input.set_value(fields[field] ?? "");
    this.prompt.set_value(fields.systemPrompt ?? "");
    this.promptError = null;
    this.error = null;
    this.closePicker(cx);
  }

  restoreDraft(cx) {
    const shipped = this.defaults?.profiles.find(role => role.id === this.original?.id);
    if (!shipped || this.busy) return;
    this.restoring = true;
    this.draft = { systemPromptMode: "none", ...shipped };
    for (const [field, input] of Object.entries(this.inputs)) input.set_value(this.draft[field] ?? "");
    this.prompt.set_value(this.draft.systemPrompt ?? "");
    this.promptError = null;
    this.error = null;
    this.confirmation = null;
    this.settings.handle.focus();
    cx.notify();
  }

  requestLeave(next, cx) {
    if (this.busy) return;
    if (!this.draft) return next(cx);
    if (!this.dirty()) { this.leaveEditor(cx); return next(cx); }
    this.pendingLeave = next;
    this.confirmation = "discard";
    this.settings.bodyScroll.scroll_to_item(0);
    this.closePicker(cx);
  }

  back(cx) { this.requestLeave(() => {}, cx); }

  discard(cx) {
    const next = this.pendingLeave;
    this.leaveEditor(cx);
    next?.(cx);
  }

  cancelConfirmation(cx) {
    this.confirmation = null;
    this.pendingLeave = null;
    this.settings.handle.focus();
    cx.notify();
  }

  leaveEditor(cx) {
    this.draft = this.original = this.initialFields = null;
    this.pendingLeave = null;
    this.restoring = false;
    this.confirmation = null;
    this.error = null;
    this.closePicker(cx);
    this.catalogGeneration++;
  }

  // Keep the draft on failure. Normal edits update only changed fields;
  // restoring defaults explicitly replaces the whole role.
  save(cx) {
    if (this.busy || this.confirmation || !this.draft) return;
    const fields = this.fields();
    const { name, model } = fields;
    if (!name.trim() || !model) {
      this.error = { message: !name.trim() ? "Enter a name for this role." : "Choose a primary model or enter a provider/model ID." };
      if (!name.trim()) this.inputs.name.focus();
      cx.notify();
      return;
    }
    if (fields.systemPromptMode !== "none" && blankPrompt(fields.systemPrompt)) {
      this.promptError = "Enter a system prompt for Append or Replace.";
      this.settings.bodyScroll.scroll_to_item(PROMPT_SCROLL_ITEM);
      this.prompt.focus();
      cx.notify();
      return;
    }
    if (this.original) {
      const changes = this.restoring ? fields : this.changes(fields);
      if (!Object.keys(changes).length) return this.leaveEditor(cx);
      this.commit("set", { profile: this.original.id, ...changes }, cx, fields);
    } else {
      const base = name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "") || "role";
      const taken = new Set(this.config.profiles.map(role => role.id));
      let id = base;
      for (let n = 2; taken.has(id); n++) id = `${base}-${n}`;
      this.commit("add", { id, ...fields }, cx, fields);
    }
  }

  commit(action, args, cx, savedFields = null) {
    if (this.busy) return;
    this.busy = true;
    this.error = null;
    const removingFields = action === "remove" ? this.fields() : null;
    this.closePicker(cx);
    cx.spawn(async cx => {
      try { this.config = await workflow(action, args, true); }
      catch (error) {
        const denied = "Cannot save workflow.json: access denied: ";
        const detail = errorText(error);
        const title = action === "remove" ? "Couldn't remove the role" : "Couldn't save roles";
        this.error = detail.startsWith(denied)
          ? { message: `${title}: access to workflow.json was denied.`, detail: detail.slice(denied.length) }
          : { message: `${title}.`, detail };
      } finally { this.busy = false; }
      if (!this.error && removingFields && this.draft && Object.keys(removingFields).some(key => this.fields()[key] !== removingFields[key])) {
        this.original = null;
        this.initialFields = removingFields;
        this.confirmation = null;
        this.restoring = false;
        this.error = { message: "Role removed. Edits made during removal are kept as a new draft." };
        this.settings.bodyScroll.scroll_to_item(0);
        cx.notify();
      } else if (!this.error && savedFields && this.draft && Object.keys(savedFields).some(key => this.fields()[key] !== savedFields[key])) {
        this.original = this.config.profiles.find(role => role.id === (args.profile ?? args.id));
        this.initialFields = savedFields;
        this.restoring = false;
        cx.notify();
      } else if (!this.error) this.leaveEditor(cx);
      else {
        this.settings.bodyScroll.scroll_to_item(0);
        cx.notify();
      }
    });
  }

  canCancel() {
    return Boolean(this.picking || (this.confirmation && !this.busy));
  }

  cancel(cx) {
    if (this.picking) this.closePicker(cx);
    else this.cancelConfirmation(cx);
  }

  closePicker(cx) {
    this.picking = null;
    this.settings.handle.focus();
    cx.notify();
  }

  choices() {
    if (this.picking === "machine") return [
      { id: "", name: "This computer" },
      ...machines().filter(machine => machine.name).map(machine => ({
        id: machine.name,
        name: machine.name,
        details: machine.layout !== "ready" ? machine.layout : undefined,
      })),
    ];
    if (this.picking === "thinking") return thinkingLevels;
    if (this.picking === "systemPromptMode") return promptModes;
    return modelChoices(this.catalog, this.query, this.picking === "fallbackModel");
  }

  choose(choice, cx) {
    if (!this.draft || !this.picking || this.busy) return;
    if (this.picking === "machine") {
      this.machine = choice.id;
      this.refreshCatalog(cx);
    } else {
      this.draft[this.picking] = choice.id;
      if (this.picking === "systemPromptMode") this.promptError = null;
    }
    this.closePicker(cx);
  }

  chooseSelected(cx) {
    const choice = this.choices()[this.selected];
    if (choice) this.choose(choice, cx);
  }

  keyDown(event, cx) {
    if (!this.picking) return;
    if (event.key === "enter" && ["machine", "thinking", "systemPromptMode"].includes(this.picking)) this.chooseSelected(cx);
    else if (["up", "down"].includes(event.key)) {
      const count = this.choices().length;
      if (count) this.selected = (this.selected + (event.key === "down" ? 1 : count - 1)) % count;
      cx.notify();
    } else return;
    cx.stop_propagation();
  }

  picker(t, field, value, label) {
    const open = this.picking === field;
    const model = field === "model" || field === "fallbackModel";
    const width = uiSize(256);
    const trigger = h_flex().id(`wf-${field}`).w(width).max_w_full().min_w(0).h(uiSize(32)).px(uiSize(10)).gap(uiSize(8))
      .items_center().rounded(uiSize(7)).border_1().border_color(open ? t.accent : t.border).bg(t.raised)
      .text_size(uiText.body).text_color(this.busy ? t.dim : t.foreground).tooltip(value || label)
      .when(!this.busy, el => el.cursor_pointer().hover(s => s.bg(t.hover)).on_click((_e, cx) => {
        if (open) return this.closePicker(cx);
        this.picking = field;
        this.query = "";
        this.search.set_value("");
        this.selected = model ? 0 : Math.max(0, this.choices().findIndex(choice => choice.id === value));
        if (model) this.search.focus();
        else this.settings.handle.focus();
        cx.notify();
      }))
      .child(div().flex_1().min_w(0).truncate().child(label))
      .child(svg(icon("chevron-down")).size(uiSize(11)).flex_none().text_color(t.muted));
    return Popup.new(`wf-popup-${field}`, trigger)
      .when(open, el => el.content(this.pickerMenu(t, field, width, model)));
  }

  pickerMenu(t, field, width, model) {
    const choices = this.choices();
    const list = `wf-choices-${field}`;
    const rowHeight = model ? 39 : 28;
    return v_flex().w(width).rounded(uiSize(8)).border_1().border_color(t.border).bg(t.background)
      .on_mouse_down_out((_e, cx) => { if (this.picking === field) this.closePicker(cx); })
      .on_scroll_wheel((_e, cx) => cx.stop_propagation())
      .when(model, el => el.child(div().px(uiSize(10)).py(uiSize(6)).border_b(1).border_color(t.border)
        .child(Input.new(this.search).w_full().h(uiSize(30)).text_size(uiText.body).text_color(t.foreground))))
      .child(div().relative().h(uiSize(Math.min(194, Math.max(46, choices.length * rowHeight + 8))))
        .child(v_flex().id(list).absolute().inset_0().overflow_y_scroll().p(uiSize(4)).pr(uiSize(10))
          .when(!choices.length, el => el.child(div().p(uiSize(5)).text_size(uiText.secondary).text_color(t.muted)
            .child("No matches. Enter a provider/model ID to use it.")))
          .children(choices.map((choice, index) => v_flex().id(`${list}-${index}`).h(uiSize(rowHeight)).flex_none().px(uiSize(8))
            .justify_center().rounded(uiSize(5)).min_w(0).cursor_pointer().hover(s => s.bg(t.hover))
            .when(index === this.selected, el => el.bg(t.hover))
            .on_click((_e, cx) => this.choose(choice, cx))
            .child(div().truncate().text_size(uiText.body).text_color(t.foreground).child(choice.name))
            .when(Boolean(choice.details || (model && choice.id && !choice.manual)), el => el.child(div().truncate()
              .text_size(uiText.caption).text_color(t.muted).child(choice.details ?? choice.id))))))
        .child(Scrollbar.vertical(list).mode("always").absolute().inset_0()));
  }

  notice(t, id, message, action, errorDetail) {
    return h_flex().id(id).w_full().gap(uiSize(12)).items_center().px(uiSize(14)).py(uiSize(10))
      .rounded(uiSize(8)).border_1().border_color(t.border).bg(t.surface)
      .child(v_flex().flex_1().min_w(0).gap(uiSize(3))
        .child(div().text_size(uiText.secondary).line_height(typography("settings.help").lineHeight).text_color(errorDetail === undefined ? t.foreground : t.blocked).child(message))
        .when(Boolean(errorDetail), el => el.child(this.caption(t, errorDetail))))
      .when(Boolean(action), el => el.child(action.flex_none()));
  }

  disabledNotice(t) {
    return this.notice(t, "wf-disabled", "Workflow is off. You can still edit and save roles.",
      this.button(t, "wf-open-integrations", "Open Integrations", (_e, cx) => this.settings.showSection("integrations", cx)));
  }

  list(t, enabled) {
    const profiles = this.config?.profiles ?? [];
    const roles = profiles.map(role => Button.new(`wf-role-${role.id}`).flex().flex_row().w_full().px(uiSize(16)).py(uiSize(12))
      .gap(uiSize(12)).items_center().rounded(uiSize(10)).cursor_pointer().hover(s => s.bg(t.hover))
      .disabled(this.loading || this.busy).focus_visible(s => s.bg(t.hover)).accessibility_label(`Edit ${role.name}`)
      .on_click((_e, cx) => { if (!this.loading && !this.busy) this.edit(role, cx); })
      .child(v_flex().flex_1().min_w(0).gap(uiSize(3))
        .child(div().text_size(uiText.body).text_color(t.foreground).child(role.name))
        .when(Boolean(role.description), el => el.child(div().text_size(uiText.secondary).text_color(t.muted).child(role.description)))
        .child(h_flex().items_center().gap(uiSize(6)).flex_wrap()
          .child(div().text_size(uiText.caption).text_color(t.muted).child(`${role.model} · ${thinkingLevels.find(level => level.id === role.thinking)?.name ?? role.thinking}`))
          .when(role.systemPromptMode === "append" || role.systemPromptMode === "replace", el => el.child(
            div().px(uiSize(6)).rounded_full().border_1().border_color(t.border).text_size(uiText.caption)
              .text_color(t.foreground)
              .child(role.systemPromptMode === "append" ? "Appends prompt" : "Replaces prompt")))))
      .child(svg(icon("chevron-right")).size(uiSize(14)).text_color(t.muted)));
    return v_flex().w_full().gap(uiSize(10))
      .child(h_flex().w_full().justify_between().items_center().gap(uiSize(10))
        .child(div().text_size(uiText.heading).font_weight(typography("weights").label).text_color(t.foreground).child("Workflow"))
        .child(this.button(t, "wf-add", "Add role", this.config && !this.loading && !this.busy ? (_e, cx) => this.edit(null, cx) : null)))
      .child(div().text_size(uiText.secondary).text_color(t.muted).child("Roles tell agents what model, thinking level and system prompt to use for different kinds of work. Roles are shared by all machines."))
      .child(this.card(t, [v_flex().w_full().gap(uiSize(8)).px(uiSize(16)).py(uiSize(12))
        .child(div().text_size(uiText.body).text_color(t.foreground).child("Helpers open"))
        .child(this.caption(t, "Choose where new helpers appear across the App. Running helpers stay where they are."))
        .child(h_flex().w_full().gap(uiSize(8)).children([
          { id: "popup", name: "In a popup" },
          { id: "space", name: "In their own space" },
        ].map((option, index) => {
          const selected = (this.settings.person.agents?.helpers ?? "popup") === option.id;
          return Radio.new(`wf-helpers-${option.id}`).flex().flex_1().items_center().gap(uiSize(6))
            .px(uiSize(10)).py(uiSize(9)).rounded(uiSize(8)).border_2()
            .border_color(selected ? t.accent : t.border).bg(t.raised)
            .checked(selected).set_position(index + 1, 2).accessibility_label(option.name)
            .focus_visible(s => s.border_color(t.foreground)).cursor_pointer().hover(s => s.bg(t.hover))
            .on_change((_checked, cx) => this.settings.change(p => {
              p.agents = { ...(p.agents ?? {}), helpers: option.id };
            }, cx))
            .child(h_flex().size(uiSize(12)).rounded_full().border_1().border_color(selected ? t.accent : t.muted)
              .items_center().justify_center().when(selected, el => el.child(div().size(uiSize(6)).rounded_full().bg(t.accent))))
            .child(div().text_size(uiText.body).text_color(t.foreground).child(option.name));
        }))) ]))
      .when(!enabled, el => el.child(this.disabledNotice(t)))
      .when(this.loading && !this.config, el => el.child(this.caption(t, "Loading roles…")))
      .when(Boolean(this.error), el => el.child(this.notice(t, "wf-load-error", this.error.message ?? this.error,
        this.button(t, "wf-retry", "Retry", (_e, cx) => this.refresh(cx)), this.error.detail ?? "")))
      .when(Boolean(this.config), el => el.child(this.card(t, roles.length ? roles : [
        v_flex().px(uiSize(16)).py(uiSize(14)).gap(uiSize(8))
          .child(div().text_size(uiText.body).text_color(t.foreground).child("No roles yet."))
          .child(this.caption(t, "Add one to let agents start other agents with a chosen model, thinking level and system prompt."))
          .child(h_flex().gap(uiSize(8))
            .child(this.button(t, "wf-empty-add", "Add role", this.busy ? null : (_e, cx) => this.edit(null, cx)))
            .child(this.button(t, "wf-restore-all", "Restore shipped roles", this.busy ? null : (_e, cx) => this.commit("restore_defaults", null, cx)))),
      ])));
  }

  promptEditor(t) {
    const mode = promptModes.find(({ id }) => id === this.draft.systemPromptMode) ?? promptModes[0];
    const inactive = mode.id === "none" && !this.promptFocused;
    return this.card(t, [v_flex().w_full()
      .child(v_flex().w_full().gap(uiSize(10)).px(uiSize(16)).pt(uiSize(12))
        .child(div().text_size(uiText.body).text_color(t.foreground).child("System prompt"))
        .child(h_flex().w_full().items_stretch().gap(uiSize(8)).children(promptModes.map((option, index) => {
          const selected = mode.id === option.id;
          return Radio.new(`wf-prompt-mode-${option.id}`).flex().flex_col().flex_1().min_w(0).gap(uiSize(3))
            .px(uiSize(10)).py(uiSize(9)).rounded(uiSize(8)).border_2()
            .border_color(selected ? t.accent : t.border).bg(t.raised)
            .checked(selected).set_position(index + 1, promptModes.length)
            .disabled(this.busy || Boolean(this.confirmation)).accessibility_label(`${option.name}: ${option.help}`)
            .focus_visible(s => s.border_color(t.foreground))
            .on_change((_checked, cx) => { this.draft.systemPromptMode = option.id; this.promptError = null; cx.notify(); })
            .when(!this.busy && !this.confirmation, el => el.cursor_pointer().hover(s => s.bg(t.hover)))
            .child(h_flex().items_center().gap(uiSize(6))
              .child(h_flex().size(uiSize(12)).rounded_full().border_1().border_color(selected ? t.accent : t.muted)
                .items_center().justify_center().when(selected, el => el.child(div().size(uiSize(6)).rounded_full().bg(t.accent))))
              .child(div().text_size(uiText.body).text_color(t.foreground).child(option.name)))
            .child(div().text_size(uiText.caption).line_height(typography("sidebar.caption").lineHeight).text_color(t.muted).child(option.help));
        }))))
      .child(v_flex().id("wf-system-prompt").w_full().gap(uiSize(6)).px(uiSize(16)).py(uiSize(10))
        .child(Textarea.new(this.prompt).w_full().p(uiSize(10)).rounded(uiSize(7)).border_1()
          .border_color(this.promptError ? t.blocked : this.promptFocused ? t.accent : t.border)
          .bg(inactive ? t.surface : t.raised).text_size(uiText.body).line_height(typography("legacy.workflowPrompt").lineHeight)
          .text_color(inactive ? t.muted : t.foreground))
        .when(Boolean(this.promptError), el => el.child(div().id("wf-prompt-error").text_size(uiText.secondary)
          .text_color(t.blocked).child(this.promptError)))
        .child(this.caption(t, "Changes apply to new sessions only.")))
    ]);
  }

  editor(t, enabled) {
    const role = this.draft;
    const name = this.inputs.name.value();
    const title = name.trim() ? name : this.original ? "Edit role" : "Add role";
    const inputRow = (field, label, about) => v_flex().id(`wf-${field}`).w_full().gap(uiSize(5)).px(uiSize(16)).py(uiSize(10))
      .child(div().text_size(uiText.body).text_color(t.foreground).child(label))
      .child(Input.new(this.inputs[field]).w_full().h(uiSize(32)).px(uiSize(10)).rounded(uiSize(7)).border_1()
        .border_color(t.border).bg(t.raised).text_size(uiText.body).text_color(t.foreground))
      .when(Boolean(about), el => el.child(div().text_size(uiText.secondary).text_color(t.muted).child(about)));
    const modelRow = (field, label, about) => this.settings.row(t, label, about,
      this.picker(t, field, role[field], currentModelLabel(this.catalog, role[field], field === "fallbackModel")));
    const machine = this.catalogMachine();
    const catalogNotes = [
      !this.catalog || this.catalog.loading ? "Reading Pi models…" : null,
      this.catalog?.error,
      ...(this.catalog?.diagnostics ?? []).map(item => item.message),
      this.catalog?.installation?.error ? `Extension installation failed: ${this.catalog.installation.error}` : null,
    ].filter(Boolean);
    const dirty = this.dirty();
    const canSave = !this.busy && !this.confirmation && (dirty || !this.original);
    const save = this.button(t, "wf-save", this.busy && !this.confirmation ? "Saving…" : this.original ? "Save role" : "Add role",
      canSave ? (_e, cx) => this.save(cx) : null)
      .when(canSave, el => el.bg(t.accent).text_color(t.accent_foreground).hover(s => s.border_color(t.foreground)));
    const header = v_flex().id("wf-editor").w_full().gap(uiSize(EDITOR_GAP))
      .child(h_flex().items_center().gap(uiSize(10))
        .child(this.button(t, "wf-back", "← Back", !this.busy && this.confirmation !== "discard" ? (_e, cx) => this.back(cx) : null))
        .child(div().id("wf-editor-title").flex_1().min_w(0).truncate().text_size(uiText.heading).font_weight(typography("weights").label).text_color(t.foreground).child(title))
        .when(dirty, el => el.child(h_flex().id("wf-unsaved").items_center().gap(uiSize(6))
          .child(div().size(uiSize(7)).rounded_full().bg(t.working))
          .child(div().text_size(uiText.secondary).text_color(t.muted).child("Unsaved")))
          .child(this.button(t, "wf-revert", "Revert", !this.busy && !this.confirmation ? (_e, cx) => this.revert(cx) : null)))
        .child(save.flex_none()))
      .when(Boolean(this.error), el => el.child(this.notice(t, "wf-save-error", this.error.message, null, this.error.detail ?? "")))
      .when(this.confirmation === "discard", el => el.child(this.notice(t, "wf-discard-confirmation", "Discard changes?",
        h_flex().gap(uiSize(8))
          .child(this.button(t, "wf-keep-editing", "Keep editing", (_e, cx) => this.cancelConfirmation(cx)))
          .child(this.button(t, "wf-discard", "Discard changes", (_e, cx) => this.discard(cx)).text_color(t.blocked)))))
      .when(!enabled, el => el.child(this.disabledNotice(t)))
      .child(this.card(t, [
        inputRow("name", "Name"),
        inputRow("description", "Description", "Agents read this to decide when to use the role."),
      ]))
      .child(this.card(t, [
        this.settings.row(t, "Model catalog", "Browse Pi models configured on this machine.",
          this.picker(t, "machine", machine, machine || "This computer")),
        modelRow("model", "Primary model"),
        modelRow("fallbackModel", "Fallback model", "Used if the primary model cannot start."),
        this.settings.row(t, "Thinking", null, this.picker(t, "thinking", role.thinking,
          thinkingLevels.find(level => level.id === role.thinking)?.name ?? role.thinking)),
      ]))
      .when(catalogNotes.length > 0, el => el.child(this.caption(t, catalogNotes.join("\n"))));
    // The Settings scroll handle can only reveal direct children.
    const sections = [header, div().pt(uiSize(EDITOR_GAP)).child(this.promptEditor(t))];
    if (this.original) sections.push(v_flex().pt(uiSize(EDITOR_GAP)).gap(uiSize(8))
      .when(this.confirmation === "restore", el => el.child(this.notice(t, "wf-restore-confirmation",
        "Restore the shipped values? This replaces name, models, thinking and the system prompt in the draft.",
        h_flex().gap(uiSize(8))
          .child(this.button(t, "wf-restore-cancel", "Cancel", (_e, cx) => this.cancelConfirmation(cx)))
          .child(this.button(t, "wf-restore-confirm", "Restore defaults", (_e, cx) => this.restoreDraft(cx)).text_color(t.blocked)))))
      .when(this.confirmation === "remove", el => el.child(this.notice(t, "wf-remove-confirmation",
        `Remove ${this.original.name}? Running sessions keep their model and system prompt.`,
        h_flex().gap(uiSize(8))
          .child(this.button(t, "wf-remove-cancel", "Cancel", this.busy ? null : (_e, cx) => this.cancelConfirmation(cx)))
          .child(this.button(t, "wf-remove-confirm", "Remove role", this.busy ? null : (_e, cx) => this.commit("remove", { profile: this.original.id }, cx))
            .text_color(t.blocked)))))
      .when(!this.confirmation, el => el.child(h_flex().gap(uiSize(8)).items_center().flex_wrap()
        .when(Boolean(this.defaults?.profiles.some(role => role.id === this.original.id)), row => row.child(
          this.button(t, "wf-restore", "Restore shipped defaults…", this.busy ? null : (_e, cx) => { this.confirmation = "restore"; cx.notify(); })))
        .child(this.button(t, "wf-remove", "Remove role…", this.busy ? null : (_e, cx) => { this.confirmation = "remove"; cx.notify(); })
          .when(!this.busy, button => button.text_color(t.blocked))))));
    return sections;
  }

  render(t, enabled, height, cx) {
    if (!this.draft) return [this.list(t, enabled)];
    const rows = Math.max(1, Math.floor((height - uiPixels(PROMPT_CHROME_HEIGHT)) / typography("legacy.workflowPrompt").lineHeightDip));
    if (this.promptRows !== rows) {
      this.promptRows = rows;
      // Apply the native editor size after render. The display map counts soft-wrapped rows.
      cx.spawn(async cx => {
        await cx.sleep(0);
        if (this.promptRows !== rows) return;
        this.prompt.set_auto_grow(Math.min(PROMPT_MIN_ROWS, rows), rows);
        cx.notify();
      });
    }
    return this.editor(t, enabled);
  }
}
