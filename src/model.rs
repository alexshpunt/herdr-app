//! The app's shared world, the same for every layout: spaces, each with
//! tabs (named pieces of work), each tab holding its terminals and
//! how they're split. Plus which pane has focus and agent attention (done vs
//! seen) with Herdr's rollup. Pure data; the window drives it.

use crate::layout::{Axis, Content, Kind, Node};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

mod app_tabs;
#[cfg(test)]
mod docking;
mod groups;
pub use groups::GroupLayout;
pub(crate) use groups::{GROUP, decode_layout};
pub use app_tabs::{AppQuery, app_of, app_project};

/// A named piece of work in a space: its terminals and how they're split.
#[derive(Clone, Debug)]
pub struct Tab {
    pub id: String,
    pub name: String,
    /// The arrangement: a row/column tree of terminal blocks. Its id is the tab's.
    pub root: Node,
    pub focused: Option<String>,
    /// Panes focused before, most recent last: closing the focused pane goes back.
    pub before: Vec<String>,
    pub zoomed: Option<String>,
    /// Put away (ms since the epoch): out of the lists, still running. Comes
    /// back when it's shown or one of its agents needs the person.
    pub settled: Option<u64>,
    /// Fields of its document entry this build doesn't read (a newer build's),
    /// written back as they were.
    pub rest: serde_json::Map<String, serde_json::Value>,
}

/// A place to work, plus the folder its new terminals start in.
#[derive(Clone, Debug)]
pub struct Space {
    pub id: String,
    /// The name someone gave it; empty: named after where its first
    /// terminal is (Herdr's way, `Model::space_name`).
    pub name: String,
    pub folder: String,
    /// The machine its terminals run on (`hc machine ls`); None: this one.
    pub machine: Option<String>,
    pub tabs: Vec<Tab>,
    /// The globally focused tab. Other groups keep showing their own selection.
    pub active: Option<String>,
    pub groups: Option<GroupLayout>,
    pub group_selection: BTreeMap<String, String>,
    pub zoom_group: Option<String>,
    /// Fields of its document entry this build doesn't read (a newer build's),
    /// written back as they were.
    pub rest: serde_json::Map<String, serde_json::Value>,
}

/// A closed space, so opening it again doesn't ask for its name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recent {
    pub name: String,
    pub folder: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Alert {
    /// Needs the person (blocked or error).
    Blocked,
    /// Finished while the person wasn't looking.
    Done,
}

/// What core and the user's attention say about one terminal.
#[derive(Clone, Debug, Default)]
pub struct Agent {
    /// The program's 7501 word (working, idle, done, blocked, error), if it reports.
    pub word: Option<String>,
    /// The agent's name from its 7501 report (`app`), e.g. "claude-code".
    pub app: Option<String>,
    /// Whether the person has seen it since it last stopped working.
    pub seen: bool,
    /// Core's turn counter: goes up each time it stops working.
    pub turn: u64,
    /// The last turn a person looked at on any client (`herdr.seen`, docs/labels.md).
    /// None: no client shares it yet, so `seen` decides.
    pub seen_turn: Option<u64>,
    /// Bumped on every state change (for "most recent" ordering).
    pub seq: u64,
    /// When the state last changed, ms since the epoch (0: not since the app started).
    pub since: u64,
}

#[derive(Default)]
pub struct Model {
    pub spaces: Vec<Space>,
    /// The selected space.
    pub active: Option<String>,
    pub recent: Vec<Recent>,
    /// Each pane's live folder, for its display name.
    pub pane_folders: BTreeMap<String, String>,
    pub agents: HashMap<String, Agent>,
    seq: u64,
    /// Where each terminal works now: its repo (worktrees included) and branch.
    pub folder_info: HashMap<String, FolderInfo>,
}

/// Herdr's attention priority: blocked > done > working > idle > nothing.
pub fn priority(status: Option<&str>) -> u8 {
    match status {
        Some("blocked") => 4,
        Some("done") => 3,
        Some("working") => 2,
        Some("idle") => 1,
        _ => 0,
    }
}

impl Model {
    /// Open review panes, keyed by their space and their originating terminal.
    pub fn review_origins(&self) -> std::collections::HashSet<(String, String)> {
        let mut origins = std::collections::HashSet::new();
        for space in &self.spaces {
            for tab in &space.tabs {
                for pane in tab.root.panes() {
                    let Some(Content::Mod { name, props }) = pane.content() else { continue };
                    if name != "plannotator-browser" || !props.get("review").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
                        continue;
                    }
                    let Some(address) = origin_address(space, props) else { continue };
                    origins.insert((space.id.clone(), address));
                }
            }
        }
        origins
    }
}

/// The terminal a mod pane's `origin` prop names, as a full address. The prop
/// is the terminal as on the space's machine, or its full address there; one
/// naming another machine doesn't count.
fn origin_address(space: &Space, props: &Value) -> Option<String> {
    let origin = props.get("origin").and_then(Value::as_str).filter(|s| !s.is_empty())?;
    match space.machine.as_deref() {
        Some(machine) if !origin.contains('/') => Some(crate::mirror::qualify(origin, Some(machine))),
        Some(machine) if origin.strip_prefix(machine).is_some_and(|rest| rest.starts_with('/')) => Some(origin.to_owned()),
        None if !origin.contains('/') => Some(origin.to_owned()),
        _ => None,
    }
}

fn pane_origin(space: &Space, pane: &Node) -> Option<String> {
    match pane.content() {
        Some(Content::Mod { props, .. }) => origin_address(space, props),
        _ => None,
    }
}

/// A whole tab is owned only if every pane is a mod opened for the same
/// agent. In a mixed split only the individual mods carry their origins.
pub fn tab_origin(space: &Space, tab: &Tab) -> Option<String> {
    let mut panes = tab.root.panes().into_iter();
    let owner = pane_origin(space, panes.next()?)?;
    panes.all(|pane| pane_origin(space, pane).as_deref() == Some(&owner)).then_some(owner)
}

impl Tab {
    /// A tab with one terminal pane.
    pub fn new(id: &str, name: &str, pane_id: &str, address: &str) -> Tab {
        Tab::with_pane(id, name, pane(pane_id, address))
    }

    /// A tab with one pane (a terminal or a mod).
    pub fn with_pane(id: &str, name: &str, pane: Node) -> Tab {
        Tab {
            id: id.to_owned(),
            name: name.to_owned(),
            focused: Some(pane.id.clone()),
            before: Vec::new(),
            root: Node::container(id, Axis::Row, vec![pane]),
            zoomed: None,
            settled: None,
            rest: Default::default(),
        }
    }

    /// Renames the tab and a lone pane that still carries the old tab title.
    /// A separately named pane keeps its own title.
    pub fn rename(&mut self, name: &str) {
        let inherited = match self.root.panes().as_slice() {
            [pane] if pane.title.as_deref() == Some(self.name.as_str()) => Some(pane.id.clone()),
            _ => None,
        };
        self.name = name.trim().to_owned();
        if let Some(pane) = inherited.and_then(|id| self.root.find_mut(&id)) {
            pane.title = (!self.name.is_empty()).then(|| self.name.clone());
        }
    }

    /// Focuses a pane and remembers the one it leaves. A zoomed tab shows the
    /// pane it focuses, never a hidden one.
    pub fn focus(&mut self, pane: &str) {
        if self.zoomed.is_some() {
            self.zoomed = Some(pane.to_owned());
        }
        if let Some(old) = self.focused.take().filter(|o| o != pane) {
            self.before.retain(|p| *p != old && p != pane);
            self.before.push(old);
            if self.before.len() > 32 {
                self.before.remove(0);
            }
        }
        self.focused = Some(pane.to_owned());
    }

    /// The focused pane, else the first one.
    pub fn focused_pane(&self) -> Option<String> {
        self.focused.clone().filter(|p| self.root.find(p).is_some()).or_else(|| self.root.panes().first().map(|n| n.id.clone()))
    }

    /// What's drawn: only the zoomed pane when one is zoomed.
    pub fn shown(&self) -> &Node {
        self.zoomed.as_deref().and_then(|z| self.root.find(z)).unwrap_or(&self.root)
    }
}

impl Space {
    pub fn tab(&self, id: &str) -> Option<&Tab> {
        self.tabs.iter().find(|c| c.id == id)
    }

    /// The selected tab, else the first.
    pub fn active_tab(&self) -> Option<&Tab> {
        self.active.as_deref().and_then(|a| self.tab(a)).or(self.tabs.first())
    }

    fn select(&mut self, ctx: &str) {
        if self.tab(ctx).is_some() {
            if let Some(group) = self.group_of(ctx).map(str::to_owned) {
                if self.zoom_group.as_ref().is_some_and(|zoom| *zoom != group) { self.zoom_group = None; }
                self.group_selection.insert(group, ctx.to_owned());
            }
            self.active = Some(ctx.to_owned());
        }
    }
}

