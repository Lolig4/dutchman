//! CADIR's offsets convention binds first to the forward coedge's face (edge
//! sets), or to the first face set. All topology comes from the input evaluation.
use super::*;

pub(super) const UNRESOLVED: &str = "the fillet's edge seed isn't resolved in its input state (cadmpeg#3624); its offset side order is not supported yet";

fn payload(value: &Value) -> &Value {
    value
        .get("value")
        .filter(|v| v.is_object())
        .unwrap_or(value)
}

fn rows<'a>(topology: &'a Value, arena: &str) -> &'a [Value] {
    topology
        .get(arena)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn row<'a>(topology: &'a Value, arena: &str, id: &str) -> Option<&'a Value> {
    let mut found = rows(topology, arena)
        .iter()
        .filter(|r| r.get("id").and_then(Value::as_str) == Some(id));
    let value = found.next()?;
    found.next().is_none().then_some(value)
}

/// A face's inward direction perpendicular to a straight seed. Requiring all
/// boundary vertices on one side avoids guessing across holes or concave loops.
fn inward(ctx: &Context, face: &Value, a: V3, tangent: V3) -> Option<V3> {
    let (normal, _) = face_plane(ctx, face)?;
    if dot(normal, tangent).abs() > ANGLE {
        return None;
    }
    let mut direction = None;
    let mut work = 0usize;
    for lp in super::super::cap::face_loops(face) {
        let coedges = ctx
            .row("loops", lp)?
            .pointer("/boundary/coedges")?
            .as_array()?;
        for coedge in coedges {
            work = work.checked_add(1)?;
            if work > LINES {
                return None;
            }
            let edge = ctx.row(
                "edges",
                ctx.row("coedges", coedge.as_str()?)?
                    .get("edge")?
                    .as_str()?,
            )?;
            let points = super::super::cap::edge_points(ctx, edge)?;
            for point in points {
                let off = sub(point, a);
                let side = sub(off, scale(tangent, dot(off, tangent)));
                if dot(side, side).sqrt() <= PLANE {
                    continue;
                }
                let side = unit(side)?;
                if dot(side, normal).abs() > ANGLE {
                    return None;
                }
                if direction.is_some_and(|known| dot(known, side) < 1.0 - ANGLE) {
                    return None;
                }
                direction = Some(side);
            }
        }
    }
    direction
}

/// The optional face-set order contains resolved face IDs, never array positions
/// in a geometry arena. Edge sets instead use the coedge's explicit sense.
pub(super) fn first_side(
    topology: &Value,
    edge_id: &str,
    face_sets: Option<&[Vec<String>; 2]>,
) -> Result<V3, String> {
    let ctx = Context::new(topology).with_geometry(topology);
    if rows(topology, "faces").len() > PLANES || rows(topology, "edges").len() > LINES {
        return Err("the blend input topology exceeds the side-order work cap".into());
    }
    let edge = ctx.row("edges", edge_id).ok_or(UNRESOLVED)?;
    let points = super::super::cap::edge_points(&ctx, edge).ok_or(UNRESOLVED)?;
    let [a, b] = points.as_slice() else {
        return Err("offset side binding on curved seed edges is not supported yet".into());
    };
    let tangent = unit(sub(*b, *a)).ok_or(UNRESOLVED)?;
    let mut adjacent = Vec::new();
    let mut work = 0usize;
    for face in rows(topology, "faces") {
        for lp in super::super::cap::face_loops(face) {
            let coedges = ctx
                .row("loops", lp)
                .and_then(|l| l.pointer("/boundary/coedges"))
                .and_then(Value::as_array)
                .ok_or(UNRESOLVED)?;
            for id in coedges {
                work = work.saturating_add(1);
                if work > LINES {
                    return Err("the blend input loops exceed the side-order work cap".into());
                }
                let coedge = id
                    .as_str()
                    .and_then(|id| ctx.row("coedges", id))
                    .ok_or(UNRESOLVED)?;
                if coedge.get("edge").and_then(Value::as_str) != Some(edge_id) {
                    continue;
                }
                let forward = match coedge.get("sense").and_then(Value::as_str) {
                    Some("forward") => true,
                    Some("reversed") => false,
                    _ => return Err(UNRESOLVED.into()),
                };
                let selected = match face_sets {
                    Some([first, second]) => {
                        let id = face.get("id").and_then(Value::as_str).ok_or(UNRESOLVED)?;
                        match (
                            first.iter().any(|known| known == id),
                            second.iter().any(|known| known == id),
                        ) {
                            (true, false) => true,
                            (false, true) => false,
                            _ => return Err(UNRESOLVED.into()),
                        }
                    }
                    None => forward,
                };
                adjacent.push((selected, inward(&ctx, face, *a, tangent).ok_or(UNRESOLVED)?));
            }
        }
    }
    let [(a_first, a), (b_first, b)] = adjacent.as_slice() else {
        return Err(UNRESOLVED.into());
    };
    if a_first == b_first || dot(*a, *b).abs() > ANGLE {
        return Err(UNRESOLVED.into());
    }
    Ok(if *a_first { *a } else { *b })
}

