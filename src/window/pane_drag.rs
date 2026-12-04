//! One App-owned pointer gesture for tabs and whole editor groups.
use super::*;
use crate::layout::Edge;

mod strip;
pub(crate) use strip::{group_dock_component, tab_dock_component};
pub(super) use strip::{TabRegions, region_element, region_handle};
use strip::{TabSlot, insertion_line, nearest_slot};

const DRAG_THRESHOLD: f32 = 4.;
const PLANNED_GROUP: &str = "\0editor-drag-group";
const PLANNED_SPLIT: &str = "\0editor-drag-split";

#[derive(PartialEq, Eq)]
enum Source {
    Tab { id: String, group: String, legacy_region: bool },
    Group(String),
}

enum Stage {
    Pressed,
    Moving { at: Point<Pixels>, sampled: Option<DropPreview> },
    Canceled,
}

pub(super) struct PaneDrag {
    source: Source,
    space: String,
    label: String,
    down: Point<Pixels>,
    stage: Stage,
}

#[derive(PartialEq, Eq)]
struct TabInsertion {
    anchor: String,
    after: bool,
}

#[derive(PartialEq, Eq)]
enum Placement {
    Insert { group: String, anchor: TabInsertion },
    Join { group: String },
    Split { group: String, edge: Edge },
}

impl Placement {
    fn live(&self, space: &model::Space) -> bool {
        let group = match self {
            Self::Join { group } | Self::Split { group, .. } => group,
            Self::Insert { group, anchor } => {
                if space.group_of(&anchor.anchor) != Some(group) { return false; }
                group
            }
        };
        space.group_ids().any(|id| id == group)
    }

    fn apply(&self, space: &mut model::Space, source: &Source, new_group: String, split: String) -> bool {
        if !self.live(space) { return false; }
        match (self, source) {
            (Self::Insert { group, anchor }, Source::Tab { id, .. }) => space.dock_tab(id, group, Some((&anchor.anchor, anchor.after))),
            (Self::Join { group }, Source::Tab { id, group: from, .. }) => from != group && space.dock_tab(id, group, None),
            (Self::Split { group, edge }, Source::Tab { id, .. }) => space.split_tab_to(id, group, *edge, new_group, split),
            (Self::Split { group, edge }, Source::Group(from)) => space.move_group_to(from, group, *edge, split),
            _ => false,
        }
    }
}

#[derive(PartialEq)]
struct DropPreview {
    place: Placement,
    bounds: Bounds<Pixels>,
}

impl DropPreview {
    fn paint(&self, window: &mut Window) {
        let accent = c("accent");
        let bounds = self.bounds;
        if matches!(self.place, Placement::Insert { .. }) {
            crate::browser::cover_bounds(bounds, window);
            window.paint_quad(gpui::fill(bounds, accent));
            return;
        }

        // Draw the fill over GPUI panes, but only cut out the outline from a
        // native WebView. Cutting out the entire rectangle hides the page.
        window.paint_quad(gpui::fill(bounds, accent.opacity(0.18)));
        let line = settings::z(2.).min(bounds.size.width * 0.5).min(bounds.size.height * 0.5);
        let wide = size(bounds.size.width, line);
        let tall = size(line, bounds.size.height);
        for edge in [
            Bounds::new(bounds.origin, wide),
            Bounds::new(point(bounds.left(), bounds.bottom() - line), wide),
            Bounds::new(bounds.origin, tall),
            Bounds::new(point(bounds.right() - line, bounds.top()), tall),
        ] {
            crate::browser::cover_bounds(edge, window);
            window.paint_quad(gpui::fill(edge, accent));
        }
    }
}

fn has_area(bounds: Bounds<Pixels>) -> bool {
    bounds.size.width > px(0.) && bounds.size.height > px(0.)
}

