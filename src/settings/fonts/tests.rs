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
    let mut editor = FontEditor::default();
    let path = scratch.path();
    let raw = r#"{"ui_font":"S\u0065goe UI", "ui_font_size":10.00, "ui_font_size_unit":"pt",
"font":"Cascadia Mono", "font_size":9e0, "font_weight":500, "font_weight_bold":700,
"terminal_line_height":1.20, "terminal_cell_width":0.950, "mod":{"note": [42, 43]}}"#;
    std::fs::write(&path, raw).unwrap();
    let before = load_person_file(&path).unwrap().fonts;
    assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
    let mut draft = before.clone();
    draft.typography.chat.line_height = Some(1.7);
    editor.apply(&path, &before, &draft).unwrap().unwrap();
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

    editor.apply(&path, &draft, &before).unwrap().unwrap();
    let undone = read(&std::fs::read_to_string(&path).unwrap());
    assert!(!undone.contains_key("typography"));
    assert_eq!(load_person_file(&path).unwrap().fonts, before);
}

#[test]
fn typography_apply_and_reset_preserve_unedited_saved_leaves() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let original = r#"{"ui_font_size_unit":"pt","typography":{
        "chat":{"size":1.2e1,"family":null,"line_height":1.55},
        "activity":{ "family": "S\u0065goe UI", "size": 1.2e1 },"code":{ }}}"#;
    std::fs::write(&path, original).unwrap();
    let before = load_person_file(&path).unwrap().fonts;
    let latest = original.replacen("1.2e1", "12.000000000001", 1);
    std::fs::write(&path, &latest).unwrap();

    let mut editor = FontEditor::default();
    let mut draft = before.clone();
    draft.typography.chat.line_height = Some(1.75);
    editor.apply(&path, &before, &draft).unwrap().unwrap();
    let read = || {
        let saved: RawFields =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        serde_json::from_str::<RawFields>(saved["typography"].get()).unwrap()
    };
    let saved = read();
    let chat: RawFields = serde_json::from_str(saved["chat"].get()).unwrap();
    assert_eq!(chat["line_height"].get(), "1.75");
    assert_eq!(chat["size"].get(), "12.000000000001");
    assert_eq!(chat["family"].get(), "null");
    assert_eq!(
        saved["activity"].get(),
        r#"{ "family": "S\u0065goe UI", "size": 1.2e1 }"#
    );
    assert_eq!(saved["code"].get(), "{ }");

    editor.apply(&path, &draft, &before).unwrap().unwrap();
    let restored = read();
    let latest: RawFields = serde_json::from_str(&latest).unwrap();
    let latest: RawFields = serde_json::from_str(latest["typography"].get()).unwrap();
    for (key, value) in latest {
        assert_eq!(restored[&key].get(), value.get(), "{key}");
    }

    draft = before.clone();
    draft.typography.chat = CategoryOverride::default();
    editor.apply(&path, &before, &draft).unwrap().unwrap();
    let reset = read();
    let chat: RawFields = serde_json::from_str(reset["chat"].get()).unwrap();
    assert_eq!(chat.len(), 1);
    assert_eq!(chat["family"].get(), "null");
    assert_eq!(reset["activity"].get(), restored["activity"].get());
    assert_eq!(reset["code"].get(), "{ }");
}

#[test]
fn a_sparse_reset_clears_only_the_requested_scope() {
    let scratch = Scratch::new();
    let mut editor = FontEditor::default();
    let path = scratch.path();
    let original = json!({"ui_font_size":10.0,"ui_font_size_unit":"pt","terminal_line_height":1.25,"zoom":1.5,"typography":{
        "chat":{"family":"Arial","size":12,"line_height":1.6}, "code":{"family":"Cascadia Mono"}
    }});
    std::fs::write(&path, original.to_string()).unwrap();
    let mut draft = load_person_file(&path).unwrap().fonts;
    let before = draft.clone();
    draft.typography.chat.size = None;
    editor.apply(&path, &before, &draft).unwrap().unwrap();
    let saved = load_person_file(&path).unwrap();
    assert_eq!(saved.fonts.typography.chat.size, None);
    assert_eq!(saved.fonts.typography.chat.family.as_deref(), Some("Arial"));
    let before = draft.clone();
    draft.typography.chat = CategoryOverride::default();
    editor.apply(&path, &before, &draft).unwrap().unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        saved["typography"],
        json!({"code":{"family":"Cascadia Mono"}})
    );

    editor
        .apply(&path, &draft, &FontPreferences::default())
        .unwrap()
        .unwrap();
    let reset: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(reset, json!({"zoom":1.5,"ui_font_size_unit":"pt"}));
}

