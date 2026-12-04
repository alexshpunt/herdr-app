//! Shared editor geometry and membership, with private selection in each group.
use super::{Model, Space, Tab};
use crate::layout::{Axis, Content, Edge, Node, Size};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupLayout {
    pub root: Node,
    pub membership: BTreeMap<String, String>,
}

pub(crate) const GROUP: &str = "editor-group";

fn leaf(id: String) -> Node {
    Node::block(
        id,
        Content::Context {
            tab: GROUP.into(),
            pane: None,
        },
    )
}

fn is_group(node: &Node) -> bool {
    matches!(node.content(), Some(Content::Context { tab, pane: None }) if tab == GROUP)
}

pub(crate) fn decode_layout<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<GroupLayout>, D::Error> {
    // A bad group tree must not make unrelated, valid tabs inaccessible.
    let raw = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(raw).ok())
}

/// IDs derived from the old document, not a local clock or a machine alias.
fn derived(machine: Option<&str>, kind: &str, id: &str, taken: &mut BTreeSet<String>) -> String {
    let local = crate::mirror::local(id, machine);
    let base = crate::mirror::qualify(&format!("editor:{kind}:{local}"), machine);
    if taken.insert(base.clone()) {
        return base;
    }
    for suffix in 1.. {
        let id = format!("{base}:{suffix}");
        if taken.insert(id.clone()) {
            return id;
        }
    }
    unreachable!()
}

fn beside(root: &mut Node, target: &str, mut node: Node, edge: Edge, id: String) -> bool {
    let axis = if edge.vertical() {
        Axis::Row
    } else {
        Axis::Column
    };
    let before = matches!(edge, Edge::Left | Edge::Top);
    node.size = None;
    if let Some(parent) = root
        .parent_of(target)
        .filter(|p| p.axis() == Some(axis))
        .map(|p| p.id.clone())
    {
        let children = root.find_mut(&parent).unwrap().children_mut().unwrap();
        let index = children.iter().position(|c| c.id == target).unwrap();
        let share = match children[index].size {
            Some(Size::Weight { weight }) => weight,
            _ => 1.,
        };
        let half = Some(Size::Weight { weight: share / 2. });
        if !matches!(children[index].size, Some(Size::Px { .. })) {
            children[index].size = half;
        }
        node.size = half;
        children.insert(index + usize::from(!before), node);
        return true;
    }
    let Some(slot) = root.find_mut(target) else {
        return false;
    };
    let mut old = std::mem::replace(slot, leaf(String::new()));
    let size = old.size.take();
    *slot = Node::container(
        id,
        axis,
        if before {
            vec![node, old]
        } else {
            vec![old, node]
        },
    );
    slot.size = size;
    slot.divider = Some(crate::layout::Divider {
        width: 1.,
        color: "border".into(),
        hover: None,
        active: None,
    });
    true
}

/// Converts only the visible skeleton; stack siblings become tabs, not groups.
fn visible_tree(
    node: &Node,
    machine: Option<&str>,
    panes: &mut BTreeMap<String, String>,
    taken: &mut BTreeSet<String>,
) -> Option<Node> {
    if node.hidden {
        return None;
    }
    if node.is_pane() {
        let id = derived(machine, "group", &node.id, taken);
        panes.insert(node.id.clone(), id.clone());
        let mut group = leaf(id);
        group.size = node.size;
        group.min = node.min;
        group.max = node.max;
        return Some(group);
    }
    if let Some(axis) = node.axis() {
        let mut children = node
            .children()
            .iter()
            .filter_map(|c| visible_tree(c, machine, panes, taken))
            .collect::<Vec<_>>();
        let mut result = match children.len() {
            0 => return None,
            1 => children.pop().unwrap(),
            _ => {
                let mut split =
                    Node::container(derived(machine, "split", &node.id, taken), axis, children);
                split.divider = node.divider.clone();
                split.gap = node.gap;
                split
            }
        };
        result.size = node.size;
        result.min = node.min.or(result.min);
        result.max = node.max.or(result.max);
        return Some(result);
    }
    let mut child = visible_tree(node.active_child()?, machine, panes, taken)?;
    child.size = node.size;
    Some(child)
}

