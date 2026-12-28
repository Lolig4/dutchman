//! Whole conversions of a synthetic Fusion design that stops part way, against the bodies it
//! stores after each step. The design is built in code over cadmpeg's 10 mm example cube.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use dutchman_core::{FeatureStatus, Format, Model, Report, Writer};
use dutchman_solidcraft::{SolidCraftEvaluator, SolidCraftWriter, Verification};
use serde_json::{json, Value};
use zip::ZipArchive;

const SCOPE: &str = "test:design:product-definition#1";

fn feature_id(n: usize) -> String {
    format!("test:design:feature#{n}")
}

/// `geometry` with ids of its own, moved by `x` along X.
fn moved(geometry: &Value, space: &str, x: f64) -> Value {
    fn shift(value: &mut Value, x: f64) {
        match value {
            Value::Object(fields) => {
                for (key, child) in fields {
                    let point = matches!(key.as_str(), "position" | "origin" | "center");
                    if let Some(at) = child.get_mut("x").filter(|_| point) {
                        *at = json!(at.as_f64().unwrap() + x);
                    } else {
                        shift(child, x);
                    }
                }
            }
            Value::Array(rows) => rows.iter_mut().for_each(|row| shift(row, x)),
            _ => {}
        }
    }
    let text = geometry.to_string().replace("synthetic:cube:", space);
    let mut geometry: Value = serde_json::from_str(&text).unwrap();
    shift(&mut geometry, x);
    geometry
}

fn extrude(n: usize) -> Value {
    json!({"kind": "extrude", "value": {
        "profile": {"at": {"kind": "input"}, "picks": {"kind": "named", "value": [
            {"target": {"kind": "sketch", "value": format!("test:design:sketch#{n}")}}]}},
        "direction": {"kind": "profile_normal"}, "origin": {"kind": "profile_plane"},
        "span": {"kind": "between", "start": {"kind": "at_origin"},
            "end": {"kind": "amount", "value": {"kind": "literal", "value": 10.0}}},
        "output": {"body": {"kind": "solid"}, "boolean": {"kind": "new_body"}},
        "native_options": {}, "source_settings": {}}})
}

