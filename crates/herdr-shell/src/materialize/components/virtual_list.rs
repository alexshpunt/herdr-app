//! `v_virtual_list` / `h_virtual_list` — the one component that enters the VM
//! on a frame's budget.
//!
//! Every other binding in this directory turns a finished description into
//! elements and never calls script again. A virtualized list cannot: which rows
//! exist depends on where the list has been scrolled, and GPUI only knows that
//! during layout. So base's `render_items` closure runs from inside layout and
//! prepaint — once to measure a representative item, once to place the visible
//! window — and each of those calls reaches the script.
//!
//! The exception is stated in full in [`crate::materialize`]'s module comment,
//! along with what confines it. This file is about the two decisions the
//! confinement forced.
//!
//! # Row handlers
//!
//! Each item batch has its own callback generation. The frame's event table
//! retains it for as long as its rows can receive events; replacing the frame
//! releases it. List-level handlers still report the stable key captured with
//! the row's hit box, even if items are reordered before an event arrives.
//!
//! # The geometry is base's, the pairing is by name
//!
//! Base's `VirtualList` paints no scrollbar of its own — its showcase puts one
//! beside it — so the bar is an explicit [`Scrollbar`] the script places, paired
//! with the list by the id both were given. See
//! [`crate::materialize::components::scrollbar`] for how that pairing works;
//! all this file does is make sure the position the list scrolls is the one
//! filed under its name.
//!
//! [`Scrollbar`]: gpui_base::Scrollbar

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
    rc::{Rc, Weak},
};

use gpui::{
    AnyElement, App, Axis, Bounds, Context, ElementId, Empty, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, Refineable as _, Render, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, Window, canvas, div,
};
use gpui_base::{VirtualListRows, VirtualListScrollHandle, h_virtual_list, v_virtual_list};
use smallvec::SmallVec;

use crate::{
    engine::ShellRuntime,
    materialize::{
        Behavior, Children, StateStyles,
        components::scrollbar::{SharedScroll, shared_scroll_position},
        materialize_subtree, warn_ignored_key, warn_unhonoured_a11y,
    },
    spec::{CallbackId, ItemSpecs, VirtualListSpec},
};

/// The entity base's constructor takes.
///
/// `v_virtual_list(view, …)` calls `view.update(cx, …)` for one reason: to hand
/// the item renderer a `Context`. The shell has nothing to put there — its
/// renderer reads no Rust state at all, only a runtime and a callback id, and
/// it captures both — so this is a placeholder, kept in window element state
/// under the list's own name so that it is the same entity every frame.
///
/// Deliberately *not* the `ScriptView`. That would mean taking a mutable borrow
/// of the view from inside GPUI's layout pass, on behalf of a closure that
/// never reads it — a borrow whose safety the shell would then have to keep
/// arguing for every time a list ended up nested inside something.
/// The two things a script can put on any lazy list that it cannot honour.
///
/// Shared with [`super::list`], which has the same two: what a list draws is
/// whatever its item renderer returns, and the list itself has no hit state.
pub(in crate::materialize) fn warn_lazy_list_misuse(
    name: &str,
    children: &Children,
    states: &StateStyles,
) {
    if !children.is_empty() {
        tracing::warn!(
            "children are dropped on a {name}: its contents are whatever the item renderer \
             returns"
        );
    }
    if states.has_any() {
        tracing::warn!(
            "state styles are ignored on a {name}: it has no interactive state of its own. \
             Put them on the rows the item renderer returns, or on an element around the list"
        );
    }
}

struct VirtualItems;

#[derive(PartialEq)]
struct RangeKey {
    content: String,
    axis: Axis,
    count: usize,
    pixel_scale: f32,
    range: Range<usize>,
    sizes: Vec<gpui::Size<Pixels>>,
    geometry: Option<Vec<(Pixels, Pixels)>>,
}
#[cfg(test)]
mod range_key_tests {
    use super::*;
    use gpui::{AppContext, px, size};

