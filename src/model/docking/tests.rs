use super::*;
use crate::mirror::{Document, View};

fn fixture() -> Model {
    let mut model = Model::default();
    model.add_space("s", "Space", ".", Tab::new("agent", "Agent", "a", "t1"));
    model.add_tab(
        "s",
        Tab::with_pane(
            "page",
            "Page",
            Node::block(
                "b",
                Content::Mod {
                    name: "project-web".into(),
                    props: json!({"app": "github", "origin": "t1", "project": {"folder": "repo"}}),
                },
            ),
        ),
    );
    model.add_tab("s", Tab::new("shell", "Shell", "c", "t2"));
    for address in ["t1", "t2"] {
        model.set_word(address, Some("idle".into()), None, true);
    }
    model.select_tab("agent");
    model
}

fn tab_ids(model: &Model) -> Vec<&str> {
    model
        .active_space()
        .unwrap()
        .tabs
        .iter()
        .map(|t| t.id.as_str())
        .collect()
}

#[test]
fn a_tab_docks_at_each_edge_without_losing_its_content() {
    for (edge, axis, order) in [
        (Edge::Left, Axis::Row, ["b", "a"]),
        (Edge::Right, Axis::Row, ["a", "b"]),
        (Edge::Top, Axis::Column, ["b", "a"]),
        (Edge::Bottom, Axis::Column, ["a", "b"]),
    ] {
        let mut model = fixture();
        assert!(model.dock_tab("s", "page", "agent", "a", edge));
        assert_eq!(tab_ids(&model), ["agent", "shell"]);
        let tab = model.active_tab().unwrap();
        assert_eq!(tab.id, "agent");
        assert_eq!(tab.root.parent_of("b").unwrap().axis(), Some(axis));
        assert_eq!(
            tab.root
                .panes()
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            order
        );
        assert_eq!(tab.focused.as_deref(), Some("b"));
        assert_eq!(tab.before, ["a"]);
        assert_eq!(tab.root.find("b").unwrap().title.as_deref(), Some("Page"));
    }
}

#[test]
fn a_split_tab_docks_as_a_group_and_a_pane_leaves_at_the_strip_marker() {
    let mut model = fixture();
    assert_eq!(tab_ids(&model), ["agent", "page", "shell"]);
    assert_eq!(model.tabs_closing_with(&["t1".into()]), ["page"]);
    assert!(model.dock_tab("s", "page", "agent", "a", Edge::Right));
    let group = serde_json::to_value(&model.active_tab().unwrap().root).unwrap();
    model.select_tab("shell");
    assert!(model.dock_tab("s", "agent", "shell", "c", Edge::Bottom));
    assert_eq!(tab_ids(&model), ["shell"]);
    let tab = model.active_tab().unwrap();
    assert_eq!(
        serde_json::to_value(tab.root.find("agent").unwrap()).unwrap(),
        group
    );
    assert_eq!(tab.focused.as_deref(), Some("b"));
    assert_eq!(tab.before, ["c", "a"]);
    assert_eq!(tab_origin(model.active_space().unwrap(), tab), None);
    assert_eq!(model.mod_pane_origin("b").as_deref(), Some("t1"));
    assert_eq!(model.owner_of("b").as_deref(), Some("t1"));
    assert_eq!(
        model.tabs_closing_with(&["t1".into()]),
        Vec::<String>::new()
    );

    model.add_tab("s", Tab::new("last", "Last", "d", "t3"));
    model.select_tab("shell");
    assert!(model.detach_pane(
        "s",
        "shell",
        "b",
        &TabInsertion {
            anchor: "last".into(),
            after: false
        }
    ));
    assert_eq!(tab_ids(&model).len(), 3);
    let extracted = model.active_tab().unwrap();
    assert_eq!(tab_ids(&model), ["shell", extracted.id.as_str(), "last"]);
    assert_eq!(extracted.name, "Page");
    assert_eq!(extracted.focused.as_deref(), Some("b"));
    assert_eq!(
        tab_origin(model.active_space().unwrap(), extracted).as_deref(),
        Some("t1")
    );
    assert_eq!(
        model.tabs_closing_with(&["t1".into()]),
        [extracted.id.as_str()]
    );
    let shell = model.tab("shell").unwrap();
    assert_eq!(shell.focused.as_deref(), Some("a"));
    assert_eq!(shell.before, ["c"]);
    assert_eq!(
        shell
            .root
            .panes()
            .iter()
            .map(|p| p.id.as_str())
            .collect::<Vec<_>>(),
        ["c", "a"]
    );
    assert_eq!(addresses(&shell.root), ["t2", "t1"]);

    let data = serde_json::to_vec(&Document::capture(&model, None)).unwrap();
    let mut reopened = Model::default();
    serde_json::from_slice::<Document>(&data)
        .unwrap()
        .replace(&mut reopened, None);
    View::capture(&model).apply(&mut reopened);
    assert_eq!(tab_ids(&reopened), tab_ids(&model));
    assert_eq!(reopened.focused_pane(), model.focused_pane());
    assert_eq!(reopened.address_of("a"), model.address_of("a"));
    assert_eq!(
        serde_json::to_value(&reopened.active_tab().unwrap().root).unwrap(),
        serde_json::to_value(&extracted.root).unwrap()
    );
}

