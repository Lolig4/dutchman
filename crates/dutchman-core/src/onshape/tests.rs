#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
use std::io::{Cursor, Read, Write};

use serde_json::{json, Value};

use super::*;

const FIXTURE: &[u8] =
    include_bytes!("../../tests/fixtures/onshape-default-plane-regions.onshape-bundle");

fn changed(edit: impl FnMut(&mut Value)) -> Vec<u8> {
    changed_fixture(FIXTURE, edit)
}

fn changed_fixture(fixture: &[u8], mut edit: impl FnMut(&mut Value)) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(fixture)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..archive.len() {
        let mut member = archive.by_index(i).unwrap();
        let name = member.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        member.read_to_end(&mut bytes).unwrap();
        if name.ends_with("features.json") {
            let mut response = serde_json::from_slice(&bytes).unwrap();
            edit(&mut response);
            bytes = serde_json::to_vec(&response).unwrap();
        }
        output
            .start_file(name.as_str(), zip::write::SimpleFileOptions::default())
            .unwrap();
        output.write_all(&bytes).unwrap();
    }
    output.finish().unwrap().into_inner()
}

fn read(bytes: &[u8]) -> (Value, Report) {
    let (model, report) = read_model(bytes);
    (wire_of(&model), report)
}

fn wire_of(model: &crate::Model) -> Value {
    let mut wire = crate::ir_wire::to_value(&model.ir).unwrap()["model"].clone();
    wire["features"]
        .as_array_mut()
        .unwrap()
        .sort_by_key(|f| f["ordinal"].as_u64());
    wire
}

fn read_model(bytes: &[u8]) -> (crate::Model, Report) {
    let mut report = Report::default();
    // Exercise the same codec-first dispatch as a user's conversion.
    let model = crate::read_bytes(
        Format::OnshapeBundle,
        std::path::Path::new("synthetic.onshape-bundle"),
        bytes,
        &mut report,
    )
    .unwrap_or_else(|error| {
        let fallback = report
            .losses()
            .iter()
            .find(|loss| loss.code.as_deref() == Some("onshape/in-tree-reader"));
        panic!("public Onshape decode failed: {error}; fallback marker: {fallback:?}");
    });
    (model, report)
}

/// The ellipse carriers of the sketch, each with its stated parameter range.
fn ellipses(model: &crate::Model) -> Vec<Option<[f64; 2]>> {
    use cadmpeg_ir::design::ops::sketch::{EntityDefinition, PlanarCurve};
    model
        .ir
        .design
        .sketch_entities
        .iter()
        .filter_map(|entity| match &entity.definition {
            EntityDefinition::Free(PlanarCurve::Ellipse { range, .. }) => {
                Some(range.as_ref().map(|range| [range[0].get(), range[1].get()]))
            }
            _ => None,
        })
        .collect()
}

/// Ellipse regions must remain editable extrudes on the public codec-first route.
fn assert_ellipse_region_extrudes(wire: &Value, report: &Report) {
    assert_eq!(kinds(wire), ["sketch", "extrude"], "{:?}", report.losses());
}

// A deliberately simple literal encoder, independent of the fixture generator's
// dictionary/reference encoder. Only synthetic records pass through this helper.
pub(super) fn compact(value: &Value) -> String {
    match value {
        Value::String(s) => format!("S{:x}${s}", s.len()),
        Value::Number(n) => {
            let n = n.as_i64().unwrap();
            if n < 0 {
                format!("D-{:x}", n.unsigned_abs())
            } else {
                format!("D{n:x}")
            }
        }
        Value::Bool(b) => if *b { "T" } else { "F" }.to_owned(),
        Value::Array(a) => format!(
            "A{:x}{}",
            a.len(),
            a.iter().map(compact).collect::<String>()
        ),
        Value::Object(o) => format!(
            "M{:x}{}",
            o.len(),
            o.iter()
                .map(|(k, v)| compact(&json!(k)) + &compact(v))
                .collect::<String>()
        ),
        _ => panic!("unsupported synthetic compact value"),
    }
}

fn replace_query(query: &mut Value, value: &Value) {
    query["queryString"] = json!(format!(
        "query=qCompressed(1.0,{},id);",
        serde_json::to_string(&format!("%{}", compact(value))).unwrap()
    ));
}

fn selected(response: &mut Value) -> &mut Value {
    &mut response["features"][1]["parameters"][2]["queries"][0]
}