fn first_faces(set: &Value) -> Result<Option<[Vec<String>; 2]>, String> {
    match set.get("kind").and_then(Value::as_str) {
        Some("face") => {}
        None | Some("edge") => return Ok(None),
        _ => return Err(UNRESOLVED.into()),
    }
    let read = |key: &str| {
        let selection = payload(set).get(key).ok_or(UNRESOLVED)?;
        let ids = selection
            .as_array()
            .or_else(|| selection.pointer("/picks/value").and_then(Value::as_array))
            .ok_or(UNRESOLVED)?;
        if ids.is_empty() || ids.len() > LIMIT {
            return Err(UNRESOLVED.to_owned());
        }
        ids.iter()
            .map(|pick| {
                pick.as_str()
                    .or_else(|| {
                        (pick.pointer("/target/kind").and_then(Value::as_str) == Some("face"))
                            .then(|| pick.pointer("/target/value").and_then(Value::as_str))
                            .flatten()
                    })
                    .map(str::to_owned)
                    .ok_or_else(|| UNRESOLVED.to_owned())
            })
            .collect::<Result<Vec<_>, _>>()
    };
    Ok(Some([read("first")?, read("second")?]))
}

fn source_set(feature: &Value, group: &Value, ctx: &Context) -> Option<Value> {
    let index = group
        .get("dutchman_set_index")?
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())?;
    let id = feature.get("id")?;
    let source = ctx
        .design
        .get("features")?
        .as_array()?
        .iter()
        .find(|f| f.get("id") == Some(id))?;
    let operation = source.pointer("/definition/operation/value")?;
    operation
        .get("sets")
        .or_else(|| operation.get("groups"))?
        .as_array()?
        .get(index)
        .cloned()
}

pub(super) fn binding(
    feature: &Value,
    group: &Value,
    ctx: &Context,
    inputs: &[Input],
) -> Result<Vec<(V3, V3)>, String> {
    let id = feature
        .get("id")
        .and_then(Value::as_str)
        .ok_or(UNRESOLVED)?;
    let topology =
        dutchman_core::design_history::resolve_blend_input(&ctx.source.ok_or(UNRESOLVED)?.ir, id)
            .map_err(|why| format!("{UNRESOLVED}: {why}"))?;
    let set = source_set(feature, group, ctx);
    let first = set.as_ref().map(first_faces).transpose()?.flatten();
    let ids = group
        .pointer("/edges/value/edges")
        .and_then(Value::as_array)
        .ok_or(UNRESOLVED)?;
    if ids.len() != inputs.len() || ids.len() > LIMIT {
        return Err(UNRESOLVED.into());
    }
    ids.iter()
        .zip(inputs)
        .filter(|(_, input)| input.straight || input.circle.is_some())
        .map(|(id, input)| {
            let edge = id.as_str().ok_or(UNRESOLVED)?;
            // Identity is resolved in the evaluation; samples must also agree with it.
            let local = Context::new(&topology).with_geometry(&topology);
            let source = row(&topology, "edges", edge).ok_or(UNRESOLVED)?;
            let points = super::super::cap::edge_points(&local, source).ok_or(UNRESOLVED)?;
            let [a, b] = points.as_slice() else {
                return Err(UNRESOLVED.to_owned());
            };
            if !((near(*a, input.ends.0) && near(*b, input.ends.1))
                || (near(*b, input.ends.0) && near(*a, input.ends.1)))
            {
                return Err(UNRESOLVED.into());
            }
            Ok((input.point, first_side(&topology, edge, first.as_ref())?))
        })
        .collect()
}

