//! Planar relations and boundary-based profile picks from synthetic model rows.
use serde_json::{json, Value};

#[path = "legacy_loci.rs"]
mod loci;

/// Whether the carriers a loop follows exactly once are straight lines forming a closed ring:
/// every end point is shared by two of them.
fn closes_once_traced(edges: &[Value], entity_rows: &Value) -> bool {
    let mut points: Vec<[i64; 2]> = Vec::new();
    let mut lines = 0usize;
    for edge in edges {
        let count = edges
            .iter()
            .filter(|other| other["entity"] == edge["entity"])
            .count();
        if count != 1 {
            continue;
        }
        let Some(line) = entity_rows
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == edge["entity"]))
            .map(|row| &row["definition"]["value"])
            .filter(|curve| curve["kind"] == "line")
        else {
            return false;
        };
        for end in ["start", "end"] {
            let (Some(u), Some(v)) = (
                line["value"][end]["u"].as_f64(),
                line["value"][end]["v"].as_f64(),
            ) else {
                return false;
            };
            // Micrometre buckets are ample for synthetic fixtures.
            points.push([(u * 1e6).round() as i64, (v * 1e6).round() as i64]);
        }
        lines += 1;
    }
    lines >= 3
        && points
            .iter()
            .all(|point| points.iter().filter(|other| *other == point).count() == 2)
}

fn operand(id: &Value) -> Value {
    json!({"kind": "entity", "value": id})
}

pub(super) fn translate(source: &Value, wire: &mut Value) {
    stored_outputs(source, wire);
    if let Some(rows) = source
        .pointer("/model/sketch_constraints")
        .and_then(Value::as_array)
    {
        let mut translated = Vec::new();
        for (index, original) in rows.iter().enumerate() {
            let Some(row) = loci::prepare(original, wire) else {
                continue;
            };
            let row = &row;
            if let Some((axis, relations)) = axis_angle(row, index) {
                let entities = wire["design"]["sketch_entities"].as_array_mut().unwrap();
                entities.retain(|entity| entity["id"] != axis["id"]);
                entities.push(axis);
                translated.extend(relations);
            } else {
                translated.extend(constraints(row));
            }
        }
        wire["design"]["sketch_constraints"] = json!(translated);
        // A dimension the source does not drive holds a parameter that geometry determines.
        let driven: Vec<&str> = rows
            .iter()
            .filter(|row| row["driving"] == false)
            .filter_map(|row| row["definition"]["parameter"].as_str())
            .collect();
        for parameter in wire["design"]["parameters"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .filter(|parameter| {
                parameter["id"]
                    .as_str()
                    .is_some_and(|id| driven.contains(&id))
            })
        {
            parameter["definition"] = json!({"kind": "driven"});
        }
    }
    let entities: Vec<
        cadmpeg_ir::design::ops::sketch::SketchEntity<cadmpeg_ir::design::ops::sketch::Planar>,
    > = serde_json::from_value(wire["design"]["sketch_entities"].clone()).unwrap_or_default();
    let entity_rows = wire["design"]["sketch_entities"].clone();
    let Some(features) = wire
        .pointer_mut("/design/features")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    let source_features: std::collections::BTreeMap<_, _> = source["model"]["features"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["id"].as_str().map(|id| (id, row)))
        .collect();
    for feature in features {
        let Some(row) = feature["id"]
            .as_str()
            .and_then(|id| source_features.get(id))
        else {
            continue;
        };
        let op = &row["definition"]["value"];
        if op["kind"] == "revolve" {
            let reference = &op["value"]["construction"]["value"]["axis"]["reference"];
            if reference["kind"] == "sketch_curves" {
                let sketch = &reference["value"]["sketch"];
                let all_in_sketch = reference["value"]["curves"].as_array().is_some_and(|ids| {
                    ids.iter().all(|id| {
                        source["model"]["sketch_entities"]
                            .as_array()
                            .is_some_and(|entities| {
                                entities.iter().any(|entity| {
                                    entity["id"] == *id && entity["sketch"] == *sketch
                                })
                            })
                    })
                });
                if !all_in_sketch {
                    // The cached line is usable, but a foreign sketch's local
                    // curve name cannot establish a neutral construction input.
                    feature["definition"]["operation"]["value"]["axis"]["inputs"] = json!([]);
                }
            }
        }
        if op["kind"] == "loft" {
            if let Some(sections) = feature
                .pointer_mut("/definition/operation/value/sections")
                .and_then(Value::as_array_mut)
            {
                for (section, original) in sections.iter_mut().zip(
                    op["value"]["sections"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|s| s["kind"] != "point"),
                ) {
                    let profile = if original.get("kind").and_then(Value::as_str) == Some("profile")
                    {
                        original.get("value").unwrap_or(original)
                    } else {
                        original
                    };
                    let profile = if profile["kind"] == "planar" {
                        &profile["value"]
                    } else {
                        profile
                    };
                    if !matches!(
                        profile["kind"].as_str(),
                        Some("sketch_profiles" | "sketch_regions")
                    ) {
                        continue;
                    }
                    let sketch = &profile["value"]["sketch"];
                    let Some(row) = source["model"]["sketches"]
                        .as_array()
                        .and_then(|rows| rows.iter().find(|r| r["id"] == *sketch))
                    else {
                        continue;
                    };
                    let picks = if profile["kind"] == "sketch_regions" {
                        region_picks(profile, &entities, row)
                    } else {
                        profile["value"]["profiles"].as_array().and_then(|indices| indices.iter().map(|i| {
                        let boundary = row["profiles"].get(usize::try_from(i.as_u64()?).ok()?)?.as_array()?;
                        let outer: Vec<_> = boundary.iter().map(|e| json!({"entity":e["entity"]})).collect();
                        Some(json!({"target":{"kind":"sketch_region","value":{"sketch":sketch,"region":{"outer":outer,"holes":[]}}}}))
                    }).collect::<Option<Vec<Value>>>())
                    };
                    if let Some(picks) = picks {
                        section["form"] = json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"named","value":picks}});
                    }
                }
            }
            continue;
        }
        let (body, kind) = match op["kind"].as_str() {
            Some("extrude") => (&op["value"], "extrude"),
            Some("revolve") => (&op["value"]["construction"]["value"], "revolve"),
            Some("sweep") => (&op["value"]["shape"], "sweep"),
            _ => continue,
        };
        let mut profile = if kind == "sweep" {
            &body["section"]["value"]
        } else {
            &body["profile"]
        };
        if profile["kind"] == "planar" {
            profile = &profile["value"];
        }
        if kind == "sweep" && profile["kind"] != "sketch_regions" {
            continue;
        }
        // Exact feature-result picks are already translated by swept_profile.
        // Do not substitute a producer's sketch: missing or inactive producers
        // must reach the same feature-profile checks as a decoded design.
        if profile["kind"] == "feature" {
            continue;
        }
        if !matches!(
            profile["kind"].as_str(),
            Some("sketch_profiles" | "sketch_regions")
        ) {
            continue;
        }
        let sketch = &profile["value"]["sketch"];
        let Some(sketch_row) = source
            .pointer("/model/sketches")
            .and_then(Value::as_array)
            .and_then(|rows| rows.iter().find(|row| row["id"] == *sketch))
        else {
            continue;
        };
        let picks = if profile["kind"] == "sketch_regions" {
            region_picks(profile, &entities, sketch_row)
        } else {
            let Some(indices) = profile["value"]["profiles"].as_array() else {
                continue;
            };
            // Keep loop grouping so the projector can recover profile indices and
            // the writer can classify curves outside the selected boundaries.
            // A loop that retraces carriers and is not a closed ring of the carriers it
            // follows once cannot name a region; keep its entity selection so the existing
            // ambiguity checks still see the complete operand. A closed ring with retraced
            // cut lines states its boundary as a region, which the mapper splits at them.
            let retraced_selection = indices.iter().any(|index| {
                index
                    .as_u64()
                    .and_then(|i| usize::try_from(i).ok())
                    .and_then(|i| sketch_row["profiles"].get(i))
                    .and_then(Value::as_array)
                    .is_some_and(|edges| {
                        let retraced = edges.iter().enumerate().any(|(i, edge)| {
                            edges
                                .iter()
                                .skip(i + 1)
                                .any(|other| other["entity"] == edge["entity"])
                        });
                        retraced && !closes_once_traced(edges, &entity_rows)
                    })
            });
            let mut picks = Vec::new();
            for index in indices {
                let boundary = index
                    .as_u64()
                    .and_then(|i| usize::try_from(i).ok())
                    .and_then(|i| sketch_row["profiles"].get(i))
                    .and_then(Value::as_array);
                let edges = boundary.map_or(&[][..], Vec::as_slice);
                if retraced_selection && !edges.is_empty() {
                    for edge in edges {
                        let pick =
                            json!({"target":{"kind":"sketch_entity","value":edge["entity"]}});
                        if !picks.contains(&pick) {
                            picks.push(pick);
                        }
                    }
                } else {
                    let outer: Vec<_> = edges
                        .iter()
                        // A retraced interior cut contributes no exterior boundary.
                        .filter(|edge| {
                            edges
                                .iter()
                                .filter(|other| other["entity"] == edge["entity"])
                                .count()
                                == 1
                        })
                        .map(|edge| json!({"entity":edge["entity"]}))
                        .collect();
                    picks.push(json!({"target":{"kind":"sketch_region","value":{
                        "sketch":sketch,"region":{"outer":outer,"holes":[]}}}}));
                }
            }
            Some(picks)
        };
        let Some(picks) = picks else { continue };
        if kind == "sweep" {
            feature["definition"]["operation"]["value"]["section"] = json!({"kind":"profile", "at":{"kind":"input"}, "picks":{"kind":"named","value":picks}});
            continue;
        }
        // Reuse the established extent/direction conversion, replacing only its profile.
        let mut normalized = op["value"].clone();
        let whole = json!({"kind": "sketch", "value": sketch});
        let converted = if kind == "extrude" {
            normalized["profile"] = json!({"kind": "planar", "value": whole});
            super::extrude(&normalized)
        } else {
            normalized["construction"]["value"]["profile"] = whole;
            super::revolve(&normalized)
        };
        if let Some(mut converted) = converted {
            converted["value"]["profile"] =
                json!({"at": {"kind": "input"}, "picks": {"kind": "named", "value": picks}});
            feature["definition"]["operation"] = converted;
        }
    }
}