impl Model {
    pub fn fresh_id(&mut self, prefix: &str) -> String {
        use std::hash::{BuildHasher, Hasher};
        let random = || std::collections::hash_map::RandomState::new().build_hasher().finish();
        format!("{prefix}{:016x}{:016x}", random(), random())
    }

    pub fn fresh_id_on(&mut self, prefix: &str, machine: Option<&str>) -> String {
        crate::mirror::qualify(&self.fresh_id(prefix), machine)
    }

    /// Machine blocks have one order on every screen; order inside each stays shared.
    pub fn order_spaces(&mut self) {
        self.spaces.sort_by(|a, b| a.machine.cmp(&b.machine));
    }

    pub fn move_space(&mut self, id: &str, index: usize) -> bool {
        self.order_spaces();
        let Some(from) = self.spaces.iter().position(|s| s.id == id) else { return false };
        let machine = self.spaces[from].machine.clone();
        let first = self.spaces.iter().position(|s| s.machine == machine).unwrap();
        let last = self.spaces.iter().rposition(|s| s.machine == machine).unwrap();
        let to = index.saturating_sub(1).clamp(first, last);
        let space = self.spaces.remove(from);
        self.spaces.insert(to, space);
        true
    }

    /// Moves a tab within its space (1 = first). Only a tab id: not `space_of`, which also
    /// finds the space of a pane or container, and those have no place in `tabs`.
    pub fn move_tab(&mut self, id: &str, index: usize) -> bool {
        let Some((p, from)) = self.spaces.iter_mut().find_map(|p| p.tabs.iter().position(|c| c.id == id).map(|from| (p, from))) else { return false };
        let tab = p.tabs.remove(from);
        let to = index.saturating_sub(1).min(p.tabs.len());
        p.tabs.insert(to, tab);
        true
    }

    /// Moves a tab `by` places, skipping settled tabs as `tab.next` does, wrapping at
    /// either end.
    pub fn shift_tab(&mut self, id: &str, by: i64) -> bool {
        let Some(p) = self.spaces.iter().find(|p| p.tabs.iter().any(|c| c.id == id)) else { return false };
        let shown: Vec<_> = p.tabs.iter().enumerate().filter(|(_, c)| p.group_of(&c.id) == p.group_of(id) && (c.settled.is_none() || c.id == id)).map(|(i, _)| i).collect();
        let from = shown.iter().position(|&i| p.tabs[i].id == id).unwrap();
        let n = shown.len() as i64;
        let to = shown[(from as i64 + by.rem_euclid(n)).rem_euclid(n) as usize];
        self.move_tab(id, to + 1)
    }

    pub fn active_index(&self) -> Option<usize> {
        let id = self.active.as_deref()?;
        self.spaces.iter().position(|p| p.id == id).or((!self.spaces.is_empty()).then_some(0))
    }

    pub fn active_space(&self) -> Option<&Space> {
        self.active_index().map(|i| &self.spaces[i])
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.active_space()?.active_tab()
    }

    pub fn space(&self, id: &str) -> Option<&Space> {
        self.spaces.iter().find(|p| p.id == id)
    }

    pub fn space_mut(&mut self, id: &str) -> Option<&mut Space> {
        self.spaces.iter_mut().find(|p| p.id == id)
    }

    pub fn tabs(&self) -> impl Iterator<Item = &Tab> {
        self.spaces.iter().flat_map(|p| p.tabs.iter())
    }

    pub fn tab(&self, id: &str) -> Option<&Tab> {
        self.tabs().find(|c| c.id == id)
    }

    pub fn tab_mut(&mut self, id: &str) -> Option<&mut Tab> {
        self.spaces.iter_mut().flat_map(|p| p.tabs.iter_mut()).find(|c| c.id == id)
    }

    /// The space holding a tab or a node inside one.
    pub fn space_of(&self, node: &str) -> Option<&Space> {
        self.spaces.iter().find(|p| p.groups.as_ref().is_some_and(|g| g.root.find(node).is_some()) || p.tabs.iter().any(|c| c.id == node || c.root.find(node).is_some()))
    }

    /// The tab holding a node (pane, container).
    pub fn tab_of(&self, node: &str) -> Option<&Tab> {
        self.tabs().find(|c| c.root.find(node).is_some())
    }

    fn tab_of_mut(&mut self, node: &str) -> Option<&mut Tab> {
        self.spaces.iter_mut().flat_map(|p| p.tabs.iter_mut()).find(|c| c.root.find(node).is_some())
    }

    /// Adds a space at the end and selects it.
    /// What a space is called: its name, else its first terminal's checkout
    /// (a worktree's own folder; outside git its folder), as Herdr names workspaces.
    pub fn space_name(&self, p: &Space, home: &str) -> String {
        if !p.name.is_empty() {
            return p.name.clone();
        }
        let first = p.tabs.iter().flat_map(|c| c.root.terminals()).next();
        let folder = first
            .and_then(|n| n.terminal().and_then(|a| self.folder_info.get(a)).map(|f| f.top.clone()).or_else(|| self.pane_folders.get(&n.id).cloned()))
            .unwrap_or_else(|| p.folder.clone());
        folder_name(&folder, home)
    }

    /// What a tab is called: its name, else its place in its space (1, 2, ...).
    pub fn tab_name(p: &Space, c: &Tab) -> String {
        if !c.name.is_empty() {
            return c.name.clone();
        }
        (p.tabs.iter().position(|x| x.id == c.id).unwrap_or(0) + 1).to_string()
    }

    pub fn add_space(&mut self, id: &str, name: &str, folder: &str, ctx: Tab) {
        self.insert_space(id, name, folder, ctx, true);
    }

    /// Adds a space without showing it; with no space shown yet, it is shown.
    pub fn add_space_unshown(&mut self, id: &str, name: &str, folder: &str, ctx: Tab) {
        self.insert_space(id, name, folder, ctx, false);
    }

    fn insert_space(&mut self, id: &str, name: &str, folder: &str, ctx: Tab, show: bool) {
        let show = show || self.active_index().is_none();
        let active = Some(ctx.id.clone());
        let mut space = Space { id: id.to_owned(), name: name.to_owned(), folder: folder.to_owned(), machine: None, tabs: vec![ctx], active, groups: None, group_selection: BTreeMap::new(), zoom_group: None, rest: Default::default() };
        space.start_group();
        space.remember_selection();
        self.spaces.push(space);
        self.recent.retain(|r| r.name != name);
        if show {
            self.active = Some(id.to_owned());
        }
    }

    /// Adds a tab and selects it (not the space). A tab opened for an agent (see
    /// `tab_origin`) goes after that agent's tab and the tabs already opened for
    /// it; any other tab goes after the space's selected one, and after the
    /// tabs opened for the selected tab's agent, so they stay together.
    pub fn add_tab(&mut self, space: &str, ctx: Tab) -> bool {
        self.insert_tab(space, ctx, true, None)
    }

    /// Adds a tab at the end of the space, so several keep their order, or a tab
    /// opened for an agent after that agent's tabs; the space's selected tab stays.
    pub fn add_tab_unselected(&mut self, space: &str, ctx: Tab) -> bool {
        self.insert_tab(space, ctx, false, None)
    }

    pub(crate) fn insert_tab(&mut self, space: &str, ctx: Tab, select: bool, group: Option<&str>) -> bool {
        let Some(p) = self.space_mut(space) else { return false };
        // A tab opened for an agent stays with that agent's tabs, selected or not.
        let after_agent = tab_origin(p, &ctx).and_then(|origin| {
            let agent = p.tabs.iter().position(|tab| tab.root.panes().iter().any(|pane| matches!(pane.content(), Some(Content::Terminal { terminal }) if *terminal == origin)))?;
            let opened = p.tabs[agent + 1..].iter().take_while(|tab| tab_origin(p, tab).as_deref() == Some(origin.as_str())).count();
            Some(agent + 1 + opened)
        });
        let destination = group.map(str::to_owned).or_else(|| tab_origin(p, &ctx).and_then(|owner| p.tabs.iter().find(|tab| tab.root.terminals().iter().any(|pane| pane.terminal() == Some(&owner))))
            .or_else(|| p.active_tab()).and_then(|tab| p.group_of(&tab.id)).map(str::to_owned));
        let id = ctx.id.clone();
        let after_group = || group.and_then(|id| p.tabs.iter().rposition(|t| p.group_of(&t.id) == Some(id))).map(|i| i + 1);
        if !select {
            let at = after_group().or(after_agent).unwrap_or(p.tabs.len());
            p.tabs.insert(at, ctx);
            p.set_group(&id, destination);
            p.remember_selection();
            return true;
        }
        let selected = || {
            let Some(i) = p.active.as_deref().and_then(|a| p.tabs.iter().position(|c| c.id == a)) else { return p.tabs.len() };
            let agents: Vec<String> = addresses(&p.tabs[i].root).into_iter().chain(tab_origin(p, &p.tabs[i])).collect();
            i + 1 + p.tabs[i + 1..].iter().take_while(|tab| tab_origin(p, tab).is_some_and(|o| agents.contains(&o))).count()
        };
        let at = after_group().or(after_agent).unwrap_or_else(selected);
        p.tabs.insert(at, ctx);
        p.set_group(&id, destination);
        p.select(&id);
        true
    }

