//! Readers of the design layer's JSON wire form.
//!
//! A tagged value is `{"kind": name, "value": payload}`; a unit variant has no payload. A
//! dimension is a tagged literal or a parameter binding. Lengths are millimeters and angles
//! radians, as in the legacy rows.

use serde_json::{json, Value};

/// The rows of a design arena, empty when the design has none.
pub(super) fn rows<'a>(design: &'a Value, arena: &str) -> impl Iterator<Item = &'a Value> {
    design
        .get(arena)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// The text of a field.
pub(super) fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// The variant name of a tagged value.
pub(super) fn kind(value: &Value) -> Option<&str> {
    value.get("kind").and_then(Value::as_str)
}

/// The payload of a tagged value, null for a unit variant.
pub(super) fn payload(value: &Value) -> &Value {
    value.get("value").unwrap_or(&Value::Null)
}

/// Whether a selection anchor is the consumer's input state: `input`, or the state right after
/// `input_after`, the feature the stored input state follows. Any other anchor is not.
pub(super) fn at_input(at: &Value, input_after: Option<&str>) -> bool {
    at == &json!({"kind":"input"})
        || input_after.is_some_and(|feature| {
            at == &json!({"kind":"pinned","value":{"kind":"after","value":{"kind":"feature","value":feature}}})
        })
}

/// The feature a stored input state follows, when it states one.
pub(super) fn state_input_after(state: &Value) -> Option<&str> {
    state.get("input_after").and_then(Value::as_str)
}

/// The kind and id of a container member.
pub(super) fn member(value: &Value) -> Option<(&str, &str)> {
    Some((kind(value)?, payload(value).as_str()?))
}

/// The value of a dimension that states a literal, `None` for a parameter binding.
pub(super) fn literal(dimension: &Value) -> Option<&Value> {
    (kind(dimension) == Some("literal")).then(|| payload(dimension))
}

/// The number of a dimension that states a finite literal.
pub(super) fn number(dimension: &Value) -> Result<f64, String> {
    match literal(dimension) {
        Some(value) => value
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| "a value is not a finite number".to_owned()),
        None => Err("a value is bound to a parameter, which is not projected yet".to_owned()),
    }
}

/// Three coordinates, from `{x, y, z}` or `[x, y, z]`.
pub(super) fn vector(value: &Value) -> Option<[f64; 3]> {
    if let Some(list) = value.as_array() {
        let mut parts = list.iter().map(Value::as_f64);
        let v = [parts.next()??, parts.next()??, parts.next()??];
        return parts.next().is_none().then_some(v);
    }
    Some([
        value.get("x")?.as_f64()?,
        value.get("y")?.as_f64()?,
        value.get("z")?.as_f64()?,
    ])
}

/// A model-history point or vector.
pub(super) fn xyz(v: [f64; 3]) -> Value {
    json!({"x": v[0], "y": v[1], "z": v[2]})
}

/// Native text on a named pick, in the current tagged target or the legacy annotation.
pub(super) fn native_pick_text(pick: &Value) -> Option<&str> {
    let target = pick.get("target")?;
    if kind(target) != Some("native") {
        return None;
    }
    let value = payload(target).get("value");
    if let Some(value) = value.filter(|value| kind(value) == Some("text")) {
        return payload(value).as_str();
    }
    let legacy = pick.pointer("/native/value")?;
    (kind(legacy) == Some("text"))
        .then(|| payload(legacy).as_str())
        .flatten()
}

/// Append only a bounded kind/family label, never a feature or entity name.
pub(super) fn kind_reason(reason: &str, label: Option<&str>) -> String {
    match label.filter(|label| {
        !label.trim().is_empty()
            && label.len() <= 64
            && label.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b':' | b'.' | b' ')
            })
    }) {
        Some(label) => format!("{reason} (\"{label}\")"),
        None => reason.to_owned(),
    }
}