fn kinds(wire: &Value) -> Vec<&str> {
    wire["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["definition"]["value"]["kind"].as_str().unwrap())
        .collect()
}

#[test]
fn real_shaped_synthetic_bundle_resolves_plane_and_selected_region() {
    use crate::design_history::tests::{
        blind, design_only, extrude, feature, new_body, sketch_id, square_sketch,
    };
    let (sketch, entities) = square_sketch(1, 1);
    // The codec supplies resolved design-region picks. One full-span fragment
    // on each line retains the explicitly trimmed consumer boundary.
    let outer: Vec<_> = entities
        .iter()
        .map(|entity| {
            json!({
                "entity":entity["id"],"fragment":{"index":0,"count":1}
            })
        })
        .collect();
    let mut operation = extrude(1, Some(blind(5.0)), new_body());
    operation["value"]["profile"] = json!({"at":{"kind":"input"},
    "picks":{"kind":"named","value":[{"target":{"kind":"sketch_region","value":{
        "sketch":sketch_id(1),"region":{"outer":outer,"holes":[]}
    }}}]}});
    let ir = design_only(
        vec![
            feature(1, "Sketch", json!({"kind":"sketch","value":sketch_id(1)})),
            feature(2, "Extrude", operation),
        ],
        vec![(sketch, entities)],
        None,
    );
    let mut report = Report::default();
    let (mut wire, projected) = crate::design_history::project(&ir, &mut report).unwrap();
    assert_eq!(projected.unprojected, 0, "{:?}", report.losses());
    wire["features"]
        .as_array_mut()
        .unwrap()
        .sort_by_key(|f| f["ordinal"].as_u64());
    assert_eq!(kinds(&wire), ["sketch", "extrude"], "{:?}", report.losses());
    assert!(
        report.losses().iter().all(|loss| !loss
            .code
            .as_deref()
            .unwrap_or("")
            .starts_with("onshape/")),
        "{:?}",
        report.losses()
    );
    assert_eq!(
        wire["sketches"][0]["placement"]["frame"]["normal"],
        json!({"x":0.0,"y":0.0,"z":1.0})
    );
    let profile = &wire["features"][1]["definition"]["value"]["value"]["profile"]["value"];
    assert_eq!(profile["kind"], "sketch_regions");
    assert_eq!(
        profile["value"]["regions"][0]["outer_boundary"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        wire["features"][1]["definition"]["value"]["value"]["extent"]["side"]["termination"]
            ["length"],
        5.0
    );
}

#[test]
fn compressed_default_planes_resolve_their_own_full_frames() {
    for (plane, normal, u) in [
        ("Top", [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        ("Front", [0.0, -1.0, 0.0], [1.0, 0.0, 0.0]),
        ("Right", [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ] {
        let bytes = changed(|response| {
            let query = &mut response["features"][0]["parameters"][0]["queries"][0];
            let mut value = query::resolved(query).unwrap();
            value["operationId"] = json!([format!("{plane}.planeOp")]);
            replace_query(query, &value);
        });
        let (wire, report) = read(&bytes);
        assert_eq!(
            kinds(&wire),
            ["sketch", "extrude"],
            "{plane}: {:?}",
            report.losses()
        );
        let frame = &wire["sketches"][0]["placement"]["frame"];
        assert_eq!(frame["origin"], topology::point([0.0; 3]));
        assert_eq!(frame["normal"], topology::point(normal));
        assert_eq!(frame["u_axis"], topology::point(u));
    }
}

#[test]
fn several_regions_keep_their_boundaries_and_never_expand_to_the_whole_sketch() {
    let bytes = changed(|response| {
        let mut second = response["features"][0]["entities"].as_array().unwrap()[..4].to_vec();
        for entity in &mut second {
            for field in ["entityId", "startPointId", "endPointId"] {
                entity[field] = json!(format!("second.{}", entity[field].as_str().unwrap()));
            }
            entity["geometry"]["pntX"] = json!(entity["geometry"]["pntX"].as_f64().unwrap() + 0.03);
        }
        response["features"][0]["entities"]
            .as_array_mut()
            .unwrap()
            .extend(second);
        let first = selected(response);
        let mut value = query::resolved(first).unwrap();
        for boundary in value["disambiguationData"][0]["entities"]
            .as_array_mut()
            .unwrap()
        {
            let entity = &mut boundary[0]["derivedFrom"]["sketchEntityId"];
            *entity = json!(format!("second.{}", entity.as_str().unwrap()));
        }
        let mut query = first.clone();
        query["deterministicIds"] = json!(["second-region"]);
        replace_query(&mut query, &value);
        response["features"][1]["parameters"][2]["queries"]
            .as_array_mut()
            .unwrap()
            .push(query);
    });
    let (wire, report) = read(&bytes);
    assert_eq!(kinds(&wire), ["sketch", "extrude"], "{:?}", report.losses());
    let profile = &wire["features"][1]["definition"]["value"]["value"]["profile"]["value"];
    assert_eq!(profile["kind"], "sketch_profiles");
    assert_eq!(profile["value"]["profiles"], json!([0, 1]));
    for boundary in wire["sketches"][0]["profiles"].as_array().unwrap() {
        assert_eq!(boundary.as_array().unwrap().len(), 4);
    }
}

#[test]
fn ambiguous_region_queries_get_specific_losses_and_keep_the_sketch() {
    for (case, reason) in [
        ("source", "another sketch"),
        ("entity", "no solved source curve"),
        ("repeat", "repeats a source curve"),
        ("ids", "one boundary description"),
        ("disambiguation", "unique boundary"),
        ("side", "resolved side"),
        ("empty", "no resolved boundary edges"),
    ] {
        let bytes = changed(|response| {
            let query = selected(response);
            let mut value = query::resolved(query).unwrap();
            let boundaries = &mut value["disambiguationData"][0]["entities"];
            match case {
                "source" => {
                    boundaries[0][0]["derivedFrom"]["operationId"] = json!(["different.wireOp"])
                }
                "entity" => boundaries[0][0]["derivedFrom"]["sketchEntityId"] = json!("absent"),
                "repeat" => {
                    let repeated = boundaries[0].clone();
                    boundaries.as_array_mut().unwrap().push(repeated);
                }
                "ids" => query["deterministicIds"] = json!(["one", "two"]),
                "disambiguation" => value["disambiguationData"] = json!([]),
                "side" => boundaries[0][1] = json!(0),
                "empty" => *boundaries = json!([]),
                _ => panic!("unknown test case"),
            }
            replace_query(query, &value);
        });
        let (wire, report) = read(&bytes);
        assert_eq!(kinds(&wire), ["sketch", "native"]);
        assert!(
            report
                .losses()
                .iter()
                .any(|loss| loss.detail.contains(reason)),
            "{case}: {:?}",
            report.losses()
        );
    }
}

// Code-built container only: no downloaded document or stored CAD geometry.
fn recovery_test_bundle(with_manifest: bool) -> Vec<u8> {
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let name = if with_manifest {
        "manifest.json"
    } else {
        "attachment.txt"
    };
    output
        .start_file(name, zip::write::SimpleFileOptions::default())
        .unwrap();
    output.write_all(b"{}").unwrap();
    output.finish().unwrap().into_inner()
}

fn assert_bundle_recovery(bytes: &[u8], missing: &str) {
    for name in ["synthetic.onshape-bundle", "synthetic.zip"] {
        let mut report = Report::default();
        let result = crate::read_bytes(
            Format::OnshapeBundle,
            std::path::Path::new(name),
            bytes,
            &mut report,
        );
        let error = match result {
            Err(error) => error.to_string(),
            Ok(_) => panic!("an incomplete bundle must not convert"),
        };
        assert!(error.contains(missing), "{name}: {error}");
        assert_eq!(
            error.matches("download the bundle again").count(),
            1,
            "{error}"
        );
        assert_eq!(error.matches("Onshape bundle:").count(), 1, "{error}");
        assert!(!report
            .losses()
            .iter()
            .any(|loss| { loss.code.as_deref() == Some(crate::report::ONSHAPE_IN_TREE_READER) }));
        assert!(error.contains("dutchman onshape fetch"), "{error}");
        assert!(error.contains("same Part Studio link"), "{error}");
        assert!(!error.to_lowercase().contains("invalid"), "{error}");
        assert!(!error.to_lowercase().contains("panic"), "{error}");
    }
}

#[test]
fn truncated_bundle_names_missing_zip_structure_and_recovery() {
    let bytes = recovery_test_bundle(true);
    // Empty input, a partial header, a local header without its directory, and
    // an almost complete archive missing the last byte of the end record.
    for length in [2, 4, bytes.len() / 2, bytes.len() - 1] {
        let missing = if length < 4 { "ZIP" } else { "ZIP directory" };
        assert_bundle_recovery(&bytes[..length], missing);
    }
}

#[test]
fn missing_manifest_bundle_names_manifest_and_recovery() {
    assert_bundle_recovery(&recovery_test_bundle(false), "manifest.json is missing");
}

#[test]
fn compressed_queries_are_bounded_and_truncation_never_panics() {
    let mut query = Value::Null;
    changed(|response| query = selected(response).clone());
    let original = query["queryString"].as_str().unwrap().to_owned();
    assert!(query::resolved(&query).is_ok());
    for n in 0..original.trim_end_matches(';').len() {
        query["queryString"] = json!(&original[..n]);
        assert!(query::resolved(&query).is_err());
    }
    for encoded in [
        "%Rffff",
        "%Affff",
        "%M1S1$kR1",
        "%M2S1$kD1R0D2",
        "&100001$eA==",
    ] {
        query["queryString"] = json!(format!(
            "query=qCompressed(1.0,{},id);",
            serde_json::to_string(encoded).unwrap()
        ));
        assert!(query::resolved(&query).is_err(), "{encoded}");
    }
}

// Region projection regressions use typed design records rather than compressed REST
// queries. Query decoding belongs to cadmpeg; these tests cover the resulting history.
fn design_regions(entities: Vec<Value>, regions: Vec<Value>) -> Value {
    use crate::design_history::tests::{
        blind, design_only, extrude, feature, new_body, sketch_id, square_sketch,
    };
    let (sketch, _) = square_sketch(1, 1);
    let mut operation = extrude(1, Some(blind(5.0)), new_body());
    operation["value"]["profile"] = json!({"at":{"kind":"input"},
        "picks":{"kind":"named","value":regions.into_iter().map(|region|
            json!({"target":{"kind":"sketch_region","value":{"sketch":sketch_id(1),"region":region}}})
        ).collect::<Vec<_>>()}});
    let ir = design_only(
        vec![
            feature(1, "Sketch", json!({"kind":"sketch","value":sketch_id(1)})),
            feature(2, "Extrude", operation),
        ],
        vec![(sketch, entities)],
        None,
    );
    let mut wire = crate::ir_wire::to_value(&ir).unwrap()["model"].clone();
    wire["features"]
        .as_array_mut()
        .unwrap()
        .sort_by_key(|row| row["ordinal"].as_u64());
    assert_eq!(kinds(&wire), ["sketch", "extrude"]);
    wire
}

fn design_curve(name: &str, kind: &str, value: Value) -> Value {
    json!({"id":format!("test:design:sketch-entity#{name}"),
        "sketch":crate::design_history::tests::sketch_id(1),
        "definition":{"kind":"free","value":{"kind":kind,"value":value}},
        "roles":[],"native_options":{},"source_settings":{}})
}

fn design_edge(name: &str) -> Value {
    // CurveRef stores the carrier identity; direction is recovered from the ring.
    json!({"entity":format!("test:design:sketch-entity#{name}")})
}

fn projected_regions(wire: &Value) -> Vec<Value> {
    let profile = &wire["features"][1]["definition"]["value"]["value"]["profile"]["value"];
    if profile["kind"] == "sketch_profiles" {
        return profile["value"]["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|index| json!({"kind":"loops","outer":index,"holes":[]}))
            .collect();
    }
    assert_eq!(profile["kind"], "sketch_regions");
    profile["value"]["regions"].as_array().unwrap().clone()
}

fn projected_boundary<'a>(wire: &'a Value, region: &Value) -> &'a Vec<Value> {
    assert_eq!(region["kind"], "loops");
    let index = usize::try_from(region["outer"].as_u64().unwrap()).unwrap();
    wire["sketches"][0]["profiles"][index].as_array().unwrap()
}

#[test]
fn a_selected_region_excludes_other_closed_geometry_of_its_sketch() {
    let (_, mut entities) = crate::design_history::tests::square_sketch(1, 1);
    let mut other = entities.clone();
    for entity in &mut other {
        entity["id"] = json!(format!("{}/unused", entity["id"].as_str().unwrap()));
        for end in ["start", "end"] {
            let point = &mut entity["definition"]["value"]["value"][end];
            point["u"] = json!(point["u"].as_f64().unwrap() + 30.0);
        }
    }
    entities.extend(other);
    let outer: Vec<_> = (0..4).map(|n| design_edge(&format!("1{n}"))).collect();
    let wire = design_regions(entities, vec![json!({"outer":outer,"holes":[]})]);
    let boundary = projected_boundary(&wire, &projected_regions(&wire)[0]);
    assert_eq!(wire["sketch_entities"].as_array().unwrap().len(), 8);
    assert_eq!(boundary.len(), 4);
    assert!(boundary
        .iter()
        .all(|b| !b["entity"].as_str().unwrap().contains("unused")));
}

#[test]
fn a_region_can_keep_an_outer_circle_and_an_inner_hole() {
    let entities = [("outer", 10.0), ("inner", 5.0)]
        .into_iter()
        .map(|(name, radius)| {
            design_curve(
                name,
                "circle",
                json!({"center":{"u":10.0,"v":10.0},"radius":radius}),
            )
        })
        .collect();
    let wire = design_regions(
        entities,
        vec![json!({
        "outer":[design_edge("outer")],"holes":[[design_edge("inner")]]})],
    );
    let region = &projected_regions(&wire)[0];
    assert!(projected_boundary(&wire, region)[0]["entity"]
        .as_str()
        .unwrap()
        .ends_with("outer"));
    let holes = region["holes"].as_array().unwrap();
    assert_eq!(holes.len(), 1);
    let index = usize::try_from(holes[0].as_u64().unwrap()).unwrap();
    let hole = &wire["sketches"][0]["profiles"][index];
    assert!(hole[0]["entity"].as_str().unwrap().ends_with("inner"));
    assert_eq!(hole[0]["reversed"], true);
}

#[test]
fn compressed_reference_expansion_has_a_budget_and_a_depth_limit() {
    // The literal itself stays small while its backward references would make
    // the neutral JSON exponentially large without accounting for each clone.
    let mut literal = "%A29S1$x".to_owned();
    for i in 0..40 {
        literal.push_str(&format!("A2R{i:x}R{i:x}"));
    }
    let mut query = json!({});
    query["queryString"] = json!(format!(
        "query=qCompressed(1.0,{},id);",
        serde_json::to_string(&literal).unwrap()
    ));
    assert!(query::resolved(&query)
        .unwrap_err()
        .contains("reference limit"));
    let mut literal = "%A47S1$x".to_owned();
    for i in 0..70 {
        // Each completed array wraps the preceding cached value, keeping the
        // encoded nesting shallow while the referenced tree grows deeper.
        literal.push_str(&format!("A1R{i:x}"));
    }
    query["queryString"] = json!(format!(
        "query=qCompressed(1.0,{},id);",
        serde_json::to_string(&literal).unwrap()
    ));
    assert!(query::resolved(&query)
        .unwrap_err()
        .contains("nesting limit"));
}

#[test]
fn adjacent_regions_keep_the_shared_edge_in_each_directed_boundary() {
    let lines = [
        ("bottom-left", [0., 0.], [10., 0.]),
        ("bottom-right", [10., 0.], [20., 0.]),
        ("right", [20., 0.], [20., 10.]),
        ("top-right", [20., 10.], [10., 10.]),
        ("top-left", [10., 10.], [0., 10.]),
        ("left", [0., 10.], [0., 0.]),
        ("divider", [10., 0.], [10., 10.]),
    ];
    let entities = lines
        .into_iter()
        .map(|(name, a, b)| {
            design_curve(
                name,
                "line",
                json!({"start":{"u":a[0],"v":a[1]},"end":{"u":b[0],"v":b[1]}}),
            )
        })
        .collect();
    let regions = [
        ["bottom-left", "divider", "top-left", "left"],
        ["bottom-right", "right", "top-right", "divider"],
    ]
    .into_iter()
    .map(|names| {
        json!({
        "outer":names.into_iter().map(design_edge).collect::<Vec<_>>(),
        "holes":[]})
    })
    .collect();
    let wire = design_regions(entities, regions);
    let regions = projected_regions(&wire);
    assert_eq!(regions.len(), 2);
    for (index, region) in regions.iter().enumerate() {
        let boundary = projected_boundary(&wire, region);
        assert_eq!(boundary.len(), 4);
        let shared: Vec<_> = boundary
            .iter()
            .filter(|b| b["entity"].as_str().unwrap().ends_with("divider"))
            .collect();
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0]["reversed"], index == 1);
    }
}

#[test]
fn two_sketch_dimensions_get_distinct_ordinals_within_their_feature() {
    let bytes = changed(|response| {
        let dimension = |id: &str, line: &str, expression: &str| {
            json!({"btType": "BTMSketchConstraint-2", "entityId": id, "constraintType": "LENGTH",
                "parameters": [
                    {"btType": "BTMParameterString-149", "parameterId": "localFirst", "value": line},
                    {"btType": "BTMParameterQuantity-147", "parameterId": "length", "expression": expression}]})
        };
        response["features"][0]["constraints"] = json!([
            dimension("length", "outline.side0", "20 mm"),
            dimension("width", "outline.side1", "10 mm")
        ]);
    });
    let (wire, report) = read(&bytes);
    assert_eq!(kinds(&wire), ["sketch", "extrude"], "{:?}", report.losses());
    let parameters = wire["parameters"].as_array().unwrap();
    assert_eq!(parameters.len(), 2, "{parameters:?}");
    let mut ordinals: Vec<u64> = parameters
        .iter()
        .map(|p| p["ordinal"].as_u64().unwrap())
        .collect();
    ordinals.sort_unstable();
    assert_eq!(ordinals, [0, 1]);
    assert_eq!(parameters[0]["owner"], parameters[1]["owner"]);
}

#[test]
fn sketch_dimension_ordinals_restart_for_each_owner() {
    let bytes = changed(|response| {
        let first = &mut response["features"][0];
        first["constraints"] = json!([{
            "entityId": "length", "constraintType": "LENGTH", "parameters": [
                {"parameterId": "localFirst", "value": "outline.side0"},
                {"parameterId": "length", "expression": "20 mm"}
            ]
        }]);
        let mut other = first.clone();
        other["featureId"] = json!("otherSketch");
        other.as_object_mut().unwrap().remove("name");
        response["features"]
            .as_array_mut()
            .unwrap()
            .insert(1, other);
    });
    let (wire, report) = read(&bytes);
    assert_eq!(
        kinds(&wire),
        ["sketch", "sketch", "extrude"],
        "{:?}",
        report.losses()
    );
    let parameters = wire["parameters"].as_array().unwrap();
    assert_eq!(parameters.len(), 2, "{parameters:?}");
    assert_ne!(parameters[0]["owner"], parameters[1]["owner"]);
    assert!(parameters.iter().all(|parameter| parameter["ordinal"] == 0));
    let unnamed = wire["sketches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|sketch| sketch["id"] == id("sketch", "otherSketch"))
        .unwrap();
    assert!(unnamed.get("name").is_none());
}

#[test]
fn zlib_cap_queries_refuse_unresolved_attachment_frames() {
    use base64::Engine;
    let bytes = changed(|response| {
        let mut face_sketch = response["features"][0].clone();
        face_sketch["featureId"] = json!("cap-sketch");
        let creator = response["features"][1]["featureId"].as_str().unwrap();
        let cap = json!({"entityType":"FACE", "historyType":"CREATION", "queryType":"CAP_FACE",
            "operationId":[format!("{creator}.opExtrude")], "isStart":false});
        let literal = format!("%{}", compact(&cap));
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(literal.as_bytes()).unwrap();
        let encoded = format!(
            "&{:x}${}",
            literal.len(),
            base64::engine::general_purpose::STANDARD.encode(encoder.finish().unwrap())
        );
        face_sketch["parameters"][0]["queries"][0] = json!({"queryString":format!("query=qCompressed(1.0,{},id);", serde_json::to_string(&encoded).unwrap())});
        response["features"]
            .as_array_mut()
            .unwrap()
            .push(face_sketch);
    });
    let (wire, report) = read(&bytes);
    assert_eq!(kinds(&wire), ["sketch", "extrude", "native"]);
    assert!(wire["sketches"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["id"] != id("sketch", "cap-sketch")));
    assert!(report
        .losses()
        .iter()
        .any(|l| l.detail.contains("attachment")));
}

// A sketch on a side face: the zlib query names the face by its deterministic id
// in the rollback state before the sketch, which supplies the face's plane.
fn face_sketch_bundle(normal: [f64; 3], orientation: bool) -> Vec<u8> {
    use base64::Engine;
    let bytes = changed(|response| {
        let mut face_sketch = response["features"][0].clone();
        face_sketch["featureId"] = json!("side-sketch");
        let creator = response["features"][1]["featureId"].as_str().unwrap();
        let side = json!({"entityType":"FACE", "historyType":"CREATION", "queryType":"SWEPT_FACE",
            "operationId":[format!("{creator}.opExtrude")]});
        let literal = format!("%{}", compact(&side));
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(literal.as_bytes()).unwrap();
        let encoded = format!(
            "&{:x}${}",
            literal.len(),
            base64::engine::general_purpose::STANDARD.encode(encoder.finish().unwrap())
        );
        face_sketch["parameters"][0]["queries"][0] = json!({"deterministicIds":["side"],
            "queryString":format!("query=qCompressed(1.0,{},id);", serde_json::to_string(&encoded).unwrap())});
        response["features"]
            .as_array_mut()
            .unwrap()
            .push(face_sketch);
    });
    let rollback = json!({"btType":"BTExportModelBodiesResponse-734",
        "microversionId":{"theId":"synthetic-microversion"},
        "bodies":[{"id":"body","faces":[{"id":"side","orientation":orientation,"loops":[],
            "surface":{"type":"PLANE","origin":topology::point([0.01, -0.02, 0.005]),
            "normal":topology::point(normal)}}]}]});
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..archive.len() {
        let mut member = archive.by_index(i).unwrap();
        let name = member.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        member.read_to_end(&mut bytes).unwrap();
        if name.ends_with("bodydetails/index.json") {
            bytes = b"[0, 1, 2]".to_vec();
        }
        output
            .start_file(name.as_str(), zip::write::SimpleFileOptions::default())
            .unwrap();
        output.write_all(&bytes).unwrap();
    }
    output
        .start_file(
            "partstudios/studio/bodydetails/2.json",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    output
        .write_all(&serde_json::to_vec(&rollback).unwrap())
        .unwrap();
    output.finish().unwrap().into_inner()
}

#[test]
fn face_plane_frames_remain_unresolved_for_both_senses() {
    for normal in [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.6, 0.0, 0.8]] {
        for sense in [false, true] {
            let (wire, report) = read(&face_sketch_bundle(normal, sense));
            assert_eq!(kinds(&wire), ["sketch", "extrude", "native"]);
            assert!(report
                .losses()
                .iter()
                .any(|l| l.detail.contains("attachment")));
        }
    }
}

#[test]
fn face_sketches_on_unmeasured_orientations_are_refused_by_name() {
    let (wire, report) = read(&face_sketch_bundle([0.6, 0.0, 0.8], true));
    assert_eq!(kinds(&wire)[2], "native");
    assert!(
        report
            .losses()
            .iter()
            .any(|loss| loss.detail.contains("attachment")),
        "{:?}",
        report.losses()
    );
}

#[test]
fn tangent_propagation_follows_vertices_and_refuses_incomplete_chains() {
    let edge = |name: &str, vertices: Value, tangent: Value| {
        json!({"id":name,"vertices":vertices,
        "geometry":{"startVector":tangent,"endVector":tangent}})
    };
    let state = topology::State::testing(vec![
        edge("first", json!(["a", "b"]), topology::point([1.0, 0.0, 0.0])),
        edge("next", json!(["b", "c"]), topology::point([-1.0, 0.0, 0.0])),
        edge(
            "corner",
            json!(["c", "d"]),
            topology::point([0.0, 1.0, 0.0]),
        ),
    ]);
    let selected = json!({"kind":"historical","value":{"state":"input","edges":["first"]}});
    let expanded = state.tangent_chain(&selected).unwrap();
    assert_eq!(expanded["value"]["edges"], json!(["first", "next"]));
    let state = topology::State::testing(vec![edge("first", json!(["a", "b"]), Value::Null)]);
    assert!(state
        .tangent_chain(&selected)
        .unwrap_err()
        .contains("endpoint tangents"));
}

#[test]
fn revolve_uses_a_construction_line_in_the_sketch_frame() {
    let mut native = String::new();
    let bytes = changed_fixture(
        include_bytes!("../../tests/fixtures/onshape-revolve.onshape-bundle"),
        |response| {
            native = response["features"][0]["featureId"]
                .as_str()
                .unwrap()
                .to_owned();
            response["features"][0]["entities"].as_array_mut().unwrap().push(json!({"btType":"BTMSketchCurveSegment-155","entityId":"axis-line","isConstruction":true,
            "geometry":{"btType":"BTCurveGeometryLine-117","dirY":1.0},"startParam":0.0,"endParam":0.015}));
            let query = json!({"entityType":"EDGE","historyType":"CREATION","queryType":"SKETCH_ENTITY","operationId":[format!("{native}.wireOp")],"sketchEntityId":"axis-line"});
            let axis = response["features"][1]["parameters"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|p| p["parameterId"] == "axis")
                .unwrap();
            replace_query(&mut axis["queries"][0], &query);
            response["features"][1]["parameters"]
                .as_array_mut()
                .unwrap()
                .retain(|p| p["parameterId"] != "revolveType");
            response["features"][1]["parameters"]
                .as_array_mut()
                .unwrap()
                .push(json!({"parameterId":"fullRevolve","value":true}));
        },
    );
    let (wire, report) = read(&bytes);
    assert_eq!(kinds(&wire), ["sketch", "revolve"], "{:?}", report.losses());
    assert_eq!(
        wire["features"][1]["definition"]["value"]["value"]["construction"]["value"]["axis"]
            ["direction"],
        topology::point([0.0, 1.0, 0.0])
    );
    assert_eq!(
        wire["features"][1]["definition"]["value"]["value"]["construction"]["value"]["axis"]
            ["reference"],
        json!({"kind":"sketch_curves","value":{"sketch":super::id("sketch", &native),
            "curves":[super::id("entity", &format!("{native}/axis-line"))]}})
    );
}

#[test]
fn origin_coincidence_and_midpoint_keep_explicit_point_relations() {
    let bytes = changed(|response| {
        response["features"][0]["entities"]
            .as_array_mut()
            .unwrap()
            .extend([
                json!({"btType":"BTMSketchPoint-158","entityId":"zero"}),
                json!({"btType":"BTMSketchPoint-158","entityId":"left-point","x":-0.004}),
                json!({"btType":"BTMSketchPoint-158","entityId":"right-point","x":0.004}),
            ]);
        response["features"][0]["constraints"] = json!([
            {"constraintType":"COINCIDENT","entityId":"origin-relation","parameters":[
                {"parameterId":"localFirst","value":"zero"},{"parameterId":"externalSecond","queries":[{"queryString":"qOrigin(EntityType.VERTEX);"}]}]},
            {"constraintType":"MIDPOINT","entityId":"middle-relation","parameters":[
                {"parameterId":"localMidpoint","value":"zero"},{"parameterId":"localEntity1","value":"left-point"},{"parameterId":"localEntity2","value":"right-point"}]}
        ]);
    });
    let (wire, report) = read(&bytes);
    let constraints = wire["sketch_constraints"].as_array().unwrap();
    assert!(
        constraints
            .iter()
            .any(|c| c["definition"]["kind"] == "point_coordinate_values"),
        "{:?}",
        report.losses()
    );
    assert!(
        constraints
            .iter()
            .any(|c| c["definition"]["kind"] == "midpoint"),
        "{:?}",
        report.losses()
    );
}

// The codec resolves source expressions; core projects their typed caches and bindings.
pub(super) fn design_parameter(n: u32, name: &str, value: f64, angle: bool) -> Value {
    json!({"id":format!("test:design:parameter#{n}"),
        "scope":"test:design:product-definition#1", "name":name,
        "kind":{"kind":"quantity","value":{"length":if angle {0} else {1},"mass":0,
            "angle":if angle {1} else {0},"time":0}},
        "unit":[{"symbol":if angle {"rad"} else {"mm"},"power":1}],
        "definition":{"kind":"driven"},"value":{"kind":"number","value":value},
        "native_options":{},"source_settings":{}})
}

fn design_expression(parameter: &mut Value, before: &str, after: &str) {
    parameter["definition"] = json!({"kind":"expression","value":{"kind":"source","value":{
        "dialect":{"kind":"fusion"},"tokens":[
            {"kind":"text","value":before},
            {"kind":"reference","value":{"target":{"kind":"parameter","value":"test:design:parameter#1"}}},
            {"kind":"text","value":after}],"unplaced":[]}}});
}

fn parameter_design(operation: Value, parameters: Vec<Value>) -> (Value, Report) {
    use crate::design_history::tests::{
        design_with_parameters, feature, native, sketch_id, square_sketch,
    };
    let ir = design_with_parameters(
        vec![
            feature(1, "Variable", native("test:tree_node")),
            feature(2, "Sketch", json!({"kind":"sketch","value":sketch_id(1)})),
            feature(3, "Consumer", operation),
        ],
        vec![square_sketch(1, 2)],
        None,
        parameters,
    );
    let mut report = Report::default();
    let (_, projected) = crate::design_history::project(&ir, &mut report).unwrap();
    assert_eq!(projected.unprojected, 0, "{:?}", report.losses());
    let mut model = crate::ir_wire::to_value(&ir).unwrap()["model"].clone();
    model["features"]
        .as_array_mut()
        .unwrap()
        .sort_by_key(|row| row["ordinal"].as_u64());
    (model, report)
}

#[test]
fn variables_keep_dependencies_and_drive_a_symmetric_extrusion() {
    use crate::design_history::tests::{extrude, feature_id, new_body};
    let variable = design_parameter(1, "span", 3.0, false);
    let mut distance = design_parameter(2, "TotalDistance", 8.0, false);
    distance["owner"] = json!({"kind":"feature","value":feature_id(3)});
    design_expression(&mut distance, "2 * (", " + 1 mm)");
    let span = json!({"kind":"symmetric","amount":{"kind":"parameter","value":"test:design:parameter#2"},"measure":"total"});
    let (wire, report) =
        parameter_design(extrude(1, Some(span), new_body()), vec![variable, distance]);
    assert_eq!(
        kinds(&wire),
        ["tree_node", "sketch", "extrude"],
        "{:?}",
        report.losses()
    );
    let extrude = &wire["features"][2]["definition"]["value"]["value"];
    assert_eq!(extrude["extent"]["kind"], "symmetric");
    assert_eq!(extrude["extent"]["side"]["termination"]["length"], 8.0);
    let owned = wire["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["owner"] == feature_id(3))
        .unwrap();
    assert_eq!(owned["name"], "TotalDistance");
    assert_eq!(owned["value"]["value"], 8.0);
    assert!(!report
        .losses()
        .iter()
        .any(|l| l.code.as_deref() == Some("onshape/history.variable-evaluated")));
    assert_eq!(owned["dependencies"], json!(["test:design:parameter#1"]));
    assert_eq!(owned["expression"], "2 * (span + 1 mm)");
    assert_eq!(
        wire["features"][2]["source_properties"]["bound_parameter"],
        "TotalDistance"
    );
}

#[test]
fn variable_arithmetic_refuses_forward_references_wrong_units_and_excessive_nesting() {
    use super::expression::{evaluate, Dimension};
    let model = History::default();
    for source in ["#missing", "1 mm + 2 deg", "1 mm / 0", "sin(2 mm)"] {
        assert!(
            evaluate(source, Dimension::Length, &model, &Default::default()).is_err(),
            "{source}"
        );
    }
    let nested = format!("{}1 mm{}", "(".repeat(100), ")".repeat(100));
    assert!(evaluate(&nested, Dimension::Length, &model, &Default::default()).is_err());
    assert_eq!(
        evaluate(
            "2 * (3 mm + 1 cm)",
            Dimension::Length,
            &model,
            &Default::default()
        )
        .unwrap()
        .value,
        26.0
    );
}

#[test]
fn compressed_hole_locations_keep_only_the_selected_sketch_point() {
    use crate::design_history::tests::{
        blind, design_only, extrude, feature, feature_id, new_body, sketch_id, square_sketch,
    };
    let source = json!({"entityType":"VERTEX","historyType":"CREATION","queryType":"SKETCH_ENTITY",
        "operationId":["profile.wireOp"],"sketchEntityId":"chosen-point"});
    let mut query = json!({});
    replace_query(&mut query, &source);
    let decoded = query::resolved(&query).unwrap();
    assert_eq!(decoded, source);
    let selected = decoded["sketchEntityId"].as_str().unwrap();
    let (sketch, mut entities) = square_sketch(1, 1);
    for (name, u) in [("chosen-point", 2.0), ("other-point", 4.0)] {
        entities.push(design_curve(name, "point", json!({"u":u,"v":3.0})));
    }
    let selected_id = format!("test:design:sketch-entity#{selected}");
    let operation = json!({"kind":"hole","value":{
        "positions":{"kind":"points","value":{"points":{"at":{"kind":"input"},
            "picks":{"kind":"named","value":[{"target":{"kind":"sketch_entity","value":selected_id}}]}}}},
        "direction":{"inputs":[],"after":[],"resolved_in":{},"resolved":{"x":0.0,"y":0.0,"z":1.0}},
        "shape":{"kind":"bore","diameter":{"kind":"literal","value":1.0}},
        "targets":{"kind":"selected","at":{"kind":"input"},"picks":{"kind":"unread"}},
        "extent":{"kind":"through_all"},"series":[],"native_options":{},"source_settings":{}}});
    let ir = design_only(
        vec![
            feature(1, "Sketch", json!({"kind":"sketch","value":sketch_id(1)})),
            feature(2, "Plate", extrude(1, Some(blind(5.0)), new_body())),
            feature(3, "Hole", operation),
        ],
        vec![(sketch, entities)],
        None,
    );
    // The hole reads the plate's historical input body, rather than relying on
    // the unrelated final geometry arena as an implicit target.
    let mut typed = crate::ir_wire::to_value(&ir).unwrap();
    typed["design"]["evaluations"] = json!([{
        "id":"test:design:evaluation#plate", "scope":"test:design:product-definition#1",
        "status":"current", "of":{"kind":"state","value":{"kind":"after",
            "value":{"kind":"feature","value":feature_id(2)}}},
        "content":{"base":{"kind":"empty"},"delta":{
            "records":ir.geometry,"removed":[],"names":[],"owners":{},"members":{},
            "instance_bodies":[],"poses":[]}}
    }]);
    let ir = crate::ir_wire::from_value(typed).unwrap();
    let validation = cadmpeg_ir::validate_neutral(&ir).unwrap();
    assert!(
        validation.is_ok(),
        "{}",
        crate::design_history::tests::validation_failure_summary(&validation)
    );
    let mut report = Report::default();
    crate::design_history::project(&ir, &mut report).unwrap();
    let mut wire = crate::ir_wire::to_value(&ir).unwrap()["model"].clone();
    wire["features"]
        .as_array_mut()
        .unwrap()
        .sort_by_key(|row| row["ordinal"].as_u64());
    assert_eq!(
        kinds(&wire),
        ["sketch", "extrude", "hole"],
        "{:?}",
        report.losses()
    );
    let profile = &wire["features"][2]["definition"]["value"]["value"]["profile"];
    assert_eq!(profile["kind"], "sketch_entities");
    assert_eq!(profile["value"]["entities"].as_array().unwrap().len(), 1);
    assert!(profile["value"]["entities"][0]
        .as_str()
        .unwrap()
        .ends_with("chosen-point"));
    assert_eq!(wire["features"][2]["dependencies"], json!([feature_id(1)]));
    let entities = wire["sketch_entities"].as_array().unwrap();
    assert_eq!(entities.len(), 6);
    assert!(entities
        .iter()
        .any(|entity| entity["id"].as_str().unwrap().ends_with("other-point")));
    assert_eq!(
        wire["features"][2]["definition"]["value"]["value"]["shape"]["diameter"],
        1.0
    );
    assert!(!report
        .losses()
        .iter()
        .any(|loss| loss.code.as_deref() == Some(crate::design_history::CODE_FEATURE)));
}

#[test]
fn the_origin_named_by_its_deterministic_id_holds_a_point_at_the_sketch_origin() {
    let constrain = |x: f64| {
        changed(|response| {
            response["features"][0]["entities"]
                .as_array_mut()
                .unwrap()
                .push(json!({"btType":"BTMSketchPoint-158","entityId":"zero","x":x}));
            response["features"][0]["constraints"] = json!([{"constraintType":"COINCIDENT","entityId":"origin-relation","parameters":[
                {"parameterId":"localFirst","value":"zero"},{"parameterId":"externalSecond","queries":[{"queryString":"","deterministicIds":["IB"]}]}]}]);
        })
    };
    let (wire, report) = read(&constrain(0.0));
    let held = wire["sketch_constraints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["definition"]["kind"] == "point_coordinate_values")
        .unwrap_or_else(|| panic!("{:?}", report.losses()));
    assert_eq!(held["definition"]["values"], json!([0.0, 0.0]));
    assert!(!report
        .losses()
        .iter()
        .any(|l| l.code.as_deref() == Some("onshape/sketch.constraint-not-supported")));
    // A point the source solve left elsewhere is not tied to the origin.
    let (wire, report) = read(&constrain(0.002));
    assert!(!wire["sketch_constraints"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|c| c["definition"]["kind"] == "point_coordinate_values")
    }));
    assert!(report.losses().iter().any(|l| l.code.as_deref()
        == Some("onshape/sketch.constraint-not-supported")
        && l.detail.contains("not at the origin")));
}

#[test]
fn a_midpoint_between_arc_ends_keeps_its_carrier() {
    let bytes = changed(|response| {
        response["features"][0]["entities"].as_array_mut().unwrap().extend([
            json!({"btType":"BTMSketchCurveSegment-155","entityId":"bow","startPointId":"bow.start","endPointId":"bow.end",
                "startParam":0.0,"endParam":std::f64::consts::PI,
                "geometry":{"btType":"BTCurveGeometryCircle-115","radius":0.003,"xDir":1.0}}),
            json!({"btType":"BTMSketchPoint-158","entityId":"middle"}),
        ]);
        response["features"][0]["constraints"] = json!([
            {"constraintType":"MIDPOINT","entityId":"middle-relation","parameters":[
                {"parameterId":"localMidpoint","value":"middle"},{"parameterId":"localEntity1","value":"bow.start"},{"parameterId":"localEntity2","value":"bow.end"}]}
        ]);
    });
    let (wire, report) = read(&bytes);
    let rows = wire["sketch_constraints"].as_array().unwrap();
    assert!(
        rows.iter().any(|c| c["definition"]["kind"] == "midpoint"),
        "{:?}",
        report.losses()
    );
    let carrier = wire["sketch_entities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"].as_str().unwrap().contains("midpoint"))
        .unwrap();
    let start = &carrier["geometry"]["start"];
    let end = &carrier["geometry"]["end"];
    assert!(
        (start["u"].as_f64().unwrap() - 3.0).abs() < 1e-9,
        "{carrier}"
    );
    assert!((end["u"].as_f64().unwrap() + 3.0).abs() < 1e-9, "{carrier}");
    assert!(start["v"].as_f64().unwrap().abs() < 1e-9 && end["v"].as_f64().unwrap().abs() < 1e-9);
}

#[test]
fn an_opaque_external_id_is_not_assumed_to_be_the_origin() {
    let bytes = changed(|response| {
        response["features"][0]["entities"]
            .as_array_mut()
            .unwrap()
            .push(json!({"btType":"BTMSketchPoint-158","entityId":"zero"}));
        response["features"][0]["constraints"] = json!([{"constraintType":"COINCIDENT","entityId":"external-relation","parameters":[
            {"parameterId":"localFirst","value":"zero"},{"parameterId":"externalSecond","queries":[{"queryString":"","deterministicIds":["unidentified-reference"]}]}]}]);
    });
    let (wire, report) = read(&bytes);
    assert_eq!(kinds(&wire), ["sketch", "extrude"]);
    assert!(report.losses().iter().any(|l| l.code.as_deref()
        == Some("onshape/sketch.constraint-not-supported")
        && l.detail.contains("does not identify the sketch origin")));
}

/// The revolve fixture's model with its body owned by one of two root products, each placed
/// once; `x` moves the second placement.
fn two_part_studio(x: f64) -> Model {
    let mut report = Report::default();
    let model = crate::read_bytes(
        Format::OnshapeBundle,
        std::path::Path::new("synthetic.onshape-bundle"),
        include_bytes!("../../tests/fixtures/onshape-revolve.onshape-bundle"),
        &mut report,
    )
    .unwrap();
    let mut wire = crate::ir_wire::to_value(&model.ir).unwrap();
    let body = wire["geometry"]["bodies"][0]["id"].clone();
    // As in a Part Studio's export, the part's name is on its product, not its body.
    wire["geometry"]["bodies"][0]
        .as_object_mut()
        .unwrap()
        .remove("name");
    wire["model"]["product_definitions"] = json!([
        {"id": "synthetic:test:component#first", "kind": "part", "label": "Part 1", "bodies": [body], "bom_properties": {}},
        {"id": "synthetic:test:component#second", "kind": "part", "label": "Part 2", "bodies": [], "bom_properties": {}},
    ]);
    let placed = |key: u32, definition: &str, x: f64| {
        json!({"id": format!("synthetic:test:occurrence#{key}"),
        "prototype": format!("synthetic:test:component#{definition}"), "overrides": [],
        "transform": [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
        })
    };
    wire["model"]["occurrences"] = json!([placed(0, "first", 0.0), placed(1, "second", x)]);
    for definition in wire["model"]["product_definitions"].as_array_mut().unwrap() {
        definition["storage"] = json!({"kind":"embedded"});
        for field in ["occurrences", "instance_bodies"] {
            definition[field] = json!([]);
        }
    }
    wire["model"]["product_definitions"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id":"synthetic:test:component#zfile", "storage":{"kind":"file", "document":{}},
            "bodies":[], "bom_properties":{},
            "occurrences":["synthetic:test:occurrence#0", "synthetic:test:occurrence#1"],
            "instance_bodies":[]
        }));
    Model {
        ir: crate::ir_wire::from_str(&wire.to_string()).unwrap(),
        ..model
    }
}

#[test]
fn part_studio_parts_are_one_design_but_moved_parts_stay_placed() {
    let mut model = two_part_studio(0.0);
    part_studio_bodies(&mut model);
    assert!(model.ir.model.occurrences.is_empty());
    // The root definition stays and owns every part's bodies: the document must state one.
    assert_eq!(model.ir.model.product_definitions.len(), 1);
    assert!(model.ir.model.product_definitions[0].is_root());
    assert_eq!(
        model.ir.model.product_definitions[0].bodies.len(),
        model.ir.geometry.bodies.len()
    );
    assert!(crate::local_assembly(&model).unwrap().is_none());
    assert_eq!(model.ir.geometry.bodies[0].name.as_deref(), Some("Part 1"));

    let mut moved = two_part_studio(30.0);
    part_studio_bodies(&mut moved);
    assert_eq!(moved.ir.model.occurrences.len(), 2);
    assert!(crate::local_assembly(&moved).unwrap().is_some());
}

#[test]
fn part_studio_flattening_keeps_insertion_state_and_nested_ownership() {
    for state in [
        "override",
        "suppressed",
        "unstated-placement",
        "hidden",
        "nested",
        "shared",
        "external",
    ] {
        let mut model = two_part_studio(0.0);
        let child = model.ir.model.occurrences[0].id.clone();
        match state {
            "override" => {
                model.ir.model.occurrences[0].overrides = serde_json::from_value(json!([
                    {"path":[{"occurrence":{"kind":"occurrence","value":child}}], "visible":false}
                ]))
                .unwrap();
            }
            "suppressed" => model.ir.model.occurrences[0].suppressed = Some(true),
            "unstated-placement" => model.ir.model.occurrences[0].transform = None,
            "hidden" => model.ir.model.occurrences[0].visible = Some(false),
            "nested" => {
                model.ir.model.product_definitions[2].occurrences.remove(0);
                model.ir.model.product_definitions[1]
                    .occurrences
                    .push(child);
            }
            "shared" => {
                model.ir.model.occurrences[1].prototype =
                    model.ir.model.occurrences[0].prototype.clone();
            }
            "external" => {
                model.ir.model.product_definitions[0].storage =
                    cadmpeg_ir::products::Storage::External(Default::default());
            }
            _ => panic!("unknown synthetic insertion state"),
        }
        let before = model.ir.clone();
        part_studio_bodies(&mut model);
        assert_eq!(model.ir, before, "{state}");
    }
}

#[test]
fn ellipse_regions_keep_exact_angular_boundaries_and_holes() {
    let bytes = changed(|response| {
        response["features"][0]["entities"] = json!([
            {"btType":"BTMSketchCurve-4","entityId":"outer","geometry":{
                "btType":"BTCurveGeometryEllipse-1189","xCenter":0.01,"yCenter":0.01,
                "xDir":0.0,"yDir":1.0,"radius":0.009,"minorRadius":0.006}},
            {"btType":"BTMSketchCurve-4","entityId":"inner","geometry":{
                "btType":"BTCurveGeometryEllipse-1189","xCenter":0.01,"yCenter":0.01,
                "xDir":0.0,"yDir":1.0,"radius":0.003,"minorRadius":0.002}}
        ]);
        let query = selected(response);
        let mut value = query::resolved(query).unwrap();
        let mut outer = value["disambiguationData"][0]["entities"][0].clone();
        outer[0]["derivedFrom"]["sketchEntityId"] = json!("outer");
        let mut inner = outer.clone();
        inner[0]["derivedFrom"]["sketchEntityId"] = json!("inner");
        inner[1] = json!(-1);
        value["disambiguationData"][0]["entities"] = json!([inner, outer]);
        replace_query(query, &value);
    });
    let (model, report) = read_model(&bytes);
    let wire = wire_of(&model);
    assert_ellipse_region_extrudes(&wire, &report);
    // Both ellipses stay in the sketch.
    assert_eq!(ellipses(&model).len(), 2);
}

#[test]
fn elliptical_arc_regions_keep_the_source_interval_and_closing_chord() {
    let span = 4.0_f64;
    let bytes = changed(|response| {
        let start = [0.006, 0.0];
        let end = [0.006 * span.cos(), 0.002 * span.sin()];
        let (dx, dy) = (start[0] - end[0], start[1] - end[1]);
        let length = dx.hypot(dy);
        response["features"][0]["entities"] = json!([
            {"btType":"BTMSketchCurveSegment-155","entityId":"outer","startParam":0.0,"endParam":span,
                "geometry":{"btType":"BTCurveGeometryEllipse-1189","xDir":1.0,"radius":0.006,"minorRadius":0.002}},
            {"btType":"BTMSketchCurveSegment-155","entityId":"chord","startParam":0.0,"endParam":length,
                "geometry":{"btType":"BTCurveGeometryLine-117","pntX":end[0],"pntY":end[1],"dirX":dx/length,"dirY":dy/length}}
        ]);
        let query = selected(response);
        let mut value = query::resolved(query).unwrap();
        let mut outer = value["disambiguationData"][0]["entities"][0].clone();
        outer[0]["derivedFrom"]["sketchEntityId"] = json!("outer");
        let mut chord = outer.clone();
        chord[0]["derivedFrom"]["sketchEntityId"] = json!("chord");
        value["disambiguationData"][0]["entities"] = json!([outer, chord]);
        replace_query(query, &value);
    });
    let (model, report) = read_model(&bytes);
    assert_ellipse_region_extrudes(&wire_of(&model), &report);
    // The sketch keeps the source interval of the arc.
    assert_eq!(ellipses(&model), [Some([0.0, span])]);
}

// Synthetic ellipse cut by two solved chords. Both sides of the middle region
// use the same ellipse carrier, with distinct imprint intervals across its seam.
fn repeated_ellipse_region(response: &mut Value) {
    response["features"][0]["entities"] = json!([
        {"btType":"BTMSketchCurve-4","entityId":"oval","geometry":{
            "btType":"BTCurveGeometryEllipse-1189","radius":0.010,"minorRadius":0.005,"xDir":1.0}},
        {"btType":"BTMSketchCurveSegment-155","entityId":"upper","startParam":0.0,"endParam":0.016,
            "geometry":{"btType":"BTCurveGeometryLine-117","pntX":-0.008,"pntY":0.003,"dirX":1.0}},
        {"btType":"BTMSketchCurveSegment-155","entityId":"lower","startParam":0.0,"endParam":0.016,
            "geometry":{"btType":"BTCurveGeometryLine-117","pntX":-0.008,"pntY":-0.003,"dirX":1.0}}
    ]);
    response["features"][0]["constraints"] = json!([]);
    let query = selected(response);
    let mut value = query::resolved(query).unwrap();
    let operation = value["operationId"][0]
        .as_str()
        .unwrap()
        .strip_suffix(".imprint")
        .unwrap()
        .to_owned();
    let source = |name| {
        json!({"entityType":"EDGE","historyType":"CREATION","queryType":"SKETCH_ENTITY",
        "operationId":[format!("{operation}.wireOp")],"sketchEntityId":name})
    };
    let vertex = |line, order, side| {
        json!([
        {"entityType":"VERTEX","historyType":"CREATION","queryType":"INTERSECT",
            "operationId":[format!("{operation}.imprint")],"derivedFrom":[source("oval"),source(line)],
            "disambiguationData":[{"disambiguationType":"ORDER","order":order}]},side])
    };
    let ellipse = |vertices| {
        json!([
        {"entityType":"EDGE","historyType":"CREATION","queryType":"IMPRINT",
            "operationId":[format!("{operation}.imprint")],"derivedFrom":source("oval"),
            "disambiguationData":[{"disambiguationType":"TOPOLOGY","entities":vertices}]},1])
    };
    let line = |name, side| {
        json!([
        {"entityType":"EDGE","historyType":"CREATION","queryType":"IMPRINT",
            "operationId":[format!("{operation}.imprint")],"derivedFrom":source(name)},side])
    };
    value["disambiguationData"][0]["entities"] = json!([
        ellipse(json!([vertex("upper", 1, 1), vertex("lower", 0, -1)])),
        ellipse(json!([vertex("lower", 1, 1), vertex("upper", 0, -1)])),
        line("upper", -1),
        line("lower", 1)
    ]);
    replace_query(query, &value);
}

#[test]
fn repeated_ellipse_carrier_uses_the_solved_chords_and_intersection_order() {
    let bytes = changed(repeated_ellipse_region);
    let (model, report) = read_model(&bytes);
    assert_ellipse_region_extrudes(&wire_of(&model), &report);
    // The sketch keeps the one ellipse carrier and both solved chords.
    assert_eq!(ellipses(&model).len(), 1);
    for chord in ["upper", "lower"] {
        assert!(model
            .ir
            .design
            .sketch_entities
            .iter()
            .any(|entity| entity.id.as_str().ends_with(&format!("/{chord}"))));
    }
}

#[test]
fn repeated_ellipse_intersections_refuse_ties_and_unsolved_endpoints() {
    for tie in [false, true] {
        let bytes = changed(|response| {
            repeated_ellipse_region(response);
            let chord = &mut response["features"][0]["entities"][1];
            if tie {
                chord["endParam"] = json!(0.0);
            } else {
                chord["geometry"]["pntY"] = json!(0.004);
            }
        });
        let (wire, report) = read(&bytes);
        assert_eq!(kinds(&wire), ["sketch", "native"]);
        assert!(
            report.losses().iter().any(|l| l.code.as_deref()
                == Some("onshape/history.not-supported")
                && l.detail.contains(if tie {
                    "order is ambiguous"
                } else {
                    "not a solved ellipse endpoint"
                })),
            "{:?}",
            report.losses()
        );
    }
}

#[test]
fn fractional_quantity_literals_use_the_unit_suffix_instead_of_the_default_zero() {
    use crate::design_history::tests::{extrude, feature, feature_id, new_body, sketch_id};
    for (expression, expected) in [
        ("3/8 in", 9.525),
        ("(3/8) in", 9.525),
        ("(2 + 1) / 4 mm", 0.75),
    ] {
        // The codec resolves source units and expression precedence. Core consumes
        // the canonical millimeter cache; the old REST numeric default has no role
        // in the typed design dimension.
        // Keep the numeric-default regression on the retained quantity adapter too.
        let resolved = super::features::quantity(
            &json!({"expression":expression,"value":0.0}),
            false,
            &History::default(),
            &Default::default(),
        )
        .unwrap();
        assert!((resolved - expected).abs() < 1e-12);
        let mut parameter = design_parameter(1, "Depth", resolved, false);
        parameter["owner"] = json!({"kind":"feature","value":feature_id(2)});
        parameter["definition"] = json!({"kind":"expression","value":{"kind":"source","value":{
            "dialect":{"kind":"fusion"},"tokens":[{"kind":"text","value":expression}],"unplaced":[]}}});
        let span = json!({"kind":"between","start":{"kind":"at_origin"},
            "end":{"kind":"amount","value":{"kind":"parameter","value":"test:design:parameter#1"}}});
        let (wire, report) = super::review::projected_parameter_design(
            vec![
                feature(1, "Sketch", json!({"kind":"sketch","value":sketch_id(1)})),
                feature(2, "Extrude", extrude(1, Some(span), new_body())),
            ],
            vec![parameter],
        );
        let model = &wire["model"];
        assert_eq!(kinds(model), ["sketch", "extrude"], "{:?}", report.losses());
        assert!(
            (model["features"][1]["definition"]["value"]["value"]["extent"]["side"]["termination"]
                ["length"]
                .as_f64()
                .unwrap()
                - expected)
                .abs()
                < 1e-12
        );
        let parameters = model["parameters"].as_array().unwrap();
        assert_eq!(parameters.len(), 1);
        assert_eq!(parameters[0]["expression"], expression);
        assert_eq!(parameters[0]["owner"], feature_id(2));
        assert_eq!(parameters[0]["value"]["kind"], "length");
        assert!((parameters[0]["value"]["value"].as_f64().unwrap() - expected).abs() < 1e-12);
        assert_eq!(
            model["features"][1]["source_properties"]["bound_parameter"],
            "Depth"
        );
        assert!(!report
            .losses()
            .iter()
            .any(|loss| loss.code.as_deref() == Some(crate::design_history::CODE_FEATURE)));
    }
}

#[test]
fn outside_region_witnesses_recover_the_outline_and_unlisted_holes() {
    let bytes = changed(|response| {
        repeated_ellipse_region(response);
        let entities = response["features"][0]["entities"].as_array_mut().unwrap();
        for (i, (x, y, dx, dy, length)) in [
            (-0.02, -0.015, 1.0, 0.0, 0.04),
            (0.02, -0.015, 0.0, 1.0, 0.03),
            (0.02, 0.015, -1.0, 0.0, 0.04),
            (-0.02, 0.015, 0.0, -1.0, 0.03),
        ]
        .into_iter()
        .enumerate()
        {
            entities.push(json!({"btType":"BTMSketchCurveSegment-155","entityId":format!("frame{i}"),"startParam":0.0,"endParam":length,
                "geometry":{"btType":"BTCurveGeometryLine-117","pntX":x,"pntY":y,"dirX":dx,"dirY":dy}}));
        }
        for (name, x, y) in [("hole", 0.013, 0.006), ("separate", 0.06, 0.06)] {
            entities.push(json!({"btType":"BTMSketchCurve-4","entityId":name,
                "geometry":{"btType":"BTCurveGeometryCircle-115","radius":0.002,"xCenter":x,"yCenter":y,"xDir":1.0}}));
        }
        let query = selected(response);
        let mut value = query::resolved(query).unwrap();
        let mut witness = value["disambiguationData"][0]["entities"][0].clone();
        witness[1] = json!(-1);
        value["disambiguationData"][0]["entities"] = json!([witness]);
        replace_query(query, &value);
    });
    let (model, report) = read_model(&bytes);
    assert_ellipse_region_extrudes(&wire_of(&model), &report);
    // The frame, the circular hole and the oval all stay in the sketch.
    assert_eq!(ellipses(&model).len(), 1);
    for name in ["frame0", "frame3", "hole", "separate", "oval"] {
        assert!(
            model
                .ir
                .design
                .sketch_entities
                .iter()
                .any(|entity| entity.id.as_str().ends_with(&format!("/{name}"))),
            "{name}"
        );
    }
}

/// The revolve fixture's bundle with `states` as its bodydetails, each a list of
/// (part id, part name).
fn with_parts(states: &[(usize, &[(&str, &str)])]) -> Vec<u8> {
    let fixture: &[u8] = include_bytes!("../../tests/fixtures/onshape-revolve.onshape-bundle");
    let mut archive = zip::ZipArchive::new(Cursor::new(fixture)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for i in 0..archive.len() {
        let mut member = archive.by_index(i).unwrap();
        let name = member.name().unwrap().into_owned();
        if name.contains("/bodydetails/") {
            continue;
        }
        let mut bytes = Vec::new();
        member.read_to_end(&mut bytes).unwrap();
        output.start_file(name.as_str(), options).unwrap();
        output.write_all(&bytes).unwrap();
    }
    for (ordinal, parts) in states {
        let bodies: Vec<Value> = parts
            .iter()
            .map(|(id, name)| json!({"id": id, "type": "SOLID", "properties": {"name": name}}))
            .collect();
        output
            .start_file(
                format!("partstudios/studio/bodydetails/{ordinal}.json"),
                options,
            )
            .unwrap();
        output
            .write_all(
                json!({"bodies": bodies, "microversionId": {"theId": "synthetic-microversion"}})
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
    }
    let indices: Vec<usize> = states.iter().map(|(ordinal, _)| *ordinal).collect();
    output
        .start_file("partstudios/studio/bodydetails/index.json", options)
        .unwrap();
    output
        .write_all(json!(indices).to_string().as_bytes())
        .unwrap();
    output.finish().unwrap().into_inner()
}

fn bound_parts(states: &[(usize, &[(&str, &str)])], creators: &[usize]) -> Vec<usize> {
    let mut report = Report::default();
    let mut model = crate::read_bytes(
        Format::OnshapeBundle,
        std::path::Path::new("synthetic.onshape-bundle"),
        include_bytes!("../../tests/fixtures/onshape-revolve.onshape-bundle"),
        &mut report,
    )
    .unwrap();
    model.ir.geometry.bodies[0].name = Some("Part B".to_owned());
    let bytes = with_parts(states);
    let arena = cadmpeg_core::decode::DecodeArena::new();
    let policy = crate::decode::policy();
    let (ctx, _) =
        cadmpeg_core::decode::DecodeContext::from_root_bytes(&bytes, &arena, &policy).unwrap();
    let bundle = archive::Bundle::open(&ctx, &bytes).unwrap();
    let inputs =
        topology::Inputs::new(&bundle, "partstudios/studio", "synthetic-microversion", &[])
            .unwrap();
    let bound = part_bodies(creators, &inputs, &model);
    assert!(bound
        .values()
        .all(|body| *body == model.ir.geometry.bodies[0].id));
    bound.into_keys().collect()
}

#[test]
fn a_part_binds_to_the_feature_that_made_it_by_its_unique_name() {
    // The first feature makes a part the STEP export does not hold; the second makes the
    // STEP body's part.
    let states: [(usize, &[(&str, &str)]); 4] = [
        (0, &[]),
        (1, &[("a", "Part A")]),
        (2, &[("a", "Part A")]),
        (3, &[("a", "Part A"), ("b", "Part B")]),
    ];
    assert_eq!(bound_parts(&states, &[0, 2]), [2]);
    // Without the state after a feature, its part is not guessed.
    assert!(bound_parts(&states[..3], &[0, 2]).is_empty());
    // Two features claiming the one body of that name bind neither.
    let claimed: [(usize, &[(&str, &str)]); 4] = [
        (0, &[]),
        (1, &[("b", "Part B")]),
        (2, &[]),
        (3, &[("c", "Part B")]),
    ];
    assert!(bound_parts(&claimed, &[0, 2]).is_empty());
    // A feature making two parts binds neither.
    let two: [(usize, &[(&str, &str)]); 2] = [(0, &[]), (1, &[("b", "Part B"), ("c", "Part C")])];
    assert!(bound_parts(&two, &[0]).is_empty());
}

#[test]
fn a_spline_segment_maps_only_over_its_whole_knot_domain() {
    use crate::design_history::tests::{
        blind, design_only, extrude, feature, native, new_body, sketch_id, square_sketch,
    };
    for (end, whole) in [(2.0, true), (1.5, false)] {
        let source = json!({
            "btType":"BTMSketchCurveSegment-155","entityId":"wave","startPointId":"wave.start","endPointId":"wave.end",
            "startParam":0.0,"endParam":end,
            "geometry":{"btType":"BTCurveGeometrySpline-118","isPeriodic":false,"isRational":false,"dimension":2,"degree":3,
                "controlPointCount":4,"controlPoints":[0.0,0.03,0.005,0.035,0.01,0.03,0.015,0.035],
                "knots":[0.0,0.0,0.0,0.0,2.0,2.0,2.0,2.0]}});
        // Retain source-domain admission coverage on the existing adapter; the
        // reader's old REST-history path is no longer core's projection input.
        let geometry = super::sketch::geometry(&source);
        let (features, sketches) = if whole {
            let geometry = geometry.unwrap();
            let (sketch, mut entities) = square_sketch(1, 1);
            entities.push(design_curve("wave", "nurbs", geometry["curve"].clone()));
            (
                vec![
                    feature(1, "Sketch", json!({"kind":"sketch","value":sketch_id(1)})),
                    feature(2, "Extrude", extrude(1, Some(blind(5.0)), new_body())),
                ],
                vec![(sketch, entities)],
            )
        } else {
            assert!(geometry
                .unwrap_err()
                .contains("trimmed sketch splines are not supported yet"));
            // Rejected source geometry is carried as an opaque design operation,
            // never misrepresented as an untrimmed editable spline.
            (vec![feature(1, "Sketch", native("onshape:Sketch"))], vec![])
        };
        let ir = design_only(features, sketches, None);
        let mut wire = crate::ir_wire::to_value(&ir).unwrap()["model"].clone();
        wire["features"]
            .as_array_mut()
            .unwrap()
            .sort_by_key(|f| f["ordinal"].as_u64());
        if whole {
            assert_eq!(kinds(&wire), ["sketch", "extrude"]);
            let curve = wire["sketch_entities"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["geometry"]["kind"] == "nurbs")
                .unwrap();
            assert_eq!(
                curve["geometry"]["curve"]["knots"],
                source["geometry"]["knots"]
            );
            assert_eq!(
                curve["geometry"]["curve"]["poles"]["points"][3],
                json!({"u":15.0,"v":35.0})
            );
        } else {
            assert_eq!(kinds(&wire)[0], "native");
            assert!(wire["sketch_entities"].as_array().is_none_or(Vec::is_empty));
        }
    }
}

#[test]
fn a_sketcher_pick_of_the_origin_point_is_a_coincidence_with_the_origin() {
    let bytes = changed(|response| {
        response["features"][0]["entities"]
            .as_array_mut()
            .unwrap()
            .push(json!({"btType":"BTMSketchPoint-158","entityId":"zero","x":0.0,"y":0.0}));
        response["features"][0]["constraints"] = json!([{"constraintType":"COINCIDENT","entityId":"origin-pick","parameters":[
            {"parameterId":"localFirst","value":"zero"},
            {"parameterId":"externalSecond","queries":[{"btType":"BTMIndividualQuery-138","queryString":"","deterministicIds":["IB"]}]}]}]);
    });
    let (wire, report) = read(&bytes);
    assert_eq!(kinds(&wire), ["sketch", "extrude"]);
    assert!(
        report
            .losses()
            .iter()
            .all(|l| l.code.as_deref() != Some("onshape/sketch.constraint-not-supported")),
        "{:?}",
        report.losses()
    );
    assert!(wire["sketch_constraints"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["definition"]["kind"] == "point_coordinate_values"));
}

#[test]
fn basic_sketch_constraint_kinds_keep_their_neutral_relations() {
    let bytes = changed(|response| {
        response["features"][0]["entities"]
            .as_array_mut()
            .unwrap()
            .extend([
                json!({"btType":"BTMSketchCurve-4","entityId":"round","centerId":"round.center",
                "geometry":{"btType":"BTCurveGeometryCircle-115","radius":0.007}}),
                json!({"btType":"BTMSketchPoint-158","entityId":"middle","x":0.010}),
            ]);
        response["features"][0]["constraints"] = json!([
            {"constraintType":"HORIZONTAL","entityId":"horizontal","parameters":[
                {"parameterId":"localFirst","value":"outline.side0"}]},
            {"constraintType":"VERTICAL","entityId":"vertical","parameters":[
                {"parameterId":"localFirst","value":"outline.side1"}]},
            {"constraintType":"COINCIDENT","entityId":"corner","parameters":[
                {"parameterId":"localFirst","value":"line0.end"},{"parameterId":"localSecond","value":"line1.start"}]},
            {"constraintType":"LENGTH","entityId":"length","parameters":[
                {"parameterId":"localFirst","value":"outline.side0"},{"parameterId":"length","expression":"20 mm","value":20.0,"units":"mm"}]},
            {"constraintType":"DIAMETER","entityId":"diameter","parameters":[
                {"parameterId":"localFirst","value":"round"},{"parameterId":"length","expression":"14 mm","value":14.0,"units":"mm"}]},
            {"constraintType":"MIDPOINT","entityId":"middle-relation","parameters":[
                {"parameterId":"localMidpoint","value":"middle"},{"parameterId":"localEntity1","value":"line0.start"},{"parameterId":"localEntity2","value":"line0.end"}]}
        ]);
    });
    let (wire, report) = read(&bytes);
    assert!(
        !report
            .losses()
            .iter()
            .any(|loss| loss.code.as_deref() == Some("onshape/sketch.constraint-not-supported")),
        "{:?}",
        report.losses()
    );
    let mut definitions: Vec<_> = wire["sketch_constraints"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["definition"]["kind"].as_str().unwrap())
        .collect();
    definitions.sort_unstable();
    assert_eq!(
        definitions,
        [
            "coincident_loci",
            "coincident_loci",
            "coincident_loci",
            "diameter",
            "distance",
            "horizontal",
            "midpoint",
            "vertical"
        ]
    );
    let parameters = wire["parameters"].as_array().unwrap();
    for value in [20.0, 14.0] {
        assert!(parameters.iter().any(|p| p["value"]["value"] == value));
    }
}

#[test]
fn a_dropped_constraint_names_its_kind_even_when_an_operand_is_missing() {
    let bytes = changed(|response| {
        response["features"][0]["constraints"] = json!([
            {"constraintType":"HORIZONTAL","entityId":"missing-line","parameters":[
                {"parameterId":"localFirst","value":"absent"}]}
        ]);
    });
    let (wire, report) = read(&bytes);
    assert_eq!(kinds(&wire), ["sketch", "extrude"]);
    assert!(report.losses().iter().any(|loss| {
        loss.code.as_deref() == Some("onshape/sketch.constraint-not-supported")
            && loss
                .detail
                .starts_with("HORIZONTAL sketch constraint is not supported yet:")
            && loss.detail.contains("kept the solved sketch geometry")
    }));
}

#[test]
fn a_variable_revolve_angle_becomes_a_parameter_the_revolve_owns() {
    use crate::design_history::tests::{feature_id, revolve};
    let variable = design_parameter(1, "turn", std::f64::consts::PI, true);
    let mut angle = design_parameter(2, "AlongAngle", std::f64::consts::FRAC_PI_2, true);
    angle["owner"] = json!({"kind":"feature","value":feature_id(3)});
    design_expression(&mut angle, "(", " / 2)");
    let span = json!({"kind":"between","start":{"kind":"at_origin"},
        "end":{"kind":"amount","value":{"kind":"parameter","value":"test:design:parameter#2"}}});
    let (wire, report) = parameter_design(revolve(1, span), vec![variable, angle]);
    assert_eq!(
        kinds(&wire),
        ["tree_node", "sketch", "revolve"],
        "{:?}",
        report.losses()
    );
    let owned = wire["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["owner"] == feature_id(3))
        .unwrap();
    assert_eq!(owned["name"], "AlongAngle");
    assert!(
        (owned["value"]["value"].as_f64().unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-12
    );
    assert_eq!(owned["expression"], "(turn / 2)");
    assert_eq!(owned["dependencies"], json!(["test:design:parameter#1"]));
    let projected = &wire["features"][2]["definition"]["value"]["value"]["construction"]["value"];
    assert_eq!(
        projected["extent"]["termination"]["angle"],
        std::f64::consts::FRAC_PI_2
    );
    assert_eq!(
        wire["features"][2]["source_properties"]["bound_parameter"],
        "AlongAngle"
    );
}

// A resolved literal fillet and its evaluated input state, independent of source
// variable assignment records. Source warning admission is checked separately.
fn variable_fillet_design(suppress_variable: bool, suppress_fillet: bool) -> (Value, Report) {
    use crate::design_history::tests::{
        blind, design_with_parameters, extrude, feature, feature_id, native, new_body, sketch_id,
        square_sketch,
    };
    let mut variable = feature(1, "Variable", native("test:tree_node"));
    variable["suppressed"] = json!({"kind":"literal","value":suppress_variable});
    let parameters = if suppress_variable {
        Vec::new()
    } else {
        vec![design_parameter(1, "round", 1.0, false)]
    };
    let ir = design_with_parameters(
        vec![
            variable,
            feature(2, "Sketch", json!({"kind":"sketch","value":sketch_id(1)})),
            feature(3, "Plate", extrude(1, Some(blind(5.0)), new_body())),
        ],
        vec![square_sketch(1, 2)],
        None,
        parameters,
    );
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    let edge = wire["geometry"]["edges"][0]["id"].clone();
    let edges = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"feature_result","value":feature_id(3)},
        "resolved":[{"kind":"edge","value":edge}]}]}});
    let mut fillet = feature(
        4,
        "Rounding",
        json!({"kind":"fillet","value":{
        "sets":[{"kind":"edges","edges":edges,"section":{"size":{"kind":"radius","value":{"kind":"literal","value":1.0}}},"hold":[null,null]}],
        "controls":{"corners":[],"limits":[],"transitions":[]},"native_options":{},"source_settings":{}}}),
    );
    fillet["suppressed"] = json!({"kind":"literal","value":suppress_fillet});
    wire["design"]["features"]
        .as_array_mut()
        .unwrap()
        .push(fillet);
    wire["design"]["containers"][0]["value"]["members"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"feature","value":feature_id(4)}));
    wire["design"]["evaluations"] = json!([{
        "id":"test:design:evaluation#fillet-input","scope":"test:design:product-definition#1","status":"current",
        "of":{"kind":"state","value":{"kind":"after","value":{"kind":"feature","value":feature_id(3)}}},
        "content":{"base":{"kind":"empty"},"delta":{"records":wire["geometry"].clone(),
            "removed":[],"names":[],"owners":{},"members":{},"instance_bodies":[],"poses":[]}}
    }]);
    let ir = crate::ir_wire::from_value(wire).unwrap();
    let validation = cadmpeg_ir::validate_neutral(&ir).unwrap();
    assert!(
        validation.is_ok(),
        "{}",
        crate::design_history::tests::validation_failure_summary(&validation)
    );
    let mut report = Report::default();
    let (_, projection) = crate::design_history::project(&ir, &mut report).unwrap();
    assert_eq!(projection.unprojected, 0, "{:?}", report.losses());
    let mut model = crate::ir_wire::to_value(&ir).unwrap()["model"].clone();
    model["features"]
        .as_array_mut()
        .unwrap()
        .sort_by_key(|row| row["ordinal"].as_u64());
    (model, report)
}

