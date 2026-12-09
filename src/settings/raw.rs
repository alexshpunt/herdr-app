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

/// A typed projection can omit explicit nulls and empty objects. Compare the
/// projections for edit intent, but remove a container only when its saved
/// fields are all gone. A leaf that the projections agree on belongs to disk.
pub(super) fn patch_projected_fields(
    raw: &mut RawFields,
    before: &serde_json::Map<String, serde_json::Value>,
    after: &serde_json::Map<String, serde_json::Value>,
) -> io::Result<()> {
    for key in before
        .keys()
        .chain(after.keys().filter(|key| !before.contains_key(*key)))
    {
        patch_projected_field(raw, key, before.get(key), after.get(key))?;
    }
    Ok(())
}

fn patch_projected_field(
    raw: &mut RawFields,
    key: &str,
    before: Option<&serde_json::Value>,
    after: Option<&serde_json::Value>,
) -> io::Result<()> {
    use serde_json::Value::Object;

    if before == after {
        return Ok(());
    }

    match (before, after) {
        (Some(Object(_)), Some(Object(_)) | None) | (None, Some(Object(_))) => {
            let empty = serde_json::Map::new();
            let old = before
                .and_then(serde_json::Value::as_object)
                .unwrap_or(&empty);
            let new = after
                .and_then(serde_json::Value::as_object)
                .unwrap_or(&empty);
            let mut fields = match raw.get(key).filter(|value| value.get().starts_with('{')) {
                Some(value) => serde_json::from_str(value.get())?,
                None => RawFields::new(),
            };
            patch_projected_fields(&mut fields, old, new)?;
            if after.is_none() && fields.is_empty() {
                raw.remove(key);
            } else {
                raw.insert(key.into(), to_raw_value(&fields)?);
            }
        }
        (_, Some(value)) => {
            raw.insert(key.into(), to_raw_value(value)?);
        }
        (_, None) => {
            raw.remove(key);
        }
    }
    Ok(())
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
