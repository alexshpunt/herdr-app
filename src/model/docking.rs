//! Placement only: these moves never go through terminal or mod lifecycle commands.
use super::*;
use crate::layout::Edge;

/// The exact position shown in the strip, even when some tabs are hidden.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TabInsertion {
    pub anchor: String,
    pub after: bool,
}

impl TabInsertion {
    fn index(&self, space: &Space) -> Option<usize> {
        let i = space
            .tabs
            .iter()
            .position(|tab| tab.id == self.anchor && tab.settled.is_none())?;
        Some(i + usize::from(self.after))
    }
}

impl Model {
    /// A preview and a drop use the same placement rules, including when a
    /// dock into a zoomed pane reveals the full split again.
    pub(crate) fn plan_tab_dock(
        &self,
        space: &str,
        source: &str,
        target_tab: &str,
        target: &str,
        edge: Edge,
        split: String,
    ) -> Option<(Tab, String)> {
        let space = self
            .active_space()
            .filter(|s| s.id == space && source != target_tab)?;
        let from = space.tab(source).filter(|tab| tab.settled.is_none())?;
        let mut to = space
            .active_tab()
            .filter(|tab| tab.id == target_tab && tab.settled.is_none())?
            .clone();
        if !to
            .shown()
            .visible_blocks()
            .iter()
            .any(|n| n.id == target && n.is_pane())
        {
            return None;
        }
        let focused = from.focused_pane()?;
        let mut group = match from.root.panes().as_slice() {
            [pane] => {
                let mut pane = (*pane).clone();
                inherit_tab_title(&mut pane, &from.name);
                pane
            }
            _ => from.root.clone(),
        };
        let moved = group.id.clone();
        let was_single_pane = to.root.panes().len() == 1;
        let slot = to.root.find_mut(target)?;
        let mut old = std::mem::replace(slot, Node::new(split, Kind::Row { children: vec![] }));
        if was_single_pane {
            inherit_tab_title(&mut old, &to.name);
        }
        let order_before = matches!(edge, Edge::Left | Edge::Top);
        let axis = if edge.vertical() {
            Axis::Row
        } else {
            Axis::Column
        };
        let size = old.size.take();
        group.size = None;
        let children = if order_before {
            vec![group, old]
        } else {
            vec![old, group]
        };
        // Split just the target's slot. Siblings outside it keep their weights.
        *slot = Node {
            size,
            ..Node::container(slot.id.clone(), axis, children)
        };
        to.zoomed = None;
        to.focus(&focused);
        to.before.extend(
            from.before
                .iter()
                .filter(|p| **p != focused && from.root.find(p).is_some())
                .cloned(),
        );
        Some((to, moved))
    }

    pub(crate) fn dock_tab(
        &mut self,
        space: &str,
        source: &str,
        target_tab: &str,
        target: &str,
        edge: Edge,
    ) -> bool {
        let machine = self.active_space().and_then(|s| s.machine.clone());
        let split = self.fresh_id_on("s", machine.as_deref());
        let Some((placed, _)) = self.plan_tab_dock(space, source, target_tab, target, edge, split)
        else {
            return false;
        };
        let space = self.space_mut(space).expect("validated active space");
        *space
            .tabs
            .iter_mut()
            .find(|t| t.id == target_tab)
            .expect("validated target tab") = placed;
        space.tabs.retain(|t| t.id != source);
        space.select(target_tab);
        true
    }

    pub(crate) fn detach_pane(
        &mut self,
        space: &str,
        tab: &str,
        pane: &str,
        at: &TabInsertion,
    ) -> bool {
        let Some(space) = self.active_space().filter(|s| s.id == space) else {
            return false;
        };
        let Some(from) = space
            .active_tab()
            .filter(|t| t.id == tab && t.zoomed.is_none() && t.root.panes().len() > 1)
        else {
            return false;
        };
        if !from
            .root
            .visible_blocks()
            .iter()
            .any(|n| n.id == pane && n.is_pane())
        {
            return false;
        }
        let Some(index) = at.index(space) else {
            return false;
        };
        let (space, machine) = (space.id.clone(), space.machine.clone());
        let id = self.fresh_id_on("c", machine.as_deref());
        let Some(mut node) = self.take_pane(pane) else {
            return false;
        };
        node.size = None;
        let name = node.title.take().unwrap_or_default();
        let space = self.space_mut(&space).expect("validated active space");
        space.tabs.insert(index, Tab::with_pane(&id, &name, node));
        space.select(&id);
        true
    }
}

// A pane that could be detached again carries the name it had as a tab.
fn inherit_tab_title(pane: &mut Node, name: &str) {
    if pane.title.is_none() && !name.is_empty() {
        pane.title = Some(name.to_owned());
    }
}

impl Tab {
    pub(crate) fn plan_pane_move(
        &self,
        source: &str,
        target: &str,
        edge: Option<Edge>,
        split: String,
    ) -> Option<Self> {
        if source == target
            || !self.root.find(source).is_some_and(Node::is_pane)
            || !self.root.find(target).is_some_and(Node::is_pane)
        {
            return None;
        }
        let mut tab = self.clone();
        if let Some(edge) = edge {
            let mut pane = tab.root.remove(source)?;
            pane.size = None;
            let axis = if edge.vertical() {
                Axis::Row
            } else {
                Axis::Column
            };
            if !tab.root.split(target, axis, pane, split) {
                return None;
            }
            if matches!(edge, Edge::Left | Edge::Top) {
                tab.root.swap(source, target);
            }
        } else if !tab.root.swap(source, target) {
            return None;
        }
        tab.focus(source);
        Some(tab)
    }
}

#[cfg(test)]
mod tests;
