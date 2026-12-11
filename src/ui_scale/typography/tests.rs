use super::*;
use crate::{
    layout,
    settings::{Person, Settings},
};
use serde_json::{Value, json};

fn assert_json(expected: &Value, actual: &Value, path: &str, subset: bool) {
    match (expected, actual) {
        (Value::Object(expected), Value::Object(actual)) => {
            if !subset {
                assert_eq!(expected.len(), actual.len(), "fields at {path}");
            }
            for (key, value) in expected {
                let field = format!("{path}.{key}");
                assert_json(
                    value,
                    actual.get(key).unwrap_or_else(|| panic!("missing {field}")),
                    &field,
                    subset,
                );
            }
        }
        (Value::Number(expected), Value::Number(actual)) => {
            let (expected, actual) = (expected.as_f64().unwrap(), actual.as_f64().unwrap());
            assert!(
                (expected - actual).abs() < 0.00001,
                "{path}: expected {expected}, got {actual}"
            );
        }
        _ => assert_eq!(expected, actual, "{path}"),
    }
}

#[test]
fn published_typography_fixture_matches_the_windows_resolver() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../docs/fixtures/typography.json")).unwrap();
    let person: Person = serde_json::from_value(fixture["settings"].clone()).unwrap();
    let installed: Vec<String> =
        serde_json::from_value(fixture["installedFamilies"].clone()).unwrap();
    let exists = |family: &str| {
        installed
            .iter()
            .any(|name| name.eq_ignore_ascii_case(family))
    };
    let mut snapshot = resolve_with(
        &Settings::compose(&person, &layout::Look::default(), true),
        true,
        false,
        exists,
    );
    snapshot.revision = fixture["snapshot"]["revision"].as_u64();
    assert_json(&fixture["snapshot"], &json!(snapshot), "snapshot", false);

    let look: layout::Look = serde_json::from_value(fixture["layoutCase"]["look"].clone()).unwrap();
    let mut resolved = Settings::compose(&person, &look, true);
    resolved.font_layout = fixture["layoutCase"]["name"].as_str().map(str::to_owned);
    let snapshot = resolve_with(&resolved, true, false, exists);
    assert_json(
        &fixture["layoutCase"]["expect"],
        &json!(snapshot),
        "layoutCase",
        true,
    );
}

#[test]
fn factory_text_and_grid_use_distinct_units_weights_and_leading() {
    for (windows, font_size, code_unit) in [(true, 9.0, SizeUnit::Pt), (false, 12.0, SizeUnit::Dip)]
    {
        let settings = Settings {
            font_size,
            ..Settings::default()
        };
        let t = resolve_with(&settings, windows, false, |_| true);
        assert_eq!(t.roles["chrome.tab"].family, "Geist");
        assert_eq!(t.roles["chrome.tab"].size_dip, 13.0);
        assert_eq!(t.roles["chat.body"].line_height, Some(1.55));
        assert_eq!(t.roles["activity.body"].line_height, Some(1.45));
        assert!((t.roles["terminal.grid"].size_dip - 12.0).abs() < 0.00001);
        assert_eq!(t.roles["terminal.grid"].line_height_dip, None);
        assert_eq!(t.roles["terminal.grid"].weight, 500);
        assert_eq!(
            t.roles["code.block"].size_dip,
            t.roles["terminal.grid"].size_dip
        );
        assert_eq!(t.roles["code.block"].weight, 400);
        assert_eq!(t.roles["code.inline"].line_height_dip, None);
        assert_eq!(t.categories.code.edit_size_unit, code_unit);
        assert_eq!(t.categories.chat.size_unit, SizeUnit::Pt);
        assert_eq!(t.categories.chat.edit_size_unit, code_unit);
    }
}

#[test]
fn missing_faces_and_single_field_overrides_keep_their_sources() {
    let person: Person = serde_json::from_value(json!({
        "ui_font":"Absent UI", "ui_font_size":9.5, "font":"Absent Mono",
        "typography":{"chat":{"family":"Arial"}, "code":{"size":15}}
    }))
    .unwrap();
    let settings = Settings::compose(&person, &layout::Look::default(), true);
    let t = resolve_with(&settings, true, false, |name| {
        ["Arial", "JetBrains Mono"].contains(&name)
    });
    assert_eq!(
        t.categories.interface.fallback,
        Some(FamilyFallback::Platform)
    );
    assert_eq!(t.categories.activity.requested_family, "Absent UI");
    assert_eq!(
        t.categories.activity.fallback,
        Some(FamilyFallback::Platform)
    );
    assert_eq!(t.roles["chat.body"].family, "Arial");
    assert_eq!(t.roles["chat.body"].size_dip, settings.ui_font_pixels());
    assert_eq!(t.categories.chat.provenance.family.inherited_from, None);
    assert_eq!(
        t.categories.chat.provenance.size.inherited_from,
        Some(Category::Interface)
    );
    assert_eq!(t.roles["code.block"].family, "JetBrains Mono");
    assert_eq!(t.roles["code.block"].size_dip, 20.0);
    assert_eq!(t.categories.code.fallback, Some(FamilyFallback::Bundled));
    assert_eq!(
        t.categories.code.provenance.family.inherited_from,
        Some(Category::Terminal)
    );
    assert_eq!(t.categories.code.provenance.size.inherited_from, None);
}

#[test]
fn published_revision_changes_with_zoom_not_appearance_or_noop() {
    let saved = settings::get();
    settings::set(Settings::default());
    let initial = crate::ui_scale::typography();
    assert!(!settings::set(Settings::default()));
    settings::set(Settings {
        theme: "paper".to_owned(),
        dark: false,
        ..Settings::default()
    });
    assert_eq!(crate::ui_scale::typography().revision, initial.revision);
    settings::set(Settings {
        zoom: 1.25,
        ..Settings::default()
    });
    let zoomed = crate::ui_scale::typography();
    assert_eq!(zoomed.zoom, 1.25);
    assert_eq!(zoomed.roles, initial.roles);
    assert_eq!(zoomed.revision, initial.revision.map(|rev| rev + 1));
    settings::set((*saved).clone());
}
