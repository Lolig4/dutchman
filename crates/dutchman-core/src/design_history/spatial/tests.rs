use super::*;

fn design() -> Value {
    json!({"spatial_sketches":[{"id":"s","owner":"f","profiles":[]}],
        "spatial_sketch_entities":[{"id":"e","sketch":"s","construction":false,
            "roles":[],"definition":{"kind":"free","value":{"kind":"line","value":{
                "start":[1,2,3],"end":[4,6,9]}}}}]})
}

#[test]
fn preserves_solved_line_coordinates() {
    let (_, entities, constraints) = project(&design(), "s").unwrap();
    assert_eq!(
        entities[0]["geometry"]["start"],
        json!({"x":1.0,"y":2.0,"z":3.0})
    );
    assert!(constraints.is_empty());
}

#[test]
fn refuses_regions_and_unresolved_include() {
    for case in ["region", "include", "roles", "duplicate"] {
        let mut design = design();
        match case {
            "region" => design["spatial_sketches"][0]["profiles"] = json!([{}]),
            "include" => {
                design["spatial_sketch_entities"][0]["definition"] = json!({"kind":"include"})
            }
            "roles" => design["spatial_sketch_entities"][0]["roles"] = json!([{}]),
            _ => {
                let entity = design["spatial_sketch_entities"][0].clone();
                design["spatial_sketch_entities"]
                    .as_array_mut()
                    .unwrap()
                    .push(entity);
            }
        }
        assert!(project(&design, "s").is_err(), "{case}");
    }
}

/// The relations one design states, the entities they name, and the parameter they drive.
fn stated(rows: Value) -> Value {
    let mut design = design();
    let mut second = design["spatial_sketch_entities"][0].clone();
    second["id"] = json!("f");
    design["spatial_sketch_entities"]
        .as_array_mut()
        .unwrap()
        .push(second);
    design["spatial_sketch_constraints"] = rows;
    design
}

fn ids() -> BTreeSet<&'static str> {
    BTreeSet::from(["e", "f"])
}

fn carried(row: &Value) -> Carried {
    constraint_row(row, "s", &ids()).unwrap()
}

fn definition(row: &Value) -> Value {
    match carried(row) {
        Carried::Definition(row) => row["definition"].clone(),
        Carried::Uncarried(why) => panic!("left out: {why}"),
        Carried::Inactive => panic!("inactive"),
    }
}

fn why(row: &Value) -> String {
    match carried(row) {
        Carried::Uncarried(why) => why,
        _ => panic!("carried"),
    }
}

const PARAMETER: &str = "test:design:parameter#1";

#[test]
fn parameter_dimensions_keep_their_spatial_operands() {
    let parameter = || json!({"kind":"parameter","value":PARAMETER});
    let entity = |id: &str| json!({"kind":"entity","value":id});
    for (relation, family) in [
        (
            json!({"kind":"length","value":{"of":["e"],"value":parameter()}}),
            "line_length",
        ),
        (
            json!({"kind":"distance","value":{"a":entity("e"),"b":entity("f"),
                "along":{"kind":"aligned"},"value":parameter()}}),
            "point_distance",
        ),
        (
            json!({"kind":"radial","value":{"of":"e","measure":"radius","value":parameter()}}),
            "radius",
        ),
        (
            json!({"kind":"radial","value":{"of":"e","measure":"diameter","value":parameter()}}),
            "diameter",
        ),
        (
            json!({"kind":"midpoint","value":{"point":entity("e"),"of":entity("f")}}),
            "midpoint",
        ),
    ] {
        let row = json!({"id":"test:design:constraint#1","relation":relation});
        let projected = definition(&row);
        assert_eq!(projected["kind"], family);
        if family != "midpoint" {
            assert_eq!(projected["parameter"], PARAMETER);
        }
    }
}