#[derive(Clone)]
struct Boundary {
    entity: cadmpeg_ir::design::ids::SketchEntityId,
    interval: [f64; 2],
    reversed: bool,
}
impl<'a> From<&'a Boundary> for cadmpeg_ir::design::regions::TrimmedUse<'a> {
    fn from(b: &'a Boundary) -> Self {
        Self {
            entity: &b.entity,
            interval: b.interval,
            reversed: b.reversed,
        }
    }
}
fn retain_intervals(
    ring: &mut Value,
    source: &[Boundary],
    arrangement: &cadmpeg_ir::design::regions::Arrangement,
) {
    for edge in ring.as_array_mut().into_iter().flatten() {
        if edge.get("interval").is_some() || edge.get("fragment").is_some() {
            continue;
        }
        let Some(boundary) = source.iter().find(|boundary| {
            edge.get("entity").and_then(Value::as_str) == Some(boundary.entity.as_str())
        }) else {
            continue;
        };
        // The pinned boundary schema names fragments, never numeric intervals.
        // A whole carrier that nothing cuts has one fragment, so state it. A cut
        // carrier used whole stays unqualified.
        if !arrangement
            .borders(&boundary.entity)
            .is_ok_and(|pieces| pieces.len() == 1)
        {
            continue;
        }
        edge["fragment"] = json!({"index":0,"count":1});
    }
}

