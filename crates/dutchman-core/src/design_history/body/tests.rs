use super::*;

#[test]
fn boolean_disposition_is_preserved() {
    for (disposition, keep) in [("kept", true), ("consumed", false)] {
        let op = json!({"kind":"combine","value":{"tools_after":disposition,"op":{"kind":"cut"},"native_options":{},"source_settings":{}}});
        let mapped = normalize(&op).unwrap();
        assert_eq!(mapped.pointer("/value/keep_tools"), Some(&json!(keep)));
        assert_eq!(mapped.pointer("/value/op"), Some(&json!("cut")));
    }
}
#[test]
fn boolean_options_cannot_disappear() {
    for (key, value) in [
        ("tools_after", json!("absorbed")),
        ("new_component", json!({"occurrence":"synthetic"})),
        ("native_options", json!({"unknown":true})),
        ("source_settings", json!({"unknown":true})),
    ] {
        let mut op = json!({"kind":"combine","value":{"tools_after":"kept","native_options":{},"source_settings":{}}});
        op["value"][key] = value;
        assert!(normalize(&op).is_err());
    }
}
#[test]
fn unresolved_motion_is_refused() {
    assert!(motion(&json!({"steps":[]})).is_err());
    assert!(motion(&json!({"steps":[{"kind":"scale","value":{}}]})).is_err());
}
#[test]
fn a_fixed_matrix_that_turns_nothing_is_a_translation() {
    let shift = json!([
        [1.0, 0.0, 0.0, 2.0],
        [0.0, 1.0, 0.0, -3.0],
        [0.0, 0.0, 1.0, 0.0]
    ]);
    let turn = json!([
        [0.0, -1.0, 0.0, 2.0],
        [1.0, 0.0, 0.0, -3.0],
        [0.0, 0.0, 1.0, 0.0]
    ]);
    let fixed = |matrix: &Value| json!([{"kind":"fixed","value":matrix}]);
    let read = |value: Value| motion(&value);
    let moved = Ok(([2.0, -3.0, 0.0], None));
    assert_eq!(read(json!({"steps":fixed(&shift)})), moved);
    // The composed motion only repeats the step.
    assert_eq!(read(json!({"steps":fixed(&shift),"resolved":shift})), moved);
    assert!(read(json!({"steps":fixed(&shift),"resolved":turn})).is_err());
    let turned = |matrix: Value| {
        let (shift, rotation) = read(json!({"steps":fixed(&matrix),"resolved":matrix})).unwrap();
        let rotation = rotation.unwrap();
        assert_eq!(rotation["origin"], xyz([0.0; 3]));
        let axis = vector(&rotation["direction"]).unwrap();
        (shift, axis, rotation["angle"].as_f64().unwrap())
    };
    let quarter = std::f64::consts::FRAC_PI_2;
    assert_eq!(
        turned(turn.clone()),
        ([2.0, -3.0, 0.0], [0.0, 0.0, 1.0], quarter)
    );
    // Half a turn, as the source rounds it, and any turn about any axis.
    let (axis, sizes) = ([2.0 / 7.0, -3.0 / 7.0, 6.0 / 7.0], [1e-7, 0.3, 2.0, 3.1]);
    let half = std::f64::consts::PI;
    for (axis, angle) in sizes.map(|size| (axis, size)).into_iter().chain([
        (axis, half),
        ([0.0, 0.0, 1.0], half),
        ([0.0, 1.0, 0.0], half),
        ([1.0, 0.0, 0.0], half),
    ]) {
        let (sin, cos) = f64::sin_cos(angle);
        let [x, y, z] = axis;
        let cross = [[0.0, -z, y], [z, 0.0, -x], [-y, x, 0.0]];
        let matrix: Vec<Vec<f64>> = (0..3)
            .map(|row| {
                let mut cells: Vec<f64> = (0..3)
                    .map(|column| {
                        f64::from(u8::from(row == column)) * cos
                            + sin * cross[row][column]
                            + (1.0 - cos) * axis[row] * axis[column]
                    })
                    .collect();
                cells.push(5.0);
                cells
            })
            .collect();
        let (shift, found, size) = turned(json!(matrix));
        assert_eq!(shift, [5.0; 3]);
        // The other way about the opposite axis is the same turn.
        let same = if angle == half && dot3(found, axis) < 0.0 {
            -1.0
        } else {
            1.0
        };
        for (found, axis) in found.iter().zip(axis) {
            assert!((found * same - axis).abs() < 1e-8, "{found} {axis} {angle}");
        }
        assert!((size - angle).abs() < 1e-14, "{size} {angle}");
    }
    let refused = |cells: [[f64; 4]; 3]| read(json!({"steps":fixed(&json!(cells))})).unwrap_err();
    let mirror = [
        [-1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    assert!(refused(mirror).contains("mirrors"));
    let scale = [
        [2.0, 0.0, 0.0, 0.0],
        [0.0, 2.0, 0.0, 0.0],
        [0.0, 0.0, 2.0, 0.0],
    ];
    assert!(refused(scale).contains("scales"));
    let after = json!({"steps":[{"kind":"fixed","value":shift},{"kind":"fixed","value":turn}]});
    assert!(read(after).unwrap_err().contains("after another motion"));
}
fn dot3([a, b, c]: [f64; 3], [d, e, f]: [f64; 3]) -> f64 {
    a * d + b * e + c * f
}
#[test]
fn translation_preserves_coordinates() {
    let (delta, rotation) = motion(&json!({"steps":[{"kind":"translate","value":{"direction":{"resolved":[0,1,0]},"distance":{"kind":"literal","value":7}}}]})).unwrap();
    assert_eq!(delta, [0.0, 7.0, 0.0]);
    assert!(rotation.is_none());
}
#[test]
fn split_refuses_unstated_kept_pieces_and_methods() {
    assert!(normalize(&json!({"kind":"split","value":{"native_options":{},"source_settings":{},"mode":{"kind":"mutual"}}})).is_err());
}

#[test]
fn resolved_picks_preserve_identity_and_refuse_instance_options() {
    let mut selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"feature_result","value":"test:design:feature#1"},
        "resolved":[{"kind":"body","value":"test:model:body#1"}]}]}});
    assert_eq!(
        named(Some(&selection), "body").unwrap(),
        ["test:model:body#1"]
    );
    assert!(named(Some(&selection), "face").is_err());
    selection["picks"]["value"][0]["context"] = json!({"occurrence":"instance"});
    assert!(named(Some(&selection), "body").is_err());
}

