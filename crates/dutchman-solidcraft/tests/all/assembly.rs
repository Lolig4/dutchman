//! An assembly written as SolidCraft components and occurrences: the synthetic Inventor cube
//! placed twice.
//!
//! The SolidCraft check runs when `SOLIDCRAFT_CLI` names a SolidCraft CLI.
// Tests run their programs directly.
#![allow(clippy::disallowed_methods)]
// Test helpers outside `#[test]` functions are not covered by clippy.toml's test allowances.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use crate::common;

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use dutchman_core::{read, Assembly, Format, Model, Placement, Report, Writer};
use dutchman_solidcraft::{SolidCraftWriter, Verification, CLI_ENV};
use serde_json::{json, Value};
use zip::ZipArchive;

fn placed_twice() -> Model {
    let part = read(
        Format::InventorPart,
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dutchman-core/tests/fixtures/synthetic_cube.ipt"),
        &mut Report::default(),
    )
    .unwrap();
    let at = |x: f64| {
        [
            [1.0, 0.0, 0.0, x],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ]
    };
    Model {
        name: "pair".to_owned(),
        source_file: Some("pair.iam".to_owned()),
        source_step: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: None,
        assembly: Some(Assembly {
            own_part: None,
            joints: Vec::new(),
            links: Vec::new(),
            left_out: Vec::new(),
            held: Vec::new(),
            joint_notes: Vec::new(),
            stored_placements: Vec::new(),
            identities: Vec::new(),
            definitions: Vec::new(),
            parts: vec![part.clone()],
            placements: vec![
                Placement {
                    unproven: false,
                    hidden: false,
                    name: None,
                    part: 0,
                    transform: at(0.0),
                },
                Placement {
                    unproven: false,
                    hidden: false,
                    name: Some("Moved".to_owned()),
                    part: 0,
                    transform: at(30.0),
                },
            ],
        }),
        ..part
    }
}

fn written(model: &Model) -> (Vec<u8>, Report) {
    let mut report = Report::default();
    let mut bytes = Vec::new();
    SolidCraftWriter::new()
        .verification(Verification::Off)
        .write(model, &mut bytes, &mut report)
        .unwrap();
    let doc = document(&bytes);
    for row in &report.outcome().unwrap().features {
        for id in &row.output.ids {
            assert!(
                doc["features"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|feature| feature["id"] == *id),
                "{row:?}"
            );
        }
    }
    (bytes, report)
}

fn document(bytes: &[u8]) -> Value {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    serde_json::from_reader(archive.by_name("document.json").unwrap()).unwrap()
}

#[test]
fn unproven_positions_survive_writing_without_counting_as_placed() {
    let _integration_test = crate::parallel_test();
    let mut model = placed_twice();
    let assembly = model.assembly.as_mut().unwrap();
    assembly.placements[0].unproven = true;
    assembly.placements[0].name = Some("Panel".into());
    let (bytes, report) = written(&model);
    let counts = report.completeness().unwrap();
    assert_eq!(counts.placed, 1);
    assert_eq!(counts.unplaced.get("Panel"), Some(&1));
    assert_eq!(counts.placements(), 2);
    assert!(matches!(
        report.outcome().unwrap().check,
        dutchman_core::Check::Partial(_)
    ));
    // The change reports the existing fallback; it does not change written geometry.
    assert_eq!(document(&bytes)["occurrences"].as_array().unwrap().len(), 2);
}

#[test]
fn folders_hold_each_top_designs_features_including_nested_parts() {
    let _integration_test = crate::parallel_test();
    let model = nested();
    let (bytes, report) = written(&model);
    let doc = document(&bytes);
    let groups = doc["timeline_groups"].as_array().unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["name"], doc["components"][0]["name"]);
    assert_eq!(groups[1]["name"], doc["components"][2]["name"]);
    assert_eq!(groups[0]["features"], serde_json::json!([3]));
    assert_eq!(groups[1]["features"], serde_json::json!([7]));
    assert!(groups.iter().all(|group| group["parent"].is_null()));
    assert_eq!(doc["next_id"], 13);
    assert_eq!(groups[0]["id"], 11);
    assert_eq!(groups[1]["id"], 12);
    let notes: Vec<_> = report
        .losses()
        .iter()
        .filter(|note| note.subject == "timeline folders")
        .collect();
    assert_eq!(notes.len(), 2);
    assert!(notes
        .iter()
        .all(|note| note.severity == dutchman_core::Severity::Info));
    assert_eq!(notes[0].detail, "\"pair\": 1 feature grouped");
    if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
        assert_eq!(evaluate(&cli, &bytes).len(), 5);
    }
}

#[test]
fn a_single_part_or_one_top_design_has_no_folders() {
    let _integration_test = crate::parallel_test();
    let model = placed_twice();
    let mut own = with_sketches();
    own.assembly.as_mut().unwrap().own_part = Some(0);
    for model in [
        &model,
        &model.assembly.as_ref().unwrap().parts[0],
        &with_components(true),
        &own,
    ] {
        let (bytes, report) = written(model);
        assert!(document(&bytes).get("timeline_groups").is_none());
        assert!(!report
            .losses()
            .iter()
            .any(|note| note.subject == "timeline folders"));
    }
}

#[test]
fn root_features_get_a_unique_folder_and_joints_stay_out() {
    let _integration_test = crate::parallel_test();
    let mut model = with_sketches();
    model.name = "Block".to_owned();
    let assembly = model.assembly.as_mut().unwrap();
    assembly.joints.push(dutchman_core::Joint {
        conflicting: false,
        as_built_group: false,
        a: vec![0],
        b: vec![1],
        frame_a: dutchman_core::placement::IDENTITY,
        frame_b: dutchman_core::placement::IDENTITY,
        suppressed: false,
        motion: dutchman_core::Motion::Rigid,
        flip: true,
    });
    let (bytes, _) = written(&model);
    let doc = document(&bytes);
    let groups = doc["timeline_groups"].as_array().unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["name"], "Block");
    assert_eq!(groups[1]["name"], "Block (2)");
    let grouped: Vec<_> = groups
        .iter()
        .flat_map(|g| g["features"].as_array().unwrap())
        .collect();
    let features: Vec<_> = doc["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| &f["id"])
        .collect();
    assert_eq!(grouped, features, "all features stay in timeline order");
    assert!(!grouped.contains(&&doc["assembly"]["joints"][0]["id"]));
    assert_eq!(groups[1]["features"], doc["visibility"]["hidden_sketches"]);
    if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
        assert_eq!(evaluate(&cli, &bytes).len(), 2);
    }
}

#[test]
fn each_parts_history_is_reported() {
    let _integration_test = crate::parallel_test();
    // The cube with a mapped sphere history beside the cube with none.
    let mut model = placed_twice();
    let assembly = model.assembly.as_mut().unwrap();
    let mut part = assembly.parts[0].clone();
    part.name = "Ball".to_owned();
    let mut wire = dutchman_core::ir_wire::to_value(&part.ir).unwrap();
    wire["model"]["features"] = serde_json::json!([{"id": "f3d:model:feature#1", "ordinal": 0, "name": "Ball", "suppressed": false, "outputs": [wire["geometry"]["bodies"][0]["id"]], "definition": {"kind": "operation", "value": {"kind": "sphere", "value": {"center": {"x": 5.0, "y": 5.0, "z": 5.0}, "radius": 5.0, "op": "new_body"}}}, "dependencies": [], "source_properties": {}, "source_content": []}]);
    part.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    assembly.parts.push(part);
    assembly.placements[1].part = 1;
    let (bytes, report) = written(&model);
    let row = &report.outcome().unwrap().features[0];
    assert_eq!(row.output.ids.len(), 1);
    let doc = document(&bytes);
    let saved = doc["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|feature| feature["id"] == row.output.ids[0])
        .unwrap();
    assert_eq!(saved["type"], "sphere");
    assert_eq!(saved["name"], "Ball");
    let parts = report.parts();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].name, "synthetic_cube");
    assert!(matches!(
        parts[0].check,
        dutchman_core::Check::NotApplicable(_)
    ));
    assert_eq!((parts[0].mapped, parts[0].total), (0, 0));
    assert_eq!(parts[1].name, "Ball");
    assert!(matches!(
        parts[1].check,
        dutchman_core::Check::Unverified(_)
    ));
    assert_eq!((parts[1].mapped, parts[1].total), (1, 1));
}

#[test]
fn folders_keep_mapped_history_and_its_suppressed_original() {
    let _integration_test = crate::parallel_test();
    let mut model = placed_twice();
    let assembly = model.assembly.as_mut().unwrap();
    let mut part = assembly.parts[0].clone();
    let mut wire = dutchman_core::ir_wire::to_value(&part.ir).unwrap();
    wire["model"]["features"] = serde_json::json!([{"id": "f3d:model:feature#1", "ordinal": 0, "name": "Ball", "suppressed": false, "outputs": [wire["geometry"]["bodies"][0]["id"]], "definition": {"kind": "operation", "value": {"kind": "sphere", "value": {"center": {"x": 5.0, "y": 5.0, "z": 5.0}, "radius": 5.0, "op": "new_body"}}}, "dependencies": [], "source_properties": {}, "source_content": []}]);
    part.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    assembly.parts.push(part);
    assembly.placements[1].part = 1;
    let (bytes, _) = written(&model);
    let doc = document(&bytes);
    let features = doc["features"].as_array().unwrap();
    assert_eq!(features.len(), 3);
    assert_eq!(features[0]["type"], "import");
    assert_eq!(features[1]["type"], "sphere");
    assert_eq!(features[1]["name"], "Ball");
    assert_eq!(features[2]["name"], "Original geometry (imported)");
    assert_eq!(features[2]["suppressed"], true);
    assert_eq!(doc["timeline_groups"][0]["name"], "synthetic_cube");
    assert_eq!(doc["timeline_groups"][1]["name"], "synthetic_cube (2)");
    assert_eq!(
        doc["timeline_groups"][1]["features"],
        serde_json::json!([features[1]["id"], features[2]["id"]])
    );
    if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
        assert_eq!(evaluate(&cli, &bytes).len(), 2);
    }
}

#[test]
fn an_assembly_parts_unverified_history_can_be_kept_hidden_beside_its_original() {
    let _integration_test = crate::parallel_test();
    let mut model = placed_twice();
    let assembly = model.assembly.as_mut().unwrap();
    let mut part = assembly.parts[0].clone();
    let mut wire = dutchman_core::ir_wire::to_value(&part.ir).unwrap();
    wire["model"]["features"] = serde_json::json!([{"id": "f3d:model:feature#1", "ordinal": 0, "name": "Ball", "suppressed": false, "outputs": [wire["geometry"]["bodies"][0]["id"]], "definition": {"kind": "operation", "value": {"kind": "sphere", "value": {"center": {"x": 5.0, "y": 5.0, "z": 5.0}, "radius": 5.0, "op": "new_body"}}}, "dependencies": [], "source_properties": {}, "source_content": []}]);
    part.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    assembly.parts.push(part);
    assembly.placements[1].part = 1;
    for target in [
        "0.29.0", "0.30.0", "0.40.0", "0.41.0", "0.42.0", "0.43.0", "0.44.0", "0.45.0", "0.46.0",
        "0.47.0", "0.48.0", "0.49.0", "0.50.0", "0.51.0", "0.53.0", "0.54.0", "0.55.0", "0.56.0",
        "0.57.0", "0.58.0", "0.59.0", "0.60.0", "0.61.0", "0.62.0", "0.63.0", "0.64.0", "0.65.0",
        "0.66.0", "0.67.0", "0.68.0", "0.69.0", "0.70.0", "0.71.0", "0.72.0", "0.73.0", "0.74.0",
    ] {
        let mut report = Report::default();
        let mut bytes = Vec::new();
        SolidCraftWriter::new()
            .target_version(Some(target.parse().unwrap()))
            .verification(Verification::Off)
            .hide_unverified_history(true)
            .write(&model, &mut bytes, &mut report)
            .unwrap();
        let doc = document(&bytes);
        let features = doc["features"].as_array().unwrap();
        // The original stays the part's visible model; the history is all there, hidden.
        let original = features
            .iter()
            .find(|f| f["type"] == "import" && f["component"] != features[0]["component"])
            .unwrap();
        assert_eq!(original["suppressed"], false);
        let ball = features.iter().find(|f| f["type"] == "sphere").unwrap();
        let history = doc["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == ball["component"])
            .unwrap();
        assert_eq!(history["name"], "Editable history (unverified)");
        assert_eq!(history["parent"], original["component"]);
        assert_eq!(
            history.get("history_hidden"),
            (target != "0.29.0").then_some(&json!(true))
        );
        assert!(doc["components"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["id"] != history["id"])
            .all(|c| c.get("history_hidden").is_none()));
        let occurrence = doc["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["component"] == history["id"])
            .unwrap();
        let hidden = doc["visibility"]["hidden_occurrences"].as_array().unwrap();
        assert!(hidden
            .iter()
            .any(|path| path.as_array().unwrap().last() == Some(&occurrence["id"])));
        assert!(report.losses().iter().any(|note| {
            note.detail
                .contains("unverified: verification turned off; kept hidden")
        }));
        // The hidden history's body-building features are written suppressed, so only the two
        // visible parts evaluate to bodies (an export holds one body per part).
        if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
            assert_eq!(evaluate(&cli, &bytes).len(), 2);
        }
    }
}

#[test]
fn root_bodies_and_sketches_share_a_folder_only_when_contiguous() {
    let _integration_test = crate::parallel_test();
    for own_first in [false, true] {
        let mut model = with_sketches();
        let assembly = model.assembly.as_mut().unwrap();
        let mut own = assembly.parts[0].clone();
        own.name = model.name.clone();
        let own_index = if own_first { 0 } else { 1 };
        assembly.parts.insert(own_index, own);
        assembly.own_part = Some(own_index);
        for placement in &mut assembly.placements {
            placement.part = 1 - own_index;
        }
        assembly.placements.push(Placement {
            unproven: false,
            hidden: false,
            name: None,
            part: own_index,
            transform: dutchman_core::placement::IDENTITY,
        });
        let (bytes, _) = written(&model);
        let doc = document(&bytes);
        let groups = doc["timeline_groups"].as_array().unwrap();
        assert_eq!(groups.len(), if own_first { 3 } else { 2 });
        if own_first {
            assert_eq!(groups[0]["name"], "blocks");
            assert_eq!(groups[2]["name"], "blocks (2)");
            assert_eq!(groups[0]["features"].as_array().unwrap().len(), 1);
            assert_eq!(groups[2]["features"], doc["visibility"]["hidden_sketches"]);
        } else {
            assert_eq!(groups[1]["name"], "blocks");
            assert_eq!(groups[1]["features"].as_array().unwrap().len(), 2);
        }
        let ids: Vec<_> = groups
            .iter()
            .flat_map(|g| g["features"].as_array().unwrap())
            .collect();
        let timeline: Vec<_> = doc["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| &f["id"])
            .collect();
        assert_eq!(ids, timeline);
        if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
            assert_eq!(evaluate(&cli, &bytes).len(), 3);
        }
    }
}

#[test]
fn a_part_with_no_bodies_is_an_empty_component_its_joints_still_join() {
    let _integration_test = crate::parallel_test();
    let mut model = placed_twice();
    if let Some(assembly) = &mut model.assembly {
        let mut empty = assembly.parts[0].clone();
        let mut wire = dutchman_core::ir_wire::to_value(&empty.ir).unwrap();
        // Every arena emptied: a component with nothing in it.
        for home in ["geometry", "model"] {
            for arena in wire[home].as_object_mut().unwrap().values_mut() {
                if arena.is_array() {
                    *arena = serde_json::json!([]);
                }
            }
        }
        empty.ir = common::legacy::from_str(&wire.to_string()).unwrap();
        empty.name = "Spacer".to_owned();
        assembly.parts.push(empty);
        assembly.placements[1].part = 1;
        assembly.joints.push(dutchman_core::Joint {
            conflicting: false,
            as_built_group: false,
            a: vec![0],
            b: vec![1],
            frame_a: dutchman_core::placement::IDENTITY,
            frame_b: dutchman_core::placement::IDENTITY,
            suppressed: false,
            motion: dutchman_core::Motion::Rigid,
            flip: true,
        });
    }
    let (bytes, report) = written(&model);
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    let names: Vec<&str> = document["components"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert!(names.contains(&"Spacer"), "{names:?}");
    assert_eq!(document["occurrences"].as_array().unwrap().len(), 2);
    // Only the cube imports geometry; the joint holds both occurrences.
    let imports = document["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["type"] == "import")
        .count();
    assert_eq!(imports, 1, "{}", document["features"]);
    assert_eq!(document["assembly"]["joints"].as_array().unwrap().len(), 1);
    assert!(!report
        .losses()
        .iter()
        .any(|loss| loss.detail.contains("left out")));
    assert!(report.losses().iter().any(|loss| {
        loss.subject == "part 2"
            && loss.severity == dutchman_core::Severity::Degraded
            && loss
                .detail
                .starts_with("placed as an empty component: it has no bodies")
    }));
    let completeness = report.completeness().unwrap();
    assert_eq!(completeness.placed, 1);
    assert_eq!(completeness.placed_empty, 1);
    assert_eq!(completeness.placements(), 2);
    assert_eq!(completeness.left_out_count(), 0);
    assert!(!completeness.is_complete());
}

#[test]
fn empty_leaf_numbers_include_holders_and_are_stable_across_workers() {
    let _integration_test = crate::parallel_test();
    let mut model = placed_twice();
    let top = model.assembly.as_mut().unwrap();
    let mut empty = top.parts[0].clone();
    let mut wire = dutchman_core::ir_wire::to_value(&empty.ir).unwrap();
    for home in ["geometry", "model"] {
        for arena in wire[home].as_object_mut().unwrap().values_mut() {
            if arena.is_array() {
                *arena = json!([]);
            }
        }
    }
    empty.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    empty.name = "Synthetic empty leaf".into();
    let mut holder = empty.clone();
    holder.name = "Synthetic holder".into();
    holder.assembly = Some(Assembly {
        parts: vec![empty],
        ..top.clone()
    });
    top.parts.push(holder);
    top.placements[1].part = 1;
    assert_eq!(dutchman_core::parts::catalog(&model)[2].number, 3);
    let mut results = Vec::new();
    for threads in [1, 4] {
        let mut bytes = Vec::new();
        let mut report = Report::default();
        SolidCraftWriter::new()
            .threads(threads)
            .verification(Verification::Off)
            .write(&model, &mut bytes, &mut report)
            .unwrap();
        let counts = report.completeness().unwrap();
        assert_eq!(
            (counts.placed, counts.placed_empty, counts.placements()),
            (2, 2, 4)
        );
        let empty_losses: Vec<_> = report
            .losses()
            .iter()
            .filter(|loss| loss.detail.starts_with("placed as an empty component"))
            .collect();
        assert_eq!(empty_losses.len(), 1);
        assert_eq!(empty_losses[0].subject, "part 3");
        assert_eq!(empty_losses[0].severity, dutchman_core::Severity::Degraded);
        results.push((bytes, report.losses().to_vec()));
    }
    assert_eq!(results[0], results[1]);
}

#[test]
fn an_assembly_that_places_no_parts_is_written_as_an_empty_design() {
    let _integration_test = crate::parallel_test();
    let mut model = placed_twice();
    if let Some(assembly) = &mut model.assembly {
        assembly.parts.clear();
        assembly.placements.clear();
    }
    let writer = SolidCraftWriter::new().verification(Verification::Off);
    assert_eq!(writer.convertible(&model), Ok(()));
    let (bytes, report) = written(&model);
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(document["features"], serde_json::json!([]));
    assert_eq!(
        report.outcome().map(|outcome| outcome.check.clone()),
        Some(dutchman_core::Check::NotApplicable(
            "the assembly places no parts".to_owned()
        ))
    );
}

#[test]
fn an_assembly_whose_placed_parts_are_empty_writes_its_own_bodies_as_one_part() {
    let _integration_test = crate::parallel_test();
    let mut model = placed_twice();
    if let Some(assembly) = &mut model.assembly {
        for part in &mut assembly.parts {
            part.ir.geometry.bodies.clear();
            part.ir.geometry.faces.clear();
        }
    }
    let writer = SolidCraftWriter::new().verification(Verification::Off);
    assert_eq!(writer.convertible(&model), Ok(()));
    let mut planned = Report::default();
    writer.plan(&model, &mut planned);
    let (bytes, report) = written(&model);
    for report in [&planned, &report] {
        let notes: Vec<_> = report
            .losses()
            .iter()
            .filter(|loss| {
                loss.detail
                    .starts_with("the assembly's placed parts hold no geometry")
            })
            .collect();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].severity, dutchman_core::Severity::Degraded);
    }
    let flat = Model {
        assembly: None,
        ..model.clone()
    };
    let (flat_bytes, _) = written(&flat);
    assert_eq!(document(&bytes), document(&flat_bytes));
}

#[test]
fn an_assembly_becomes_components_and_occurrences() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = written(&placed_twice());
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let blobs = (0..archive.len())
        .filter(|i| {
            archive
                .by_index(*i)
                .unwrap()
                .name()
                .unwrap()
                .starts_with("blobs/")
        })
        .count();
    assert_eq!(blobs, 1, "one part, stored once");
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();

    assert_eq!(document["name"], "pair");
    assert_eq!(
        document["components"],
        serde_json::json!([{"id": 1, "name": "synthetic_cube", "parent": 0}])
    );
    let occurrences = document["occurrences"].as_array().unwrap();
    assert_eq!(occurrences.len(), 2);
    assert_eq!(occurrences[0]["name"], "synthetic_cube:1");
    assert_eq!(occurrences[1]["name"], "Moved");
    assert_eq!(occurrences[1]["component"], 1);
    // Column-major: the translation is the fourth column.
    assert_eq!(
        occurrences[1]["transform"][3],
        serde_json::json!([30.0, 0.0, 0.0, 1.0])
    );
    let import = &document["features"][0];
    assert_eq!(import["type"], "import");
    assert_eq!(import["component"], 1);
    assert_eq!(import["file"], "synthetic_cube.ipt");
    assert_eq!(document["next_id"], 5);

    let outcome = report.outcome().unwrap();
    assert_eq!(outcome.mode, dutchman_core::Mode::Import);
}

