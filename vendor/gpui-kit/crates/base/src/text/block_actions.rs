use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use gpui::{AnyElement, App, Pixels, SharedString, Window};

use super::TableData;

/// The identity of a Markdown block within one document. Source offsets stay
/// fixed as text is appended, including when the final block is reparsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlockId {
    pub kind: BlockKind,
    pub source_start: usize,
}

/// The Markdown blocks supported by block actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockKind {
    Code,
    Table,
}

/// A snapshot of a block, including its identity within this document.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockData {
    pub id: BlockId,
    pub content: BlockContent,
}

/// Content passed to block action callbacks.
#[derive(Clone, Debug, PartialEq)]
pub enum BlockContent {
    Code {
        language: Option<SharedString>,
        source: SharedString,
    },
    Table(TableData),
}

/// Where an action element is placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockActionSlot {
    Below,
    TopRight,
}

/// When the action elements are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockActionsVisibility {
    Hover,
    Always,
}

/// The block's measured height, excluding the reserved action row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlockMeasurement {
    pub height: Pixels,
    pub overflow: bool,
}

type RenderFn = dyn Fn(&BlockData, BlockActionSlot, Option<BlockMeasurement>, &mut Window, &mut App) -> AnyElement
    + Send
    + Sync;
type ChangeFn = dyn Fn(&BlockData, BlockMeasurement, &mut Window, &mut App) + Send + Sync;

struct Measured {
    data: BlockData,
    width: Pixels,
    measurement: BlockMeasurement,
}
struct Measurements {
    threshold: Pixels,
    blocks: HashMap<BlockId, Measured>,
}

/// Per-view block action configuration and live measurements. Keep one handle
/// for the lifetime of a document; changing its threshold does not parse text.
#[derive(Clone)]
pub struct BlockActionsHandle {
    pub(crate) row_height: Pixels,
    pub(crate) visibility: BlockActionsVisibility,
    callbacks: Arc<Mutex<(Arc<RenderFn>, Arc<ChangeFn>)>>,
    measurements: Arc<Mutex<Measurements>>,
}

impl BlockActionsHandle {
    /// Creates a configuration. Callbacks run on the window's main thread.
    pub fn new<R, C>(
        row_height: Pixels,
        overflow_height: Pixels,
        visibility: BlockActionsVisibility,
        render: R,
        on_change: C,
    ) -> Self
    where
        R: Fn(
                &BlockData,
                BlockActionSlot,
                Option<BlockMeasurement>,
                &mut Window,
                &mut App,
            ) -> AnyElement
            + Send
            + Sync
            + 'static,
        C: Fn(&BlockData, BlockMeasurement, &mut Window, &mut App) + Send + Sync + 'static,
    {
        Self {
            row_height,
            visibility,
            callbacks: Arc::new(Mutex::new((Arc::new(render), Arc::new(on_change)))),
            measurements: Arc::new(Mutex::new(Measurements {
                threshold: overflow_height,
                blocks: HashMap::new(),
            })),
        }
    }

    /// Replace the callbacks while preserving measurements and threshold.
    pub fn set_callbacks<R, C>(&self, render: R, on_change: C)
    where
        R: Fn(
                &BlockData,
                BlockActionSlot,
                Option<BlockMeasurement>,
                &mut Window,
                &mut App,
            ) -> AnyElement
            + Send
            + Sync
            + 'static,
        C: Fn(&BlockData, BlockMeasurement, &mut Window, &mut App) + Send + Sync + 'static,
    {
        *self.callbacks.lock().expect("block callbacks lock") =
            (Arc::new(render), Arc::new(on_change));
    }

    pub(crate) fn retain_document(&self, blocks: &[super::node::BlockNode]) {
        let mut ids = std::collections::HashSet::new();
        super::node::block_action_ids(blocks, &mut ids);
        self.measurements
            .lock()
            .expect("block measurements lock")
            .blocks
            .retain(|id, _| ids.contains(id));
    }

    pub(crate) fn clear_measurements(&self) {
        self.measurements
            .lock()
            .expect("block measurements lock")
            .blocks
            .clear();
    }

    /// Recalculate overflow for already measured blocks without reparsing.
    pub fn set_overflow_height(&self, height: Pixels, window: &mut Window, cx: &mut App) {
        let changes = {
            let mut state = self.measurements.lock().expect("block measurements lock");
            state.threshold = height;
            state
                .blocks
                .values_mut()
                .filter_map(|block| {
                    let overflow = block.measurement.height > height;
                    if overflow == block.measurement.overflow {
                        return None;
                    }
                    block.measurement.overflow = overflow;
                    Some((block.data.clone(), block.measurement))
                })
                .collect::<Vec<_>>()
        };
        if !changes.is_empty() {
            cx.refresh_windows();
        }
        for (data, measurement) in changes {
            let callback = self
                .callbacks
                .lock()
                .expect("block callbacks lock")
                .1
                .clone();
            callback(&data, measurement, window, cx);
        }
    }

