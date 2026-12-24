use super::super::MergedBodies;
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
    assert!(read(json!({"steps":fixed(&turn)})).is_err());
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
    let known = MergedBodies {
        kept: set("test:model:body#2"),
        gone: set("test:model:body#1"),
        empty: BTreeSet::new(),
    };
    plan.merged_bodies.insert("consumer".into(), known);
    assert_eq!(
        combine_selection(Some(&pick), "consumer", &plan).unwrap().0,
        json!({"kind":"bodies","value":["test:model:body#1"]})
    );
    let other = MergedBodies {
        kept: set("test:model:body#2"),
        ..MergedBodies::default()
    };
    plan.merged_bodies.insert("consumer".into(), other);
    assert!(combine_selection(Some(&pick), "consumer", &plan).is_err());
}

#[test]
fn a_combine_target_read_as_several_bodies_is_the_one_the_step_leaves() {
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
    let body = |n: u32| format!("test:model:body#{n}");
    let set = |bodies: &[u32]| {
        bodies
            .iter()
            .map(|n| body(*n))
            .collect::<BTreeSet<String>>()
    };
    let open = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"native","value":{}}}]}});
    let candidates = [1, 2, 3].map(|n| json!({"kind":"body","value":body(n)}));
    let mut target = open.clone();
    target["picks"]["value"][0]["resolution"] = json!({"kind":"unresolved",
        "reason":"multiple_candidates","candidates":candidates});
    let row = json!({"keep_tools":false,"operands":{"target":target,"tools":open}});
    let around = |kept: &[u32], gone: &[u32], empty: &[u32], row: &Value| {
        let mut plan = Plan::new(&design).unwrap();
        let (kept, gone, empty) = (set(kept), set(gone), set(empty));
        let bodies = MergedBodies { kept, gone, empty };
        plan.merged_bodies.insert("consumer".into(), bodies);
        told_by_states(row, "consumer", &plan)
    };
    let told = |kept: &[u32], gone: &[u32], row: &Value| around(kept, gone, &[], row);
    assert_eq!(
        told(&[2, 9], &[1, 3], &row),
        Some((
            json!({"kind":"bodies","value":[body(2)]}),
            json!({"kind":"bodies","value":[body(1), body(3)]}),
        ))
    );
    // A candidate without a face is no tool.
    let (_, tools) = around(&[2], &[1], &[3], &row).unwrap();
    assert_eq!(tools, json!({"kind":"bodies","value":[body(1)]}));
    // Two left, none left, one that was never there, and a body gone that is no candidate.
    assert!(told(&[2, 3], &[1], &row).is_none());
    assert!(told(&[9], &[1, 2, 3], &row).is_none());
    assert!(told(&[2], &[1], &row).is_none());
    assert!(told(&[2], &[1, 3, 9], &row).is_none());
    // Tools that stay do not vanish.
    let mut kept = row.clone();
    kept["keep_tools"] = json!(true);
    assert!(told(&[2], &[1, 3], &kept).is_none());
    // A target with no candidates is not guessed.
    let mut unread = row.clone();
    unread["operands"]["target"] = open.clone();
    assert!(told(&[2], &[1, 3], &unread).is_none());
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