#[test]
fn a_directed_distance_and_an_ellipse_radius_are_left_out() {
    let parameter = || json!({"kind":"parameter","value":PARAMETER});
    let entity = |id: &str| json!({"kind":"entity","value":id});
    for (relation, reason) in [
        (
            json!({"kind":"distance","value":{"a":entity("e"),"b":entity("f"),
                "along":{"kind":"horizontal"},"value":parameter()}}),
            "distance: a distance along an axis is not supported yet",
        ),
        (
            json!({"kind":"distance","value":{"a":entity("e"),"b":entity("f"),
                "along":{"kind":"aligned"},"doubled":true,"value":parameter()}}),
            "distance: a distance measured across a centerline is not supported yet",
        ),
        (
            json!({"kind":"radial","value":{"of":"e","measure":"major_radius","value":parameter()}}),
            "radial: an ellipse's major or minor radius is not supported yet",
        ),
        (
            json!({"kind":"concentric","value":{"a":entity("e"),"b":entity("f")}}),
            "concentric: not supported yet",
        ),
        (
            json!({"kind":"length","value":{"of":["e","f"],"value":parameter()}}),
            "length: the total length of several curves is not supported yet",
        ),
    ] {
        let row = json!({"id":"test:design:constraint#1","relation":relation});
        assert_eq!(why(&row), reason);
    }
}

#[test]
fn native_forms_and_their_options_leave_the_relation_out_not_the_sketch() {
    let row = |relation: Value, options: Value| {
        json!({"id":"test:design:constraint#1","relation":relation,
            "native_options":options,"source_settings":{}})
    };
    let native = |kind: &str| {
        json!({"kind":"native","value":{"kind":kind,
            "operands":[{"kind":"entity","value":"e"}],"values":[]}})
    };
    assert_eq!(
        why(&row(native("f3d:parallel_to_direction"), json!({}))),
        "native \"f3d:parallel_to_direction\": not supported yet"
    );
    assert_eq!(
        why(&row(
            native("f3d:Linear Dimension"),
            json!({"f3d:native_state":1})
        )),
        "native \"f3d:Linear Dimension\": its source options are not read"
    );
    assert_eq!(
        why(&row(
            json!({"kind":"coincident","value":{"a":{"kind":"entity","value":"e"},
                "b":{"kind":"entity","value":"f"}}}),
            json!({"f3d:operand.0.field":1})
        )),
        "coincident: its source options are not read"
    );
}

#[test]
fn the_sketch_reports_once_how_many_relations_it_lost() {
    let entity = |id: &str| json!({"kind":"entity","value":id});
    let source = stated(json!([
        {"id":"test:design:constraint#1","sketch":"s",
            "relation":{"kind":"coincident","value":{"a":entity("e"),"b":entity("f")}},
            "native_options":{},"source_settings":{}},
        {"id":"test:design:constraint#2","sketch":"s","name":"height",
            "relation":{"kind":"native","value":{"kind":"f3d:Linear Dimension",
                "operands":[],"values":[]}},"native_options":{"f3d:native_state":1},"source_settings":{}},
        {"id":"test:design:constraint#3","sketch":"s",
            "relation":{"kind":"concentric","value":{"a":entity("e"),"b":entity("f")}},
            "native_options":{},"source_settings":{}},
        {"id":"test:design:constraint#4","sketch":"s",
            "relation":{"kind":"distance","value":{"a":entity("e"),"b":entity("f"),
                "along":{"kind":"aligned"},"value":{"kind":"parameter","value":PARAMETER}}},
            "native_options":{},"source_settings":{}},
    ]));
    let (sketch, _, constraints) = project(&source, "s").unwrap();
    assert_eq!(
        sketch["constraint_loss"],
        json!(
            "2 of 4 constraints not carried (concentric: not supported yet [#3], \
         native \"f3d:Linear Dimension\": its source options are not read [#2 \"height\"]); \
         its solved geometry is exact"
        )
    );
    assert_eq!(constraints.len(), 2);
    assert_eq!(constraints[1]["definition"]["kind"], "point_distance");
}