    #[gpui::test]
    fn owner_changes_drop_retained_ranges(cx: &mut gpui::TestAppContext) {
        let runtime = ShellRuntime::new_isolated().expect("runtime");
        let (first, second) =
            cx.update(|cx| (cx.new(|_| ()).entity_id(), cx.new(|_| ()).entity_id()));
        let owner = Some((Some(first), Some(1)));
        let mut cache = RangeCache::default();
        cache.prepare(&runtime, Some("same".into()), owner, Axis::Vertical, false);
        let snapshot = crate::snapshot::RenderSnapshot::new(
            &runtime,
            0,
            0,
            crate::spec::SpecArena::new(),
            None,
            None,
        );
        let items = Rc::new(ItemSpecs::new(snapshot, Default::default(), Vec::new()));
        let key = || RangeKey {
            content: "same".into(),
            axis: Axis::Vertical,
            count: 0,
            pixel_scale: 1.,
            range: 0..0,
            sizes: Vec::new(),
            geometry: None,
        };
        let prior = || Presentation {
            batches: smallvec::smallvec![items.clone()],
            geometry: vec![(px(0.), px(20.))],
            cross_size: px(100.),
        };
        cache.presentation = Some(prior());
        cache.entries.push((key(), items.clone()));
        cache.prepare(&runtime, Some("same".into()), owner, Axis::Vertical, false);
        assert_eq!(cache.entries.len(), 1, "same owner retains the range");

        cache.prepare(&runtime, None, owner, Axis::Vertical, false);
        assert!(
            cache.entries.is_empty(),
            "new content invalidates descriptions"
        );
        assert!(
            cache.presentation.is_some(),
            "new content isn't presented before it builds"
        );

        cache.entries.push((key(), items.clone()));
        let second_owner = Some((Some(second), Some(1)));
        cache.prepare(&runtime, None, second_owner, Axis::Vertical, false);
        assert!(cache.entries.is_empty());
        assert!(
            cache.presentation.is_none(),
            "another view cannot reuse a presentation"
        );

        cache.presentation = Some(prior());
        cache.entries.push((key(), items.clone()));
        cache.prepare(
            &runtime,
            None,
            Some((Some(second), Some(2))),
            Axis::Vertical,
            false,
        );
        assert!(cache.entries.is_empty());
        assert!(
            cache.presentation.is_none(),
            "a new application cannot reuse a presentation"
        );
    }

    #[test]
    fn item_cache_evicts_the_least_recently_used_variant_at_either_limit() {
        let runtime = ShellRuntime::new_isolated().expect("runtime");
        let key = |index| ItemCacheKey {
            index,
            content: "same".into(),
            count: MAX_ITEM_CACHE_ENTRIES + 1,
            size: [geometry_bits(100.), geometry_bits(20.)],
            cross_size: Some(geometry_bits(100.)),
            pixel_scale: geometry_bits(1.),
            measuring: false,
        };
        // One fixture reaches the entry limit first and the other reaches
        // the node limit first.
        for nodes in [1, 129] {
            let capacity = MAX_ITEM_CACHE_ENTRIES.min(MAX_ITEM_CACHE_NODES / nodes);
            let mut arena = crate::spec::SpecArena::new();
            for _ in 0..nodes {
                arena.push(crate::spec::Component::Div);
            }
            let snapshot = crate::snapshot::RenderSnapshot::new(&runtime, 0, 0, arena, None, None);
            let specs = Rc::new(ItemSpecs::new(snapshot, Default::default(), Vec::new()));
            let mut cache = ItemCache::default();
            for index in 0..capacity {
                cache.insert(key(index), specs.clone());
            }
            assert!(cache.get(&key(0)).is_some());
            cache.insert(key(capacity), specs.clone());

            assert!(cache.get(&key(1)).is_none());
            assert!(cache.get(&key(0)).is_some());
            assert!(cache.get(&key(capacity)).is_some());

            cache.clear();
            assert!(cache.get(&key(0)).is_none());
            cache.insert(key(1), specs.clone());
            assert!(cache.get(&key(1)).is_some());
        }
    }