#[test]
fn resolved_face_profiles_require_input_membership() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}], "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&design).unwrap();
    let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"feature_result","value":"test:design:feature#1"},
        "resolved":[{"kind":"face","value":"test:brep:face#1"}]}]}});
    assert!(historical(Some(&selection), "consumer", &plan).is_err());
    plan.input_topologies =
        vec![json!({"id":"input","input_of":"consumer","faces":["test:brep:face#1"]})];
    assert_eq!(
        historical(Some(&selection), "consumer", &plan).unwrap()["value"]["faces"],
        json!(["test:brep:face#1"])
    );
    plan.input_topologies[0]["faces"] = json!([]);
    assert!(historical(Some(&selection), "consumer", &plan).is_err());
}

#[test]
fn unresolved_native_body_picks_keep_the_named_refusal() {
    let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"native","value":{}}}]}});
    assert!(moved_bodies(Some(&selection))
        .unwrap_err()
        .contains("native body reference"));
    assert!(named(Some(&selection), "body")
        .unwrap_err()
        .contains("native body reference"));
}

#[test]
fn split_dispatch_uses_resolved_topology_instead_of_the_producer() {
    let selection = |kind: &str| {
        json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"feature_result","value":"test:design:feature#1"},
        "resolved":[{"kind":kind,"value":format!("test:model:{kind}#1")}]}]}})
    };
    for (target, label) in [("body", "split_body"), ("face", "split_face")] {
        for tool in ["body", "face"] {
            let operation = json!({"kind":"split","value":{"native_options":{},"source_settings":{},
                "mode":{"kind":"by_tools","targets":selection(target),
                    "tools":{"kind":"geometry","tools":selection(tool),"extend":{"kind":"off"}},
                    "method":{"kind":"intersect"}}}});
            let row = normalize(&operation).unwrap();
            assert_eq!(row["kind"], label);
            assert_eq!(
                row["value"]["tool"]["kind"],
                if tool == "face" { "faces" } else { "body" }
            );
        }
    }
    let ambiguous = json!({"target":{"kind":"feature_result","value":"test:design:feature#1"},
        "resolved":[{"kind":"body","value":"test:model:body#1"},{"kind":"face","value":"test:model:face#1"}]});
    assert!(selection_kind(&ambiguous).is_none());
}

#[test]
fn a_body_split_by_a_datum_plane_takes_that_plane() {
    let split = |tools: Value, settings: Value| {
        normalize(
            &json!({"kind":"split","value":{"native_options":{},"source_settings":settings,
            "mode":{"kind":"by_tools","targets":{"at":{"kind":"input"},"picks":{"kind":"named","value":[
                {"target":{"kind":"native","value":{}},"resolved":[{"kind":"body","value":"test:model:body#1"}]}]}},
                "tools":tools,"kept":{"kind":"all","value":{"form":"bodies"}}}}}),
        )
    };
    let plane = |relation: &str| {
        json!({"kind":"plane","inputs":[{"role":{"subject":"whole","relation":{"kind":relation}},
            "reference":{"kind":"picks","value":{"at":{"kind":"input"},"picks":{"kind":"named","value":[
                {"target":{"kind":"datum","value":{"feature":"test:design:feature#1"}}}]}}}}],
            "after":[],"resolved_in":{}})
    };
    let extended = || json!({"f3d:extend_splitting_tool":{"kind":"bool","value":{"kind":"literal","value":true}}});
    let row = split(plane("coincident"), extended()).unwrap();
    assert_eq!(row["kind"], "split_body");
    assert_eq!(
        row["value"]["tool"],
        json!({"kind":"plane","value":{"plane":"test:design:feature#1"}})
    );
    // Another setting is not known to say nothing, nor is this one of a tool with bounds.
    assert!(split(plane("coincident"), json!({"f3d:other":{}})).is_err());
    assert!(split(json!({"kind":"geometry"}), extended()).is_err());
    assert!(split(plane("parallel"), extended()).is_err());
}