#[test]
fn a_constraint_on_an_entity_the_sketch_does_not_have_still_stops_the_sketch() {
    let entity = |id: &str| json!({"kind":"entity","value":id});
    for relation in [
        json!({"kind":"coincident","value":{"a":entity("e"),"b":entity("missing")}}),
        json!({"kind":"midpoint","value":{"point":entity("e"),"of":entity("missing")}}),
        json!({"kind":"parallel","value":{"a":entity("missing"),
            "b":{"kind":"model","value":{}}}}),
        json!({"kind":"radial","value":{"of":"missing","measure":"radius",
            "value":{"kind":"parameter","value":PARAMETER}}}),
        json!({"kind":"length","value":{"of":["missing"],
            "value":{"kind":"parameter","value":PARAMETER}}}),
        json!({"kind":"native","value":{"kind":"f3d:Linear Dimension",
            "operands":[{"kind":"entity","value":"missing"}],"values":[]}}),
    ] {
        let row = json!({"id":"test:design:constraint#1","sketch":"s",
            "relation":relation.clone()});
        assert!(constraint_row(&row, "s", &ids()).is_err(), "{relation}");
        let source = stated(json!([row]));
        assert!(project(&source, "s").is_err(), "{relation}");
    }
}

#[test]
fn a_constraint_the_source_switched_off_states_nothing() {
    let relation = json!({"kind":"coincident","value":{"a":{"kind":"entity","value":"e"},
        "b":{"kind":"entity","value":"f"}}});
    for (active, kept) in [
        (json!({"kind":"literal","value":false}), false),
        (json!({"kind":"literal","value":true}), true),
    ] {
        let row = json!({"id":"test:design:constraint#1","sketch":"s",
            "relation":relation.clone(),"active":active,"native_options":{},"source_settings":{}});
        let source = stated(json!([row]));
        let (sketch, _, constraints) = project(&source, "s").unwrap();
        assert_eq!(!constraints.is_empty(), kept);
        assert!(sketch.get("constraint_loss").is_none());
    }
    let row = json!({"id":"test:design:constraint#1","relation":relation,
        "active":{"kind":"parameter","value":PARAMETER},"native_options":{},"source_settings":{}});
    assert_eq!(
        why(&row),
        "coincident: its activity is not a stated on or off"
    );
}

#[test]
fn full_circles_retain_their_parameter_zero() {
    let direction = json!({"x":0.0,"y":-1.0,"z":0.0});
    let projected = curve(&json!({"kind":"bounded","value":{"carrier":{
        "kind":"circle","center":{"x":1.0,"y":2.0,"z":3.0},
        "axis":{"x":0.0,"y":0.0,"z":1.0},"ref_direction":direction,"radius":4.0
    }}}))
    .unwrap();
    assert_eq!(projected["kind"], "circle");
    assert_eq!(projected["reference_direction"], direction);
}

#[test]
fn an_unread_native_curve_keeps_its_identity_and_the_solved_neighbors() {
    let mut source = design();
    source["spatial_sketch_entities"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id":"unread","sketch":"s","construction":false,"roles":[],
            "definition":{"kind":"defined","value":{"form":{"kind":"native","value":"Helix"}}}
        }));
    let (_, entities, _) = project(&source, "s").unwrap();
    assert_eq!(entities.len(), 2);
    assert_eq!(entities[0]["geometry"]["kind"], "line");
    assert_eq!(entities[1]["id"], "unread");
    assert_eq!(
        entities[1]["geometry"],
        json!({"kind":"native","native_kind":"Helix"})
    );
}

#[test]
fn unknown_construction_is_profile_when_picked_and_construction_when_unused() {
    for selected in [None, Some("other"), Some("e"), Some("s")] {
        let mut d = design();
        d["spatial_sketch_entities"][0]["construction"] = Value::Null;
        d["features"] = json!([{"definition":{"operation":{"kind":"sweep","value":{"path":{"picks":{"kind":"named","value":selected.into_iter().map(|id| json!({"target":{"kind":"spatial_sketch_entity","value":id}})).collect::<Vec<_>>()}}}}}}]);
        let result = project(&d, "s");
        if matches!(selected, Some("e" | "s")) {
            let (sketch, entities, _) = result.unwrap();
            assert_eq!(entities[0]["construction"], false);
            assert_eq!(sketch["construction_stated"], false);
            assert!(sketch["construction_notes"].as_array().unwrap().is_empty());
        } else {
            let (sketch, entities, _) = result.unwrap();
            assert_eq!(entities[0]["construction"], true);
            assert_eq!(sketch["construction_notes"].as_array().unwrap().len(), 1);
        }
    }
}

