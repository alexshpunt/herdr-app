//! Element lookup for the test surface (LPT-2304, `docs/test-surface.md`): the
//! last drawn accessibility tree, found by id, label or role, with bounds in the
//! pixels of a `herdr-app shot` frame.
//!
//! Mods and the App give their controls an accessibility id (`accessibility_id`),
//! a role and a label; GPUI writes them with the element's bounds into the tree it
//! builds each frame. The gate (`HERDR_TEST_INPUT=1`) makes every frame build it,
//! as if a screen reader were connected (`vendor/PATCHES.md`, G15). This module
//! only reads that tree; it needs no window, so its rules are unit-tested.

use gpui::A11yNodeInfo;
use serde_json::{Value, json};

/// How many matches a lookup lists at most.
pub const MAX_MATCHES: usize = 200;

/// What a lookup asks for. At least one of the four fields is set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selector {
    /// The accessibility id the author gave the element, exactly.
    pub id: Option<String>,
    /// The element's label, exactly.
    pub label: Option<String>,
    /// A text the label, value, description or tooltip contains.
    pub contains: Option<String>,
    /// The role in snake_case (`button`, `radio_button`, `tab`, `switch`).
    pub role: Option<String>,
    /// Which match to take when several fit (0 is the first, in tree order).
    pub nth: Option<usize>,
}

impl Selector {
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(id) = &self.id {
            parts.push(format!("id {id:?}"));
        }
        if let Some(label) = &self.label {
            parts.push(format!("label {label:?}"));
        }
        if let Some(text) = &self.contains {
            parts.push(format!("text containing {text:?}"));
        }
        if let Some(role) = &self.role {
            parts.push(format!("role {role}"));
        }
        parts.join(", ")
    }
}

/// `RadioButton` → `radio_button`.
pub fn snake_role(role: &str) -> String {
    let mut out = String::with_capacity(role.len() + 4);
    for (i, ch) in role.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn has_area(node: &A11yNodeInfo) -> bool {
    node.bounds.is_some_and(|[x0, y0, x1, y1]| x1 > x0 && y1 > y0)
}

/// Whether a node fits a selector. A node without a drawn area never does: it is
/// not on screen, so there is nothing to click or to compare with a shot.
pub fn matches(node: &A11yNodeInfo, selector: &Selector) -> bool {
    if !has_area(node) {
        return false;
    }
    if let Some(id) = &selector.id
        && node.author_id.as_deref() != Some(id.as_str())
    {
        return false;
    }
    if let Some(label) = &selector.label
        && node.label.as_deref() != Some(label.as_str())
    {
        return false;
    }
    if let Some(text) = &selector.contains {
        let found = [&node.label, &node.value, &node.description, &node.tooltip]
            .into_iter()
            .flatten()
            .any(|field| field.contains(text.as_str()));
        if !found {
            return false;
        }
    }
    if let Some(role) = &selector.role
        && snake_role(&node.role) != *role
    {
        return false;
    }
    true
}

/// The nodes a selector fits, in tree order.
pub fn find<'a>(nodes: &'a [A11yNodeInfo], selector: &Selector) -> Vec<&'a A11yNodeInfo> {
    nodes.iter().filter(|node| matches(node, selector)).collect()
}

/// The one node a selector names: the `nth` match, or the only one.
pub fn pick<'a>(nodes: &'a [A11yNodeInfo], selector: &Selector) -> Result<&'a A11yNodeInfo, String> {
    let found = find(nodes, selector);
    match (selector.nth, found.len()) {
        (_, 0) => Err(format!("no element with {} is on screen", selector.describe())),
        (Some(n), count) if n < count => Ok(found[n]),
        (Some(n), count) => Err(format!(
            "nth {n} is out of range: {count} elements with {} are on screen",
            selector.describe()
        )),
        (None, 1) => Ok(found[0]),
        (None, count) => Err(format!(
            "{count} elements with {} are on screen; narrow the selector or pass nth (0 to {})",
            selector.describe(),
            count - 1
        )),
    }
}

fn round1(n: f64) -> f64 {
    (n * 10.0).round() / 10.0
}