#[test]
fn a_body_split_keeps_every_piece_by_faces_or_by_sketch_curves() {
    let picks = |rows: Value| json!({"at":{"kind":"input"},"picks":{"kind":"named","value":rows}});
    let resolved = |kind: &str| {
        picks(
            json!([{"target":{"kind":"feature_result","value":"test:design:feature#1"},
            "resolved":[{"kind":kind,"value":"test:model:entity#1"}]}]),
        )
    };
    let split = |tools: Value, method: Option<Value>, form: &str| {
        let mut mode = json!({"kind":"by_tools","targets":resolved("body"),
            "tools":{"kind":"geometry","tools":tools,"extend":{"kind":"extended"}},
            "kept":{"kind":"all","value":{"form":form}}});
        if let Some(method) = method {
            mode["method"] = method;
        }
        normalize(
            &json!({"kind":"split","value":{"native_options":{},"source_settings":{},"mode":mode}}),
        )
    };
    let row = split(resolved("face"), None, "bodies").unwrap();
    assert_eq!(row["kind"], "split_body");
    assert_eq!(row["value"]["tool"]["kind"], "faces");
    assert_eq!(row["value"]["extend"], true);
    // The pieces of a body are bodies.
    assert!(split(resolved("face"), None, "faces").is_err());
    let curves =
        picks(json!([{"target":{"kind":"sketch_entity","value":"test:model:sketch-entity#1"}}]));
    let swept = json!({"kind":"project","value":{"kind":"sketch_normal"}});
    let row = split(curves.clone(), Some(swept), "bodies").unwrap();
    assert_eq!(row["value"]["tool"], json!({"kind":"path","value":curves}));
    // Curves cut only by being swept, and the source has to say how.
    assert!(split(curves, None, "bodies").is_err());
}

#[test]
fn a_split_target_may_resolve_to_several_bodies() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&design).unwrap();
    plan.input_topologies = vec![json!({"id":"input","input_of":"split",
        "bodies":["test:model:body#1","test:model:body#3","test:model:body#4"],
        "faces":["test:model:face#1","test:model:face#2"]})];
    let sketches = Sketches::new(&design);
    let binder = Binder::new(&design);
    let targets = |bodies: Value| {
        json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[
            {"target":{"kind":"native","value":{}},
            "native":{"codec":"f3d","value":{"kind":"integers","value":[12]}},
            "resolved":bodies}]}})
    };
    let bodies = |ids: &[&str]| {
        json!(ids
            .iter()
            .map(|id| json!({"kind":"body","value":id}))
            .collect::<Vec<_>>())
    };
    let tool = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[
        {"target":{"kind":"feature_result","value":"test:design:feature#1"},
        "resolved":[{"kind":"face","value":"test:model:face#1"}]}]}});
    let operation = json!({"kind":"split","value":{"mode":{"kind":"by_tools",
        "targets":targets(bodies(&["test:model:body#4","test:model:body#3","test:model:body#1"])),
        "tools":{"kind":"geometry","tools":tool,"extend":{"kind":"extended"}},
        "kept":{"kind":"all","value":{"form":"bodies"}}},
        "native_options":{},"source_settings":{}}});
    assert_eq!(normalize(&operation).unwrap()["kind"], "split_body");
    let (row, dependencies) = project(&operation, "split", &plan, &sketches, &binder).unwrap();
    assert!(dependencies.is_empty());
    assert_eq!(
        row["value"]["targets"],
        json!({"kind":"historical","value":{"state":"input",
            "bodies":["test:model:body#4","test:model:body#3","test:model:body#1"]}})
    );
    assert_eq!(
        row["value"]["tool"],
        json!({"kind":"faces","value":{"kind":"historical","value":{"state":"input",
            "faces":["test:model:face#1"],"native":"design input faces"}}})
    );
    // A repeated body is no target list, and another topology kind is no body.
    let repeated = targets(json!([{"kind":"body","value":"test:model:body#1"},
        {"kind":"body","value":"test:model:body#1"}]));
    let mut operation = operation.clone();
    operation["value"]["mode"]["targets"] = repeated;
    assert!(project(&operation, "split", &plan, &sketches, &binder)
        .unwrap_err()
        .contains("repeats a body"));
    let mut mixed = targets(bodies(&["test:model:body#1"]));
    mixed["picks"]["value"].as_array_mut().unwrap().push(json!({
        "target":{"kind":"native","value":{}},
        "resolved":[{"kind":"face","value":"test:model:face#1"}]}));
    let mut operation = operation.clone();
    operation["value"]["mode"]["targets"] = mixed;
    assert!(project(&operation, "split", &plan, &sketches, &binder)
        .unwrap_err()
        .contains("another topology kind"));
}