#[test]
fn draft_and_failed_or_noop_writes_do_not_advance_the_live_revision() {
    let scratch = Scratch::new();
    let mut editor = FontEditor::default();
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
    assert!(editor.apply(&path, &before, &before).unwrap().is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

    let blocked = scratch.0.join("full.json");
    let room = crate::mod_files::LIMIT as usize - r#"{"padding":""}"#.len();
    let full = json!({"padding": "x".repeat(room)}).to_string();
    std::fs::write(&blocked, &full).unwrap();
    assert!(
        editor
            .apply(&blocked, &FontPreferences::default(), &person.fonts)
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&blocked).unwrap(), full);
    assert_eq!(crate::ui_scale::typography().revision, initial.revision);
    let applied = editor
        .apply(&path, &before, &person.fonts)
        .unwrap()
        .unwrap();
    assert!(set(compose(&applied)));
    let live = crate::ui_scale::typography();
    assert_eq!(live.revision, initial.revision.map(|rev| rev + 1));
    assert_eq!(live.roles, draft.roles);
    assert!(
        editor.apply(&path, &before, &person.fonts).is_err(),
        "refuse stale Apply"
    );
    assert_eq!(crate::ui_scale::typography().revision, live.revision);
    let undone = editor
        .apply(&path, &person.fonts, &before)
        .unwrap()
        .unwrap();
    set(compose(&undone));
    assert_eq!(crate::ui_scale::typography().roles, initial.roles);
    set((*saved).clone());
}

#[test]
fn invalid_font_edits_do_not_write() {
    let scratch = Scratch::new();
    let mut editor = FontEditor::default();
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
        assert!(editor.apply(&path, &before, &draft).is_err());
    }
    let infinite = FontPreferences {
        ui_font_size: Some(f32::INFINITY),
        ..before.clone()
    };
    assert!(editor.apply(&path, &before, &infinite).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
}

#[test]
fn undo_restores_legacy_font_values_exactly_without_rewinding_other_settings() {
    let scratch = Scratch::new();
    let path = scratch.path();
    // Valid old settings can be outside the bounds of the new editor.
    let original = r#"{"ui_font":"S\u0065goe UI","ui_font_size":2.1e1,"ui_font_size_unit":"pt",
        "terminal_line_height":0.750,"typography": { "chat": { "size": 1.0e1 } }}"#;
    std::fs::write(&path, original).unwrap();
    let before = load_person_file(&path).unwrap().fonts;
    let draft = FontPreferences::default();
    let mut editor = FontEditor::default();
    editor.apply(&path, &before, &draft).unwrap().unwrap();

    // A restart creates a new editor. It cannot authorize the legacy restoration.
    assert!(FontEditor::default().apply(&path, &draft, &before).is_err());
    crate::settings::write_person_file(&path, |person| person.zoom = 1.25).unwrap();

    editor.apply(&path, &draft, &before).unwrap().unwrap();
    let restored: RawFields =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let original: RawFields = serde_json::from_str(original).unwrap();
    for &key in FONT_KEYS {
        assert_eq!(
            restored.get(key).map(|value| value.get()),
            original.get(key).map(|value| value.get()),
            "{key}",
        );
    }
    assert_eq!(restored["zoom"].get(), "1.25");
}

#[test]
fn stale_noop_and_undo_do_not_write() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let original = r#"{"ui_font_size":10,"ui_font_size_unit":"pt"}"#;
    std::fs::write(&path, original).unwrap();
    let before = load_person_file(&path).unwrap().fonts;
    let mut draft = before.clone();
    draft.ui_font_size = Some(9.5);
    let mut editor = FontEditor::default();
    editor.apply(&path, &before, &draft).unwrap().unwrap();

    // Neither f64 nor the typed f32 preference distinguishes these sizes.
    let changed = r#"{"ui_font_size":9.5000000000000001,"ui_font_size_unit":"pt","zoom":1.1}"#;
    std::fs::write(&path, changed).unwrap();
    assert!(
        editor
            .apply(&path, &draft, &before)
            .unwrap_err()
            .to_string()
            .contains("Fonts changed since Apply")
    );
    assert!(
        editor
            .apply(&path, &before, &before)
            .unwrap_err()
            .to_string()
            .contains("Font preferences changed on disk")
    );
    assert!(editor.apply(&path, &draft, &draft).unwrap().is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), changed);
}