#[test]
fn solidcraft_places_each_occurrence() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        eprintln!("skipped: set {CLI_ENV} to open the assembly in SolidCraft");
        return;
    };
    let (bytes, _) = written(&placed_twice());
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("pair.solidcraft");
    let output = dir.path().join("eval.json");
    std::fs::write(&input, bytes).unwrap();
    let status = std::process::Command::new(cli)
        .arg("eval")
        .arg(&input)
        .arg("--json-out")
        .arg(&output)
        .status()
        .unwrap();
    assert!(status.success());
    let result: Value = serde_json::from_str(&std::fs::read_to_string(output).unwrap()).unwrap();
    let bodies = result["bodies"].as_array().unwrap();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    let min_x = |body: &Value| body["bbox"]["min"][0].as_f64().unwrap();
    assert!(
        (min_x(&bodies[1]) - min_x(&bodies[0]) - 30.0).abs() < 1e-6,
        "{bodies:?}"
    );
}

/// The pair as a sub-assembly, placed twice in a top assembly beside one loose cube.
fn nested() -> Model {
    let pair = placed_twice();
    let cube = pair.assembly.as_ref().unwrap().parts[0].clone();
    let at = |x: f64, y: f64| [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, 0.0]];
    Model {
        name: "top".to_owned(),
        source_file: Some("top.iam".to_owned()),
        source_step: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: None,
        assembly: Some(Assembly {
            own_part: None,
            joints: Vec::new(),
            links: Vec::new(),
            left_out: Vec::new(),
            held: Vec::new(),
            joint_notes: Vec::new(),
            stored_placements: Vec::new(),
            identities: Vec::new(),
            definitions: Vec::new(),
            parts: vec![pair, cube.clone()],
            placements: vec![
                Placement {
                    unproven: false,
                    hidden: false,
                    name: None,
                    part: 0,
                    transform: at(0.0, 0.0),
                },
                Placement {
                    unproven: false,
                    hidden: false,
                    name: None,
                    part: 0,
                    transform: at(0.0, 50.0),
                },
                Placement {
                    unproven: false,
                    hidden: false,
                    name: None,
                    part: 1,
                    transform: at(100.0, 0.0),
                },
            ],
        }),
        ..cube
    }
}

#[test]
fn a_sub_assembly_becomes_a_component_with_its_parts_beneath_it() {
    let _integration_test = crate::parallel_test();
    let (bytes, _) = written(&nested());
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    let components: Vec<(String, u64)> = document["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["name"].as_str().unwrap().to_owned(),
                c["parent"].as_u64().unwrap(),
            )
        })
        .collect();
    let pair = document["components"][0]["id"].as_u64().unwrap();
    assert_eq!(
        components,
        [
            ("pair".to_owned(), 0),
            ("synthetic_cube".to_owned(), pair),
            ("synthetic_cube (2)".to_owned(), 0)
        ]
    );
    let occurrences = document["occurrences"].as_array().unwrap();
    assert_eq!(occurrences.len(), 5);
    let inside_pair = occurrences.iter().filter(|o| o["parent"] == pair).count();
    assert_eq!(inside_pair, 2);
    assert_eq!(document["features"].as_array().unwrap().len(), 2);
}

#[test]
fn solidcraft_composes_nested_placements() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        eprintln!("skipped: set {CLI_ENV} to open the assembly in SolidCraft");
        return;
    };
    let (bytes, _) = written(&nested());
    let bodies = evaluate(&cli, &bytes);
    let mut corners: Vec<(i64, i64)> = bodies
        .iter()
        .map(|b| {
            let min = &b["bbox"]["min"];
            let max = &b["bbox"]["max"];
            // Corner-independent: the box's center, rounded to whole millimeters.
            let centre = |axis: usize| {
                ((min[axis].as_f64().unwrap() + max[axis].as_f64().unwrap()) / 2.0).round() as i64
            };
            (centre(0), centre(1))
        })
        .collect();
    corners.sort_unstable();
    let base = corners[0];
    let offsets: Vec<(i64, i64)> = corners
        .iter()
        .map(|(x, y)| (x - base.0, y - base.1))
        .collect();
    assert_eq!(
        offsets,
        [(0, 0), (0, 50), (30, 0), (30, 50), (100, 0)],
        "{bodies:?}"
    );
}

fn evaluate(cli: &Path, design: &[u8]) -> Vec<Value> {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("design.solidcraft");
    let output = dir.path().join("eval.json");
    std::fs::write(&input, design).unwrap();
    let status = std::process::Command::new(cli)
        .arg("eval")
        .arg(&input)
        .arg("--json-out")
        .arg(&output)
        .status()
        .unwrap();
    assert!(status.success());
    let result: Value = serde_json::from_str(&std::fs::read_to_string(output).unwrap()).unwrap();
    result["bodies"].as_array().unwrap().clone()
}

/// A design (CADIR built here from the synthetic cube) whose component owns the cube and is
/// placed at the origin and 30 mm along X, as a Fusion design with components would be. With
/// `nested`, both placements are inside an occurrence of the design's root component placed
/// 100 mm along X, as cadmpeg places the components a Fusion root component contains.
fn with_components(nested: bool) -> Model {
    let part = placed_twice().assembly.unwrap().parts[0].clone();
    let mut wire = dutchman_core::ir_wire::to_value(&part.ir).unwrap();
    let body = wire["geometry"]["bodies"][0]["id"].clone();
    wire["model"]["product_definitions"] = serde_json::json!([
        {"id": "f3d:model:component#block", "kind": "part", "label": "Block", "bodies": [body], "bom_properties": {}, "sketches": []},
        {"id": "f3d:model:component#root", "kind": "part", "label": "Top", "bodies": [], "bom_properties": {}, "sketches": []},
    ]);
    let definitions = wire["model"]["product_definitions"].as_array_mut().unwrap();
    for definition in definitions.iter_mut() {
        definition["storage"] = serde_json::json!({"kind":"embedded"});
        for field in ["occurrences", "instance_bodies"] {
            definition[field] = serde_json::json!([]);
        }
    }
    if nested {
        definitions[1]["occurrences"] =
            serde_json::json!(["f3d:model:occurrence#0", "f3d:model:occurrence#1"]);
    }
    let mut file = definitions[1].clone();
    file["id"] = serde_json::json!("f3d:model:product-definition#root");
    file["storage"] = serde_json::json!({"kind":"file", "document":{}});
    file["occurrences"] = if nested {
        serde_json::json!(["f3d:model:occurrence#9"])
    } else {
        serde_json::json!(["f3d:model:occurrence#0", "f3d:model:occurrence#1"])
    };
    definitions.push(file);
    let placed = |key: u32, definition: &str, x: f64| {
        serde_json::json!({
            "id": format!("f3d:model:occurrence#{key}"),
            "prototype": format!("f3d:model:component#{definition}"),
            "overrides": [],
            "transform": [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
        })
    };
    wire["model"]["occurrences"] = if nested {
        serde_json::json!([
            placed(9, "root", 100.0),
            placed(0, "block", 0.0),
            placed(1, "block", 30.0),
        ])
    } else {
        serde_json::json!([placed(0, "block", 0.0), placed(1, "block", 30.0)])
    };
    let mut model = Model {
        ir: common::legacy::from_str(&wire.to_string()).unwrap(),
        name: "blocks".to_owned(),
        ..part
    };
    model.assembly = dutchman_core::local_assembly(&model).unwrap();
    model
}

#[test]
fn a_design_with_components_becomes_components_and_occurrences() {
    let _integration_test = crate::parallel_test();
    let (bytes, _) = written(&with_components(false));
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(document["components"][0]["name"], "Block");
    assert_eq!(document["occurrences"].as_array().unwrap().len(), 2);
}

/// [`with_components`], with two sketches of the design's own: a 20 mm line on XY dimensioned
/// by parameter `span`, and one whose plane is not resolved; and parameter `spare`, which no
/// sketch uses.
fn with_sketches() -> Model {
    let model = with_components(false);
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    let sketch = |key: u32, placement: Value| serde_json::json!({"id": format!("f3d:model:sketch#{key}"), "name": format!("Layout {key}"), "visible": false, "placement": placement, "profiles": []});
    wire["model"]["sketches"] = serde_json::json!([
        sketch(
            1,
            serde_json::json!({"kind": "resolved", "frame": {
                "origin": {"x": 0.0, "y": 0.0, "z": 0.0},
                "normal": {"x": 0.0, "y": 0.0, "z": 1.0},
                "u_axis": {"x": 1.0, "y": 0.0, "z": 0.0},
            }})
        ),
        sketch(2, serde_json::json!({"kind": "unresolved"})),
    ]);
    wire["model"]["sketch_entities"] = serde_json::json!([{"id": "f3d:model:sketch-entity#1", "sketch": "f3d:model:sketch#1", "construction": false, "geometry": {"kind": "line", "start": {"u": 0.0, "v": 0.0}, "end": {"u": 20.0, "v": 0.0}}, "endpoint_refs": []}]);
    wire["model"]["sketch_constraints"] = serde_json::json!([{
        "id": "f3d:model:sketch-constraint#1",
        "sketch": "f3d:model:sketch#1",
        "definition": {"kind": "distance", "entities": ["f3d:model:sketch-entity#1"],
                       "parameter": "f3d:model:parameter#1"},
    }]);
    let parameter = |key: u32, name: &str, value: f64| serde_json::json!({"id": format!("f3d:model:parameter#{key}"), "name": name, "expression": format!("{value} mm"), "value": {"kind": "length", "value": value}, "ordinal": 0, "dependencies": [], "properties": {}});
    wire["model"]["parameters"] =
        serde_json::json!([parameter(1, "span", 20.0), parameter(2, "spare", 5.0)]);
    Model {
        ir: common::legacy::from_str(&wire.to_string()).unwrap(),
        ..model
    }
}

#[test]
fn an_assemblys_own_sketches_are_kept_hidden_in_the_design() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = written(&with_sketches());
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    let sketches: Vec<&Value> = document["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|feature| feature["type"] == "sketch")
        .collect();
    assert_eq!(sketches.len(), 1, "the unresolved one is left out");
    let sketch = sketches[0];
    assert_eq!(sketch["name"], "Layout 1");
    assert_eq!(sketch["component"], 0, "the design's own, not a part's");
    assert_eq!(sketch["sketch"]["curves"].as_array().unwrap().len(), 1);
    assert_eq!(
        document["visibility"]["hidden_sketches"],
        serde_json::json!([sketch["id"]])
    );
    assert!(sketch["id"].as_u64() < document["next_id"].as_u64());
    let params: Vec<&str> = document["params"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|param| param["name"].as_str())
        .collect();
    assert_eq!(params, ["span"], "only the parameter the sketch uses");
    assert!(report.losses().iter().any(|loss| loss.subject == "sketches"
        && loss.detail == "kept 1 sketch in the design itself, for reference; 1 left out"));
}

/// [`with_sketches`] with a third sketch, resolved like the first, and component `Block`
/// listing the first as its own.
fn with_owned_sketch() -> Model {
    let model = with_sketches();
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    // State ownership in the design timeline, rather than editing the removed
    // product sketch list through the partial legacy-history adapter.
    let first = wire["design"]["sketches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|sketch| sketch["id"] == "f3d:model:sketch#1")
        .unwrap()
        .clone();
    let owner = first["owner"].clone();
    let component = wire["model"]["product_definitions"][0]["id"].clone();
    for container in wire["design"]["containers"].as_array_mut().unwrap() {
        container["value"]["members"]
            .as_array_mut()
            .unwrap()
            .retain(|member| member["value"] != owner);
    }
    let timeline = "synthetic:owned-sketch:container#1";
    wire["design"]["containers"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "kind":"ordered", "value":{"id":timeline,"kind":"timeline",
            "members":[{"kind":"feature","value":owner}],"folders":[],"rollback":{"kind":"end"}}
        }));
    if let Some(scope) = wire["design"]["scopes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|scope| scope["definition"] == component)
    {
        scope["roots"].as_array_mut().unwrap().push(json!(timeline));
    } else {
        wire["design"]["scopes"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "definition":component,"roots":[timeline],"active_arrangements":[],
                "occurrences":{},"current":[],"unproduced":[]
            }));
    }
    let mut third = first;
    third["id"] = "f3d:model:sketch#3".into();
    third["name"] = "Layout 3".into();
    third["owner"] = "synthetic:reference:feature#third".into();
    wire["design"]["sketches"]
        .as_array_mut()
        .unwrap()
        .push(third);
    let mut carrier = wire["design"]["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|feature| feature["id"] == owner)
        .unwrap()
        .clone();
    carrier["id"] = "synthetic:reference:feature#third".into();
    carrier["name"] = "Layout 3".into();
    wire["design"]["features"]
        .as_array_mut()
        .unwrap()
        .push(carrier);
    let root = wire["design"]["scopes"][0]["roots"][0].clone();
    wire["design"]["containers"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|container| container["value"]["id"] == root)
        .unwrap()["value"]["members"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":"feature","value":"synthetic:reference:feature#third"}));
    for arena in ["features", "sketches"] {
        wire["design"][arena]
            .as_array_mut()
            .unwrap()
            .sort_by_key(|row| row["id"].as_str().unwrap().to_owned());
    }
    wire["design"]["containers"]
        .as_array_mut()
        .unwrap()
        .sort_by_key(|row| row["value"]["id"].as_str().unwrap().to_owned());
    wire["design"]["scopes"]
        .as_array_mut()
        .unwrap()
        .sort_by_key(|row| row["definition"].as_str().unwrap().to_owned());
    let mut model = Model {
        ir: dutchman_core::ir_wire::from_value(wire).unwrap(),
        ..model
    };
    model.assembly = dutchman_core::local_assembly(&model).unwrap();
    model
}

#[test]
fn a_sketch_a_component_owns_is_written_once_under_it_and_the_rest_stay_at_the_root() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = written(&with_owned_sketch());
    let document = document(&bytes);
    let block = document["components"][0]["id"].clone();
    assert_eq!(document["components"][0]["name"], "Block");
    assert_eq!(
        document["occurrences"].as_array().unwrap().len(),
        2,
        "Block is placed twice"
    );
    let sketches: Vec<(&str, &Value)> = document["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|feature| feature["type"] == "sketch")
        .map(|feature| (feature["name"].as_str().unwrap(), &feature["component"]))
        .collect();
    assert_eq!(sketches.len(), 2, "the unresolved one is left out");
    assert!(sketches.contains(&("Layout 1", &block)), "{sketches:?}");
    assert!(
        sketches.contains(&("Layout 3", &Value::from(0))),
        "{sketches:?}"
    );
    // Reference sketches start hidden, wherever they are.
    let hidden = document["visibility"]["hidden_sketches"]
        .as_array()
        .unwrap();
    assert_eq!(hidden.len(), 2);
    assert!(report.losses().iter().any(|loss| loss.subject == "sketches"
        && loss.detail == "kept 1 sketch in the design itself, for reference; 1 left out"));
}

/// [`with_components`] nested (component `Top`, which holds no bodies, places `Block` twice),
/// with three resolved sketches: one `Top` owns, one a component the design does not place
/// owns, and one with no owner.
fn with_sketch_of_a_component_without_bodies() -> Model {
    let model = with_components(true);
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    let ids = [
        "f3d:model:sketch#1",
        "f3d:model:sketch#2",
        "f3d:model:sketch#3",
    ];
    wire["model"]["sketches"] = serde_json::json!(ids
        .iter()
        .enumerate()
        .map(|(n, id)| serde_json::json!({"id": id, "name": format!("Layout {}", n + 1), "placement": {"kind": "resolved", "frame": {
                "origin": {"x": 0.0, "y": 0.0, "z": 0.0},
                "normal": {"x": 0.0, "y": 0.0, "z": 1.0},
                "u_axis": {"x": 1.0, "y": 0.0, "z": 0.0},
            }}, "profiles": []}))
        .collect::<Vec<_>>());
    wire["model"]["sketch_entities"] = serde_json::json!(ids
        .iter()
        .enumerate()
        .map(|(n, id)| serde_json::json!({"id": format!("f3d:model:sketch-entity#{n}"), "sketch": id, "construction": false, "geometry": {"kind": "line", "start": {"u": 0.0, "v": 0.0}, "end": {"u": 20.0, "v": 0.0}}, "endpoint_refs": []}))
        .collect::<Vec<_>>());
    let definitions = wire["model"]["product_definitions"].as_array_mut().unwrap();
    definitions[1]["sketches"] = serde_json::json!([ids[0]]);
    definitions.push(serde_json::json!({"id": "f3d:model:component#ghost", "kind": "part", "label": "Ghost", "bodies": [], "sketches": [ids[1]], "bom_properties": {}, "storage":{"kind":"embedded"}, "occurrences":[], "instance_bodies":[]}));
    let mut model = Model {
        ir: common::legacy::from_str(&wire.to_string()).unwrap(),
        ..model
    };
    model.assembly = dutchman_core::local_assembly(&model).unwrap();
    model
}

#[test]
fn a_sketch_of_a_component_without_bodies_sits_under_that_component() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = written(&with_sketch_of_a_component_without_bodies());
    let document = document(&bytes);
    let top = document["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "Top")
        .expect("Top is written")["id"]
        .clone();
    let sketches: Vec<(&str, &Value)> = document["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|feature| feature["type"] == "sketch")
        .map(|feature| (feature["name"].as_str().unwrap(), &feature["component"]))
        .collect();
    assert_eq!(sketches.len(), 3, "{sketches:?}");
    assert!(sketches.contains(&("Layout 1", &top)), "{sketches:?}");
    assert!(
        sketches.contains(&("Layout 2", &Value::from(0))),
        "{sketches:?}"
    );
    assert!(
        sketches.contains(&("Layout 3", &Value::from(0))),
        "{sketches:?}"
    );
    assert!(report.losses().iter().any(|loss| loss.subject == "sketches"
        && loss.detail
            == "kept 2 sketches in the design itself, for reference; \
                1 owned by a component the design does not write"));
    assert!(report.losses().iter().any(|loss| loss.subject == "sketches"
        && loss.detail == "kept 1 sketch under the component that holds them, for reference"));
}

#[test]
fn solidcraft_replays_an_assembly_whose_sketch_sits_under_its_component() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        eprintln!("skipped: set {CLI_ENV} to check the sketches in SolidCraft");
        return;
    };
    let (bytes, _) = written(&with_owned_sketch());
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("design.solidcraft");
    let output = dir.path().join("eval.json");
    std::fs::write(&input, bytes).unwrap();
    let status = std::process::Command::new(cli)
        .arg("eval")
        .arg(&input)
        .arg("--json-out")
        .arg(&output)
        .status()
        .unwrap();
    assert!(status.success());
    let result: Value = serde_json::from_str(&std::fs::read_to_string(output).unwrap()).unwrap();
    let sketches = result["sketches"].as_array().unwrap();
    assert_eq!(sketches.len(), 2);
    assert!(sketches.iter().all(|s| s["status"] == "solved"));
    assert!(sketches.iter().all(|s| s["visible"] == false));
    assert_eq!(result["bodies"].as_array().unwrap().len(), 2);
}

