//! Onshape bundles read through cadmpeg's Onshape codec and the design layer. Synthetic bundles
//! only: the fixtures are built by `fixtures/onshape.py`, and the refusal bundle is edited here.
#![cfg(feature = "onshape")]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::io::{Cursor, Read, Write};
use std::path::PathBuf;

use dutchman_core::{read_bytes, Format, Model, Report};
use serde_json::{json, Value};

// JSON responses are constructed in code from the existing synthetic generator's shapes.
// Only the synthetic STEP geometry is reused; no network or fixture generation is needed.
fn fixture(name: &str) -> Vec<u8> {
    let source = include_bytes!("fixtures/onshape-plate-fillet.onshape-bundle");
    let mut archive = zip::ZipArchive::new(Cursor::new(source)).unwrap();
    let mut step = Vec::new();
    archive
        .by_name("partstudios/studio/export.step")
        .unwrap()
        .read_to_end(&mut step)
        .unwrap();
    let mut members: Vec<(&str, Value)> = vec![
        (
            "manifest.json",
            json!({"api_version": "v1", "calls": 0, "document": {"id": "synthetic-document", "microversion": "synthetic-microversion", "name": "onshape-plate-fillet", "workspace_or_version": "w", "wvid": "synthetic-workspace"}, "elements": [{"files": {"bodydetails": "partstudios/studio/bodydetails/index.json", "features": "partstudios/studio/features.json", "step": "partstudios/studio/export.step"}, "id": "studio", "name": "onshape-plate-fillet", "type": "PARTSTUDIO"}], "fetched_at": "2026-11-11T00:00:00Z", "fetcher": "synthetic fixture generator", "schema": "dutchman.onshape-bundle/1"}),
        ),
        (
            "partstudios/studio/features.json",
            json!({"btType": "BTFeatureListResponse-2457", "defaultFeatures": [], "features": [{"btType": "BTMSketch-151", "constraints": [{"btType": "BTMSketchConstraint-2", "constraintType": "HORIZONTAL", "entityId": "horizontal", "parameters": [{"btType": "BTMParameterString-149", "parameterId": "localFirst", "value": "line0"}]}, {"btType": "BTMSketchConstraint-2", "constraintType": "LENGTH", "entityId": "length", "parameters": [{"btType": "BTMParameterString-149", "parameterId": "localFirst", "value": "line0"}, {"btType": "BTMParameterQuantity-147", "expression": "20.0 mm", "parameterId": "length"}]}], "entities": [{"btType": "BTMSketchCurveSegment-155", "endParam": 0.02, "endPointId": "line0.end", "entityId": "line0", "geometry": {"btType": "BTCurveGeometryLine-117", "dirX": 1.0, "dirY": 0.0, "pntX": 0, "pntY": 0}, "startParam": 0, "startPointId": "line0.start"}, {"btType": "BTMSketchCurveSegment-155", "endParam": 0.01, "endPointId": "line1.end", "entityId": "line1", "geometry": {"btType": "BTCurveGeometryLine-117", "dirX": 0.0, "dirY": 1.0, "pntX": 0.02, "pntY": 0}, "startParam": 0, "startPointId": "line1.start"}, {"btType": "BTMSketchCurveSegment-155", "endParam": 0.02, "endPointId": "line2.end", "entityId": "line2", "geometry": {"btType": "BTCurveGeometryLine-117", "dirX": -1.0, "dirY": 0.0, "pntX": 0.02, "pntY": 0.01}, "startParam": 0, "startPointId": "line2.start"}, {"btType": "BTMSketchCurveSegment-155", "endParam": 0.01, "endPointId": "line3.end", "entityId": "line3", "geometry": {"btType": "BTCurveGeometryLine-117", "dirX": 0.0, "dirY": -1.0, "pntX": 0, "pntY": 0.01}, "startParam": 0, "startPointId": "line3.start"}], "featureId": "Base sketch", "featureType": "newSketch", "name": "Base sketch", "parameters": [{"btType": "BTMParameterQueryList-148", "parameterId": "sketchPlane", "queries": [{"btType": "BTMIndividualCreatedByQuery-137", "featureId": "Top"}]}]}, {"btType": "BTMFeature-134", "featureId": "Plate", "featureType": "extrude", "name": "Plate", "parameters": [{"btType": "BTMParameterEnum-145", "parameterId": "bodyType", "value": "SOLID"}, {"btType": "BTMParameterEnum-145", "parameterId": "operationType", "value": "NEW"}, {"btType": "BTMParameterQueryList-148", "parameterId": "entities", "queries": [{"btType": "BTMIndividualSketchRegionQuery-140", "featureId": "Base sketch"}]}, {"btType": "BTMParameterEnum-145", "parameterId": "endBound", "value": "BLIND"}, {"btType": "BTMParameterQuantity-147", "expression": "2 mm", "parameterId": "depth"}]}, {"btType": "BTMFeature-134", "featureId": "Corner round", "featureType": "fillet", "name": "Corner round", "parameters": [{"btType": "BTMParameterQueryList-148", "parameterId": "entities", "queries": [{"btType": "BTMIndividualQuery-138", "deterministicIds": ["upright"]}]}, {"btType": "BTMParameterQuantity-147", "expression": "1 mm", "parameterId": "radius"}, {"btType": "BTMParameterEnum-145", "parameterId": "crossSection", "value": "CIRCULAR"}]}], "sourceMicroversion": "synthetic-microversion"}),
        ),
        ("partstudios/studio/bodydetails/index.json", json!([2])),
        (
            "partstudios/studio/bodydetails/2.json",
            json!({"bodies": [{"btType": "BTExportModelBody-1272", "edges": [{"btType": "BTExportModelEdge-1782", "curve": {"btType": "BTLineDescription-1559", "direction": {"x": 0.0, "y": 0.0, "z": 1.0}, "origin": {"x": 0, "y": 0, "z": 0}, "type": "LINE"}, "geometry": {"btType": "BTExportModelEdgeGeometry-1125", "endPoint": {"x": 0, "y": 0, "z": 0.002}, "endVector": {"x": 0.0, "y": 0.0, "z": 1.0}, "length": 0.002, "midPoint": {"x": 0.0, "y": 0.0, "z": 0.001}, "startPoint": {"x": 0, "y": 0, "z": 0}, "startVector": {"x": 0.0, "y": 0.0, "z": 1.0}}, "id": "upright", "vertices": []}], "faces": [], "id": "body", "type": "SOLID", "vertices": []}], "btType": "BTExportModelBodiesResponse-734", "microversionId": {"theId": "synthetic-microversion"}}),
        ),
    ];
    if name == "unsupported" {
        let (_, features) = members
            .iter_mut()
            .find(|(name, _)| name.ends_with("/features.json"))
            .unwrap();
        features["features"].as_array_mut().unwrap().push(json!({
            "btType": "BTMFeature-134", "featureType": "fixtureCustom",
            "featureId": "Custom feature", "name": "Custom feature",
            "parameters": [], "namespace": "synthetic"
        }));
    }
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, value) in members {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&serde_json::to_vec(&value).unwrap()).unwrap();
    }
    zip.start_file(
        "partstudios/studio/export.step",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(&step).unwrap();
    zip.finish().unwrap().into_inner()
}