#[test]
fn undo_accepts_json_reformatting_and_restores_original_font_bytes() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let original = r#"{"font_size":9e0,"font":"Consol\u0061s","ui_font_size_unit":"pt",
        "terminal_line_height":1.000000000001000000,"typography":{"chat":{"size":1.2e1}}}"#;
    std::fs::write(&path, original).unwrap();
    let before = load_person_file(&path).unwrap().fonts;
    let mut draft = before.clone();
    draft.typography.chat.line_height = Some(1.5);
    let mut editor = FontEditor::default();
    editor.apply(&path, &before, &draft).unwrap().unwrap();

    // Adding even a null nested key is a real presence change.
    let rewritten = r#"{"font_size":9,"font":"Consolas","ui_font_size_unit":"pt",
        "terminal_line_height":1.000000000001,
        "typography":{"chat":{"family":null,"line_height":1.5,"size":12}},
        "sounds":{"enabled":false}}"#;
    std::fs::write(&path, rewritten).unwrap();
    assert!(editor.apply(&path, &draft, &before).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), rewritten);

    // Reordering a record and normalizing numbers or string escapes is not.
    std::fs::write(&path, rewritten.replace(r#""family":null,"#, "")).unwrap();
    editor.apply(&path, &draft, &before).unwrap().unwrap();
    let restored: RawFields =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let original: RawFields = serde_json::from_str(original).unwrap();
    for (key, value) in original {
        assert_eq!(restored[&key].get(), value.get(), "{key}");
    }
    assert_eq!(restored["sounds"].get(), r#"{"enabled":false}"#);
}

#[test]
fn raw_number_comparison_normalizes_sign_digits_and_exponents_without_rounding() {
    for (a, b) in [
        ("-0e-20", "0.000"),
        ("-0.0075", "-750e-00005"),
        ("12.34", "123400e-4"),
        ("1200", "12e+02"),
        ("1.000000000001000000", "1.000000000001"),
        (
            "10e-1000000000000000000000000000000000000000",
            "1e-999999999999999999999999999999999999999",
        ),
    ] {
        let a: &RawValue = serde_json::from_str(a).unwrap();
        let b: &RawValue = serde_json::from_str(b).unwrap();
        assert!(same_saved_value(a, b).unwrap(), "{a} ≠ {b}");
    }
    for (a, b) in [
        ("0", "1e-999999999999999999999999999999999999999"),
        ("9.5", "9.5000000000000001"),
        ("-12", "12"),
        ("1e-999999999999999999999999999999999999999", "1"),
    ] {
        let a: &RawValue = serde_json::from_str(a).unwrap();
        let b: &RawValue = serde_json::from_str(b).unwrap();
        assert!(!same_saved_value(a, b).unwrap(), "{a} = {b}");
    }
}

#[test]
fn undo_keeps_the_unit_marker_added_by_reload_after_a_chat_only_apply() {
    for original in [None, Some(r#"{"font_size":9e0}"#)] {
        let scratch = Scratch::new();
        let path = scratch.path();
        if let Some(text) = original {
            std::fs::write(&path, text).unwrap();
        }
        let before = parse_person(original.unwrap_or("{}")).unwrap().fonts;
        let mut draft = before.clone();
        draft.typography.chat.size = Some(12.0);
        let mut editor = FontEditor::default();
        editor.apply(&path, &before, &draft).unwrap().unwrap();
        assert_eq!(load_person_file(&path).unwrap().fonts, draft);
        editor.apply(&path, &draft, &before).unwrap().unwrap();

        let restored: RawFields =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(restored["ui_font_size_unit"].get(), r#""pt""#);
        assert!(!restored.contains_key("typography"));
        assert_eq!(
            restored.get("font_size").map(|v| v.get()),
            original.map(|_| "9e0")
        );
    }
}

#[test]
fn legacy_migration_changes_only_the_interface_size_and_its_unit() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let raw = r#"{"ui_font_size":12e0,"font_size":9e0,"font":"Consol\u0061s","terminal_cell_width":0.950}"#;
    std::fs::write(&path, raw).unwrap();
    assert_eq!(
        load_person_file(&path).unwrap().fonts.ui_font_size,
        Some(9.0)
    );
    let before: RawFields = serde_json::from_str(raw).unwrap();
    let after: RawFields = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for key in ["font_size", "font", "terminal_cell_width"] {
        assert_eq!(before[key].get(), after[key].get(), "{key}");
    }
    assert_eq!(after["ui_font_size_unit"].get(), r#""pt""#);
}

#[test]
fn saved_grid_factors_must_be_numbers_when_present() {
    for key in ["terminal_line_height", "terminal_cell_width"] {
        assert!(
            parse_person(&format!(r#"{{"{key}":null}}"#)).is_err(),
            "{key}"
        );
    }
    assert!(parse_person("{}").is_ok());
}
