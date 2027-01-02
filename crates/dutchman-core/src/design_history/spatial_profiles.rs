//! Spatial profile chains retain a source-stated frame, never an inferred plane.
use super::json::{kind, payload, rows, text};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// What an extrude's picks state: one of a 3D sketch's own profiles, or a boundary the picks
/// cut from its curves.
enum Selected {
    Profiles {
        sketch: String,
        owner: String,
        index: usize,
    },
    Pieces {
        owner: String,
        value: Value,
    },
}
type Projection = Result<(Value, Vec<String>), String>;
#[derive(Default)]
pub(super) struct Profiles {
    pub(super) sketches: BTreeMap<String, Vec<Value>>,
    features: BTreeMap<String, Result<Selected, String>>,
    uses: usize,
}
impl Profiles {
    pub(super) fn new(design: &Value) -> Self {
        let entities: BTreeMap<_, _> = rows(design, "spatial_sketch_entities")
            .filter_map(|e| Some((text(e, "id")?, e)))
            .collect();
        let sketches: BTreeMap<_, _> = rows(design, "spatial_sketches")
            .filter_map(|s| Some((text(s, "id")?, s)))
            .collect();
        let mut result = Self::default();
        for feature in rows(design, "features") {
            let Some(operation) = feature
                .pointer("/definition/operation")
                .filter(|o| kind(o) == Some("extrude"))
            else {
                continue;
            };
            let operation = payload(operation);
            let Some(selection) = operation.get("profile") else {
                continue;
            };
            let picks = selection
                .pointer("/picks/value")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            if !picks.iter().any(|p| {
                p.pointer("/target/kind").and_then(Value::as_str) == Some("spatial_sketch_entity")
            }) {
                continue;
            }
            let Some(id) = text(feature, "id") else {
                continue;
            };
            if let Some(pieces) = super::spatial_pieces::profile(design, selection) {
                let selected = pieces.and_then(|(sketch, value)| {
                    let owner = sketches
                        .get(sketch.as_str())
                        .and_then(|s| text(s, "owner"))
                        .ok_or("its spatial profile owner is missing")?;
                    Ok(Selected::Pieces {
                        owner: owner.to_owned(),
                        value,
                    })
                });
                result.features.insert(id.to_owned(), selected);
                continue;
            }
            let parsed = (|| -> Result<_, String> {
                if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input")
                    || selection.get("native").is_some()
                    || selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named")
                    || picks.is_empty()
                    || picks.len() > 2048
                {
                    return Err("its spatial profile is not a bounded input chain".into());
                }
                let mut owner = None;
                let mut used = BTreeSet::new();
                let mut boundary = Vec::new();
                for pick in picks {
                    if pick.as_object().is_none_or(|o| o.len() != 1)
                        || pick.pointer("/target/kind").and_then(Value::as_str)
                            != Some("spatial_sketch_entity")
                    {
                        return Err(
                            "its spatial profile mixes selection kinds or orientations".into()
                        );
                    }
                    let entity = pick
                        .pointer("/target/value")
                        .and_then(Value::as_str)
                        .and_then(|id| entities.get(id))
                        .ok_or("its spatial profile entity is missing")?;
                    let sketch =
                        text(entity, "sketch").ok_or("its spatial profile has no sketch")?;
                    if owner.is_some_and(|old| old != sketch)
                        || !used.insert(text(entity, "id").ok_or("its spatial curve has no id")?)
                    {
                        return Err("its spatial profile repeats curves or spans sketches".into());
                    }
                    owner = Some(sketch);
                    boundary.push(json!({"entity":entity.get("id")}));
                }
                let sketch = owner.ok_or("its spatial profile has no sketch")?;
                let producer = sketches
                    .get(sketch)
                    .and_then(|s| text(s, "owner"))
                    .ok_or("its spatial profile owner is missing")?;
                let origin = operation
                    .get("origin")
                    .filter(|o| kind(o) == Some("plane"))
                    .ok_or("its spatial profile needs a source-stated plane")?;
                let frame = super::extent::plane(payload(origin))?;
                Ok((
                    sketch.to_owned(),
                    producer.to_owned(),
                    json!({"origin":frame.get("origin"),
                    "normal":frame.get("normal"),"u_axis":frame.get("u_axis"),"boundary":boundary}),
                ))
            })();
            let selected = parsed.and_then(|(sketch, owner, row)| {
                let profiles = result.sketches.entry(sketch.clone()).or_default();
                let index = profiles
                    .iter()
                    .position(|p| *p == row)
                    .unwrap_or(profiles.len());
                if index == profiles.len() {
                    let count = row
                        .get("boundary")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len);
                    let total = result
                        .uses
                        .checked_add(count)
                        .filter(|n| *n <= 100_000)
                        .ok_or("its spatial profile inventory exceeds the projection limit")?;
                    if profiles.len() >= 2048 {
                        return Err("its spatial sketch has too many profile frames".into());
                    }
                    result.uses = total;
                    profiles.push(row);
                }
                Ok(Selected::Profiles {
                    sketch,
                    owner,
                    index,
                })
            });
            result.features.insert(id.to_owned(), selected);
        }
        result
    }
    pub(super) fn selection(&self, feature: &str, plan: &super::Plan) -> Option<Projection> {
        self.features.get(feature).map(|selected| {
            let selected = selected.as_ref().map_err(Clone::clone)?;
            let owner = match &selected {
                Selected::Profiles { owner, .. } | Selected::Pieces { owner, .. } => owner,
            };
            if plan.positions.get(owner.as_str()).zip(plan.positions.get(feature))
                .is_none_or(|(a,b)| a >= b) || plan.owners.get(owner) != plan.owners.get(feature)
            { return Err("its spatial sketch is not available before the extrude".into()); }
            let value = match selected {
                Selected::Profiles { sketch, index, .. } =>
                    json!({"kind":"spatial_sketch_profiles","value":{"sketch":sketch,"profiles":[index]}}),
                Selected::Pieces { value, .. } => value.clone(),
            };
            Ok((value, vec![owner.clone()]))
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use crate::design_history::tests::{design_only, feature, feature_id};
    fn design() -> Value {
        let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[
            {"target":{"kind":"spatial_sketch_entity","value":"test:design:spatial-sketch-entity#1"}},
            {"target":{"kind":"spatial_sketch_entity","value":"test:design:spatial-sketch-entity#2"}}]}});
        let op = json!({"kind":"extrude","value":{"profile":selection,
            "direction":{"kind":"profile_normal"},"origin":{"kind":"plane","value":{
                "inputs":[],"after":[],"resolved_in":{},"resolved":{"origin":{"x":0.0,"y":0.0,"z":0.0},
                    "normal":{"x":0.0,"y":0.0,"z":1.0},"x_axis":{"x":1.0,"y":0.0,"z":0.0}}}},
            "span":{"kind":"between","start":{"kind":"at_origin"},"end":{"kind":"amount","value":{"kind":"literal","value":10.0}}},
            "output":{"body":{"kind":"solid"},"boolean":{"kind":"new_body"}},"native_options":{},"source_settings":{}}});
        let _: cadmpeg_ir::design::feature::FeatureOperation =
            serde_json::from_value(op.clone()).unwrap();
        let ir = design_only(
            vec![
                feature(
                    1,
                    "Rail",
                    json!({"kind":"spatial_sketch","value":"test:design:spatial-sketch#1"}),
                ),
                feature(2, "Block", op),
            ],
            Vec::new(),
            None,
        );
        let mut design = serde_json::to_value(&ir.design).unwrap();
        design["spatial_sketches"] =
            json!([{"id":"test:design:spatial-sketch#1","owner":feature_id(1)}]);
        design["spatial_sketch_entities"] = json!((1..=2)
            .map(
                |i| json!({"id":format!("test:design:spatial-sketch-entity#{i}"),
            "sketch":"test:design:spatial-sketch#1"})
            )
            .collect::<Vec<_>>());
        design
    }
    #[test]
    fn profiles_need_a_stated_frame_unique_chain_and_earlier_owner() {
        let design = design();
        let plan = super::super::Plan::new(&design).unwrap();
        let index = Profiles::new(&design);
        let (selected, deps) = index.selection(&feature_id(2), &plan).unwrap().unwrap();
        assert_eq!(selected["value"]["profiles"], json!([0]));
        assert_eq!(deps, vec![feature_id(1)]);
        assert_eq!(
            index.sketches["test:design:spatial-sketch#1"][0]["boundary"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        for case in ["unstated plane", "duplicate curve", "later owner"] {
            let mut changed = design.clone();
            match case {
                "unstated plane" => {
                    changed["features"][1]["definition"]["operation"]["value"]["origin"] =
                        json!({"kind":"profile_plane"})
                }
                "duplicate curve" => {
                    changed["features"][1]["definition"]["operation"]["value"]["profile"]["picks"]
                        ["value"][1] = changed["features"][1]["definition"]["operation"]["value"]
                        ["profile"]["picks"]["value"][0]
                        .clone()
                }
                _ => changed["spatial_sketches"][0]["owner"] = json!(feature_id(2)),
            }
            let plan = super::super::Plan::new(&changed).unwrap();
            assert!(
                Profiles::new(&changed)
                    .selection(&feature_id(2), &plan)
                    .unwrap()
                    .is_err(),
                "{case}"
            );
        }
    }
}