#[test]
fn a_splitting_tool_known_only_by_its_witness_cuts_at_that_plane() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&design).unwrap();
    plan.input_topologies =
        vec![json!({"id":"input","input_of":"split","bodies":["test:model:body#1"]})];
    let sketches = Sketches::new(&design);
    let binder = Binder::new(&design);
    let tool = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[
        {"target":{"kind":"native","value":{}},
        "native":{"codec":"f3d","value":{"kind":"integers","value":[9]}},
        "witness":{"curves":[],"surface":{"kind":"plane","origin":{"x":1,"y":2,"z":3},
            "normal":{"x":0.6,"y":0,"z":0.8},"u_axis":{"x":0.8,"y":0,"z":-0.6}}}}]}});
    let operation = json!({"kind":"split","value":{"mode":{"kind":"by_tools",
        "targets":{"at":{"kind":"input"},"picks":{"kind":"named","value":[
            {"target":{"kind":"feature_result","value":"test:design:feature#1"},
            "resolved":[{"kind":"body","value":"test:model:body#1"}]}]}},
        "tools":{"kind":"geometry","tools":tool,"extend":{"kind":"extended"}},
        "kept":{"kind":"all","value":{"form":"bodies"}}},
        "native_options":{},"source_settings":{}}});
    assert_eq!(normalize(&operation).unwrap()["kind"], "split_body");
    let (row, _) = project(&operation, "split", &plan, &sketches, &binder).unwrap();
    assert_eq!(
        row["value"]["tool"],
        json!({"kind":"plane","value":{"plane":{"origin":{"x":1.0,"y":2.0,"z":3.0},
            "normal":{"x":0.6,"y":0.0,"z":0.8}}}})
    );
}

#[test]
fn a_split_target_that_states_its_doubt_is_still_refused() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&design).unwrap();
    plan.input_topologies = vec![json!({"id":"input","input_of":"split",
        "bodies":["test:model:body#1","test:model:body#3"]})];
    let sketches = Sketches::new(&design);
    let binder = Binder::new(&design);
    // The reader could not decide whether one record means one body or the other: its
    // candidates are no target list, they are readings of one pick.
    let operation = json!({"kind":"split","value":{"mode":{"kind":"by_tools",
        "targets":{"at":{"kind":"input"},"picks":{"kind":"named","value":[
            {"target":{"kind":"native","value":{}},
            "resolved":[{"kind":"body","value":"test:model:body#1"}],
            "resolution":{"kind":"unresolved","reason":"multiple_candidates",
                "candidates":[{"kind":"body","value":"test:model:body#1"},
                    {"kind":"body","value":"test:model:body#3"}]}}]}},
        "tools":{"kind":"geometry","tools":{"at":{"kind":"input"},"picks":{"kind":"named","value":[
            {"target":{"kind":"feature_result","value":"test:design:feature#1"},
            "resolved":[{"kind":"face","value":"test:model:face#1"}]}]}},
            "extend":{"kind":"extended"}},
        "kept":{"kind":"all","value":{"form":"bodies"}}},
        "native_options":{},"source_settings":{}}});
    assert!(project(&operation, "split", &plan, &sketches, &binder)
        .unwrap_err()
        .contains("resolution"));
}

#[test]
fn a_face_split_target_may_resolve_to_several_faces() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&design).unwrap();
    plan.input_topologies = vec![json!({"id":"input","input_of":"split",
        "bodies":["test:model:body#1"],
        "faces":["test:model:face#1","test:model:face#2"]})];
    let sketches = Sketches::new(&design);
    let binder = Binder::new(&design);
    let picks = |rows: Value| json!({"at":{"kind":"input"},"picks":{"kind":"named","value":rows}});
    let operation = json!({"kind":"split","value":{"mode":{"kind":"by_tools",
        "targets":picks(json!([{"target":{"kind":"native","value":{}},
            "resolved":[{"kind":"face","value":"test:model:face#1"},
                {"kind":"face","value":"test:model:face#2"}]}])),
        "tools":{"kind":"geometry","tools":picks(json!([
            {"target":{"kind":"feature_result","value":"test:design:feature#1"},
            "resolved":[{"kind":"face","value":"test:model:face#1"}]}])),
            "extend":{"kind":"extended"}},
        "kept":{"kind":"all","value":{"form":"faces"}},
        "method":{"kind":"intersect"}},
        "native_options":{},"source_settings":{}}});
    assert_eq!(normalize(&operation).unwrap()["kind"], "split_face");
    let (row, _) = project(&operation, "split", &plan, &sketches, &binder).unwrap();
    assert_eq!(
        row["value"]["targets"],
        json!({"kind":"historical","value":{"state":"input",
            "faces":["test:model:face#1","test:model:face#2"],
            "native":"design input faces"}})
    );
}

