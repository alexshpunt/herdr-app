//! Settings patches preserve the text of values outside the edited path.

use serde::Deserialize;
use serde_json::value::{RawValue, to_raw_value};
use std::collections::BTreeMap;
use std::io;

pub(super) type RawFields = BTreeMap<String, Box<RawValue>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    path: Vec<String>,
    #[serde(default, deserialize_with = "present_raw_value")]
    value: Option<Box<RawValue>>,
}

// A JSON null is a value; a missing field is not.
fn present_raw_value<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<Box<RawValue>>, D::Error> {
    Box::<RawValue>::deserialize(de).map(Some)
}

/// Build a patch against the frame's exact read snapshot. The frame uses the
/// same snapshot as the expected contents for its atomic write.
pub(crate) fn patch_text(previous: Option<&str>, edits: &str) -> io::Result<Option<String>> {
    let previous = previous.filter(|text| !text.is_empty()).unwrap_or("{}");
    let mut fields: RawFields = serde_json::from_str(previous)?;
    let mut changed = false;
    for edit in serde_json::from_str::<Vec<Edit>>(edits)? {
        changed |= patch_field(&mut fields, &edit.path, edit.value)?;
    }
    if changed {
        super::settings_text(&fields).map(Some)
    } else {
        Ok(None)
    }
}

fn patch_field(
    fields: &mut RawFields,
    path: &[String],
    value: Option<Box<RawValue>>,
) -> io::Result<bool> {
    let Some((key, tail)) = path.split_first() else {
        return Err(io::Error::other("A settings patch needs a key"));
    };
    if tail.is_empty() {
        let Some(value) = value else {
            return Ok(fields.remove(key).is_some());
        };
        if let Some(current) = fields.get(key)
            && super::fonts::same_saved_value(current, &value)?
        {
            return Ok(false);
        }
        fields.insert(key.clone(), value);
        return Ok(true);
    }

    let field = fields
        .get_mut(key)
        .ok_or_else(|| io::Error::other("A settings patch must target an existing object"))?;
    let mut nested: RawFields = serde_json::from_str(field.get())?;
    if !patch_field(&mut nested, tail, value)? {
        return Ok(false);
    }
    *field = to_raw_value(&nested)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_only_the_selected_leaf_and_can_delete_a_neighbor() {
        let previous = r#"{"font_size":9e0,"appearance":"dark","sounds":{"enabled":true,"sound":"\u0061","number":1.000000000001000000},"unknown":{ "list": [9007199254740993, -0] }}"#;
        let edits = r#"[{"path":["sounds","enabled"],"value":false},{"path":["appearance"]},{"path":["null"],"value":null}]"#;
        let saved = patch_text(Some(previous), edits).unwrap().unwrap();
        let raw: RawFields = serde_json::from_str(&saved).unwrap();
        let sounds: RawFields = serde_json::from_str(raw["sounds"].get()).unwrap();
        assert_eq!(raw["font_size"].get(), "9e0");
        assert_eq!(
            raw["unknown"].get(),
            r#"{ "list": [9007199254740993, -0] }"#
        );
        assert_eq!(raw["null"].get(), "null");
        assert_eq!(sounds["sound"].get(), r#""\u0061""#);
        assert_eq!(sounds["number"].get(), "1.000000000001000000");
        assert_eq!(sounds["enabled"].get(), "false");
        assert!(!raw.contains_key("appearance"));
    }

    #[test]
    fn leaves_no_ops_alone_and_rejects_malformed_documents_or_paths() {
        let unset = r#"[{"path":["appearance"]}]"#;
        let set = r#"[{"path":["appearance"],"value":"dark"}]"#;
        assert!(
            patch_text(Some(r#"{ "appearance": "\u0064ark" }"#), set)
                .unwrap()
                .is_none()
        );
        assert!(patch_text(Some("{}"), unset).unwrap().is_none());
        assert!(patch_text(Some(""), set).unwrap().is_some());
        assert!(patch_text(None, set).unwrap().is_some());
        assert!(patch_text(Some("[]"), set).is_err());
        assert!(patch_text(Some("{"), set).is_err());
        assert!(patch_text(Some("{}"), r#"[{"path":["missing","child"],"value":true}]"#).is_err());
    }
}