/// The outer quarter of the content chooses its nearest edge, the center joins.
fn drop_zone(bounds: Bounds<Pixels>, at: Point<Pixels>) -> Option<Option<Edge>> {
    if !bounds.contains(&at) || !has_area(bounds) { return None; }
    let x = f32::from(at.x - bounds.origin.x) / f32::from(bounds.size.width);
    let y = f32::from(at.y - bounds.origin.y) / f32::from(bounds.size.height);
    let (distance, edge) = [(x, Edge::Left), (1. - x, Edge::Right), (y, Edge::Top), (1. - y, Edge::Bottom)]
        .into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
    Some((distance < 0.25).then_some(edge))
}

fn crossed_threshold(down: Point<Pixels>, at: Point<Pixels>) -> bool {
    (at.x - down.x).abs().max((at.y - down.y).abs()) >= settings::z(DRAG_THRESHOLD)
}

impl AppWindow {
    fn editor_press(&mut self, target: &strip::Region, rendered_label: Option<&str>, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(space) = self.model.active_space().filter(|s| s.id == target.space && self.shows_tab()) else { return false };
        let group = target.group.as_deref();
        let name = |tab| rendered_label.filter(|label| !label.is_empty())
            .map_or_else(|| Model::tab_name(space, tab), str::to_owned);
        let (source, label) = if let Some(id) = target.tab.as_deref() {
            let Some(tab) = space.tab(id) else { return false };
            let Some(actual) = space.group_of(id).filter(|actual| group.is_none_or(|group| *actual == group)) else { return false };
            if event.click_count == 2 {
                self.pane_drag = None;
                self.run_key("tab.rename", json!({"id":id}), window, cx);
                return true;
            }
            (Source::Tab { id: id.into(), group: actual.into(), legacy_region: group.is_none() }, format!("Tab · {}", name(tab)))
        } else {
            let Some(group) = group else { return false };
            let Some(tab) = space.group_selected(group) else { return false };
            let count = space.group_tabs(group).count();
            let noun = if count == 1 { "tab" } else { "tabs" };
            (Source::Group(group.into()), format!("Group · {} ({count} {noun})", name(tab)))
        };
        self.pane_drag = Some(PaneDrag { source, space: space.id.clone(), label, down: event.position, stage: Stage::Pressed });
        cx.notify();
        true
    }

    fn drag_space(&self, drag: &PaneDrag) -> Option<&model::Space> {
        let space = self.model.active_space().filter(|s| s.id == drag.space && self.shows_tab())?;
        let valid = match &drag.source {
            Source::Tab { id, group, .. } => space.tab(id).is_some() && space.group_of(id) == Some(group),
            Source::Group(id) => space.group_ids().any(|g| g == id),
        };
        valid.then_some(space)
    }

    fn strip_drop(&self, drag: &PaneDrag, space: &model::Space, group: &str, at: Point<Pixels>, viewport: Bounds<Pixels>) -> Option<DropPreview> {
        let Source::Tab { id, .. } = &drag.source else { return None };
        if self.tab_dock_regions.tab(&space.id, Some(group), id).is_some_and(|b| b.contains(&at)) { return None; }
        let slots: Vec<_> = space.group_tabs(group).filter(|t| t.id != *id).filter_map(|tab| {
            Some(TabSlot { id: tab.id.as_str(), bounds: self.tab_dock_regions.tab(&space.id, Some(group), &tab.id)? })
        }).collect();
        let (slot, after) = nearest_slot(&slots, at.x)?;
        let place = Placement::Insert { group: group.into(), anchor: TabInsertion { anchor: slot.id.into(), after } };
        Some(DropPreview { place, bounds: insertion_line(viewport, slot.bounds, after) })
    }