#[test]
fn removed_bodies_are_bodies_of_the_input_state() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&design).unwrap();
    plan.input_topologies =
        vec![json!({"id":"input","input_of":"remove","bodies":["test:brep:body#1"]})];
    let sketches = Sketches::new(&design);
    let binder = Binder::new(&design);
    let run_at = |at: Value, body: &str, retain: &str| {
        let operation = json!({"kind":"delete_bodies","value":{"native_options":{},
            "source_settings":{},"retain":retain,"bodies":{"at":at,
            "picks":{"kind":"named","value":[{"target":{"kind":"native","value":{}},
                "resolved":[{"kind":"body","value":body}]}]}}}});
        project(&operation, "remove", &plan, &sketches, &binder)
    };
    let run = |body: &str, retain: &str| run_at(json!({"kind":"input"}), body, retain);
    let (row, _) = run("test:brep:body#1", "delete_selected").unwrap();
    assert_eq!(
        row,
        json!({"kind":"delete_body","value":{"mode":"delete_selected","bodies":
            {"kind":"historical","value":{"state":"input","bodies":["test:brep:body#1"]}}}})
    );
    // A pick in an earlier state names a body the input still holds, or none.
    let earlier = json!({"kind":"pinned","value":{"kind":"after","value":
        {"kind":"feature","value":"earlier"}}});
    let (pinned, _) = run_at(earlier.clone(), "test:brep:body#1", "delete_selected").unwrap();
    assert_eq!(pinned, row);
    assert!(run_at(earlier, "test:brep:body#2", "delete_selected").is_err());
    assert!(run("test:brep:body#2", "delete_selected").is_err());
    assert!(run("test:brep:body#1", "").is_err());
}

#[test]
fn boolean_projection_keeps_both_produced_operands() {
    let d = json!({"scopes":[{"definition":"part","roots":["root"]}],"containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&d).unwrap();
    for (id, position) in [("target-maker", 0), ("tool-maker", 1), ("f", 2)] {
        plan.positions.insert(id.into(), position);
    }
    plan.result_topologies = vec![
        json!({"output_of":"target-maker","members":[{"kind":"body","id":"test:model:body#target"}]}),
        json!({"output_of":"tool-maker","members":[{"kind":"body","id":"test:model:body#tool"}]}),
    ];
    let sketches = Sketches::new(&d);
    let binder = Binder::new(&d);
    // The design wire states a native pick's source name beside its target.
    let pick = |id: &str| json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"native","value":{}},"native":{"codec":"synthetic","value":{"kind":"text","value":"opaque"}},"resolved":[{"kind":"body","value":id}]}]}});
    for op in ["join", "cut", "intersect"] {
        for keep in [true, false] {
            let mut operation = json!({"kind":"combine","value":{"target":pick("test:model:body#target"),"tools":pick("test:model:body#tool"),"op":{"kind":op},"tools_after":if keep {"kept"} else {"consumed"},"native_options":{},"source_settings":{}}});
            let (row, dependencies) = project(&operation, "f", &plan, &sketches, &binder).unwrap();
            assert_eq!(row["value"]["op"], op);
            assert_eq!(row["value"]["keep_tools"], keep);
            for (operand, producer, body) in [
                ("target", "target-maker", "target"),
                ("tools", "tool-maker", "tool"),
            ] {
                assert_eq!(
                    row["value"]["operands"][operand],
                    json!({"kind":"generated","value":{"bodies":[{"feature":producer,"local_id":format!("test:model:body#{body}")}]}})
                );
            }
            assert_eq!(dependencies, ["target-maker", "tool-maker"]);
            operation["value"]["tools"] = pick("test:model:body#never-produced");
            assert!(project(&operation, "f", &plan, &sketches, &binder)
                .unwrap_err()
                .contains("no unique earlier stored result"));
        }
    }
    plan.positions.insert("tool-maker".into(), 3);
    assert!(combine_selection(Some(&pick("test:model:body#tool")), "f", &plan).is_err());
}

#[test]
fn copied_bodies_are_a_copy_that_does_not_move() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let plan = Plan::new(&design).unwrap();
    let (sketches, binder) = (Sketches::new(&design), Binder::new(&design));
    let run = |target: &str| {
        let operation = json!({"kind":"extract","value":{"source":{"at":{"kind":"input"},
            "picks":{"kind":"named","value":[{"target":{"kind":target,"value":"b"},
                "resolved":[{"kind":target,"value":"b"}]}]}}}});
        project(&operation, "f", &plan, &sketches, &binder)
    };
    let (row, _) = run("body").unwrap();
    assert_eq!(row["kind"], "move_body");
    assert_eq!(
        row["value"]["bodies"],
        json!({"kind":"bodies","value":["b"]})
    );
    assert_eq!(row["value"]["copies"], 1);
    assert!(run("face").unwrap_err().contains("only to bodies"));
}