fn region_picks(
    profile: &Value,
    entities: &[cadmpeg_ir::design::ops::sketch::SketchEntity<
        cadmpeg_ir::design::ops::sketch::Planar,
    >],
    sketch_row: &Value,
) -> Option<Vec<Value>> {
    let sketch: cadmpeg_ir::design::ids::SketchId =
        serde_json::from_value(profile["value"]["sketch"].clone()).ok()?;
    let boundary = |v: &Value| -> Option<Vec<Boundary>> {
        v.as_array()?
            .iter()
            .map(|b| {
                Some(Boundary {
                    entity: serde_json::from_value(b.get("entity")?.clone()).ok()?,
                    interval: serde_json::from_value(b.get("parameter_range")?.clone()).ok()?,
                    reversed: b.get("reversed").and_then(Value::as_bool).unwrap_or(false),
                })
            })
            .collect()
    };
    profile["value"]["regions"].as_array()?.iter().map(|r| {
        let region = if r["kind"] == "trimmed" {
            let arrangement = cadmpeg_ir::design::regions::Arrangement::new(entities, &sketch).ok()?;
            let outer = boundary(r.get("outer_boundary")?)?;
            let holes: Option<Vec<_>> = r.get("hole_boundaries")?.as_array()?.iter().map(boundary).collect();
            let holes = holes?;
            let mut region = serde_json::to_value(arrangement.region(&outer, &holes).ok()?).ok()?;
            // A full-range trimmed use remains a trimmed operand. The arrangement
            // canonicalizes it to a whole carrier, but the writer must retain
            // the source's explicit region selection and interior-point path.
            retain_intervals(region.get_mut("outer")?, &outer, &arrangement);
            if let Some(rings) = region.get_mut("holes").and_then(Value::as_array_mut) {
                for (ring, source) in rings.iter_mut().zip(&holes) {
                    retain_intervals(ring, source, &arrangement);
                }
            }
            region
        } else if r["kind"] == "loops" {
            let ring = |index: &Value| -> Option<Value> {
                let edges = sketch_row["profiles"].get(usize::try_from(index.as_u64()?).ok()?)?.as_array()?;
                let closed = closes_once_traced(edges, &serde_json::to_value(entities).ok()?);
                Some(json!(edges.iter().filter(|e| !closed || edges.iter().filter(|other| other["entity"] == e["entity"]).count() == 1).map(|e| json!({"entity":e["entity"]})).collect::<Vec<_>>()))
            };
            let outer = ring(r.get("outer")?)?;
            let holes: Option<Vec<_>> = r.get("holes")?.as_array()?.iter().map(ring).collect();
            json!({"outer":outer,"holes":holes?})
        } else { return None };
        Some(json!({"target":{"kind":"sketch_region","value":{"sketch":sketch,"region":region}}}))
    }).collect()
}

// Design angles bind two ordinary curve operands. Materialize the legacy
// principal-axis shorthand as a fixed construction line in sketch coordinates.
fn axis_angle(row: &Value, index: usize) -> Option<(Value, Vec<Value>)> {
    let definition = row.get("definition")?;
    if definition.get("kind")?.as_str()? != "angle_to_axis" {
        return None;
    }
    let end = match definition.get("axis")?.as_str()? {
        "horizontal" => json!({"u":1.0,"v":0.0}),
        "vertical" => json!({"u":0.0,"v":1.0}),
        _ => return None,
    };
    let id = format!("test:axis:sketch-entity#{index}");
    let axis = json!({"id":id,"sketch":row["sketch"],"construction":true,
        "definition":{"kind":"free","value":{"kind":"line","value":{
            "start":{"u":0.0,"v":0.0},"end":end}}},
        "roles":[],"native_options":{},"source_settings":{}});
    let mut angle = row.clone();
    angle["definition"] = json!({"kind":"angle","first":definition.get("entity")?,
        "second":id,"parameter":definition.get("parameter")?});
    let fixed = json!({"id":format!("{}-axis", row.get("id")?.as_str()?),
        "sketch":row["sketch"],"definition":{"kind":"fixed","entity":id}});
    Some((axis, vec![constraint(&angle), constraint(&fixed)]))
}

// A legacy aggregate dimension binds every member to the same source parameter.
// Design length and radial constraints each name their curves; expand without copying a solved
// number or replacing the source parameter with an inferred equality.
fn constraints(row: &Value) -> Vec<Value> {
    let definition = &row["definition"];
    if definition["kind"] == "at_intersection" {
        return ["first", "second"]
            .into_iter()
            .map(|key| {
                let mut member = row.clone();
                member["id"] = json!(format!("{}-{key}", row["id"].as_str().unwrap()));
                member["definition"] = json!({"kind":"coincident_loci","loci":[
                    definition["point"], operand(&definition[key])
                ]});
                constraint(&member)
            })
            .collect();
    }
    if definition["kind"] == "repeated_distance" {
        return definition["measurements"].as_array().unwrap().iter().enumerate()
            .filter_map(|(index, measurement)| {
                let along = match measurement["kind"].as_str().unwrap() {
                    "horizontal" => "horizontal",
                    "vertical" => "vertical",
                    "aligned" => "aligned",
                    _ => return None,
                };
                Some(json!({"id":format!("{}-{index}", row["id"].as_str().unwrap()),
                    "sketch":row["sketch"],"relation":{"kind":"distance","value":{
                        "a":measurement["first"],"b":measurement["second"],
                        "along":{"kind":along},"value":{"kind":"parameter","value":definition["parameter"]}}},
                    "native_options":{},"source_settings":{}}))
            }).collect();
    }
    if definition["kind"] == "coradial" {
        return ["concentric", "equal"]
            .into_iter()
            .map(|kind| {
                let mut member = row.clone();
                member["id"] = json!(format!("{}-{kind}", row["id"].as_str().unwrap()));
                member["definition"]["kind"] = json!(kind);
                constraint(&member)
            })
            .collect();
    }
    let measure = match definition["kind"].as_str() {
        Some("repeated_radius") => "radius",
        Some("repeated_diameter") => "diameter",
        Some("repeated_length") => "distance",
        _ => return vec![constraint(row)],
    };
    definition["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, entity)| {
            let mut member = row.clone();
            member["id"] = json!(format!("{}-member-{index}", row["id"].as_str().unwrap()));
            member["definition"] = if measure == "distance" {
                json!({"kind":measure,"entities":[entity],"parameter":definition["parameter"]})
            } else {
                json!({"kind":measure,"entity":entity,"parameter":definition["parameter"]})
            };
            constraint(&member)
        })
        .collect()
}

// The projected view calls the sketch origin a locus; neutral relations name its frame.
fn neutral_loci(mut value: Value) -> Value {
    if value == json!({"kind":"origin"}) {
        return json!({"kind":"frame","value":"origin"});
    }
    match &mut value {
        Value::Array(rows) => {
            for row in rows {
                *row = neutral_loci(row.take());
            }
        }
        Value::Object(fields) => {
            for row in fields.values_mut() {
                *row = neutral_loci(row.take());
            }
        }
        _ => {}
    }
    value
}