fn read(bytes: &[u8]) -> (Result<Model, dutchman_core::Error>, Report) {
    let mut report = Report::default();
    let model = read_bytes(
        Format::OnshapeBundle,
        &PathBuf::from("test.onshape-bundle"),
        bytes,
        &mut report,
    );
    (model, report)
}

/// The bundle with the members `drop` names left out and its feature list emptied.
fn without_history(bytes: &[u8], drop: impl Fn(&str) -> bool) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..archive.len() {
        let mut member = archive.by_index(i).unwrap();
        let name = member.name().unwrap().to_string();
        if drop(&name) {
            continue;
        }
        let mut data = Vec::new();
        member.read_to_end(&mut data).unwrap();
        if name.ends_with("/features.json") {
            let mut value: Value = serde_json::from_slice(&data).unwrap();
            value["features"] = Value::Array(Vec::new());
            data = serde_json::to_vec(&value).unwrap();
        }
        zip.start_file(&name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// The operation kinds of the design layer's features, in order.
fn design_kinds(model: &Model) -> Vec<String> {
    serde_json::to_value(&model.ir.design.features)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|feature| {
            feature
                .pointer("/definition/operation/kind")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

/// A bundle the codec decodes leaves no rows in the in-tree reader's `onshape` namespace.
fn read_by_codec(model: &Model) -> bool {
    model.ir.native.namespace_any("onshape").is_none()
}

fn in_tree_note(report: &Report) -> Option<String> {
    report
        .losses()
        .iter()
        .find(|loss| loss.code.as_deref() == Some("onshape/in-tree-reader"))
        .map(|loss| loss.detail.clone())
}

#[test]
fn sketch_extrude_and_fillet_come_from_the_design_layer() {
    let bundle = fixture("plate-fillet");
    let mut archive = zip::ZipArchive::new(Cursor::new(&bundle)).unwrap();
    let mut exported = String::new();
    archive
        .by_name("partstudios/studio/export.step")
        .unwrap()
        .read_to_string(&mut exported)
        .unwrap();
    let mut report = Report::default();
    let model = dutchman_core::read_onshape_codec(
        PathBuf::from("synthetic.onshape-bundle").as_path(),
        &bundle,
        &mut report,
    );
    let model = model.unwrap();
    assert_eq!(model.source_step.as_deref(), Some(exported.as_str()));
    assert!(read_by_codec(&model), "{:?}", report.losses());
    assert!(in_tree_note(&report).is_none());
    let kinds = design_kinds(&model);
    for kind in ["sketch", "extrude", "fillet"] {
        assert!(kinds.iter().any(|k| k == kind), "{kind} in {kinds:?}");
    }
    assert!(!model.ir.design.sketches.is_empty());
    assert_eq!(model.ir.geometry.bodies.len(), 1);
}

#[test]
fn a_refused_feature_stays_a_native_row_in_the_design_layer() {
    let mut report = Report::default();
    let model = dutchman_core::read_onshape_codec(
        PathBuf::from("synthetic.onshape-bundle").as_path(),
        &fixture("unsupported"),
        &mut report,
    );
    let model = model.unwrap();
    assert!(read_by_codec(&model), "{:?}", report.losses());
    let kinds = design_kinds(&model);
    assert!(kinds.iter().any(|k| k == "extrude"), "{kinds:?}");
    assert!(kinds.iter().any(|k| k == "native"), "{kinds:?}");
    assert_eq!(model.ir.geometry.bodies.len(), 1);
}

#[test]
fn incomplete_history_keeps_typed_source_and_the_established_conversion_view() {
    let bytes = fixture("unsupported");
    let mut codec_report = Report::default();
    let codec = dutchman_core::read_onshape_codec(
        std::path::Path::new("synthetic.onshape-bundle"),
        &bytes,
        &mut codec_report,
    )
    .unwrap();
    let (model, _) = read(&bytes);
    let model = model.unwrap();
    assert_eq!(model.ir.design, codec.ir.design);
    assert!(model.ir.native.namespace_any("onshape").is_some());
    assert!(cadmpeg_ir::validate_neutral(&model.ir).unwrap().is_ok());
}

#[test]
fn a_bundle_the_codec_refuses_falls_back_to_the_in_tree_reader_with_the_reason() {
    // No history and no final geometry: the codec refuses the intact bundle, and so does the
    // in-tree reader, but only after the report names the codec's reason.
    let bytes = without_history(&fixture("plate-fillet"), |name| {
        name.ends_with("export.step")
    });
    let (result, report) = read(&bytes);
    let note = in_tree_note(&report).expect("the fallback is named in the report");
    assert!(note.contains("no history or final geometry"), "{note}");
    assert!(result.is_err());
}

#[test]
fn a_malformed_bundle_is_not_a_refusal() {
    let (result, report) = read(b"PK\x03\x04 not a bundle");
    assert!(result.is_err());
    assert!(in_tree_note(&report).is_none());
}

#[test]
fn onshape_partial_boundary_fallback_keeps_the_missing_rollback_reason_once() {
    let bytes = fixture("plate-fillet");
    let path = std::path::Path::new("synthetic.onshape-bundle");
    let mut codec_report = Report::default();
    dutchman_core::read_onshape_codec(path, &bytes, &mut codec_report).unwrap();
    assert!(codec_report.losses().iter().any(|loss| {
        loss.code.as_deref() == Some("onshape/history.evaluation-boundary-partial")
    }));
    assert!(codec_report
        .losses()
        .iter()
        .any(|loss| { loss.code.as_deref() == Some("onshape/history.rollback-unread") }));
    let (result, report) = read(&bytes);
    result.unwrap();
    for loss in codec_report
        .losses()
        .iter()
        .filter(|loss| loss.code.as_deref() == Some("onshape/history.rollback-unread"))
    {
        assert_eq!(
            report
                .losses()
                .iter()
                .filter(|found| { found.code == loss.code && found.detail == loss.detail })
                .count(),
            1,
            "{loss:?}: {:?}",
            report.losses()
        );
    }
}

/// The features a conversion maps, by name: the model rows of the JSON view.
fn mapped_features(model: &Model) -> Vec<String> {
    let wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    let mut rows = wire["model"]["features"].as_array().unwrap().clone();
    rows.sort_by_key(|row| row["ordinal"].as_u64());
    rows.iter()
        .map(|row| row["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_cut_history_stops_there_when_dutchmans_own_onshape_reader_made_it() {
    use dutchman_core::parts;
    let (result, _) = read(&fixture("plate-fillet"));
    let model = result.unwrap();
    assert!(model.ir.native.namespace_any("onshape").is_some());
    let whole = mapped_features(&model);
    assert_eq!(whole.len(), 3, "{whole:?}");
    assert_eq!(parts::history_length(&model), whole.len());
    for number in 0..=whole.len() {
        let cut = parts::stop_at_feature(&model, number).unwrap();
        assert_eq!(mapped_features(&cut), whole[..number]);
        assert_eq!(parts::history_length(&cut), number);
    }
    assert_eq!(
        parts::stop_at_feature(&model, whole.len() + 1).unwrap_err(),
        parts::PastTheEnd {
            number: whole.len() + 1,
            total: whole.len(),
            refused: None,
        }
    );
}
