//! Picks of faces in other components, named by where those components lie.
//!
//! A design states such a pick with the place of the other component and the surface the face
//! lies on, and not which face that is. The face is found here in the whole design, before its
//! components are read each on its own: a component's own history holds the bodies its picks
//! name, and only those.

use std::collections::BTreeMap;

use cadmpeg_ir::geometry::SolvedSurfaceGeometry;
use cadmpeg_ir::products::Occurrence;
use cadmpeg_ir::CadIr;
use serde_json::{json, Value};

use super::json::{at_input, kind};
use super::states::StateIndex;
use crate::placement::{compose, Placement3x4, IDENTITY};

/// The most occurrences a design states whose picks are read here.
const MAX_OCCURRENCES: usize = 100_000;

/// Names the face of each pick that leads to a component lying exactly as the picking one does,
/// and takes the place off it. The surface the pick states is then in the picking component's
/// own coordinates. A pick in any other place keeps naming it, as does one whose surface is not
/// that of one face alone, and one whose place at the time of the pick differs from the stored
/// one.
pub(crate) fn name_faces(ir: &mut CadIr) {
    if ir.model.occurrences.len() > MAX_OCCURRENCES {
        return;
    }
    let mut named = Vec::new();
    {
        let placed: BTreeMap<&str, &Occurrence> = ir
            .model
            .occurrences
            .iter()
            .map(|occurrence| (occurrence.id.as_str(), occurrence))
            .collect();
        let states = std::cell::OnceCell::new();
        for (at, feature) in ir.design.features.iter().enumerate() {
            let Ok(mut definition) = serde_json::to_value(&feature.definition) else {
                continue;
            };
            let moved = definition
                .pointer("/operation/value/native_options")
                .and_then(Value::as_object)
                .is_some_and(|options| options.keys().any(|key| key.ends_with("Placement")));
            if moved {
                continue;
            }
            let face = |surface: &Value| {
                let states = states.get_or_init(|| StateIndex::new(ir));
                let surface: SolvedSurfaceGeometry =
                    serde_json::from_value(surface.clone()).ok()?;
                states.input_face_on(feature.id.as_str(), &surface)
            };
            if name_in(&mut definition, &placed, &face, 0) {
                if let Ok(definition) = serde_json::from_value(definition) {
                    named.push((at, definition));
                }
            }
        }
    }
    for (at, definition) in named {
        if let Some(feature) = ir.design.features.get_mut(at) {
            feature.definition = definition;
        }
    }
}

/// Names the picks of the selections in `value`, and tells whether it named any.
fn name_in(
    value: &mut Value,
    placed: &BTreeMap<&str, &Occurrence>,
    face: &dyn Fn(&Value) -> Option<String>,
    depth: usize,
) -> bool {
    if depth > 64 {
        return false;
    }
    if value.get("at").is_some_and(|at| at_input(at, None)) {
        if let Some(picks) = value
            .pointer_mut("/picks/value")
            .and_then(Value::as_array_mut)
        {
            return picks
                .iter_mut()
                .fold(false, |any, pick| name_pick(pick, placed, face) || any);
        }
    }
    let mut any = false;
    let mut children = |child: &mut Value| any |= name_in(child, placed, face, depth + 1);
    match value {
        Value::Object(fields) => fields.values_mut().for_each(&mut children),
        Value::Array(rows) => rows.iter_mut().for_each(&mut children),
        _ => {}
    }
    any
}

fn name_pick(
    pick: &mut Value,
    placed: &BTreeMap<&str, &Occurrence>,
    face: &dyn Fn(&Value) -> Option<String>,
) -> bool {
    if pick.get("target").and_then(kind) != Some("native")
        || !pick
            .get("context")
            .is_some_and(|context| leads_home(context, placed))
    {
        return false;
    }
    let found = if pick.get("resolved").is_some_and(|rows| !rows.is_null()) {
        None
    } else {
        match pick.pointer("/witness/surface").and_then(face) {
            Some(id) => Some(json!([{"kind": "face", "value": id}])),
            None => return false,
        }
    };
    let Some(fields) = pick.as_object_mut() else {
        return false;
    };
    fields.remove("context");
    if let Some(found) = found {
        fields.insert("resolved".into(), found);
    }
    true
}