fn variable_radius_source() -> Value {
    json!({"featureId":"rounding","featureType":"fillet","name":"Rounding",
        "parameters":[{"parameterId":"radius","expression":"#round"}]})
}

#[test]
fn suppressed_features_and_variables_do_not_report_variable_loss() {
    for suppression in ["suppressed", "parentSuppressed"] {
        for suppress_variable in [false, true] {
            let mut source_variable = json!({});
            source_variable[suppression] = json!(suppress_variable);
            let variable_state = super::suppression(&source_variable).unwrap();
            assert_eq!(variable_state, suppress_variable);
            let mut source_fillet = variable_radius_source();
            source_fillet[suppression] = json!(true);
            let fillet_state = super::suppression(&source_fillet).unwrap();
            assert!(fillet_state);
            // A suppressed source consumer never enters variable-expression warning
            // admission. The companion active-consumer test exercises that adapter.
            let (wire, report) = variable_fillet_design(variable_state, fillet_state);
            assert_eq!(wire["features"][0]["suppressed"], suppress_variable);
            assert_eq!(wire["features"][3]["suppressed"], true);
            assert_eq!(
                wire["parameters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|p| p["id"] == "test:design:parameter#1"),
                !suppress_variable
            );
            assert!(
                !report.losses().iter().any(|loss| loss
                    .code
                    .as_deref()
                    .is_some_and(|code| code.starts_with("onshape/history."))),
                "{suppression}, suppress_variable={suppress_variable}: {:?}",
                report.losses()
            );
        }
    }
}

#[test]
fn a_variable_value_no_parameter_drives_is_a_named_loss() {
    let (wire, mut report) = variable_fillet_design(false, false);
    super::features::report_evaluated_variables(
        &variable_radius_source(),
        &History::default(),
        &mut report,
    )
    .unwrap();
    assert_eq!(
        kinds(&wire),
        ["tree_node", "sketch", "extrude", "fillet"],
        "{:?}",
        report.losses()
    );
    let losses: Vec<_> = report
        .losses()
        .iter()
        .filter(|loss| loss.code.as_deref() == Some("onshape/history.variable-evaluated"))
        .collect();
    assert_eq!(losses.len(), 1, "{:?}", report.losses());
    assert_eq!(losses[0].subject, "Rounding");
    assert!(losses[0]
        .detail
        .starts_with("radius uses Part Studio variables"));
    assert!(wire["features"][3]["source_properties"]
        .get("bound_parameter")
        .is_none());
    assert_eq!(
        wire["features"][3]["definition"]["value"]["value"]["groups"][0]["radius"]["radius"],
        1.0
    );
}

#[test]
fn directed_regions_reject_open_separated_crossing_and_reversed_boundaries() {
    for case in ["open", "gap", "disjoint", "nested", "reversed", "crossing"] {
        let bytes = changed(|response| {
            response["features"][0]["constraints"] = json!([]);
            let query_template = query::resolved(selected(response)).unwrap();
            let edge = query_template["disambiguationData"][0]["entities"][0][0].clone();
            let mut resolved = query_template;
            let mut boundaries = Vec::new();
            if matches!(case, "disjoint" | "nested") {
                response["features"][0]["entities"] = json!([
                    {"btType":"BTMSketchCurve-4","entityId":"outer","geometry":{"btType":"BTCurveGeometryCircle-115","radius":0.01}},
                    {"btType":"BTMSketchCurve-4","entityId":"inner","geometry":{"btType":"BTCurveGeometryCircle-115","radius":0.003,"xCenter":if case == "disjoint" {0.03} else {0.0}}}]);
                for (name, side) in [("outer", 1), ("inner", -1)] {
                    let mut edge = edge.clone();
                    edge["derivedFrom"]["sketchEntityId"] = json!(name);
                    boundaries.push(json!([edge, side]));
                }
            } else if case == "open" {
                response["features"][0]["entities"] = json!([{"btType":"BTMSketchCurveSegment-155","entityId":"open","startParam":0.0,"endParam":1.0,
                    "geometry":{"btType":"BTCurveGeometryLine-117","pntX":1.0,"dirY":1.0}}]);
                let mut edge = edge.clone();
                edge["derivedFrom"]["sketchEntityId"] = json!("open");
                boundaries.push(json!([edge, 1]));
            } else {
                boundaries = resolved["disambiguationData"][0]["entities"]
                    .as_array()
                    .unwrap()
                    .clone();
                if case == "gap" {
                    response["features"][0]["entities"][0]["geometry"]["pntX"] = json!(0.001);
                }
                if case == "reversed" {
                    boundaries[0][1] = json!(-1);
                }
                if case == "crossing" {
                    let points = [[0.0, 0.0], [0.02, 0.02], [0.0, 0.02], [0.02, 0.0]];
                    for (i, entity) in response["features"][0]["entities"]
                        .as_array_mut()
                        .unwrap()
                        .iter_mut()
                        .take(4)
                        .enumerate()
                    {
                        let a = points[i];
                        let b = points[(i + 1) % 4];
                        entity["startParam"] = json!(0.0);
                        entity["endParam"] = json!(1.0);
                        entity["geometry"] = json!({"btType":"BTCurveGeometryLine-117","pntX":a[0],"pntY":a[1],"dirX":b[0]-a[0],"dirY":b[1]-a[1]});
                    }
                }
            }
            resolved["disambiguationData"][0]["entities"] = json!(boundaries);
            replace_query(selected(response), &resolved);
        });
        let result = super::review::decode(&bytes);
        let wire = super::review::wire(&result);
        let feature = &wire["model"]["features"][1]["definition"]["value"];
        assert_eq!(
            feature["kind"],
            if case == "nested" {
                "extrude"
            } else {
                "native"
            },
            "{case}: {:?}",
            result.report().losses()
        );
        if case == "nested" {
            let region = &feature["value"]["profile"]["value"]["value"]["regions"][0];
            assert_eq!(region["kind"], "loops");
            let holes = region["holes"].as_array().unwrap();
            assert_eq!(holes.len(), 1);
            let outer = region["outer"].as_u64().unwrap() as usize;
            let hole = holes[0].as_u64().unwrap() as usize;
            assert_ne!(outer, hole);
            let profiles = wire["model"]["sketches"][0]["profiles"].as_array().unwrap();
            // Each source boundary is a whole circle, represented by one
            // exact carrier rather than the legacy reader's four arcs.
            assert_eq!(profiles[outer].as_array().unwrap().len(), 1);
            assert_eq!(profiles[hole].as_array().unwrap().len(), 1);
        } else {
            assert!(result
                .report()
                .losses()
                .iter()
                .any(|l| l.code.as_deref() == Some("onshape/history.not-supported")));
        }
        super::review::validate(result);
    }
}

#[test]
fn face_plane_tangential_origins_and_rotated_local_geometry_keep_attachment_native() {
    for sense in [false, true] {
        for rotated in [false, true] {
            let bytes = super::review::edit(
                &face_sketch_bundle([0.0, 0.0, 1.0], sense),
                |path, response| {
                    if path.ends_with("bodydetails/2.json") {
                        response["bodies"][0]["faces"][0]["surface"]["origin"] =
                            topology::point([0.04, 0.07, 0.005]);
                    }
                    if path.ends_with("features.json") && rotated {
                        for entity in response["features"][2]["entities"].as_array_mut().unwrap() {
                            if entity["geometry"]["btType"] != "BTCurveGeometryLine-117" {
                                continue;
                            }
                            let geometry = &mut entity["geometry"];
                            let x = geometry["pntX"].as_f64().unwrap_or(0.0);
                            let y = geometry["pntY"].as_f64().unwrap_or(0.0);
                            let dx = geometry["dirX"].as_f64().unwrap_or(0.0);
                            let dy = geometry["dirY"].as_f64().unwrap_or(0.0);
                            geometry["pntX"] = json!(-y);
                            geometry["pntY"] = json!(x);
                            geometry["dirX"] = json!(-dy);
                            geometry["dirY"] = json!(dx);
                        }
                    }
                },
            );
            let result = super::review::decode(&bytes);
            let wire = super::review::wire(&result);
            assert_eq!(
                wire["model"]["features"][2]["definition"]["value"]["kind"],
                "native"
            );
            assert!(result
                .report()
                .losses()
                .iter()
                .any(|l| l.code.as_deref() == Some("onshape/history.not-supported")));
            super::review::validate(result);
        }
    }
}

#[test]
fn stored_attachment_frame_maps_and_missing_or_contradictory_axes_refuse() {
    use crate::design_history::tests::{design_only, feature, native, sketch_id, square_sketch};
    for datum in ["present", "absent", "contradictory", "off-plane"] {
        let mut source = json!({});
        if datum != "absent" {
            source["plane"] = json!({
                "origin":{"x":0.04,"y":0.07,"z":if datum=="off-plane" {0.006} else {0.005}},
                "normal":{"x":0.0,"y":0.0,"z":1.0},
                "x":if datum=="contradictory" {json!({"x":0.0,"y":0.0,"z":1.0})} else {json!({"x":0.0,"y":1.0,"z":0.0})}});
        }
        let support = json!({"origin":{"x":0.,"y":0.,"z":5.},
            "normal":{"x":0.,"y":0.,"z":1.}});
        let admitted = super::sketch::attachment_frame(&source, &support, None);
        let (mut sketch, entities) = square_sketch(1, 1);
        if datum == "present" {
            let frame = admitted.unwrap();
            assert_eq!(frame["origin"], topology::point([40.0, 70.0, 5.0]));
            sketch["plane"]["resolved"] = json!({"origin":frame["origin"],
                "x_axis":frame["u_axis"],"y_axis":{"x":-1.,"y":0.,"z":0.},
                "z_axis":frame["normal"]});
        } else {
            // Keep the named source refusal on its admission boundary. Core
            // receives an opaque source operation, not contradictory axes.
            assert!(admitted.unwrap_err().contains("attachment"), "{datum}");
        }
        let (operation, sketches) = if datum == "present" {
            (
                json!({"kind":"sketch","value":sketch_id(1)}),
                vec![(sketch, entities)],
            )
        } else {
            (native("onshape:Sketch"), vec![])
        };
        let ir = design_only(
            vec![feature(1, "Attached sketch", operation)],
            sketches,
            None,
        );
        let mut report = Report::default();
        let (wire, _) = crate::design_history::project(&ir, &mut report).unwrap();
        assert_eq!(
            wire["features"][0]["definition"]["value"]["kind"],
            if datum == "present" {
                "sketch"
            } else {
                "native"
            },
            "{datum}"
        );
        if datum == "present" {
            assert_eq!(
                wire["sketches"][0]["placement"]["frame"]["origin"],
                topology::point([40.0, 70.0, 5.0])
            );
            assert_eq!(
                wire["sketches"][0]["placement"]["frame"]["u_axis"],
                topology::point([0., 1., 0.])
            );
            assert!(!report
                .losses()
                .iter()
                .any(|l| l.code.as_deref() == Some(crate::design_history::CODE_FEATURE)));
        } else {
            assert!(
                report
                    .losses()
                    .iter()
                    .any(|l| l.code.as_deref() == Some(crate::design_history::CODE_FEATURE)),
                "{datum}"
            );
        }
        // Both accepted geometry and source-native fallback survive serialization.
        crate::ir_wire::from_value(crate::ir_wire::to_value(&ir).unwrap()).unwrap();
    }
}

fn stored_thin_bundle(
    reverse: bool,
    flip: bool,
    operation: &str,
    missing: Option<&str>,
) -> Vec<u8> {
    let bytes = super::review::edit(FIXTURE, |path, response| {
        if path.ends_with("features.json") {
            response["features"].as_array_mut().unwrap().truncate(2);
            let sketch = response["features"][0]["featureId"]
                .as_str()
                .unwrap()
                .to_owned();
            let entity = response["features"][0]["entities"][0]["entityId"]
                .as_str()
                .unwrap()
                .to_owned();
            response["features"][0]["constraints"] = json!([]);
            if reverse {
                let geometry = &mut response["features"][0]["entities"][0]["geometry"];
                geometry["pntX"] = json!(0.02);
                geometry["dirX"] = json!(-1.0);
            }
            let query = json!({"entityType":"EDGE","historyType":"CREATION","queryType":"SKETCH_ENTITY","operationId":[format!("{sketch}.wireOp")],"sketchEntityId":entity});
            let encoded = serde_json::to_string(&format!("%{}", compact(&query))).unwrap();
            let source = &mut response["features"][1];
            source["parameters"] = json!([
                {"parameterId":"bodyType","value":"THIN"},
                {"parameterId":"domain","value":"MODEL"},
                {"parameterId":"operationType","value":operation},
                {"parameterId":"wallShape","queries":[{"queryString":format!("query=qCompressed(1.0,{encoded},id);")}]},
                {"parameterId":"endBound","value":"BLIND"},
                {"parameterId":"depth","expression":"2 mm"},
                {"parameterId":"midplane","value":false},
                {"parameterId":"flipWall","value":flip},
                {"parameterId":"oppositeDirection","value":reverse},
                {"parameterId":"thickness1","expression":"1 mm"},
                {"parameterId":"thickness2","expression":"0 mm"}
            ]);
            if operation != "NEW" {
                source["parameters"].as_array_mut().unwrap().push(
                    json!({"parameterId":"booleanScope","queries":[{"deterministicIds":["body"]}]}),
                );
            }
            if let Some(missing) = missing {
                source["parameters"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|p| p["parameterId"] != missing);
            }
        }
        if path.ends_with("bodydetails/1.json") && operation != "NEW" {
            response["bodies"] = json!([{"id":"body","faces":[],"edges":[],"vertices":[]}]);
        }
    });
    super::review::members(&bytes, |members| {
        let path = "partstudios/studio/features.json";
        let mut features: Value = serde_json::from_slice(&members[path]).unwrap();
        let native = features["features"][0]["featureId"].clone();
        let producer = json!({"featureType":"extrude","featureId":"stored-producer","parameters":[
            {"parameterId":"bodyType","value":"SOLID"},{"parameterId":"operationType","value":"NEW"},
            {"parameterId":"entities","queries":[{"btType":"BTMIndividualSketchRegionQuery-140","featureId":native}]},
            {"parameterId":"endBound","value":"BLIND"},{"parameterId":"depth","expression":"2 mm"}]});
        features["features"]
            .as_array_mut()
            .unwrap()
            .insert(1, producer);
        members.insert(path.into(), serde_json::to_vec(&features).unwrap());
        members.insert(
            "partstudios/studio/bodydetails/index.json".into(),
            b"[0,1,2]".to_vec(),
        );
        members.insert(
            "partstudios/studio/bodydetails/1.json".into(),
            br#"{"bodies":[]}"#.to_vec(),
        );
        members.insert(
            "partstudios/studio/bodydetails/2.json".into(),
            br#"{"bodies":[{"id":"body","faces":[],"edges":[],"vertices":[]}]}"#.to_vec(),
        );
    })
}

#[test]
fn missing_thin_scope_side_thickness_or_direction_refuses_with_named_loss() {
    for missing in [
        "domain",
        "booleanScope",
        "flipWall",
        "oppositeDirection",
        "thickness1",
        "thickness2",
        "midplane",
    ] {
        let result = super::review::decode(&stored_thin_bundle(false, false, "ADD", Some(missing)));
        let wire = super::review::wire(&result);
        assert_eq!(
            wire["model"]["features"][2]["definition"]["value"]["kind"], "native",
            "{missing}"
        );
        super::review::assert_typed_native_fallback(&result, 2);
        assert!(
            result
                .report()
                .losses()
                .iter()
                .any(|l| l.code.as_deref() == Some("onshape/extrude.thin-not-supported")),
            "{missing}"
        );
        super::review::validate(result);
    }
    // With a second body in the rollback state, the Boolean scope says which body the wall
    // joins: a scope naming a body the state lacks keeps the named loss, and one naming the
    // wall's own target maps.
    let with_second_body = |scope: &'static str| {
        super::review::edit(
            &stored_thin_bundle(false, false, "ADD", None),
            move |path, response| {
                if path.ends_with("bodydetails/2.json") {
                    response["bodies"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"id":"another-body","faces":[],"edges":[],"vertices":[]}));
                }
                if path.ends_with("features.json") {
                    for feature in response["features"].as_array_mut().unwrap() {
                        for row in feature["parameters"].as_array_mut().into_iter().flatten() {
                            if row["parameterId"] == "booleanScope" {
                                row["queries"][0]["deterministicIds"] = json!([scope]);
                            }
                        }
                    }
                }
            },
        )
    };
    let thin_loss = |result: &super::review::ResultModel| {
        result
            .report()
            .losses()
            .iter()
            .any(|l| l.code.as_deref() == Some("onshape/extrude.thin-not-supported"))
    };
    let result = super::review::decode(&with_second_body("absent-body"));
    assert!(thin_loss(&result));
    super::review::validate(result);
    // The established public fallback refuses thin-wall conversion wholesale.
    // Check the codec's positive scope admission at its typed boundary.
    let result = super::review::decode_codec(&with_second_body("body"));
    assert_eq!(
        super::review::wire(&result)["model"]["features"][2]["definition"]["value"]["kind"],
        "extrude"
    );
    assert!(!thin_loss(&result));
    super::review::validate(result);
}