fn repair_tree(
    mut node: Node,
    wanted: &BTreeSet<String>,
    ids: &mut BTreeSet<String>,
) -> Option<Node> {
    if node.id.is_empty() || !ids.insert(node.id.clone()) {
        return None;
    }
    node.hidden = false;
    if is_group(&node) {
        return wanted.contains(&node.id).then_some(node);
    }
    node.axis()?;
    let children = node.children_mut()?;
    *children = std::mem::take(children)
        .into_iter()
        .filter_map(|c| repair_tree(c, wanted, ids))
        .collect();
    match children.len() {
        0 => None,
        1 => {
            let mut child = children.pop().unwrap();
            child.size = node.size;
            Some(child)
        }
        _ => Some(node),
    }
}

impl Space {
    pub fn group_of(&self, tab: &str) -> Option<&str> {
        self.groups
            .as_ref()?
            .membership
            .get(tab)
            .map(String::as_str)
    }

    pub fn group_ids(&self) -> impl Iterator<Item = &str> {
        self.groups
            .iter()
            .flat_map(|g| g.root.visible_blocks())
            .filter(|n| is_group(n))
            .map(|n| n.id.as_str())
    }

    pub fn group_tabs<'a>(&'a self, group: &str) -> impl Iterator<Item = &'a Tab> {
        self.tabs
            .iter()
            .filter(move |t| self.group_of(&t.id) == Some(group))
    }

    pub fn group_selected(&self, group: &str) -> Option<&Tab> {
        self.active
            .as_deref()
            .filter(|tab| self.group_of(tab) == Some(group))
            .or_else(|| {
                self.group_selection
                    .get(group)
                    .map(String::as_str)
                    .filter(|tab| self.group_of(tab) == Some(group))
            })
            .and_then(|id| self.tab(id))
            .or_else(|| self.group_tabs(group).find(|tab| tab.settled.is_none()))
            .or_else(|| self.group_tabs(group).next())
    }

    pub fn selected_tabs(&self) -> impl Iterator<Item = &Tab> {
        self.group_ids()
            .filter(|id| self.zoom_group.as_deref().is_none_or(|zoom| *id == zoom))
            .filter_map(|id| self.group_selected(id))
            .chain(self.groups.is_none().then(|| self.active_tab()).flatten())
    }

    pub fn selected_in_group(&self, tab: &str) -> bool {
        self.group_of(tab)
            .and_then(|id| self.group_selected(id))
            .or_else(|| self.groups.is_none().then(|| self.active_tab()).flatten())
            .is_some_and(|t| t.id == tab)
    }

    pub(super) fn set_group(&mut self, tab: &str, group: Option<String>) {
        if let (Some(groups), Some(group)) = (&mut self.groups, group) {
            groups.membership.insert(tab.into(), group);
        }
    }

    pub(super) fn start_group(&mut self) {
        let mut taken = self.tab_node_ids();
        let machine = self.id.split_once('/').map(|(m, _)| m);
        let group = derived(machine, "space", &self.id, &mut taken);
        self.groups = Some(GroupLayout {
            root: leaf(group.clone()),
            membership: self
                .tabs
                .iter()
                .map(|tab| (tab.id.clone(), group.clone()))
                .collect(),
        });
    }

    fn tab_node_ids(&self) -> BTreeSet<String> {
        self.tabs
            .iter()
            .flat_map(|t| {
                std::iter::once(t.id.clone()).chain(t.root.walk().into_iter().map(|n| n.id.clone()))
            })
            .chain(std::iter::once(self.id.clone()))
            .collect()
    }

    /// Run after the old private view is restored. Only the first successful
    /// CAS chooses the topology; later windows read it instead of rebuilding it.
    pub fn migrate_groups(&mut self) {
        let selected = self.active_tab().map(|t| t.id.clone());
        let mut taken = self.tab_node_ids();
        let machine = self.machine.as_deref();
        let mut pane_groups = BTreeMap::new();
        let legacy = self.groups.is_none();
        if self.groups.is_none() {
            let root = self
                .active_tab()
                .filter(|t| t.root.panes().len() > 1)
                .and_then(|t| visible_tree(&t.root, machine, &mut pane_groups, &mut taken))
                .unwrap_or_else(|| leaf(derived(machine, "space", &self.id, &mut taken)));
            self.groups = Some(GroupLayout {
                root,
                membership: BTreeMap::new(),
            });
        }
        let groups = self.groups.as_mut().unwrap();
        let fallback = groups
            .root
            .visible_blocks()
            .into_iter()
            .find(|n| is_group(n))
            .map(|n| n.id.clone());
        let focused_group = self
            .tabs
            .iter()
            .find(|t| Some(&t.id) == selected.as_ref())
            .and_then(|t| {
                groups
                    .membership
                    .get(&t.id)
                    .cloned()
                    .or_else(|| t.focused_pane().and_then(|p| pane_groups.get(&p).cloned()))
            })
            .or(fallback);
        self.tabs = std::mem::take(&mut self.tabs)
            .into_iter()
            .flat_map(|tab| {
                let group = groups
                    .membership
                    .get(&tab.id)
                    .cloned()
                    .or_else(|| focused_group.clone());
                let selected_split = legacy && Some(&tab.id) == selected.as_ref();
                let panes = tab.root.panes();
                if panes.len() <= 1 {
                    if let Some(group) = group {
                        groups.membership.insert(tab.id.clone(), group);
                    }
                    return vec![tab];
                }
                let focused = tab.focused_pane();
                panes
                    .into_iter()
                    .map(|pane| {
                        let primary = Some(&pane.id) == focused.as_ref();
                        let id = if primary {
                            tab.id.clone()
                        } else {
                            derived(machine, "tab", &pane.id, &mut taken)
                        };
                        let destination = (if selected_split {
                            pane_groups.get(&pane.id).cloned()
                        } else {
                            None
                        })
                        .or_else(|| group.clone());
                        if let Some(destination) = destination {
                            groups.membership.insert(id.clone(), destination);
                        }
                        let mut block = pane.clone();
                        block.hidden |= tab
                            .root
                            .path_to(&pane.id)
                            .into_iter()
                            .flatten()
                            .any(|id| tab.root.find(&id).is_some_and(|n| n.hidden));
                        block.size = None;
                        let name = block
                            .title
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or_default();
                        let mut split = Tab::with_pane(
                            &id,
                            if primary { &tab.name } else { name },
                            block.clone(),
                        );
                        split.settled = tab.settled;
                        if primary {
                            split.rest = tab.rest.clone();
                        }
                        split
                    })
                    .collect()
            })
            .collect();
        self.repair_groups();
    }

    pub fn repair_groups(&mut self) {
        let Some(mut groups) = self.groups.take() else {
            return;
        };
        let mut taken = self.tab_node_ids();
        let ids = &mut taken;
        let tabs: BTreeSet<_> = self.tabs.iter().map(|t| t.id.as_str()).collect();
        groups
            .membership
            .retain(|tab, _| tabs.contains(tab.as_str()));
        let wanted = groups.membership.values().cloned().collect();
        let root = repair_tree(groups.root, &wanted, ids)
            .unwrap_or_else(|| leaf(derived(self.machine.as_deref(), "space", &self.id, ids)));
        let groups_here = root
            .visible_blocks()
            .into_iter()
            .map(|n| n.id.as_str())
            .collect::<BTreeSet<_>>();
        let fallback = self
            .active
            .as_deref()
            .and_then(|t| groups.membership.get(t))
            .filter(|g| groups_here.contains(g.as_str()))
            .cloned()
            .or_else(|| root.visible_blocks().first().map(|n| n.id.clone()))
            .unwrap();
        for tab in &self.tabs {
            let group = groups.membership.entry(tab.id.clone()).or_default();
            if !groups_here.contains(group.as_str()) {
                group.clone_from(&fallback);
            }
        }
        groups.root = root;
        self.groups = Some(groups);
        if self
            .zoom_group
            .as_ref()
            .is_some_and(|id| self.group_ids().count() < 2 || !self.group_ids().any(|g| g == id))
        {
            self.zoom_group = None;
        }
        self.remember_selection();
    }

    pub fn remember_selection(&mut self) {
        self.group_selection = self
            .group_ids()
            .filter_map(|g| self.group_selected(g).map(|t| (g.into(), t.id.clone())))
            .collect();
    }

    /// The anchor is an ID, not an index into a stale or scrolled strip.
    pub fn dock_tab(&mut self, tab: &str, to: &str, anchor: Option<(&str, bool)>) -> bool {
        if self.group_of(tab).is_none() || !self.group_ids().any(|g| g == to) {
            return false;
        }
        if anchor.is_some_and(|(id, _)| id == tab || self.group_of(id) != Some(to)) {
            return false;
        }
        let index = self.tabs.iter().position(|t| t.id == tab).unwrap();
        let moved = self.tabs.remove(index);
        let at = if let Some((id, after)) = anchor {
            self.tabs.iter().position(|t| t.id == id).unwrap() + usize::from(after)
        } else {
            self.tabs
                .iter()
                .rposition(|t| self.group_of(&t.id) == Some(to))
                .map_or(self.tabs.len(), |i| i + 1)
        };
        self.tabs.insert(at, moved);
        self.set_group(tab, Some(to.into()));
        self.select(tab);
        self.repair_groups();
        true
    }

    pub fn split_tab_to(
        &mut self,
        tab: &str,
        to: &str,
        edge: Edge,
        new_group: String,
        container: String,
    ) -> bool {
        let Some(from) = self.group_of(tab) else {
            return false;
        };
        if from == to && self.group_tabs(from).count() == 1 {
            return false;
        }
        if !self.group_ids().any(|g| g == to) {
            return false;
        }
        let groups = self.groups.as_mut().unwrap();
        if !beside(
            &mut groups.root,
            to,
            leaf(new_group.clone()),
            edge,
            container,
        ) {
            return false;
        }
        self.set_group(tab, Some(new_group));
        self.select(tab);
        self.repair_groups();
        true
    }

    pub fn move_group_to(&mut self, from: &str, to: &str, edge: Edge, container: String) -> bool {
        if from == to || !self.group_ids().any(|g| g == from) || !self.group_ids().any(|g| g == to)
        {
            return false;
        }
        let mut root = self.groups.as_ref().unwrap().root.clone();
        let Some(removed) = root.remove(from) else {
            return false;
        };
        if !beside(&mut root, to, removed, edge, container) {
            return false;
        }
        self.groups.as_mut().unwrap().root = root;
        if let Some(tab) = self.group_selected(from).map(|t| t.id.clone()) {
            self.select(&tab);
        }
        true
    }
}