fn constraint(row: &Value) -> Value {
    let d = &row["definition"];
    let kind = d["kind"].as_str().unwrap_or("unknown");
    if row["virtual_space"] == true {
        let mut translated = row.clone();
        translated["definition"] =
            json!({"kind":"native","native_kind":"virtual_space","entities":[]});
        translated.as_object_mut().unwrap().remove("virtual_space");
        return constraint(&translated);
    }
    let pair = || json!({"a": operand(&d["first"]), "b": operand(&d["second"])});
    let (kind, value) = match kind {
        "arc_angle" => (
            "native",
            json!({"kind":"arc_angle", "operands":[operand(&d["entity"])], "values":[{"kind":"angle","value":super::lit(d["angle"].clone())}]}),
        ),
        "polar_distance" => (
            "native",
            json!({"kind":"polar_distance", "operands":[d["first"],d["second"]], "values":[{"kind":"length","value":super::lit(d["distance"].clone())},{"kind":"angle","value":super::lit(d["angle"].clone())},{"kind":"length","value":{"kind":"parameter","value":d["distance_parameter"]}}]}),
        ),
        "equal_distance" => (
            "native",
            json!({"kind":"equal_distance", "operands":[d["first"]["first"],d["first"]["second"],d["second"]["first"],d["second"]["second"]],"values":[]}),
        ),
        "midpoint_coordinate" => (
            "native",
            json!({"kind":"midpoint_coordinate", "operands":[d["first"],d["second"]],"values":[{"kind":"ratio","value":super::lit(json!(if d["axis"] == "u" {0.0} else {1.0}))},{"kind":"length","value":super::lit(d["value"].clone())}]}),
        ),
        "parallel_line_set_distance" => (
            "native",
            json!({"kind":"parallel_line_set_distance", "operands":d["first"].as_array().unwrap().iter().chain(d["second"].as_array().unwrap()).map(operand).collect::<Vec<_>>(),"values":[{"kind":"ratio","value":super::lit(json!(d["first"].as_array().unwrap().len() as f64))},{"kind":"length","value":{"kind":"parameter","value":d["parameter"]}}]}),
        ),
        "horizontal" | "vertical" => (kind, json!({"a": operand(&d["entity"])})),
        // Two points at one coordinate are a horizontal or vertical relation between them.
        "same_coordinate" => (
            if d["relation"]["axis"] == "u" {
                "vertical"
            } else {
                "horizontal"
            },
            json!({"a": d["relation"]["first"], "b": d["relation"]["second"]}),
        ),
        "parallel" | "perpendicular" | "concentric" | "collinear" | "tangent" | "curvature" => {
            (kind, pair())
        }
        "polygon" => (
            "native",
            json!({"kind":"polygon", "operands": d["polygon"]["entities"].as_array().into_iter().flatten().map(operand).collect::<Vec<_>>(), "values":[]}),
        ),
        "equal" => (
            kind,
            json!({"members": [operand(&d["first"]), operand(&d["second"])]}),
        ),
        "coincident_loci" => ("coincident", json!({"a":d["loci"][0],"b":d["loci"][1]})),
        "tangent_loci" => (
            "tangent",
            json!({"a":operand(&d["first_curve"]),
            "b":operand(&d["second_curve"]),"contact":{"kind":"ends","value":[d["first"]["value"],d["second"]["value"]]}}),
        ),
        "fixed" => (kind, json!({"of": operand(&d["entity"])})),
        "midpoint" => (
            kind,
            json!({"point":d["point"]["value"],"of":operand(&d["entity"])}),
        ),
        "distance" => (
            "length",
            json!({"of": d["entities"], "value": {"kind": "parameter", "value": d["parameter"]}}),
        ),
        "distance_loci" | "horizontal_distance" | "vertical_distance" => {
            let along = match kind {
                "horizontal_distance" => "horizontal",
                "vertical_distance" => "vertical",
                _ => "aligned",
            };
            (
                "distance",
                json!({"a": d["first"], "b": d["second"],
                "along": {"kind": along},
                "value": {"kind": "parameter", "value": d["parameter"]}}),
            )
        }
        "angle" => (
            kind,
            json!({"between": {"kind": "between", "value": [operand(&d["first"]), operand(&d["second"])]},
            "value": {"kind": "parameter", "value": d["parameter"]}}),
        ),
        "radius" | "diameter" => (
            "radial",
            json!({"of": d["entity"], "measure": kind,
            "value": {"kind": "parameter", "value": d["parameter"]}}),
        ),
        // cadmpeg states Inventor's angle dimension as an angle between its two lines.
        "native"
            if d["native_kind"] == "angle_dimension"
                && d["entities"].as_array().is_some_and(|e| e.len() == 2)
                && d.get("parameter").is_some_and(|p| !p.is_null()) =>
        {
            (
                "angle",
                json!({"between": {"kind": "between",
                    "value": [operand(&d["entities"][0]), operand(&d["entities"][1])]},
                "value": {"kind": "parameter", "value": d["parameter"]}}),
            )
        }
        // cadmpeg states Inventor's dimension to an axis line as a doubled distance.
        "native"
            if d["native_kind"] == "axis_distance_dimension"
                && d["entities"].as_array().is_some_and(|e| e.len() == 2)
                && d.get("parameter").is_some_and(|p| !p.is_null()) =>
        {
            (
                "distance",
                json!({"a": operand(&d["entities"][0]), "b": operand(&d["entities"][1]),
                "doubled": true,
                "value": {"kind": "parameter", "value": d["parameter"]}}),
            )
        }
        _ => (
            "native",
            json!({"kind": d["native_kind"].as_str().unwrap_or(kind),
            "operands": d["entities"].as_array().into_iter().flatten().map(operand).collect::<Vec<_>>(), "values": []}),
        ),
    };
    let value = neutral_loci(value);
    let mut translated = json!({"id": row["id"], "sketch": row["sketch"], "relation": {"kind": kind, "value": value},
        "native_options": {}, "source_settings": {}});
    if let Some(active) = row.get("active") {
        translated["active"] = super::lit(active.clone());
    }
    translated
}