#[test]
fn exact_conic_intersections_map_closed_lenses_and_refuse_missing_intervals() {
    for elliptical in [false, true] {
        for missing in [false, true] {
            let bytes = changed(|response| {
                response["features"][0]["constraints"] = json!([]);
                let angle = if elliptical {
                    (1.0_f64 / 3.0).acos()
                } else {
                    std::f64::consts::PI / 3.0
                };
                let geometry = |x| {
                    if elliptical {
                        json!({"btType":"BTCurveGeometryEllipse-1189","xCenter":x,"yCenter":0.0,"radius":0.003,"minorRadius":0.002,"xDir":1.0,"yDir":0.0,"clockwise":false})
                    } else {
                        json!({"btType":"BTCurveGeometryCircle-115","xCenter":x,"yCenter":0.0,"radius":0.002,"xDir":1.0,"yDir":0.0,"clockwise":false})
                    }
                };
                response["features"][0]["entities"] = json!([
                    {"btType":"BTMSketchCurveSegment-155","entityId":"left","startParam":-angle,"endParam":angle,"geometry":geometry(-0.001)},
                    {"btType":"BTMSketchCurveSegment-155","entityId":"right","startParam":std::f64::consts::PI-angle,"endParam":std::f64::consts::PI+angle,"geometry":geometry(0.001)}]);
                if missing {
                    response["features"][0]["entities"][1]
                        .as_object_mut()
                        .unwrap()
                        .remove("endParam");
                }
                let mut query = query::resolved(selected(response)).unwrap();
                let edge = query["disambiguationData"][0]["entities"][0][0].clone();
                let edges: Vec<_> = ["left", "right"]
                    .into_iter()
                    .map(|name| {
                        let mut edge = edge.clone();
                        edge["derivedFrom"]["sketchEntityId"] = json!(name);
                        json!([edge, 1])
                    })
                    .collect();
                query["disambiguationData"][0]["entities"] = json!(edges);
                replace_query(selected(response), &query);
            });
            let result = super::review::decode(&bytes);
            let wire = super::review::wire(&result);
            // The design layer states an elliptical region as an unresolved extrude.
            assert_eq!(
                wire["model"]["features"][1]["definition"]["value"]["kind"],
                if missing || elliptical {
                    "native"
                } else {
                    "extrude"
                },
                "ellipse={elliptical}, missing={missing}: {:?}",
                result.report().losses()
            );
            if elliptical && !missing {
                assert!(
                    result.report().losses().iter().any(|l| l.code.as_deref()
                        == Some("onshape/history.design-operation-unresolved")),
                    "{:?}",
                    result.report().losses()
                );
            }
            if missing {
                assert!(result
                    .report()
                    .losses()
                    .iter()
                    .any(|l| l.code.as_deref() == Some("onshape/history.not-supported")));
            }
            super::review::validate(result);
        }
    }
}