#[test]
fn solidcraft_solves_an_assemblys_own_sketch_and_keeps_it_hidden() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        eprintln!("skipped: set {CLI_ENV} to check the sketch in SolidCraft");
        return;
    };
    let (bytes, _) = written(&with_sketches());
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("design.solidcraft");
    let output = dir.path().join("eval.json");
    std::fs::write(&input, bytes).unwrap();
    let status = std::process::Command::new(cli)
        .arg("eval")
        .arg(&input)
        .arg("--json-out")
        .arg(&output)
        .status()
        .unwrap();
    assert!(status.success());
    let result: Value = serde_json::from_str(&std::fs::read_to_string(output).unwrap()).unwrap();
    let sketch = &result["sketches"][0];
    assert_eq!(sketch["name"], "Layout 1");
    assert_eq!(sketch["status"], "solved");
    assert_eq!(sketch["visible"], false);
    assert_eq!(result["bodies"].as_array().unwrap().len(), 2);
}

#[test]
fn solidcraft_places_each_component_occurrence() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        eprintln!("skipped: set {CLI_ENV} to open the design in SolidCraft");
        return;
    };
    for nested in [false, true] {
        let (bytes, _) = written(&with_components(nested));
        let bodies = evaluate(&cli, &bytes);
        assert_eq!(bodies.len(), 2, "{bodies:?}");
        let mut min_x: Vec<f64> = bodies
            .iter()
            .map(|body| body["bbox"]["min"][0].as_f64().unwrap())
            .collect();
        min_x.sort_by(f64::total_cmp);
        assert!((min_x[1] - min_x[0] - 30.0).abs() < 1e-6, "{bodies:?}");
        if nested {
            // The cube's own minimum, moved by the outer occurrence.
            let (flat, _) = written(&with_components(false));
            let flat_min = evaluate(&cli, &flat)
                .iter()
                .map(|body| body["bbox"]["min"][0].as_f64().unwrap())
                .fold(f64::INFINITY, f64::min);
            assert!((min_x[0] - flat_min - 100.0).abs() < 1e-6, "{bodies:?}");
        }
    }
}

#[test]
fn components_inside_a_component_stay_beneath_it() {
    let _integration_test = crate::parallel_test();
    let (bytes, _) = written(&with_components(true));
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    let components = document["components"].as_array().unwrap();
    let id_of = |name: &str| {
        components
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("{name} in {components:?}"))["id"]
            .clone()
    };
    let (top, block) = (id_of("Top"), id_of("Block"));
    assert_eq!(
        components.iter().find(|c| c["id"] == block).unwrap()["parent"],
        top
    );
    let occurrences = document["occurrences"].as_array().unwrap();
    assert_eq!(occurrences.len(), 3);
    let inside: Vec<&Value> = occurrences.iter().filter(|o| o["parent"] == top).collect();
    assert_eq!(inside.len(), 2);
    assert!(inside.iter().all(|o| o["component"] == block));
}

/// Two blocks inside the root component's occurrence (placed 100 mm along X), the second 30 mm
/// further and turned a quarter turn about Z, held by a fixed joint, and the root occurrence
/// fixed to the design itself.
fn jointed() -> Model {
    let mut model = with_components(true);
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    wire["model"]["occurrences"][2]["transform"] = serde_json::json!([
        [0.0, -1.0, 0.0, 30.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0]
    ]);
    // Each connector frame is in its own part, placed so the joints hold the parts where they
    // are stored, the second facing the first (half a turn about x): A's origin seen from B
    // (30 mm on, a quarter turn round) is 30 mm along B's +Y, turned back; the root's origin
    // seen from Top (at x = 100) is 100 mm back along X.
    let frame = |key: Option<u32>| match key {
        Some(1) => serde_json::json!([
            [0.0, -1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0, 30.0],
            [0.0, 0.0, -1.0, 0.0]
        ]),
        Some(9) => serde_json::json!([
            [1.0, 0.0, 0.0, -100.0],
            [0.0, -1.0, 0.0, 0.0],
            [0.0, 0.0, -1.0, 0.0]
        ]),
        _ => serde_json::json!([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0]
        ]),
    };
    let side = |key: Option<u32>| {
        let operand = match key {
            None => {
                serde_json::json!({"container": {"kind": "root"}, "object": "root:origin", "subelements": []})
            }
            Some(key) => {
                serde_json::json!({"container": {"kind": "occurrence", "occurrence": format!("f3d:model:occurrence#{key}"), "occurrence_path": []}, "object": key.to_string(), "subelements": []})
            }
        };
        serde_json::json!({"operand": operand, "frame": frame(key), "detached": false})
    };
    let joint = |key: u32, a: Value, b: Value| serde_json::json!({"id": format!("f3d:model:joint#{key}"), "operands": {"kind": "pair", "value": {"kind": {"kind": "fixed"}, "connectors": [a, b]}}, "suppressed": false, "drives": []});
    wire["model"]["assembly_joints"] = serde_json::json!([
        joint(1, side(Some(0)), side(Some(1))),
        joint(2, side(None), side(Some(9))),
    ]);
    model.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    model.assembly = dutchman_core::local_assembly(&model).unwrap();
    model
}

#[test]
fn fixed_joints_become_rigid_joints_that_hold_the_parts_as_placed() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = written(&jointed());
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    let joints = document["assembly"]["joints"].as_array().unwrap();
    assert_eq!(joints.len(), 2);
    assert!(joints
        .iter()
        .all(|j| j["kind"] == "rigid" && j["flip"] == false));
    // The blocks: A's frame is its own origin; B's is the same place seen from B, which sits
    // 30 mm further along X, turned a quarter turn: A's origin is 30 mm along B's +Y.
    let blocks = &joints[0];
    assert_eq!(
        blocks["a"]["snap"]["origin"],
        serde_json::json!([0.0, 0.0, 0.0])
    );
    let origin: Vec<f64> = blocks["b"]["snap"]["origin"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert!(
        (origin[0]).abs() < 1e-9 && (origin[1] - 30.0).abs() < 1e-9 && origin[2].abs() < 1e-9,
        "{origin:?}"
    );
    // The root occurrence, fixed to the design itself (occurrence 0).
    assert_eq!(joints[1]["a"]["occurrence"], 0);
    assert!(report
        .losses()
        .iter()
        .any(|loss| loss.subject == "joints" && loss.detail.starts_with("2 joints")));
}

#[test]
fn solidcraft_reads_each_joint_as_built_and_solves_without_moving_anything() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        eprintln!("skipped: set {CLI_ENV} to open the design in SolidCraft");
        return;
    };
    let (bytes, _) = written(&jointed());
    let before = evaluate(&cli, &bytes);

    let dir = tempfile::tempdir().unwrap();
    let design = dir.path().join("design.solidcraft");
    let solved = dir.path().join("solved.solidcraft");
    let script = dir.path().join("solve.json");
    let results = dir.path().join("results.json");
    std::fs::write(&design, &bytes).unwrap();
    std::fs::write(
        &script,
        r#"[{"command":"joint.list","params":{}},{"command":"joint.solve","params":{}}]"#,
    )
    .unwrap();
    let status = std::process::Command::new(&cli)
        .arg("run")
        .arg(&script)
        .arg("--in")
        .arg(&design)
        .arg("--save")
        .arg(&solved)
        .arg("--results")
        .arg("--json-out")
        .arg(&results)
        .status()
        .unwrap();
    assert!(status.success());
    let results: Value = serde_json::from_str(&std::fs::read_to_string(results).unwrap()).unwrap();
    // As built: each joint's two frames, as SolidCraft places them in the world, meet face to
    // face: the same origin, opposite z axes.
    let joints = results[0]["joints"].as_array().unwrap();
    assert_eq!(joints.len(), 2, "{results}");
    for joint in joints {
        assert_eq!(joint["type"], "rigid");
        for (key, sign) in [("origin", 1.0), ("z", -1.0)] {
            let a = joint["frame_a"][key].as_array().unwrap();
            let b = joint["frame_b"][key].as_array().unwrap();
            for (a, b) in a.iter().zip(b) {
                assert!(
                    (a.as_f64().unwrap() - sign * b.as_f64().unwrap()).abs() < 1e-9,
                    "{}: {key} {a} vs {b}",
                    joint["name"]
                );
            }
        }
    }
    let solve = &results[1];
    assert_eq!(solve["conflicts"], serde_json::json!([]), "{solve}");
    assert_eq!(solve["errors"], serde_json::json!([]), "{solve}");

    let after = evaluate(&cli, &std::fs::read(&solved).unwrap());
    let boxes = |bodies: &[Value]| {
        let mut boxes: Vec<String> = bodies.iter().map(|b| b["bbox"].to_string()).collect();
        boxes.sort();
        boxes
    };
    assert_eq!(boxes(&before), boxes(&after));
    assert_eq!(before.len(), 2);
}

/// The two blocks at the root (A at x 0–10, B at x 30–40), A fixed to the design, and B joined
/// to A by `kind` about a vertical axis through (20, 0, 0), each connector frame given in its
/// own part, the second facing the first.
fn hinged(kind: Value) -> Model {
    let mut model = with_components(false);
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    // The hinge at (20, 0, 0): 20 mm along A (at the origin), 10 mm back from B (at x = 30).
    let at = |x: f64| {
        serde_json::json!([
            [1.0, 0.0, 0.0, x],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0]
        ])
    };
    // Half a turn about x, as the second frame faces the first.
    let facing = |x: f64| {
        serde_json::json!([
            [1.0, 0.0, 0.0, x],
            [0.0, -1.0, 0.0, 0.0],
            [0.0, 0.0, -1.0, 0.0]
        ])
    };
    let side = |key: Option<u32>, at: Value| {
        let operand = match key {
            None => {
                serde_json::json!({"container": {"kind": "root"}, "object": "root:origin", "subelements": []})
            }
            Some(key) => {
                serde_json::json!({"container": {"kind": "occurrence", "occurrence": format!("f3d:model:occurrence#{key}"), "occurrence_path": []}, "object": key.to_string(), "subelements": []})
            }
        };
        serde_json::json!({"operand": operand, "frame": at, "detached": false})
    };
    let joint = |key: u32, kind: Value, a: Value, b: Value| serde_json::json!({"id": format!("f3d:model:joint#{key}"), "operands": {"kind": "pair", "value": {"kind": kind, "connectors": [a, b]}}, "suppressed": false, "drives": []});
    wire["model"]["assembly_joints"] = serde_json::json!([
        joint(
            1,
            serde_json::json!({"kind": "fixed"}),
            side(None, at(0.0)),
            side(Some(0), facing(0.0))
        ),
        joint(
            2,
            kind,
            side(Some(0), at(20.0)),
            side(Some(1), facing(-10.0))
        ),
    ]);
    model.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    model.assembly = dutchman_core::local_assembly(&model).unwrap();
    model
}