    #[test]
    fn geometry_changes_invalidate_an_otherwise_identical_range() {
        let key = |geometry| RangeKey {
            content: "same".into(),
            axis: Axis::Vertical,
            count: 1,
            pixel_scale: 1.,
            range: 0..1,
            sizes: vec![size(px(0.), px(20.))],
            geometry,
        };
        let original = key(Some(vec![(px(0.), px(20.))]));
        assert!(original == key(Some(vec![(px(0.), px(20.))])));
        assert!(original != key(Some(vec![(px(10.), px(20.))])));
        assert!(original != key(Some(vec![(px(0.), px(30.))])));
        assert!(original != key(None));
    }
}

#[derive(PartialEq, Eq, Hash)]
struct ItemCacheKey {
    index: usize,
    content: String,
    count: usize,
    size: [u32; 2],
    cross_size: Option<u32>,
    pixel_scale: u32,
    measuring: bool,
}

fn geometry_bits(value: f32) -> u32 {
    // The old geometry comparison treated signed zeros as equal.
    if value == 0. { 0 } else { value.to_bits() }
}

// Keep recent presentation variants across a return sweep. The second bound
// prevents complex rows from retaining as many arenas as simple rows do.
const MAX_ITEM_CACHE_ENTRIES: usize = 1024;
const MAX_ITEM_CACHE_NODES: usize = 65_536;

struct CachedItem {
    specs: Rc<ItemSpecs>,
    last_access: u64,
}

#[derive(Default)]
struct ItemCache {
    entries: HashMap<Rc<ItemCacheKey>, CachedItem>,
    by_access: BTreeMap<u64, Rc<ItemCacheKey>>,
    clock: u64,
    nodes: usize,
}

impl ItemCache {
    fn get(&mut self, key: &ItemCacheKey) -> Option<Rc<ItemSpecs>> {
        let item = self.entries.get_mut(key)?;
        let key = self
            .by_access
            .remove(&item.last_access)
            .expect("indexed item");
        self.clock += 1;
        item.last_access = self.clock;
        self.by_access.insert(self.clock, key);
        Some(item.specs.clone())
    }

    fn insert(&mut self, key: ItemCacheKey, specs: Rc<ItemSpecs>) {
        let nodes = specs.arena().len();
        if nodes > MAX_ITEM_CACHE_NODES {
            return;
        }

        if let Some(old) = self.entries.remove(&key) {
            self.by_access.remove(&old.last_access);
            self.nodes -= old.specs.arena().len();
        }
        while self.entries.len() >= MAX_ITEM_CACHE_ENTRIES
            || self.nodes + nodes > MAX_ITEM_CACHE_NODES
        {
            let (_, key) = self.by_access.pop_first().expect("nonempty item cache");
            let item = self.entries.remove(&key).expect("indexed item");
            self.nodes -= item.specs.arena().len();
        }

        self.clock += 1;
        self.nodes += nodes;
        let key = Rc::new(key);
        self.by_access.insert(self.clock, key.clone());
        self.entries.insert(
            key,
            CachedItem {
                specs,
                last_access: self.clock,
            },
        );
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.by_access.clear();
        self.nodes = 0;
        self.clock = 0;
    }
}

type Batches = SmallVec<[Rc<ItemSpecs>; 1]>;

struct Presentation {
    batches: Batches,
    geometry: Vec<(Pixels, Pixels)>,
    cross_size: Pixels,
}

#[derive(Default)]
struct RangeCache {
    runtime: Weak<ShellRuntime>,
    content: Option<String>,
    owner: Option<(Option<gpui::EntityId>, Option<usize>)>,
    text_generation: u64,
    axis: Option<Axis>,
    entries: Vec<(RangeKey, Rc<ItemSpecs>)>,
    items: ItemCache,
    // These are the last successful builds, not hits in the description
    // caches. In particular a new content key cannot commit a presentation.
    presentation: Option<Presentation>,
    measurement: Option<Batches>,
}