/// A node as the test commands report it. `bounds` and `center` are in pixels of
/// the client area, the grid of a shot and of `ui.pointer`.
pub fn node_json(node: &A11yNodeInfo, parent: Option<u64>) -> Value {
    let mut out = serde_json::Map::new();
    out.insert("node".into(), json!(node.id));
    if let Some(parent) = parent {
        out.insert("parent".into(), json!(parent));
    }
    if let Some(id) = &node.author_id {
        out.insert("id".into(), json!(id));
    }
    out.insert("role".into(), json!(snake_role(&node.role)));
    for (key, value) in [
        ("label", &node.label),
        ("value", &node.value),
        ("description", &node.description),
        ("tooltip", &node.tooltip),
        ("toggled", &node.toggled),
    ] {
        if let Some(value) = value {
            out.insert(key.into(), json!(value));
        }
    }
    if let Some([x0, y0, x1, y1]) = node.bounds {
        out.insert(
            "bounds".into(),
            json!({ "x": round1(x0), "y": round1(y0), "width": round1(x1 - x0), "height": round1(y1 - y0) }),
        );
        out.insert("center".into(), json!({ "x": round1((x0 + x1) / 2.0), "y": round1((y0 + y1) / 2.0) }));
    }
    for (key, value) in [("selected", node.selected), ("expanded", node.expanded)] {
        if let Some(value) = value {
            out.insert(key.into(), json!(value));
        }
    }
    if node.disabled {
        out.insert("disabled".into(), json!(true));
    }
    if node.focused {
        out.insert("focused".into(), json!(true));
    }
    Value::Object(out)
}

/// Every node with a drawn area, in tree order, each with its parent's node id.
pub fn tree_json(nodes: &[A11yNodeInfo], role: Option<&str>) -> Vec<Value> {
    let mut parent_of = std::collections::HashMap::new();
    for node in nodes {
        for child in &node.children {
            parent_of.insert(*child, node.id);
        }
    }
    nodes
        .iter()
        .filter(|node| has_area(node) && role.is_none_or(|r| snake_role(&node.role) == r))
        .map(|node| node_json(node, parent_of.get(&node.id).copied()))
        .collect()
}

/// The point a click on a node lands on: its center.
pub fn center(node: &A11yNodeInfo) -> Option<(f64, f64)> {
    let [x0, y0, x1, y1] = node.bounds?;
    Some(((x0 + x1) / 2.0, (y0 + y1) / 2.0))
}