#[test]
fn a_held_placement_is_written_grounded() {
    let _integration_test = crate::parallel_test();
    let mut model = placed_twice();
    if let Some(assembly) = &mut model.assembly {
        assembly.held = vec![vec![1]];
    }
    let (bytes, _) = written(&model);
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    let grounded: Vec<&Value> = document["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|occurrence| occurrence["grounded"] == true)
        .map(|occurrence| &occurrence["name"])
        .collect();
    assert_eq!(grounded, [&serde_json::json!("Moved")]);
}

#[test]
fn joints_tied_to_nothing_ground_one_part_and_keep_their_frame_sense() {
    let _integration_test = crate::parallel_test();
    // The hinge alone, without the joint holding its first part to the design, and with its
    // frames aligned: its fixed side is grounded, and it is written flipped.
    let mut model = hinged(serde_json::json!({"kind": "revolute"}));
    if let Some(assembly) = &mut model.assembly {
        assembly.joints.remove(0);
        assembly.joints[0].flip = true;
    }
    let (bytes, report) = written(&model);
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    let hinge = &document["assembly"]["joints"][0];
    assert_eq!(hinge["flip"], true);
    let grounded: Vec<&Value> = document["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|occurrence| occurrence["grounded"] == true)
        .map(|occurrence| &occurrence["id"])
        .collect();
    assert_eq!(grounded, [&hinge["b"]["occurrence"]]);
    assert!(
        report.losses().iter().any(|loss| loss.subject == "joints"
            && loss.detail.contains("is grounded, inferred")
            && loss.detail.contains("\"Revolute 1\"")),
        "{report:?}"
    );

    // Held to the design, nothing is grounded: the design holds the parts.
    let (bytes, _) = written(&hinged(serde_json::json!({"kind": "revolute"})));
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    assert!(document["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .all(|occurrence| occurrence["grounded"] == false));
}

#[test]
fn a_joint_the_source_suppresses_ties_no_part_to_the_design() {
    let _integration_test = crate::parallel_test();
    // Per joint (the first part to the design, the hinge between the parts), whether the
    // source suppresses it; then how many parts are grounded.
    for (off, expected) in [
        ([false, false], 0),
        ([true, false], 1),
        ([false, true], 0),
        ([true, true], 0),
    ] {
        let mut model = hinged(serde_json::json!({"kind": "revolute"}));
        if let Some(assembly) = &mut model.assembly {
            for (joint, off) in assembly.joints.iter_mut().zip(off) {
                joint.suppressed = off;
            }
        }
        let (bytes, report) = written(&model);
        let document = document(&bytes);
        let grounded = document["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|occurrence| occurrence["grounded"] == true)
            .count();
        assert_eq!(grounded, expected, "{off:?}");
        let count = off.iter().filter(|off| **off).count();
        let noted = report.losses().iter().any(|loss| {
            loss.detail.ends_with(&format!(
                "; {count} suppressed in the original file, holding nothing"
            ))
        });
        assert_eq!(noted, count > 0, "{off:?} {report:?}");
    }
    // One suppressed here, for a conflict, is counted as before.
    let mut model = hinged(serde_json::json!({"kind": "revolute"}));
    if let Some(assembly) = &mut model.assembly {
        assembly.joints[0].suppressed = true;
        assembly.joints[0].conflicting = true;
    }
    let (bytes, _) = written(&model);
    assert!(document(&bytes)["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .all(|occurrence| occurrence["grounded"] == false));
}

#[test]
fn revolute_and_slider_joints_are_written_with_their_motion() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = written(&hinged(serde_json::json!({"kind": "revolute",
        "angular_limits": {"kind": "range", "minimum": -1.0, "maximum": 2.0}})));
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    let hinge = &document["assembly"]["joints"][1];
    assert_eq!(hinge["kind"], "revolute");
    assert_eq!(hinge["name"], "Revolute 1");
    assert_eq!(hinge["values"], serde_json::json!([0.0]));
    assert_eq!(hinge["limits"], serde_json::json!([[-1.0, 2.0]]));
    // A's frame is at the hinge in A's coordinates (A is at the origin); B's in B's, 30 mm on.
    assert_eq!(
        hinge["a"]["snap"]["origin"],
        serde_json::json!([20.0, 0.0, 0.0])
    );
    assert_eq!(
        hinge["b"]["snap"]["origin"],
        serde_json::json!([-10.0, 0.0, 0.0])
    );
    assert!(report.losses().iter().any(|loss| loss.detail
        == "2 joints written as built (1 revolute, 1 rigid), holding their parts as placed"));
    let kinds: Vec<(&str, u64)> = report
        .joints()
        .iter()
        .map(|(kind, n)| (kind.as_str(), *n))
        .collect();
    assert_eq!(kinds, [("revolute", 1), ("rigid", 1)]);
}

#[test]
fn joint_offsets_keep_the_written_snaps_closed() {
    let _integration_test = crate::parallel_test();
    // The second connector is the first one moved by the offset, so the first side takes what
    // the joint's own value does not state.
    for (kind, expected_origin, second_origin, angle, values) in [
        (
            json!({"kind": "fixed", "translation_offset": [5.0, 7.0, 9.0], "angle": 0.5}),
            [25.0, 7.0, 9.0],
            [-10.0, 4.0, 0.0],
            0.5_f64,
            None,
        ),
        (
            json!({"kind": "revolute", "angle": 0.5}),
            [20.0, 0.0, 0.0],
            [-10.0, 4.0, 0.0],
            0.0_f64,
            Some(0.5),
        ),
        (
            json!({"kind": "slider", "translation_offset": [5.0, 7.0, 9.0], "distance": 7.0}),
            // The fixture states the 9 mm along the slide in the second connector, which faces
            // down Z: a slider's own offset along it is its distance.
            [25.0, 7.0, 0.0],
            [-10.0, 4.0, -9.0],
            0.0_f64,
            Some(7.0),
        ),
    ] {
        for sense in ["opposed", "aligned"] {
            let mut model = hinged(kind.clone());
            let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
            wire["model"]["assembly_joints"][1]["operands"]["value"]["frame_sense"] = json!(sense);
            // Start off the joint axis so each kind must place the unposed second part.
            wire["model"]["assembly_joints"][1]["operands"]["value"]["connectors"][1]["frame"][1]
                [3] = json!(4.0);
            model.ir = common::legacy::from_str(&wire.to_string()).unwrap();
            model.assembly = dutchman_core::local_assembly(&model).unwrap();
            let (bytes, _) = written(&model);
            let doc = document(&bytes);
            let joint = &doc["assembly"]["joints"][1];
            assert_eq!(joint["flip"], sense == "aligned");
            assert_ne!(joint["suppressed"], true);
            assert_eq!(joint["a"]["snap"]["origin"], json!(expected_origin));
            assert_eq!(joint["b"]["snap"]["origin"], json!(second_origin));
            assert_eq!(joint["b"]["snap"]["x"], json!([1.0, 0.0, 0.0]));
            assert_eq!(joint["b"]["snap"]["z"], json!([0.0, 0.0, -1.0]));
            let x = joint["a"]["snap"]["x"].as_array().unwrap();
            for (actual, expected) in x.iter().zip([angle.cos(), angle.sin(), 0.0]) {
                assert!(
                    (actual.as_f64().unwrap() - expected).abs() < 1e-9,
                    "{joint}"
                );
            }
            if let Some(value) = values {
                let written = joint["values"][0].as_f64().unwrap();
                assert!((written - value).abs() < 1e-9, "{joint}");
            }
            let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
                continue;
            };
            let dir = tempfile::tempdir().unwrap();
            let design = dir.path().join("design.sc");
            let solved = dir.path().join("solved.sc");
            let script = dir.path().join("solve.json");
            let results = dir.path().join("results.json");
            std::fs::write(&design, &bytes).unwrap();
            std::fs::write(&script, r#"[{"command":"joint.solve","params":{}}]"#).unwrap();
            let status = std::process::Command::new(&cli)
                .arg("run")
                .arg(&script)
                .arg("--in")
                .arg(&design)
                .arg("--save")
                .arg(&solved)
                .arg("--results")
                .arg("--json-out")
                .arg(&results)
                .status()
                .unwrap();
            assert!(status.success(), "{kind}, {sense}");
            let results: Value =
                serde_json::from_reader(std::fs::File::open(results).unwrap()).unwrap();
            assert_eq!(
                results[0]["conflicts"],
                json!([]),
                "{kind}, {sense}: {results}"
            );
            assert_eq!(
                results[0]["errors"],
                json!([]),
                "{kind}, {sense}: {results}"
            );
            let after = document(&std::fs::read(solved).unwrap());
            for before in doc["occurrences"].as_array().unwrap() {
                let now = after["occurrences"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["id"] == before["id"])
                    .unwrap();
                for (old, new) in before["transform"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .zip(now["transform"].as_array().unwrap())
                {
                    for (old, new) in old.as_array().unwrap().iter().zip(new.as_array().unwrap()) {
                        assert!(
                            (old.as_f64().unwrap() - new.as_f64().unwrap()).abs() < 1e-6,
                            "{kind}, {sense}: {before} -> {now}"
                        );
                    }
                }
            }
        }
    }
}

/// A grounded base and a hinge, both turned a quarter turn about Z and translated.
fn grounded_hinge() -> Model {
    let mut model = hinged(serde_json::json!({"kind": "revolute"}));
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    let connector =
        wire["model"]["assembly_joints"][0]["operands"]["value"]["connectors"][1].clone();
    wire["model"]["assembly_joints"][0]["operands"] =
        serde_json::json!({"kind": "grounded", "value": {"connector": connector}});
    for (index, y) in [5.0, 35.0].into_iter().enumerate() {
        wire["model"]["occurrences"][index]["transform"] = serde_json::json!([
            [0.0, -1.0, 0.0, 15.0],
            [1.0, 0.0, 0.0, y],
            [0.0, 0.0, 1.0, 7.0],
        ]);
    }
    model.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    model.assembly = dutchman_core::local_assembly(&model).unwrap();
    model
}

#[test]
fn a_grounded_component_is_held_and_keeps_its_revolute_joint() {
    let _integration_test = crate::parallel_test();
    let model = grounded_hinge();
    let assembly = model.assembly.as_ref().unwrap();
    assert!(assembly.left_out.is_empty(), "{:?}", assembly.left_out);
    assert_eq!(assembly.joints.len(), 1);
    assert_eq!(assembly.held, [vec![0]]);

    let (bytes, report) = written(&model);
    assert!(
        report
            .losses()
            .iter()
            .all(|loss| loss.severity != dutchman_core::Severity::Dropped),
        "{report:?}"
    );
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    let occurrences = document["occurrences"].as_array().unwrap();
    assert_eq!(occurrences.len(), 2);
    assert_eq!(
        occurrences[0]["transform"],
        serde_json::json!([
            [0.0, 1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [15.0, 5.0, 7.0, 1.0],
        ])
    );
    let joints = document["assembly"]["joints"].as_array().unwrap();
    assert_eq!(joints.len(), 1);
    assert_eq!(joints[0]["kind"], "revolute");
    assert_eq!(joints[0]["a"]["occurrence"], occurrences[0]["id"]);
    assert_eq!(joints[0]["b"]["occurrence"], occurrences[1]["id"]);
    // The source's own ground holds the hinge: its other part isn't grounded as well.
    assert_eq!(occurrences[0]["grounded"], true);
    assert_eq!(occurrences[1]["grounded"], false);
    assert!(
        !report
            .losses()
            .iter()
            .any(|loss| loss.detail.contains("is grounded, inferred")),
        "{report:?}"
    );
    assert_eq!(report.joints().get("rigid"), None);
    assert_eq!(report.joints().get("revolute"), Some(&1));
}

#[test]
fn solidcraft_keeps_the_grounded_base_fixed_when_driving_its_hinge() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        eprintln!("skipped: set {CLI_ENV} to drive the joints in SolidCraft");
        return;
    };
    let (bytes, _) = written(&grounded_hinge());
    assert_eq!(
        driven(&cli, &bytes, "Revolute 1", 90.0),
        [[-5.0, 15.0, 7.0, 5.0, 25.0], [5.0, 5.0, 7.0, 15.0, 15.0]]
    );
}

/// Drives the joint named `joint` to `value` (degrees, or mm for a slider) in SolidCraft and
/// returns each body's bounding box after: min x, y, z, max x, y.
fn driven(cli: &Path, design: &[u8], joint: &str, value: f64) -> Vec<[f64; 5]> {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("design.solidcraft");
    let moved = dir.path().join("moved.solidcraft");
    let script = dir.path().join("drive.json");
    std::fs::write(&input, design).unwrap();
    std::fs::write(
        &script,
        serde_json::json!([{"command": "joint.drive", "params": {"joint": joint, "value": value}}])
            .to_string(),
    )
    .unwrap();
    let status = std::process::Command::new(cli)
        .arg("run")
        .arg(&script)
        .arg("--in")
        .arg(&input)
        .arg("--save")
        .arg(&moved)
        .status()
        .unwrap();
    assert!(status.success());
    let mut boxes: Vec<[f64; 5]> = evaluate(cli, &std::fs::read(&moved).unwrap())
        .iter()
        .map(|b| {
            let c = |k: &str, i: usize| (b["bbox"][k][i].as_f64().unwrap() * 1e6).round() / 1e6;
            [
                c("min", 0),
                c("min", 1),
                c("min", 2),
                c("max", 0),
                c("max", 1),
            ]
        })
        .collect();
    boxes.sort_by(|a, b| a.partial_cmp(b).unwrap());
    boxes
}

#[test]
fn solidcraft_moves_the_part_when_the_joint_is_driven() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        eprintln!("skipped: set {CLI_ENV} to drive the joints in SolidCraft");
        return;
    };
    // A quarter turn about the hinge at (20, 0): B swings from x 30–40, y 0–10 to x 10–20,
    // y 10–20; A, fixed to the design, stays at the origin.
    let revolute = written(&hinged(serde_json::json!({"kind": "revolute"}))).0;
    assert_eq!(
        driven(&cli, &revolute, "Revolute 1", 90.0),
        [[0.0, 0.0, 0.0, 10.0, 10.0], [10.0, 10.0, 0.0, 20.0, 20.0]]
    );
    // A slider along the hinge's z: B rises 5 mm and stays over x 30–40.
    let slider = written(&hinged(serde_json::json!({"kind": "slider"}))).0;
    assert_eq!(
        driven(&cli, &slider, "Slider 1", 5.0),
        [[0.0, 0.0, 0.0, 10.0, 10.0], [30.0, 0.0, 5.0, 40.0, 10.0]]
    );
}

#[test]
fn a_joined_part_is_placed_where_its_joint_puts_it_not_where_it_was_stored() {
    let _integration_test = crate::parallel_test();
    // Store B 40 mm further on than its joint puts it, as an unsolved placement would be.
    let mut model = hinged(serde_json::json!({"kind": "revolute"}));
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    wire["model"]["occurrences"][1]["transform"][0][3] = serde_json::json!(70.0);
    model.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    model.assembly = dutchman_core::local_assembly(&model).unwrap();
    let placed = &model.assembly.as_ref().unwrap().placements;
    assert_eq!(placed[1].transform[0][3], 30.0, "{placed:?}");

    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        eprintln!("skipped: set {CLI_ENV} to open the design in SolidCraft");
        return;
    };
    let (bytes, _) = written(&model);
    let mut starts: Vec<f64> = evaluate(&cli, &bytes)
        .iter()
        .map(|b| b["bbox"]["min"][0].as_f64().unwrap())
        .collect();
    starts.sort_by(f64::total_cmp);
    assert_eq!(starts, [0.0, 30.0]);
}

fn document_of(model: &Model) -> Value {
    let (bytes, _) = written(model);
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn a_placement_the_source_hides_is_written_hidden() {
    let _integration_test = crate::parallel_test();
    // The second cube is hidden in the source: it is still placed, and hidden.
    let mut model = placed_twice();
    if let Some(assembly) = &mut model.assembly {
        assembly.placements[1].hidden = true;
    }
    let document = document_of(&model);
    let moved = document["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == "Moved")
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    assert_eq!(document["occurrences"].as_array().unwrap().len(), 2);
    assert_eq!(
        document["visibility"]["hidden_occurrences"],
        serde_json::json!([[moved]])
    );

    // Inside a sub-assembly placed twice, it is hidden in each placement of it.
    let mut outer = placed_twice();
    if let Some(assembly) = &mut outer.assembly {
        let mut inner = model.clone();
        inner.name = "pair".to_owned();
        assembly.parts = vec![inner];
    }
    let document = document_of(&outer);
    let hidden = document["visibility"]["hidden_occurrences"]
        .as_array()
        .unwrap();
    assert_eq!(hidden.len(), 2, "{hidden:?}");
    assert!(hidden
        .iter()
        .all(|path| path.as_array().unwrap().len() == 2));
    assert!(placed_twice_shows_nothing_hidden());
}

#[test]
fn an_import_only_write_keeps_a_hidden_placement_with_its_stored_body_hidden() {
    let _integration_test = crate::parallel_test();
    // Import-only writes no history; the hidden occurrence still holds its stored body.
    let mut model = placed_twice();
    if let Some(assembly) = &mut model.assembly {
        assembly.placements[1].hidden = true;
    }
    let mut bytes = Vec::new();
    SolidCraftWriter::new()
        .import_only(true)
        .sketches(false)
        .verification(Verification::Off)
        .write(&model, &mut bytes, &mut Report::default())
        .unwrap();
    let document = document(&bytes);
    let occurrences = document["occurrences"].as_array().unwrap();
    assert_eq!(occurrences.len(), 2, "{occurrences:?}");
    let moved = occurrences.iter().find(|o| o["name"] == "Moved").unwrap();
    assert_eq!(
        document["visibility"]["hidden_occurrences"],
        serde_json::json!([[moved["id"]]])
    );
    for occurrence in occurrences {
        let imports = document["features"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|feature| feature["component"] == occurrence["component"])
            .count();
        assert_eq!(imports, 1, "{occurrence:?}");
    }
}

fn placed_twice_shows_nothing_hidden() -> bool {
    document_of(&placed_twice())
        .get("visibility")
        .and_then(|v| v.get("hidden_occurrences"))
        .is_none()
}

#[test]
fn flattened_parts_keep_helper_info_once_per_part() {
    let _integration_test = crate::parallel_test();
    let mut model = placed_twice();
    let part = &mut model.assembly.as_mut().unwrap().parts[0];
    let mut wire = dutchman_core::ir_wire::to_value(&part.ir).unwrap();
    wire["model"]["features"] = serde_json::json!([
        {"id": "test:model:feature#helper", "ordinal": 0, "name": "Unused point", "suppressed": false, "definition": {"kind": "operation", "value": {"kind": "datum_point", "value": {"position": {"x": 0.0, "y": 0.0, "z": 0.0}}}}, "dependencies": [], "source_properties": {}, "source_content": [], "outputs": []},
        {"id": "test:model:feature#later", "ordinal": 1, "name": "Later", "suppressed": false, "definition": {"kind": "operation", "value": {"kind": "native", "value": {"kind": "Mystery", "parameters": {}}}}, "dependencies": [], "source_properties": {}, "source_content": [], "outputs": []}
    ]);
    part.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    let (_, report) = written(&model);
    let notes: Vec<_> = report
        .losses()
        .iter()
        .filter(|loss| loss.detail == "helper not converted: nothing uses it")
        .collect();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].severity, dutchman_core::Severity::Info);
    assert!(notes[0].subject.contains("Unused point"));
}

#[test]
fn freecad_external_body_links_replay_at_the_recipe_volumes_and_bounds() {
    let _integration_test = crate::parallel_test();
    if !Format::FreeCadDocument.can_convert() {
        return;
    }
    let input = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dutchman-core/tests/fixtures/freecad-1.1.4-A01/A01a.FCStd");
    let model = read(Format::FreeCadDocument, &input, &mut Report::default()).unwrap();
    let (bytes, _) = written(&model);
    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        return;
    };
    let mut bodies = evaluate(&cli, &bytes);
    assert_eq!(bodies.len(), 2);
    bodies.sort_by(|a, b| {
        a["bbox"]["min"][0]
            .as_f64()
            .unwrap()
            .total_cmp(&b["bbox"]["min"][0].as_f64().unwrap())
    });
    // CC0 recipe A01a, FreeCAD 1.1.4 manifest.json (0.01 mm, 1e-4 relative volume).
    for (body, volume, low, high) in [
        (&bodies[0], 6000.0, [-10.0, -15.0, 0.0], [10.0, 15.0, 10.0]),
        (
            &bodies[1],
            62831.8530718,
            [40.0, -30.0, 0.0],
            [100.0, 30.0, 40.0],
        ),
    ] {
        let actual = body["volume_mm3"].as_f64().unwrap();
        assert!((actual - volume).abs() <= volume * 1e-4, "{body}");
        for (axis, (low, high)) in low.into_iter().zip(high).enumerate() {
            assert!(
                (body["bbox"]["min"][axis].as_f64().unwrap() - low).abs() <= 0.01,
                "{body}"
            );
            assert!(
                (body["bbox"]["max"][axis].as_f64().unwrap() - high).abs() <= 0.01,
                "{body}"
            );
        }
    }
}

#[test]
fn sketch_and_joint_choices_leave_only_geometry_at_stored_placements() {
    let _integration_test = crate::parallel_test();
    let mut model = with_sketches();
    let assembly = model.assembly.as_mut().unwrap();
    assembly.stored_placements = assembly.placements.iter().map(|p| p.transform).collect();
    let stored = assembly.placements[1].transform;
    assembly.placements[1].transform[0][3] += 123.0;
    assembly.joints.push(dutchman_core::Joint {
        conflicting: false,
        as_built_group: false,
        a: vec![0],
        b: vec![1],
        frame_a: dutchman_core::placement::IDENTITY,
        frame_b: dutchman_core::placement::IDENTITY,
        suppressed: false,
        motion: dutchman_core::Motion::Rigid,
        flip: true,
    });
    for history in [false, true] {
        let mut bytes = Vec::new();
        let mut report = Report::default();
        SolidCraftWriter::new()
            .import_only(!history)
            .sketches(false)
            .joints(false)
            .verification(Verification::Off)
            .write(&model, &mut bytes, &mut report)
            .unwrap();
        let doc = document(&bytes);
        assert!(doc.get("assembly").is_none());
        assert!(doc["features"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["type"] != "sketch"));
        assert_eq!(doc["occurrences"][1]["transform"][3][0], stored[0][3]);
        assert_eq!(
            report
                .losses()
                .iter()
                .filter(
                    |loss| loss.subject == "joints" && loss.detail.contains("left out by choice")
                )
                .count(),
            1
        );
        assert!(!report
            .losses()
            .iter()
            .any(|loss| loss.detail.contains("for reference")));
    }
    let (bytes, _) = written(&model);
    let doc = document(&bytes);
    assert!(!doc["assembly"]["joints"].as_array().unwrap().is_empty());
    assert!(doc["features"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["type"] == "sketch"));
}

#[test]
fn reference_sketch_choice_applies_to_single_parts_and_component_parts() {
    let _integration_test = crate::parallel_test();
    let mut part = with_sketches();
    part.assembly = None;
    for assembly in [false, true] {
        let model = if assembly {
            let mut model = placed_twice();
            model.assembly.as_mut().unwrap().parts = vec![part.clone()];
            model
        } else {
            part.clone()
        };
        for history in [false, true] {
            for sketches in [false, true] {
                let mut bytes = Vec::new();
                let mut report = Report::default();
                SolidCraftWriter::new()
                    .import_only(!history)
                    .sketches(sketches)
                    .verification(Verification::Off)
                    .write(&model, &mut bytes, &mut report)
                    .unwrap();
                let doc = document(&bytes);
                let kept = doc["features"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|f| f["type"] == "sketch");
                assert_eq!(kept, sketches, "assembly={assembly}, history={history}");
            }
        }
    }
}

#[test]
fn parallel_parts_keep_the_complete_container_and_report_in_serial_order() {
    let _integration_test = crate::parallel_test();
    let mut models = vec![
        nested(),
        with_components(true),
        with_sketches(),
        jointed(),
        mixed_histories(),
    ];
    if Format::FreeCadDocument.can_convert() {
        for file in ["product_assembly.FCStd", "freecad-1.1.4-A01/A01a.FCStd"] {
            models.push(
                read(
                    Format::FreeCadDocument,
                    &Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../dutchman-core/tests/fixtures")
                        .join(file),
                    &mut Report::default(),
                )
                .unwrap(),
            );
        }
    }
    for model in models {
        for import_only in [false, true] {
            for sketches in [false, true] {
                let writer = SolidCraftWriter::new()
                    .verification(Verification::Off)
                    .import_only(import_only)
                    .sketches(sketches);
                let mut serial = Vec::new();
                let mut serial_report = Report::default();
                writer
                    .clone()
                    .threads(1)
                    .write(&model, &mut serial, &mut serial_report)
                    .unwrap();
                let mut parallel = Vec::new();
                let mut parallel_report = Report::default();
                writer
                    .threads(4)
                    .write(&model, &mut parallel, &mut parallel_report)
                    .unwrap();
                assert_eq!(serial, parallel, "{}", model.name);
                parallel_report.set_threads(1, 1);
                assert_eq!(
                    format!("{serial_report:?}"),
                    format!("{parallel_report:?}"),
                    "{}",
                    model.name
                );
            }
        }
    }
}

fn mixed_histories() -> Model {
    let mut model = placed_twice();
    let assembly = model.assembly.as_mut().unwrap();
    let mut part = assembly.parts[0].clone();
    part.name = "Repeated name".to_owned();
    let mut wire = dutchman_core::ir_wire::to_value(&part.ir).unwrap();
    let sphere = serde_json::json!({"id": "test:model:feature#sphere", "ordinal": 0, "name": "Ball", "suppressed": false, "outputs": [wire["geometry"]["bodies"][0]["id"]], "definition": {"kind": "operation", "value": {"kind": "sphere", "value": {"center": {"x": 5.0, "y": 5.0, "z": 5.0}, "radius": 5.0, "op": "new_body"}}}, "dependencies": [], "source_properties": {}, "source_content": []});
    wire["model"]["features"] = serde_json::json!([sphere]);
    part.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    assembly.parts.push(part.clone());
    wire["model"]["features"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"id": "test:model:feature#later", "ordinal": 1, "name": "Later", "suppressed": false, "definition": {"kind": "operation", "value": {"kind": "native", "value": {"kind": "Mystery", "parameters": {}}}}, "dependencies": [], "source_properties": {}, "source_content": [], "outputs": []}));
    part.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    assembly.parts.push(part.clone());
    // A restatement failure must retry serially and keep its Dropped note at this position.
    part.ir.geometry.faces.clear();
    assembly.parts.push(part.clone());
    part.ir.geometry.bodies.clear();
    assembly.parts.push(part);
    assembly.placements = assembly
        .parts
        .iter()
        .enumerate()
        .map(|(index, _)| Placement {
            unproven: false,
            hidden: false,
            name: None,
            part: index,
            transform: dutchman_core::placement::IDENTITY,
        })
        .collect();
    model
}

/// Every entry of a written design, in order, except the library picture SolidCraft rendered.
fn without_picture(design: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut archive = ZipArchive::new(Cursor::new(design)).unwrap();
    (0..archive.len())
        .filter_map(|index| {
            let mut file = archive.by_index(index).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            (!name.starts_with("cache/thumbnail.")).then_some((name, bytes))
        })
        .collect()
}

/// A report's whole content, except the line about the library picture.
fn report_without_picture(report: &Report) -> String {
    let mut text = format!("{report:?}");
    for loss in report.losses() {
        if loss.subject == "Parts library picture" {
            let line = format!("{loss:?}");
            text = text.replace(&format!(", {line}"), "").replace(&line, "");
        }
    }
    text
}

#[test]
fn parallel_replay_checks_keep_partial_histories_and_reports_identical() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        return;
    };
    let model = mixed_histories();
    let writer = SolidCraftWriter::new().verification(Verification::With(cli));
    let mut serial = Vec::new();
    let mut serial_report = Report::default();
    writer
        .clone()
        .threads(1)
        .write(&model, &mut serial, &mut serial_report)
        .unwrap();
    let mut parallel = Vec::new();
    let mut parallel_report = Report::default();
    writer
        .threads(4)
        .write(&model, &mut parallel, &mut parallel_report)
        .unwrap();
    // SolidCraft renders each design's library picture and can refuse one while the machine is
    // short of memory, so the picture and its report line may differ; nothing else may.
    assert_eq!(without_picture(&serial), without_picture(&parallel));
    parallel_report.set_threads(1, 1);
    assert_eq!(
        report_without_picture(&serial_report),
        report_without_picture(&parallel_report)
    );
}