impl Model {
    pub fn visible_tabs(&self) -> impl Iterator<Item = &Tab> {
        self.active_space()
            .into_iter()
            .flat_map(Space::selected_tabs)
    }

    pub fn split_as_group(&mut self, target: &str, edge: Edge, tab: Tab) -> bool {
        let Some((space, anchor, machine)) = self
            .space_of(target)
            .zip(self.tab_of(target))
            .map(|(s, t)| (s.id.clone(), t.id.clone(), s.machine.clone()))
        else {
            return false;
        };
        let group = self.fresh_id_on("g", machine.as_deref());
        let container = self.fresh_id_on("gs", machine.as_deref());
        let space = self.space_mut(&space).unwrap();
        if space.groups.is_none() {
            space.migrate_groups();
        }
        let anchor_tab = anchor;
        let Some(anchor) = space.group_of(&anchor_tab).map(str::to_owned) else {
            return false;
        };
        let id = tab.id.clone();
        let groups = space.groups.as_mut().unwrap();
        if !beside(
            &mut groups.root,
            &anchor,
            leaf(group.clone()),
            edge,
            container,
        ) {
            return false;
        }
        space.select(&anchor_tab);
        space.tabs.push(tab);
        space.set_group(&id, Some(group));
        space.select(&id);
        self.active = Some(space.id.clone());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mirror::{Document, View};
    use serde_json::json;

    fn terminal(tab: &str, pane: &str, address: &str) -> Tab {
        Tab::new(tab, tab, pane, address)
    }

    fn legacy() -> (Document, View) {
        let mut model = Model::default();
        model.add_space("s", "Work", "/work", terminal("one", "p1", "t1"));
        model.add_tab("s", terminal("spare", "p2", "t2"));
        model.split("p2", Axis::Column, "p3", "t3");
        model.tab_mut("spare").unwrap().settled = Some(42);
        model.tab_mut("spare").unwrap().focused = Some("p2".into());
        model.add_tab("s", terminal("ordinary", "p4", "t4"));
        model.add_tab(
            "s",
            Tab::with_pane(
                "empty",
                "Empty",
                Node::container("no-panes", Axis::Row, vec![]),
            ),
        );
        let browser = Node::block(
            "browser",
            Content::Mod {
                name: "browser".into(),
                props: json!({"origin":"t1", "url":"http://fixture.invalid/form"}),
            },
        );
        model.split_with("p1", Axis::Row, browser);
        model.split("browser", Axis::Column, "p5", "t5");
        model.split("p5", Axis::Column, "hidden", "t6");
        let tab = model.tab_mut("one").unwrap();
        tab.root.children_mut().unwrap()[0].size = Some(Size::Weight { weight: 3. });
        tab.root.children_mut().unwrap()[1].size = Some(Size::Weight { weight: 1. });
        tab.root.find_mut("hidden").unwrap().hidden = true;
        model.focus_pane("browser");
        let space = model.space_mut("s").unwrap();
        space.groups = None;
        space.group_selection.clear();
        (Document::capture(&model, None), View::capture(&model))
    }

    #[test]
    fn editor_groups_legacy_placement_is_lossless_and_idempotent() {
        let (old, view) = legacy();
        let mut m = Model::default();
        old.replace(&mut m, None);
        view.apply(&mut m);
        m.set_word("t1", Some("idle".into()), None, true);
        m.space_mut("s").unwrap().migrate_groups();
        let space = m.space("s").unwrap();
        let root = &space.groups.as_ref().unwrap().root;
        assert_eq!(root.axis(), Some(Axis::Row));
        assert_eq!(root.children()[0].size, Some(Size::Weight { weight: 3. }));
        assert_eq!(root.children()[1].size, Some(Size::Weight { weight: 1. }));
        assert_eq!(root.children()[1].axis(), Some(Axis::Column));
        assert_eq!(space.group_ids().count(), 3);
        assert_eq!(m.focused_pane().as_deref(), Some("browser"));
        assert_eq!(m.tab_of("browser").unwrap().id, "one");
        assert_eq!(m.owner_of("browser").as_deref(), Some("t1"));
        let focused_group = space.group_of("one").unwrap();
        assert_eq!(
            space
                .group_tabs(focused_group)
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            [
                "one",
                "editor:tab:hidden",
                "spare",
                "editor:tab:p3",
                "ordinary",
                "empty"
            ]
        );
        assert_eq!(space.group_selected(focused_group).unwrap().id, "one");
        assert_eq!(m.tab("spare").unwrap().settled, Some(42));
        assert_eq!(m.tab("editor:tab:p3").unwrap().settled, Some(42));
        assert!(
            m.tab_of("hidden")
                .unwrap()
                .root
                .find("hidden")
                .unwrap()
                .hidden
        );
        assert_eq!(m.all_addresses().len(), 6);
        let shared = Document::capture(&m, None);
        let saved = View::capture(&m);
        shared.replace(&mut m, None);
        saved.apply_machine(&mut m, None);
        m.space_mut("s").unwrap().migrate_groups();
        assert_eq!(Document::capture(&m, None), shared);
        assert_eq!(m.focused_pane().as_deref(), Some("browser"));
    }

    #[test]
    fn editor_groups_repairs_invalid_membership_without_discarding_tabs() {
        let (old, _) = legacy();
        let mut input = serde_json::to_value(old).unwrap();
        input["spaces"][0]["groups"] = json!({"root":{"id":"broken","type":"row","children":[]},"membership":{"one":"missing","gone":"broken"}});
        let mut m = Model::default();
        let document: Document = serde_json::from_value(input.clone()).unwrap();
        document.replace(&mut m, None);
        m.space_mut("s").unwrap().migrate_groups();
        let space = m.space("s").unwrap();
        assert_eq!(space.group_ids().count(), 1);
        assert!(
            space
                .tabs
                .iter()
                .all(|t| space.group_of(&t.id).is_some() && t.root.panes().len() <= 1)
        );
        assert_eq!(m.all_addresses().len(), 6);

        input["spaces"][0]["groups"] = json!({"root":"not a tree","membership":1});
        let document: Document = serde_json::from_value(input).unwrap();
        let mut m = Model::default();
        document.replace(&mut m, None);
        assert!(m.space("s").unwrap().groups.is_none());
        m.space_mut("s").unwrap().migrate_groups();
        assert_eq!(m.all_addresses().len(), 6);
    }

    #[test]
    fn editor_groups_keep_private_selection_and_round_trip_machine_ids() {
        let mut m = Model::default();
        m.add_space("s", "Work", "/work", terminal("a", "pa", "t1"));
        m.add_tab("s", terminal("b", "pb", "t2"));
        assert!(m.split_as_group("pa", Edge::Right, terminal("c", "pc", "t3")));
        m.add_tab("s", terminal("d", "pd", "t4"));
        assert!(m.select_tab("b"));
        let shown = |m: &Model| m.visible_tabs().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(shown(&m), ["b", "d"]);
        let layout = Document::capture(&m, None);
        let view = View::capture(&m);
        assert!(m.select_tab("c"));
        assert_eq!(shown(&m), ["b", "c"]);
        assert_eq!(Document::capture(&m, None), layout);
        layout.replace(&mut m, None);
        view.apply(&mut m);
        assert_eq!(shown(&m), ["b", "d"]);
        assert_eq!(m.active_tab().unwrap().id, "b");
        let mut other = Model::default();
        layout.replace(&mut other, Some("remote"));
        let space = other.space("remote/s").unwrap();
        assert!(space.group_ids().all(|id| id.starts_with("remote/")));
        assert_eq!(layout, Document::capture(&other, Some("remote")));
    }

    #[test]
    fn editor_groups_tab_and_group_placement_preserve_identity_on_every_edge() {
        for edge in [Edge::Top, Edge::Right, Edge::Bottom, Edge::Left] {
            let mut m = Model::default();
            m.add_space("s", "", "/work", terminal("a", "pa", "t1"));
            m.add_tab("s", terminal("b", "pb", "t2"));
            m.add_tab("s", terminal("c", "pc", "t3"));
            let space = m.space_mut("s").unwrap();
            let original = space.group_of("a").unwrap().to_owned();
            assert!(space.split_tab_to("b", &original, edge, "new".into(), "split".into()));
            assert!(space.dock_tab("c", "new", Some(("b", false))));
            assert!(space.dock_tab("b", "new", Some(("c", false))));
            assert!(!space.dock_tab("b", "new", Some(("removed", false))));
            let other_edge = if edge.vertical() {
                Edge::Top
            } else {
                Edge::Left
            };
            assert!(space.move_group_to("new", &original, other_edge, "other-split".into()));
            assert_eq!(
                space
                    .group_tabs("new")
                    .map(|t| t.id.as_str())
                    .collect::<Vec<_>>(),
                ["b", "c"]
            );
            assert_eq!(space.group_selected("new").unwrap().id, "b");
            assert_eq!(space.group_ids().collect::<Vec<_>>(), ["new", &original]);
            assert!(space.dock_tab("a", "new", None));
            assert_eq!(space.group_ids().collect::<Vec<_>>(), ["new"]);
            assert_eq!(m.address_of("pa").as_deref(), Some("t1"));
            assert_eq!(m.address_of("pb").as_deref(), Some("t2"));
            assert_eq!(m.address_of("pc").as_deref(), Some("t3"));
        }
    }
}