impl RangeCache {
    fn prepare(
        &mut self,
        runtime: &Rc<ShellRuntime>,
        content: Option<String>,
        owner: Option<(Option<gpui::EntityId>, Option<usize>)>,
        axis: Axis,
        empty: bool,
    ) {
        let same_list = owner.is_some()
            && self.owner == owner
            && self.axis == Some(axis)
            && Weak::ptr_eq(&self.runtime, &Rc::downgrade(runtime));
        if !same_list {
            self.text_generation = self.text_generation.wrapping_add(1);
        }
        if !same_list || empty {
            self.presentation = None;
            self.measurement = None;
        }
        if !same_list || empty || content.is_none() || self.content != content {
            self.entries.clear();
            self.items.clear();
        }
        self.runtime = Rc::downgrade(runtime);
        self.content = content;
        self.owner = owner;
        self.axis = Some(axis);
    }
}

impl Render for VirtualItems {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::materialize) fn virtual_list(
    runtime: &Rc<ShellRuntime>,
    spec: &VirtualListSpec,
    refinement: StyleRefinement,
    behavior: Behavior,
    states: StateStyles,
    children: Children,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let name = match spec.axis() {
        Axis::Vertical => "v_virtual_list",
        Axis::Horizontal => "h_virtual_list",
    };
    warn_ignored_key(&behavior, name);
    // `VirtualList` is an `Element` with a `Styled` impl and nothing else: no
    // `Interactivity` of its own is reachable, so there is no focus handle,
    // role or hit state for any of this to land on.
    warn_unhonoured_a11y(&behavior, name, &[]);
    warn_lazy_list_misuse(name, &children, &states);

    let identity = ElementId::Name(SharedString::from(spec.id().to_owned()));
    let scroll = scroll_position(runtime, &behavior, &identity, window, cx);
    let keyboard_focus = behavior.on_user_scroll.map(|_| {
        window
            .use_keyed_state(
                (identity.clone(), "virtual-list-keyboard-focus"),
                cx,
                |_, cx| cx.focus_handle(),
            )
            .read(cx)
            .clone()
    });
    let host = window.use_keyed_state((identity.clone(), "virtual-list"), cx, |_, _| VirtualItems);
    let cache = window
        .use_keyed_state((identity.clone(), "virtual-list-ranges"), cx, |_, _| {
            Rc::new(RefCell::new(RangeCache::default()))
        })
        .read(cx)
        .clone();
    let owner = runtime.virtual_item_owner(spec.render_items());
    let content_key = spec
        .content_key()
        .filter(|_| owner.is_some())
        .map(str::to_owned);
    let item_cache = spec.item_cache().filter(|_| owner.is_some());
    let axis = spec.axis();
    let cache_sizes = spec.sizes().clone();
    cache.borrow_mut().prepare(
        runtime,
        if item_cache.is_some() {
            Some("\u{0}per-item".into())
        } else {
            content_key.as_ref().map(|key| format!("range:{key}"))
        },
        owner,
        axis,
        cache_sizes.is_empty(),
    );

    // Weak, so an element outliving its runtime renders nothing rather than
    // keeping the VM alive for the length of a frame.
    let weak = Rc::downgrade(runtime);
    let get_key = spec.get_key();
    let render_items = spec.render_items();
    let handlers = ItemHandlers {
        click: behavior.on_item_click,
        secondary_click: behavior.on_item_secondary_click,
    };
    let sizes = spec.sizes().clone();
    let list_id = spec.id().to_owned();
    // The constructor's renderer is replaced below so the script also receives
    // the exact positions used by base during prepaint.
    let empty = |_: &mut VirtualItems,
                 _: Range<usize>,
                 _: &mut Window,
                 _: &mut Context<VirtualItems>| Vec::<AnyElement>::new();
    let mut list = match spec.axis() {
        Axis::Vertical => v_virtual_list(host, identity, sizes, empty),
        Axis::Horizontal => h_virtual_list(host, identity, sizes, empty),
    }
    .with_geometry_and_cross_size_renderer(move |range, geometry, cross_size, window, cx| {
        // A genuine empty range needs no JS call and is not a failed build.
        if range.is_empty() {
            return VirtualListRows::current(Vec::new());
        }
        let Some(runtime) = weak.upgrade() else {
            return VirtualListRows::current(Vec::new());
        };
        runtime.metrics().time_frame_script(|| {
            let described = if let Some(id) = item_cache {
                runtime
                    .virtual_item_cache_keys(id, range.clone(), geometry, window, cx)
                    .and_then(|keys| {
                        describe_cached_items(
                            &runtime,
                            &cache,
                            get_key,
                            render_items,
                            range.clone(),
                            geometry,
                            cross_size,
                            &cache_sizes,
                            keys,
                            window,
                            cx,
                        )
                    })
            } else {
                let key = content_key.as_ref().map(|content| RangeKey {
                    content: content.clone(),
                    axis,
                    count: cache_sizes.len(),
                    pixel_scale: crate::value::pixel_scale(),
                    range: range.clone(),
                    sizes: cache_sizes.get(range.clone()).unwrap_or_default().to_vec(),
                    geometry: geometry.map(<[_]>::to_vec),
                });
                describe_range(
                    &runtime,
                    &cache,
                    get_key,
                    render_items,
                    range.clone(),
                    geometry,
                    key,
                    window,
                    cx,
                )
                .map(|batch| smallvec::smallvec![batch])
            };
            present_range(
                &runtime, &cache, &list_id, range, geometry, cross_size, described, handlers,
                window, cx,
            )
        })
    })
    .track_scroll(&scroll);
    if let Some(focus) = keyboard_focus.as_ref() {
        list = list.keyboard_scroll(focus);
    }

    if let Some(index) = behavior.item_to_measure_index {
        list = list.with_item_to_measure_index(index);
    }

    list.style().refine(&refinement);
    list.into_any_element()
}

