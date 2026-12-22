//! FreeCAD shape binders of a datum plane. The design layer states a binder as a linked copy of
//! stored geometry. A copy of a construction plane holds no solid, so the history keeps it as the
//! construction helper the mapper knows, not as a base feature that imports a body.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::json::{kind, payload, text};

/// The option a `ShapeBinder` states. Every other binder option belongs to a `SubShapeBinder`.
const TRACE_SUPPORT: &str = "fcstd:TraceSupport";

/// The helper row and dependency of the `stored` operation of `feature`, where it is a FreeCAD
/// binder whose one source is a datum plane. `features` are the design's features by id.
pub(super) fn project(
    stored: &Value,
    feature: &str,
    features: &BTreeMap<String, Value>,
) -> Option<(Value, Vec<String>)> {
    // The link's fields sit beside the origin's kind.
    let origin = stored.get("origin")?;
    if !feature.starts_with("fcstd:") || kind(origin) != Some("linked") {
        return None;
    }
    let picks = origin.pointer("/source/picks")?;
    if kind(picks) != Some("named") {
        return None;
    }
    let mut sources = payload(picks).as_array()?.iter().map(source);
    let first = sources.next()??;
    if !sources.all(|other| other == Some(first)) || !is_datum_plane(features.get(first)?) {
        return None;
    }
    let empty = |key: &str| {
        stored
            .get(key)
            .and_then(Value::as_object)
            .is_none_or(serde_json::Map::is_empty)
    };
    let options = stored.get("native_options").and_then(Value::as_object);
    let shape = options.is_none_or(|options| options.keys().all(|key| key == TRACE_SUPPORT))
        && empty("source_settings")
        && origin.get("associative").is_none_or(Value::is_null);
    let trace_support = options
        .and_then(|options| options.get(TRACE_SUPPORT))
        .is_some_and(|option| {
            option.pointer("/value/value").and_then(Value::as_bool) != Some(false)
        });
    Some((
        json!({"kind":"binder","value":{
            "sources":[{"target":{"feature":first}}],
            "construction":{
                "kind": if shape { "shape" } else { "sub_shape" },
                "trace_support": trace_support,
            },
        }}),
        vec![first.to_owned()],
    ))
}

/// The feature one pick reads: a datum, a feature's result, or a sub-element within a feature.
fn source(pick: &Value) -> Option<&str> {
    let target = pick.get("target")?;
    match kind(target)? {
        "datum" => text(payload(target), "feature"),
        "feature" | "feature_result" => payload(target).as_str(),
        "native" => {
            let within = payload(target).get("within")?;
            (kind(within) == Some("feature"))
                .then(|| payload(within).as_str())
                .flatten()
        }
        _ => None,
    }
}

fn is_datum_plane(feature: &Value) -> bool {
    feature
        .pointer("/definition/operation")
        .is_some_and(|operation| {
            kind(operation) == Some("datum")
                && operation
                    .pointer("/value/element/kind")
                    .and_then(Value::as_str)
                    == Some("plane")
        })
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;

    const BINDER: &str = "fcstd:design:feature#Binder";
    const PLANE: &str = "fcstd:design:feature#Plane";

    fn features(element: &str) -> BTreeMap<String, Value> {
        BTreeMap::from([(
            PLANE.to_owned(),
            json!({"definition":{"operation":{"kind":"datum","value":{
                "element":{"kind":element}}}}}),
        )])
    }

    fn stored(options: Value, associative: Option<bool>) -> Value {
        let mut origin = json!({"kind":"linked","source":{"at":{"kind":"input"},
            "picks":{"kind":"named","value":[{"target":{"kind":"native","value":{
                "within":{"kind":"feature","value":PLANE}}}}]}}});
        if let (Some(state), Some(fields)) = (associative, origin.as_object_mut()) {
            fields.insert("associative".into(), json!(state));
        }
        json!({"bodies":[],"origin":origin,"native_options":options,"source_settings":{}})
    }

    #[test]
    fn a_shape_binder_of_a_datum_plane_is_a_helper_that_depends_on_the_plane() {
        let (row, dependencies) =
            project(&stored(json!({}), None), BINDER, &features("plane")).unwrap_or_default();
        assert_eq!(row["kind"], "binder");
        assert_eq!(row["value"]["construction"]["kind"], "shape");
        assert_eq!(row["value"]["construction"]["trace_support"], false);
        assert_eq!(row["value"]["sources"][0]["target"]["feature"], PLANE);
        assert_eq!(dependencies, [PLANE]);
    }

    #[test]
    fn sub_shape_options_keep_a_binder_from_reading_as_a_shape_binder() {
        let options = json!({"fcstd:Relative":{"kind":"bool",
            "value":{"kind":"literal","value":true}}});
        for stored in [stored(options, None), stored(json!({}), Some(true))] {
            let (row, _) = project(&stored, BINDER, &features("plane")).unwrap_or_default();
            assert_eq!(row["value"]["construction"]["kind"], "sub_shape");
        }
    }

    #[test]
    fn other_linked_copies_are_left_as_stored_geometry() {
        let stored = stored(json!({}), None);
        assert!(project(&stored, BINDER, &features("frame")).is_none());
        assert!(project(&stored, BINDER, &BTreeMap::new()).is_none());
        assert!(project(&stored, "f3d:design:feature#1", &features("plane")).is_none());
    }
}