#[test]
fn native_face_picks_keep_the_named_refusal() {
    let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"native","value":{}}}]}});
    assert_eq!(
        named(Some(&selection), "face").unwrap_err(),
        "a native face reference is not supported yet"
    );
}

#[test]
fn accepted_combine_operands_do_not_require_stored_result_resolution() {
    let d = json!({"scopes":[{"definition":"part","roots":["root"]}],"containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let plan = Plan::new(&d).unwrap();
    let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"feature_result","value":"test:design:feature#1"},
        "resolved":[{"kind":"body","value":"test:model:body#1"}]}]}});
    let (row, dependencies) = combine_selection(Some(&selection), "consumer", &plan).unwrap();
    assert_eq!(row, json!({"kind":"bodies","value":["test:model:body#1"]}));
    assert!(dependencies.is_empty());
    let native = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"native","value":{}}}]}});
    assert_eq!(
        combine_selection(Some(&native), "consumer", &plan).unwrap_err(),
        // The refusal now also says why no body could be bound.
        "a native body reference is not supported yet: no resolved body in an earlier evaluation"
    );
}

#[test]
fn a_combine_operand_in_the_state_before_it_needs_no_single_producer() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&design).unwrap();
    let pick = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"native","value":{}},
        "resolved":[{"kind":"body","value":"test:model:body#1"}]}]}});
    assert!(combine_selection(Some(&pick), "consumer", &plan).is_err());
    let set = |id: &str| BTreeSet::from([id.to_owned()]);
    let bodies = set("test:model:body#1");
    plan.combine_inputs.insert("consumer".into(), bodies);
    assert_eq!(
        combine_selection(Some(&pick), "consumer", &plan).unwrap().0,
        json!({"kind":"bodies","value":["test:model:body#1"]})
    );
    let bodies = set("test:model:body#2");
    plan.combine_inputs.insert("consumer".into(), bodies);
    assert!(combine_selection(Some(&pick), "consumer", &plan).is_err());
    // One that another component made is in no state of this component's steps.
    plan.foreign_bodies = set("test:model:body#1");
    assert_eq!(
        combine_selection(Some(&pick), "consumer", &plan).unwrap().0,
        json!({"kind":"bodies","value":["test:model:body#1"]})
    );
}

#[test]
fn body_operands_bind_only_to_the_consumers_evaluation() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&design).unwrap();
    plan.input_topologies = vec![json!({"id":"input","input_of":"consumer",
        "bodies":["test:model:body#1"],"faces":["test:model:face#1"],
        "face_owners":[{"face":"test:model:face#1","body":"test:model:body#1"}],
        "edges":["test:model:edge#1"],"edge_geometry":[{"edge":"test:model:edge#1","faces":["test:model:face#1"]}]})];
    for (target, resolved) in [
        (json!({"kind":"body","value":"test:model:body#1"}), None),
        (
            json!({"kind":"feature_result","value":"test:design:feature#1"}),
            Some(json!({"kind":"body","value":"test:model:body#1"})),
        ),
        (
            json!({"kind":"native","value":{}}),
            Some(json!({"kind":"body","value":"test:model:body#1"})),
        ),
        (
            json!({"kind":"native","value":{}}),
            Some(json!({"kind":"face","value":"test:model:face#1"})),
        ),
        (
            json!({"kind":"native","value":{}}),
            Some(json!({"kind":"edge","value":"test:model:edge#1"})),
        ),
    ] {
        let mut pick = json!({"target":target});
        if let Some(resolved) = resolved {
            pick["resolved"] = json!([resolved]);
        }
        let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[pick]}});
        assert_eq!(
            input_bodies(&selection, "consumer", &plan).unwrap(),
            ["test:model:body#1"]
        );
        assert!(input_bodies(&selection, "later", &plan).is_err());
    }
    let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"native","value":{}},"resolved":[{"kind":"body","value":"test:model:body#later"}]}]}});
    assert!(input_bodies(&selection, "consumer", &plan)
        .unwrap_err()
        .contains("not resolved"));
}

#[test]
fn native_body_face_witness_uses_the_extent_resolver() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&design).unwrap();
    let surface = json!({"kind":"plane","origin":{"x":0,"y":0,"z":7},"normal":{"x":0,"y":0,"z":1}});
    plan.input_topologies = vec![json!({"id":"input","input_of":"consumer",
        "bodies":["body"],"faces":["face"],"face_owners":[{"face":"face","body":"body"}],
        "face_geometry":[{"face":"face","surface":surface,"reversed":false}]})];
    let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"native","value":{}},"witness":{"surface":surface}}]}});
    assert_eq!(
        input_bodies(&selection, "consumer", &plan).unwrap(),
        ["body"]
    );
    plan.input_topologies[0]["bodies"] = json!([]);
    assert!(input_bodies(&selection, "consumer", &plan).is_err());
}