/// The scroll position this list drives, which is also the one a `Scrollbar`
/// naming the same id will find.
///
/// The wrapper is retained rather than rebuilt each frame because it carries
/// more than an offset: the item count, the content size measured during the
/// last prepaint, and any pending `scroll_to_item`. A fresh one every frame
/// would drop all three, and `scroll_to_item` would never fire — the request is
/// made between two frames and consumed by the next.
///
/// The write-through at the end is the pairing. A `Scrollbar` looks its
/// position up by name, and that lookup would otherwise create an unrelated
/// one: a bar laid out, painted, hit-tested and completely inert. A bar
/// materialized *before* the list in the very first frame reads the value it
/// created rather than this one, and picks this one up on the next frame —
/// which is also the first frame in which anything has a size to scroll.
fn scroll_position(
    runtime: &Rc<ShellRuntime>,
    behavior: &Behavior,
    identity: &ElementId,
    window: &mut Window,
    cx: &mut App,
) -> VirtualListScrollHandle {
    let owned = behavior.virtual_scroll.and_then(|handle| {
        let entities = runtime.entities();
        let scroll = entities.virtual_scroll(handle);
        if scroll.is_none() {
            tracing::error!("virtual list scroll handle {handle} is no longer live");
        } else {
            entities.record_scroll_layout(handle);
        }
        scroll
    });

    let scroll = owned.unwrap_or_else(|| {
        window
            .use_keyed_state((identity.clone(), "virtual-list-scroll"), cx, |_, _| {
                VirtualListScrollHandle::new()
            })
            .read(cx)
            .clone()
    });

    scroll.set_scroll_offset_scale(crate::value::pixel_scale());
    if let Some(callback) = behavior.on_user_scroll {
        let weak = Rc::downgrade(runtime);
        let scale = crate::value::pixel_scale();
        scroll.on_user_scroll(move |offset, window, cx| {
            if let Some(runtime) = weak.upgrade() {
                let px = |value| crate::value::script_px(value, scale);
                runtime.dispatch_user_scroll(
                    callback,
                    [(-px(offset.x)).max(0.), (-px(offset.y)).max(0.)],
                    window,
                    cx,
                );
            }
        });
    } else {
        scroll.clear_user_scroll();
    }

    shared_scroll_position(identity, window, cx).update(cx, |shared, _| {
        *shared = SharedScroll::Virtual(scroll.clone())
    });

    scroll
}

