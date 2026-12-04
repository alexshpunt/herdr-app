//! One App-owned gesture for the strip's tabs and the work area's pane grips.
use super::*;
use crate::{layout::Edge, model::TabInsertion};

mod strip;
pub(crate) use strip::tab_dock_component;
pub(super) use strip::TabRegions;
use strip::{TabSlot, insertion_line, nearest_slot};

const DRAG_THRESHOLD: f32 = 4.;
const PLANNED_SPLIT: &str = "\0drag-preview";

#[derive(PartialEq, Eq)]
enum Source {
    Pane(String),
    Tab(String),
}

enum Stage {
    Pressed,
    Moving {
        at: Point<Pixels>,
        sampled: Option<DropPreview>,
    },
    Canceled,
}

pub(super) struct PaneDrag {
    source: Source,
    space: String,
    shown_tab: String,
    down: Point<Pixels>,
    stage: Stage,
}

#[derive(PartialEq, Eq)]
enum Placement {
    Reorder { anchor: String, after: bool },
    Detach(TabInsertion),
    Dock { target: String, edge: Edge },
    Move { target: String, edge: Option<Edge> },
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
        let quad = match self.place {
            Placement::Reorder { .. } | Placement::Detach(_) => gpui::fill(bounds, accent),
            _ => {
                #[cfg(windows)]
                crate::browser::paint_docking_underlay(bounds, c("background"), window);
                gpui::quad(bounds, gpui::Corners::default(), accent.opacity(0.18), gpui::Edges::all(settings::z(2.)), accent, Default::default())
            }
        };
        // Browser children are composited above GPUI unless their native clip
        // region leaves this rectangle to the App.
        crate::browser::cover_bounds(bounds, window);
        window.paint_quad(quad);
    }
}

fn has_area(bounds: Bounds<Pixels>) -> bool {
    bounds.size.width > px(0.) && bounds.size.height > px(0.)
}

/// The outer quarter of a pane chooses its nearest edge; the middle swaps.
fn drop_zone(bounds: Bounds<Pixels>, at: Point<Pixels>) -> Option<Option<Edge>> {
    if !bounds.contains(&at) || bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
        return None;
    }
    let x = f32::from(at.x - bounds.origin.x) / f32::from(bounds.size.width);
    let y = f32::from(at.y - bounds.origin.y) / f32::from(bounds.size.height);
    let (distance, edge) = [(x, Edge::Left), (1. - x, Edge::Right), (y, Edge::Top), (1. - y, Edge::Bottom)]
        .into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
    Some((distance < 0.25).then_some(edge))
}

/// The top row of a pane without a top header.
const STRIP: f32 = 18.;

fn top_strip(mut bounds: Bounds<Pixels>, row: f32, at: Point<Pixels>) -> bool {
    bounds.size.height = bounds.size.height.min(settings::z(row));
    bounds.contains(&at)
}

fn inherited_movable(root: &Node, id: &str) -> Option<bool> {
    root.path_to(id)?.iter().rev().find_map(|id| root.find(id)?.movable)
}

impl AppWindow {
    pub(super) fn pane_movable(&self, pane: &str) -> bool {
        let Some(tab) = self.model.active_tab() else { return false };
        if tab.zoomed.is_some() || tab.root.panes().len() < 2 || !tab.root.find(pane).is_some_and(Node::is_pane) {
            return false;
        }
        let owner = self.shown_chrome().visible_blocks().into_iter().find(|n| matches!(n.content(), Some(Content::Context { .. })));
        inherited_movable(&tab.root, pane)
            .or_else(|| owner.and_then(|n| inherited_movable(self.shown_chrome(), &n.id)))
            .unwrap_or(true)
    }