fn stored_outputs(source: &Value, wire: &mut Value) {
    let Some(features) = source.pointer("/model/features").and_then(Value::as_array) else {
        return;
    };
    let mut evaluations = wire
        .pointer("/design/evaluations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for feature in features {
        let histories: Vec<_> = source
            .pointer("/model/history_bodies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|row| row["produced_by"] == feature["id"])
            .collect();
        if histories.len() > 1 {
            // Ambiguous retained tools cannot supply one privileged checkpoint.
            // consumed_captures installs each independent capture below.
            evaluations.retain(|evaluation| {
                evaluation["of"] != json!({"kind":"tool","value":feature["id"]})
                    && evaluation["of"]
                        != json!({"kind":"state","value":{
                        "kind":"after","value":{"kind":"feature","value":feature["id"]}}})
            });
            continue;
        }
        let history = histories.first().copied();
        let outputs = feature["outputs"].as_array().cloned().unwrap_or_default();
        if outputs.is_empty()
            && history.is_none()
            && !source["model"]["feature_result_topologies"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["output_of"] == feature["id"]))
        {
            // An explicit fixture edit clearing a producer must clear its old
            // checkpoints too. Otherwise the next projection resurrects its body.
            if feature["outputs"].as_array().is_some_and(Vec::is_empty) {
                evaluations.retain(|evaluation| {
                    evaluation["of"] != json!({"kind":"tool","value":feature["id"]})
                        && evaluation["of"]
                            != json!({"kind":"state","value":{
                            "kind":"after","value":{"kind":"feature","value":feature["id"]}}})
                });
            }
            continue;
        }
        // outputs::translate already built the complete checkpoint, including
        // bodies held from earlier features. An output-only cache must not
        // replace it: that would make an unchanged body look newly generated.
        let after = json!({"kind":"state","value":{"kind":"after",
            "value":{"kind":"feature","value":feature["id"]}}});
        if history.is_none()
            && evaluations
                .iter()
                .any(|evaluation| evaluation["of"] == after && evaluation.get("content").is_some())
        {
            continue;
        }
        let container = wire["design"]["containers"].as_array().and_then(|rows| {
            rows.iter().find(|c| {
                c["value"]["members"].as_array().is_some_and(|members| {
                    members
                        .iter()
                        .any(|m| m["kind"] == "feature" && m["value"] == feature["id"])
                })
            })
        });
        let scope = wire["design"]["scopes"]
            .as_array()
            .and_then(|rows| {
                rows.iter().find(|s| {
                    container.is_some_and(|c| {
                        s["roots"]
                            .as_array()
                            .is_some_and(|roots| roots.contains(&c["value"]["id"]))
                    })
                })
            })
            .map(|s| s["definition"].clone())
            .unwrap_or_else(|| json!(super::SCOPE));
        let mut records = source["geometry"].clone();
        if let Some(history) = history {
            records = history["topology"].clone();
            let body = records["body"].take();
            if let Some(fields) = records.as_object_mut() {
                fields.remove("body");
            }
            records["bodies"] = json!([body]);
        } else if let Some(bodies) = records["bodies"].as_array_mut() {
            bodies.retain(|body| outputs.contains(&body["id"]));
        }
        if records["bodies"].as_array().is_none_or(Vec::is_empty) {
            continue;
        }
        let mut delta = serde_json::to_value(cadmpeg_ir::design::evaluation::StateDelta::default())
            .unwrap_or_else(|_| json!({}));
        // Historical snapshots may predate newly required topology arenas. Keep every
        // supplied arena and fill only absent arenas from the complete geometry view.
        if let (Some(fields), Some(geometry)) =
            (records.as_object_mut(), source["geometry"].as_object())
        {
            for key in geometry.keys() {
                fields.entry(key.clone()).or_insert_with(|| json!([]));
            }
        }
        // Ownership belongs to each stored state as well as to the final model view.
        for body in records["bodies"].as_array().into_iter().flatten() {
            if let Some(id) = body["id"].as_str() {
                delta["owners"][id] = scope.clone();
            }
        }
        if history.is_none() {
            super::outputs::capture_checkpoint(feature, &mut records);
        }
        if history.is_some() {
            // An explicitly captured base output supersedes the shorthand final-body
            // cache too; it must never be mistaken for a base holding final geometry.
            for evaluation in &mut evaluations {
                if evaluation["of"] == json!({"kind":"tool","value":feature["id"]}) {
                    evaluation["content"]["delta"]["records"] = records.clone();
                    evaluation.as_object_mut().unwrap().remove("native_ref");
                }
            }
        }
        delta["records"] = records;
        evaluations
            .retain(|evaluation| evaluation["of"]["value"]["value"]["value"] != feature["id"]);
        // An identity is `format:home:kind#key` with one `#`, so the feature id joins the key
        // with its own `#` replaced.
        let key = feature["id"].as_str().unwrap_or("output").replace('#', "_");
        evaluations.push(json!({"id": format!("test:design:evaluation#{key}"),
            "scope": scope, "of": {"kind": "state", "value": {"kind": "after", "value": {"kind": "feature", "value": feature["id"]}}},
            "status": "current", "content": {"base": {"kind": "empty"}, "delta": delta}}));
        if history.is_none() && feature.pointer("/source_properties/body_centers").is_none() {
            if let Some(body) = outputs.first() {
                if let Some(evaluation) = evaluations.last_mut() {
                    evaluation["native_ref"] = body.clone();
                }
            }
        }
    }
    super::store_evaluations(wire, evaluations);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_list_profiles_keep_exact_carriers_and_missing_loop_provenance() {
        let sketch = "test:design:sketch#1";
        let feature = "test:design:feature#1";
        let a = "test:design:sketch-entity#a";
        let b = "test:design:sketch-entity#b";
        for missing in [false, true] {
            let source = json!({"model":{
                "sketches":[{"id":sketch,"profiles":[[
                    {"entity":a,"reversed":false},
                    {"entity":b,"reversed":false},
                    {"entity":b,"reversed":true}]]}],
                "features":[{"id":feature,"definition":{"value":{"kind":"extrude","value":{
                    "profile":{"kind":"planar","value":{"kind":"sketch_profiles","value":{
                        "sketch":sketch,"profiles":[if missing { 1 } else { 0 }]}}},
                    "direction":{"kind":"profile_normal"},"start":{"kind":"profile_plane"},
                    "extent":{"kind":"one_sided","side":{"termination":{"kind":"blind","length":10.0}}},
                    "op":"new_body"}}},"outputs":[]}]}});
            let mut wire = json!({"design":{"features":[{"id":feature}],"sketch_entities":[]}});
            translate(&source, &mut wire);
            let selection =
                &wire["design"]["features"][0]["definition"]["operation"]["value"]["profile"];
            let _: cadmpeg_ir::design::selection::OrderedSelection =
                serde_json::from_value(selection.clone()).unwrap();
            if missing {
                assert_eq!(
                    selection["picks"]["value"][0]["target"]["value"]["sketch"],
                    sketch
                );
                assert_eq!(
                    selection["picks"]["value"][0]["target"]["value"]["region"]["outer"],
                    json!([])
                );
            } else {
                assert_eq!(
                    selection["picks"]["value"],
                    json!([
                    {"target":{"kind":"sketch_entity","value":a}},
                    {"target":{"kind":"sketch_entity","value":b}}])
                );
            }
        }
    }

    #[test]
    fn listed_loops_keep_separate_region_picks() {
        let sketch = "test:design:sketch#1";
        let feature = "test:design:feature#1";
        let source = json!({"model":{
            "sketches":[{"id":sketch,"profiles":[
                [{"entity":"test:design:sketch-entity#a"}],
                [{"entity":"test:design:sketch-entity#b"}]]}],
            "features":[{"id":feature,"outputs":[],"definition":{"value":{
                "kind":"extrude","value":{
                    "profile":{"kind":"planar","value":{"kind":"sketch_profiles",
                        "value":{"sketch":sketch,"profiles":[0,1]}}},
                    "direction":{"kind":"profile_normal"},"start":{"kind":"profile_plane"},
                    "extent":{"kind":"one_sided","side":{"termination":{"kind":"blind","length":10.0}}},
                    "op":"new_body"}}}}]}});
        let mut wire = json!({"design":{"features":[{"id":feature}],"sketch_entities":[]}});
        translate(&source, &mut wire);
        let selection =
            &wire["design"]["features"][0]["definition"]["operation"]["value"]["profile"];
        let _: cadmpeg_ir::design::selection::OrderedSelection =
            serde_json::from_value(selection.clone()).unwrap();
        let picks = selection["picks"]["value"].as_array().unwrap();
        assert_eq!(picks.len(), 2);
        for (pick, suffix) in picks.iter().zip(["a", "b"]) {
            assert_eq!(pick["target"]["kind"], "sketch_region");
            assert_eq!(pick["target"]["value"]["sketch"], sketch);
            assert_eq!(
                pick["target"]["value"]["region"]["outer"],
                json!([{"entity":format!("test:design:sketch-entity#{suffix}")}])
            );
        }
    }

    #[test]
    fn loop_regions_keep_outer_and_hole_boundaries() {
        let p = json!({"kind":"sketch_regions","value":{"sketch":"test:design:sketch#1",
            "regions":[{"kind":"loops","outer":0,"holes":[1]}]}});
        let sketch = json!({"profiles":[[{"entity":"test:design:entity#1"}],[{"entity":"test:design:entity#2"}]]});
        let picks = region_picks(&p, &[], &sketch).unwrap();
        let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":picks}});
        let _: cadmpeg_ir::design::selection::OrderedSelection =
            serde_json::from_value(selection).unwrap();
        assert_eq!(
            picks[0]["target"]["value"]["region"]["holes"][0][0]["entity"],
            "test:design:entity#2"
        );
    }

    #[test]
    fn clearing_outputs_removes_only_that_producers_checkpoints() {
        let id = super::super::feature_id(1);
        let other = super::super::feature_id(2);
        let source = json!({"model":{"features":[{"id":id,"outputs":[]}]}});
        let mut wire = json!({"design":{"evaluations":[
            {"id":"test:design:evaluation#1","of":{"kind":"tool","value":id}},
            {"id":"test:design:evaluation#2","of":{"kind":"state","value":{
                "kind":"after","value":{"kind":"feature","value":id}}}},
            {"id":"test:design:evaluation#3","of":{"kind":"tool","value":other}}
        ]}});
        stored_outputs(&source, &mut wire);
        assert_eq!(wire["design"]["evaluations"].as_array().unwrap().len(), 1);
        assert_eq!(wire["design"]["evaluations"][0]["of"]["value"], other);
    }

    #[test]
    fn stored_evaluations_keep_every_geometry_arena() {
        let mut source = serde_json::to_value(cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
        let outputs: Vec<_> = source["geometry"]["bodies"]
            .as_array()
            .unwrap()
            .iter()
            .map(|body| body["id"].clone())
            .collect();
        source["model"]["features"] = json!([{
            "id": super::super::feature_id(1), "outputs": outputs
        }]);
        let mut wire = source.clone();
        stored_outputs(&source, &mut wire);
        let records = &wire["design"]["evaluations"][0]["content"]["delta"]["records"];
        assert_eq!(records, &source["geometry"]);
        let _: cadmpeg_ir::design::evaluation::StateDelta =
            serde_json::from_value(wire["design"]["evaluations"][0]["content"]["delta"].clone())
                .unwrap();
    }

    #[test]
    fn repeated_lengths_bind_every_curve_to_the_same_parameter() {
        let translated = constraints(
            &json!({"id":"test:design:constraint#1", "sketch":"test:design:sketch#1",
            "active":false, "definition":{"kind":"repeated_length",
            "entities":["test:design:entity#1","test:design:entity#2"], "parameter":"test:design:parameter#1"}}),
        );
        assert_eq!(translated.len(), 2);
        assert_ne!(translated[0]["id"], translated[1]["id"]);
        for (i, row) in translated.iter().enumerate() {
            let _: cadmpeg_ir::design::ops::sketch::SketchConstraint<
                cadmpeg_ir::design::ops::sketch::Planar,
            > = serde_json::from_value(row.clone()).unwrap();
            assert_eq!(row["relation"]["kind"], "length");
            assert_eq!(
                row["relation"]["value"]["of"],
                json!([format!("test:design:entity#{}", i + 1)])
            );
            assert_eq!(
                row["relation"]["value"]["value"],
                json!({"kind":"parameter","value":"test:design:parameter#1"})
            );
            assert_eq!(row["active"], json!({"kind":"literal","value":false}));
        }
    }

    #[test]
    fn dimensions_bind_parameters_instead_of_copying_solved_values() {
        let row = constraint(&json!({"id": "c", "sketch": "s", "definition": {
            "kind": "distance", "entities": ["line"], "parameter": "width"}}));
        assert_eq!(
            row["relation"],
            json!({"kind": "length", "value": {
            "of": ["line"], "value": {"kind": "parameter", "value": "width"}}})
        );
    }

    #[test]
    fn inactive_constraints_keep_typed_activity() {
        let row = constraint(
            &json!({"id":"test:design:constraint#1", "sketch":"test:design:sketch#1",
            "active":false, "definition":{"kind":"horizontal", "entity":"test:design:entity#1"}}),
        );
        let _: cadmpeg_ir::design::ops::sketch::SketchConstraint<
            cadmpeg_ir::design::ops::sketch::Planar,
        > = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(row["active"], json!({"kind":"literal","value":false}));
    }

    #[test]
    fn curvature_uses_a_neutral_relation() {
        let row = constraint(
            &json!({"id":"test:design:constraint#1", "sketch":"test:design:sketch#1",
            "definition":{"kind":"curvature","first":"test:design:entity#1","second":"test:design:entity#2"}}),
        );
        let _: cadmpeg_ir::design::ops::sketch::SketchConstraint<
            cadmpeg_ir::design::ops::sketch::Planar,
        > = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(row["relation"]["kind"], "curvature");
    }

    #[test]
    fn perpendicular_uses_typed_operands() {
        let row = constraint(&json!({"id": "c", "sketch": "s", "definition": {
            "kind": "perpendicular", "first": "a", "second": "b"}}));
        assert_eq!(
            row["relation"]["value"],
            json!({
            "a": {"kind": "entity", "value": "a"}, "b": {"kind": "entity", "value": "b"}})
        );
    }
}

#[cfg(test)]
mod feature_profile_regressions {
    use super::*;

    #[test]
    fn feature_profiles_keep_the_producer_identity() {
        let source = json!({"model":{"features":[
            {"id":"test:design:feature#1","definition":{"value":{"kind":"sketch","value":{
                "sketch":{"kind":"planar","sketch":"test:design:sketch#1"}}}}},
            {"id":"test:design:feature#2","definition":{"value":{"kind":"extrude","value":{
                "profile":{"kind":"planar","value":{"kind":"feature","value":"test:design:feature#1"}},
                "direction":{"kind":"profile_normal"},"start":{"kind":"profile_plane"},
                "extent":{"kind":"one_sided","side":{"termination":{"kind":"blind","length":10.0}}},
                "op":"new_body"}}}}
        ]}});
        let mut wire = json!({"design":{"sketch_entities":[],"features":[{
            "id":"test:design:feature#2","definition":{"operation":super::super::extrude(&source["model"]["features"][1]["definition"]["value"]["value"]).unwrap()}
        }]}});
        translate(&source, &mut wire);
        let op = &wire["design"]["features"][0]["definition"]["operation"];
        let _: cadmpeg_ir::design::feature::FeatureOperation =
            serde_json::from_value(op.clone()).unwrap();
        assert_eq!(op["kind"], "extrude");
        assert_eq!(
            op["value"]["profile"]["picks"]["value"][0]["target"],
            json!({"kind":"feature_result","value":"test:design:feature#1"})
        );
    }
}

#[cfg(test)]
mod distance_tests {
    use super::*;

    #[test]
    fn projected_point_distances_keep_their_typed_operands() {
        for (kind, axis) in [
            ("distance_loci", "aligned"),
            ("horizontal_distance", "horizontal"),
            ("vertical_distance", "vertical"),
        ] {
            let a = json!({"kind":"entity","value":"test:design:sketch-entity#1"});
            let b = json!({"kind":"entity","value":"test:design:sketch-entity#2"});
            let result = constraint(&json!({
                "id":"test:design:sketch-constraint#1", "sketch":"test:design:sketch#1",
                "definition":{"kind":kind,"first":a,"second":b,
                    "parameter":"test:design:parameter#1"}
            }));
            assert_eq!(result["relation"]["kind"], "distance");
            assert_eq!(result["relation"]["value"]["a"], a);
            assert_eq!(result["relation"]["value"]["b"], b);
            assert_eq!(result["relation"]["value"]["along"]["kind"], axis);
            let _: cadmpeg_ir::design::ops::sketch::SketchConstraint<
                cadmpeg_ir::design::ops::sketch::Planar,
            > = serde_json::from_value(result).unwrap();
        }
    }
}

#[cfg(test)]
mod loft_region_regressions {
    use super::*;

    #[test]
    fn loft_regions_keep_the_selected_loop() {
        let source = json!({"model":{
            "features":[{"id":"test:design:feature#1","definition":{"value":{
                "kind":"loft","value":{"sections":[{"kind":"profile","value":{
                    "kind":"planar","value":{"kind":"sketch_regions","value":{
                        "sketch":"test:design:sketch#1","regions":[{"kind":"loops","outer":1,"holes":[]}]}}
                }}]}}}}],
            "sketches":[{"id":"test:design:sketch#1","profiles":[
                [{"entity":"test:design:sketch-entity#1","reversed":false}],
                [{"entity":"test:design:sketch-entity#2","reversed":true}]
            ]}]
        }});
        let section = source
            .pointer("/model/features/0/definition/value/value/sections/0")
            .unwrap()
            .clone();
        let profile = section.pointer("/value/value").unwrap().clone();
        for section in [
            section,
            json!({"kind":"profile","value":profile.clone()}),
            profile,
        ] {
            let mut case = source.clone();
            *case
                .pointer_mut("/model/features/0/definition/value/value/sections/0")
                .unwrap() = section;
            let mut wire = json!({"design":{"sketch_entities":[],"features":[{
                "id":"test:design:feature#1","definition":{"operation":{"kind":"loft",
                    "value":{"sections":[{"form":{"kind":"profile"}}]}}}
            }]}});
            translate(&case, &mut wire);
            let selection = &wire["design"]["features"][0]["definition"]["operation"]["value"]
                ["sections"][0]["form"];
            // The loft form's enum tag wraps the ordered selection's fields.
            let mut picks = selection.clone();
            picks.as_object_mut().unwrap().remove("kind");
            let _: cadmpeg_ir::design::selection::OrderedSelection =
                serde_json::from_value(picks).unwrap();
            let outer = &selection["picks"]["value"][0]["target"]["value"]["region"]["outer"];
            assert_eq!(outer, &json!([{"entity":"test:design:sketch-entity#2"}]));
        }
    }
}

#[cfg(test)]
mod repeated_radial_regressions {
    use super::*;

    #[test]
    fn repeated_radial_members_keep_the_same_parameter_and_distinct_identities() {
        for (kind, measure) in [
            ("repeated_radius", "radius"),
            ("repeated_diameter", "diameter"),
        ] {
            let members = constraints(&json!({"id":"test:design:sketch-constraint#1",
                "sketch":"test:design:sketch#1","definition":{"kind":kind,
                    "entities":["test:design:sketch-entity#1","test:design:sketch-entity#2"],
                    "parameter":"test:design:parameter#1"}}));
            assert_eq!(members.len(), 2);
            assert_ne!(members[0]["id"], members[1]["id"]);
            for (index, member) in members.iter().enumerate() {
                let _: cadmpeg_ir::design::ops::sketch::SketchConstraint<
                    cadmpeg_ir::design::ops::sketch::Planar,
                > = serde_json::from_value(member.clone()).unwrap();
                assert_eq!(member["relation"]["kind"], "radial");
                assert_eq!(member["relation"]["value"]["measure"], measure);
                assert_eq!(
                    member["relation"]["value"]["of"],
                    format!("test:design:sketch-entity#{}", index + 1)
                );
                assert_eq!(
                    member["relation"]["value"]["value"],
                    json!({
                    "kind":"parameter","value":"test:design:parameter#1"})
                );
            }
        }
    }
}

#[cfg(test)]
mod explicit_trim_regressions {
    use super::*;

    #[test]
    fn full_range_trims_remain_explicit_and_existing_fragments_are_untouched() {
        let id = "synthetic:design:sketch-entity#1.1";
        let boundary = Boundary {
            entity: serde_json::from_value(json!(id)).unwrap(),
            interval: [0.0, 1.0],
            reversed: false,
        };
        let entities: Vec<
            cadmpeg_ir::design::ops::sketch::SketchEntity<cadmpeg_ir::design::ops::sketch::Planar>,
        > = serde_json::from_value(json!([super::super::super::line(
            1,
            1,
            [0.0, 0.0],
            [1.0, 0.0]
        )]))
        .unwrap();
        let sketch = serde_json::from_value(json!(super::super::super::sketch_id(1))).unwrap();
        let arrangement =
            cadmpeg_ir::design::regions::Arrangement::new(&entities, &sketch).unwrap();
        let mut ring = json!([{"entity":id}]);
        retain_intervals(&mut ring, std::slice::from_ref(&boundary), &arrangement);
        assert_eq!(
            ring,
            json!([{"entity":id,"fragment":{"index":0,"count":1}}])
        );
        let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
            "target":{"kind":"sketch_region","value":{"sketch":"test:design:sketch#1",
                "region":{"outer":ring,"holes":[]}}}}]}});
        let _: cadmpeg_ir::design::selection::OrderedSelection =
            serde_json::from_value(selection).unwrap();
        let mut partial = json!([{"entity":id,"interval":[0.2,0.7]}]);
        let original = partial.clone();
        retain_intervals(&mut partial, std::slice::from_ref(&boundary), &arrangement);
        assert_eq!(partial, original);
        let mut fragment = json!([{"entity":id,"fragment":"existing"}]);
        let original = fragment.clone();
        retain_intervals(&mut fragment, &[boundary], &arrangement);
        assert_eq!(fragment, original);
    }
}