/// Describes and materializes rows for uniform and measured lists.
pub(in crate::materialize) fn render_range(
    runtime: &Weak<ShellRuntime>,
    get_key: CallbackId,
    render_items: CallbackId,
    handlers: ItemHandlers,
    range: Range<usize>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let Some(runtime) = runtime.upgrade() else {
        return Vec::new();
    };
    runtime.metrics().time_frame_script(|| {
        let Some(items) =
            runtime.render_virtual_items(render_items, get_key, range.clone(), None, window, cx)
        else {
            return Vec::new();
        };
        check_item_count(&range, &items);
        materialize_items(&runtime, &items, handlers, None, window, cx).collect()
    })
}

fn check_item_count(range: &Range<usize>, items: &ItemSpecs) -> bool {
    if items.roots().len() == range.len() {
        return true;
    }
    tracing::warn!(
        "a virtual list's item renderer returned {} elements for items {}..{}; it is \
         called once per visible range and must return one element per item in it",
        items.roots().len(),
        range.start,
        range.end
    );
    false
}

fn describe_range(
    runtime: &Rc<ShellRuntime>,
    cache: &RefCell<RangeCache>,
    get_key: CallbackId,
    render_items: CallbackId,
    range: Range<usize>,
    geometry: Option<&[(Pixels, Pixels)]>,
    key: Option<RangeKey>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Rc<ItemSpecs>> {
    if let Some(key) = &key
        && let Some((_, items)) = cache
            .borrow()
            .entries
            .iter()
            .find(|(entry, _)| entry == key)
    {
        return Some(items.clone());
    }

    let items =
        runtime.render_virtual_items(render_items, get_key, range.clone(), geometry, window, cx)?;
    if !check_item_count(&range, &items) {
        return None;
    }
    let items = Rc::new(items);
    if let Some(key) = key {
        let mut cache = cache.borrow_mut();
        // Keep only the two most recent description cache misses.
        if cache.entries.len() == 2 {
            cache.entries.remove(0);
        }
        cache.entries.push((key, items.clone()));
    }
    Some(items)
}

fn present_range(
    runtime: &Rc<ShellRuntime>,
    cache: &RefCell<RangeCache>,
    list_id: &str,
    range: Range<usize>,
    geometry: Option<&[(Pixels, Pixels)]>,
    cross_size: Option<Pixels>,
    described: Option<Batches>,
    handlers: ItemHandlers,
    window: &mut Window,
    cx: &mut App,
) -> VirtualListRows {
    let visible = geometry.zip(cross_size);
    let text_generation = {
        let cache = cache.borrow();
        cache.owner.map(|_| cache.text_generation)
    };
    let mut materialize = |batches: &Batches, stale: bool| {
        let mut rows = Vec::with_capacity(batches.iter().map(|batch| batch.roots().len()).sum());
        for batch in batches {
            let handlers = if stale {
                ItemHandlers::default()
            } else {
                handlers
            };
            rows.extend(
                materialize_items(
                    runtime,
                    batch,
                    handlers,
                    if stale {
                        None
                    } else {
                        text_generation.map(|generation| (list_id, generation))
                    },
                    window,
                    cx,
                )
                .map(|item| {
                    if stale {
                        // Show the old content but don't let a pointer activate an
                        // action for a row the new snapshot may no longer contain.
                        div()
                            .size_full()
                            .child(item)
                            .child(div().absolute().inset_0().block_mouse_except_scroll())
                            .into_any_element()
                    } else {
                        item
                    }
                }),
            );
        }
        rows
    };

    if let Some(batches) = described {
        let rows = materialize(&batches, false);
        let mut cache = cache.borrow_mut();
        if let Some((geometry, cross_size)) = visible {
            let presentation = cache.presentation.get_or_insert_with(|| Presentation {
                batches: Batches::new(),
                geometry: Vec::new(),
                cross_size,
            });
            presentation.batches = batches;
            presentation.geometry.clear();
            presentation.geometry.extend_from_slice(geometry);
            presentation.cross_size = cross_size;
        } else {
            cache.measurement = Some(batches);
        }
        return VirtualListRows::current(rows);
    }

    if visible.is_some() {
        let previous = cache.borrow().presentation.as_ref().map(|previous| {
            (
                previous.batches.clone(),
                previous.geometry.clone(),
                previous.cross_size,
            )
        });
        let retained_rows = previous
            .as_ref()
            .map_or(0, |(_, geometry, _)| geometry.len());
        tracing::warn!(
            list = list_id,
            start = range.start,
            end = range.end,
            retained_rows,
            "virtual list visible range build failed"
        );
        if let Some((batches, geometry, cross_size)) = previous {
            return VirtualListRows::retained(materialize(&batches, true), geometry, cross_size);
        }
    } else {
        let previous = cache.borrow().measurement.clone();
        tracing::warn!(
            list = list_id,
            index = range.start,
            "virtual list measurement build failed"
        );
        if let Some(previous) = previous {
            return VirtualListRows::current(materialize(&previous, true));
        }
    }
    VirtualListRows::current(Vec::new())
}

fn materialize_items<'a>(
    runtime: &'a Rc<ShellRuntime>,
    described: &'a ItemSpecs,
    handlers: ItemHandlers,
    text_scope: Option<(&'a str, u64)>,
    window: &'a mut Window,
    cx: &'a mut App,
) -> impl Iterator<Item = AnyElement> + 'a {
    described
        .roots()
        .iter()
        .zip(described.keys())
        .map(move |(root, key)| {
            let item = if let Some((list, generation)) = text_scope {
                super::super::virtual_text::with_row(
                    described.arena(),
                    *root,
                    list,
                    generation,
                    key,
                    || materialize_subtree(runtime, described.arena(), *root, window, cx),
                )
            } else {
                materialize_subtree(runtime, described.arena(), *root, window, cx)
            };
            let item = if handlers.is_empty() {
                item
            } else {
                clickable(item, key.clone(), handlers, runtime)
            };
            // Keep callbacks alive until GPUI replaces the frame's event table.
            let lease = described.lease();
            div()
                .id(ElementId::Name(SharedString::from(format!(
                    "gpui-shell-virtual-batch-item:{key}"
                ))))
                .size_full()
                .child(item)
                .on_mouse_move(move |_, _, _| {
                    let _ = &lease;
                })
                .into_any_element()
        })
}