#[test]
fn native_body_edge_witness_requires_unique_input_ownership() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&design).unwrap();
    let start = json!({"x":0,"y":0,"z":0});
    let end = json!({"x":2,"y":0,"z":0});
    let point = json!({"x":1,"y":0,"z":0});
    plan.input_topologies = vec![json!({"id":"input","input_of":"consumer",
        "bodies":["body"],"edges":["edge"],
        "face_owners":[{"face":"face","body":"body"}],
        "edge_geometry":[{"edge":"edge","faces":["face"],"start":start,"end":end,"interior":point}]})];
    let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"native","value":{}},"witness":{"endpoints":[start,end],"point":point}}]}});
    assert_eq!(
        input_bodies(&selection, "consumer", &plan).unwrap(),
        ["body"]
    );
    plan.input_topologies[0]["face_owners"] = json!([]);
    assert!(input_bodies(&selection, "consumer", &plan).is_err());
}

#[test]
fn split_face_normalization_preserves_sketch_tools() {
    for (kind, ids) in [
        ("sketch", vec!["test:model:sketch#1"]),
        (
            "sketch_entity",
            vec!["test:model:sketch-entity#1", "test:model:sketch-entity#2"],
        ),
    ] {
        let picks: Vec<_> = ids
            .iter()
            .map(|id| json!({"target":{"kind":kind,"value":id}}))
            .collect();
        let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":picks}});
        let operation = json!({"kind":"split","value":{"native_options":{},"source_settings":{},
            "mode":{"kind":"by_tools","targets":{"at":{"kind":"input"},"picks":{"kind":"named","value":[{
                "target":{"kind":"entity","value":{}},"resolved":[{"kind":"face","value":"test:model:face#1"}]}]}},
                "tools":{"kind":"geometry","tools":selection,"extend":{"kind":"extended"}},"method":{"kind":"intersect"}}}});
        let row = normalize(&operation).unwrap();
        assert_eq!(row["kind"], "split_face");
        assert_eq!(
            row["value"]["method"],
            json!({"kind":"surface_intersection","extend":true})
        );
        if kind == "sketch" {
            assert_eq!(
                row["value"]["tool"],
                json!({"kind":"sketch","value":ids[0]})
            );
        } else {
            assert_eq!(
                row["value"]["tool"],
                json!({"kind":"path","value":selection})
            );
        }
    }
}

#[test]
fn a_body_named_by_its_feature_needs_one_held_result_of_an_earlier_feature() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&design).unwrap();
    plan.positions = [("maker", 0), ("consumer", 1), ("later", 2)]
        .map(|(id, at)| (id.to_owned(), at))
        .into();
    plan.target_producers = [("maker", vec!["body"]), ("later", vec!["body"])]
        .map(|(id, made)| (id.to_owned(), made.into_iter().map(str::to_owned).collect()))
        .into();
    plan.input_topologies = vec![json!({"id":"input","input_of":"consumer","bodies":["body"]})];
    let named = |feature: &str| {
        json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"feature_result","value":feature}}]}})
    };
    let maker = named("maker");
    assert_eq!(input_bodies(&maker, "consumer", &plan).unwrap(), ["body"]);
    let later = input_bodies(&named("later"), "consumer", &plan).unwrap_err();
    assert!(later.contains("does not come earlier"), "{later}");

    // The pick's own resolution decides, not the feature.
    let mut resolved = maker.clone();
    resolved["picks"]["value"][0]["resolved"] = json!([{"kind":"body","value":"absent"}]);
    assert!(input_bodies(&resolved, "consumer", &plan).is_err());

    // A body the pick does not name stays outside the Boolean, so the Boolean is refused.
    plan.input_topologies[0]["bodies"] = json!(["body", "other"]);
    assert_eq!(input_bodies(&maker, "consumer", &plan).unwrap(), ["body"]);
    let some = crate::design_history::ops::all_input_bodies(&maker, "consumer", &plan).unwrap_err();
    assert!(some.contains("only some input bodies"), "{some}");

    plan.input_topologies[0]["bodies"] = json!(["other"]);
    let consumed = input_bodies(&maker, "consumer", &plan).unwrap_err();
    assert!(consumed.contains("consumed"), "{consumed}");

    plan.target_producers
        .insert("maker".into(), vec!["body".into(), "other".into()]);
    let several = input_bodies(&maker, "consumer", &plan).unwrap_err();
    assert!(several.contains("made 2 bodies"), "{several}");
    plan.target_producers.clear();
    let unstored = input_bodies(&maker, "consumer", &plan).unwrap_err();
    assert!(unstored.contains("without a stored result"), "{unstored}");
}