    fn drop_at(&self, drag: &PaneDrag, at: Point<Pixels>, viewport: Size<Pixels>) -> Option<DropPreview> {
        let space = self.drag_space(drag).filter(|s| s.zoom_group.is_none())?;
        let window_bounds = Bounds::new(Point::default(), viewport);
        if !window_bounds.contains(&at) || self.overlays.iter().any(|o| o.kind.modal_keys()) { return None; }
        let geometry = self.bounds.borrow();
        if self.overlays.iter().any(|o| geometry.get(&o.slot).is_some_and(|b| b.contains(&at))) { return None; }
        for group in space.group_ids() {
            if let Some(strip) = self.tab_dock_regions.strip(&space.id, Some(group)).filter(|b| b.contains(&at)) {
                return self.strip_drop(drag, space, group, at, strip);
            }
            let Some(body) = geometry.get(&editor_groups::group_body(group)).copied() else { continue };
            let Some(edge) = drop_zone(body, at) else { continue };
            drop(geometry);
            if let Some(edge) = edge {
                let place = Placement::Split { group: group.into(), edge };
                let mut projected = space.clone();
                if !place.apply(&mut projected, &drag.source, PLANNED_GROUP.into(), PLANNED_SPLIT.into()) { return None; }
                let moved = match &drag.source { Source::Group(from) => from, _ => PLANNED_GROUP };
                let rect = self.editor_group_bounds(&projected, moved)?.intersect(&window_bounds);
                return has_area(rect).then_some(DropPreview { place, bounds: rect });
            }
            let Source::Tab { group: from, .. } = &drag.source else { return None };
            return (from != group).then_some(DropPreview { place: Placement::Join { group: group.into() }, bounds: body.intersect(&window_bounds) });
        }
        None
    }

    fn editor_drag_allowed(&self) -> bool {
        let chrome = self.shown_chrome();
        chrome.visible_blocks().into_iter().find(|n| matches!(n.content(), Some(Content::Context { .. })))
            .and_then(|block| chrome.path_to(&block.id))
            .and_then(|path| path.iter().rev().find_map(|id| chrome.find(id)?.movable))
            .unwrap_or(true)
    }

    fn pane_move(&mut self, at: Point<Pixels>, pressed: bool, viewport: Size<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.pane_drag.as_ref() else { return };
        if !pressed { self.pane_drag = None; cx.notify(); return; }
        match &drag.stage {
            Stage::Canceled => return,
            Stage::Pressed if !crossed_threshold(drag.down, at) => return,
            Stage::Pressed if !self.editor_drag_allowed() => { self.cancel_pane_drag(cx); return; }
            Stage::Moving { sampled: Some(sampled), .. } if !self.drag_space(drag).is_some_and(|s| sampled.place.live(s)) => {
                self.cancel_pane_drag(cx);
                return;
            }
            // A changed layout under a stationary pointer is not a new aim.
            Stage::Moving { at: previous, .. } if *previous == at => return,
            _ => {}
        }
        let sampled = self.drop_at(drag, at, viewport);
        if let Some(drag) = &mut self.pane_drag { drag.stage = Stage::Moving { at, sampled }; }
        cx.notify();
    }

    pub(super) fn pane_drag_moving(&self) -> bool {
        self.pane_drag.as_ref().is_some_and(|d| matches!(d.stage, Stage::Moving { .. }))
    }