/// Checks that cadmpeg's typed `T` can read a selection, so that nothing in it is lost.
/// `native_picks` states a proven pick's topology identity as its target and marks a
/// disagreeing one, neither of which the typed form has a name for. There the pick is read with
/// a native target and without the mark, one pick at a time: all native targets look alike, and
/// the typed list refuses a member stated twice. The readers refuse repeated identities.
pub(super) fn readable<T: serde::de::DeserializeOwned>(value: &Value) -> serde_json::Result<()> {
    let picks = value.pointer("/picks/value").and_then(Value::as_array);
    let proven = |pick: &Value| {
        pick.get("target").is_some_and(|target| {
            matches!(kind(target), Some("face" | "edge" | "body"))
                && pick
                    .get("resolved")
                    .and_then(Value::as_array)
                    .is_some_and(|rows| rows.as_slice() == std::slice::from_ref(target))
        })
    };
    let marked = |pick: &Value| {
        pick.pointer("/resolution/reason").and_then(Value::as_str)
            == Some(super::native_picks::DISAGREEMENT)
    };
    let Some(picks) = picks.filter(|picks| picks.iter().any(|p| proven(p) || marked(p))) else {
        return serde_json::from_value::<T>(value.clone()).map(drop);
    };
    for pick in picks {
        let mut stored = pick.clone();
        if let Some(fields) = stored.as_object_mut() {
            if marked(pick) {
                fields.remove("resolution");
            }
            if proven(pick) {
                fields.insert("target".to_owned(), json!({"kind":"native","value":{}}));
            }
        }
        let mut one = value.clone();
        if let Some(list) = one.pointer_mut("/picks/value") {
            *list = Value::Array(vec![stored]);
        }
        serde_json::from_value::<T>(one)?;
    }
    Ok(())
}

/// Checks that cadmpeg's typed `T` can read an operation, with the selections anywhere in it read
/// as [`readable`] reads one. A proven pick holds its topology identity and nothing else, so one
/// native pick stands for all those of its list.
pub(super) fn readable_operation<T: serde::de::DeserializeOwned>(
    value: &Value,
) -> serde_json::Result<()> {
    let mut stored = value.clone();
    state_picks(&mut stored);
    serde_json::from_value::<T>(stored).map(drop)
}

fn state_picks(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            if let Some(picks) = fields
                .get_mut("picks")
                .and_then(|picks| picks.get_mut("value"))
                .and_then(Value::as_array_mut)
            {
                let proven = |pick: &Value| {
                    pick.get("target").is_some_and(|target| {
                        matches!(kind(target), Some("face" | "edge" | "body"))
                            && *pick == json!({"target": target, "resolved": [target]})
                    })
                };
                let mut stated = false;
                picks.retain_mut(|pick| {
                    if proven(pick) {
                        if let Some(fields) = pick.as_object_mut() {
                            fields.insert("target".to_owned(), json!({"kind":"native","value":{}}));
                        }
                        return !std::mem::replace(&mut stated, true);
                    }
                    if pick.pointer("/resolution/reason").and_then(Value::as_str)
                        == Some(super::native_picks::DISAGREEMENT)
                    {
                        if let Some(fields) = pick.as_object_mut() {
                            fields.remove("resolution");
                        }
                    }
                    true
                });
            }
            fields.values_mut().for_each(state_picks);
        }
        Value::Array(rows) => rows.iter_mut().for_each(state_picks),
        _ => {}
    }
}

#[cfg(test)]
mod reason_tests {
    use super::*;

    #[test]
    fn labels_are_bounded_ascii_kinds() {
        for label in [
            "sldprt:synthetic_kind-1.0",
            "synthetic family",
            &"a".repeat(64),
        ] {
            assert_eq!(
                kind_reason("stop", Some(label)),
                format!("stop (\"{label}\")")
            );
        }
        for label in ["", " ", "a/b", "a\n", "a\t", "a\"b", "é", &"a".repeat(65)] {
            assert_eq!(kind_reason("stop", Some(label)), "stop");
        }
        assert_eq!(kind_reason("stop", None), "stop");
    }
}
