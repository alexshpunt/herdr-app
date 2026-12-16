//! Row-scoped document identities for eager virtual-list content.
//!
//! Anonymous flex wrappers get frame-local spec IDs. They must not determine a
//! streaming document's lifetime, but explicit IDs and component boundaries
//! still do. Ambiguous paths retain the ordinary GPUI behavior instead.

use std::{cell::RefCell, collections::HashMap};

use gpui::{App, Entity, SharedString, Window};
use gpui_base::TextViewState;

use crate::spec::{Component, SpecArena, SpecId, SpecOp, TextViewFormat, TextViewSpec};

thread_local! {
    static DOCUMENTS: RefCell<Option<HashMap<SpecId, String>>> = const { RefCell::new(None) };
}

fn append_part(path: &mut String, part: &str) {
    use std::fmt::Write as _;
    write!(path, "{}:{part}", part.len()).expect("writing to a String cannot fail");
}

fn collect(arena: &SpecArena, id: SpecId, path: &str, paths: &mut HashMap<String, Option<SpecId>>) {
    let Some(node) = arena.node(id) else { return };
    match node.component() {
        Some(Component::Div | Component::HFlex | Component::VFlex) => {
            let mut path = path.to_owned();
            // The last `id` call has the same precedence as resolve_ops.
            let key = node
                .ops()
                .iter()
                .filter_map(|op| match op {
                    SpecOp::Method("id", args) => Some(args.first().and_then(|v| v.as_str().ok())),
                    _ => None,
                })
                .last()
                .flatten();
            if let Some(key) = key {
                append_part(&mut path, key);
            }
            for &child in node.children() {
                collect(arena, child, &path, paths);
            }
        }
        Some(Component::TextView(spec)) => {
            let mut path = path.to_owned();
            append_part(&mut path, &spec.id);
            paths
                .entry(path)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(id));
        }
        // A component may insert its own identity or materialize its children
        // later. Never move a document across that boundary.
        _ => {}
    }
}

pub(super) fn with_row<T>(
    arena: &SpecArena,
    root: SpecId,
    list: &str,
    generation: u64,
    row: &str,
    build: impl FnOnce() -> T,
) -> T {
    let mut prefix = String::from("herdr-virtual-text:");
    append_part(&mut prefix, list);
    append_part(&mut prefix, &generation.to_string());
    append_part(&mut prefix, row);
    let mut paths = HashMap::new();
    collect(arena, root, &prefix, &mut paths);
    let documents = paths
        .into_iter()
        .filter_map(|(path, id)| id.map(|id| (id, path)))
        .collect();
    struct Restore(Option<HashMap<SpecId, String>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            DOCUMENTS.with(|current| *current.borrow_mut() = self.0.take());
        }
    }
    let previous = DOCUMENTS.with(|current| current.borrow_mut().replace(documents));
    let _restore = Restore(previous);
    build()
}

pub(super) fn state(
    id: SpecId,
    spec: &TextViewSpec,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<TextViewState>> {
    let key = DOCUMENTS.with(|documents| documents.borrow().as_ref()?.get(&id).cloned())?;
    let format = match spec.format {
        TextViewFormat::Html => "html",
        TextViewFormat::Markdown => "markdown",
    };
    Some(window.use_keyed_state(
        (gpui::ElementId::Name(SharedString::from(key)), format),
        cx,
        |_, cx| match spec.format {
            TextViewFormat::Html => TextViewState::html(&spec.text, cx),
            TextViewFormat::Markdown => TextViewState::markdown(&spec.text, cx),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{policy::Policy, value::Bridged};
    use std::rc::Rc;

    fn text(arena: &mut SpecArena, name: &str) -> SpecId {
        arena.push(Component::TextView(TextViewSpec {
            id: name.to_owned().into(),
            text: "content".into(),
            format: TextViewFormat::Html,
            policy: Rc::new(Policy::default()),
        }))
    }

    fn key(arena: &mut SpecArena, node: SpecId, name: &str) {
        arena
            .push_op(
                node,
                SpecOp::Method("id", smallvec::smallvec![Bridged::Str(name.into())]),
            )
            .unwrap();
    }

    fn documents(arena: &SpecArena, root: SpecId, row: &str) -> HashMap<SpecId, String> {
        with_row(arena, root, "list", 1, row, || {
            DOCUMENTS.with(|value| value.borrow().clone().unwrap())
        })
    }

    #[test]
    fn identity_ignores_anonymous_wrappers_but_not_named_ancestors_or_rows() {
        let mut a = SpecArena::default();
        let root = a.push(Component::VFlex);
        key(&mut a, root, "parent");
        let leaf = text(&mut a, "document");
        a.attach(root, leaf).unwrap();
        let original = documents(&a, root, "row")[&leaf].clone();

        let mut b = SpecArena::default();
        let root = b.push(Component::VFlex);
        key(&mut b, root, "parent");
        let wrapper = b.push(Component::Div);
        let leaf = text(&mut b, "document");
        b.attach(wrapper, leaf).unwrap();
        b.attach(root, wrapper).unwrap();
        assert_eq!(documents(&b, root, "row")[&leaf], original);
        assert_ne!(documents(&b, root, "another-row")[&leaf], original);
        let mut c = SpecArena::default();
        let root = c.push(Component::VFlex);
        key(&mut c, root, "parent");
        let wrapper = c.push(Component::Div);
        key(&mut c, wrapper, "different-parent");
        let leaf = text(&mut c, "document");
        c.attach(wrapper, leaf).unwrap();
        c.attach(root, wrapper).unwrap();
        assert_ne!(documents(&c, root, "row")[&leaf], original);
    }

    #[test]
    fn same_text_id_under_distinct_named_parents_is_independent() {
        let mut arena = SpecArena::default();
        let root = arena.push(Component::Div);
        let a = arena.push(Component::Div);
        let b = arena.push(Component::Div);
        key(&mut arena, a, "a");
        key(&mut arena, b, "b");
        let first = text(&mut arena, "same");
        let second = text(&mut arena, "same");
        arena.attach(a, first).unwrap();
        arena.attach(b, second).unwrap();
        arena.attach(root, a).unwrap();
        arena.attach(root, b).unwrap();
        let docs = documents(&arena, root, "row");
        assert_ne!(docs[&first], docs[&second]);
    }

    #[test]
    fn duplicate_paths_fall_back_and_component_boundaries_are_not_crossed() {
        let mut arena = SpecArena::default();
        let root = arena.push(Component::Div);
        let first = text(&mut arena, "same");
        let second = text(&mut arena, "same");
        let button = arena.push(Component::Button("button".into()));
        let hidden = text(&mut arena, "inside-button");
        arena.attach(button, hidden).unwrap();
        arena.attach(root, first).unwrap();
        arena.attach(root, second).unwrap();
        arena.attach(root, button).unwrap();
        assert!(documents(&arena, root, "row").is_empty());
    }
}