    /// Attaches a running terminal carrying an old tab label without selecting it.
    pub(crate) fn attach_labeled_tab(&mut self, space: &str, anchor: &str, tab: Tab) {
        let Some(space) = self.space_mut(space) else { return };
        let group = space.group_of(anchor).map(str::to_owned);
        space.set_group(&tab.id, group);
        space.tabs.push(tab);
        space.remember_selection();
    }

    /// Splits `target` (a pane) with a new terminal pane and focuses it.
    #[cfg(test)]
    pub fn split(&mut self, target: &str, axis: Axis, new_pane: &str, address: &str) -> bool {
        self.split_with(target, axis, pane(new_pane, address))
    }

    pub fn split_terminal_unfocused(&mut self, target: &str, axis: Axis, new_pane: &str, address: &str) -> bool {
        self.insert_split(target, axis, pane(new_pane, address), false)
    }

    /// Splits a pane with any block: a terminal, or a mod (a viewer beside the shell).
    #[cfg(test)]
    pub fn split_with(&mut self, target: &str, axis: Axis, block: Node) -> bool {
        self.insert_split(target, axis, block, true)
    }

    fn insert_split(&mut self, target: &str, axis: Axis, block: Node, focus: bool) -> bool {
        let machine = self.space_of(target).and_then(|s| s.machine.clone());
        let container = self.fresh_id_on("s", machine.as_deref());
        let new_pane = block.id.clone();
        let Some(c) = self.tab_of_mut(target) else { return false };
        if !c.root.split(target, axis, block, container) {
            return false;
        }
        if focus {
            c.zoomed = None;
            c.focus(&new_pane);
        }
        true
    }

    /// Rearranges existing panes in one tab without changing their terminal addresses.
    /// No edge swaps their places; an edge places the source beside the target.
    #[cfg(test)]
    pub fn move_pane(&mut self, source: &str, target: &str, edge: Option<crate::layout::Edge>) -> bool {
        let machine = self.space_of(source).and_then(|s| s.machine.clone());
        let split = self.fresh_id_on("s", machine.as_deref());
        let Some(tab) = self.tab_of_mut(source) else { return false };
        let Some(placed) = tab.plan_pane_move(source, target, edge, split) else { return false };
        *tab = placed;
        true
    }

    pub fn swap_panes(&mut self, pane: &str, target: &str) -> Result<(), String> {
        let is_pane = |m: &Model, id: &str| m.tab_of(id).and_then(|c| c.root.find(id)).is_some_and(Node::is_pane);
        if !is_pane(self, pane) {
            return Err(format!("no pane {pane:?}"));
        }
        if !is_pane(self, target) {
            return Err(format!("no target pane {target:?}"));
        }
        if pane == target {
            return Err("pane.swap target is the pane itself".into());
        }
        let from = self.tab_of(pane).unwrap();
        let to = self.tab_of(target).unwrap();
        if from.id == to.id {
            self.tab_of_mut(pane).unwrap().root.swap(pane, target);
            return Ok(());
        }
        if from.root.panes().len() == 1 && to.root.panes().len() == 1
            && let Some(space) = self.space_of(pane).filter(|s| s.tab(&to.id).is_some())
            && let Some((a, b)) = space.group_of(&from.id).zip(space.group_of(&to.id)).filter(|(a, b)| a != b)
        {
            let (space, a, b, from, to) = (space.id.clone(), a.to_owned(), b.to_owned(), from.id.clone(), to.id.clone());
            let space = self.space_mut(&space).unwrap();
            let ia = space.tabs.iter().position(|t| t.id == from).unwrap();
            let ib = space.tabs.iter().position(|t| t.id == to).unwrap();
            space.tabs.swap(ia, ib);
            space.set_group(&from, Some(b.clone()));
            space.set_group(&to, Some(a.clone()));
            space.group_selection.insert(a, to);
            space.group_selection.insert(b, from);
            space.zoom_group = None;
            space.remember_selection();
            return Ok(());
        }
        Err(format!("pane.swap target {target:?} is in another tab"))
    }

    /// Removes a pane. Returns what else closed: the tab, and the space if it was its last.
    pub fn remove_pane(&mut self, pane_id: &str) -> (bool, bool) {
        let Some(id) = self.tab_of(pane_id).map(|c| c.id.clone()) else { return (false, false) };
        if self.take_pane(pane_id).is_none() || self.tab(&id).is_some_and(|c| !c.root.panes().is_empty()) {
            return (false, false);
        }
        let (_, space_closed) = self.remove_tab(&id);
        (true, space_closed)
    }

    /// Takes a pane out of its tab, which focuses the pane focused before it.
    /// A tab left without panes stays, empty, for the caller.
    fn take_pane(&mut self, pane_id: &str) -> Option<Node> {
        let c = self.tab_of_mut(pane_id)?;
        let node = c.root.remove(pane_id)?;
        // One pane left is all there is to show: the zoom ends with the split.
        if c.zoomed.as_deref() == Some(pane_id) || c.root.panes().len() < 2 {
            c.zoomed = None;
        }
        c.before.retain(|p| p != pane_id);
        if c.focused.as_deref() == Some(pane_id) {
            // Back to the pane focused before it that's still here, else the first.
            let here: Vec<String> = c.root.panes().iter().map(|n| n.id.clone()).collect();
            c.before.retain(|p| here.contains(p));
            c.focused = c.before.pop().or_else(|| here.first().cloned());
        }
        Some(node)
    }

    /// Removes a tab. Returns its terminal addresses and whether its space closed.
    pub fn remove_tab(&mut self, ctx: &str) -> (Vec<String>, bool) {
        let Some(pi) = self.spaces.iter().position(|p| p.tab(ctx).is_some()) else { return (vec![], false) };
        let p = &mut self.spaces[pi];
        let ci = p.tabs.iter().position(|c| c.id == ctx).unwrap();
        let group = p.group_of(ctx).map(str::to_owned);
        let was_selected = p.selected_in_group(ctx);
        let removed = p.tabs.remove(ci);
        let neighbor = || p.tabs[ci..].iter().chain(p.tabs[..ci].iter().rev())
            .find(|t| p.group_of(&t.id) == group.as_deref() && t.settled.is_none())
            .or_else(|| p.tabs.iter().find(|t| p.group_of(&t.id) == group.as_deref()))
            .map(|t| t.id.clone());
        let next = was_selected.then(neighbor).flatten();
        if let (Some(group), Some(next)) = (group, &next) { p.group_selection.insert(group, next.clone()); }
        if p.active.as_deref() == Some(ctx) {
            p.active = next.or_else(|| p.group_ids().find_map(|g| p.group_selected(g)).map(|t| t.id.clone()))
                .or_else(|| p.tabs.get(ci).or(p.tabs.last()).map(|t| t.id.clone()));
        }
        p.repair_groups();
        let closed = p.tabs.is_empty();
        if closed {
            let id = p.id.clone();
            self.remove_space(&id);
        }
        (addresses(&removed.root), closed)
    }

    /// Removes a space (remembered in `recent`). Returns its terminal addresses.
    pub fn remove_space(&mut self, id: &str) -> Vec<String> {
        let Some(pi) = self.spaces.iter().position(|p| p.id == id) else { return vec![] };
        let was_active = self.active_index() == Some(pi);
        let p = self.spaces.remove(pi);
        self.recent.retain(|r| r.name != p.name);
        self.recent.insert(0, Recent { name: p.name.clone(), folder: p.folder.clone() });
        self.recent.truncate(20);
        if was_active {
            self.active = self.spaces.get(pi).or(self.spaces.last()).map(|p| p.id.clone());
        }
        p.tabs.iter().flat_map(|c| addresses(&c.root)).collect()
    }

    /// The focused pane of the selected space's selected tab.
    pub fn focused_pane(&self) -> Option<String> {
        self.active_tab()?.focused_pane()
    }

    /// Selects a tab and its space. Shown again, a settled tab is back.
    pub fn select_tab(&mut self, ctx: &str) -> bool {
        let Some(p) = self.spaces.iter_mut().find(|p| p.tab(ctx).is_some()) else { return false };
        p.select(ctx);
        self.active = Some(p.id.clone());
        self.unsettle(ctx);
        true
    }