    pub(crate) fn render(
        &self,
        data: &BlockData,
        slot: BlockActionSlot,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let measurement = self
            .measurements
            .lock()
            .expect("block measurements lock")
            .blocks
            .get(&data.id)
            .map(|block| block.measurement);
        let render = self
            .callbacks
            .lock()
            .expect("block callbacks lock")
            .0
            .clone();
        render(data, slot, measurement, window, cx)
    }

    pub(crate) fn measure(
        &self,
        data: BlockData,
        size: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let measurement = {
            let mut state = self.measurements.lock().expect("block measurements lock");
            let measurement = BlockMeasurement {
                height: size.height,
                overflow: size.height > state.threshold,
            };
            if state.blocks.get(&data.id).is_some_and(|previous| {
                previous.data == data
                    && previous.width == size.width
                    && previous.measurement == measurement
            }) {
                return;
            }
            state.blocks.insert(
                data.id,
                Measured {
                    data: data.clone(),
                    width: size.width,
                    measurement,
                },
            );
            measurement
        };
        let callback = self
            .callbacks
            .lock()
            .expect("block callbacks lock")
            .1
            .clone();
        callback(&data, measurement, window, cx);
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::TextView;
    use gpui::{
        Context, IntoElement, ParentElement, Render, Styled, TestAppContext, VisualTestContext,
        div, px,
    };

    #[test]
    fn reparsed_tail_drops_removed_blocks_but_keeps_nested_survivors() {
        use crate::text::{format::markdown, node::NodeContext};
        let mut context = NodeContext::default();
        let document =
            markdown::parse("> ```rust\n> x\n> ```\n\n| A |\n|---|\n| B |", &mut context).unwrap();
        let mut ids = std::collections::HashSet::new();
        super::super::node::block_action_ids(&document.blocks, &mut ids);
        assert_eq!(ids.len(), 2);
        let code = *ids.iter().find(|id| id.kind == BlockKind::Code).unwrap();
        let table = *ids.iter().find(|id| id.kind == BlockKind::Table).unwrap();
        let handle = BlockActionsHandle::new(
            px(20.),
            px(100.),
            BlockActionsVisibility::Always,
            |_, _, _, _, _| div().into_any_element(),
            |_, _, _, _| {},
        );
        {
            let mut state = handle.measurements.lock().unwrap();
            for id in [code, table] {
                state.blocks.insert(
                    id,
                    Measured {
                        data: BlockData {
                            id,
                            content: BlockContent::Code {
                                language: None,
                                source: "x".into(),
                            },
                        },
                        width: px(300.),
                        measurement: BlockMeasurement {
                            height: px(20.),
                            overflow: false,
                        },
                    },
                );
            }
        }
        let mut context = NodeContext::default();
        let revised = markdown::parse("> ```rust\n> x\n> ```\n\nparagraph", &mut context).unwrap();
        handle.retain_document(&revised.blocks);
        let state = handle.measurements.lock().unwrap();
        assert!(state.blocks.contains_key(&code));
        assert!(!state.blocks.contains_key(&table));
    }

    #[gpui::test]
    fn blocks_report_changes_and_threshold_updates_without_reparsing(cx: &mut TestAppContext) {
        struct Root {
            handle: BlockActionsHandle,
            width: Pixels,
        }
        impl Render for Root {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().w(self.width).child(
                    TextView::markdown("blocks", "```rust\nlet a = 1;\n```\n\n| A |\n|---|\n| B |")
                        .block_actions(self.handle.clone()),
                )
            }
        }
        cx.update(crate::init);
        let changes = Arc::new(Mutex::new(Vec::new()));
        let sink = changes.clone();
        let handle = BlockActionsHandle::new(
            px(24.),
            px(1.),
            BlockActionsVisibility::Always,
            |_, _, _, _, _| div().into_any_element(),
            move |data, measurement, _, _| sink.lock().unwrap().push((data.clone(), measurement)),
        );
        let (root, cx) = cx.add_window_view({
            let handle = handle.clone();
            move |_, _| Root {
                handle,
                width: px(300.),
            }
        });
        let cx: &mut VisualTestContext = cx;
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let initial = changes.lock().unwrap().clone();
        assert_eq!(initial.len(), 2);
        assert!(
            initial
                .iter()
                .all(|(_, size)| size.overflow && size.height > px(1.))
        );
        assert_ne!(initial[0].0.id, initial[1].0.id);
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert_eq!(changes.lock().unwrap().len(), 2);
        root.update(cx, |root, cx| {
            root.width = px(400.);
            cx.notify();
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        {
            let resized = changes.lock().unwrap();
            assert_eq!(resized.len(), 4);
            for (data, measurement) in &initial {
                assert!(
                    resized[2..]
                        .iter()
                        .any(|(resized_data, resized_measurement)| {
                            resized_data.id == data.id && resized_measurement == measurement
                        })
                );
            }
        }
        cx.update(|window, cx| handle.set_overflow_height(px(10000.), window, cx));
        let changes = changes.lock().unwrap();
        assert_eq!(changes.len(), 6);
        assert!(changes[4..].iter().all(|(_, size)| !size.overflow));
    }
}