/// Only fixed vocabulary leaves this diagnostic boundary.
pub(super) fn diagnostics(feature: &Value, ctx: &Context) -> Vec<[String; 4]> {
    let Some(kind @ ("fillet" | "chamfer")) = super::super::operation_kind(feature) else {
        return Vec::new();
    };
    let groups = super::super::operation(feature)
        .get("groups")
        .and_then(Value::as_array);
    let Some(groups) = groups else {
        return Vec::new();
    };
    let topology = feature.get("id").and_then(Value::as_str).and_then(|id| {
        dutchman_core::design_history::resolve_blend_input(&ctx.source?.ir, id).ok()
    });
    groups
        .iter()
        .take(LIMIT)
        .enumerate()
        .map(|(index, group)| {
            let mut group = group.clone();
            if let Some(fields) = group.as_object_mut() {
                fields.insert("dutchman_set_index".into(), json!(index));
            }
            let set = source_set(feature, &group, ctx);
            let set_kind = match set
                .as_ref()
                .and_then(|s| s.get("kind"))
                .and_then(Value::as_str)
            {
                Some("face") => "face",
                Some("edge") => "edge",
                _ if group.get("edges").is_some() => "edge",
                _ => "unknown",
            };
            let section = match set
                .as_ref()
                .and_then(|s| payload(s).pointer("/cross_section/kind"))
                .or_else(|| {
                    group
                        .pointer("/radius/kind")
                        .or_else(|| group.pointer("/spec/kind"))
                })
                .and_then(Value::as_str)
            {
                Some("offsets" | "asymmetric") => "offsets",
                Some("constant") => "radius",
                Some("chordal") => "chord",
                Some("variable") => "variable",
                Some("distance") => "distance",
                Some("two_distances") => "two_distances",
                Some("distance_angle") => "distance_angle",
                _ => "unknown",
            };
            let resolved = topology.as_ref().is_some_and(|topology| {
                group
                    .pointer("/edges/value/edges")
                    .and_then(Value::as_array)
                    .filter(|ids| !ids.is_empty() && ids.len() <= LIMIT)
                    .is_some_and(|ids| {
                        ids.iter().all(|id| {
                            id.as_str()
                                .and_then(|id| row(topology, "edges", id))
                                .is_some()
                        })
                    })
            });
            [
                kind.to_owned(),
                section.to_owned(),
                set_kind.to_owned(),
                if resolved { "resolved" } else { "unresolved" }.to_owned(),
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn topology() -> Value {
        let mut topology = json!({"faces":[],"surfaces":[],"loops":[],"coedges":[],
            "edges":[],"curves":[],"vertices":[],"points":[]});
        let mut push =
            |arena: &str, value: Value| topology[arena].as_array_mut().unwrap().push(value);
        for (id, p) in [
            ("test:design:a#1", [0., 0., 0.]),
            ("test:design:b#1", [10., 0., 0.]),
            ("test:design:c#1", [10., 4., 0.]),
            ("test:design:d#1", [0., 4., 0.]),
            ("test:design:e#1", [10., 0., 4.]),
            ("test:design:f#1", [0., 0., 4.]),
        ] {
            push(
                "points",
                json!({"id":id,"position":{"x":p[0],"y":p[1],"z":p[2]}}),
            );
            push("vertices", json!({"id":id,"point":id}));
        }
        for (id, a, b) in [
            ("test:design:seed#1", "test:design:a#1", "test:design:b#1"),
            ("test:design:bc#1", "test:design:b#1", "test:design:c#1"),
            ("test:design:cd#1", "test:design:c#1", "test:design:d#1"),
            ("test:design:da#1", "test:design:d#1", "test:design:a#1"),
            ("test:design:af#1", "test:design:a#1", "test:design:f#1"),
            ("test:design:fe#1", "test:design:f#1", "test:design:e#1"),
            ("test:design:eb#1", "test:design:e#1", "test:design:b#1"),
        ] {
            push(
                "curves",
                json!({"id":id,"geometry":{"value":{"kind":"line"}}}),
            );
            push(
                "edges",
                json!({"id":id,"ends":{"start":a,"end":b},"carrier":{"curve":id}}),
            );
        }
        for (face, normal, edges) in [
            (
                "test:design:top#1",
                [0., 0., 1.],
                vec![
                    ("test:design:seed#1", "forward"),
                    ("test:design:bc#1", "forward"),
                    ("test:design:cd#1", "forward"),
                    ("test:design:da#1", "forward"),
                ],
            ),
            (
                "test:design:front#1",
                [0., 1., 0.],
                vec![
                    ("test:design:seed#1", "reversed"),
                    ("test:design:af#1", "forward"),
                    ("test:design:fe#1", "forward"),
                    ("test:design:eb#1", "forward"),
                ],
            ),
        ] {
            let mut uses = Vec::new();
            for (index, (edge, sense)) in edges.into_iter().enumerate() {
                let id = format!("{face}{index}");
                uses.push(id.clone());
                push("coedges", json!({"id":id,"edge":edge,"sense":sense}));
            }
            push(
                "surfaces",
                json!({"id":face,"geometry":{"value":{"kind":"plane","origin":{"x":0.,"y":0.,"z":0.},
                    "normal":{"x":normal[0],"y":normal[1],"z":normal[2]}}}}),
            );
            push(
                "faces",
                json!({"id":face,"surface":face,"loops":{"outer":face}}),
            );
            push("loops", json!({"id":face,"boundary":{"coedges":uses}}));
        }
        topology
    }

    #[test]
    fn edge_sets_bind_first_to_the_forward_loop_in_each_direction() {
        let mut topology = topology();
        assert_eq!(
            first_side(&topology, "test:design:seed#1", None).unwrap(),
            [0., 1., 0.]
        );
        for coedge in topology["coedges"].as_array_mut().unwrap() {
            if coedge["edge"] == "test:design:seed#1" {
                coedge["sense"] = json!(if coedge["sense"] == "forward" {
                    "reversed"
                } else {
                    "forward"
                });
            }
        }
        let seed = topology["edges"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|edge| edge["id"] == "test:design:seed#1")
            .unwrap();
        seed["ends"] = json!({"start":"test:design:b#1","end":"test:design:a#1"});
        assert_eq!(
            first_side(&topology, "test:design:seed#1", None).unwrap(),
            [0., 0., 1.]
        );
    }

    #[test]
    fn face_sets_bind_first_to_the_first_face_set_regardless_of_loop_direction() {
        let topology = topology();
        let set = json!({"kind":"face","value":{"first":["test:design:front#1"],"second":["test:design:top#1"]}});
        let ids = first_faces(&set).unwrap().unwrap();
        assert_eq!(
            first_side(&topology, "test:design:seed#1", Some(&ids)).unwrap(),
            [0., 0., 1.]
        );
        let ids = [
            vec!["test:design:top#1".to_owned()],
            vec!["test:design:front#1".to_owned()],
        ];
        assert_eq!(
            first_side(&topology, "test:design:seed#1", Some(&ids)).unwrap(),
            [0., 1., 0.]
        );
    }

    #[test]
    fn binding_and_diagnostics_use_the_composed_input_evaluation() {
        let group = json!({"edges":{"kind":"historical","value":{"state":"test:design:input#1","edges":["test:design:seed#1"]}},
            "radius":{"kind":"asymmetric","offset_one":1.,"offset_two":3.},"dutchman_set_index":0});
        let feature = json!({"id":"test:design:blend#1","definition":{"kind":"operation","value":{
            "kind":"fillet","value":{"groups":[group.clone()]}}}});
        let input = Input {
            recorded: None,
            point: [5., 0., 0.],
            ends: ([0., 0., 0.], [10., 0., 0.]),
            tangent: [1., 0., 0.],
            length: 10.,
            straight: true,
            circle: None,
        };
        let design = json!({"features":[{"id":"test:design:blend#1","definition":{"operation":{"value":{
            "sets":[{"kind":"face","value":{"first":["test:design:front#1"],"second":["test:design:top#1"],
            "cross_section":{"kind":"offsets"}}}]}}}}],"evaluations":[{
            "id":"test:design:input#1","scope":"test:design:part#1","status":"current",
            "of":{"kind":"state","value":{"kind":"before","value":{"kind":"feature","value":"test:design:blend#1"}}},
            "content":{"base":{"kind":"empty"},"delta":{"records":topology(),"removed":[],
                "names":[],"owners":{},"members":{},"instance_bodies":[],"poses":[]}}}]});
        // Store the synthetic input at the start of a 0.7 ordered design container.
        let mut ir = cadmpeg_ir::CadIr::empty();
        let mut typed = serde_json::to_value(&ir.design).unwrap();
        typed["scopes"] = json!([{"definition":"test:design:part#1","roots":["test:design:timeline#1"],
            "active_arrangements":[],"occurrences":{},"current":[],"unproduced":[]}]);
        typed["containers"] = json!([{"kind":"ordered","value":{"id":"test:design:timeline#1",
            "kind":"timeline","members":[{"kind":"feature","value":"test:design:blend#1"}],
            "folders":[],"rollback":{"kind":"end"}}}]);
        let mut records = serde_json::to_value(cadmpeg_ir::document::Topology::default()).unwrap();
        for (arena, rows) in topology().as_object().unwrap() {
            records[arena] = rows.clone();
        }
        for face in records["faces"].as_array_mut().unwrap() {
            face["loops"]["kind"] = json!("classified");
            face["loops"]["inner"] = json!([]);
            face["shell"] = json!("test:design:shell#1");
            face["sense"] = json!("forward");
        }
        for boundary in records["loops"].as_array_mut().unwrap() {
            boundary["face"] = boundary["id"].clone();
            boundary["boundary"]["kind"] = json!("ring");
            boundary["boundary"]["vertex_uses"] = json!([]);
        }
        for curve in records["curves"].as_array_mut().unwrap() {
            curve["geometry"] = json!({"kind":"solved","value":{"kind":"line",
                "origin":{"x":0.,"y":0.,"z":0.},"direction":{"x":1.,"y":0.,"z":0.}}});
        }
        for surface in records["surfaces"].as_array_mut().unwrap() {
            surface["geometry"]["kind"] = json!("solved");
            surface["geometry"]["value"]["u_axis"] = json!({"x":1.,"y":0.,"z":0.});
        }
        for coedge in records["coedges"].as_array_mut().unwrap() {
            let id = coedge["id"].as_str().unwrap();
            coedge["owner_loop"] = json!(if id.starts_with("test:design:top#1") {
                "test:design:top#1"
            } else {
                "test:design:front#1"
            });
            coedge["radial_next"] = coedge["id"].clone();
            coedge["pcurves"] = json!([]);
        }
        typed["evaluations"] = design["evaluations"].clone();
        typed["evaluations"][0]["of"]["value"] =
            json!({"kind":"start","value":"test:design:timeline#1"});
        typed["evaluations"][0]["content"]["delta"]["records"] = records;
        ir.design = serde_json::from_value(typed).unwrap();
        let source = dutchman_core::Model {
            ir,
            fidelity: None,
            name: "Synthetic blend".into(),
            source_file: None,
            assembly: None,
            source_step: None,
            merge_bodies: false,
            openscad: None,
            configuration_geometry: Default::default(),
        };
        let model = json!({});
        let mut ctx = Context::testing(&model);
        ctx.design = &design;
        ctx.source = Some(&source);
        let bound = binding(&feature, &group, &ctx, std::slice::from_ref(&input)).unwrap();
        assert_eq!(bound, vec![(input.point, [0., 0., 1.])]);
        assert_eq!(
            diagnostics(&feature, &ctx),
            vec![["fillet", "offsets", "face", "resolved"].map(str::to_owned)]
        );
        let mut bare = group;
        bare["edges"]["value"]["edges"] = json!(["test:design:bare#1"]);
        assert!(binding(&feature, &bare, &ctx, &[input])
            .unwrap_err()
            .contains("cadmpeg#3624"));
        let mut bare_feature = feature;
        bare_feature["definition"]["value"]["value"]["groups"] = json!([bare]);
        assert_eq!(diagnostics(&bare_feature, &ctx)[0][3], "unresolved");
    }

    #[test]
    fn bare_seed_is_not_resolved_from_final_geometry() {
        let mut topology = topology();
        assert!(first_side(&topology, "test:design:bare#1", None)
            .unwrap_err()
            .contains("cadmpeg#3624"));
        topology["edges"] = json!([]);
        assert!(first_side(&topology, "test:design:seed#1", None)
            .unwrap_err()
            .contains("isn't resolved in its input state"));
    }
}
