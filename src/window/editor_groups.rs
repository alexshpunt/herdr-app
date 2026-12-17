//! The workspace owns editor strips. The title bar still owns window controls.
use super::*;

pub(super) const GROUP_STRIP_HEIGHT: f32 = 35.;
pub(super) const GRID: &str = "\0editor-grid";

pub(super) fn group_body(group: &str) -> String {
    format!("{group}#editor-body")
}

fn group_slot(group: &str) -> String {
    format!("{group}#editor-strip")
}

impl AppWindow {
    pub(super) fn group_strips<'a>(
        &'a self,
        space: &'a model::Space,
    ) -> impl Iterator<Item = (String, Instance)> + 'a {
        let provider = self
            .shown_chrome()
            .visible_blocks()
            .into_iter()
            .find_map(|node| match node.content() {
                Some(Content::Mod { name, props })
                    if self.view_mod(name).is_some_and(|m| m.hint.tab_group_strip) =>
                {
                    Some((name, props))
                }
                _ => None,
            });
        space.group_ids().filter_map(move |group| {
            let (name, props) = provider?;
            let mut props = Value::Object(props.as_object().cloned().unwrap_or_default());
            props["editor_groups"] = json!("strip");
            props["group"] = json!(group);
            props["space"] = json!(space.id);
            Some((
                group_slot(group),
                Instance {
                    name: name.clone(),
                    props,
                },
            ))
        })
    }

    pub(super) fn render_group(
        &self,
        node: &Node,
        focused: &HashSet<String>,
        scope: corners::Scope<'_>,
        rendered_dividers: &mut HashSet<(String, usize)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(space) = self.model.active_space() else {
            return div().into_any_element();
        };
        let Some(tab) = space.group_selected(&node.id) else {
            return div().into_any_element();
        };
        let slot = group_slot(&node.id);
        let strip = if self
            .copies
            .get(&slot)
            .is_some_and(|copy| copy.root.is_some())
        {
            self.render_slot(&slot, cx)
        } else {
            self.native_group_strip(space, &node.id, tab, cx)
        };
        let style = self.pane_style();
        let frame = self.pane_frame_for(tab);
        let scope = style.map_or(scope, |style| scope.for_tab(node, &tab.root, style));
        let bounds = self.bounds.clone();
        let body = group_body(&node.id);
        div()
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .h(crate::ui_scale::length(GROUP_STRIP_HEIGHT))
                    .child(strip),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        canvas(
                            move |b, _, _| {
                                bounds.borrow_mut().insert(body, b);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(self.render_node(
                        tab.shown(),
                        focused,
                        frame,
                        scope,
                        rendered_dividers,
                        cx,
                    )),
            )
            .into_any_element()
    }

    /// Generic group strips for compositions without an opted-in mod.
    fn native_group_strip(
        &self,
        space: &model::Space,
        group: &str,
        selected: &Tab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = json!({"space": space.id, "group": group});
        let selected_label = Model::tab_name(space, selected);
        let row = div()
            .id(SharedString::from(format!("editor-strip-{group}")))
            .relative()
            .h_full()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .overflow_x_scroll()
            .child(pane_drag::region_element(
                space.id.clone(),
                group.into(),
                None,
                selected_label.clone(),
            ));
        div().relative().size_full().flex().items_center().px(crate::ui_scale::length(5.)).gap(crate::ui_scale::length(4.))
            .bg(c("chrome")).border_b_1().border_color(c("border"))
            .child(div().relative().flex_none().w(crate::ui_scale::length(15.)).h(crate::ui_scale::length(24.)).flex().items_center().justify_center()
                .text_color(c("dim")).child("⠿").child(pane_drag::region_handle(space.id.clone(), group.into(), selected_label)))
            .child(row.children(space.group_tabs(group).filter(|tab| tab.settled.is_none() || tab.id == selected.id).map(|tab| {
                let selected = tab.id == selected.id;
                let name = Model::tab_name(space, tab);
                let (tab_id, close_id, menu_id, space_id) = (tab.id.clone(), tab.id.clone(), tab.id.clone(), space.id.clone());
                div().id(SharedString::from(format!("editor-tab-{tab_id}")))
                    .debug_selector({ let id = tab.id.clone(); move || format!("editor-tab-{id}") })
                    .relative().flex_none().flex().items_center().gap(crate::ui_scale::length(6.)).px(crate::ui_scale::length(8.)).h(crate::ui_scale::length(27.))
                    // The expanded close target extends one design pixel past the old padding.
                    .when(selected, |d| d.pr(crate::ui_scale::length(9.)))
                    .rounded(crate::ui_scale::length(5.)).type_role("chrome.tab")
                    .text_color(if selected { c("foreground") } else { c("muted") })
                    .when(selected, |d| d.bg(c("raised")))
                    .hover(|d| d.bg(c("hover")))
                    .child(pane_drag::region_element(space.id.clone(), group.into(), Some(tab_id), name.clone()))
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, w, cx| {
                        this.run_key("tab.close", json!({"id": close_id}), w, cx);
                        cx.stop_propagation();
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, w, cx| {
                        let props = json!({"mod":"menu", "kind":"popup", "width":200,
                            "props":{"tab":"tab", "target":{"id": menu_id, "space":space_id}}});
                        this.open_overlay(mods::new_overlay_id(), props, w, cx);
                        cx.stop_propagation();
                    }))
                    .child(div().max_w(crate::ui_scale::length(156.)).truncate().child(name))
                    .when(selected, |d| {
                        let id = tab.id.clone();
                        d.child(crate::ui_scale::icon_button("close").focusable(false).debug_selector({ let id = id.clone(); move || format!("editor-tab-close-{id}") }).cursor_pointer().text_color(c("dim")).hover(|s| s.text_color(c("foreground")))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, w, cx| this.run_key("tab.close", json!({"id":id}), w, cx)))
                            .child("×"))
                    })
            })))
            .child(crate::ui_scale::icon_button(SharedString::from(format!("new-tab-{group}"))).focusable(false)
                .flex_none().px(crate::ui_scale::length(6.)).cursor_pointer().text_color(c("dim")).hover(|s| s.text_color(c("foreground")))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, w, cx| this.run_key("tab.new", target.clone(), w, cx)))
                .child("+"))
            .into_any_element()
    }
}