    pub(super) fn cancel_pane_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = &mut self.pane_drag else { return false };
        if matches!(drag.stage, Stage::Canceled) { return false; }
        // Consume this gesture's eventual release, not the next Escape key.
        drag.stage = Stage::Canceled;
        cx.notify();
        true
    }

    fn pane_release(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.pane_drag.take() else { return false };
        cx.notify();
        match &drag.stage {
            Stage::Pressed if !crossed_threshold(drag.down, at) && self.drag_space(&drag).is_some() => {
                if let Source::Tab { id, group, legacy_region } = &drag.source
                    && self.tab_dock_regions.tab(&drag.space, (!legacy_region).then_some(group.as_str()), id).is_some_and(|b| b.contains(&at))
                {
                    self.run_key("tab.select", json!({"id":id}), window, cx);
                }
            }
            Stage::Moving { sampled: Some(sampled), .. } => {
                // Move and release can arrive before paint. Commit only the
                // sampled placement, never a replacement under the pointer.
                if window.is_window_active() && self.drop_at(&drag, at, window.viewport_size()).as_ref() == Some(sampled) {
                    self.commit_placement(&drag, &sampled.place, window, cx);
                }
            }
            _ => {}
        }
        true
    }

    fn commit_placement(&mut self, drag: &PaneDrag, place: &Placement, window: &mut Window, cx: &mut Context<Self>) {
        let Some(machine) = self.drag_space(drag).map(|s| s.machine.clone()) else { return };
        if let Err(error) = self.require_document(machine.as_deref()) {
            self.command_error("Move", &error, window, cx);
            return;
        }
        let new_group = self.model.fresh_id_on("g", machine.as_deref());
        let split = self.model.fresh_id_on("gs", machine.as_deref());
        let Some(space) = self.model.space_mut(&drag.space) else { return };
        if place.apply(space, &drag.source, new_group, split) {
            self.sync(window, cx);
            self.flush_documents(false, window, cx);
            cx.defer_in(window, |this, window, cx| this.restore_focus(window, cx));
        }
    }

    fn paint_placement(&self, window: &mut Window) {
        self.tab_dock_regions.refresh(window);
        if let Some(drag) = &self.pane_drag
            && let Stage::Moving { at, sampled: Some(sampled) } = &drag.stage
            && self.drop_at(drag, *at, window.viewport_size()).as_ref() == Some(sampled)
        {
            sampled.paint(window);
        }
    }

    fn drag_ghost(&self, viewport: Size<Pixels>) -> Option<Div> {
        let drag = self.pane_drag.as_ref()?;
        let Stage::Moving { at, .. } = drag.stage else { return None };
        self.drag_space(drag)?;
        let width = crate::ui_scale::length(196.).min(viewport.width);
        let height = crate::ui_scale::length(26.).min(viewport.height);
        let offset = crate::ui_scale::length(12.);
        let x = if at.x + offset + width <= viewport.width { at.x + offset } else { at.x - offset - width };
        let y = if at.y + offset + height <= viewport.height { at.y + offset } else { at.y - offset - height };
        Some(div().absolute().left(x.clamp(px(0.), viewport.width - width)).top(y.clamp(px(0.), viewport.height - height))
            .w(width).h(height).px(crate::ui_scale::length(8.)).flex().items_center().text_size(crate::ui_scale::Text::Body.size())
            .child(canvas(|_, _, _| {}, |b, _, window, _| {
                crate::browser::cover_bounds(b, window);
                #[cfg(windows)]
                crate::browser::paint_docking_underlay(b, c("background"), window);
                window.paint_quad(gpui::quad(b, gpui::Corners::default(), c("raised").opacity(0.82), gpui::Edges::all(settings::z(1.)), c("border"), Default::default()));
            }).absolute().inset_0())
            .child(div().relative().min_w_0().truncate().text_color(c("foreground")).child(drag.label.clone())))
    }

    pub(super) fn pane_drag_layer(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        div().id("pane-drag-layer").absolute().inset_0()
            .when(self.pane_drag_moving(), |d| d.occlude().cursor(CursorStyle::ClosedHand))
            .child(canvas(
                |_, _, _| {},
                move |_, _, window, cx| {
                    let Some(entity) = this.upgrade() else { return };
                    entity.read(cx).paint_placement(window);
                    let observer = this.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = observer.update(cx, |this, cx| this.pane_move(ev.position, ev.pressed_button == Some(MouseButton::Left), window.viewport_size(), cx));
                        }
                    });
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && ev.button == MouseButton::Left
                            && this.update(cx, |this, cx| this.pane_release(ev.position, window, cx)).unwrap_or(false)
                        {
                            cx.stop_propagation();
                        }
                    });
                },
            ).absolute().size_full())
            .children(self.drag_ghost(window.viewport_size()))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Edge, drop_zone};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn editor_groups_zones_use_the_content_box_and_the_nearest_edge() {
        let b = Bounds::new(point(px(100.), px(200.)), size(px(800.), px(400.)));
        for (x, y, expected) in [(500., 400., Some(None)), (110., 400., Some(Some(Edge::Left))),
            (890., 400., Some(Some(Edge::Right))), (500., 210., Some(Some(Edge::Top))),
            (500., 590., Some(Some(Edge::Bottom))), (99., 400., None)] {
            assert_eq!(drop_zone(b, point(px(x), px(y))), expected);
        }
    }
}
