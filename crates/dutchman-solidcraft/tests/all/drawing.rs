//! A drawing with a projection group written into a SolidCraft design, on cadmpeg's example
//! 10 mm cube and a drawing plan built in code.
//!
//! The test runs when `SOLIDCRAFT_CLI` names a SolidCraft CLI (CI's round-trip job sets it)
//! and is skipped otherwise.

// Test helpers outside `#[test]` functions are not covered by clippy.toml's test allowances.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use dutchman_core::drawing::{Angle, NotePlan, Plan, Projected, SheetPlan, Side, ViewPlan};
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

fn view(name: &str, at: [f64; 2], scale: Option<&str>, direction: [f64; 3]) -> ViewPlan {
    ViewPlan {
        name: name.to_owned(),
        position_mm: at,
        scale: scale.map(str::to_owned),
        direction,
        up: [0.0, 0.0, 1.0],
        projected: None,
    }
}

/// A front view at 1:2 with a right view lined up beside it inheriting its scale, and a top
/// view above it at 1:1, in third-angle projection.
fn group_plan() -> Plan {
    let mut right = view("Right", [230.0, 100.0], Some("1:2"), [-1.0, 0.0, 0.0]);
    right.projected = Some(Projected {
        parent: 0,
        side: Side::Right,
    });
    let mut top = view("Top", [150.0, 190.0], Some("1:1"), [0.0, 0.0, -1.0]);
    top.up = [0.0, 1.0, 0.0];
    top.projected = Some(Projected {
        parent: 0,
        side: Side::Above,
    });
    Plan {
        sheets: vec![SheetPlan {
            name: "Page".to_owned(),
            size_mm: Some([420.0, 297.0]),
            views: vec![
                view("Front", [150.0, 100.0], Some("1:2"), [0.0, 1.0, 0.0]),
                right,
                top,
            ],
            notes: vec![],
        }],
        projection: Some(Angle::Third),
        ..Plan::default()
    }
}

fn cube_design(dir: &Path) -> PathBuf {
    let model = Model {
        ir: cadmpeg_ir::examples::unit_cube().unwrap(),
        fidelity: None,
        name: "cube".to_owned(),
        source_file: Some("cube.f3d".to_owned()),
        source_step: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: None,
        assembly: None,
    };
    let mut bytes = Vec::new();
    SolidCraftWriter::new()
        .verification(Verification::Off)
        .write(&model, &mut bytes, &mut Report::default())
        .unwrap();
    let design = dir.join("cube.sc");
    std::fs::write(&design, bytes).unwrap();
    design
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

#[test]
fn projection_group_members_are_saved_as_projected_views() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = solidcraft() else { return };
    let version =
        dutchman_solidcraft::SolidCraftVersion::detected(&Verification::With(cli.clone()));
    if version < "0.51.0".parse().unwrap() {
        eprintln!("skipped: projected drawing views were checked from SolidCraft 0.51");
        return;
    }
    let model = Model {
        ir: cadmpeg_ir::examples::unit_cube().unwrap(),
        fidelity: None,
        name: "cube".to_owned(),
        source_file: Some("cube.f3d".to_owned()),
        source_step: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: None,
        assembly: None,
    };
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
        &group_plan(),
        Duration::from_secs(120),
    )
    .unwrap();
    assert!(written.refused.is_empty(), "{:?}", written.refused);
    assert!(written.fell_back.is_empty(), "{:?}", written.fell_back);
    assert!(
        written.scale_dropped.is_empty(),
        "{:?}",
        written.scale_dropped
    );
    assert_eq!(written.views, 3);

    let drawing = drawing_json(&design);
    assert_eq!(drawing["projection"], "third", "{drawing}");
    let views = drawing["views"].as_array().unwrap();
    let base: Vec<_> = views
        .iter()
        .filter(|v| v["kind"].get("base").is_some())
        .collect();
    assert_eq!(base.len(), 1, "{drawing}");
    let mut sides: Vec<_> = views
        .iter()
        .filter_map(|v| v["kind"].get("projected"))
        .map(|p| p["side"].as_str().unwrap().to_owned())
        .collect();
    sides.sort();
    assert_eq!(sides, ["above", "right"], "{drawing}");
}

#[test]
fn free_text_notes_are_saved_on_their_sheet() {
    let _integration_test = crate::parallel_test();
    let Some(cli) = solidcraft() else { return };
    let version =
        dutchman_solidcraft::SolidCraftVersion::detected(&Verification::With(cli.clone()));
    // The notes share the projection group's sheet, whose projected views need 0.51.
    if version < "0.51.0".parse().unwrap() {
        eprintln!("skipped: drawing notes are checked beside projected views from SolidCraft 0.51");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let design = cube_design(dir.path());
    let mut plan = group_plan();
    plan.sheets[0].notes = vec![
        NotePlan {
            name: "Note".to_owned(),
            position_mm: [300.0, 40.0],
            text: "Synthetic cube\n10 mm".to_owned(),
            cap_mm: Some(3.5),
        },
        NotePlan {
            name: "Plain".to_owned(),
            position_mm: [60.0, 40.0],
            text: "ACME".to_owned(),
            cap_mm: None,
        },
    ];

    let written = dutchman_solidcraft::drawing::add(
        &cli,
        &design,
        "Drawing",
        &plan,
        Duration::from_secs(120),
    )
    .unwrap();
    assert!(
        written.notes_refused.is_empty(),
        "{:?}",
        written.notes_refused
    );
    assert_eq!(written.notes, 2);
    assert_eq!(written.views, 3);

    let drawing = drawing_json(&design);
    // SolidCraft saves notes in its own order, so they are matched by their text.
    let mut notes: Vec<(String, &Value)> = drawing["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| {
            let text = n["content"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|run| run["text"].as_str())
                .collect();
            (text, n)
        })
        .collect();
    notes.sort_by(|a, b| a.0.cmp(&b.0));
    let texts: Vec<&str> = notes.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(texts, ["ACME", "Synthetic cube\n10 mm"], "{drawing}");
    let (plain, sized) = (notes[0].1, notes[1].1);
    assert_eq!(sized["align"], "centre", "{drawing}");
    assert_eq!(sized["at"], serde_json::json!([300.0, 40.0]), "{drawing}");
    assert_eq!(sized["cap_mm"], 3.5, "{drawing}");
    assert_eq!(plain["at"], serde_json::json!([60.0, 40.0]), "{drawing}");
    assert!(plain.get("cap_mm").is_none(), "{drawing}");
}