/// A cube at the origin, a second one whose sketch puts it at x = 50 mm, and a step Dutchman
/// doesn't map. The design stores the second cube at `stored`.
fn design(stored: f64, states: &[usize]) -> Model {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dutchman-core/tests/fixtures/generated_unit_cube.f3d");
    let mut model =
        dutchman_core::read(Format::FusionArchive, &path, &mut Report::default()).unwrap();
    let cube = cadmpeg_ir::examples::unit_cube().unwrap();
    let mut wire = dutchman_core::ir_wire::to_value(&cube).unwrap();
    let first = wire["geometry"].clone();
    let second = moved(&first, "synthetic:second:", stored);
    let mut both = first.clone();
    let mut nothing = first.clone();
    for (arena, rows) in both.as_object_mut().unwrap() {
        let more = second[arena].as_array().unwrap().iter().cloned();
        rows.as_array_mut().unwrap().extend(more);
        nothing[arena] = json!([]);
    }
    wire["geometry"] = both;
    let bodies = json!(["synthetic:cube:body#0", "synthetic:second:body#0"]);
    let definitions = wire["model"]["product_definitions"].as_array_mut().unwrap();
    for definition in definitions.iter_mut() {
        definition["bodies"] = json!([]);
    }
    definitions.push(
        json!({"id": SCOPE, "storage": {"kind": "embedded"}, "bom_properties": {},
        "bodies": bodies, "occurrences": [], "instance_bodies": []}),
    );
    let at =
        |n: usize| json!({"kind": "after", "value": {"kind": "feature", "value": feature_id(n)}});
    let state = |n: usize, records: &Value, base: Value| {
        json!({"id": format!("test:design:evaluation#{n}"), "scope": SCOPE, "status": "current",
            "of": {"kind": "state", "value": at(n)},
            "content": {"base": base, "delta": {"records": records, "removed": [], "names": [],
                "owners": {}, "members": {}, "instance_bodies": [], "poses": []}}})
    };
    let feature = |n: usize, name: &str, operation: Value| json!({"id": feature_id(n), "name": name, "definition": {"operation": operation}});
    let members: Vec<Value> = (1..4)
        .map(|n| json!({"kind": "feature", "value": feature_id(n)}))
        .collect();
    let xyz = |x: f64, y: f64, z: f64| json!({"x": x, "y": y, "z": z});
    let mut sketches = Vec::new();
    let mut entities = Vec::new();
    for (n, x) in [(1, 0.0), (2, 50.0)] {
        let id = format!("test:design:sketch#{n}");
        sketches.push(
            json!({"id": id, "owner": feature_id(n), "name": format!("Sketch {n}"),
            "plane": {"kind": "placed", "inputs": [], "after": [], "resolved_in": {},
                "resolved": {"origin": xyz(0.0, 0.0, 0.0), "x_axis": xyz(1.0, 0.0, 0.0),
                    "y_axis": xyz(0.0, 1.0, 0.0), "z_axis": xyz(0.0, 0.0, 1.0)}},
            "solve": {"status": "current"}, "loops": [], "native_options": {},
            "source_settings": {}}),
        );
        let corners = [[x, 0.0], [x + 10.0, 0.0], [x + 10.0, 10.0], [x, 10.0]];
        for k in 0..4 {
            let (a, b) = (corners[k], corners[(k + 1) % 4]);
            entities.push(
                json!({"id": format!("test:design:sketch-entity#{n}{k}"), "sketch": id,
                "definition": {"kind": "free", "value": {"kind": "line", "value": {
                    "start": {"u": a[0], "v": a[1]}, "end": {"u": b[0], "v": b[1]}}}},
                "roles": [], "native_options": {}, "source_settings": {}}),
            );
        }
    }
    let design = &mut wire["design"];
    design["scopes"] = json!([{"definition": SCOPE, "roots": ["test:design:timeline#1"],
        "active_arrangements": [], "occurrences": {}, "unproduced": [],
        "current": [{"at": at(3), "bodies": bodies, "poses": [], "status": "current"}]}]);
    design["containers"] = json!([{"kind": "ordered", "value": {"id": "test:design:timeline#1",
        "kind": "timeline", "members": members, "folders": [], "rollback": {"kind": "end"}}}]);
    design["features"] = json!([
        feature(1, "First", extrude(1)),
        feature(2, "Second", extrude(2)),
        feature(
            3,
            "Unmapped",
            json!({"kind": "native", "value": {"kind": "f3d:Align",
            "native_options": {}, "source_settings": {}}})
        ),
    ]);
    design["sketches"] = json!(sketches);
    design["sketch_entities"] = json!(entities);
    design["evaluations"] = [
        (1, state(1, &first, json!({"kind": "empty"}))),
        (
            2,
            state(2, &nothing, json!({"kind": "current", "value": at(3)})),
        ),
    ]
    .into_iter()
    .filter(|(n, _)| states.contains(n))
    .map(|(_, state)| state)
    .collect();
    let source = model.ir.source.clone();
    model.ir = dutchman_core::ir_wire::from_value(wire).unwrap();
    model.ir.source = source;
    model
}

/// Answers as SolidCraft does for [`design`]: the extrudes build cubes where their sketches are,
/// and a design without a live extrude holds the source's own bodies.
#[derive(Debug)]
struct Cubes {
    stored: f64,
}

