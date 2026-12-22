//! A TechDraw view turned on its page, planned from a synthetic drawing and written into a
//! SolidCraft design on cadmpeg's example 10 mm cube.
//!
//! The test runs when `SOLIDCRAFT_CLI` names a SolidCraft CLI (CI's round-trip job sets it)
//! and is skipped otherwise.

// Test helpers outside `#[test]` functions are not covered by clippy.toml's test allowances.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cadmpeg_ir::drawings::{Drawing, DrawingDefinition, DrawingId, Placed, Sheet, View};
use cadmpeg_ir::ids::Identity;
use cadmpeg_ir::scalar::{Angle, PositiveReal};
use cadmpeg_ir::units::{FiniteVector, NonzeroVector};
use dutchman_core::{Model, Report, Writer};
use dutchman_solidcraft::{SolidCraftWriter, Verification, CLI_ENV};
use serde_json::Value;

fn solidcraft() -> Option<PathBuf> {
    let cli = std::env::var_os(CLI_ENV).map(PathBuf::from);
    if cli.is_none() {
        eprintln!("skipped: set {CLI_ENV} to write drawings in SolidCraft");
    }
    cli
}

fn object(name: &str, definition: DrawingDefinition) -> Drawing {
    let mut drawing = Drawing::new(
        DrawingId::mint(format!("fcstd:model:drawing#{name}:entity")).unwrap(),
        definition,
    );
    drawing.native_ref = Some(Identity::new(format!("fcstd:model:object#{name}")).unwrap());
    drawing
}

/// The cube with a page holding one front view at 1:2, turned 30 degrees counterclockwise.
fn turned_model() -> Model {
    let mut model = Model {
        ir: cadmpeg_ir::examples::unit_cube().unwrap(),
        fidelity: None,
        name: "cube".to_owned(),
        source_file: Some("cube.FCStd".to_owned()),
        source_step: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: None,
        assembly: None,
    };
    let page = object(
        "Page",
        DrawingDefinition::Sheet(Sheet {
            items: vec![Placed {
                drawing: DrawingId::mint("fcstd:model:drawing#Front:entity").unwrap(),
                position: FiniteVector::new([150.0, 100.0]),
                rotation: Angle::new(std::f64::consts::FRAC_PI_6),
            }],
            ..Sheet::default()
        }),
    );
    let front = object(
        "Front",
        DrawingDefinition::View(Box::new(View {
            direction: NonzeroVector::new([0.0, -1.0, 0.0]),
            x_direction: NonzeroVector::new([1.0, 0.0, 0.0]),
            scale: PositiveReal::new(0.5),
            ..View::default()
        })),
    );
    model.ir.model.drawings.extend([page, front]);
    model
}

fn drawing_json(design: &Path) -> Value {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(design).unwrap()).unwrap();
    let name = archive
        .file_names()
        .filter_map(Result::ok)
        .find(|n| n.starts_with("drawings/") && n.ends_with(".json"))
        .unwrap()
        .into_owned();
    let mut text = String::new();
    archive
        .by_name(&name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn close(value: &Value, expected: [f64; 3]) -> bool {
    value.as_array().is_some_and(|v| {
        v.len() == 3
            && v.iter()
                .zip(expected)
                .all(|(v, e)| v.as_f64().is_some_and(|v| (v - e).abs() < 1e-6))
    })
}

#[test]
fn a_turned_view_is_saved_with_its_up_direction_turned() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = solidcraft() else { return };
    let version =
        dutchman_solidcraft::SolidCraftVersion::detected(&Verification::With(cli.clone()));
    if version < "0.51.0".parse().unwrap() {
        eprintln!("skipped: turned drawing views were checked from SolidCraft 0.51");
        return;
    }
    let model = turned_model();
    let mut report = Report::default();
    let plan = dutchman_core::drawing::plan(&model, &mut report);
    assert!(
        report
            .losses()
            .iter()
            .all(|loss| loss.code.as_deref() != Some("drawing.view.rotation_dropped")),
        "{:?}",
        report.losses()
    );
    let mut bytes = Vec::new();
    SolidCraftWriter::new()
        .verification(Verification::Off)
        .write(&model, &mut bytes, &mut Report::default())
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let design = dir.path().join("cube.sc");
    std::fs::write(&design, bytes).unwrap();

    let written = dutchman_solidcraft::drawing::add(
        &cli,
        &design,
        "Drawing",
        &plan,
        Duration::from_secs(120),
    )
    .unwrap();
    assert!(written.refused.is_empty(), "{:?}", written.refused);
    assert!(written.fell_back.is_empty(), "{:?}", written.fell_back);
    assert_eq!(written.views, 1);

    // Turned 30 degrees counterclockwise, the paper's up leans toward the model's +X.
    let up = [0.5, 0.0, 3f64.sqrt() / 2.0];
    let drawing = drawing_json(&design);
    let views = drawing["views"].as_array().unwrap();
    // SolidCraft may reorder sheet items, so the view is found by what it holds.
    let turned = views.iter().find(|v| {
        let base = &v["kind"]["base"]["view"];
        close(&base["direction"], [0.0, 1.0, 0.0]) && close(&base["up"], up)
    });
    assert!(turned.is_some(), "{drawing}");
    assert_eq!(turned.unwrap()["settings"]["scale"], "1:2", "{drawing}");
}
