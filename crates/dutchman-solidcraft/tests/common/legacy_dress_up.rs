//! Translate synthetic dress-up and repetition rows into current design operands.
use serde_json::{json, Value};

use super::{lit, resolved};

fn qualified_body(value: &Value) -> Value {
    match value.as_str() {
        Some(id) if !id.contains('#') => json!(format!("test:historical:body#{id}")),
        _ => value.clone(),
    }
}

// Current entity picks carry the source-resolved input entity.
fn picks(ids: &[Value], kind: &str) -> Value {
    let rows: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| if matches!(kind, "body" | "face" | "edge") {
            json!({"target":{"kind":"entity","value":{"kind":"generated","value":{"kind":kind,"feature":super::super::feature_id(1),"index":index}}},"resolved":[{"kind":kind,"value":id}]})
        } else {
            json!({"target":{"kind":kind,"value":id}})
        })
        .collect();
    json!({"at":{"kind":"input"},"picks":{"kind":"named","value":rows}})
}

pub(super) fn selection(value: &Value, kind: &str) -> Option<Value> {
    let plural = if kind == "body" {
        "bodies".to_owned()
    } else {
        format!("{kind}s")
    };
    if matches!(
        value.get("kind")?.as_str()?,
        "unresolved" | "native" | "native_set"
    ) {
        return Some(json!({"at":{"kind":"input"},"picks":{"kind":"unread"}}));
    }
    if kind == "edge" && value.get("kind")?.as_str()? == "generated" {
        let rows: Option<Vec<_>> = value.pointer("/value/edges")?.as_array()?.iter().map(|edge| Some(json!({"target":{"kind":"native","value":{}},"native":{"codec":"synthetic","value":{"kind":"text","value":edge.get("local_id")?}}}))).collect();
        return Some(json!({"at":{"kind":"input"},"picks":{"kind":"named","value":rows?}}));
    }
    if kind == "body" && value.get("kind")?.as_str()? == "generated" {
        let bodies = value.pointer("/value/bodies")?.as_array()?;
        let producer = bodies.first()?.get("feature")?;
        if bodies
            .iter()
            .any(|body| body.get("feature") != Some(producer))
        {
            return None;
        }
        let rows: Option<Vec<_>> = bodies
            .iter()
            .enumerate()
            .map(|(index, body)| {
                Some(json!({
                    "target":{"kind":"entity","value":{"kind":"generated","value":{"kind":"body","feature":body.get("feature")?,"index":index}}},
                    "resolved":[{"kind":"body","value":qualified_body(body.get("local_id")?)}]
                }))
            })
            .collect();
        return Some(
            json!({"at":{"kind":"pinned","value":{"kind":"after","value":{"kind":"feature","value":producer}}},
            "picks":{"kind":"named","value":rows?}}),
        );
    }
    if value["kind"] == "resolved_set" {
        return super::body::selection(value, kind);
    }
    let ids = match value.get("kind")?.as_str()? {
        "historical" | "resolved" => value.get("value")?.get(&plural)?.as_array()?,
        name if name == plural => value.get("value")?.as_array()?,
        _ => return None,
    };
    let mut selected = picks(ids, kind);
    if let Some(at) = value.pointer("/value/test_selection_at") {
        selected["at"] = at.clone();
    }
    if kind == "body" && value["kind"] == "historical" {
        for pick in selected["picks"]["value"].as_array_mut()? {
            pick["target"] = json!({"kind":"feature_result","value":super::super::feature_id(1)});
        }
    }
    Some(selected)
}

// A final-body face pick does not claim membership of the feature's input.
fn faces(value: &Value) -> Option<Value> {
    let mut selected = selection(value, "face")?;
    if value.get("kind")?.as_str()? == "faces" {
        selected["at"] = json!({"kind":"current"});
    }
    Some(selected)
}