/// Whether the place `context` leads to is that of the component that states it.
fn leads_home(context: &Value, placed: &BTreeMap<&str, &Occurrence>) -> bool {
    let along = |path: &Value| -> Option<Placement3x4> {
        let steps = path.as_array().filter(|steps| steps.len() <= 64)?;
        steps.iter().try_fold(IDENTITY, |outer, step| {
            if step
                .get("configuration")
                .is_some_and(|stated| !stated.is_null())
                || step.pointer("/occurrence/kind").and_then(Value::as_str) != Some("occurrence")
            {
                return None;
            }
            let id = step.pointer("/occurrence/value").and_then(Value::as_str)?;
            let row = placed.get(id).filter(|row| row.overrides.is_empty())?;
            let inner = serde_json::to_value(row.transform?).ok()?;
            Some(compose(&outer, &serde_json::from_value(inner).ok()?))
        })
    };
    let value = context.get("value");
    let (own, target) = match context.get("kind").and_then(Value::as_str) {
        Some("occurrence") => (Some(IDENTITY), value.and_then(along)),
        Some("in_context") => (
            // Without its own place the component's coordinates are not known.
            value.and_then(|value| value.get("own")).and_then(along),
            // Without a path the target lies in the assembly itself.
            value
                .and_then(|value| value.get("target"))
                .filter(|path| !path.is_null())
                .map_or(Some(IDENTITY), along),
        ),
        _ => return false,
    };
    own.zip(target).is_some_and(|(own, target)| {
        own.iter()
            .flatten()
            .zip(target.iter().flatten())
            .all(|(a, b)| (a - b).abs() <= SAME_PLACE)
    })
}

/// How far the numbers of two equal placements may lie apart: rounding only.
const SAME_PLACE: f64 = 1e-12;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_pick_in_the_same_place_on_one_face_is_named() {
        let rows: Vec<Occurrence> = [("near", 5.0), ("same", 5.0), ("far", 6.0)]
            .iter()
            .map(|(id, x)| {
                serde_json::from_value(json!({"id": format!("test:model:occurrence#{id}"),
                    "prototype": "test:model:component#part", "overrides": [],
                    "transform": [[1.0,0.0,0.0,x],[0.0,1.0,0.0,0.0],[0.0,0.0,1.0,0.0]]}))
                .unwrap()
            })
            .collect();
        let placed = rows.iter().map(|row| (row.id.as_str(), row)).collect();
        let path = |id: &str| {
            json!([{"occurrence": {"kind": "occurrence",
                "value": format!("test:model:occurrence#{id}")}}])
        };
        let named = |own: Value, target: Value, surface: &str| {
            let context = json!({"kind": "in_context", "value": {"own": own, "target": target}});
            let stated = json!({"faces": {"at": {"kind": "input"}, "picks": {"kind": "named",
                "value": [{"target": {"kind": "native", "value": {}}, "context": context,
                    "witness": {"curves": [], "surface": surface}}]}}});
            let mut read = stated.clone();
            let face = |surface: &Value| (surface == "one").then(|| "face".to_owned());
            let any = name_in(&mut read, &placed, &face, 0);
            let pick = &read["faces"]["picks"]["value"][0];
            if any {
                assert!(pick.get("context").is_none());
                assert_eq!(pick["resolved"], json!([{"kind": "face", "value": "face"}]));
            } else {
                assert_eq!(read, stated);
            }
            any
        };
        assert!(named(path("near"), path("same"), "one"));
        assert!(!named(path("near"), path("same"), "several"));
        assert!(!named(path("near"), path("far"), "one"));
        assert!(
            !named(path("near"), Value::Null, "one"),
            "the assembly's place"
        );
        assert!(named(json!([]), Value::Null, "one"));
        assert!(
            !named(Value::Null, Value::Null, "one"),
            "an unknown own place"
        );
        assert!(!named(path("near"), path("missing"), "one"));
    }
}