#[test]
fn stored_tangency_resolves_adjacent_roundoff_contacts_and_missing_or_conflicting_data_refuses() {
    for datum in ["present", "absent", "contradictory"] {
        let bytes = changed(|response| {
            let top = if datum == "contradictory" {
                0.0011
            } else {
                0.001 + 8e-18
            };
            response["features"][0]["entities"] = json!([
                {"btType":"BTMSketchCurveSegment-155","entityId":"right","startParam":-std::f64::consts::FRAC_PI_2,"endParam":std::f64::consts::FRAC_PI_2,"geometry":{"btType":"BTCurveGeometryCircle-115","xCenter":0.001,"yCenter":0.0,"radius":0.001,"xDir":1.0,"yDir":0.0}},
                {"btType":"BTMSketchCurveSegment-155","entityId":"top","startParam":0.0,"endParam":0.002,"geometry":{"btType":"BTCurveGeometryLine-117","pntX":0.001,"pntY":top,"dirX":-1.0,"dirY":0.0}},
                {"btType":"BTMSketchCurveSegment-155","entityId":"left","startParam":std::f64::consts::FRAC_PI_2,"endParam":3.0*std::f64::consts::FRAC_PI_2,"geometry":{"btType":"BTCurveGeometryCircle-115","xCenter":-0.001,"yCenter":0.0,"radius":0.001,"xDir":1.0,"yDir":0.0}},
                {"btType":"BTMSketchCurveSegment-155","entityId":"bottom","startParam":0.0,"endParam":0.002,"geometry":{"btType":"BTCurveGeometryLine-117","pntX":-0.001,"pntY":-0.001,"dirX":1.0,"dirY":0.0}}
            ]);
            response["features"][0]["constraints"] = if datum == "absent" {
                json!([])
            } else {
                json!([("right","top"),("right","bottom"),("left","top"),("left","bottom")].into_iter().enumerate().map(|(i,(a,b))| json!({"entityId":format!("tangent-{i}"),"constraintType":"TANGENT","parameters":[{"parameterId":"localFirst","value":a},{"parameterId":"localSecond","value":b}]})).collect::<Vec<_>>())
            };
            let mut query = query::resolved(selected(response)).unwrap();
            let template = query["disambiguationData"][0]["entities"][0][0].clone();
            query["disambiguationData"][0]["entities"] = json!(["right", "top", "left", "bottom"]
                .into_iter()
                .map(|name| {
                    let mut edge = template.clone();
                    edge["derivedFrom"]["sketchEntityId"] = json!(name);
                    json!([edge, 1])
                })
                .collect::<Vec<_>>());
            replace_query(selected(response), &query);
        });
        let result = super::review::decode(&bytes);
        assert_eq!(
            super::review::wire(&result)["model"]["features"][1]["definition"]["value"]["kind"],
            if datum == "present" {
                "extrude"
            } else {
                "native"
            },
            "{datum}: {:?}",
            result.report().losses()
        );
        if datum != "present" {
            assert!(result
                .report()
                .losses()
                .iter()
                .any(|l| l.code.as_deref() == Some("onshape/history.not-supported")));
        }
        super::review::validate(result);
    }
}

