//! Synthetic cross-crate refusal parity; no production reader switch.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
use dutchman_core::design_port::{read_blends, ReadView, Source};
use dutchman_core::{ir_wire, FeatureOutcome, Loss, Model, Report};
use serde_json::{json, Value};
fn mapped(mut wire: Value) -> (Value, Vec<FeatureOutcome>, Vec<Loss>) {
    // The proof applies only the internal reader's rows. Do not invoke production projection.
    wire["design"] =
        ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap()["design"].clone();
    let model = Model {
        ir: ir_wire::from_value(wire).unwrap(),
        fidelity: None,
        name: "Blend proof".into(),
        source_file: None,
        source_step: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: None,
        assembly: None,
    };
    let mut report = Report::default();
    let mapped = dutchman_solidcraft::mapped_history(&model, &mut report);
    let rows = json!({"features":mapped.features,"sketches":mapped.sketches,
        "parameters":mapped.parameter_values});
    (rows, mapped.outcomes, report.losses().to_vec())
}
#[test]
fn blend_rows_and_named_refusals_match_legacy_without_legacy_arenas() {
    let _integration_test = crate::parallel_test();
    let fid = "synthetic:model:feature#1";
    let ir = cadmpeg_ir::examples::unit_cube().unwrap();
    let base = ir_wire::to_value(&ir).unwrap();
    let edge = base["geometry"]["edges"][0]["id"].clone();
    for (kind, key, law) in [
        ("fillet", "radius", json!({"kind":"constant","radius":1.0})),
        (
            "fillet",
            "radius",
            json!({"kind":"chordal","chord_length":1.0}),
        ),
        (
            "fillet",
            "radius",
            json!({"kind":"variable","points":[{"parameter":0.0,"radius":1.0},{"parameter":1.0,"radius":2.0}]}),
        ),
        ("chamfer", "spec", json!({"kind":"distance","distance":1.0})),
        (
            "chamfer",
            "spec",
            json!({"kind":"two_distances","first":1.0,"second":2.0}),
        ),
        (
            "chamfer",
            "spec",
            json!({"kind":"distance_angle","distance":1.0,"angle":0.5}),
        ),
    ] {
        let mut wire = base.clone();
        // The design layer states each blend dimension as a literal; the variable law stays verbatim.
        let mut design_law = law.clone();
        if law["kind"] != "variable" {
            for (field, value) in design_law.as_object_mut().unwrap().iter_mut() {
                if field != "kind" {
                    *value = json!({"kind":"literal","value":value.clone()});
                }
            }
        }
        let legacy_op = json!({"kind":kind,"value":{"groups":[{"edges":{"kind":"historical","value":{"state":format!("{fid}:design-input"),"edges":[edge],"native":"design input edges"}},(key):law}]}});
        let mut legacy_op = legacy_op;
        if kind == "chamfer" {
            // The history row always states the chamfer side.
            legacy_op["value"]["flip_direction"] = json!(false);
        }
        let feature = json!({"id":fid,"ordinal":0,"name":"Treatment","dependencies":[],"outputs":[],"source_properties":{},"source_content":[],"definition":{"kind":"operation","value":legacy_op}});
        wire["model"]["features"] = json!([feature]);
        let position = |side| json!({"kind":"state","value":{"kind":side,"value":{"kind":"feature","value":fid}}});
        let delta = json!({"records":base["geometry"],"removed":[],"names":[],"owners":{},"members":{},"instance_bodies":[],"poses":[]});
        wire["design"] = json!({"scopes":[{"definition":"part","roots":["root"]}],"containers":[{"kind":"ordered","value":{"id":"root","members":[{"kind":"feature","value":fid}]}}],"features":[{"id":fid,"name":"Treatment","definition":{"operation":{"kind":kind,"value":{"groups":[{"edges":{"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"edge","value":edge}}]}},(key):design_law}]}}}}],"evaluations":[{"id":"in","scope":"part","status":"current","of":position("before"),"content":{"base":{"kind":"empty"},"delta":delta}},{"id":"out","scope":"part","status":"current","of":position("after"),"content":{"base":{"kind":"evaluation","value":"in"},"delta":{"records":{},"removed":[],"names":[],"owners":{},"members":{},"instance_bodies":[],"poses":[]}}}]});
        let topology = legacy_topology(&ir, fid);
        wire["model"]["feature_input_topologies"] = json!([topology]);
        let expected = mapped(wire.clone());
        assert!(!expected.1.is_empty());
        if law.get("kind").and_then(Value::as_str) == Some("variable") {
            assert!(
                expected.1.iter().any(|row| row
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("proven chain direction"))),
                "{:?}",
                expected.1
            );
        }
        for omit in [false, true] {
            let mut input = wire.clone();
            if omit {
                input.as_object_mut().unwrap().remove("model");
            }
            let result = read_blends(&ReadView::from_test_document(input), "part", |_| {
                panic!("fallback concealed missing blend support")
            });
            assert_eq!(result.source, Source::Design);
            assert_eq!(result.rows.len(), 1);
            let row = &result.rows[0];
            assert_eq!(row.feature, wire["design"]["features"][0]);
            assert_eq!(row.operation, legacy_op);
            assert_eq!(row.topology, topology);
            let mut projected = wire.clone();
            projected["model"]["features"][0]["definition"]["value"] = row.operation.clone();
            projected["model"]["feature_input_topologies"] = json!([row.topology]);
            assert_eq!(mapped(projected), expected);
        }
    }
}

// Independent legacy sampling for this synthetic cube's straight edges.
fn legacy_topology(ir: &cadmpeg_ir::CadIr, fid: &str) -> Value {
    let point = |id| {
        let vertex = ir.geometry.vertices.iter().find(|v| v.id == id).unwrap();
        serde_json::to_value(
            ir.geometry
                .points
                .iter()
                .find(|p| p.id == vertex.point)
                .unwrap()
                .position(),
        )
        .unwrap()
    };
    let mut samples = ir.geometry.edges.iter().map(|edge| {
        let start = point(edge.start().unwrap().clone());
        let end = point(edge.end().unwrap().clone());
        let vector = |mid: bool| {
            let mut out = serde_json::Map::new();
            for axis in ["x", "y", "z"] {
                let a = start[axis].as_f64().unwrap();
                let b = end[axis].as_f64().unwrap();
                out.insert(axis.into(), json!(if mid { (a+b)*0.5 } else { b-a }));
            }
            if !mid {
                // A tangent is a unit direction.
                let length = out.values().map(|v| v.as_f64().unwrap().powi(2)).sum::<f64>().sqrt();
                for v in out.values_mut() {
                    *v = json!(v.as_f64().unwrap() / length);
                }
            }
            Value::Object(out)
        };
        json!({"edge":edge.id,"start":start,"end":end,"interior":vector(true),"tangent":vector(false),"faces":[],"supports":[]})
    }).collect::<Vec<_>>();
    samples.sort_by(|a, b| a["edge"].as_str().cmp(&b["edge"].as_str()));
    let mut edges = ir
        .geometry
        .edges
        .iter()
        .map(|e| e.id.as_str())
        .collect::<Vec<_>>();
    edges.sort();
    let mut bodies = ir
        .geometry
        .bodies
        .iter()
        .map(|b| b.id.as_str())
        .collect::<Vec<_>>();
    bodies.sort();
    json!({"id":format!("{fid}:design-input"),"input_of":fid,
        "edges":edges,
        "edge_geometry":samples,"bodies":bodies,
        "faces":[],"face_owners":[],"face_geometry":[],"body_writers":[],"vertices":[]})
}
