//! The personal strip's layout is a mod; GPUI supplies clipped hitboxes so
//! its cached views and scrolling use the same coordinates as the pane tree.
use super::*;
use herdr_shell::{
    ArgumentDescriptor, ArgumentSchema, ComponentArgument, ComponentDescriptor,
    ComponentMaterializer, ComponentPayload, ConstructorDescriptor, MaterializeRequest,
};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Region {
    space: String,
    tab: Option<String>,
}

#[derive(Default)]
pub(in crate::window) struct TabRegions {
    ids: RefCell<HashMap<Region, HitboxId>>,
    visible: RefCell<HashMap<Region, Bounds<Pixels>>>,
}

impl TabRegions {
    pub(super) fn refresh(&self, window: &Window) {
        let mut visible = self.visible.borrow_mut();
        visible.clear();
        self.ids.borrow_mut().retain(|region, id| {
            let Some(hitbox) = window.prepainted_hitbox(*id) else {
                return false;
            };
            let bounds = hitbox.bounds.intersect(&hitbox.content_mask.bounds);
            if has_area(bounds) {
                visible.insert(region.clone(), bounds);
            }
            true
        });
    }

    pub(super) fn strip(&self, space: &str) -> Option<Bounds<Pixels>> {
        self.bounds(space, None)
    }

    pub(super) fn tab(&self, space: &str, tab: &str) -> Option<Bounds<Pixels>> {
        let clipped = self
            .bounds(space, Some(tab))?
            .intersect(&self.strip(space)?);
        has_area(clipped).then_some(clipped)
    }

    fn bounds(&self, space: &str, tab: Option<&str>) -> Option<Bounds<Pixels>> {
        self.visible
            .borrow()
            .get(&Region {
                space: space.to_owned(),
                tab: tab.map(str::to_owned),
            })
            .copied()
    }
}

#[derive(Clone, Copy)]
pub(super) struct TabSlot<'a> {
    pub(super) id: &'a str,
    pub(super) index: usize,
    pub(super) bounds: Bounds<Pixels>,
}

/// The nearest visible tab edge, using its clipped bounds. Never insert into
/// the hidden portion of an overflowed strip.
pub(super) fn nearest_slot<'a>(slots: &[TabSlot<'a>], x: Pixels) -> Option<(TabSlot<'a>, bool)> {
    slots
        .iter()
        .flat_map(|slot| [(*slot, false), (*slot, true)])
        .min_by(|(a, after_a), (b, after_b)| {
            let distance =
                |slot: &TabSlot<'_>, after| f32::from((x - tab_edge(slot.bounds, after)).abs());
            distance(a, *after_a).total_cmp(&distance(b, *after_b))
        })
}

fn tab_edge(bounds: Bounds<Pixels>, after: bool) -> Pixels {
    if after { bounds.right() } else { bounds.left() }
}

pub(super) fn insertion_line(
    viewport: Bounds<Pixels>,
    tab: Bounds<Pixels>,
    after: bool,
) -> Bounds<Pixels> {
    let width = settings::z(2.).min(viewport.size.width);
    let gap = settings::z(1.5);
    let x = tab_edge(tab, after) + if after { gap } else { -gap };
    let x = (x - width * 0.5).clamp(viewport.left(), viewport.right() - width);
    Bounds::new(point(x, tab.top()), size(width, tab.size.height))
}

struct TabDockRegion;

impl ComponentMaterializer for TabDockRegion {
    fn materialize(&self, request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        let region = request
            .payload()
            .downcast_ref::<Region>()
            .expect("tab dock region payload")
            .clone();
        let marker = region.clone();
        let element = div()
            .absolute()
            .inset_0()
            .when(region.tab.is_some(), |el| {
                el.cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                        let Some(root) = window.root::<AppWindow>().flatten() else {
                            return;
                        };
                        if root.update(cx, |this, cx| {
                            this.tab_press(
                                &region.space,
                                region.tab.as_deref().expect("only tabs handle presses"),
                                event,
                                window,
                                cx,
                            )
                        }) {
                            cx.stop_propagation();
                        }
                    })
            })
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let Some(root) = window.root::<AppWindow>().flatten() else {
                            return;
                        };
                        let id = window.insert_hitbox(bounds, HitboxBehavior::Normal).id;
                        root.read(cx)
                            .tab_dock_regions
                            .ids
                            .borrow_mut()
                            .insert(marker, id);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        request.finish(element)
    }
}

pub(crate) fn tab_dock_component() -> ComponentDescriptor {
    ComponentDescriptor::new("TabDockRegion", Arc::new(TabDockRegion))
        .with_documentation("Place first inside a positioned tab item (space ID, tab ID), or its clipped scroll viewport (space ID only). The host handles left-click selection, drag and double-click rename; later children may stop left mouse-down before the item sees it.")
        .with_constructors(vec![ConstructorDescriptor::new("TabDockRegion", vec![
            ArgumentDescriptor::new("space", ArgumentSchema::String),
            ArgumentDescriptor::new("tab", ArgumentSchema::Optional(Box::new(ArgumentSchema::String))),
        ], |args| {
            let Some(ComponentArgument::String(space)) = args.first() else { return Err("Expected a space ID".into()) };
            let tab = match args.get(1) {
                Some(ComponentArgument::Optional(Some(tab))) => match tab.as_ref() {
                    ComponentArgument::String(tab) => Some(tab.clone()),
                    _ => return Err("Expected a tab ID".into()),
                },
                _ => None,
            };
            Ok(ComponentPayload::new(Region { space: space.clone(), tab }))
        })])
}

#[cfg(test)]
mod tests {
    use super::{TabSlot, insertion_line, nearest_slot};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn an_overflowed_strip_marks_only_the_visible_edges() {
        let rect = |x, w| Bounds::new(point(px(x), px(6.)), size(px(w), px(28.)));
        let strip = rect(40., 100.);
        let first = TabSlot {
            id: "first-visible",
            index: 4,
            bounds: rect(40., 36.),
        };
        let last = TabSlot {
            id: "last-visible",
            index: 5,
            bounds: rect(80., 60.),
        };
        let slots = [first, last];
        for (x, expected, after) in [
            (40., first, false),
            (75., first, true),
            (81., last, false),
            (139., last, true),
        ] {
            let (slot, side) = nearest_slot(&slots, px(x)).unwrap();
            assert_eq!((slot.id, side), (expected.id, after));
            let marker = insertion_line(strip, slot.bounds, side);
            assert!(marker.left() >= strip.left() && marker.right() <= strip.right());
        }
    }
}