/// CADIR face bindings use a BREP namespace independent of the component/body ids.
fn bound_components(mode: &str, stored: bool) -> Model {
    let mut model = with_components(false);
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    let face_ids: Vec<_> = wire["geometry"]["faces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|face| face["id"].as_str().unwrap().to_owned())
        .collect();
    let mut text = wire.to_string();
    for (n, id) in face_ids.iter().enumerate() {
        text = text.replace(id, &format!("f3d:brep/component.smb/brep:entity#{n}"));
    }
    wire = serde_json::from_str(&text).unwrap();
    let body = wire["geometry"]["bodies"][0]["id"].clone();
    wire["geometry"]["bodies"][0]
        .as_object_mut()
        .unwrap()
        .remove("color");
    wire["model"]["appearances"] = json!([
        {"id": "synthetic:test:appearance#red", "name": "Red paint", "base_color": {"r": 1.0, "g": 0.0, "b": 0.0, "a": 0.4}, "properties": {}, "textures": []},
        {"id": "synthetic:test:appearance#blue", "name": "Blue paint", "base_color": {"r": 0.0, "g": 0.0, "b": 1.0, "a": 1.0}, "properties": {}, "textures": []},
    ]);
    let mut bindings = Vec::new();
    if mode.starts_with("body") {
        bindings.push(json!({"id": "synthetic:test:appearance-binding#body", "target": {"entity": {"kind": "body", "value": body}}, "appearance": "synthetic:test:appearance#red", "channels": {}}));
    }
    if mode != "body" {
        for (n, face) in wire["geometry"]["faces"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            if mode == "body_face" && n != 0 {
                continue;
            }
            bindings.push(json!({"id": format!("synthetic:test:appearance-binding#{n}"), "target": {"entity": {"kind": "face", "value": face["id"]}}, "appearance": if mode.starts_with("body_") || (mode == "mixed" && n == 0) { "synthetic:test:appearance#blue" } else { "synthetic:test:appearance#red" }, "channels": {}}));
        }
    }
    wire["model"]["appearance_bindings"] = json!(bindings);
    if stored {
        // Design-layer stored features retain explicit body names. State the
        // original product name on the body, rather than relying on the former
        // reader to replace it with the history row's display name.
        wire["geometry"]["bodies"][0]["name"] = json!("Stored solid");
    }
    wire["model"]["features"] = if stored {
        json!([{"id": "synthetic:test:feature#stored", "ordinal": 0, "name": "Stored solid", "suppressed": false, "dependencies": [], "outputs": [body], "definition": {"kind": "operation", "value": {"kind": "stored_geometry", "value": {}}}, "source_properties": {}, "source_content": []}])
    } else {
        json!([])
    };
    model.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    model.assembly = dutchman_core::local_assembly(&model).unwrap();
    model
}

#[test]
fn component_appearance_bindings_color_imports_and_stored_solids() {
    let _integration_test = crate::parallel_test();
    for stored in [false, true] {
        for mode in [
            "uniform",
            "mixed",
            "body",
            "body_face",
            "body_uniform_faces",
        ] {
            let model = bound_components(mode, stored);
            let part = &model.assembly.as_ref().unwrap().parts[0];
            assert!(!part.ir.model.appearance_bindings.is_empty());
            assert_eq!(
                part.ir.model.appearances.len(),
                if mode == "mixed" || mode.starts_with("body_") {
                    2
                } else {
                    1
                }
            );
            let (bytes, report) = written(&model);
            let doc = document(&bytes);
            let import = doc["features"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["type"] == "import" && f["suppressed"] == false)
                .unwrap();
            let name = import["body_names"][0].as_str().unwrap();
            if mode == "mixed" {
                assert!(doc["appearances"]["bodies"]
                    .as_object()
                    .is_none_or(|b| b.is_empty()));
                let faces = doc["appearances"]["faces"].as_array().unwrap();
                assert_eq!(faces.len(), 6);
                assert!(faces.iter().all(|face| face["body"] == name));
                assert_eq!(
                    faces
                        .iter()
                        .filter(|f| f["look"]["color"] == json!([0, 0, 255]))
                        .count(),
                    1
                );
            } else {
                assert_eq!(
                    doc["appearances"]["bodies"][name]["color"],
                    json!([255, 0, 0])
                );
                assert!(
                    (doc["appearances"]["bodies"][name]["opacity"]
                        .as_f64()
                        .unwrap()
                        - 0.4)
                        .abs()
                        < 1e-6
                );
                assert_eq!(doc["appearances"]["bodies"][name]["name"], "Red paint");
                let faces = doc["appearances"]["faces"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                assert_eq!(
                    faces.len(),
                    match mode {
                        "body_face" => 1,
                        "body_uniform_faces" => 6,
                        _ => 0,
                    }
                );
                assert!(faces
                    .iter()
                    .all(|f| f["body"] == name && f["look"]["color"] == json!([0, 0, 255])));
            }
            let component = import["component"].clone();
            assert_eq!(
                doc["occurrences"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|o| o["component"] == component)
                    .count(),
                2
            );
            assert!(
                !report
                    .losses()
                    .iter()
                    .any(|loss| loss.subject == "appearance"),
                "{:?}",
                report.losses()
            );
        }
    }
}

#[test]
fn missing_face_appearance_bindings_are_reported() {
    let _integration_test = crate::parallel_test();
    let mut model = bound_components("uniform", false);
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    wire["model"]["appearance_bindings"].as_array_mut().unwrap().push(json!({"id": "synthetic:test:appearance-binding#missing", "target": {"entity": {"kind": "face", "value": "f3d:brep/component.smb/brep:entity#missing"}}, "appearance": "synthetic:test:appearance#red", "channels": {}}));
    model.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    model.assembly = dutchman_core::local_assembly(&model).unwrap();
    let (_, report) = written(&model);
    assert!(
        report
            .losses()
            .iter()
            .any(|loss| loss.subject == "appearance"
                && loss.severity == dutchman_core::Severity::Dropped
                && loss.code.as_deref() == Some("dutchman/appearance.target-absent")
                && loss
                    .detail
                    .contains("synthetic:test:appearance-binding#missing")),
        "{:?}",
        report.losses()
    );
}

#[test]
fn solidcraft_inherits_component_appearance_bindings_in_both_placements() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) else {
        return;
    };
    for stored in [false, true] {
        // From SolidCraft 0.26.0, OBJ export writes body colors to a material file and the
        // appearance list names only faces that override their body. Older releases open the
        // same colored design and list every face with its effective color.
        let current_listing = dutchman_solidcraft::solidcraft_version(
            &dutchman_solidcraft::Verification::With(cli.clone()),
        )
        .and_then(|line| {
            line.split_whitespace()
                .last()?
                .trim_start_matches('v')
                .parse::<dutchman_solidcraft::SolidCraftVersion>()
                .ok()
        })
        .is_some_and(|version| version >= "0.26.0".parse().unwrap());
        for mode in [
            "uniform",
            "mixed",
            "body",
            "body_face",
            "body_uniform_faces",
        ] {
            let (bytes, _) = written(&bound_components(mode, stored));
            let dir = tempfile::tempdir().unwrap();
            let design = dir.path().join("pair.solidcraft");
            std::fs::write(&design, &bytes).unwrap();
            let measured = evaluate(&cli, &bytes);
            assert_eq!(measured.len(), 2);
            let script = dir.path().join("looks.json");
            let doc = document(&bytes);
            let name = doc["features"]
                .as_array()
                .unwrap()
                .iter()
                .find(|feature| feature["type"] == "import" && feature["suppressed"] == false)
                .unwrap()["body_names"][0]
                .clone();
            // Appearance queries address definition bodies. OBJ material export resolves
            // their colors for each placed body, including the second world-name alias.
            let mesh = dir.path().join("pair.obj");
            let commands = vec![
                json!({"command": "appearance.list", "params": {"body": name}}),
                json!({"command": "file.export", "params": {"path": mesh}}),
            ];
            std::fs::write(&script, json!(commands).to_string()).unwrap();
            let output = dir.path().join("looks.out.json");
            let status = std::process::Command::new(&cli)
                .arg("run")
                .arg(&script)
                .arg("--in")
                .arg(&design)
                .arg("--results")
                .arg("--json-out")
                .arg(&output)
                .status()
                .unwrap();
            assert!(status.success());
            let results: Value = serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
            if mode != "mixed" && current_listing {
                let materials = std::fs::read_to_string(dir.path().join("pair.mtl")).unwrap();
                assert_eq!(
                    materials
                        .lines()
                        .filter(|line| *line == "Kd 1.000 0.000 0.000")
                        .count(),
                    2,
                    "{materials}"
                );
            }
            for result in results.as_array().unwrap().iter().take(1) {
                if mode == "mixed" {
                    assert_eq!(
                        result["body"]["faces"].as_array().unwrap().len(),
                        6,
                        "{results}"
                    );
                    assert_eq!(
                        result["body"]["faces"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|face| face["appearance"]["color"] == "#0000ff")
                            .count(),
                        1,
                        "{results}"
                    );
                } else {
                    assert_eq!(
                        result["body"]["appearance"]["color"], "#ff0000",
                        "{results}"
                    );
                    assert!(
                        (result["body"]["appearance"]["opacity"].as_f64().unwrap() - 0.4).abs()
                            < 1e-6,
                        "{results}"
                    );
                    if current_listing {
                        assert_eq!(
                            result["body"]["faces"].as_array().unwrap().len(),
                            match mode {
                                "body_face" => 1,
                                "body_uniform_faces" => 6,
                                _ => 0,
                            },
                            "{results}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn component_appearance_bindings_do_not_color_an_unpainted_namesake() {
    let _integration_test = crate::parallel_test();
    let mut model = bound_components("body", false);
    let assembly = model.assembly.as_mut().unwrap();
    let coloured = assembly.parts[0].clone();
    assembly.parts[0].ir.model.appearance_bindings.clear();
    assembly.parts[0].ir.model.appearances.clear();
    assembly.parts.push(coloured);
    assembly.placements[1].part = 1;
    let (bytes, report) = written(&model);
    let doc = document(&bytes);
    let imports: Vec<_> = doc["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["type"] == "import" && f["suppressed"] == false)
        .collect();
    let first = imports[0]["body_names"][0].as_str().unwrap();
    let second = imports[1]["body_names"][0].as_str().unwrap();
    assert_ne!(first, second);
    assert!(doc["appearances"]["bodies"].get(first).is_none());
    assert_eq!(
        doc["appearances"]["bodies"][second]["color"],
        json!([255, 0, 0])
    );
    assert!(
        !report
            .losses()
            .iter()
            .any(|loss| loss.subject == "appearance"),
        "{:?}",
        report.losses()
    );
}

fn occurrence_rows(o: &Value) -> dutchman_core::placement::Placement3x4 {
    std::array::from_fn(|r| std::array::from_fn(|c| o["transform"][c][r].as_f64().unwrap()))
}

fn assert_proper_occurrences(doc: &Value) {
    for o in doc["occurrences"].as_array().unwrap() {
        let t = occurrence_rows(o);
        let (r, reflected) = dutchman_core::placement::rigid(&t).unwrap();
        assert!(!reflected, "{o}");
        for (a, b) in t.iter().flatten().zip(r.iter().flatten()) {
            assert!((a - b).abs() < 1e-12, "{o}");
        }
    }
}

fn definition_model(bytes: &[u8], component: &Value) -> Model {
    let doc = document(bytes);
    let feature = doc["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["component"] == *component && f["type"] == "import" && f["suppressed"] == false)
        .unwrap();
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut step = Vec::new();
    zip.by_name(feature["step_blob"].as_str().unwrap())
        .unwrap()
        .read_to_end(&mut step)
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("definition.step");
    std::fs::write(&path, step).unwrap();
    read(Format::Step, &path, &mut Report::default()).unwrap()
}

fn definition_points(bytes: &[u8], component: &Value) -> Vec<[f64; 3]> {
    definition_model(bytes, component)
        .ir
        .geometry
        .points
        .iter()
        .map(|p| {
            let p = p.position().get();
            [p.x, p.y, p.z]
        })
        .collect()
}

fn placed_points(points: &[[f64; 3]], t: &dutchman_core::placement::Placement3x4) -> Vec<[f64; 3]> {
    let mut points: Vec<_> = points
        .iter()
        .map(|p| std::array::from_fn(|r| (0..3).map(|c| t[r][c] * p[c]).sum::<f64>() + t[r][3]))
        .collect();
    points.sort_by(|a, b| {
        a.iter()
            .zip(b)
            .map(|(a, b)| a.total_cmp(b))
            .find(|c| !c.is_eq())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    points
}

fn assert_same_points(a: &[[f64; 3]], b: &[[f64; 3]]) {
    assert_eq!(a.len(), b.len());
    for (a, b) in a.iter().flatten().zip(b.iter().flatten()) {
        assert!((a - b).abs() < 1e-7, "{a} != {b}");
    }
}

#[test]
fn reflection_definitions_share_geometry_and_write_only_proper_occurrences() {
    let _integration_test = crate::parallel_test();
    use dutchman_core::placement::{compose, IDENTITY, MIRROR_X};
    let mut model = placed_twice();
    let a = model.assembly.as_mut().unwrap();
    let turn = [
        [0.0, -1.0, 0.0, 30.0],
        [1.0, 0.0, 0.0, 4.0],
        [0.0, 0.0, 1.0, 2.0],
    ];
    a.placements[1].transform = compose(&turn, &MIRROR_X);
    let mut third = a.placements[1].clone();
    third.transform = MIRROR_X;
    a.placements.push(third);
    let source = a.placements[1].transform;
    let (bytes, report) = written(&model);
    let doc = document(&bytes);
    assert_proper_occurrences(&doc);
    assert_eq!(doc["components"].as_array().unwrap().len(), 2);
    let occurrences = doc["occurrences"].as_array().unwrap();
    assert_ne!(occurrences[0]["component"], occurrences[1]["component"]);
    assert_eq!(occurrences[1]["component"], occurrences[2]["component"]);
    assert_eq!(occurrence_rows(&occurrences[0]), IDENTITY);
    let original = definition_points(&bytes, &occurrences[0]["component"]);
    let mirrored = definition_points(&bytes, &occurrences[1]["component"]);
    assert_same_points(
        &placed_points(&original, &MIRROR_X),
        &placed_points(&mirrored, &IDENTITY),
    );
    assert_same_points(
        &placed_points(&original, &source),
        &placed_points(&mirrored, &occurrence_rows(&occurrences[1])),
    );
    assert!(report.losses().iter().any(|n| n.severity == dutchman_core::Severity::Info && n.detail == "2 occurrences placed by a reflection were written with a mirrored copy of their component"));
    if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
        let bodies = evaluate(&cli, &bytes);
        assert_eq!(bodies.len(), 3);
        for body in &bodies {
            let volume = body["volume_mm3"].as_f64().unwrap();
            assert!((volume - 1000.0).abs() < 1e-6, "{body}");
        }
        // The turned mirror image of the cube [0,10]^3 spans x 20..30, y -6..4, z 2..12.
        assert!(bodies.iter().any(|b| {
            let corners = [&b["bbox"]["min"], &b["bbox"]["max"]];
            [[20.0, -6.0, 2.0], [30.0, 4.0, 12.0]]
                .iter()
                .zip(corners)
                .all(|(want, got)| {
                    (0..3).all(|i| (got[i].as_f64().unwrap() - want[i]).abs() < 1e-6)
                })
        }));
    }
}

/// An invented L plate, 40 x 20 plus 10 x 10, from Z = -4 to 0. The 4 x 4
/// blind square hole has its mouth centered at (30, 10, 0) and stops at Z = -2.
/// Unequal legs rule out vertical symmetry planes; the blind hole rules out the
/// mid-thickness plane. All faces are planar, so signed tetrahedra give exact mass
/// properties without a kernel, tessellation, or a bounding-box approximation.
fn one_sided_plate() -> Model {
    use std::collections::BTreeMap;
    let mut wire =
        dutchman_core::ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
    let outline = [
        [0.0, 0.0],
        [40.0, 0.0],
        [40.0, 20.0],
        [10.0, 20.0],
        [10.0, 30.0],
        [0.0, 30.0],
    ];
    let hole = [[28.0, 8.0], [32.0, 8.0], [32.0, 12.0], [28.0, 12.0]];
    let mut positions = Vec::new();
    for z in [-4.0, 0.0] {
        positions.extend(outline.map(|[x, y]| [x, y, z]));
    }
    for z in [0.0, -2.0] {
        positions.extend(hole.map(|[x, y]| [x, y, z]));
    }
    // Outward rings, including the clockwise inner boundary of the top face.
    let mut rings = vec![
        vec![(0..6).rev().collect::<Vec<_>>()],
        vec![(6..12).collect(), (12..16).rev().collect()],
        vec![(16..20).collect()],
    ];
    for i in 0..6 {
        let j = (i + 1) % 6;
        rings.push(vec![vec![i, j, j + 6, i + 6]]);
    }
    for i in 0..4 {
        let j = (i + 1) % 4;
        rings.push(vec![vec![12 + i, 12 + j, 16 + j, 16 + i]]);
    }
    let id = |kind: &str, n: usize| format!("synthetic:plate:{kind}#{n}");
    let g = &mut wire["geometry"];
    let shell = g["shells"][0]["id"].clone();
    let mut arenas: BTreeMap<&str, Vec<Value>> = [
        "points", "vertices", "curves", "edges", "coedges", "loops", "surfaces", "faces",
    ]
    .into_iter()
    .map(|key| (key, Vec::new()))
    .collect();
    for (i, p) in positions.iter().enumerate() {
        arenas
            .get_mut("points")
            .unwrap()
            .push(json!({"id":id("point", i), "position":common::xyz(*p)}));
        arenas
            .get_mut("vertices")
            .unwrap()
            .push(json!({"id":id("vertex", i), "point":id("point", i)}));
    }
    let mut edges = BTreeMap::<(usize, usize), usize>::new();
    let mut uses = BTreeMap::<usize, Vec<usize>>::new();
    for (f, boundaries) in rings.iter().enumerate() {
        let ring = &boundaries[0];
        let [a, b, c] = [positions[ring[0]], positions[ring[1]], positions[ring[2]]];
        let u = std::array::from_fn::<_, 3, _>(|i| b[i] - a[i]);
        let v = std::array::from_fn::<_, 3, _>(|i| c[i] - b[i]);
        let normal = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let length = normal.iter().map(|x| x * x).sum::<f64>().sqrt();
        let normal = normal.map(|x| x / length);
        let length = u.iter().map(|x| x * x).sum::<f64>().sqrt();
        let axis = u.map(|x| x / length);
        arenas.get_mut("surfaces").unwrap().push(json!({"id":id("surface", f), "geometry":{"kind":"solved", "value":{
            "kind":"plane", "origin":common::xyz(a), "normal":common::xyz(normal), "u_axis":common::xyz(axis)}}}));
        let mut loops = Vec::new();
        for ring in boundaries {
            let l = arenas["loops"].len();
            loops.push(id("loop", l));
            let mut coedges = Vec::new();
            for (i, &from) in ring.iter().enumerate() {
                let to = ring[(i + 1) % ring.len()];
                let key = (from.min(to), from.max(to));
                let next = edges.len();
                let e = *edges.entry(key).or_insert(next);
                if e == next {
                    let a = positions[key.0];
                    let b = positions[key.1];
                    let d = std::array::from_fn::<_, 3, _>(|i| b[i] - a[i]);
                    let length = d.iter().map(|x| x * x).sum::<f64>().sqrt();
                    arenas.get_mut("curves").unwrap().push(json!({"id":id("curve", e), "geometry":{"kind":"solved", "value":{
                        "kind":"line", "origin":common::xyz(a), "direction":common::xyz(d.map(|x| x / length))}}}));
                    arenas
                        .get_mut("edges")
                        .unwrap()
                        .push(json!({"id":id("edge", e),
                        "carrier":{"curve":id("curve", e), "param_range":[0.0, length]},
                        "ends":{"start":id("vertex", key.0), "end":id("vertex", key.1)}}));
                }
                let coedge = arenas["coedges"].len();
                uses.entry(e).or_default().push(coedge);
                coedges.push(id("coedge", coedge));
                arenas.get_mut("coedges").unwrap().push(json!({"id":id("coedge", coedge),
                    "owner_loop":id("loop", l), "edge":id("edge", e), "radial_next":id("coedge", coedge),
                    "sense":if from == key.0 {"forward"} else {"reversed"}, "pcurves":[]}));
            }
            arenas
                .get_mut("loops")
                .unwrap()
                .push(json!({"id":id("loop", l), "face":id("face", f),
                "boundary":{"kind":"ring", "coedges":coedges, "vertex_uses":[]}}));
        }
        arenas.get_mut("faces").unwrap().push(json!({"id":id("face", f), "shell":shell,
            "surface":id("surface", f), "sense":"forward", "loops":{"kind":"classified", "outer":loops[0], "inner":loops[1..]}}));
    }
    for pair in uses.values() {
        assert_eq!(pair.len(), 2, "each edge must close between two faces");
        arenas.get_mut("coedges").unwrap()[pair[0]]["radial_next"] = json!(id("coedge", pair[1]));
        arenas.get_mut("coedges").unwrap()[pair[1]]["radial_next"] = json!(id("coedge", pair[0]));
    }
    for (arena, rows) in arenas {
        g[arena] = json!(rows);
    }
    g["bodies"][0]["name"] = json!("One-sided plate");
    let mut ir = common::legacy::from_str(&wire.to_string()).unwrap();
    ir.finalize();
    Model {
        ir,
        name: "One-sided plate".into(),
        source_file: None,
        source_step: None,
        assembly: None,
        fidelity: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: None,
    }
}

/// Start at the cadmpeg model boundary, rather than constructing Dutchman's assembly
/// by hand: definition slicing, pose selection, and the component tree all run too.
fn plate_assembly(
    part: Model,
    placements: &[dutchman_core::placement::Placement3x4],
    outer: Option<dutchman_core::placement::Placement3x4>,
) -> Model {
    let mut wire = dutchman_core::ir_wire::to_value(&part.ir).unwrap();
    let body = wire["geometry"]["bodies"][0]["id"].clone();
    let plate = "synthetic:plate:product-definition#part";
    let holder = "synthetic:plate:product-definition#holder";
    let file = "synthetic:plate:product-definition#file";
    let occurrence = |i| format!("synthetic:plate:occurrence#{i}");
    let children: Vec<_> = (0..placements.len()).map(occurrence).collect();
    let top = occurrence(placements.len());
    wire["model"]["product_definitions"] = json!([
        {"id":plate, "kind":"part", "label":"One-sided plate", "bodies":[body],
            "storage":{"kind":"embedded"}, "occurrences":[], "instance_bodies":[], "sketches":[], "bom_properties":{}},
        {"id":holder, "kind":"assembly", "label":"Holder", "bodies":[],
            "storage":{"kind":"embedded"}, "occurrences":if outer.is_some() {json!(children)} else {json!([])},
            "instance_bodies":[], "sketches":[], "bom_properties":{}},
        {"id":file, "kind":"assembly", "label":"Plate assembly", "bodies":[],
            "storage":{"kind":"file", "document":{}}, "occurrences":if outer.is_some() {json!([top])} else {json!(children)},
            "instance_bodies":[], "sketches":[], "bom_properties":{}}
    ]);
    let mut rows: Vec<_> = placements
        .iter()
        .enumerate()
        .map(|(i, transform)| {
            json!({"id":occurrence(i), "prototype":plate, "overrides":[], "transform":transform})
        })
        .collect();
    if let Some(transform) = outer {
        rows.push(json!({"id":top, "prototype":holder, "overrides":[], "transform":transform}));
    }
    wire["model"]["occurrences"] = json!(rows);
    let mut model = Model {
        ir: common::legacy::from_str(&wire.to_string()).unwrap(),
        name: "Plate assembly".into(),
        source_file: Some("invented-plate-assembly.sldasm".into()),
        ..part
    };
    let (volume, center) = plate_mass(&model);
    assert!((volume - 3568.0).abs() < 1e-7);
    assert_same_points(
        &[center, plate_hole(&model)],
        &[PLATE_CENTER, [30.0, 10.0, 0.0]],
    );
    model.assembly = dutchman_core::local_assembly(&model).unwrap();
    assert!(model.assembly.is_some());
    model
}

fn boundary_polygon(model: &Model, boundary_index: usize) -> Vec<[f64; 3]> {
    use cadmpeg_ir::topology::Sense;
    let g = &model.ir.geometry;
    g.loops[boundary_index]
        .coedges()
        .iter()
        .map(|id| {
            let coedge = g.coedges.iter().find(|c| c.id == *id).unwrap();
            let edge = g.edges.iter().find(|e| e.id == coedge.edge).unwrap();
            let vertex = if coedge.sense == Sense::Forward {
                edge.start()
            } else {
                edge.end()
            }
            .unwrap();
            let vertex = g.vertices.iter().find(|v| v.id == *vertex).unwrap();
            let p = g
                .points
                .iter()
                .find(|p| p.id == vertex.point)
                .unwrap()
                .position()
                .get();
            [p.x, p.y, p.z]
        })
        .collect()
}

/// Integrate the actual written STEP's oriented boundary, including the hole's
/// negative contribution. Signed tetrahedra also catch an inside-out mirrored shell.
fn plate_mass(model: &Model) -> (f64, [f64; 3]) {
    use cadmpeg_ir::geometry::SolvedSurfaceGeometry;
    use dutchman_core::placement::IDENTITY;
    let g = &model.ir.geometry;
    for body in &g.bodies {
        assert_eq!(
            body.transform.map(|t| t.affine_rows()).unwrap_or(IDENTITY),
            IDENTITY
        );
    }
    // A vertex-only measurement would miss a reflection that moved the corners
    // but left their carrier planes behind. Check the written carriers as well.
    for face in &g.faces {
        let plane = g
            .surfaces
            .iter()
            .find(|s| s.id == face.surface)
            .unwrap()
            .geometry
            .solved()
            .and_then(|s| match s {
                SolvedSurfaceGeometry::Plane(p) => Some(p),
                _ => None,
            })
            .unwrap();
        let origin = plane.origin().get();
        let normal = plane.frame().axis().as_raw();
        for id in face.loops.stated() {
            let index = g.loops.iter().position(|l| l.id == *id).unwrap();
            for [x, y, z] in boundary_polygon(model, index) {
                let distance = (x - origin.x) * normal.x
                    + (y - origin.y) * normal.y
                    + (z - origin.z) * normal.z;
                assert!(
                    distance.abs() < 1e-7,
                    "corner off its written plane: {distance}"
                );
            }
        }
    }
    let mut volume = 0.0;
    let mut moment = [0.0; 3];
    for boundary_index in 0..model.ir.geometry.loops.len() {
        let polygon = boundary_polygon(model, boundary_index);
        let a = polygon[0];
        for triangle in polygon[1..].windows(2) {
            let [b, c] = [triangle[0], triangle[1]];
            let v = (a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                / 6.0;
            volume += v;
            for (i, moment) in moment.iter_mut().enumerate() {
                *moment += v * (a[i] + b[i] + c[i]) / 4.0;
            }
        }
    }
    (volume, moment.map(|m| m / volume))
}

fn plate_hole(model: &Model) -> [f64; 3] {
    // Only the mouth face has two rings. Identify the hole by geometry, not ids
    // or arena order, which change when STEP is written and read back.
    let face = model
        .ir
        .geometry
        .faces
        .iter()
        .find(|f| f.loops.stated().count() == 2)
        .unwrap();
    let rings: Vec<_> = face
        .loops
        .stated()
        .map(|id| {
            let boundary_index = model
                .ir
                .geometry
                .loops
                .iter()
                .position(|l| l.id == *id)
                .unwrap();
            boundary_polygon(model, boundary_index)
        })
        .collect();
    let hole = rings.iter().find(|ring| ring.len() == 4).unwrap();
    std::array::from_fn(|i| hole.iter().map(|p| p[i]).sum::<f64>() / 4.0)
}

fn move_plate_point(t: &dutchman_core::placement::Placement3x4, p: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| t[i][3] + (0..3).map(|j| t[i][j] * p[j]).sum::<f64>())
}

/// Follow written occurrences from the root, including every use of a shared
/// definition. The resulting transforms come only from document.json.
fn placed_plate_geometry(bytes: &[u8]) -> Vec<([f64; 3], [f64; 3], f64)> {
    use dutchman_core::placement::{compose, IDENTITY};
    let doc = document(bytes);
    let mut pending = vec![(json!(0), IDENTITY)];
    let mut placed = Vec::new();
    let mut visits = 0;
    while let Some((parent, world)) = pending.pop() {
        visits += 1;
        assert!(visits <= 100, "written occurrence tree must be finite");
        for o in doc["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|o| o["parent"] == parent)
        {
            let component = &o["component"];
            let t = compose(&world, &occurrence_rows(o));
            if doc["features"].as_array().unwrap().iter().any(|f| {
                f["component"] == *component && f["type"] == "import" && f["suppressed"] == false
            }) {
                let part = definition_model(bytes, component);
                assert_eq!(part.ir.geometry.bodies.len(), 1);
                let (volume, center) = plate_mass(&part);
                placed.push((
                    move_plate_point(&t, plate_hole(&part)),
                    move_plate_point(&t, center),
                    volume,
                ));
            }
            pending.push((component.clone(), t));
        }
    }
    placed.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
    placed
}

fn assert_plate_geometry(bytes: &[u8], report: &Report, expected: &[([f64; 3], [f64; 3])]) {
    assert_proper_occurrences(&document(bytes));
    let placed = placed_plate_geometry(bytes);
    assert_eq!(placed.len(), expected.len());
    // The report counts every written occurrence, a holder of parts included.
    let occurrences = document(bytes)["occurrences"].as_array().unwrap().len();
    assert_eq!(report.completeness().unwrap().placed, occurrences as u64);
    for ((hole, center, volume), (want_hole, want_center)) in placed.iter().zip(expected) {
        assert_same_points(&[*hole, *center], &[*want_hole, *want_center]);
        assert!((volume - 3568.0).abs() < 1e-7, "signed volume: {volume}");
    }
    if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
        let mut bodies = evaluate(&cli, bytes);
        bodies.sort_by(|a, b| {
            a["center_of_mass"][0]
                .as_f64()
                .unwrap()
                .total_cmp(&b["center_of_mass"][0].as_f64().unwrap())
        });
        assert_eq!(bodies.len(), expected.len());
        for (body, (_, want_center)) in bodies.iter().zip(expected) {
            let center = std::array::from_fn(|i| body["center_of_mass"][i].as_f64().unwrap());
            assert_same_points(&[center], &[*want_center]);
            assert!(
                (body["volume_mm3"].as_f64().unwrap() - 3568.0).abs() < 1e-6,
                "{body}"
            );
        }
    }
}

// Hand calculation: V = 4*(40*20 + 10*10) - 4*4*2 = 3568.
// First moments: (66000, 42000, -7200) - 32*(30, 10, -1).
const PLATE_CENTER: [f64; 3] = [4065.0 / 223.0, 2605.0 / 223.0, -448.0 / 223.0];
const SHIFTED_MIRROR: dutchman_core::placement::Placement3x4 = [
    [-1.0, 0.0, 0.0, 100.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

#[test]
fn reflected_one_sided_plate_places_its_hole_and_mass() {
    let _integration_test = crate::parallel_test();
    let model = plate_assembly(one_sided_plate(), &[SHIFTED_MIRROR], None);
    let (bytes, report) = written(&model);
    let [x, y, z] = PLATE_CENTER;
    assert_plate_geometry(&bytes, &report, &[([70.0, 10.0, 0.0], [100.0 - x, y, z])]);
}

#[test]
fn reflected_one_sided_plate_inside_a_turned_holder_places_its_hole_and_mass() {
    let _integration_test = crate::parallel_test();
    // Parent: (x,y,z) -> (200-y, 50+x, 10+z).
    let outer = [
        [0.0, -1.0, 0.0, 200.0],
        [1.0, 0.0, 0.0, 50.0],
        [0.0, 0.0, 1.0, 10.0],
    ];
    let model = plate_assembly(one_sided_plate(), &[SHIFTED_MIRROR], Some(outer));
    let (bytes, report) = written(&model);
    let [x, y, z] = PLATE_CENTER;
    assert_plate_geometry(
        &bytes,
        &report,
        &[([190.0, 120.0, 10.0], [200.0 - y, 150.0 - x, 10.0 + z])],
    );
}

#[test]
fn reflected_holder_mirrors_a_plate_and_cancels_an_inner_reflection() {
    let _integration_test = crate::parallel_test();
    use dutchman_core::placement::{IDENTITY, MIRROR_X};
    // The two child holes become 100-30 and 100-(-30), respectively.
    let model = plate_assembly(
        one_sided_plate(),
        &[IDENTITY, MIRROR_X],
        Some(SHIFTED_MIRROR),
    );
    let (bytes, report) = written(&model);
    let [x, y, z] = PLATE_CENTER;
    assert_plate_geometry(
        &bytes,
        &report,
        &[
            ([70.0, 10.0, 0.0], [100.0 - x, y, z]),
            ([130.0, 10.0, 0.0], [100.0 + x, y, z]),
        ],
    );
}

#[test]
fn two_reflected_plates_share_one_mirrored_definition_and_keep_their_geometry() {
    let _integration_test = crate::parallel_test();
    use dutchman_core::placement::{IDENTITY, MIRROR_X};
    let model = plate_assembly(
        one_sided_plate(),
        &[IDENTITY, MIRROR_X, SHIFTED_MIRROR],
        None,
    );
    let (bytes, report) = written(&model);
    let doc = document(&bytes);
    let occurrences = doc["occurrences"].as_array().unwrap();
    assert_eq!(occurrences.len(), 3);
    assert_eq!(doc["components"].as_array().unwrap().len(), 2);
    assert_ne!(occurrences[0]["component"], occurrences[1]["component"]);
    assert_eq!(occurrences[1]["component"], occurrences[2]["component"]);
    let [x, y, z] = PLATE_CENTER;
    assert_plate_geometry(
        &bytes,
        &report,
        &[
            ([-30.0, 10.0, 0.0], [-x, y, z]),
            ([30.0, 10.0, 0.0], [x, y, z]),
            ([70.0, 10.0, 0.0], [100.0 - x, y, z]),
        ],
    );
}

#[test]
fn a_mirrored_one_sided_plate_reports_geometry_only_instead_of_unmirrored_history() {
    let _integration_test = crate::parallel_test();
    // An actual recipe for the source: extrude the L from -4 to 0, then cut a
    // square from the top down to -2. The mirrored definition must not keep it.
    let outer = common::sketch_on(
        1,
        1,
        "L outline",
        [0.0, 0.0, -4.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
    );
    let outline = [
        [0.0, 0.0],
        [40.0, 0.0],
        [40.0, 20.0],
        [10.0, 20.0],
        [10.0, 30.0],
        [0.0, 30.0],
    ];
    let lines = |n, ring: &[[f64; 2]]| {
        ring.iter()
            .enumerate()
            .map(|(i, &a)| common::line(n, i as u32 + 1, a, ring[(i + 1) % ring.len()]))
            .collect::<Vec<_>>()
    };
    let hole = [[28.0, -12.0], [32.0, -12.0], [32.0, -8.0], [28.0, -8.0]];
    let inner = common::sketch_on(
        2,
        3,
        "Blind hole",
        [0.0; 3],
        [0.0, 0.0, -1.0],
        [1.0, 0.0, 0.0],
    );
    let outer_lines = lines(1, &outline);
    let inner_lines = lines(2, &hole);
    let sketch_feature = |n, sketch| {
        common::feature(
            n,
            "Profile",
            json!({"kind":"sketch", "value":common::sketch_id(sketch)}),
        )
    };
    let part = common::with_design(
        one_sided_plate(),
        vec![
            sketch_feature(1, 1),
            common::feature(
                2,
                "Plate",
                common::extrude(1, Some(common::blind(4.0)), common::new_body()),
            ),
            sketch_feature(3, 2),
            common::feature(
                4,
                "Blind hole",
                common::extrude(2, Some(common::blind(2.0)), common::cut()),
            ),
        ],
        vec![(outer, outer_lines), (inner, inner_lines)],
        vec![],
    );
    // Install history on the sliced part; it belongs to this definition only.
    let mut model = plate_assembly(one_sided_plate(), &[SHIFTED_MIRROR], None);
    model.assembly.as_mut().unwrap().parts[0] = part;
    let (bytes, report) = written(&model);
    let doc = document(&bytes);
    let features = doc["features"].as_array().unwrap();
    assert_eq!(features.len(), 1, "no stray sketches or editable copy");
    assert_eq!(features[0]["type"], "import");
    assert_eq!(features[0]["suppressed"], false);
    assert!(report.losses().iter().any(|n| n.subject == "history"
        && n.detail
            .contains("mirrored definition written as imported geometry only")));
    let [x, y, z] = PLATE_CENTER;
    assert_plate_geometry(&bytes, &report, &[([70.0, 10.0, 0.0], [100.0 - x, y, z])]);
}

#[test]
fn reflection_leaves_no_original_of_a_part_that_is_only_placed_mirrored() {
    let _integration_test = crate::parallel_test();
    use dutchman_core::placement::{compose, MIRROR_X};
    let mut model = placed_twice();
    let a = model.assembly.as_mut().unwrap();
    for placement in &mut a.placements {
        placement.transform = compose(&placement.transform, &MIRROR_X);
    }
    let (bytes, report) = written(&model);
    let doc = document(&bytes);
    assert_proper_occurrences(&doc);
    // The one component there is has both occurrences. Another would show without any.
    let components = doc["components"].as_array().unwrap();
    assert_eq!(components.len(), 1);
    let occurrences = doc["occurrences"].as_array().unwrap();
    assert_eq!(occurrences.len(), 2);
    assert!(occurrences
        .iter()
        .all(|o| o["component"] == components[0]["id"]));
    assert_eq!(report.completeness().unwrap().placed, 2);
    if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
        assert_eq!(evaluate(&cli, &bytes).len(), 2);
    }
}

#[test]
fn a_placement_left_out_names_its_own_file_when_parts_move_up() {
    let _integration_test = crate::parallel_test();
    use dutchman_core::placement::MIRROR_X;
    let mut model = placed_twice();
    let a = model.assembly.as_mut().unwrap();
    a.parts.push(a.parts[0].clone());
    a.parts[0].source_file = Some("mirrored.ipt".to_owned());
    a.parts[1].source_file = Some("scaled.ipt".to_owned());
    // The original of the first part is left out, so the second one takes its place.
    a.placements[0].transform = MIRROR_X;
    a.placements[1].part = 1;
    for (i, row) in a.placements[1].transform.iter_mut().enumerate() {
        row[i] = 2.0;
    }
    let (_, report) = written(&model);
    let completeness = report.completeness().unwrap();
    assert_eq!(completeness.placed, 1);
    let left_out: Vec<_> = completeness
        .left_out
        .iter()
        .map(|group| (group.file.as_deref(), group.count))
        .collect();
    assert_eq!(left_out, [(Some("scaled.ipt"), 1)]);
}

/// A cube with one face on a surface that is the same plane, stated as a placed copy: it can be
/// written, but has no mirrored form.
fn no_mirrored_form(model: &mut Model) {
    use cadmpeg_ir::geometry::{PlacedSurface, SolvedSurfaceGeometry, SurfaceGeometry};
    let part = &mut model.assembly.as_mut().unwrap().parts[0];
    let surface = &mut part.ir.geometry.surfaces[0];
    let basis = surface.geometry.solved().unwrap().clone();
    let placed = PlacedSurface::try_new(
        Box::new(basis),
        cadmpeg_ir::transform::Transform::identity(),
    );
    surface.geometry = SurfaceGeometry::Solved(SolvedSurfaceGeometry::Transformed(placed.unwrap()));
}

#[test]
fn reflection_that_fails_keeps_the_original_and_makes_the_result_partial() {
    let _integration_test = crate::parallel_test();
    use dutchman_core::placement::MIRROR_X;
    let mut model = placed_twice();
    no_mirrored_form(&mut model);
    let a = model.assembly.as_mut().unwrap();
    let name = a.parts[0].name.clone();
    a.placements.truncate(1);
    a.placements[0].transform = MIRROR_X;
    let (bytes, report) = written(&model);
    let doc = document(&bytes);
    // The design is written, with the component as it is, which nothing places.
    assert_eq!(doc["components"].as_array().unwrap().len(), 1);
    assert_eq!(doc["occurrences"].as_array().unwrap().len(), 0);
    assert!(!doc["features"].as_array().unwrap().is_empty());
    assert!(report
        .losses()
        .iter()
        .any(|n| n.severity == dutchman_core::Severity::Dropped
            && n.detail.starts_with(&format!(
                "{name}: occurrences placed by a reflection are left out"
            ))));
    // This is what makes the result partial, with exit code 3.
    let why = report.incomplete_message().unwrap();
    assert!(why.contains(&format!("{name} (mirrored)")), "{why}");
    let completeness = report.completeness().unwrap();
    assert_eq!((completeness.placed, completeness.left_out_count()), (0, 1));
}

#[test]
fn reflection_that_fails_leaves_the_other_placements() {
    let _integration_test = crate::parallel_test();
    use dutchman_core::placement::MIRROR_X;
    let mut model = placed_twice();
    no_mirrored_form(&mut model);
    model.assembly.as_mut().unwrap().placements[1].transform = MIRROR_X;
    let (bytes, report) = written(&model);
    let doc = document(&bytes);
    assert_eq!(doc["components"].as_array().unwrap().len(), 1);
    assert_eq!(doc["occurrences"].as_array().unwrap().len(), 1);
    assert!(report.incomplete_message().is_some());
    let completeness = report.completeness().unwrap();
    assert_eq!((completeness.placed, completeness.left_out_count()), (1, 1));
}

#[test]
fn reflection_nested_placements_compose_and_cancel() {
    let _integration_test = crate::parallel_test();
    use dutchman_core::placement::{compose, IDENTITY, MIRROR_X};
    let mut model = nested();
    let assembly = model.assembly.as_mut().unwrap();
    assembly.placements[1].transform = MIRROR_X;
    let inner = assembly.parts[0].assembly.as_mut().unwrap();
    inner.placements[1].transform = compose(&inner.placements[1].transform, &MIRROR_X);
    let (bytes, _) = written(&model);
    let doc = document(&bytes);
    assert_proper_occurrences(&doc);
    let top = doc["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| {
            o["parent"] == 0
                && o["component"]
                    == doc["components"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|c| c["name"] == "pair (mirrored)")
                        .unwrap()["id"]
        })
        .unwrap();
    let children: Vec<_> = doc["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["parent"] == top["component"])
        .collect();
    assert_eq!(children.len(), 2);
    let original = definition_points(&bytes, &doc["occurrences"][0]["component"]);
    for (index, child) in children.iter().enumerate() {
        let geometry = definition_points(&bytes, &child["component"]);
        let source = model.assembly.as_ref().unwrap().parts[0]
            .assembly
            .as_ref()
            .unwrap()
            .placements[index]
            .transform;
        let expected = placed_points(&original, &compose(&MIRROR_X, &source));
        let actual = placed_points(
            &geometry,
            &compose(&occurrence_rows(top), &occurrence_rows(child)),
        );
        assert_same_points(&expected, &actual);
    }
    assert_eq!(occurrence_rows(top), IDENTITY);
    if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
        let bodies = evaluate(&cli, &bytes);
        assert_eq!(bodies.len(), 5);
        assert!(bodies
            .iter()
            .all(|b| (b["volume_mm3"].as_f64().unwrap() - 1000.0).abs() < 1e-6));
    }
}

#[test]
fn reflection_bad_placements_are_left_out_and_drift_is_repaired() {
    let _integration_test = crate::parallel_test();
    let mut model = placed_twice();
    let a = model.assembly.as_mut().unwrap();
    a.placements[0].transform[0][0] += 1e-8;
    a.placements[0].transform[1][0] += 1e-8;
    a.placements[1].transform[0][3] = f64::NAN;
    for t in [
        [
            [2.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
        [
            [1.0, 0.0001, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
    ] {
        let mut p = a.placements[0].clone();
        p.transform = t;
        a.placements.push(p);
    }
    let (bytes, report) = written(&model);
    let doc = document(&bytes);
    assert_proper_occurrences(&doc);
    assert_eq!(doc["occurrences"].as_array().unwrap().len(), 1);
    for (index, kind) in [(1, "non-finite"), (2, "scaled"), (3, "sheared")] {
        assert!(
            report
                .losses()
                .iter()
                .any(|n| n.severity == dutchman_core::Severity::Dropped
                    && n.detail.contains(&format!("Occurrence index {index}"))
                    && n.detail.contains(kind)),
            "{:?}",
            report.losses()
        );
    }
    assert_eq!(report.completeness().unwrap().placed, 1);
    assert_eq!(report.completeness().unwrap().placements(), 4);
}

#[test]
fn reflection_flattens_only_the_mirrored_definitions_history() {
    let _integration_test = crate::parallel_test();
    let mut model = bound_components("body", true);
    model.assembly.as_mut().unwrap().placements[1].transform = dutchman_core::placement::MIRROR_X;
    let (bytes, report) = written(&model);
    let doc = document(&bytes);
    assert_proper_occurrences(&doc);
    let original = &doc["occurrences"][0]["component"];
    let mirrored = &doc["occurrences"][1]["component"];
    let features = doc["features"].as_array().unwrap();
    let copy_features: Vec<_> = features
        .iter()
        .filter(|f| f["component"] == *mirrored)
        .collect();
    assert_eq!(copy_features.len(), 1);
    assert_eq!(copy_features[0]["type"], "import");
    assert_eq!(copy_features[0]["suppressed"], false);
    // The original keeps its stored geometry as history, which already is the part.
    assert!(features.iter().any(|f| f["component"] == *original
        && f["suppressed"] == false
        && f["name"] != "Original geometry (imported)"));
    assert!(report.losses().iter().any(|n| {
        n.subject == "history"
            && n.detail
                .contains("mirrored definition written as imported geometry only")
    }));
}

#[test]
fn reflection_validation_also_applies_to_restored_stored_placements() {
    let _integration_test = crate::parallel_test();
    let mut model = placed_twice();
    let a = model.assembly.as_mut().unwrap();
    a.stored_placements = vec![
        dutchman_core::placement::MIRROR_X,
        dutchman_core::placement::IDENTITY,
    ];
    a.placements[0].transform[0][0] = f64::NAN;
    let mut report = Report::default();
    let mut bytes = Vec::new();
    SolidCraftWriter::new()
        .joints(false)
        .verification(Verification::Off)
        .write(&model, &mut bytes, &mut report)
        .unwrap();
    let doc = document(&bytes);
    assert_proper_occurrences(&doc);
    assert_eq!(doc["occurrences"].as_array().unwrap().len(), 2);
    assert!(report
        .losses()
        .iter()
        .any(|n| n.subject == "placements" && n.severity == dutchman_core::Severity::Info));
}

/// Every placement in the world the assembly gives, one for each way of reaching a part.
fn solver_worlds(
    assembly: &Assembly,
    outer: &dutchman_core::placement::Placement3x4,
    out: &mut Vec<dutchman_core::placement::Placement3x4>,
) {
    use dutchman_core::placement::compose;
    for placement in &assembly.placements {
        let world = compose(outer, &placement.transform);
        out.push(world);
        if let Some(inner) = assembly.parts[placement.part].assembly.as_ref() {
            solver_worlds(inner, &world, out);
        }
    }
}

/// Every occurrence's placement in the world as the written document composes it: its own
/// transform after those of each occurrence of the component that holds it.
fn written_worlds(
    doc: &Value,
    occurrence: &Value,
    depth: usize,
) -> Vec<dutchman_core::placement::Placement3x4> {
    use dutchman_core::placement::compose;
    let own = occurrence_rows(occurrence);
    let parent = occurrence["parent"].as_u64().unwrap();
    if parent == 0 {
        return vec![own];
    }
    assert!(depth < 16, "occurrences nest inside themselves");
    doc["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|holder| holder["component"].as_u64() == Some(parent))
        .flat_map(|holder| written_worlds(doc, holder, depth + 1))
        .map(|holder| compose(&holder, &own))
        .collect()
}

#[test]
fn composed_written_placements_equal_the_assemblys_world_placements() {
    let _integration_test = crate::parallel_test();
    let inner = nested();
    let cube = inner.assembly.as_ref().unwrap().parts[1].clone();
    let turned = [
        [0.0, -1.0, 0.0, 7.0],
        [1.0, 0.0, 0.0, 3.0],
        [0.0, 0.0, 1.0, 1.0],
    ];
    let moved = [
        [1.0, 0.0, 0.0, -40.0],
        [0.0, 1.0, 0.0, 12.0],
        [0.0, 0.0, 1.0, 5.0],
    ];
    let top = Model {
        name: "top2".to_owned(),
        assembly: Some(Assembly {
            own_part: None,
            joints: Vec::new(),
            links: Vec::new(),
            left_out: Vec::new(),
            held: Vec::new(),
            joint_notes: Vec::new(),
            stored_placements: Vec::new(),
            identities: Vec::new(),
            definitions: Vec::new(),
            parts: vec![inner, cube.clone()],
            placements: [(0, turned), (0, moved), (1, turned)]
                .into_iter()
                .map(|(part, transform)| Placement {
                    unproven: false,
                    hidden: false,
                    name: None,
                    part,
                    transform,
                })
                .collect(),
        }),
        ..cube
    };
    let mut expected = Vec::new();
    solver_worlds(
        top.assembly.as_ref().unwrap(),
        &dutchman_core::placement::IDENTITY,
        &mut expected,
    );
    let (bytes, _) = written(&top);
    let doc = document(&bytes);
    let mut found: Vec<_> = doc["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|o| written_worlds(&doc, o, 0))
        .collect();
    // Occurrences inside a component placed more than once are reached once per copy, as
    // the solver reaches them; the multisets must agree.
    let key = |t: &dutchman_core::placement::Placement3x4| {
        t.iter()
            .flatten()
            .map(|v| (v * 1e6).round() as i64)
            .collect::<Vec<_>>()
    };
    expected.sort_by_key(key);
    found.sort_by_key(key);
    assert_eq!(expected.len(), found.len());
    for (a, b) in expected.iter().zip(&found) {
        assert_eq!(key(a), key(b), "{a:?} != {b:?}");
    }
}

/// A frame of two cubes, the second at `y`, with its own cube at the origin, as a part.
fn frame_with_cube_at(name: &str, y: f64) -> Model {
    let inner = nested();
    let cube = inner.assembly.as_ref().unwrap().parts[1].clone();
    let at = |x: f64, y: f64| [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, 0.0]];
    Model {
        name: name.to_owned(),
        assembly: Some(Assembly {
            own_part: None,
            joints: Vec::new(),
            links: Vec::new(),
            left_out: Vec::new(),
            held: Vec::new(),
            joint_notes: Vec::new(),
            stored_placements: Vec::new(),
            identities: Vec::new(),
            definitions: Vec::new(),
            parts: vec![cube.clone()],
            placements: vec![Placement {
                unproven: false,
                hidden: false,
                name: None,
                part: 0,
                transform: at(0.0, y),
            }],
        }),
        ..cube
    }
}

#[test]
fn layout_variants_and_a_mirrored_instance_write_at_their_world_placements() {
    let _integration_test = crate::parallel_test();
    let turned = [
        [0.0, -1.0, 0.0, 7.0],
        [1.0, 0.0, 0.0, 3.0],
        [0.0, 0.0, 1.0, 1.0],
    ];
    let moved = [
        [1.0, 0.0, 0.0, -40.0],
        [0.0, 1.0, 0.0, 12.0],
        [0.0, 0.0, 1.0, 5.0],
    ];
    let reflected = dutchman_core::placement::compose(&dutchman_core::placement::MIRROR_X, &moved);
    // Two definitions of one frame, whose cube sits in a different place in each, placed
    // three times: the second layout twice, once of them mirrored.
    let (first, second) = (
        frame_with_cube_at("Frame", 5.0),
        frame_with_cube_at("Frame (2)", 60.0),
    );
    let cube = first.assembly.as_ref().unwrap().parts[0].clone();
    let top = Model {
        name: "variants".to_owned(),
        assembly: Some(Assembly {
            own_part: None,
            joints: Vec::new(),
            links: Vec::new(),
            left_out: Vec::new(),
            held: Vec::new(),
            joint_notes: Vec::new(),
            stored_placements: Vec::new(),
            identities: Vec::new(),
            definitions: Vec::new(),
            parts: vec![first, second],
            placements: [(0, turned), (1, moved), (1, reflected)]
                .into_iter()
                .map(|(part, transform)| Placement {
                    unproven: false,
                    hidden: false,
                    name: None,
                    part,
                    transform,
                })
                .collect(),
        }),
        ..cube
    };
    let mut expected = Vec::new();
    solver_worlds(
        top.assembly.as_ref().unwrap(),
        &dutchman_core::placement::IDENTITY,
        &mut expected,
    );
    let (bytes, _) = written(&top);
    let doc = document(&bytes);
    let names: Vec<&str> = doc["components"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert!(
        names.contains(&"Frame") && names.contains(&"Frame (2)"),
        "{names:?}"
    );
    assert!(names.iter().any(|n| n.contains("mirrored")), "{names:?}");
    let found: Vec<_> = doc["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|o| written_worlds(&doc, o, 0))
        .collect();
    assert_eq!(expected.len(), found.len());
    // The reflected instance is written as a mirrored definition at the rotation part of
    // its placement, so its cube is compared by position rather than by matrix.
    let origin = |t: &dutchman_core::placement::Placement3x4| {
        [t[0][3], t[1][3], t[2][3]].map(|v| (v * 1e6).round() as i64)
    };
    let mut want: Vec<_> = expected.iter().map(origin).collect();
    let mut have: Vec<_> = found.iter().map(origin).collect();
    want.sort();
    have.sort();
    assert_eq!(want, have);
}

fn placement(part: usize, name: &str, x: f64) -> Placement {
    Placement {
        unproven: false,
        hidden: false,
        name: Some(name.to_owned()),
        part,
        transform: [
            [1.0, 0.0, 0.0, x],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
    }
}

/// `parts`, placed by `placements`, as a sub-assembly (or the design) named `name`.
fn holder(
    name: &str,
    parts: Vec<(Model, &str)>,
    placements: Vec<Placement>,
    cube: &Model,
) -> Model {
    let (parts, identities): (Vec<Model>, Vec<&str>) = parts.into_iter().unzip();
    Model {
        name: name.to_owned(),
        source_file: Some("repeats.f3d".to_owned()),
        source_step: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: None,
        assembly: Some(Assembly {
            own_part: None,
            joints: Vec::new(),
            links: Vec::new(),
            left_out: Vec::new(),
            held: Vec::new(),
            joint_notes: Vec::new(),
            stored_placements: Vec::new(),
            identities: identities
                .into_iter()
                .map(|identity| Some(identity.to_owned()))
                .collect(),
            definitions: Vec::new(),
            parts,
            placements,
        }),
        ..cube.clone()
    }
}

/// Two towers with different layouts, both holding the same carriage, itself holding a cube.
fn towers() -> Model {
    let pair = placed_twice();
    let cube = pair.assembly.as_ref().unwrap().parts[0].clone();
    let carriage = holder(
        "Carriage",
        vec![(cube.clone(), "cube")],
        vec![placement(0, "Block", 5.0)],
        &cube,
    );
    let tower = |name: &str, x: f64| {
        holder(
            name,
            vec![(carriage.clone(), "carriage"), (cube.clone(), "cube")],
            vec![placement(0, "Carriage", x), placement(1, "Cube", 100.0)],
            &cube,
        )
    };
    holder(
        "top",
        vec![(tower("Tower", 0.0), "a"), (tower("Tower", 50.0), "b")],
        vec![placement(0, "One", 0.0), placement(1, "Two", 200.0)],
        &cube,
    )
}

fn component_names(document: &Value) -> Vec<&str> {
    let components = document["components"].as_array().unwrap();
    components
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect()
}

#[test]
fn a_part_repeated_across_layouts_is_one_definition_placed_in_each() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = written(&towers());
    let doc = document(&bytes);
    assert_eq!(
        component_names(&doc),
        ["Tower", "Carriage", "synthetic_cube", "Tower (2)"]
    );
    let features = doc["features"].as_array().unwrap();
    assert_eq!(features.len(), 1, "one Import for every placement");
    let carriage = doc["components"][1]["id"].clone();
    let cube = doc["components"][2]["id"].clone();
    let tower_two = doc["components"][3]["id"].clone();
    let occurrences = doc["occurrences"].as_array().unwrap();
    let placed_in = |parent: &Value| -> Vec<(Value, Value)> {
        occurrences
            .iter()
            .filter(|o| o["parent"] == *parent)
            .map(|o| (o["component"].clone(), o["name"].clone()))
            .collect()
    };
    assert_eq!(
        placed_in(&tower_two),
        [
            (carriage.clone(), json!("Carriage")),
            (cube.clone(), json!("Cube"))
        ]
    );
    assert_eq!(placed_in(&carriage), [(cube, json!("Block"))]);
    assert!(report.losses().iter().any(|loss| {
        loss.detail
            .starts_with("3 repeated components written once")
    }));
    if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
        assert_eq!(evaluate(&cli, &bytes).len(), 4);
    }
}

#[test]
fn a_sub_assembly_a_joint_reaches_inside_keeps_its_own_occurrences() {
    let _integration_test = crate::parallel_test();
    let mut model = towers();
    let frame = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    model
        .assembly
        .as_mut()
        .unwrap()
        .joints
        .push(dutchman_core::Joint {
            conflicting: false,
            as_built_group: false,
            a: vec![0, 0, 0],
            b: vec![1, 0, 0],
            frame_a: frame,
            frame_b: frame,
            suppressed: false,
            motion: dutchman_core::Motion::Rigid,
            flip: false,
        });
    let (bytes, _) = written(&model);
    let doc = document(&bytes);
    assert_eq!(
        component_names(&doc),
        [
            "Tower",
            "Carriage",
            "synthetic_cube",
            "Tower (2)",
            "Carriage (2)"
        ]
    );
    assert_eq!(doc["features"].as_array().unwrap().len(), 1);
    let joint = &doc["assembly"]["joints"][0];
    assert_ne!(joint["a"]["occurrence"], joint["b"]["occurrence"]);
}

#[test]
fn a_part_placed_at_a_changed_layout_is_not_repeated() {
    let _integration_test = crate::parallel_test();
    let mut model = towers();
    let assembly = model.assembly.as_mut().unwrap();
    let second = assembly.parts[1].assembly.as_mut().unwrap();
    let carriage = second.parts[0].assembly.as_mut().unwrap();
    carriage.placements[0].transform[0][3] = 6.0;
    let (bytes, _) = written(&model);
    assert_eq!(
        component_names(&document(&bytes)),
        [
            "Tower",
            "Carriage",
            "synthetic_cube",
            "Tower (2)",
            "Carriage (2)"
        ]
    );
}

/// A saved free edge beside a painted solid, in the same component definition.
fn bound_components_with_wire(stored: bool) -> Model {
    let mut model = bound_components("body", stored);
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    let edge = wire["geometry"]["edges"][0]["id"].clone();
    let body = "synthetic:test:body#saved-edge";
    let region = "synthetic:test:region#saved-edge";
    let shell = "synthetic:test:shell#saved-edge";
    wire["geometry"]["bodies"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": body, "kind": "wire", "name": "Body"}));
    wire["geometry"]["regions"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id": region, "body": body, "shells": [shell]
        }));
    wire["geometry"]["shells"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id": shell, "region": region, "members": [{"kind": "wire_edge", "id": edge}]
        }));
    wire["model"]["product_definitions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|definition| definition["id"] == "f3d:model:component#block")
        .unwrap()["bodies"]
        .as_array_mut()
        .unwrap()
        .push(json!(body));
    if stored {
        wire["model"]["features"][0]["outputs"]
            .as_array_mut()
            .unwrap()
            .push(json!(body));
        // Stored operations carry their body list in the design definition. Editing
        // projected outputs alone leaves the original stored operands unchanged.
        wire["design"]["features"][0]["definition"]["operation"]["value"]["bodies"]
            .as_array_mut()
            .unwrap()
            .push(json!(body));
    }
    model.ir = common::legacy::from_str(&wire.to_string()).unwrap();
    model.assembly = dutchman_core::local_assembly(&model).unwrap();
    model
}

#[test]
fn saved_wire_edges_keep_the_solid_appearance_in_each_placement() {
    let _integration_test = crate::parallel_test();
    for stored in [false, true] {
        let model = bound_components_with_wire(stored);
        assert!(model.assembly.as_ref().unwrap().parts[0]
            .ir
            .geometry
            .bodies
            .iter()
            .any(|body| body.id.as_str() == "synthetic:test:body#saved-edge"));
        let (bytes, report) = written(&model);
        let doc = document(&bytes);
        assert!(
            report
                .losses()
                .iter()
                .all(|loss| loss.subject != "appearance" && !loss.subject.ends_with(": appearance")),
            "{:?}",
            report.losses()
        );
        assert_eq!(doc["appearances"]["bodies"].as_object().unwrap().len(), 1);
        let imports: Vec<_> = doc["features"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|feature| feature["type"] == "import" && feature["suppressed"] == false)
            .collect();
        assert_eq!(imports.len(), 1);
        // The design-layer path may state the import name explicitly. Either
        // representation must name only the solid, never the saved edge.
        if let Some(names) = imports[0].get("body_names") {
            assert_eq!(
                names,
                &json!([if stored { "Stored solid" } else { "Block" }])
            );
        }
        let name = doc["appearances"]["bodies"]
            .as_object()
            .unwrap()
            .keys()
            .next()
            .unwrap();
        assert_eq!(
            doc["appearances"]["bodies"][name]["color"],
            json!([255, 0, 0])
        );
        if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
            assert_eq!(
                evaluate(&cli, &bytes).len(),
                2,
                "free edges must not shift the solid's body name"
            );
        }
    }
}

#[test]
fn saved_wire_edges_keep_the_solid_bodys_original_name() {
    let _integration_test = crate::parallel_test();
    for stored in [false, true] {
        let model = bound_components_with_wire(stored);
        let (bytes, _) = written(&model);
        let doc = document(&bytes);
        let import = doc["features"]
            .as_array()
            .unwrap()
            .iter()
            .find(|feature| feature["type"] == "import" && feature["suppressed"] == false)
            .unwrap();
        // Preserve the original STEP product name whether correspondence is
        // implicit or stated explicitly by the design-layer import.
        let expected = if stored { "Stored solid" } else { "Block" };
        if let Some(names) = import.get("body_names") {
            assert_eq!(names, &json!([expected]));
        }
        assert!(doc["appearances"]["bodies"].get(expected).is_some());
        let mut archive = ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let mut step = String::new();
        archive
            .by_name(import["step_blob"].as_str().unwrap())
            .unwrap()
            .read_to_string(&mut step)
            .unwrap();
        assert!(step.contains(&format!("PRODUCT('root','{expected}'")));
    }
}

#[test]
fn an_unwritable_sibling_keeps_the_written_bodys_appearance() {
    let _integration_test = crate::parallel_test();
    for (stored, with_wire) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut model = if with_wire {
            bound_components_with_wire(stored)
        } else {
            bound_components("body", stored)
        };
        let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
        let body = "synthetic:test:body#unresolved-solid";
        let region = "synthetic:test:region#unresolved-solid";
        let shell = "synthetic:test:shell#unresolved-solid";
        let face = "synthetic:test:face#unresolved-solid";
        let surface = "synthetic:test:surface#unresolved-solid";
        wire["geometry"]["bodies"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": body, "kind": "solid", "name": "Body"}));
        wire["geometry"]["regions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":region,"body":body,"shells":[shell]}));
        wire["geometry"]["shells"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":shell,"region":region,"members":[]}));
        wire["geometry"]["faces"].as_array_mut().unwrap().push(json!({"id":face,"shell":shell,"surface":surface,"sense":"forward","loops":{"kind": "unspecified", "loops": []}}));
        wire["geometry"]["surfaces"].as_array_mut().unwrap().push(
            json!({"id": surface, "geometry": {"kind":"solved", "value": {
            "kind":"unknown"}}}),
        );
        wire["model"]["product_definitions"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|definition| definition["id"] == "f3d:model:component#block")
            .unwrap()["bodies"]
            .as_array_mut()
            .unwrap()
            .push(json!(body));
        if stored {
            wire["model"]["features"][0]["outputs"]
                .as_array_mut()
                .unwrap()
                .push(json!(body));
            wire["design"]["features"][0]["definition"]["operation"]["value"]["bodies"]
                .as_array_mut()
                .unwrap()
                .push(json!(body));
        }
        wire["model"]["appearance_bindings"].as_array_mut().unwrap().push(json!({"id": "synthetic:test:binding#unresolved-solid", "target": {"entity": {"kind":"body","value":body}}, "appearance": "synthetic:test:appearance#blue", "channels": {}}));
        model.ir = common::legacy::from_str(&wire.to_string()).unwrap();
        model.assembly = dutchman_core::local_assembly(&model).unwrap();
        let part = &model.assembly.as_ref().unwrap().parts[0];
        assert!(
            part.ir
                .geometry
                .bodies
                .iter()
                .any(|b| b.id.as_str() == body),
            "{:?}",
            part.ir.geometry.bodies
        );
        assert!(
            part.ir
                .model
                .appearance_bindings
                .iter()
                .any(|b| b.id.as_str() == "synthetic:test:binding#unresolved-solid"),
            "{:?}",
            part.ir.model.appearance_bindings
        );
        let (bytes, report) = written(&model);
        let doc = document(&bytes);
        let notes: Vec<_> = report
            .losses()
            .iter()
            .filter(|l| l.code.as_deref() == Some("dutchman/appearance.unwritable-body"))
            .collect();
        // cadmpeg also reports STEP appearance reductions. Count Dutchman's
        // diagnosis of the unwritable sibling, not the encoder's internals.
        assert_eq!(notes.len(), 1, "{:?}", report.losses());
        assert_eq!(
            notes[0].code.as_deref(),
            Some("dutchman/appearance.unwritable-body")
        );
        assert!(notes[0].detail.contains(body));
        assert!(notes[0]
            .detail
            .ends_with("its body has no geometry the STEP writer can write"));
        let looks = doc["appearances"]["bodies"].as_object().unwrap();
        assert_eq!(looks.len(), 1);
        assert_eq!(looks.values().next().unwrap()["color"], json!([255, 0, 0]));
        assert!(looks.contains_key(if stored { "Stored solid" } else { "Block" }));
        assert!(doc["features"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|feature| feature["type"] == "import" && feature["suppressed"] == false)
            .all(|feature| feature.get("body_names").is_none_or(|names| {
                names == &json!([if stored { "Stored solid" } else { "Block" }])
            })));
        if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
            assert_eq!(evaluate(&cli, &bytes).len(), 2);
        }
    }
}

#[test]
fn a_geometry_free_assembly_keeps_its_empty_occurrences() {
    let _integration_test = crate::parallel_test();
    let mut model = placed_twice();
    let mut wire = serde_json::to_value(&model.ir).unwrap();
    for home in ["geometry", "model"] {
        for arena in wire[home].as_object_mut().unwrap().values_mut() {
            if arena.is_array() {
                *arena = json!([]);
            }
        }
    }
    model.ir = cadmpeg_ir::CadIr::from_json(&wire.to_string()).unwrap();
    model.assembly.as_mut().unwrap().parts[0].ir = model.ir.clone();
    SolidCraftWriter::new().convertible(&model).unwrap();
    let (bytes, report) = written(&model);
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(document["occurrences"].as_array().unwrap().len(), 2);
    assert!(document["features"].as_array().unwrap().is_empty());
    let completeness = report.completeness().unwrap();
    assert_eq!(completeness.placed_empty, 2);
}

// Synthetic writer boundary: supply already placed mesh vertices in document
// millimeters beside an assembly of solids. Native occurrence and Move/Align
// decoding are not exercised by these cases.
fn fusion_placed_mesh(frames: &[[[f64; 4]; 3]]) {
    use cadmpeg_ir::ids::ProductDefinitionId;
    use cadmpeg_ir::math::Point3;
    use cadmpeg_ir::products::{ProductDefinition, Storage};
    use cadmpeg_ir::tessellation::{Tessellation, TessellationId, TessellationMesh};
    use dutchman_core::placement::{compose, IDENTITY};

    let frame = frames
        .iter()
        .fold(IDENTITY, |parent, child| compose(&parent, child));
    let mut child = placed_twice().assembly.unwrap().parts.remove(0);
    for placement in frames.iter().rev() {
        let mut parent = placed_twice();
        let assembly = parent.assembly.as_mut().unwrap();
        assembly.parts = vec![child];
        assembly.placements.truncate(1);
        assembly.placements[0].transform = *placement;
        child = parent;
    }
    let mut model = child;
    model.source_file = Some("synthetic.f3d".into());
    let local = [[1.0, 2.0, 3.0], [5.0, 2.0, 3.0], [1.0, 7.0, 3.0]];
    let world: Vec<_> = local
        .iter()
        .map(|p| frame.map(|row| row[0] * p[0] + row[1] * p[1] + row[2] * p[2] + row[3]))
        .collect();
    model.ir.model.tessellations.push(
        Tessellation::new(
            TessellationId::mint("f3d:model:tessellation#placed").unwrap(),
            TessellationMesh::List {
                vertices: world
                    .iter()
                    .map(|p| Point3 {
                        x: p[0],
                        y: p[1],
                        z: p[2],
                    })
                    .collect(),
                triangles: vec![[0, 1, 2]],
            },
            Vec::new(),
        )
        .unwrap(),
    );
    let definition = ProductDefinitionId::mint("synthetic:model:component#mesh").unwrap();
    model.ir.model.tessellations.last_mut().unwrap().of =
        cadmpeg_ir::tessellation::Meshed::Definition {
            definition: definition.clone(),
            name: None,
            color: None,
            visible: Some(true),
        };
    // Sketch ownership is omitted from the CADIR wire. Build the typed record
    // directly instead of deserializing design-only fields as wire fields.
    let mut product = ProductDefinition::new(definition, Storage::Embedded);
    product.label = Some("Mesh".to_owned());
    model.ir.model.product_definitions.push(product);
    let mut bytes = Vec::new();
    SolidCraftWriter::new()
        .stand_up(Some(true))
        .verification(Verification::Off)
        .write(&model, &mut bytes, &mut Report::default())
        .unwrap();
    let doc = document(&bytes);
    let features: Vec<_> = doc["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["type"] == "mesh_import")
        .collect();
    assert_eq!(
        features.len(),
        1,
        "a placed mesh must be written exactly once"
    );
    let component = features[0]["component"].clone();
    let occurrence = doc["occurrences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["component"] == component)
        .unwrap();
    assert_eq!(occurrence["parent"], 0);
    // A single common stand-up, with no occurrence translation applied again.
    assert_eq!(
        occurrence["transform"],
        json!([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, -1.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0]
        ])
    );
    // Follow the actual solid component's output occurrence chain, including
    // stand-up, rather than assuming that the assembly writer kept its frames.
    let solid = doc["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["type"] == "import" && f["suppressed"] == false)
        .unwrap();
    let mut at = solid["component"].as_u64().unwrap();
    let mut solid_frame = IDENTITY;
    while at != 0 {
        let placed = doc["occurrences"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["component"].as_u64() == Some(at))
            .unwrap();
        let columns: [[f64; 4]; 4] = serde_json::from_value(placed["transform"].clone()).unwrap();
        let rows = std::array::from_fn(|r| std::array::from_fn(|c| columns[c][r]));
        solid_frame = compose(&rows, &solid_frame);
        at = placed["parent"].as_u64().unwrap();
    }
    for (point, mesh_point) in local.iter().zip(&world) {
        let solid_point = solid_frame
            .map(|row| row[0] * point[0] + row[1] * point[1] + row[2] * point[2] + row[3]);
        assert_eq!(solid_point, [mesh_point[0], -mesh_point[2], mesh_point[1]]);
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut blob = Vec::new();
    archive
        .by_name(features[0]["meshes"][0]["mesh_blob"].as_str().unwrap())
        .unwrap()
        .read_to_end(&mut blob)
        .unwrap();
    // SCMESH01: three u64 header words, then the welded vertex coordinates.
    let positions: Vec<_> = blob[24..24 + 9 * 8]
        .as_chunks::<8>()
        .0
        .iter()
        .map(|v| f64::from_le_bytes(*v))
        .collect();
    assert_eq!(positions, world.into_iter().flatten().collect::<Vec<_>>());
}

const MESH_TRANSLATION: [[f64; 4]; 3] = [
    [1.0, 0.0, 0.0, 17.0],
    [0.0, 1.0, 0.0, -11.0],
    [0.0, 0.0, 1.0, 6.0],
];
const MESH_ROTATION: [[f64; 4]; 3] = [
    [0.0, -1.0, 0.0, 0.0],
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

#[test]
fn fusion_mesh_in_translated_occurrence() {
    let _integration_test = crate::parallel_test();
    fusion_placed_mesh(&[MESH_TRANSLATION]);
}
#[test]
fn fusion_mesh_in_rotated_occurrence() {
    let _integration_test = crate::parallel_test();
    fusion_placed_mesh(&[MESH_ROTATION]);
}
#[test]
fn fusion_mesh_in_two_nested_occurrences() {
    let _integration_test = crate::parallel_test();
    fusion_placed_mesh(&[MESH_ROTATION, MESH_TRANSLATION]);
}
#[test]
fn fusion_mesh_keeps_decoded_move_coordinates() {
    let _integration_test = crate::parallel_test();
    fusion_placed_mesh(&[MESH_TRANSLATION, MESH_ROTATION, MESH_TRANSLATION]);
}

#[test]
fn assembly_display_meshes_do_not_duplicate_placed_solids() {
    let _integration_test = crate::parallel_test();
    use cadmpeg_ir::math::Point3;
    use cadmpeg_ir::tessellation::{Tessellation, TessellationId, TessellationMesh};
    let mut model = placed_twice();
    model.ir.geometry.bodies.clear();
    model.ir.model.tessellations.push(
        Tessellation::new(
            TessellationId::mint("synthetic:model:tessellation#display").unwrap(),
            TessellationMesh::List {
                vertices: vec![
                    Point3 {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    Point3 {
                        x: 1.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    Point3 {
                        x: 0.0,
                        y: 1.0,
                        z: 0.0,
                    },
                ],
                triangles: vec![[0, 1, 2]],
            },
            Vec::new(),
        )
        .unwrap(),
    );
    let (bytes, _) = written(&model);
    let doc = document(&bytes);
    assert!(!doc["features"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["type"] == "mesh_import"));
}

#[path = "../../../dutchman-core/tests/support/open_surfaces.rs"]
mod surface_geometry;

/// A synthetic part with optional separate sheets, placed translated and turned.
fn box_and_sheet_assembly(sheets: usize, placements: usize) -> Model {
    let part = surface_geometry::part(true, sheets);
    let placed = (0..placements)
        .map(|index| Placement {
            unproven: false,
            hidden: false,
            name: Some(format!("Box placement {}", index + 1)),
            part: 0,
            transform: if index == 0 {
                [[1., 0., 0., 100.], [0., 1., 0., 20.], [0., 0., 1., 0.]]
            } else {
                [
                    [0., -1., 0., 200.],
                    [1., 0., 0., 30. * index as f64],
                    [0., 0., 1., 0.],
                ]
            },
        })
        .collect();
    Model {
        name: "Surface assembly".into(),
        source_file: Some("surface-assembly.step".into()),
        assembly: Some(Assembly {
        links: Vec::new(),
            own_part: None,
            joints: Vec::new(),
            left_out: Vec::new(),
            held: Vec::new(),
            joint_notes: Vec::new(),
            stored_placements: Vec::new(),
            identities: Vec::new(),
            definitions: Vec::new(),
            parts: vec![part.clone()],
            placements: placed,
        }),
        ..part
    }
}

#[test]
fn a_sheet_beside_a_box_is_named_without_shifting_translated_or_turned_placements() {
    let _integration_test = crate::parallel_test();
    let (box_bytes, box_report) = written(&box_and_sheet_assembly(0, 2));
    let (mixed_bytes, mixed_report) = written(&box_and_sheet_assembly(1, 2));
    let box_doc = document(&box_bytes);
    let mixed_doc = document(&mixed_bytes);
    assert_eq!(box_doc["occurrences"], mixed_doc["occurrences"]);
    assert_eq!(box_doc["components"], mixed_doc["components"]);
    let occurrences = mixed_doc["occurrences"].as_array().unwrap();
    assert_eq!(occurrences.len(), 2);
    assert_eq!(
        occurrences[0]["transform"],
        json!([
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [100., 20., 0., 1.]
        ])
    );
    assert_eq!(
        occurrences[1]["transform"],
        json!([
            [0., 1., 0., 0.],
            [-1., 0., 0., 0.],
            [0., 0., 1., 0.],
            [200., 30., 0., 1.]
        ])
    );
    assert!(box_report.open_surfaces().is_empty());
    assert_eq!(mixed_report.open_surfaces().len(), 1);
    assert_eq!(mixed_report.open_surfaces()[0].names, ["Sheet 1"]);
    assert!(mixed_report.incomplete_message().is_none());
    // Both bodies really reach the written import, rather than merely being mentioned.
    let mut archive = ZipArchive::new(Cursor::new(&mixed_bytes)).unwrap();
    let steps: Vec<_> = archive
        .file_names()
        .filter_map(Result::ok)
        .filter(|name| name.ends_with(".step"))
        .map(|name| name.into_owned())
        .collect();
    let mut solids = 0;
    let mut sheets = 0;
    for name in steps {
        let mut bytes = Vec::new();
        archive
            .by_name(&name)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        let model = dutchman_core::read_bytes(
            Format::Step,
            Path::new(&name),
            &bytes,
            &mut Report::default(),
        )
        .unwrap();
        for body in &model.ir.geometry.bodies {
            match body.kind {
                cadmpeg_ir::topology::BodyKind::Solid => solids += 1,
                cadmpeg_ir::topology::BodyKind::Sheet => sheets += 1,
                _ => {}
            }
        }
    }
    assert_eq!((solids, sheets), (1, 1));
    if let Some(cli) = std::env::var_os(CLI_ENV).map(PathBuf::from) {
        // The kernel also opens both solids in exactly the same world positions.
        let mut before: Vec<_> = evaluate(&cli, &box_bytes)
            .into_iter()
            .filter(|body| body["volume_mm3"].as_f64().is_some_and(|v| v > 0.))
            .map(|body| body["bbox"].clone())
            .collect();
        let mut after: Vec<_> = evaluate(&cli, &mixed_bytes)
            .into_iter()
            .filter(|body| body["volume_mm3"].as_f64().is_some_and(|v| v > 0.))
            .map(|body| body["bbox"].clone())
            .collect();
        before.sort_by_key(ToString::to_string);
        after.sort_by_key(ToString::to_string);
        assert_eq!(before.len(), 2);
        assert_eq!(before, after);
    }
}

#[test]
fn seven_placements_name_the_parts_two_open_surfaces_once() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = written(&box_and_sheet_assembly(2, 7));
    assert_eq!(document(&bytes)["occurrences"].as_array().unwrap().len(), 7);
    assert_eq!(report.open_surfaces().len(), 1);
    assert_eq!(report.open_surfaces()[0].names, ["Sheet 1", "Sheet 2"]);
    let notes: Vec<_> = report
        .losses()
        .iter()
        .filter(|loss| loss.code.as_deref() == Some(dutchman_core::OpenSurfaces::CODE))
        .collect();
    assert_eq!(notes.len(), 1);
    assert!(notes[0]
        .detail
        .contains("2 open surfaces are written beside"));
}

#[test]
fn a_failed_solid_is_never_counted_as_a_source_sheet() {
    let _integration_test = crate::parallel_test();
    for sheets in [0, 1] {
        let mut model = surface_geometry::part(true, sheets);
        // Remove one of the box's faces, leaving its source kind Solid.
        model.source_step = None;
        model.fidelity = None;
        let solid = model
            .ir
            .geometry
            .bodies
            .iter()
            .find(|body| body.kind == cadmpeg_ir::topology::BodyKind::Solid)
            .unwrap()
            .id
            .clone();
        let shell = model
            .ir
            .geometry
            .shells
            .iter()
            .find(|shell| {
                model
                    .ir
                    .geometry
                    .regions
                    .iter()
                    .any(|region| region.body == solid && region.id == shell.region)
            })
            .unwrap()
            .id
            .clone();
        let face = model
            .ir
            .geometry
            .faces
            .iter()
            .position(|face| face.shell == shell)
            .unwrap();
        model.ir.geometry.faces.remove(face);
        let (_, report) = written(&model);
        assert!(report.losses().iter().any(|loss| {
            loss.code.as_deref() == Some("geometry/solid-written-open")
                && loss.severity == dutchman_core::Severity::Degraded
        }));
        if sheets == 0 {
            assert!(report.open_surfaces().is_empty());
        } else {
            assert_eq!(report.open_surfaces().len(), 1);
            assert_eq!(report.open_surfaces()[0].names, ["Sheet 1"]);
        }
    }
}
