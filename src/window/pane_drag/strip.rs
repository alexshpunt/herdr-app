//! The personal strip's layout is a mod; GPUI supplies clipped hitboxes so
//! its cached views and scrolling use the same coordinates as the pane tree.
use super::*;
use herdr_shell::{
    ArgumentDescriptor, ArgumentSchema, ComponentArgument, ComponentDescriptor,
    ComponentMaterializer, ComponentPayload, ConstructorDescriptor, MaterializeRequest,
};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct Region {
    pub(super) space: String,
    pub(super) group: Option<String>,
    pub(super) tab: Option<String>,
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

    pub(super) fn strip(&self, space: &str, group: Option<&str>) -> Option<Bounds<Pixels>> {
        self.bounds(space, group, None)
    }

    pub(in crate::window) fn tab(
        &self,
        space: &str,
        group: Option<&str>,
        tab: &str,
    ) -> Option<Bounds<Pixels>> {
        let clipped = self
            .bounds(space, group, Some(tab))?
            .intersect(&self.strip(space, group)?);
        has_area(clipped).then_some(clipped)
    }

    fn bounds(
        &self,
        space: &str,
        group: Option<&str>,
        tab: Option<&str>,
    ) -> Option<Bounds<Pixels>> {
        self.visible
            .borrow()
            .get(&Region {
                space: space.to_owned(),
                group: group.map(str::to_owned),
                tab: tab.map(str::to_owned),
            })
            .copied()
    }
}

#[derive(Clone, Copy)]
pub(super) struct TabSlot<'a> {
    pub(super) id: &'a str,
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

pub(in crate::window) fn region_element(
    space: String,
    group: String,
    tab: Option<String>,
    label: String,
) -> Div {
    region(
        Region {
            space,
            group: Some(group),
            tab,
        },
        false,
        Some(label),
    )
}

pub(in crate::window) fn region_handle(
    space: String,
    group: String,
    selected_label: String,
) -> Div {
    region(
        Region {
            space,
            group: Some(group),
            tab: None,
        },
        true,
        Some(selected_label),
    )
}

fn region(region: Region, handle: bool, label: Option<String>) -> Div {
    let marker = region.clone();
    div()
        .absolute()
        .inset_0()
        .when(region.tab.is_some() || region.group.is_some(), |el| {
            el.cursor(if region.tab.is_some() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let Some(root) = window.root::<AppWindow>().flatten() else {
                    return;
                };
                if root.update(cx, |this, cx| {
                    this.editor_press(&region, label.as_deref(), event, window, cx)
                }) {
                    cx.stop_propagation();
                }
            })
        })
        .when(!handle, |el| {
            el.child(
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
            )
        })
}

struct TabDockRegion;

impl ComponentMaterializer for TabDockRegion {
    fn materialize(&self, request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        let (target, handle, label) = request
            .payload()
            .downcast_ref::<(Region, bool, Option<String>)>()
            .expect("tab dock region payload")
            .clone();
        request.finish(region(target, handle, label))
    }
}

fn string(arg: Option<&ComponentArgument>) -> Option<String> {
    match arg? {
        ComponentArgument::String(s) => Some(s.clone()),
        ComponentArgument::Optional(Some(s)) => string(Some(s.as_ref())),
        _ => None,
    }
}

pub(crate) fn tab_dock_component() -> ComponentDescriptor {
    ComponentDescriptor::new("TabDockRegion", Arc::new(TabDockRegion))
        .with_documentation("Legacy tab strip region. Use GroupDockRegion in editor group strips.")
        .with_constructors(vec![ConstructorDescriptor::new(
            "TabDockRegion",
            vec![
                ArgumentDescriptor::new("space", ArgumentSchema::String),
                ArgumentDescriptor::new(
                    "tab",
                    ArgumentSchema::Optional(Box::new(ArgumentSchema::String)),
                ),
            ],
            |args| {
                let space = string(args.first()).ok_or("Expected a space ID")?;
                Ok(ComponentPayload::new((
                    Region {
                        space,
                        group: None,
                        tab: string(args.get(1)),
                    },
                    false,
                    None::<String>,
                )))
            },
        )])
}

pub(crate) fn group_dock_component() -> ComponentDescriptor {
    ComponentDescriptor::new("GroupDockRegion", Arc::new(TabDockRegion))
        .with_documentation("Register an editor tab, clipped viewport, or separate grip (handle=true). Pass the displayed tab label, or the selected tab's label for a viewport or grip, for the drag ghost. Later controls can consume left mouse-down.")
        .with_constructors(vec![ConstructorDescriptor::new("GroupDockRegion", vec![
            ArgumentDescriptor::new("space", ArgumentSchema::String),
            ArgumentDescriptor::new("group", ArgumentSchema::String),
            ArgumentDescriptor::new("tab", ArgumentSchema::Optional(Box::new(ArgumentSchema::String))),
            ArgumentDescriptor::new("handle", ArgumentSchema::Optional(Box::new(ArgumentSchema::Boolean))),
            ArgumentDescriptor::new("label", ArgumentSchema::Optional(Box::new(ArgumentSchema::String))),
        ], |args| {
            let space = string(args.first()).ok_or("Expected a space ID")?;
            let group = string(args.get(1)).ok_or("Expected an editor group ID")?;
            let tab = string(args.get(2));
            let handle = matches!(args.get(3), Some(ComponentArgument::Optional(Some(v))) if matches!(v.as_ref(), ComponentArgument::Boolean(true)));
            Ok(ComponentPayload::new((Region { space, group: Some(group), tab }, handle, string(args.get(4)))))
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
            bounds: rect(40., 36.),
        };
        let last = TabSlot {
            id: "last-visible",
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