/// Reject a center that the window or an ancestor's content mask clips.
pub fn visible_center(node: &A11yNodeInfo, client: (u32, u32)) -> Result<(f64, f64), String> {
    let bounds = node.bounds.ok_or("the element has no bounds")?;
    let (x, y) = center(node).ok_or("the element has no bounds")?;
    let clip = node.clip.unwrap_or([0.0, 0.0, client.0 as f64, client.1 as f64]);
    let clip = [clip[0].max(0.0), clip[1].max(0.0), clip[2].min(client.0 as f64), clip[3].min(client.1 as f64)];
    if x < clip[0] || x >= clip[2] || y < clip[1] || y >= clip[3] {
        return Err(format!("node is outside the visible viewport; scroll it into view first (bounds: {bounds:?}, clip rect: {clip:?})"));
    }
    Ok((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: u64, author: Option<&str>, role: &str, label: Option<&str>, bounds: Option<[f64; 4]>) -> A11yNodeInfo {
        A11yNodeInfo {
            id,
            author_id: author.map(str::to_owned),
            role: role.to_owned(),
            label: label.map(str::to_owned),
            bounds,
            ..Default::default()
        }
    }

    fn sample() -> Vec<A11yNodeInfo> {
        vec![
            A11yNodeInfo { children: vec![2, 3, 4, 5], ..node(1, None, "Pane", None, Some([0.0, 0.0, 800.0, 600.0])) },
            node(2, Some("sidebar.view.collection"), "RadioButton", Some("Collection"), Some([10.0, 20.0, 50.0, 60.0])),
            node(3, Some("sidebar.view.hierarchy"), "RadioButton", Some("Hierarchy"), Some([50.0, 20.0, 90.0, 60.0])),
            node(4, None, "Button", Some("Close"), Some([700.0, 10.0, 720.0, 30.0])),
            node(5, None, "Button", Some("Close"), Some([700.0, 40.0, 720.0, 60.0])),
            node(6, Some("offscreen"), "Button", Some("Hidden"), None),
        ]
    }

    #[test]
    fn roles_are_snake_case_like_the_mod_api_spells_them() {
        assert_eq!(snake_role("RadioButton"), "radio_button");
        assert_eq!(snake_role("Button"), "button");
        assert_eq!(snake_role("ListBoxOption"), "list_box_option");
    }

    #[test]
    fn a_selector_fits_by_id_label_text_and_role_together() {
        let nodes = sample();
        let by = |s: Selector| find(&nodes, &s).iter().map(|n| n.id).collect::<Vec<_>>();
        assert_eq!(by(Selector { id: Some("sidebar.view.hierarchy".into()), ..Default::default() }), [3]);
        assert_eq!(by(Selector { label: Some("Close".into()), ..Default::default() }), [4, 5]);
        assert_eq!(by(Selector { role: Some("radio_button".into()), ..Default::default() }), [2, 3]);
        assert_eq!(by(Selector { contains: Some("ollect".into()), ..Default::default() }), [2]);
        assert_eq!(by(Selector { label: Some("Close".into()), role: Some("radio_button".into()), ..Default::default() }), Vec::<u64>::new());
    }

    #[test]
    fn a_node_without_a_drawn_area_is_never_found() {
        let nodes = sample();
        assert!(find(&nodes, &Selector { id: Some("offscreen".into()), ..Default::default() }).is_empty());
        let mut flat = node(7, Some("flat"), "Button", Some("Flat"), Some([5.0, 5.0, 5.0, 40.0]));
        assert!(!matches(&flat, &Selector { id: Some("flat".into()), ..Default::default() }));
        flat.bounds = Some([5.0, 5.0, 25.0, 40.0]);
        assert!(matches(&flat, &Selector { id: Some("flat".into()), ..Default::default() }));
    }

    #[test]
    fn pick_wants_exactly_one_unless_told_which() {
        let nodes = sample();
        let close = Selector { label: Some("Close".into()), ..Default::default() };
        let error = pick(&nodes, &close).unwrap_err();
        assert!(error.contains("2 elements") && error.contains("nth"), "{error}");
        assert_eq!(pick(&nodes, &Selector { nth: Some(1), ..close.clone() }).unwrap().id, 5);
        assert!(pick(&nodes, &Selector { nth: Some(2), ..close }).unwrap_err().contains("out of range"));
        let none = pick(&nodes, &Selector { id: Some("nope".into()), ..Default::default() }).unwrap_err();
        assert!(none.contains("no element") && none.contains("\"nope\""), "{none}");
    }

    #[test]
    fn a_node_reports_bounds_and_center_in_shot_pixels() {
        let nodes = sample();
        let value = node_json(&nodes[1], Some(1));
        assert_eq!(value["id"], "sidebar.view.collection");
        assert_eq!(value["role"], "radio_button");
        assert_eq!(value["bounds"], json!({ "x": 10.0, "y": 20.0, "width": 40.0, "height": 40.0 }));
        assert_eq!(value["center"], json!({ "x": 30.0, "y": 40.0 }));
        assert_eq!(value["parent"], 1);
        assert_eq!(center(&nodes[1]), Some((30.0, 40.0)));
    }

    #[test]
    fn actions_refuse_a_center_clipped_by_the_viewport_or_window() {
        let mut item = node(1, Some("item"), "Button", None, Some([10.0, 110.0, 50.0, 130.0]));
        item.clip = Some([0.0, 0.0, 100.0, 100.0]);
        let error = visible_center(&item, (200, 200)).unwrap_err();
        assert!(error.contains("scroll it into view") && error.contains("bounds") && error.contains("clip rect"));
        item.clip = Some([0.0, 0.0, 200.0, 200.0]);
        assert!(visible_center(&item, (200, 100)).is_err());
        assert_eq!(visible_center(&item, (200, 200)).unwrap(), (30.0, 120.0));
        item.bounds = Some([10.0, 90.0, 50.0, 130.0]);
        assert!(visible_center(&item, (200, 100)).is_err());
    }

    #[test]
    fn the_tree_lists_drawn_nodes_with_their_parents() {
        let nodes = sample();
        let all = tree_json(&nodes, None);
        assert_eq!(all.len(), 5);
        assert_eq!(all[1]["parent"], 1);
        assert!(all[0].get("parent").is_none());
        let buttons = tree_json(&nodes, Some("button"));
        assert_eq!(buttons.len(), 2);
    }
}