impl SolidCraftEvaluator for Cubes {
    fn evaluate(&self, design: &[u8], _: Duration, _: &str) -> Result<Value, String> {
        let mut archive = ZipArchive::new(Cursor::new(design)).unwrap();
        let document: Value =
            serde_json::from_reader(archive.by_name("document.json").unwrap()).unwrap();
        let live = document["features"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|feature| feature["type"] == "extrude" && feature["suppressed"] != true)
            .count();
        let places = match live {
            0 => vec![0.0, self.stored],
            1 => vec![0.0],
            _ => vec![0.0, 50.0],
        };
        let bodies: Vec<Value> = places
            .iter()
            .map(|x| {
                json!({"name": format!("Cube at {x}"), "volume_mm3": 1000.0, "area_mm2": 600.0,
                    "faces": 6, "face_types": {"plane": 6}, "closed": true,
                    "center_of_mass": [x + 5.0, 5.0, 5.0],
                    "bbox": {"min": [x, 0.0, 0.0], "max": [x + 10.0, 10.0, 10.0]}})
            })
            .collect();
        Ok(json!({"bodies": bodies, "timeline": [], "total": {"faces": 6 * places.len()}}))
    }

    fn run(&self, _: &[u8], _: &[Value], _: Duration, _: &str) -> Result<Vec<Value>, String> {
        Err("scripted host without commands".to_owned())
    }
}

/// The names of the kept features that build a body, and why the second one stopped, if it did.
fn converted(stored: f64, writer: &SolidCraftWriter) -> (Vec<String>, Option<String>) {
    let mut report = Report::default();
    writer
        .write(&design(stored, &[1, 2]), &mut Vec::new(), &mut report)
        .unwrap();
    let outcome = report.outcome().unwrap();
    let named = |name: &str| {
        let mut features = outcome.features.iter();
        features
            .find(|feature| feature.name.as_deref() == Some(name))
            .unwrap()
    };
    let kept = ["First", "Second", "Unmapped"]
        .into_iter()
        .filter(|name| named(name).status == FeatureStatus::Mapped)
        .map(str::to_owned)
        .collect();
    let second = named("Second");
    let why = (second.status == FeatureStatus::Blocked).then(|| second.reason.clone().unwrap());
    (kept, why)
}

fn assert_displaced_step_stops(writer: impl Fn(f64) -> SolidCraftWriter) {
    // The source has the second cube where its sketch puts it: both steps stay.
    let (kept, why) = converted(50.0, &writer(50.0));
    assert_eq!((kept, why), (vec!["First".into(), "Second".into()], None));
    // The source has it 50 mm further on: the history stops before that step.
    let (kept, why) = converted(100.0, &writer(100.0));
    let why = why.unwrap();
    assert_eq!(kept, ["First"], "{why}");
    assert!(
        why.contains("body differs from the source after this feature")
            && why.contains("sits 50.0 mm from where the source has it"),
        "{why}"
    );
}

#[test]
fn only_a_step_that_was_compared_loses_its_unchecked_mark() {
    let _integration_test = crate::parallel_test();
    for (states, marked) in [
        (&[1, 2][..], &[][..]),
        (&[1], &["Second"]),
        (&[2], &["First"]),
        (&[], &["First", "Second"]),
    ] {
        let mut report = Report::default();
        SolidCraftWriter::new()
            .evaluator(Arc::new(Cubes { stored: 50.0 }))
            .write(&design(50.0, states), &mut Vec::new(), &mut report)
            .unwrap();
        let unchecked: Vec<&str> = report
            .outcome()
            .unwrap()
            .features
            .iter()
            .filter(|feature| feature.body_unchecked)
            .filter_map(|feature| feature.name.as_deref())
            .collect();
        assert_eq!(unchecked, marked, "states after {states:?}");
    }
}

#[test]
fn a_step_whose_body_is_displaced_stops_the_history() {
    let _integration_test = crate::parallel_test();
    assert_displaced_step_stops(|stored| {
        SolidCraftWriter::new().evaluator(Arc::new(Cubes { stored }))
    });
}

#[test]
fn solidcraft_finds_a_step_whose_body_is_displaced() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = std::env::var_os("SOLIDCRAFT_CLI") else {
        eprintln!("skipped: set SOLIDCRAFT_CLI to replay the design in SolidCraft");
        return;
    };
    assert_displaced_step_stops(|_| {
        SolidCraftWriter::new().verification(Verification::With(cli.clone().into()))
    });
}