#[allow(clippy::too_many_arguments)]
fn describe_cached_items(
    runtime: &Rc<ShellRuntime>,
    cache: &RefCell<RangeCache>,
    get_key: CallbackId,
    render_items: CallbackId,
    range: Range<usize>,
    geometry: Option<&[(Pixels, Pixels)]>,
    cross_size: Option<Pixels>,
    sizes: &[gpui::Size<Pixels>],
    keys: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Batches> {
    let mut described = Batches::with_capacity(range.len());
    let mut unique_keys = HashSet::with_capacity(range.len());
    let cross_size = cross_size.map(|size| geometry_bits(size.into()));
    let pixel_scale = geometry_bits(crate::value::pixel_scale());
    for (position, content) in keys.into_iter().enumerate() {
        let index = range.start + position;
        let key = ItemCacheKey {
            index,
            content,
            count: sizes.len(),
            size: [
                geometry_bits(sizes[index].width.into()),
                geometry_bits(sizes[index].height.into()),
            ],
            cross_size,
            pixel_scale,
            measuring: geometry.is_none(),
        };
        let cached = cache.borrow_mut().items.get(&key);
        let items = match cached {
            Some(items) => items,
            None => {
                let item_range = index..index + 1;
                let item_geometry = geometry.and_then(|all| all.get(position..position + 1));
                let items = runtime.render_virtual_items(
                    render_items,
                    get_key,
                    item_range.clone(),
                    item_geometry,
                    window,
                    cx,
                )?;
                if !check_item_count(&item_range, &items) {
                    return None;
                }
                let items = Rc::new(items);
                cache.borrow_mut().items.insert(key, items.clone());
                items
            }
        };
        // Per-item calls cannot detect duplicates across the visible range.
        // Validate retained keys too, before returning any rows to GPUI.
        if !unique_keys.insert(items.keys()[0].clone()) {
            tracing::error!(
                "virtual list get_key returned duplicate key `{}` in one visible range",
                items.keys()[0]
            );
            return None;
        }
        described.push(items);
    }
    Some(described)
}

/// The list-level handlers a row reports through. Both are optional, and a
/// list that asked for neither uses only the row's own handlers.
#[derive(Clone, Copy, Default)]
pub(in crate::materialize) struct ItemHandlers {
    /// `on_item_click`: the key, on a click.
    pub(in crate::materialize) click: Option<CallbackId>,
    /// `on_item_secondary_click`: the key and the press, on a right press.
    pub(in crate::materialize) secondary_click: Option<CallbackId>,
}

impl ItemHandlers {
    fn is_empty(self) -> bool {
        self.click.is_none() && self.secondary_click.is_none()
    }
}

/// Wraps one row in the hit box that reports its stable domain key.
///
/// Only when the script asked for it: a list with no row handler gets its rows
/// exactly as the renderer built them.
///
/// The key also becomes the row's element identity; index remains only the
/// current coordinate used to ask the renderer for a window.
///
/// The box is `size_full` so that the whole row is clickable rather than only
/// the text in it. Under the definite space base gives each item during
/// prepaint that is the row's own box; under the min-content space it uses to
/// *measure* an item, a percentage has no parent size to resolve against and
/// falls back to the content, so the wrapper cannot inflate the size the list
/// infers for its cross axis.
///
/// A secondary press is reported with the row's own box, the way a press on
/// any other element is reported with that element's, so `local_position`
/// means the same thing in both handlers.
fn clickable(
    item: AnyElement,
    key: String,
    handlers: ItemHandlers,
    runtime: &Rc<ShellRuntime>,
) -> AnyElement {
    let mut row = div()
        .id(ElementId::Name(SharedString::from(format!(
            "gpui-shell-virtual-item:{key}"
        ))))
        .size_full();
    if let Some(callback) = handlers.secondary_click {
        let runtime = Rc::downgrade(runtime);
        let key = key.clone();
        let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let writer = Rc::clone(&bounds);
        row = row
            // Captured at paint rather than prepaint, and attached before the
            // row's content. Paint runs once, for the box that is actually on
            // screen, where a prepaint capture also sees the passes that only
            // measure. And an absolute child with no inset sits at its static
            // position -- where it would have been in flow -- so placed after
            // the content it would land one row down, and report a press ten
            // pixels into a row as thirty pixels above it.
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, _, _| writer.set(Some(bounds)),
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                if let Some(runtime) = runtime.upgrade() {
                    runtime.dispatch_item_mouse_button(
                        callback,
                        &key,
                        event.button,
                        event.position,
                        event.click_count,
                        event.modifiers,
                        bounds.get(),
                        window,
                        cx,
                    );
                }
            });
    }
    row = row.child(item);
    if let Some(callback) = handlers.click {
        let runtime = Rc::downgrade(runtime);
        let key = key.clone();
        row = row.on_click(move |_, window, cx| {
            if let Some(runtime) = runtime.upgrade() {
                runtime.dispatch_item_key(callback, &key, window, cx);
            }
        });
    }
    row.into_any_element()
}
