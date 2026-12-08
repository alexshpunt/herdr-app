use super::*;
use crate::settings::{Settings, load_person_file, set};
use serde_json::json;

struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("herdr-fonts-{}-{id}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn path(&self) -> std::path::PathBuf {
        self.0.join("settings.json")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn existing_point_preferences_are_byte_identical_on_load_and_untouched_by_apply() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let raw = r#"{"ui_font":"S\u0065goe UI", "ui_font_size":10.00, "ui_font_size_unit":"pt",
"font":"Cascadia Mono", "font_size":9e0, "font_weight":500, "font_weight_bold":700,
"terminal_line_height":1.20, "terminal_cell_width":0.950, "mod":{"note": [42, 43]}}"#;
    std::fs::write(&path, raw).unwrap();
    let before = load_person_file(&path).unwrap().fonts;
    assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
    let mut draft = before.clone();
    draft.typography.chat.line_height = Some(1.7);
    write_fonts(&path, &before, &draft).unwrap().unwrap();
    let read = |s: &str| serde_json::from_str::<BTreeMap<String, Box<RawValue>>>(s).unwrap();
    let original = read(raw);
    let saved = read(&std::fs::read_to_string(&path).unwrap());
    for (key, previous) in original {
        assert_eq!(saved[&key].get(), previous.get(), "{key}");
    }
    assert_eq!(
        serde_json::from_str::<Value>(saved["typography"].get()).unwrap(),
        json!({"chat":{"line_height":1.7_f32}})
    );
    assert_eq!(load_person_file(&path).unwrap().fonts, draft);

    write_fonts(&path, &draft, &before).unwrap().unwrap();
    let undone = read(&std::fs::read_to_string(&path).unwrap());
    assert!(!undone.contains_key("typography"));
    assert_eq!(load_person_file(&path).unwrap().fonts, before);
}

#[test]
fn a_sparse_reset_clears_only_the_requested_scope() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let original = json!({"ui_font_size":10.0,"ui_font_size_unit":"pt","terminal_line_height":1.25,"zoom":1.5,"typography":{
        "chat":{"family":"Arial","size":12,"line_height":1.6}, "code":{"family":"Cascadia Mono"}
    }});
    std::fs::write(&path, original.to_string()).unwrap();
    let mut draft = load_person_file(&path).unwrap().fonts;
    let before = draft.clone();
    draft.typography.chat.size = None;
    write_fonts(&path, &before, &draft).unwrap().unwrap();
    let saved = load_person_file(&path).unwrap();
    assert_eq!(saved.fonts.typography.chat.size, None);
    assert_eq!(saved.fonts.typography.chat.family.as_deref(), Some("Arial"));
    let before = draft.clone();
    draft.typography.chat = CategoryOverride::default();
    write_fonts(&path, &before, &draft).unwrap().unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        saved["typography"],
        json!({"code":{"family":"Cascadia Mono"}})
    );

    write_fonts(&path, &draft, &FontPreferences::default())
        .unwrap()
        .unwrap();
    let reset: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(reset, json!({"zoom":1.5,"ui_font_size_unit":"pt"}));
}

#[test]
fn draft_and_failed_or_noop_writes_do_not_advance_the_live_revision() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let original = r#"{"ui_font_size":10,"ui_font_size_unit":"pt"}"#;
    std::fs::write(&path, original).unwrap();
    let mut person = load_person_file(&path).unwrap();
    let compose = |p: &Person| Settings::compose(p, &crate::layout::Look::default(), true);
    let saved = crate::settings::get();
    set(compose(&person));
    let initial = crate::ui_scale::typography();
    let before = person.fonts.clone();
    person.fonts.ui_font_size = Some(9.5);
    let draft = crate::ui_scale::resolve_typography(&compose(&person));
    assert_eq!(draft.revision, None);
    assert!(draft.roles["chat.body"].size_dip < initial.roles["chat.body"].size_dip);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    assert!(write_fonts(&path, &before, &before).unwrap().is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

    let blocked = scratch.0.join("full.json");
    let room = crate::mod_files::LIMIT as usize - r#"{"padding":""}"#.len();
    let full = json!({"padding": "x".repeat(room)}).to_string();
    std::fs::write(&blocked, &full).unwrap();
    assert!(write_fonts(&blocked, &FontPreferences::default(), &person.fonts).is_err());
    assert_eq!(std::fs::read_to_string(&blocked).unwrap(), full);
    assert_eq!(crate::ui_scale::typography().revision, initial.revision);
    let applied = write_fonts(&path, &before, &person.fonts).unwrap().unwrap();
    assert!(set(compose(&applied)));
    let live = crate::ui_scale::typography();
    assert_eq!(live.revision, initial.revision.map(|rev| rev + 1));
    assert_eq!(live.roles, draft.roles);
    assert!(
        write_fonts(&path, &before, &person.fonts).is_err(),
        "refuse stale Apply"
    );
    assert_eq!(crate::ui_scale::typography().revision, live.revision);
    let undone = write_fonts(&path, &person.fonts, &before).unwrap().unwrap();
    set(compose(&undone));
    assert_eq!(crate::ui_scale::typography().roles, initial.roles);
    set((*saved).clone());
}

#[test]
fn invalid_font_edits_do_not_write() {
    let scratch = Scratch::new();
    let path = scratch.path();
    std::fs::write(&path, "{}").unwrap();
    let before = FontPreferences::default();
    for invalid in [
        json!({"ui_font_size":20}),
        json!({"font_weight":999}),
        json!({"terminal_cell_width":0.7}),
        json!({"typography":{"activity":{"line_height":0.5}}}),
        json!({"typography":{"code":{"size":0}}}),
        json!({"typography":{"chat":{"family":"\t"}}}),
    ] {
        let draft = serde_json::from_value(invalid).unwrap();
        assert!(write_fonts(&path, &before, &draft).is_err());
    }
    let infinite = FontPreferences {
        ui_font_size: Some(f32::INFINITY),
        ..before.clone()
    };
    assert!(write_fonts(&path, &before, &infinite).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
}