#[test]
fn bounded_edge_body_targets_keep_input_membership_ambiguity_and_ownership_checks() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let mut plan = Plan::new(&design).unwrap();
    let face = json!({"kind":"generated","value":{"kind":"face","feature":"base"}});
    let end = json!({"kind":"generated","value":{"kind":"face","feature":"cap"}});
    let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"entity","value":{"kind":"bounded","value":{"faces":[face],"ends":[end]}}}}]}});
    let state = json!({"id":"before","input_of":"consumer","bodies":["body"],
        "edges":["a"],"faces":["side","cap"],"face_owners":[{"face":"side","body":"body"}],
        "entity_names":[{"entity":{"kind":"face","value":"side"},"name":face},
            {"entity":{"kind":"face","value":"cap"},"name":end}],
        "edge_geometry":[{"edge":"a","faces":["side"]},{"edge":"b","faces":["side"]}]});
    // This shared target path is used by holes, sweeps, and Boolean operands.
    plan.input_topologies = vec![state.clone()];
    assert_eq!(
        input_bodies(&selection, "consumer", &plan).unwrap(),
        ["body"]
    );
    assert!(input_bodies(&selection, "later", &plan).is_err());
    plan.input_topologies[0]["edges"] = json!(["a", "b"]);
    assert!(input_bodies(&selection, "consumer", &plan).is_err());
    plan.input_topologies[0] = state.clone();
    plan.input_topologies[0]["edges"] = json!([]);
    assert!(input_bodies(&selection, "consumer", &plan).is_err());
    plan.input_topologies[0] = state;
    plan.input_topologies[0]["face_owners"][0]["body"] = json!("outside");
    assert!(input_bodies(&selection, "consumer", &plan).is_err());
}

#[test]
fn only_a_selection_without_any_resolved_pick_is_left_to_the_record() {
    let selection =
        |picks: Value| json!({"at":{"kind":"input"},"picks":{"kind":"named","value":picks}});
    let native = json!({"target":{"kind":"native","value":{}}});
    let resolved = json!({"target":{"kind":"native","value":{}},
        "resolved":[{"kind":"face","value":"member"}]});
    assert!(unpicked(Some(&selection(json!([native])))));
    assert!(!unpicked(Some(&selection(json!([native, resolved])))));
    assert!(!unpicked(Some(&selection(json!([])))));
    assert!(!unpicked(None));
}

#[test]
fn a_body_split_by_a_datum_plane_ignores_the_extension_of_the_plane() {
    let split = |settings: Value, target: Value| {
        normalize(
            &json!({"kind":"split","value":{"native_options":{},"source_settings":settings,"mode":{
            "kind":"by_tools","targets":{"at":{"kind":"input"},"picks":{"kind":"named","value":[
                {"target":{"kind":"native","value":{}},"resolved":[{"kind":"body","value":"b"}]}]}},
            "tools":{"kind":"plane","after":[],"resolved_in":{},"inputs":[{
                "role":{"subject":"whole","relation":{"kind":"coincident"}},
                "reference":{"kind":"picks","value":{"at":{"kind":"input"},
                    "picks":{"kind":"named","value":[{"target":target,"native":{"codec":"test"}}]}}}}]},
            "kept":{"kind":"all","value":{"form":"bodies"}}}}}),
        )
    };
    let extended = |value: bool| {
        json!({"f3d:extend_splitting_tool":
            {"kind":"bool","value":{"kind":"literal","value":value}}})
    };
    let datum = json!({"kind":"datum","value":{"feature":"plane"}});
    for settings in [json!({}), extended(true)] {
        let row = split(settings, datum.clone()).unwrap();
        assert_eq!(row["kind"], "split_body");
        assert_eq!(
            row["value"]["tool"],
            json!({"kind":"plane","value":{"plane":"plane"}})
        );
    }
    assert!(split(extended(false), datum).is_err());
    // A plane of the origin is no step of the design: it is given by its place.
    for (entity, normal) in [
        ("xy_plane", [0.0, 0.0, 1.0]),
        ("xz_plane", [0.0, 1.0, 0.0]),
        ("yz_plane", [1.0, 0.0, 0.0]),
    ] {
        let target = json!({"kind":"principal","value":{"entity":entity}});
        let row = split(json!({}), target).unwrap();
        assert_eq!(
            row["value"]["tool"]["value"]["plane"],
            json!({"origin": super::super::json::xyz([0.0; 3]), "normal": super::super::json::xyz(normal)})
        );
    }
    for target in [
        json!({"kind":"principal","value":{"entity":"z_axis"}}),
        json!({"kind":"principal","value":{"entity":"xy_plane","container":"part"}}),
    ] {
        assert!(split(json!({}), target).is_err());
    }
    let face = json!({"kind":"face","value":"f"});
    assert!(split(json!({}), face)
        .unwrap_err()
        .contains("not one datum plane"));
}