#[test]
fn detached_panes_keep_single_tab_names_or_explicit_pane_titles() {
    for (pane_titles, expected_names) in [
        ([None, None], ["Page", "Shell"]),
        (
            [Some("Named browser pane"), Some("Named shell pane")],
            ["Named browser pane", "Named shell pane"],
        ),
    ] {
        let mut model = fixture();
        for (tab, pane, title) in [
            ("page", "b", pane_titles[0]),
            ("shell", "c", pane_titles[1]),
        ] {
            model
                .tab_mut(tab)
                .unwrap()
                .root
                .find_mut(pane)
                .unwrap()
                .title = title.map(str::to_owned);
        }
        model.select_tab("page");
        assert!(model.dock_tab("s", "shell", "page", "b", Edge::Left));
        for (pane, expected) in [("b", expected_names[0]), ("c", expected_names[1])] {
            assert_eq!(
                model
                    .active_tab()
                    .unwrap()
                    .root
                    .find(pane)
                    .unwrap()
                    .title
                    .as_deref(),
                Some(expected)
            );
        }

        // The compound tab's internal titles must survive when it docks as a group.
        model.select_tab("agent");
        assert!(model.dock_tab("s", "page", "agent", "a", Edge::Right));
        for (pane, expected) in [
            ("b", expected_names[0]),
            ("c", expected_names[1]),
            ("a", "Agent"),
        ] {
            assert_eq!(
                model
                    .active_tab()
                    .unwrap()
                    .root
                    .find(pane)
                    .unwrap()
                    .title
                    .as_deref(),
                Some(expected)
            );
        }
        for (pane, expected) in [("b", expected_names[0]), ("c", expected_names[1])] {
            model.select_tab("agent");
            assert!(model.detach_pane(
                "s",
                "agent",
                pane,
                &TabInsertion {
                    anchor: "agent".into(),
                    after: true
                }
            ));
            assert_eq!(model.active_tab().unwrap().name, expected);
        }
        assert_eq!(model.address_of("a").as_deref(), Some("t1"));
        assert_eq!(model.address_of("c").as_deref(), Some("t2"));
    }
}

#[test]
fn renaming_a_lone_pane_tab_does_not_restore_its_previous_name_on_detach() {
    for (pane_title, new_name, expected) in [
        (None, " New page ", "New page"),
        (None, " ", ""),
        (Some("Pane title"), "New page", "Pane title"),
    ] {
        let mut model = fixture();
        model.select_tab("page");
        model
            .tab_mut("page")
            .unwrap()
            .root
            .find_mut("b")
            .unwrap()
            .title = pane_title.map(str::to_owned);
        assert!(model.dock_tab("s", "shell", "page", "b", Edge::Left));
        let next_to = |anchor: &str| TabInsertion {
            anchor: anchor.into(),
            after: true,
        };
        assert!(model.detach_pane("s", "page", "c", &next_to("page")));

        model.tab_mut("page").unwrap().rename(new_name);
        model.select_tab("agent");
        assert!(model.dock_tab("s", "page", "agent", "a", Edge::Right));
        assert!(model.detach_pane("s", "agent", "b", &next_to("agent")));
        assert_eq!(model.active_tab().unwrap().name, expected);
    }
}

#[test]
fn a_docked_pages_origin_does_not_follow_another_agents_focus() {
    let mut model = fixture();
    model.select_tab("shell");
    assert!(model.dock_tab("s", "page", "shell", "c", Edge::Top));
    assert!(model.focus_pane("c"));
    assert_eq!(model.focused_pane().as_deref(), Some("c"));
    assert_eq!(model.mod_pane_origin("b").as_deref(), Some("t1"));
    assert_eq!(model.owner_of("b").as_deref(), Some("t1"));
    assert_ne!(model.mod_pane_origin("b"), model.address_of("c"));
    assert!(model.tabs_closing_with(&["t1".into()]).is_empty());
}

#[test]
fn stale_gestures_do_not_touch_any_tab_or_focus() {
    let mut model = fixture();
    let before = serde_json::to_vec(&Document::capture(&model, None)).unwrap();
    assert!(!model.dock_tab("another-space", "page", "agent", "a", Edge::Right));
    assert!(!model.dock_tab("s", "page", "shell", "c", Edge::Right));
    assert!(!model.dock_tab("s", "page", "agent", "gone", Edge::Right));
    assert!(!model.dock_tab("s", "agent", "agent", "a", Edge::Right));
    assert!(!model.detach_pane(
        "s",
        "agent",
        "a",
        &TabInsertion {
            anchor: "shell".into(),
            after: true
        }
    ));
    assert_eq!(
        before,
        serde_json::to_vec(&Document::capture(&model, None)).unwrap()
    );
    assert_eq!(model.focused_pane().as_deref(), Some("a"));
}