#[cfg(test)]
mod axis_angle_regressions {
    use super::*;

    #[test]
    fn principal_axis_angles_use_fixed_typed_construction_lines() {
        for (axis, end) in [
            ("horizontal", json!({"u":1.0,"v":0.0})),
            ("vertical", json!({"u":0.0,"v":1.0})),
        ] {
            let (line, relations) = axis_angle(&json!({
                "id":"test:design:sketch-constraint#1","sketch":"test:design:sketch#1",
                "definition":{"kind":"angle_to_axis","axis":axis,
                    "entity":"test:design:sketch-entity#1","parameter":"test:design:parameter#1"}
            }), 0).unwrap();
            let _: cadmpeg_ir::design::ops::sketch::SketchEntity<
                cadmpeg_ir::design::ops::sketch::Planar,
            > = serde_json::from_value(line.clone()).unwrap();
            assert_eq!(line["construction"], true);
            assert_eq!(line["definition"]["value"]["value"]["end"], end);
            assert_eq!(relations.len(), 2);
            for relation in &relations {
                let _: cadmpeg_ir::design::ops::sketch::SketchConstraint<
                    cadmpeg_ir::design::ops::sketch::Planar,
                > = serde_json::from_value(relation.clone()).unwrap();
            }
            assert_eq!(
                relations[0]["relation"]["value"]["value"],
                json!({
                "kind":"parameter","value":"test:design:parameter#1"})
            );
            assert_eq!(
                relations[0]["relation"]["value"]["between"]["value"][1]["value"],
                line["id"]
            );
            assert_eq!(relations[1]["relation"]["kind"], "fixed");
            assert_eq!(relations[1]["relation"]["value"]["of"]["value"], line["id"]);
        }
    }
}

#[cfg(test)]
mod checkpoint_regression {
    use super::*;

    #[test]
    fn output_cache_keeps_previously_held_bodies() {
        let source = json!({"model":{"features":[{"id":"test:feature#2",
            "outputs":["test:body#second"]}]}});
        let checkpoint = json!({"id":"test:evaluation#2",
            "of":{"kind":"state","value":{"kind":"after",
                "value":{"kind":"feature","value":"test:feature#2"}}},
            "content":{"base":{"kind":"empty"},"delta":{"records":{"bodies":[
                {"id":"test:body#first"},{"id":"test:body#second"}]}}}});
        let mut wire = json!({"design":{"evaluations":[checkpoint.clone()]}});
        stored_outputs(&source, &mut wire);
        assert_eq!(wire["design"]["evaluations"], json!([checkpoint]));
    }
}