    /// Puts a tab away. The shown one hands over to the next unsettled
    /// tab of its space, if there is one.
    pub fn settle(&mut self, ctx: &str, now: u64) -> bool {
        let Some(c) = self.tab_mut(ctx) else { return false };
        c.settled = Some(now);
        let Some(p) = self.spaces.iter_mut().find(|p| p.tab(ctx).is_some()) else { return true };
        if p.selected_in_group(ctx) {
            let group = p.group_of(ctx).map(str::to_owned);
            let i = p.tabs.iter().position(|c| c.id == ctx).unwrap_or(0);
            let n = p.tabs.len();
            if let Some(next) = (1..n).map(|k| &p.tabs[(i + k) % n]).find(|c| c.settled.is_none() && p.group_of(&c.id) == group.as_deref()).map(|t| t.id.clone()) {
                if p.active.as_deref() == Some(ctx) { p.select(&next); }
                else if let Some(group) = group { p.group_selection.insert(group, next); }
            }
        }
        true
    }

    pub fn unsettle(&mut self, ctx: &str) -> bool {
        self.tab_mut(ctx).is_some_and(|c| c.settled.take().is_some())
    }

    /// Zooms a pane, or unzooms it when it's the zoomed one. A tab with one
    /// pane doesn't zoom. Zooming focuses the pane: a zoomed tab never hides
    /// the pane that has the keyboard. Returns whether the pane is now zoomed.
    pub fn toggle_zoom(&mut self, pane_id: &str) -> bool {
        let Some(tab) = self.tab_of(pane_id) else { return false };
        if tab.root.panes().len() < 2 {
            let tab_id = tab.id.clone();
            let Some((id, group, zoom)) = self.space_of(pane_id).filter(|s| s.group_ids().count() >= 2)
                .and_then(|s| Some((s.id.clone(), s.group_of(&tab_id)?.to_owned(), s.zoom_group.clone()))) else { return false };
            self.select_tab(&tab_id);
            let on = zoom.as_deref() != Some(&group);
            self.space_mut(&id).unwrap().zoom_group = on.then_some(group);
            return on;
        }
        let c = self.tab_of_mut(pane_id).unwrap();
        if c.zoomed.as_deref() == Some(pane_id) {
            c.zoomed = None;
            return false;
        }
        c.zoomed = Some(pane_id.to_owned());
        c.focus(pane_id);
        true
    }

    /// Focuses a pane anywhere: selects its space and tab.
    pub fn focus_pane(&mut self, pane_id: &str) -> bool {
        let Some(c) = self.tab_of_mut(pane_id) else { return false };
        c.focus(pane_id);
        let ctx = c.id.clone();
        self.select_tab(&ctx)
    }

    /// The agent the selected tab was opened for, while it is an agent.
    pub fn shown_tab_origin(&self) -> Option<String> {
        let space = self.active_space()?;
        tab_origin(space, space.active_tab()?).filter(|a| self.status(a).is_some())
    }

    /// The owner named by a mod pane, independent of what it shares a tab with.
    pub(crate) fn mod_pane_origin(&self, id: &str) -> Option<String> {
        let space = self.space_of(id)?;
        let pane = space.tabs.iter().find_map(|tab| tab.root.find(id))?;
        pane_origin(space, pane)
    }

    /// The focused nonterminal pane's living agent, if any. None outside such a pane.
    pub fn mod_pane_agent(&self) -> Option<Option<String>> {
        let pane = self.focused_pane()?;
        self.address_of(&pane).is_none().then(|| self.mod_pane_origin(&pane).filter(|a| self.status(a).is_some()))
    }

    /// The address shown in a pane block.
    pub fn address_of(&self, pane_id: &str) -> Option<String> {
        self.tabs().find_map(|c| c.root.find(pane_id)).and_then(|n| n.terminal()).map(str::to_owned)
    }

    pub fn pane_of(&self, address: &str) -> Option<String> {
        self.tabs().flat_map(|c| c.root.terminals()).find(|n| n.terminal() == Some(address)).map(|n| n.id.clone())
    }

    /// Every terminal in every tab, in space → tab → pane order.
    pub fn all_addresses(&self) -> Vec<String> {
        self.tabs().flat_map(|c| addresses(&c.root)).collect()
    }

    /// Applies a status word from core (Herdr's seen rules).
    pub fn set_word(&mut self, address: &str, word: Option<String>, app: Option<String>, looking: bool) -> bool {
        let a = self.agents.entry(address.to_owned()).or_insert_with(|| Agent { seen: true, ..Default::default() });
        a.app = app.or(a.app.take());
        if a.word == word {
            return false;
        }
        let was_busy = matches!(a.word.as_deref(), Some("working" | "blocked"));
        match word.as_deref() {
            Some("working" | "blocked") => a.seen = true,
            // A finish you didn't watch is "done" until you look at it.
            Some(_) if was_busy => a.seen = looking,
            _ => {}
        }
        a.word = word;
        self.seq += 1;
        a.seq = self.seq;
        a.since = now_ms();
        true
    }

    /// Herdr's attention rule for a change of 7501 word: needing you always
    /// alerts; finishing alerts only if the person wasn't looking.
    pub fn alert(prev: Option<&str>, new: Option<&str>, looking: bool) -> Option<Alert> {
        let blocked = |w: Option<&str>| matches!(w, Some("blocked" | "error"));
        let busy = |w: Option<&str>| matches!(w, Some("working" | "blocked" | "error"));
        if blocked(new) && !blocked(prev) {
            Some(Alert::Blocked)
        } else if busy(prev) && new.is_some() && !busy(new) && !looking {
            Some(Alert::Done)
        } else {
            None
        }
    }

    /// Whether this terminal can notify the person in this window. Orchestration
    /// helpers may be paneless or have a Core parent; ordinary child terminals
    /// and terminals outside the window remain quiet.
    pub fn notifies(&self, addr: &str, record: &serde_json::Value) -> bool {
        let labels = &record["labels"];
        let helper = ["herdr.relation", "herdr.helper-owner"].iter()
            .any(|key| labels[*key].as_str().is_some_and(|s| !s.is_empty()));
        let child = record["parent"].as_str().is_some_and(|s| !s.is_empty());
        labels["herdr.headless"] != "true" && (helper || (!child && self.pane_of(addr).is_some()))
    }

    pub fn alert_for(&self, addr: &str, record: &serde_json::Value, prev: Option<&str>, new: Option<&str>, looking: bool) -> Option<Alert> {
        self.notifies(addr, record).then(|| Self::alert(prev, new, looking)).flatten()
    }

    /// Marks what the person is looking at as seen.
    pub fn mark_seen(&mut self, addresses: &[String]) -> bool {
        let mut changed = false;
        for addr in addresses {
            if let Some(a) = self.agents.get_mut(addr)
                && !a.seen
            {
                a.seen = true;
                changed = true;
            }
        }
        changed
    }

    /// Core's turn and the shared seen turn for an agent; true when either changed.
    pub fn set_turn(&mut self, address: &str, turn: u64, seen_turn: Option<u64>) -> bool {
        let Some(a) = self.agents.get_mut(address) else { return false };
        let changed = (a.turn, a.seen_turn) != (turn, seen_turn);
        (a.turn, a.seen_turn) = (turn, seen_turn);
        changed
    }

    /// What the UI shows: working, blocked, done (finished, unseen), idle, or None (not an agent).
    pub fn status(&self, address: &str) -> Option<&'static str> {
        let a = self.agents.get(address)?;
        Some(match a.word.as_deref()? {
            "working" => "working",
            "blocked" | "error" => "blocked",
            _ if a.seen_turn.map_or(!a.seen, |s| a.turn > s) => "done",
            _ => "idle",
        })
    }

    /// When something in a tab last changed state, ms (None: nothing since the app started).
    pub fn changed_at(&self, c: &Tab) -> Option<u64> {
        addresses(&c.root).iter().filter_map(|a| self.agents.get(a)).map(|a| a.since).filter(|t| *t > 0).max()
    }

    /// Since when an agent in a tab has been working, ms (the earliest, if several).
    pub fn working_since(&self, c: &Tab) -> Option<u64> {
        addresses(&c.root)
            .iter()
            .filter_map(|a| self.agents.get(a))
            .filter(|a| a.word.as_deref() == Some("working") && a.since > 0)
            .map(|a| a.since)
            .min()
    }

    /// The most urgent status among some terminals.
    pub fn rollup<'a>(&self, addresses: impl IntoIterator<Item = &'a String>) -> Option<&'static str> {
        addresses.into_iter().filter_map(|a| self.status(a)).max_by_key(|s| priority(Some(s)))
    }


}

pub fn pane(id: &str, address: &str) -> Node {
    Node::block(id, Content::Terminal { terminal: address.to_owned() })
}

