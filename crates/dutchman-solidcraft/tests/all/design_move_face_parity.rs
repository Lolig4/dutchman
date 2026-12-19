//! Compare the internal reader against the unchanged legacy mapper.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
use dutchman_core::design_port::{read_move_faces, ReadView, Source};
use dutchman_core::{ir_wire, FeatureOutcome, Loss, Model, Report};
use serde_json::{json, Value};
fn mapped(mut wire: Value) -> (Value, Vec<FeatureOutcome>, Vec<Loss>) {
    // Hold the preceding sketch/extrude context fixed for both move-face readings.
    let sketch = "synthetic:model:sketch#base";
    let cube = cadmpeg_ir::examples::unit_cube().unwrap();
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for point in &cube.geometry.points {
        let point = serde_json::to_value(point.position()).unwrap();
        for (i, key) in ["x", "y", "z"].iter().enumerate() {
            let v = point[*key].as_f64().unwrap();
            low[i] = low[i].min(v);
            high[i] = high[i].max(v);
        }
    }
    let dx = high[0] - low[0];
    let dy = high[1] - low[1];
    let dz = high[2] - low[2];
    let points = [[0.0, 0.0], [dx, 0.0], [dx, dy], [0.0, dy]];
    let entities: Vec<_> = (0..4)
        .map(|i| {
            let a = points[i];
            let b = points[(i + 1) % 4];
            json!({"id":format!("synthetic:model:sketch-entity#{i}"),"sketch":sketch,
            "construction":false,"endpoint_refs":[],"geometry":{"kind":"line",
            "start":{"u":a[0],"v":a[1]},"end":{"u":b[0],"v":b[1]}}})
        })
        .collect();
    wire["model"]["sketch_entities"] = json!(entities);
    wire["model"]["sketches"] = json!([{"id":sketch,"name":"Base",
        "placement":{"kind":"resolved","frame":{"origin":{"x":low[0],"y":low[1],"z":low[2]},
            "normal":{"x":0,"y":0,"z":1},"u_axis":{"x":1,"y":0,"z":0}}},
        "profiles":[(0..4).map(|i| json!({"entity":format!("synthetic:model:sketch-entity#{i}"),"reversed":false})).collect::<Vec<_>>()]}]);
    let move_feature = wire["model"]["features"][0].clone();
    wire["model"]["features"] = json!([
        {"id":"synthetic:model:feature#sketch","ordinal":0,"name":"Base sketch","suppressed":false,
            "dependencies":[],"outputs":[],"source_properties":{},"source_content":[],
            "definition":{"kind":"operation","value":{"kind":"sketch","value":{"sketch":{"kind":"planar","sketch":sketch}}}}},
        {"id":"synthetic:model:feature#extrude","ordinal":1,"name":"Block","suppressed":false,
            "dependencies":["synthetic:model:feature#sketch"],"outputs":[wire["geometry"]["bodies"][0]["id"]],
            "source_properties":{},"source_content":[],"definition":{"kind":"operation","value":{"kind":"extrude","value":{
                "profile":{"kind":"planar","value":{"kind":"sketch_profiles","value":{"sketch":sketch,"profiles":[0]}}},
                "direction":{"kind":"profile_normal"},"start":{"kind":"profile_plane"},"op":"new_body",
                "extent":{"kind":"one_sided","side":{"termination":{"kind":"blind","length":dz}}}}}}},
        move_feature]);
    wire["model"]["features"][2]["ordinal"] = json!(2);
    // The proof applies only the internal reader's rows. Do not invoke production projection.
    wire["design"] =
        ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap()["design"].clone();
    let model = Model {
        ir: ir_wire::from_value(wire).unwrap(),
        fidelity: None,
        name: "Sketch proof".into(),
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

// Independent legacy baseline for the example's straight cube edges. It does
// not call the reader, state resolver, or guarded design edge sampler.
fn legacy_topology(id: &str, feature: &str) -> Value {
    let ir = cadmpeg_ir::examples::unit_cube().unwrap();
    let g = &ir.geometry;
    let mut samples = Vec::new();
    for edge in &g.edges {
        let point = |vertex: &cadmpeg_ir::ids::VertexId| {
            let vertex = g.vertices.iter().find(|v| &v.id == vertex).unwrap();
            serde_json::to_value(
                g.points
                    .iter()
                    .find(|p| p.id == vertex.point)
                    .unwrap()
                    .position(),
            )
            .unwrap()
        };
        let start = point(edge.start().unwrap());
        let end = point(edge.end().unwrap());
        let mut mid = json!({});
        let mut tangent = json!({});
        let length = ["x", "y", "z"]
            .iter()
            .map(|&k| (end[k].as_f64().unwrap() - start[k].as_f64().unwrap()).powi(2))
            .sum::<f64>()
            .sqrt();
        for k in ["x", "y", "z"] {
            let a = start[k].as_f64().unwrap();
            let b = end[k].as_f64().unwrap();
            mid[k] = json!((a + b) * 0.5);
            tangent[k] = json!((b - a) / length);
        }
        let mut adjacent = Vec::new();
        for coedge in g.coedges.iter().filter(|c| c.edge == edge.id) {
            let face = &g
                .loops
                .iter()
                .find(|l| l.id == coedge.owner_loop)
                .unwrap()
                .face;
            if !adjacent.contains(face) {
                adjacent.push(face.clone());
            }
        }
        samples.push(
            json!({"edge":edge.id,"start":start,"end":end,"interior":mid,
            "tangent":tangent,"faces":adjacent,"supports":[]}),
        );
    }
    let owners: Vec<_> = g
        .faces
        .iter()
        .map(|face| {
            let shell = g.shells.iter().find(|s| s.id == face.shell).unwrap();
            let region = g.regions.iter().find(|r| r.id == shell.region).unwrap();
            json!({"face":face.id,"body":region.body})
        })
        .collect();
    json!({"id":id,"input_of":feature,"faces":g.faces.iter().map(|f| &f.id).collect::<Vec<_>>(),
        "edges":g.edges.iter().map(|e| &e.id).collect::<Vec<_>>(),
        "bodies":g.bodies.iter().map(|b| &b.id).collect::<Vec<_>>(),
        "edge_geometry":samples,"face_owners":owners,"vertices":[],"face_geometry":[],"body_writers":[]})
}

#[test]
fn face_motion_rows_and_refusals_match_without_legacy_arenas() {
    let _integration_test = crate::parallel_test();
    for suppressed in [false, true] {
        for motion in [
            json!({"kind":"offset","distance":2.5}),
            json!({"kind":"translate","direction":{"x":1,"y":0,"z":0},"distance":3}),
            json!({"kind":"rotate","axis_origin":{"x":0,"y":0,"z":0},"axis_dir":{"x":0,"y":0,"z":1},"angle":0.4}),
        ] {
            let mut wire = ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
            let id = "synthetic:model:feature#move";
            let face = wire["geometry"]["faces"][0]["id"].clone();
            let state_id = format!("{id}/design-input");
            let operation = json!({"kind":"move_face","value":{"motion":motion,
            "faces":{"kind":"historical","value":{"state":state_id,"faces":[face],"native":"design input faces"}}}});
            let feature = json!({"id":id,"ordinal":0,"name":"Move face","dependencies":[],"outputs":[],
            "source_properties":{},"source_content":[],"suppressed":suppressed,
            "definition":{"kind":"operation","value":operation}});
            let topology = legacy_topology(&state_id, id);
            wire["model"]["features"] = json!([feature]);
            wire["model"]["feature_input_topologies"] = json!([topology]);
            let expected = mapped(wire.clone());
            assert!(!expected.1.is_empty());
            if !suppressed && motion["kind"] == "offset" {
                assert!(
                    // The mapped history's features are a Result: read its Ok rows.
                    expected.0["features"]["Ok"]
                        .as_array()
                        .unwrap_or_else(|| panic!("history did not map: {expected:?}"))
                        .iter()
                        .any(|f| f["type"] == "offset_face"),
                    "{expected:?}"
                );
            }
            let mut design_feature = json!({"id":id,"ordinal":0,"name":"Move face","dependencies":[],"outputs":[],
            "source_properties":{},"source_content":[],"suppressed":false,
            "definition":{"operation":{"kind":"move_face","value":{"motion":motion,
                "faces":{"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"face","value":face}}]}}}}}});
            design_feature["suppressed"] = json!({"kind":"literal","value":suppressed});
            // Retain the envelope independently from the normalized mapper operation.
            design_feature["definition"]["kind"] = json!("operation");
            wire["design"] = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","members":[{"kind":"feature","value":id}],"rollback":{"kind":"end"}}}],
            "features":[design_feature],"evaluations":[{"id":"eval","scope":"part","status":"current",
                "of":{"kind":"state","value":{"kind":"before","value":{"kind":"feature","value":id}}},
                "content":{"base":{"kind":"empty"},"delta":{"records":wire["geometry"],"removed":[],
                    "names":[],"owners":{},"members":{},"instance_bodies":[],"poses":[]}}}]});
            wire["model"]["features"] = json!([]);
            wire["model"]["feature_input_topologies"] = json!([]);
            let result = read_move_faces(
                &ReadView::from_test_document(wire.clone()),
                "part",
                |_| vec![],
            );
            assert_eq!(result.source, Source::Design, "{:?}", result.fallback);
            let row = &result.rows[0];

            let mut restored = row.feature.clone();
            restored["definition"] = json!({"kind":"operation","value":row.operation});
            wire["model"]["features"] = json!([restored]);
            wire["model"]["feature_input_topologies"] = json!([row.input_topology]);
            assert_eq!(mapped(wire), expected);
        }
    }
}