pub(super) fn operation(kind: &str, value: &Value) -> Option<Value> {
    let mut out = match kind {
        "fillet" | "chamfer" => {
            let mut sets = Vec::new();
            for group in value.get("groups")?.as_array()? {
                let edges = selection(group.get("edges")?, "edge")?;
                let dimension = group.get(if kind == "fillet" { "radius" } else { "spec" })?;
                let size = match dimension.get("kind")?.as_str()? {
                    "constant" => {
                        json!({"kind":"radius","value":lit(dimension.get("radius")?.clone())})
                    }
                    "chordal" => {
                        json!({"kind":"chord","value":lit(dimension.get("chord_length")?.clone())})
                    }
                    "distance" => {
                        json!({"kind":"distance","value":lit(dimension.get("distance")?.clone())})
                    }
                    "two_distances" => {
                        json!({"kind":"distances","value":{"first":lit(dimension.get("first")?.clone()),"second":lit(dimension.get("second")?.clone())}})
                    }
                    "distance_angle" => {
                        json!({"kind":"distance_angle","value":{"distance":lit(dimension.get("distance")?.clone()),"angle":lit(dimension.get("angle")?.clone())}})
                    }
                    "asymmetric" => {
                        json!({"kind":"offsets","value":{"first":lit(dimension.get("offset_one")?.clone()),"second":lit(dimension.get("offset_two")?.clone())}})
                    }
                    "unresolved" => json!({"kind":"native","value":"unresolved radius"}),
                    "variable" => {
                        let points: Option<Vec<_>> = dimension.get("points")?.as_array()?.iter().map(|point| Some(json!({"at":{"kind":"parameter","value":{"along":{"kind":"chain"},"fraction":lit(point.get("parameter")?.clone())}},"value":lit(point.get("radius")?.clone())}))).collect();
                        json!({"kind":"variable","value":{"points":points?}})
                    }
                    _ => return None,
                };
                // Dimension-refusal fixtures need a typed selection even when no edge
                // identity is available in the current design selection vocabulary.
                let edges = if kind == "fillet"
                    && matches!(dimension.get("kind")?.as_str()?, "variable" | "asymmetric")
                {
                    json!({"at":{"kind":"input"},"picks":{"kind":"unread"}})
                } else {
                    edges
                };
                let mut set = if kind == "fillet" {
                    json!({"kind":"edges","edges":edges,"section":{"size":size},"hold":[null,null]})
                } else {
                    json!({"edges":edges,"size":size,"flip":lit(value.get("flip_direction").cloned().unwrap_or(json!(false)))})
                };
                if kind == "fillet" {
                    if let Some(weight) = group.get("tangency_weight") {
                        set["section"]["weight"] = lit(weight.clone());
                    }
                }
                sets.push(set);
            }
            json!({"sets":sets,"controls":{"corners":[],"limits":[],"transitions":[]}})
        }
        "draft" => {
            let plane = faces(value.pointer("/anchor/plane")?)?;
            let outward = value.get("outward")?.as_bool()?;
            let angle = value.get("angle")?.as_f64()?.abs();
            let neutral = json!({"inputs":[{"reference":{"kind":"picks","value":plane}}],"after":[],"resolved_in":{}});
            let mut pull = json!({"inputs":[{"role":{"subject":"whole","relation":{"kind":"perpendicular"}},"reference":{"kind":"built","value":{"kind":"plane","inputs":neutral["inputs"],"after":[],"resolved_in":{}}},"reversed":outward}],"after":[],"resolved_in":{}});
            if let Some(direction) = value.pointer("/anchor/pull/direction") {
                pull = resolved(direction.clone());
            }
            let angle_kind = if value.get("second_side").is_some() {
                "symmetric"
            } else {
                "one"
            };
            json!({"sets":[{"faces":faces(value.get("faces")?)?,"angle":{"kind":angle_kind,"value":lit(json!(angle))}}],"neutral":neutral,"pull":pull})
        }
        "shell" => {
            let thickness = if value["mode"] == "both_sides" {
                json!({"kind":"symmetric","value":lit(value.get("thickness")?.clone())})
            } else {
                // A source that does not say which way the wall grows states no direction.
                let side = match value.get("outward").and_then(Value::as_bool) {
                    Some(true) => json!({"kind":"outside"}),
                    Some(false) => json!({"kind":"inside"}),
                    None => json!({"kind":"native","value":"unresolved"}),
                };
                json!({"kind":"one_side","value":{"value":lit(value.get("thickness")?.clone()),"side":side}})
            };
            json!({"removed":faces(value.get("removed_faces")?)?,"faces":[],"thickness":thickness})
        }
        "move_face" if value.pointer("/motion/kind")?.as_str()? == "offset" => {
            json!({"sets":[{"faces":faces(value.get("faces")?)?,"distance":lit(value.pointer("/motion/distance")?.clone())}],"result":{"kind":"move"}})
        }
        "pattern" => {
            let seeds = value.get("seeds")?.as_array()?;
            let seed_kind = seeds.first()?.get("kind")?.as_str()?;
            let seed = match seed_kind {
                "feature" => {
                    let mut rows = Vec::new();
                    for seed in seeds {
                        if seed["kind"] == "feature" {
                            rows.push(
                                json!({"target":{"kind":"feature_result","value":seed["value"]}}),
                            );
                        } else {
                            let selection = selection(seed.get("value")?, "body")?;
                            rows.extend(selection["picks"]["value"].as_array()?.iter().cloned());
                        }
                    }
                    json!({"kind":"features","features":{"at":{"kind":"input"},"picks":{"kind":"named","value":rows}}})
                }
                "bodies" if seeds.len() == 1 => {
                    json!({"kind":"bodies","bodies":selection(seeds.first()?.get("value")?,"body")?})
                }
                "faces" => {
                    let mut faces = selection(seeds.first()?.get("value")?, "face")?;
                    faces["kind"] = json!("faces");
                    faces
                }
                _ => return None,
            };
            json!({"seeds":seed,"layout":layout(value.get("pattern")?)?,"instances":{"kind":"implicit","value":[]}})
        }
        _ => return None,
    };
    out["native_options"] = json!({});
    out["source_settings"] = json!({});
    Some(json!({"kind":if kind == "move_face" {"offset"} else {kind},"value":out}))
}