/// A folder as a name: its last part, `~` for the home folder (`/` and `\` both).
pub fn folder_name(path: &str, home: &str) -> String {
    let full = path;
    let path = path.trim_end_matches(['/', '\\']);
    let home = home.trim_end_matches(['/', '\\']);
    let same = if cfg!(windows) { path.eq_ignore_ascii_case(home) } else { path == home };
    if full.is_empty() || same {
        return "~".into();
    }
    if path.is_empty() {
        return full[..1].to_owned();
    }
    path.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(path).to_owned()
}

/// Terminal addresses in a subtree, in tree order.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn addresses(node: &Node) -> Vec<String> {
    node.terminals().iter().filter_map(|n| n.terminal().map(str::to_owned)).collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FolderInfo {
    /// The checkout's top folder (a worktree's own), else the folder itself.
    pub top: String,
    pub branch: Option<String>,
}

/// A space as mods see it. `name` is what to call it; `named`: someone gave it
/// (else it's Herdr's automatic name, which a mod may show its own way).
pub fn space_json(m: &Model, p: &Space, index: usize, branch: Option<&str>, home: &str) -> Value {
    let active = p.active_tab().map(|c| c.id.clone());
    let tabs: Vec<Value> = p
        .tabs
        .iter()
        .enumerate()
        .map(|(i, c)| {
            json!({
                "id": c.id,
                "index": i + 1,
                "name": Model::tab_name(p, c),
                "named": !c.name.is_empty(),
                "active": Some(&c.id) == active.as_ref(),
                "group": p.group_of(&c.id),
                "selected": p.selected_in_group(&c.id),
                "status": m.rollup(&addresses(&c.root)),
                "panes": c.root.panes().len(),
                "zoomed": c.zoomed.is_some() || p.zoom_group.as_deref().is_some_and(|g| p.group_of(&c.id) == Some(g) && p.selected_in_group(&c.id)),
                "settled": c.settled.is_some(),
                "settled_at": c.settled,
                "changed_at": m.changed_at(c),
                "working_since": m.working_since(c),
                "origin": tab_origin(p, c),
            })
        })
        .collect();
    let all: Vec<String> = p.tabs.iter().flat_map(|c| addresses(&c.root)).collect();
    json!({
        "id": p.id,
        "index": index + 1,
        "name": m.space_name(p, home),
        "named": !p.name.is_empty(),
        "folder": p.folder,
        "machine": p.machine,
        "branch": branch,
        "active": m.active.as_deref() == Some(&p.id),
        "status": m.rollup(&all),
        "tabs": tabs,
        "groups": p.group_ids().collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review_tab(tab: &str, origin: &str, review: &str) -> Tab {
        Tab::with_pane(tab, "", Node::block(format!("{tab}-pane"), Content::Mod {
            name: "plannotator-browser".into(),
            props: json!({ "origin": origin, "review": review }),
        }))
    }

    #[test]
    fn review_follows_each_origin_until_its_last_tab_closes() {
        let mut m = Model::default();
        m.add_space("s1", "", "", Tab::new("agent-a", "", "a", "t1"));
        m.add_tab("s1", Tab::new("agent-b", "", "b", "t2"));
        m.add_tab("s1", review_tab("review-a1", "t1", "r1"));
        m.add_tab("s1", review_tab("review-a2", "t1", "r2"));
        m.add_tab("s1", review_tab("review-b", "t2", "r3"));
        m.add_space("remote/s2", "", "", Tab::new("remote/agent", "", "remote/p", "remote/t1"));
        m.space_mut("remote/s2").unwrap().machine = Some("remote".into());
        m.add_tab("remote/s2", review_tab("remote/review", "t1", "r4"));
        m.add_tab("remote/s2", review_tab("remote/invalid", "other/t1", "r5"));
        m.add_tab("s1", review_tab("incomplete", "t3", ""));

        let expected = [("s1", "t1"), ("s1", "t2"), ("remote/s2", "remote/t1")];
        let origins = m.review_origins();
        assert_eq!(origins.len(), expected.len());
        for (space, address) in expected { assert!(origins.contains(&(space.into(), address.into()))); }

        m.space_mut("s1").unwrap().tabs.retain(|tab| tab.id != "review-a1");
        assert!(m.review_origins().contains(&("s1".into(), "t1".into())));
        m.space_mut("s1").unwrap().tabs.retain(|tab| tab.id != "review-a2");
        let origins = m.review_origins();
        assert!(!origins.contains(&("s1".into(), "t1".into())));
        assert!(origins.contains(&("s1".into(), "t2".into())));
        assert!(origins.contains(&("remote/s2".into(), "remote/t1".into())));
    }

    fn mod_pane(id: &str, name: &str, props: Value) -> Node {
        Node::block(id, Content::Mod { name: name.into(), props })
    }

    #[test]
    fn a_tab_records_the_agent_it_was_opened_for() {
        let mut m = Model::default();
        m.add_space("s1", "", "", Tab::new("agent", "", "a", "t1"));
        m.add_tab("s1", Tab::with_pane("vscode", "VS Code", mod_pane("v", "vscode", json!({ "uri": "file:///r", "origin": "t1" }))));
        m.add_tab("s1", Tab::with_pane("plain", "Notes", mod_pane("n", "markdown", json!({ "file": "/r/a.md" }))));
        m.add_tab("s1", Tab::with_pane("foreign", "Linear", mod_pane("l", "linear-browser", json!({ "origin": "vps/t1" }))));
        m.add_space("vps/s2", "", "", Tab::new("vps/agent", "", "vps/a", "vps/t1"));
        m.space_mut("vps/s2").unwrap().machine = Some("vps".into());
        m.add_tab("vps/s2", review_tab("vps/review", "t1", "r1"));
        m.add_tab("vps/s2", Tab::with_pane("vps/full", "", mod_pane("vps/f", "fork", json!({ "origin": "vps/t1" }))));
        m.add_tab("vps/s2", Tab::with_pane("vps/other", "", mod_pane("vps/o", "fork", json!({ "origin": "pc/t1" }))));

        let origins = |space: &str| {
            let space = m.space(space).unwrap();
            space.tabs.iter().map(|tab| tab_origin(space, tab)).collect::<Vec<_>>()
        };
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(origins("s1"), [None, some("t1"), None, None]);
        assert_eq!(origins("vps/s2"), [None, some("vps/t1"), some("vps/t1"), None]);
        let json = space_json(&m, m.space("vps/s2").unwrap(), 1, None, "/home/can");
        assert_eq!(json["tabs"][1]["origin"], "vps/t1");
        assert_eq!(json["tabs"][0]["origin"], Value::Null);
    }

    #[test]
    fn a_focused_mod_pane_belongs_to_its_origin_or_to_no_agent() {
        let mut m = Model::default();
        m.add_space("s1", "", "", Tab::new("agent-a", "", "a", "t1"));
        m.add_tab("s1", Tab::new("agent-b", "", "b", "t2"));
        m.add_tab("s1", review_tab("review", "t1", "r1"));
        m.add_tab("s1", Tab::with_pane("notes", "Notes", mod_pane("n", "markdown", json!({ "file": "/r/a.md" }))));
        m.add_tab("s1", Tab::with_pane("gone", "Gone", mod_pane("g", "markdown", json!({ "origin": "t9" }))));
        for a in ["t1", "t2"] { m.set_word(a, Some("idle".into()), None, true); }

        // A terminal pane decides by itself.
        m.select_tab("agent-b");
        assert_eq!(m.mod_pane_agent(), None);
        // A review is its origin's, not the first agent's.
        m.select_tab("review");
        assert_eq!(m.mod_pane_agent(), Some(Some("t1".to_owned())));
        // No origin, or one that is no agent: no agent.
        m.select_tab("notes");
        assert_eq!(m.mod_pane_agent(), Some(None));
        m.select_tab("gone");
        assert_eq!(m.mod_pane_agent(), Some(None));
    }

    #[test]
    fn folders_name_as_in_herdr_on_every_system() {
        assert_eq!(folder_name("/home/can", "/home/can"), "~");
        assert_eq!(folder_name("/home/can/", "/home/can"), "~");
        assert_eq!(folder_name("/Users/can/Projects/herdr", "/Users/can"), "herdr");
        assert_eq!(folder_name("/", "/home/can"), "/");
        assert_eq!(folder_name("", "/home/can"), "~");
        assert_eq!(folder_name(r"C:\Users\can\src\api", r"C:\Users\can"), "api");
        assert_eq!(folder_name(r"\\?\C:\Users\can\src\api\", r"C:\Users\can"), "api");
        assert_eq!(folder_name("C:/Users/can/src/web", r"C:\Users\can"), "web");
    }

    #[test]
    fn unnamed_spaces_follow_their_first_terminal_and_tabs_count() {
        let mut m = Model::default();
        m.add_space("p1", "", "/home/me", Tab::new("c1", "", "x1", "t1"));
        m.add_tab("p1", Tab::new("c2", "review", "x2", "t2"));
        m.add_tab("p1", Tab::new("c3", "", "x3", "t3"));
        let p = m.space("p1").unwrap().clone();
        assert_eq!(m.space_name(&p, "/home/me"), "~");
        m.pane_folders.insert("x1".into(), "/src/notes".into());
        assert_eq!(m.space_name(&p, "/home/me"), "notes");
        m.folder_info.insert("t1".into(), FolderInfo { top: "/src/herdr".into(), branch: Some("main".into()) });
        assert_eq!(m.space_name(&p, "/home/me"), "herdr");
        let names: Vec<String> = p.tabs.iter().map(|c| Model::tab_name(&p, c)).collect();
        assert_eq!(names.iter().map(String::as_str).collect::<Vec<_>>(), ["1", "review", "3"]);
        m.space_mut("p1").unwrap().name = "api".into();
        assert_eq!(m.space_name(m.space("p1").unwrap(), "/home/me"), "api");
    }

    #[test]
    fn alerts_follow_herdr() {
        let alert = Model::alert;
        assert_eq!(alert(Some("working"), Some("blocked"), true), Some(Alert::Blocked));
        assert_eq!(alert(Some("blocked"), Some("error"), false), None);
        assert_eq!(alert(Some("working"), Some("idle"), false), Some(Alert::Done));
        assert_eq!(alert(Some("blocked"), Some("done"), false), Some(Alert::Done));
        assert_eq!(alert(Some("working"), Some("idle"), true), None);
        assert_eq!(alert(None, Some("idle"), false), None);
        assert_eq!(alert(Some("working"), None, false), None);
    }

    #[test]
    fn notifications_follow_interaction_capability_and_ownership() {
        let m = model_with_one();
        let helper = |relation: &str, headless: bool, parent: bool| serde_json::json!({
            "parent": if parent { "t1" } else { "" },
            "labels": {"herdr.relation": relation, "herdr.helper-owner": "owner", "herdr.headless": if headless { "true" } else { "" }}
        });
        let cases = [
            ("user tab", "t1", serde_json::json!({}), true),
            ("user agent", "t1", serde_json::json!({}), true),
            ("conductor replica", "t1", helper("replica", false, false), true),
            ("replica of replica", "t1", helper("replica", false, false), true),
            ("manager", "t1", helper("subagent", false, false), true),
            ("manager replica", "t1", helper("replica", false, false), true),
            ("executor", "t1", helper("subagent", true, false), false),
            ("executor replica", "t1", helper("replica", true, false), false),
            ("executor subagent", "t1", helper("subagent", true, false), false),
            ("restored headless helper", "t1", helper("subagent", true, false), false),
            ("paneless replica", "popup", helper("replica", false, true), true),
            ("paneless headless helper", "popup", helper("replica", true, true), false),
            ("unrelated child", "t1", serde_json::json!({"parent":"t0"}), false),
            ("unowned terminal", "elsewhere", serde_json::json!({}), false),
        ];
        for (name, addr, record, expected) in cases {
            assert_eq!(m.notifies(addr, &record), expected, "{name}");
            assert_eq!(m.alert_for(addr, &record, Some("working"), Some("blocked"), false), expected.then_some(Alert::Blocked), "{name}");
            assert_eq!(m.alert_for(addr, &record, Some("working"), Some("done"), false), expected.then_some(Alert::Done), "{name}");
        }
    }

    #[test]
    fn tab_move_refuses_panes_and_containers_and_leaves_the_tabs_alone() {
        let mut m = Model::default();
        m.add_space("s1", "api", "/src", Tab::new("c1", "", "x1", "t1"));
        m.split("x1", crate::layout::Axis::Column, "x2", "t2");
        m.add_tab("s1", Tab::new("c2", "", "x3", "t3"));
        // The column split wraps x1 and x2 in a container of their own, inside the tab's root.
        let inner = &m.tab("c1").unwrap().root.children()[0];
        assert!(!inner.is_pane() && inner.id != "c1");
        let container = inner.id.clone();
        let tabs = |m: &Model| m.space("s1").unwrap().tabs.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        for id in ["x1", "x3", container.as_str(), "s1", "nope"] {
            assert!(!m.move_tab(id, 2), "{id}");
            assert_eq!(tabs(&m), ["c1", "c2"], "{id}");
        }
        assert!(m.move_tab("c2", 1));
        assert_eq!(tabs(&m), ["c2", "c1"]);
        assert!(m.move_tab("c2", 9));
        assert_eq!(tabs(&m), ["c1", "c2"]);
    }

    #[test]
    fn shift_tab_steps_over_the_shown_tabs_and_wraps() {
        let mut m = Model::default();
        m.add_space("s1", "api", "/src", Tab::new("c1", "", "x1", "t1"));
        for (c, x) in [("c2", "x2"), ("c3", "x3"), ("c4", "x4")] {
            m.add_tab("s1", Tab::new(c, "", x, "t"));
        }
        let tabs = |m: &Model| m.space("s1").unwrap().tabs.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        assert!(m.shift_tab("c2", 1));
        assert_eq!(tabs(&m), ["c1", "c3", "c2", "c4"]);
        assert!(m.shift_tab("c2", -1));
        assert_eq!(tabs(&m), ["c1", "c2", "c3", "c4"]);
        // Past either end: to the other end.
        assert!(m.shift_tab("c4", 1));
        assert_eq!(tabs(&m), ["c4", "c1", "c2", "c3"]);
        assert!(m.shift_tab("c4", -1));
        assert_eq!(tabs(&m), ["c1", "c2", "c3", "c4"]);
        // A settled tab isn't shown, so a step goes past it.
        m.space_mut("s1").unwrap().tabs[2].settled = Some(1);
        assert!(m.shift_tab("c2", 1));
        assert_eq!(tabs(&m), ["c1", "c3", "c4", "c2"]);
        assert!(m.shift_tab("c2", 0));
        assert_eq!(tabs(&m), ["c1", "c3", "c4", "c2"]);
        // Past the end with the settled one before it: to the front.
        assert!(m.shift_tab("c2", 1));
        assert_eq!(tabs(&m), ["c2", "c1", "c3", "c4"]);
        // The settled tab itself moves among the shown ones.
        assert!(m.shift_tab("c3", -1));
        assert_eq!(tabs(&m), ["c2", "c3", "c1", "c4"]);
        // More places than tabs wraps round; i64's ends don't overflow.
        assert!(m.shift_tab("c4", 7));
        assert_eq!(tabs(&m), ["c4", "c2", "c3", "c1"]);
        assert!(m.shift_tab("c4", i64::MAX));
        assert!(m.shift_tab("c4", i64::MIN));
        assert!(!m.shift_tab("x1", 1));
        assert!(!m.shift_tab("nope", 1));
    }

    fn model_with_one() -> Model {
        let mut m = Model::default();
        m.add_space("p1", "api", "/src/api", Tab::new("c1", "fix login", "x1", "t1"));
        m
    }

    #[test]
    fn unshown_spaces_and_unselected_tabs_keep_what_is_shown() {
        let mut m = Model::default();
        m.add_space_unshown("p1", "", "/a", Tab::new("c1", "", "x1", "t1"));
        assert_eq!(m.active.as_deref(), Some("p1"), "with nothing shown, the new space is");
        m.add_space_unshown("p2", "", "/b", Tab::new("c2", "", "x2", "t2"));
        assert_eq!(m.active.as_deref(), Some("p1"));
        assert_eq!(m.space("p2").unwrap().active.as_deref(), Some("c2"), "shown later, it opens on its tab");
        assert!(m.add_tab_unselected("p1", Tab::new("c3", "", "x3", "t3")));
        assert!(m.add_tab_unselected("p2", Tab::new("c4", "", "x4", "t4")));
        assert_eq!(m.active_tab().map(|c| c.id.as_str()), Some("c1"));
        assert_eq!(m.space("p2").unwrap().active.as_deref(), Some("c2"));
        assert!(m.add_tab_unselected("p1", Tab::new("c5", "", "x5", "t5")));
        let order: Vec<&str> = m.space("p1").unwrap().tabs.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(order, ["c1", "c3", "c5"], "at the end, in the order they came");
        assert_eq!(m.active_tab().map(|c| c.id.as_str()), Some("c1"));

        let mut stale = Model { active: Some("gone".into()), ..Model::default() };
        stale.add_space_unshown("p9", "", "/c", Tab::new("c9", "", "x9", "t9"));
        assert_eq!(stale.active.as_deref(), Some("p9"), "a stale id shows nothing, so the new space is shown");
    }

    #[test]
    fn an_unselected_tab_for_an_agent_joins_that_agents_tabs() {
        let mut m = Model::default();
        m.add_space("s1", "", "", Tab::new("agent", "", "a", "t1"));
        m.add_tab("s1", Tab::new("other", "", "b", "t2"));
        let app = |id: &str, props: Value| Tab::with_pane(id, "", mod_pane(&format!("{id}-pane"), "vscode", props));
        assert!(m.add_tab_unselected("s1", app("first", json!({ "origin": "t1" }))));
        assert!(m.add_tab_unselected("s1", app("second", json!({ "origin": "t1" }))));
        assert!(m.add_tab_unselected("s1", app("plain", json!({}))));
        let order: Vec<&str> = m.space("s1").unwrap().tabs.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(order, ["agent", "first", "second", "other", "plain"], "with the agent's tabs, in the order they came; others last");
        assert_eq!(m.space("s1").unwrap().active.as_deref(), Some("other"));
    }

    #[test]
    fn settling_the_shown_tab_hands_over_and_showing_it_brings_it_back() {
        let mut m = model_with_one();
        m.add_tab("p1", Tab::new("c2", "docs", "x2", "t2"));
        m.select_tab("c1");
        assert!(m.settle("c1", 5));
        assert_eq!(m.active_tab().map(|c| c.id.as_str()), Some("c2"));
        assert_eq!(m.tab("c1").unwrap().settled, Some(5));
        // The last unsettled one stays shown, settled.
        assert!(m.settle("c2", 6));
        assert_eq!(m.active_tab().map(|c| c.id.as_str()), Some("c2"));
        m.select_tab("c1");
        assert_eq!(m.tab("c1").unwrap().settled, None);
    }

    #[test]
    fn closing_the_last_pane_closes_tab_then_space_and_remembers_it() {
        let mut m = model_with_one();
        m.add_tab("p1", Tab::new("c2", "docs", "x2", "t2"));
        m.add_space("p2", "web", "/src/web", Tab::new("c3", "deploy", "x3", "t3"));
        assert_eq!(m.active.as_deref(), Some("p2"));
        assert_eq!(m.remove_pane("x3"), (true, true));
        assert_eq!(m.active.as_deref(), Some("p1"));
        assert_eq!(m.recent, [Recent { name: "web".into(), folder: "/src/web".into() }]);
        // A tab closes with its last pane; the space stays while it has another.
        assert_eq!(m.remove_pane("x2"), (true, false));
        assert_eq!(m.active_tab().map(|c| c.id.as_str()), Some("c1"));
        // Opening it again takes it off the recent list.
        m.add_space("p4", "web", "/src/web", Tab::new("c4", "x", "x4", "t4"));
        assert!(m.recent.is_empty());
    }

    #[test]
    fn a_mod_is_a_pane_beside_terminals() {
        let mut m = model_with_one();
        let viewer = Node::block("x2", Content::Mod { name: "markdown".into(), props: json!({ "file": "README.md" }) });
        assert!(m.split_with("x1", Axis::Row, viewer));
        let c = m.tab("c1").unwrap();
        assert_eq!(c.root.panes().len(), 2);
        assert_eq!(c.focused.as_deref(), Some("x2"));
        // It has no terminal: nothing to restart or kill, and the tab survives
        // its terminal pane closing.
        assert_eq!(m.address_of("x2"), None);
        assert_eq!(m.remove_pane("x1"), (false, false));
        assert_eq!(m.tab("c1").unwrap().root.panes().len(), 1);
    }

    #[test]
    fn pane_moves_preserve_terminals_and_focus_for_swap_and_every_edge() {
        use crate::layout::Edge;
        for edge in [None, Some(Edge::Left), Some(Edge::Right), Some(Edge::Top), Some(Edge::Bottom)] {
            let mut m = model_with_one();
            m.split("x1", Axis::Row, "x2", "t2");
            m.split("x2", Axis::Column, "x3", "t3");
            assert!(m.move_pane("x1", "x3", edge));
            assert_eq!(m.focused_pane().as_deref(), Some("x1"));
            for (pane, address) in [("x1", "t1"), ("x2", "t2"), ("x3", "t3")] {
                assert_eq!(m.address_of(pane).as_deref(), Some(address));
            }
            let root = &m.active_tab().unwrap().root;
            assert_eq!(root.panes().len(), 3);
            if let Some(edge) = edge {
                let parent = root.parent_of("x1").unwrap();
                let expected_axis = if matches!(edge, Edge::Left | Edge::Right) { Axis::Row } else { Axis::Column };
                assert_eq!(parent.axis(), Some(expected_axis));
                let ids: Vec<_> = parent.children().iter().map(|n| n.id.as_str()).collect();
                let source = ids.iter().position(|id| *id == "x1").unwrap();
                let target = ids.iter().position(|id| *id == "x3").unwrap();
                assert_eq!(source < target, matches!(edge, Edge::Left | Edge::Top));
                assert_eq!(source.abs_diff(target), 1);
            }
        }
    }

    #[test]
    fn cross_axis_pane_moves_split_equally_not_with_the_old_slot_size() {
        use crate::layout::{Edge, Size};
        for old_size in [Some(Size::Weight { weight: 0.5 }), Some(Size::Px { px: 200. })] {
            let mut m = model_with_one();
            m.split("x1", Axis::Row, "x2", "t2");
            m.tab_of_mut("x2").unwrap().root.find_mut("x2").unwrap().size = old_size;
            assert!(m.move_pane("x2", "x1", Some(Edge::Bottom)));
            let parent = m.active_tab().unwrap().root.parent_of("x2").unwrap();
            assert_eq!(parent.children()[0].size, None);
            assert_eq!(parent.children()[1].size, None);
        }
    }

    #[test]
    fn invalid_pane_moves_leave_the_model_alone() {
        let mut m = model_with_one();
        m.add_tab("p1", Tab::new("c2", "docs", "x2", "t2"));
        let before = format!("{:?}", m.spaces);
        for (source, target) in [("x1", "x1"), ("x1", "missing"), ("missing", "x1"), ("x1", "x2"), ("c1", "x1")] {
            assert!(!m.move_pane(source, target, None));
            assert_eq!(format!("{:?}", m.spaces), before);
        }
    }

    #[test]
    fn new_tabs_go_after_the_selected_one() {
        let mut m = model_with_one();
        m.add_tab("p1", Tab::new("c2", "b", "x2", "t2"));
        m.select_tab("c1");
        m.add_tab("p1", Tab::new("c3", "c", "x3", "t3"));
        let order: Vec<&str> = m.spaces[0].tabs.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(order, ["c1", "c3", "c2"]);
        assert_eq!(m.active_tab().map(|c| c.id.as_str()), Some("c3"));
    }

    #[test]
    fn a_tab_opened_for_an_agent_goes_after_that_agents_tabs() {
        let ids = |m: &Model, space: &str| m.space(space).unwrap().tabs.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        let mut m = Model::default();
        m.add_space("s1", "", "", Tab::new("a1", "", "x1", "t1"));
        m.add_tab("s1", Tab::new("a2", "", "x2", "t2"));
        m.add_tab("s1", Tab::new("a3", "", "x3", "t3"));
        m.add_tab("s1", Tab::new("a4", "", "x4", "t4"));
        m.select_tab("a1");

        m.add_tab("s1", review_tab("r1", "t3", "1"));
        assert_eq!(ids(&m, "s1"), ["a1", "a2", "a3", "r1", "a4"]);
        assert_eq!(m.active_tab().map(|c| c.id.as_str()), Some("r1"));
        m.add_tab("s1", review_tab("r2", "t3", "2"));
        m.add_tab("s1", review_tab("r3", "t1", "3"));
        assert_eq!(ids(&m, "s1"), ["a1", "r3", "a2", "a3", "r1", "r2", "a4"]);

        // No origin, or an origin without a tab in the space: after the selected tab.
        m.select_tab("a2");
        m.add_tab("s1", Tab::with_pane("n1", "", mod_pane("n1", "markdown", json!({ "file": "/r/a.md" }))));
        m.add_tab("s1", review_tab("r4", "t9", "4"));
        assert_eq!(ids(&m, "s1"), ["a1", "r3", "a2", "n1", "r4", "a3", "r1", "r2", "a4"]);
    }

    fn three_panes_and_another_tab() -> Model {
        let mut m = model_with_one();
        m.split("x1", Axis::Row, "x2", "t2");
        m.split("x2", Axis::Row, "x3", "t3");
        m.add_tab("p1", Tab::new("c2", "docs", "x4", "t4"));
        m.select_tab("c1");
        m.focus_pane("x1");
        m
    }

    fn pane_order(m: &Model, tab: &str) -> Vec<String> {
        m.tab(tab).unwrap().root.panes().iter().map(|n| n.id.clone()).collect()
    }

    #[test]
    fn swapping_panes_by_id_trades_places_and_keeps_focus_on_the_same_id() {
        let mut m = three_panes_and_another_tab();
        assert_eq!(m.swap_panes("x1", "x3"), Ok(()));
        assert_eq!(pane_order(&m, "c1"), ["x3", "x2", "x1"]);
        assert_eq!(m.focused_pane().as_deref(), Some("x1"));
        assert_eq!(m.address_of("x1").as_deref(), Some("t1"));
        assert_eq!(m.swap_panes("x2", "x3"), Ok(()));
        assert_eq!(pane_order(&m, "c1"), ["x2", "x3", "x1"]);
        assert_eq!(m.focused_pane().as_deref(), Some("x1"));
    }

    #[test]
    fn swapping_panes_by_id_refuses_each_bad_pair_without_changes() {
        let mut m = three_panes_and_another_tab();
        let cases = [
            ("nope", "x2", "no pane \"nope\""),
            ("x1", "nope", "no target pane \"nope\""),
            ("x1", "x1", "pane.swap target is the pane itself"),
            ("x1", "x4", "pane.swap target \"x4\" is in another tab"),
        ];
        for (pane, target, error) in cases {
            assert_eq!(m.swap_panes(pane, target), Err(error.to_owned()), "{pane} {target}");
            assert_eq!(pane_order(&m, "c1"), ["x1", "x2", "x3"], "{pane} {target}");
            assert_eq!(pane_order(&m, "c2"), ["x4"], "{pane} {target}");
            assert_eq!(m.focused_pane().as_deref(), Some("x1"), "{pane} {target}");
        }
    }

    #[test]
    fn swapping_refuses_a_container_as_pane_or_target() {
        let mut m = three_panes_and_another_tab();
        let container = m.tab("c1").unwrap().root.id.clone();
        assert_eq!(m.swap_panes(&container, "x1"), Err(format!("no pane {container:?}")));
        assert_eq!(m.swap_panes("x1", &container), Err(format!("no target pane {container:?}")));
        assert_eq!(pane_order(&m, "c1"), ["x1", "x2", "x3"]);
    }

    #[test]
    fn splits_focus_the_new_pane_and_closing_it_moves_focus() {
        let mut m = model_with_one();
        assert!(m.split("x1", Axis::Row, "x9", "t9"));
        assert_eq!(m.focused_pane().as_deref(), Some("x9"));
        assert_eq!(m.remove_pane("x9"), (false, false));
        assert_eq!(m.focused_pane().as_deref(), Some("x1"));
        // The arrangement keeps the tab's id with one pane left.
        assert_eq!(m.active_tab().unwrap().root.id, "c1");
    }

    #[test]
    fn closing_the_focused_pane_goes_back_to_the_one_before() {
        let mut m = model_with_one();
        m.split("x1", Axis::Row, "x2", "t2");
        m.split("x2", Axis::Row, "x3", "t3");
        // From x2 to x3; closing x3 lands on x2, not on the first pane.
        m.remove_pane("x3");
        assert_eq!(m.focused_pane().as_deref(), Some("x2"));
        // Clicked around: x1, then x2; close x2 and it's x1.
        m.split("x2", Axis::Row, "x4", "t4");
        m.focus_pane("x1");
        m.focus_pane("x4");
        m.remove_pane("x4");
        assert_eq!(m.focused_pane().as_deref(), Some("x1"));
        // The one before is gone too: the next one back that's still there.
        m.split("x2", Axis::Row, "x5", "t5");
        m.focus_pane("x2");
        m.remove_pane("x5");
        m.remove_pane("x2");
        assert_eq!(m.focused_pane().as_deref(), Some("x1"));
    }

    #[test]
    fn finishes_you_did_not_watch_are_done_until_seen() {
        let mut m = model_with_one();
        m.set_word("t1", Some("working".into()), Some("claude".into()), false);
        assert_eq!(m.status("t1"), Some("working"));
        m.set_word("t1", Some("idle".into()), None, false);
        assert_eq!(m.status("t1"), Some("done"));
        assert_eq!(m.rollup(&m.all_addresses()), Some("done"));
        m.mark_seen(&["t1".into()]);
        assert_eq!(m.status("t1"), Some("idle"));
        // Watching it finish: straight to idle.
        m.set_word("t1", Some("working".into()), None, true);
        m.set_word("t1", Some("done".into()), None, true);
        assert_eq!(m.status("t1"), Some("idle"));
        m.set_word("t1", Some("blocked".into()), None, true);
        assert_eq!(m.rollup(&m.all_addresses()), Some("blocked"));
    }

    #[test]
    fn a_shared_seen_turn_decides_over_this_screen() {
        let mut m = model_with_one();
        m.set_word("t1", Some("working".into()), None, true);
        m.set_word("t1", Some("idle".into()), None, true);
        assert_eq!(m.status("t1"), Some("idle"));
        // Another client hasn't seen turn 3 (marked unread): done, though we watched.
        assert!(m.set_turn("t1", 3, Some(2)));
        assert_eq!(m.status("t1"), Some("done"));
        assert!(!m.set_turn("t1", 3, Some(2)));
        // Seen elsewhere: idle, though we didn't watch.
        m.set_word("t1", Some("working".into()), None, false);
        m.set_word("t1", Some("idle".into()), None, false);
        m.set_turn("t1", 4, Some(4));
        assert_eq!(m.status("t1"), Some("idle"));
        // Needing you or working beats seen.
        m.set_word("t1", Some("blocked".into()), None, false);
        assert_eq!(m.status("t1"), Some("blocked"));
        // No label: this screen's own rule.
        m.set_word("t1", Some("idle".into()), None, false);
        m.set_turn("t1", 5, None);
        assert_eq!(m.status("t1"), Some("done"));
    }

    #[test]
    fn focusing_another_pane_in_a_zoomed_tab_moves_the_zoom() {
        let mut m = model_with_one();
        assert!(m.split("x1", Axis::Row, "x2", "t2"));
        m.tab_mut("c1").unwrap().zoomed = Some("x2".into());
        assert!(m.focus_pane("x1"));
        assert_eq!(m.tab("c1").unwrap().zoomed.as_deref(), Some("x1"));
        // A tab nobody zoomed stays unzoomed when focus moves.
        m.tab_mut("c1").unwrap().zoomed = None;
        assert!(m.focus_pane("x2"));
        assert_eq!(m.tab("c1").unwrap().zoomed, None);
    }

    #[test]
    fn zooming_a_pane_focuses_it() {
        let mut m = model_with_one();
        // A tab with one pane doesn't zoom.
        assert!(!m.toggle_zoom("x1"));
        assert!(m.split("x1", Axis::Row, "x2", "t2"));
        assert!(m.focus_pane("x2"));
        // Zooming the other pane (its header's button) shows it and gives it the keyboard.
        assert!(m.toggle_zoom("x1"));
        assert_eq!(m.tab("c1").unwrap().zoomed.as_deref(), Some("x1"));
        assert_eq!(m.focused_pane().as_deref(), Some("x1"));
        assert_eq!(m.tab("c1").unwrap().before, ["x2"]);
        // Unzooming leaves focus where it is.
        assert!(!m.toggle_zoom("x1"));
        assert_eq!(m.tab("c1").unwrap().zoomed, None);
        assert_eq!(m.focused_pane().as_deref(), Some("x1"));
    }

    #[test]
    fn a_tab_left_with_one_pane_is_not_zoomed() {
        let mut m = model_with_one();
        m.split("x1", Axis::Row, "x2", "t2");
        m.split("x2", Axis::Row, "x3", "t3");
        // A hidden pane closes (its program exits): two are left, x1 stays zoomed.
        assert!(m.toggle_zoom("x1"));
        m.remove_pane("x3");
        assert_eq!(m.tab("c1").unwrap().zoomed.as_deref(), Some("x1"));
        // The last hidden pane closes: x1 is the tab's only pane, with nothing to unzoom to.
        m.remove_pane("x2");
        assert_eq!(m.tab("c1").unwrap().zoomed, None);
    }

    #[test]
    fn focus_follows_panes_across_tabs_and_spaces() {
        let mut m = model_with_one();
        m.add_tab("p1", Tab::new("c2", "b", "x2", "t2"));
        assert_eq!(m.focused_pane().as_deref(), Some("x2"));
        m.add_space("p2", "web", "/w", Tab::new("c3", "c", "x3", "t3"));
        assert!(m.focus_pane("x1"));
        assert_eq!(m.active.as_deref(), Some("p1"));
        assert_eq!(m.focused_pane().as_deref(), Some("x1"));
        assert_eq!(m.active_tab().map(|c| addresses(c.shown())).unwrap_or_default(), ["t1"]);
    }
}