#[test]
fn refused_spatial_carriers_name_the_curve_kind() {
    for family in ["ellipse", "parabola", "hyperbola", "nurbs"] {
        let source = json!({"kind":"bounded","value":{
            "carrier":{"kind":family},"range":[0.,1.]}});
        let reason = curve(&source).unwrap_err();
        assert!(reason.contains(family), "{reason}");
        assert!(reason.contains("bounded"), "{reason}");
    }
}

#[test]
fn spatial_construction_unknown_is_profile_geometry() {
    for state in [Value::Null, json!(false), json!(true)] {
        let mut source = design();
        source["spatial_sketch_entities"][0]["construction"] = state.clone();
        source["features"] = json!([{"selected":"e"}]);
        let (sketch, entities, _) = project(&source, "s").unwrap();
        assert_eq!(entities[0]["construction"], json!(state == json!(true)));
        assert_eq!(sketch.get("construction_stated").is_some(), state.is_null());
    }
}

#[test]
fn mixed_unstated_entities_keep_unused_helpers_and_mark_the_picked_sketch() {
    let mut source = design();
    source["spatial_sketch_entities"][0]["construction"] = Value::Null;
    let mut helper = source["spatial_sketch_entities"][0].clone();
    helper["id"] = json!("helper");
    source["spatial_sketch_entities"]
        .as_array_mut()
        .unwrap()
        .push(helper);
    source["features"] = json!([{"selected":"e"}]);
    let (sketch, entities, _) = project(&source, "s").unwrap();
    assert_eq!(entities[0]["construction"], false);
    assert_eq!(entities[1]["construction"], true);
    assert_eq!(sketch["construction_stated"], false);
    assert_eq!(sketch["construction_notes"].as_array().unwrap().len(), 1);
}

#[test]
fn an_elliptical_arc_is_the_rational_curve_through_it() {
    // Upright, with its long axis along Y.
    let carrier = json!({"kind":"ellipse","center":{"x":1.0,"y":2.0,"z":3.0},
        "axis":{"x":1.0,"y":0.0,"z":0.0},"major_direction":{"x":0.0,"y":1.0,"z":0.0},
        "major_radius":4.0,"minor_radius":2.0});
    let tau = std::f64::consts::TAU;
    for (range, pieces) in [
        (Some([0.3, 1.2]), 1),
        (Some([2.0, 5.0]), 2),
        (Some([1.0, 1.0 + tau]), 4),
        (None, 4),
    ] {
        let mut body = json!({"carrier":carrier});
        if let Some(range) = range {
            body["range"] = json!(range);
        }
        let row = curve(&json!({"kind":"bounded","value":body})).unwrap();
        assert_eq!(row["kind"], "nurbs");
        let poles = row["curve"]["poles"]["points"].as_array().unwrap();
        assert_eq!(poles.len(), 2 * pieces + 1);
        assert_eq!(
            row["curve"]["knots"].as_array().unwrap().len(),
            2 * pieces + 4
        );
        // Every point of every piece lies on the ellipse, and the ends are the arc's own.
        for piece in poles.windows(3).step_by(2) {
            for t in [0.0f64, 0.2, 0.5, 0.9, 1.0] {
                let share = [(1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t), t * t];
                let (mut sum, mut total) = ([0.0; 3], 0.0);
                for (pole, share) in piece.iter().zip(share) {
                    let share = share * pole["weight"].as_f64().unwrap();
                    for (sum, at) in sum.iter_mut().zip(vector(&pole["point"]).unwrap()) {
                        *sum += share * at;
                    }
                    total += share;
                }
                let [x, y, z] = sum.map(|n| n / total);
                let off = ((y - 2.0) / 4.0).powi(2) + ((z - 3.0) / 2.0).powi(2) - 1.0;
                assert!((x - 1.0).abs() < 1e-12 && off.abs() < 1e-12, "{off}");
            }
        }
        let start = range.map_or(0.0, |[start, _]| start);
        let first = vector(&poles[0]["point"]).unwrap();
        assert!((first[1] - 2.0 - 4.0 * start.cos()).abs() < 1e-12);
        assert!((first[2] - 3.0 - 2.0 * start.sin()).abs() < 1e-12);
    }
    let mut flat = carrier.clone();
    flat["minor_radius"] = json!(0.0);
    assert!(curve(&json!({"kind":"bounded","value":{"carrier":flat}})).is_err());
}