fn sketch_information_bundle(case: &str, cap: bool, tilted: bool) -> Vec<u8> {
    let normal = if tilted {
        [0.6, 0.0, 0.8]
    } else {
        [0.0, 0.0, 1.0]
    };
    let bytes = face_sketch_bundle(normal, true);
    super::review::members(&bytes, |members| {
        let path = "partstudios/studio/sketches.json";
        let origin = if tilted {
            [0.034, 0.07, -0.013]
        } else {
            [0.04, 0.07, 0.005]
        };
        let y = topology::cross(normal, [0.0, 1.0, 0.0]);
        let mut matrix = json!([
            0.0, y[0], normal[0], origin[0], 1.0, y[1], normal[1], origin[1], 0.0, y[2], normal[2],
            origin[2], 0.0, 0.0, 0.0, 1.0
        ]);
        match case {
            "off-plane" => matrix[11] = json!(0.05),
            "nonorthogonal" => matrix[0] = json!(0.5),
            "reversed-y" => {
                for i in [1, 5, 9] {
                    matrix[i] = json!(-matrix[i].as_f64().unwrap());
                }
            }
            "scaled" => matrix[4] = json!(2.0),
            "projective" => matrix[12] = json!(0.1),
            "short" => {
                matrix.as_array_mut().unwrap().pop();
            }
            "null" => matrix[3] = Value::Null,
            "string" => matrix[3] = json!("0.04"),
            "overflow" => matrix[3] = json!(1e308),
            _ => {}
        }
        let row = json!({"featureId":"side-sketch","sketchMatrix":matrix});
        let mut response = json!({"sourceMicroversion":"synthetic-microversion","sketches":[row]});
        match case {
            "wrong-id" => response["sketches"][0]["featureId"] = json!("another-sketch"),
            "duplicate" => response["sketches"].as_array_mut().unwrap().push(row),
            "missing-matrix" => {
                response["sketches"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("sketchMatrix");
            }
            "wrong-microversion" => response["sourceMicroversion"] = json!("another-microversion"),
            _ => {}
        }
        if case != "absent" {
            members.insert(path.into(), serde_json::to_vec(&response).unwrap());
            let mut manifest: Value = serde_json::from_slice(&members["manifest.json"]).unwrap();
            manifest["elements"][0]["files"]["sketches"] = json!(path);
            members.insert(
                "manifest.json".into(),
                serde_json::to_vec(&manifest).unwrap(),
            );
        }
        if cap {
            let feature_path = "partstudios/studio/features.json";
            let mut features: Value = serde_json::from_slice(&members[feature_path]).unwrap();
            let producer = features["features"][1]["featureId"]
                .as_str()
                .unwrap()
                .to_owned();
            let query = &mut features["features"][2]["parameters"][0]["queries"][0];
            replace_query(
                query,
                &json!({"entityType":"FACE","historyType":"CREATION",
                "queryType":"CAP_FACE","operationId":[format!("{producer}.opExtrude")],"isStart":false}),
            );
            members.insert(feature_path.into(), serde_json::to_vec(&features).unwrap());
        }
    })
}

#[test]
fn sketch_information_places_face_and_cap_sketches_from_stored_axes_only() {
    for cap in [false, true] {
        for tilted in [false, true] {
            let result = super::review::decode(&sketch_information_bundle("present", cap, tilted));
            let wire = super::review::wire(&result);
            assert_eq!(
                wire["model"]["features"][2]["definition"]["value"]["kind"],
                "sketch",
                "cap={cap}, tilted={tilted}: {:?}",
                result.report().losses()
            );
            let frame = &wire["model"]["sketches"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["placement"]["frame"];
            assert_eq!(frame["u_axis"], topology::point([0.0, 1.0, 0.0]));
            let expected = if tilted {
                [34.0, 70.0, -13.0]
            } else {
                [40.0, 70.0, 5.0]
            };
            for (axis, value) in ["x", "y", "z"].into_iter().zip(expected) {
                assert!((frame["origin"][axis].as_f64().unwrap() - value).abs() < 1e-12);
            }
            super::review::validate(result);
        }
    }
}

#[test]
fn sketch_information_missing_ambiguous_or_malformed_frames_keep_named_loss_and_step() {
    for case in [
        "absent",
        "wrong-id",
        "duplicate",
        "missing-matrix",
        "off-plane",
        "nonorthogonal",
        "reversed-y",
        "scaled",
        "projective",
        "short",
        "null",
        "string",
        "overflow",
    ] {
        let result = super::review::decode(&sketch_information_bundle(case, false, false));
        let wire = super::review::wire(&result);
        assert_eq!(
            wire["model"]["features"][2]["definition"]["value"]["kind"], "native",
            "{case}"
        );
        assert!(
            result
                .report()
                .losses()
                .iter()
                .any(
                    |loss| loss.code.as_deref() == Some("onshape/history.not-supported")
                        && loss.detail.contains("kept the final STEP geometry")
                ),
            "{case}"
        );
        super::review::validate(result);
    }
}

// Optional-member admission is separate from typed geometry projection. A refused
// sketch-information member must not remove independent history or the STEP export.
fn assert_sketch_information_refusal(bytes: &[u8], reason: &str) {
    use cadmpeg_core::decode::{DecodeArena, DecodeContext};
    let arena = DecodeArena::new();
    let policy = crate::decode::policy();
    let (ctx, _) = DecodeContext::from_root_bytes(bytes, &arena, &policy).unwrap();
    let mut bundle = archive::Bundle::open(&ctx, bytes).unwrap();
    let mid = bundle.json("manifest.json").unwrap()["document"]["microversion"]
        .as_str()
        .unwrap()
        .to_owned();
    bundle.validate_microversions(&mid);
    bundle.admit_topology(&ctx).unwrap();
    bundle.admit_records();
    let mut report = Report::default();
    bundle.report_losses(&mut report);
    let path = "partstudios/studio/sketches.json";
    assert!(bundle.json(path).is_err());
    assert!(bundle.bytes(path).is_ok());
    assert!(bundle.json("partstudios/studio/features.json").is_ok());
    assert!(report.losses().iter().any(|loss| loss.code.as_deref()
        == Some("onshape/member.not-supported")
        && loss.subject == path
        && loss.detail.contains(reason)));
    let result = crate::read_bytes(
        Format::Step,
        std::path::Path::new("synthetic.step"),
        bundle.bytes("partstudios/studio/export.step").unwrap(),
        &mut report,
    );
    assert!(result.is_ok(), "{:?}", report.losses());
    let model = result.unwrap();
    assert!(!model.ir.geometry.bodies.is_empty());
    let typed = crate::ir_wire::from_value(serde_json::to_value(&model.ir).unwrap()).unwrap();
    assert_eq!(typed.geometry, model.ir.geometry);
    let validation = cadmpeg_ir::validate_neutral(&typed).unwrap();
    assert!(
        validation.is_ok(),
        "{}",
        crate::design_history::tests::validation_failure_summary(&validation)
    );
}

#[test]
fn sketch_information_microversion_must_match_the_bundle() {
    assert_sketch_information_refusal(
        &sketch_information_bundle("wrong-microversion", false, false),
        "microversion",
    );
}

#[test]
fn sketch_information_row_count_is_bounded() {
    let bytes = super::review::members(
        &sketch_information_bundle("present", false, false),
        |members| {
            members.insert(
                "partstudios/studio/sketches.json".into(),
                serde_json::to_vec(&json!({"sketches":vec![json!({}); ROWS + 1]})).unwrap(),
            );
        },
    );
    assert_sketch_information_refusal(&bytes, "row limit");
}

// Source assets are part of the design reader's output. A changed source member
// must differ byte-for-byte even when all projected geometry and history agree.
fn take_source_asset(model: &mut Value, name: &str) -> Value {
    let assets = model["assets"].as_array_mut().unwrap();
    assert_eq!(
        assets.iter().filter(|asset| asset["name"] == name).count(),
        1
    );
    let index = assets
        .iter()
        .position(|asset| asset["name"] == name)
        .unwrap();
    assets.remove(index)
}

fn assert_embedded_source(asset: &Value, bundle: &[u8], name: &str) {
    use base64::Engine;
    let mut archive = zip::ZipArchive::new(Cursor::new(bundle)).unwrap();
    let mut bytes = Vec::new();
    archive
        .by_name(name)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(asset["content"]["kind"], "embedded");
    let retained = base64::engine::general_purpose::STANDARD
        .decode(asset["content"]["data"].as_str().unwrap())
        .unwrap();
    assert_eq!(retained, bytes);
}

#[test]
fn optional_sketch_information_preserves_existing_default_plane_output() {
    let baseline = super::review::decode(FIXTURE);
    let bytes = super::review::members(FIXTURE, |members| {
        let response: Value =
            serde_json::from_slice(&members["partstudios/studio/features.json"]).unwrap();
        let native = response["features"][0]["featureId"].clone();
        members.insert(
            "partstudios/studio/sketches.json".into(),
            serde_json::to_vec(&json!({
            "sketches":[{"featureId":native,"sketchMatrix":[
                1.0,0.0,0.0,0.0, 0.0,1.0,0.0,0.0,
                0.0,0.0,1.0,0.0, 0.0,0.0,0.0,1.0]}]}))
            .unwrap(),
        );
    });
    let updated = super::review::decode(&bytes);
    let baseline_wire = super::review::wire(&baseline);
    let mut updated_wire = super::review::wire(&updated);
    let name = "partstudios/studio/sketches.json";
    assert!(baseline_wire["model"]["assets"]
        .as_array()
        .unwrap()
        .iter()
        .all(|asset| asset["name"] != name));
    let added = take_source_asset(&mut updated_wire["model"], name);
    assert_embedded_source(&added, &bytes, name);
    assert_eq!(
        added["id"],
        "onshape:document:asset#partstudios/studio/sketches.json"
    );
    assert_eq!(added["media_type"], "application/json");
    assert_eq!(baseline_wire, updated_wire);
    super::review::validate(baseline);
    super::review::validate(updated);
}

/// The fixture with its manifest's `schema` replaced by `schema`.
fn with_schema(schema: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(FIXTURE)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..archive.len() {
        let mut member = archive.by_index(i).unwrap();
        let name = member.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        member.read_to_end(&mut bytes).unwrap();
        if name == "manifest.json" {
            let mut manifest: Value = serde_json::from_slice(&bytes).unwrap();
            manifest["schema"] = json!(schema);
            bytes = serde_json::to_vec(&manifest).unwrap();
        }
        output
            .start_file(name.as_str(), zip::write::SimpleFileOptions::default())
            .unwrap();
        output.write_all(&bytes).unwrap();
    }
    output.finish().unwrap().into_inner()
}

#[test]
fn the_neutral_bundle_schema_opens_like_the_dutchman_spelling() {
    let old_bytes = with_schema("dutchman.onshape-bundle/1");
    let neutral_bytes = with_schema("onshape-bundle/1");
    let (mut old, _) = read(&old_bytes);
    let (mut neutral, _) = read(&neutral_bytes);
    let mut old_manifest = take_source_asset(&mut old, "manifest.json");
    let mut neutral_manifest = take_source_asset(&mut neutral, "manifest.json");
    assert_embedded_source(&old_manifest, &old_bytes, "manifest.json");
    assert_embedded_source(&neutral_manifest, &neutral_bytes, "manifest.json");
    // Only the manifest's schema spelling changes; retained asset metadata must agree.
    old_manifest["content"]["data"] = Value::Null;
    neutral_manifest["content"]["data"] = Value::Null;
    assert_eq!(old_manifest, neutral_manifest);
    assert_eq!(old, neutral);
}

#[test]
fn an_unknown_bundle_schema_is_still_refused() {
    for schema in ["onshape-bundle/2", "dutchman.onshape-bundle/2", "other/1"] {
        let mut report = Report::default();
        let error = crate::read_bytes(
            Format::OnshapeBundle,
            std::path::Path::new("synthetic.onshape-bundle"),
            &with_schema(schema),
            &mut report,
        )
        .err()
        .unwrap();
        assert!(
            error.to_string().contains("schema is not supported"),
            "{schema}"
        );
    }
}