fn run(value: &Value) -> Option<Value> {
    let mut run = json!({"spacing":{"kind":"pitch","value":{"count":lit(value.get("count")?.clone()),"pitch":lit(value.get("spacing")?.clone())}},"increments":[]});
    if value.get("symmetric").and_then(Value::as_bool) == Some(true) {
        run["sides"] = json!({"kind":"symmetric","value":{"count":"total"}});
    }
    Some(json!({"direction":resolved(value.get("direction")?.clone()),"run":run}))
}

fn layout(value: &Value) -> Option<Value> {
    let body = match value.get("kind")?.as_str()? {
        "linear" => {
            let mut body = json!({"first":run(value)?});
            if let Some(second) = value.get("second") {
                body["second"] = run(second)?;
            }
            body
        }
        "linear_offsets" | "circular_angles" => {
            let linear = value["kind"] == "linear_offsets";
            let offsets = value
                .get(if linear { "offsets" } else { "angles" })?
                .as_array()?;
            let gaps: Option<Vec<_>> = offsets
                .windows(2)
                .map(|pair| Some(lit(json!(pair[1].as_f64()? - pair[0].as_f64()?))))
                .collect();
            let run = json!({"spacing":{"kind":"list","value":gaps?},"increments":[]});
            return Some(if linear {
                json!({"kind":"linear","value":{"first":{"direction":resolved(value.get("direction")?.clone()),"run":run}}})
            } else {
                json!({"kind":"circular","value":{"axis":resolved(json!({"origin":value.get("axis_origin")?,"direction":value.get("axis_dir")?})),"angular":run}})
            });
        }
        "unresolved" => return Some(json!({"kind":"native","value":value.get("form")?})),
        "circular" => {
            let count = value.get("count")?.clone();
            let angle = value.get("angle")?.as_f64()?;
            let spacing = if (angle - std::f64::consts::TAU).abs() < 1e-9 {
                json!({"kind":"fit","value":{"count":lit(count)}})
            } else {
                json!({"kind":"span","value":{"count":lit(count),"span":lit(json!(angle))}})
            };
            json!({"axis":resolved(json!({"origin":value.get("axis_origin")?,"direction":value.get("axis_dir")?})),"angular":{"spacing":spacing,"increments":[]}})
        }
        "mirror" => {
            let normal = value.get("plane_normal")?;
            let [x, y, z] = [
                normal.get("x")?.as_f64()?,
                normal.get("y")?.as_f64()?,
                normal.get("z")?.as_f64()?,
            ];
            let axis = if x.abs() < z.abs() {
                [0.0, -z, y]
            } else {
                [-y, x, 0.0]
            };
            let length = axis[0].hypot(axis[1]).hypot(axis[2]);
            if length == 0.0 {
                return None;
            }
            json!({"plane":resolved(json!({"origin":value.get("plane_origin")?,"normal":normal,
                "x_axis":{"x":axis[0]/length,"y":axis[1]/length,"z":axis[2]/length}}))})
        }
        "curve_driven" => {
            let path = match value.get("path") {
                Some(path) if path["kind"] == "sketch" => {
                    super::profile(path.get("value")?.as_str()?)
                }
                Some(path) if path["kind"] == "sketch_curves" => {
                    let picks: Vec<_> = path["value"]["curves"]
                        .as_array()?
                        .iter()
                        .map(|id| json!({"target":{"kind":"sketch_entity","value":id}}))
                        .collect();
                    json!({"at":{"kind":"input"},"picks":{"kind":"named","value":picks}})
                }
                Some(_) => json!({"at":{"kind":"input"},"picks":{"kind":"unread"}}),
                None => json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[]}}),
            };
            return Some(
                json!({"kind":"path","value":{"path":path,"run":{"spacing":{"kind":"pitch","value":{"count":lit(value.get("count")?.clone()),"pitch":lit(value.get("spacing")?.clone())}},"increments":[]}}}),
            );
        }
        "scale" => {
            let center = match value.pointer("/center/kind")?.as_str()? {
                "first_seed_centroid" => json!({"kind":"centroid"}),
                _ => return None,
            };
            return Some(
                json!({"kind":"scale","value":{"center":center,"factor":lit(value.get("final_factor")?.clone()),"count":lit(value.get("count")?.clone())}}),
            );
        }
        "composite" => {
            let stages: Option<Vec<_>> = value
                .get("stages")?
                .as_array()?
                .iter()
                .map(|stage| layout(stage.get("pattern")?))
                .collect();
            return Some(json!({"kind":"composite","value":stages?}));
        }
        _ => return None,
    };
    Some(json!({"kind":value.get("kind")?,"value":body}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unresolved_face_seeds_use_the_typed_selection_shape() {
        let row = operation("pattern", &json!({
            "seeds":[{"kind":"faces","value":{"kind":"native","value":"face"}}],
            "pattern":{"kind":"scale","center":{"kind":"first_seed_centroid"},"final_factor":2.0,"count":3}
        })).unwrap();
        let _: cadmpeg_ir::design::feature::FeatureOperation =
            serde_json::from_value(row.clone()).unwrap();
        assert_eq!(row["value"]["seeds"]["kind"], "faces");
        assert_eq!(row["value"]["seeds"]["picks"]["kind"], "unread");
    }

    #[test]
    fn body_seeds_and_refused_scale_layout_remain_typed() {
        let row = operation("pattern", &json!({
            "seeds":[{"kind":"bodies","value":{"kind":"bodies","value":["test:geometry:body#1"]}}],
            "pattern":{"kind":"scale","center":{"kind":"first_seed_centroid"},"final_factor":2.0,"count":10001}
        })).unwrap();
        let _: cadmpeg_ir::design::feature::FeatureOperation =
            serde_json::from_value(row.clone()).unwrap();
        assert_eq!(row["value"]["seeds"]["kind"], "bodies");
        assert_eq!(row["value"]["layout"]["kind"], "scale");
        assert_eq!(row["value"]["layout"]["value"]["count"], lit(json!(10001)));
    }

    #[test]
    fn dress_up_rows_deserialize_as_current_cadmpeg_operations() {
        let edges =
            json!({"kind":"historical","value":{"state":"input","edges":["test:geometry:edge#1"]}});
        let faces =
            json!({"kind":"historical","value":{"state":"input","faces":["test:geometry:face#1"]}});
        let fillet = operation(
            "fillet",
            &json!({"groups":[{"edges":edges,"radius":{"kind":"constant","radius":1.0}}]}),
        )
        .unwrap();
        let _: cadmpeg_ir::design::ops::dressup::Fillet =
            serde_json::from_value(fillet["value"].clone()).unwrap();
        let chamfer = operation("chamfer", &json!({"groups":[{"edges":edges,"spec":{"kind":"two_distances","first":1.0,"second":2.0}}]})).unwrap();
        let _: cadmpeg_ir::design::ops::dressup::Chamfer =
            serde_json::from_value(chamfer["value"].clone()).unwrap();
        let shell = operation(
            "shell",
            &json!({"removed_faces":faces,"thickness":1.0,"outward":false}),
        )
        .unwrap();
        let _: cadmpeg_ir::design::ops::dressup::ShellFeature =
            serde_json::from_value(shell["value"].clone()).unwrap();
        let offset = operation(
            "move_face",
            &json!({"faces":faces,"motion":{"kind":"offset","distance":-2.0}}),
        )
        .unwrap();
        let _: cadmpeg_ir::design::ops::dressup::Offset =
            serde_json::from_value(offset["value"].clone()).unwrap();
        let draft = operation("draft", &json!({"faces":faces,"anchor":{"kind":"neutral_plane","plane":faces},"angle":0.1,"outward":true})).unwrap();
        let _: cadmpeg_ir::design::ops::dressup::Draft =
            serde_json::from_value(draft["value"].clone()).unwrap();
    }
}

#[cfg(test)]
mod draft_regressions {
    use super::*;

    #[test]
    fn draft_refusal_operands_survive_the_adapter() {
        let faces = json!({"kind":"historical","value":{"faces":["test:geometry:face#1"]}});
        let mut value = json!({"faces":faces,"anchor":{"plane":faces},"angle":-0.1,"outward":true});
        let row = operation("draft", &value).unwrap();
        let _: cadmpeg_ir::design::feature::FeatureOperation =
            serde_json::from_value(row.clone()).unwrap();
        assert_eq!(row["value"]["sets"][0]["angle"]["value"], lit(json!(0.1)));
        value["second_side"] = json!({"kind":"symmetric"});
        value["anchor"]["pull"] = json!({"direction":{"x":0.0,"y":0.0,"z":1.0}});
        let row = operation("draft", &value).unwrap();
        let _: cadmpeg_ir::design::feature::FeatureOperation =
            serde_json::from_value(row.clone()).unwrap();
        assert_eq!(row["value"]["sets"][0]["angle"]["kind"], "symmetric");
        assert_eq!(row["value"]["pull"]["inputs"], json!([]));
    }
}

#[cfg(test)]
mod repetition_regressions {
    use super::*;

    #[test]
    fn offset_and_unread_seed_fixtures_keep_their_typed_meaning() {
        for layout in [
            json!({"kind":"linear_offsets","direction":{"x":1.0,"y":0.0,"z":0.0},"offsets":[0.0,20.0,60.0]}),
            json!({"kind":"unresolved","form":"curve_driven"}),
            json!({"kind":"curve_driven","spacing":20.0,"count":3}),
            json!({"kind":"curve_driven","path":{"kind":"native","value":"path"},"spacing":20.0,"count":3}),
        ] {
            let row = operation("pattern", &json!({"seeds":[{"kind":"bodies","value":{"kind":"unresolved"}}],"pattern":layout})).unwrap();
            let _: cadmpeg_ir::design::feature::FeatureOperation =
                serde_json::from_value(row.clone()).unwrap();
            assert_eq!(row["value"]["seeds"]["bodies"]["picks"]["kind"], "unread");
        }
    }
}

#[cfg(test)]
mod generated_selection_tests {
    use super::*;

    #[test]
    fn generated_bodies_are_picked_after_their_producer() {
        let selected = selection(
            &json!({"kind":"generated","value":{"bodies":[{
            "feature":"f3d:model:feature#2","local_id":"cube"}],"native":"selection"}}),
            "body",
        )
        .unwrap();
        let _: cadmpeg_ir::design::selection::OrderedSelection =
            serde_json::from_value(selected.clone()).unwrap();
        assert_eq!(
            selected["at"],
            json!({"kind":"pinned","value":{"kind":"after","value":{
            "kind":"feature","value":"f3d:model:feature#2"}}})
        );
        assert_eq!(
            selected["picks"]["value"][0]["resolved"],
            json!([{"kind":"body","value":"test:historical:body#cube"}])
        );
    }
}

#[cfg(test)]
mod whole_edge_tests {
    use super::*;

    #[test]
    fn blend_fixtures_name_whole_input_edges() {
        let selection = selection(
            &json!({"kind":"historical","value":{
            "state":"input","edges":["test:geometry:edge#1"]}}),
            "edge",
        )
        .unwrap();
        assert_eq!(
            selection,
            json!({"at":{"kind":"input"},"picks":{
            "kind":"named","value":[{"target":{"kind":"entity","value":{"kind":"generated","value":{"kind":"edge","feature":super::super::feature_id(1),"index":0}}},"resolved":[{"kind":"edge","value":"test:geometry:edge#1"}]}]}})
        );
    }
}