    pub(super) fn pane_grip(&self, pane: &str, header: Option<f32>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = header.unwrap_or(STRIP).max(STRIP);
        self.pane_grip_rows.borrow_mut().insert(pane.to_owned(), row);
        if !self.pane_movable(pane) { return None; }
        let dragging = self.pane_drag.as_ref().is_some_and(|d| matches!(&d.source, Source::Pane(id) if id == pane) && !matches!(d.stage, Stage::Canceled));
        if self.pane_grip_hover.as_deref() != Some(pane) && !dragging { return None; }
        let pane = pane.to_owned();
        Some(div().id(SharedString::from(format!("grip-{pane}")))
            .absolute().top(settings::z((row - 18.) / 2.)).left(relative(0.5)).ml(-settings::z(14.))
            .w(settings::z(28.)).h(settings::z(18.)).rounded(settings::z(4.))
            .bg(c("background").opacity(0.85))
            .hover(|s| s.bg(c("hover")))
            .flex().flex_col().items_center().justify_center().gap(settings::z(3.)).occlude()
            .group("pane-grip")
            .cursor(if dragging { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                this.pane_press(&pane, ev.position, cx);
                cx.stop_propagation();
            }))
            .child(crate::browser::cover())
            .children((0..2).map(|_| div().flex().gap(settings::z(3.)).children((0..3).map(|_| div().size(settings::z(2.)).rounded_full()
                .bg(if dragging { c("foreground") } else { c("dim") })
                .group_hover("pane-grip", |s| s.bg(c("foreground")))))))
            .into_any_element())
    }

    fn pane_hover(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let hovered = self.model.active_tab().and_then(|tab| {
            let bounds = self.bounds.borrow();
            let rows = self.pane_grip_rows.borrow();
            tab.shown().visible_blocks().into_iter().find_map(|n| {
                let b = bounds.get(&n.id)?;
                let row = rows.get(&n.id).copied().unwrap_or(STRIP);
                (self.pane_movable(&n.id) && top_strip(*b, row, at)).then(|| n.id.clone())
            })
        });
        if hovered != self.pane_grip_hover {
            self.pane_grip_hover = hovered;
            cx.notify();
        }
    }

    pub(super) fn pane_press(&mut self, pane: &str, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.pane_movable(pane) {
            self.begin_placement(Source::Pane(pane.to_owned()), at, cx);
        }
    }

    fn tab_press(&mut self, space: &str, tab: &str, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.model.active_space().is_some_and(|s| s.id == space && s.tab(tab).is_some_and(|t| t.settled.is_none())) {
            return false;
        }
        if event.click_count == 2 {
            self.run_key("tab.rename", json!({ "id": tab }), window, cx);
        } else {
            self.begin_placement(Source::Tab(tab.to_owned()), event.position, cx);
        }
        true
    }

    fn begin_placement(&mut self, source: Source, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(space) = self.model.active_space() else { return };
        let Some(tab) = space.active_tab() else { return };
        self.pane_drag = Some(PaneDrag {
            source, space: space.id.clone(), shown_tab: tab.id.clone(), down: at, stage: Stage::Pressed,
        });
        cx.notify();
    }

    fn drag_space(&self, drag: &PaneDrag) -> Option<&model::Space> {
        let space = self.model.active_space().filter(|s| s.id == drag.space)?;
        let tab = space.active_tab().filter(|t| t.id == drag.shown_tab)?;
        let valid = match &drag.source {
            Source::Tab(id) => space.tab(id).is_some_and(|t| t.settled.is_none()),
            Source::Pane(id) => self.pane_movable(id) && tab.shown().visible_blocks().iter().any(|n| n.id == *id),
        };
        valid.then_some(space)
    }

    fn strip_drop(&self, drag: &PaneDrag, space: &model::Space, at: Point<Pixels>, viewport: Bounds<Pixels>) -> Option<DropPreview> {
        let slots: Vec<_> = space.tabs.iter().enumerate().filter(|(_, t)| t.settled.is_none()).filter_map(|(index, tab)| {
            Some(TabSlot { id: tab.id.as_str(), index, bounds: self.tab_dock_regions.tab(&space.id, &tab.id)? })
        }).collect();

        let (place, slot, after) = match &drag.source {
            Source::Pane(_) => {
                let (slot, after) = nearest_slot(&slots, at.x)?;
                (Placement::Detach(TabInsertion { anchor: slot.id.to_owned(), after }), slot, after)
            }
            Source::Tab(id) => {
                let slot = slots.iter().find(|slot| slot.id != id && slot.bounds.contains(&at))?;
                let from = space.tabs.iter().position(|tab| tab.id == *id)?;
                let after = slot.index > from;
                (Placement::Reorder { anchor: slot.id.to_owned(), after }, *slot, after)
            }
        };
        Some(DropPreview { place, bounds: insertion_line(viewport, slot.bounds, after) })
    }

    fn drop_at(&self, drag: &PaneDrag, at: Point<Pixels>, viewport: Size<Pixels>) -> Option<DropPreview> {
        let space = self.drag_space(drag)?;
        if !Bounds::new(Point::default(), viewport).contains(&at) || self.overlays.iter().any(|o| o.kind.modal_keys()) {
            return None;
        }
        if let Some(strip) = self.tab_dock_regions.strip(&space.id).filter(|b| b.contains(&at)) {
            return self.strip_drop(drag, space, at, strip);
        }
        let tab = space.active_tab()?;
        let source = &drag.source;
        let (target, edge) = {
            let bounds = self.bounds.borrow();
            if !self.shows_tab() || self.overlays.iter().any(|o| bounds.get(&o.slot).is_some_and(|b| b.contains(&at))) {
                return None;
            }
            tab.shown().visible_blocks().into_iter()
                .filter(|n| n.is_pane() && !matches!(source, Source::Pane(id) if n.id == *id))
                .find_map(|n| Some((n.id.as_str(), drop_zone(*bounds.get(&n.id)?, at)?)))?
        };
        let split = PLANNED_SPLIT.to_owned();
        let (place, planned, moved) = match source {
            Source::Tab(id) => {
                let edge = edge?;
                let (planned, moved) = self.model.plan_tab_dock(&space.id, id, &tab.id, target, edge, split)?;
                (Placement::Dock { target: target.to_owned(), edge }, planned, moved)
            }
            Source::Pane(id) => {
                let planned = tab.plan_pane_move(id, target, edge, split)?;
                (Placement::Move { target: target.to_owned(), edge }, planned, id.clone())
            }
        };
        let bounds = self.placement_bounds(&planned, &moved)?;
        has_area(bounds).then_some(DropPreview { place, bounds })
    }

    fn sampled_target_is_live(&self, drag: &PaneDrag, place: &Placement) -> bool {
        let Some(space) = self.drag_space(drag) else { return false };
        match place {
            Placement::Reorder { anchor, .. } | Placement::Detach(TabInsertion { anchor, .. }) => {
                space.tab(anchor).is_some_and(|tab| tab.settled.is_none())
            }
            Placement::Dock { target, .. } | Placement::Move { target, .. } => {
                space.active_tab().is_some_and(|tab| tab.shown().visible_blocks().into_iter()
                    .any(|pane| pane.id == *target && pane.is_pane()))
            }
        }
    }

    fn pane_move(&mut self, at: Point<Pixels>, pressed: bool, viewport: Size<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.pane_drag.as_ref() else { return };
        if !pressed {
            self.pane_drag = None;
            cx.notify();
            return;
        }
        match &drag.stage {
            Stage::Canceled => return,
            Stage::Pressed if (at.x - drag.down.x).abs().max((at.y - drag.down.y).abs()) < settings::z(DRAG_THRESHOLD) => return,
            Stage::Moving { sampled: Some(sampled), .. } if !self.sampled_target_is_live(drag, &sampled.place) => {
                self.cancel_pane_drag(cx);
                return;
            }
            // Native input can repeat a stationary pointer position. A changed
            // layout under it is not a new placement picked by the person.
            Stage::Moving { at: previous, .. } if *previous == at => return,
            _ => {}
        }
        let sampled = self.drop_at(drag, at, viewport);
        if let Some(drag) = &mut self.pane_drag {
            drag.stage = Stage::Moving { at, sampled };
        }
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
            Stage::Pressed => {
                if let Source::Tab(id) = &drag.source
                    && self.drag_space(&drag).is_some()
                    && (at.x - drag.down.x).abs().max((at.y - drag.down.y).abs()) < settings::z(DRAG_THRESHOLD)
                    && self.tab_dock_regions.tab(&drag.space, id).is_some_and(|b| b.contains(&at))
                {
                    self.run_key("tab.select", json!({ "id": id }), window, cx);
                }
            }
            Stage::Moving { sampled: Some(sampled), .. } => {
                // Move and release may arrive before the next paint. Keep the
                // last sampled preview, but never drop into its replacement.
                if window.is_window_active() && self.drop_at(&drag, at, window.viewport_size()).as_ref() == Some(sampled) {
                    self.commit_placement(&drag, &sampled.place, window, cx);
                }
            }
            _ => {}
        }
        true
    }

    fn commit_placement(&mut self, drag: &PaneDrag, place: &Placement, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = self.drag_space(drag) else { return };
        if let Err(error) = self.require_document(space.machine.as_deref()) {
            self.command_error("Move", &error, window, cx);
            return;
        }
        let changed = match (&drag.source, place) {
            (Source::Tab(id), Placement::Reorder { anchor, .. }) => space.tabs.iter()
                .position(|tab| tab.id == *anchor)
                .is_some_and(|index| self.model.move_tab(id, index + 1)),
            (Source::Tab(id), Placement::Dock { target, edge }) => self.model.dock_tab(&drag.space, id, &drag.shown_tab, target, *edge),
            (Source::Pane(id), Placement::Detach(at)) => self.model.detach_pane(&drag.space, &drag.shown_tab, id, at),
            (Source::Pane(id), Placement::Move { target, edge }) => self.model.move_pane(id, target, *edge),
            _ => false,
        };
        if changed {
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

    pub(super) fn pane_drag_layer(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        div().id("pane-drag-layer").absolute().inset_0()
            .when(self.pane_drag_moving(), |d| d.occlude().cursor(CursorStyle::ClosedHand))
            .child(canvas(
                |_, _, _| {},
                move |_, _, window, cx| {
                    let Some(entity) = this.upgrade() else { return };
                    entity.read(cx).paint_placement(window);
                    let t = this.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = t.update(cx, |this, cx| {
                                this.pane_hover(ev.position, cx);
                                this.pane_move(ev.position, ev.pressed_button == Some(MouseButton::Left), window.viewport_size(), cx);
                            });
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
            ).absolute().size_full()).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{STRIP, drop_zone, inherited_movable, top_strip};
    use crate::layout::{Axis, Content, Edge, Node};
    use gpui::{Bounds, point, px, size};
    #[test]
    fn zones_are_relative_to_the_pane_and_outside_cancels() {
        let b = Bounds::new(point(px(100.), px(200.)), size(px(800.), px(400.)));
        for (x, y, expected) in [(500., 400., Some(None)), (110., 400., Some(Some(Edge::Left))),
            (890., 400., Some(Some(Edge::Right))), (500., 210., Some(Some(Edge::Top))),
            (500., 590., Some(Some(Edge::Bottom))), (99., 400., None)] {
            assert_eq!(drop_zone(b, point(px(x), px(y))), expected);
        }
    }
    #[test]
    fn hover_strip_is_only_the_panes_top_edge() {
        let b = Bounds::new(point(px(100.), px(200.)), size(px(800.), px(400.)));
        assert!(top_strip(b, STRIP, point(px(110.), px(201.))));
        assert!(!top_strip(b, STRIP, point(px(110.), px(250.))));
        assert!(!top_strip(b, STRIP, point(px(99.), px(201.))));
        assert!(!top_strip(b, STRIP, point(px(500.), px(199.))));
        // A 40px top header is the whole row.
        assert!(top_strip(b, 40., point(px(110.), px(235.))));
        assert!(!top_strip(b, 40., point(px(110.), px(245.))));
    }
    #[test]
    fn movable_uses_the_nearest_explicit_ancestor() {
        let mut root = Node::container("root", Axis::Row, vec![Node::container("inner", Axis::Column,
            vec![Node::block("pane", Content::Terminal { terminal: "t1".into() })])]);
        assert_eq!(inherited_movable(&root, "pane"), None);
        root.movable = Some(false);
        assert_eq!(inherited_movable(&root, "pane"), Some(false));
        root.find_mut("inner").unwrap().movable = Some(true);
        assert_eq!(inherited_movable(&root, "pane"), Some(true));
    }
}
