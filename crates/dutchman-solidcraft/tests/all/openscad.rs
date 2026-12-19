//! OpenSCAD scripts through the reader and the SolidCraft writer. With `SOLIDCRAFT_CLI` set,
//! each design is replayed in SolidCraft and its volume and box are compared with the exact
//! values worked out here; a parameter edit is made with SolidCraft's own `--param`.
// Tests run their programs directly.
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::io::Read;
use std::path::{Path, PathBuf};

use dutchman_core::{Check, Format, Report, Writer};
use dutchman_solidcraft::{SolidCraftVersion, SolidCraftWriter, CLI_ENV};
use serde_json::Value;

const PI: f64 = std::f64::consts::PI;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dutchman-core/tests/fixtures/openscad")
        .join(name)
}

fn cli() -> Option<PathBuf> {
    let cli = std::env::var_os(CLI_ENV).map(PathBuf::from);
    if cli.is_none() {
        eprintln!("skipped the SolidCraft replay: set {CLI_ENV}");
    }
    cli
}

/// Converts a fixture, or a changed copy of its text.
fn convert(name: &str, edit: Option<(&str, &str)>) -> (Vec<u8>, Report) {
    let mut path = fixture(name);
    let dir = tempfile::tempdir().unwrap();
    if let Some((from, to)) = edit {
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{from} is not in {name}");
        path = dir.path().join(name);
        std::fs::write(&path, text.replace(from, to)).unwrap();
    }
    let mut report = Report::default();
    let model = dutchman_core::read(Format::OpenScad, &path, &mut report).unwrap();
    let mut bytes = Vec::new();
    // Pinned, so an older SolidCraft installed on the machine cannot change what is written.
    SolidCraftWriter::default()
        .target_version(Some(SolidCraftVersion::default()))
        .write(&model, &mut bytes, &mut report)
        .unwrap();
    (bytes, report)
}

fn document(bytes: &[u8]) -> Value {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name("document.json")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

/// SolidCraft's evaluation, with the given parameter edits, requiring every feature to build.
fn eval(cli: &Path, design: &[u8], params: &[(&str, &str)]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("design.sc");
    let output = dir.path().join("eval.json");
    std::fs::write(&input, design).unwrap();
    let mut command = std::process::Command::new(cli);
    command
        .arg("eval")
        .arg(&input)
        .arg("--json-out")
        .arg(&output);
    for (name, value) in params {
        command.arg("--param").arg(format!("{name}={value}"));
    }
    let status = command.output().unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let result: Value = serde_json::from_str(&std::fs::read_to_string(output).unwrap()).unwrap();
    for entry in result["timeline"].as_array().unwrap() {
        assert!(entry["error"].is_null(), "{entry}");
    }
    result
}

fn volume(result: &Value) -> f64 {
    result["bodies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|body| body["volume_mm3"].as_f64().unwrap())
        .sum()
}

fn close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= 1e-5 * expected.abs().max(1.0),
        "{what}: SolidCraft measured {actual}, expected {expected}"
    );
}

/// The union box of every body: low corner, then high corner.
fn bounds(result: &Value) -> ([f64; 3], [f64; 3]) {
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for body in result["bodies"].as_array().unwrap() {
        for axis in 0..3 {
            low[axis] = low[axis].min(body["bbox"]["min"][axis].as_f64().unwrap());
            high[axis] = high[axis].max(body["bbox"]["max"][axis].as_f64().unwrap());
        }
    }
    (low, high)
}

fn same_box(result: &Value, low: [f64; 3], high: [f64; 3]) {
    let (got_low, got_high) = bounds(result);
    for axis in 0..3 {
        assert!(
            (got_low[axis] - low[axis]).abs() < 1e-4,
            "{got_low:?} vs {low:?}"
        );
        assert!(
            (got_high[axis] - high[axis]).abs() < 1e-4,
            "{got_high:?} vs {high:?}"
        );
    }
}

fn bodies(result: &Value) -> usize {
    result["bodies"].as_array().unwrap().len()
}

fn feature_types(document: &Value) -> Vec<String> {
    document["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["type"].as_str().unwrap().to_owned())
        .collect()
}

fn check_replayed(report: &Report) {
    if std::env::var_os(CLI_ENV).is_some() {
        assert_eq!(
            report.outcome().unwrap().check,
            Check::Verified,
            "{:?}",
            report.losses()
        );
    }
}

fn codes(report: &Report) -> Vec<String> {
    report
        .losses()
        .iter()
        .filter_map(|loss| loss.code.clone())
        .collect()
}

#[test]
fn a_cube_with_a_hole_is_a_box_and_a_cut_driven_by_its_parameters() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert("cube_with_hole.scad", None);
    let doc = document(&bytes);
    let params: Vec<_> = doc["params"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(params, ["width", "depth", "height", "hole_r"]);
    assert_eq!(feature_types(&doc), ["box", "cylinder"]);
    let features = doc["features"].as_array().unwrap();
    assert_eq!(features[0]["length"], "width");
    assert_eq!(features[0]["width"], "depth");
    assert_eq!(features[0]["height"], "height");
    assert_eq!(features[1]["radius"], "hole_r");
    assert_eq!(features[1]["operation"], "cut");
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    assert_eq!(bodies(&base), 1);
    close(
        volume(&base),
        20.0 * 30.0 * 10.0 - PI * 16.0 * 10.0,
        "block with hole",
    );
    same_box(&base, [0.0, 0.0, 0.0], [20.0, 30.0, 10.0]);
    let wider = eval(&cli, &bytes, &[("width", "40")]);
    close(
        volume(&wider),
        40.0 * 30.0 * 10.0 - PI * 16.0 * 10.0,
        "width 40",
    );
    let bored = eval(&cli, &bytes, &[("hole_r", "5")]);
    close(volume(&bored), 6000.0 - PI * 25.0 * 10.0, "hole_r 5");
}

#[test]
fn a_parameterized_cylinder_stays_a_true_cylinder() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert("parameterized_cylinder.scad", None);
    let doc = document(&bytes);
    assert_eq!(feature_types(&doc), ["cylinder"]);
    assert_eq!(doc["features"][0]["radius"], "radius");
    assert_eq!(doc["features"][0]["height"], "length");
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    close(volume(&base), PI * 36.0 * 25.0, "cylinder");
    same_box(&base, [-6.0, -6.0, 0.0], [6.0, 6.0, 25.0]);
    let edited = eval(&cli, &bytes, &[("radius", "3"), ("length", "10")]);
    close(volume(&edited), PI * 9.0 * 10.0, "radius 3 length 10");
}

#[test]
fn an_extruded_polygon_is_a_sketch_and_an_extrude() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert("extruded_polygon.scad", None);
    let doc = document(&bytes);
    assert_eq!(feature_types(&doc), ["sketch", "extrude"]);
    assert_eq!(doc["features"][1]["extent"]["distance"], "thickness");
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    close(volume(&base), 72.0 * 5.0, "L profile");
    same_box(&base, [0.0, 0.0, 0.0], [12.0, 10.0, 5.0]);
    let thicker = eval(&cli, &bytes, &[("thickness", "8")]);
    close(volume(&thicker), 72.0 * 8.0, "thickness 8");
}

#[test]
fn a_polygon_with_a_hole_keeps_its_hole() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert("polygon_with_hole.scad", None);
    let doc = document(&bytes);
    assert_eq!(feature_types(&doc), ["sketch", "extrude"]);
    assert_eq!(doc["features"][1]["profiles"]["type"], "whole_boundaries");
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    close(volume(&base), (100.0 - 16.0) * 4.0, "frame");
    same_box(&base, [0.0, 0.0, 0.0], [10.0, 10.0, 4.0]);
}

#[test]
fn a_revolved_square_is_a_sketch_and_a_true_revolve() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert("revolved_square.scad", None);
    let doc = document(&bytes);
    assert_eq!(feature_types(&doc), ["sketch", "revolve"]);
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    close(volume(&base), PI * (64.0 - 9.0) * 4.0, "ring");
    same_box(&base, [-8.0, -8.0, 0.0], [8.0, 8.0, 4.0]);
    // The profile's numbers are not tied to a parameter, so the edit is made in the script.
    let (taller, _) = convert("revolved_square.scad", Some(("[5, 4]", "[5, 6]")));
    close(
        volume(&eval(&cli, &taller, &[])),
        PI * 55.0 * 6.0,
        "taller ring",
    );
}

#[test]
fn a_circular_loop_of_holes_is_one_pattern() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert("circular_pattern.scad", None);
    let doc = document(&bytes);
    assert_eq!(feature_types(&doc), ["cylinder", "cylinder", "pattern"]);
    assert_eq!(doc["features"][2]["pattern"]["type"], "circular");
    assert_eq!(doc["features"][2]["pattern"]["count"], "6");
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    assert_eq!(bodies(&base), 1);
    close(
        volume(&base),
        PI * 400.0 * 5.0 - 6.0 * PI * 4.0 * 5.0,
        "disc with six holes",
    );
    same_box(&base, [-20.0, -20.0, 0.0], [20.0, 20.0, 5.0]);
}

#[test]
fn a_translate_and_rotate_stack_places_boxes_exactly() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert("transform_stack.scad", None);
    let doc = document(&bytes);
    let types = feature_types(&doc);
    assert!(types.contains(&"move".to_owned()), "{types:?}");
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    close(volume(&base), 1000.0 + 24.0, "two boxes");
    let r = 10.0 * 2f64.sqrt() / 2.0;
    same_box(&base, [5.0 - r, 0.0, -2.0], [34.0, 5.0 + 2.0 * r, 10.0]);
}

#[test]
fn a_hull_keeps_its_parts_and_names_the_loss() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert("hull_of_parts.scad", None);
    let all = codes(&report);
    assert!(
        all.contains(&"openscad/unsupported-kept".to_owned()),
        "{all:?}"
    );
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    close(
        volume(&base),
        125.0 + 4.0 / 3.0 * PI * 8.0,
        "cube and sphere without the hull",
    );
}

#[test]
fn an_intersection_keeps_the_part_inside_both() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert("intersection_of_cube_and_sphere.scad", None);
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    close(volume(&base), 4.0 / 3.0 * PI * 343.0 / 8.0, "sphere octant");
    same_box(&base, [0.0, 0.0, 0.0], [7.0, 7.0, 7.0]);
}

#[test]
fn a_difference_inside_a_difference_is_built_as_its_own_body_and_combined() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert("nested_difference.scad", None);
    let doc = document(&bytes);
    assert!(feature_types(&doc).contains(&"combine".to_owned()));
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    // Cutting the frame leaves the pillar inside it apart from the wall outside it.
    assert_eq!(bodies(&base), 2);
    close(volume(&base), 1000.0 - 20.0 * 10.0, "block less a frame");
    same_box(&base, [0.0, 0.0, 0.0], [10.0, 10.0, 10.0]);
}

#[test]
fn a_linear_loop_of_cubes_is_one_pattern_joined_to_one_body() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert("linear_pattern.scad", None);
    let doc = document(&bytes);
    assert!(feature_types(&doc).contains(&"pattern".to_owned()));
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    assert_eq!(bodies(&base), 1);
    close(volume(&base), 4.0 * 125.0, "four cubes");
    same_box(&base, [0.0, 0.0, 0.0], [29.0, 5.0, 5.0]);
}

#[test]
fn cones_point_either_way() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert("cones.scad", None);
    let doc = document(&bytes);
    assert_eq!(feature_types(&doc), ["cone", "cone"]);
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    close(volume(&base), 2.0 * PI * 25.0 * 10.0 / 3.0, "two cones");
    same_box(&base, [-5.0, -5.0, 0.0], [25.0, 5.0, 10.0]);
}

#[test]
fn a_script_that_reads_a_missing_library_names_the_loss() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.scad");
    std::fs::write(&path, "use <MCAD/boxes.scad>\ncube(4);\n").unwrap();
    let mut report = Report::default();
    let model = dutchman_core::read(Format::OpenScad, &path, &mut report).unwrap();
    SolidCraftWriter::default()
        .write(&model, &mut Vec::new(), &mut report)
        .unwrap();
    assert!(codes(&report).contains(&"openscad/library-missing".to_owned()));
}

fn convert_text(name: &str, text: &str) -> (Result<Vec<u8>, dutchman_core::Error>, Report) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, text).unwrap();
    let mut report = Report::default();
    let model = dutchman_core::read(Format::OpenScad, &path, &mut report).unwrap();
    let mut bytes = Vec::new();
    let result = SolidCraftWriter::default()
        .write(&model, &mut bytes, &mut report)
        .map(|()| bytes);
    (result, report)
}

#[test]
fn settings_and_flags_are_not_numeric_parameters_of_the_design() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert_text(
        "flags.scad",
        "$fn = 32;\nwide = true;\nmode = \"box\";\ncylinder(r = 3, h = 2);\n",
    );
    let doc = document(&bytes.unwrap());
    let params: Vec<_> = doc["params"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["name"].as_str().unwrap(), p["expr"].as_str().unwrap()))
        .collect();
    assert_eq!(params, [("wide", "1")]);
    let all = codes(&report);
    for code in [
        "openscad/special-variable",
        "openscad/parameter-flag",
        "openscad/parameter-not-numeric",
    ] {
        assert!(all.contains(&code.to_owned()), "{code} in {all:?}");
    }
    assert!(
        !all.contains(&"openscad/parameter-expression".to_owned()),
        "{all:?}"
    );
}

#[test]
fn a_script_with_nothing_convertible_says_why_it_was_refused() {
    let _integration_test = crate::parallel_test();
    let (result, report) = convert_text("text.scad", "linear_extrude(1) text(\"A\", size = 5);\n");
    let message = result.unwrap_err().to_string();
    assert!(message.contains("none of the script's solids"), "{message}");
    assert!(message.contains("text"), "{message}");
    assert!(codes(&report).contains(&"openscad/unsupported-dropped".to_owned()));
}

#[test]
fn a_target_inside_the_window_maps_features() {
    let _integration_test = crate::parallel_test();
    let mut report = Report::default();
    let model = dutchman_core::read(Format::OpenScad, &fixture("cones.scad"), &mut report).unwrap();
    let mut bytes = Vec::new();
    SolidCraftWriter::default()
        .target_version(Some(SolidCraftVersion::default()))
        .write(&model, &mut bytes, &mut report)
        .unwrap();
    assert!(!codes(&report).contains(&"openscad/target-too-old".to_owned()));
    assert_eq!(feature_types(&document(&bytes)), ["cone", "cone"]);
}

/// Converts script text, requiring the conversion to succeed.
fn convert_ok(name: &str, text: &str) -> (Vec<u8>, Report) {
    let (bytes, report) = convert_text(name, text);
    (bytes.unwrap(), report)
}

fn feature<'a>(doc: &'a Value, kind: &str) -> &'a Value {
    doc["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["type"] == kind)
        .unwrap_or_else(|| panic!("no {kind} in {:?}", feature_types(doc)))
}

#[test]
fn a_module_argument_dimension_is_an_expression_over_the_parameter() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert_ok(
        "module_box.scad",
        "width = 20;\nmodule box(w) { cube([w, w / 2, 3]); }\nbox(width);\n",
    );
    let doc = document(&bytes);
    assert_eq!(feature_types(&doc), ["box"]);
    let features = doc["features"].as_array().unwrap();
    assert_eq!(features[0]["length"], "width");
    assert_eq!(features[0]["width"], "width / 2");
    assert_eq!(features[0]["height"], "3 mm");
    assert!(
        !codes(&report).contains(&"openscad/parameter-expression".to_owned()),
        "{:?}",
        codes(&report)
    );
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    close(volume(&base), 20.0 * 10.0 * 3.0, "box at width 20");
    let wider = eval(&cli, &bytes, &[("width", "40")]);
    close(volume(&wider), 40.0 * 20.0 * 3.0, "box at width 40");
    same_box(&wider, [0.0, 0.0, 0.0], [40.0, 20.0, 3.0]);
}

#[test]
fn a_translate_driven_by_a_parameter_moves_with_it() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert_ok(
        "shifted.scad",
        "shift = 15;\ngap = 2;\ntranslate([shift, gap * 2, 0]) cube(5);\n",
    );
    let doc = document(&bytes);
    assert_eq!(feature_types(&doc), ["box"]);
    assert_eq!(
        doc["features"][0]["corner"],
        serde_json::json!(["shift", "gap * 2", 0.0])
    );
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    same_box(&base, [15.0, 4.0, 0.0], [20.0, 9.0, 5.0]);
    let moved = eval(&cli, &bytes, &[("shift", "40"), ("gap", "5")]);
    close(volume(&moved), 125.0, "the box keeps its size");
    same_box(&moved, [40.0, 10.0, 0.0], [45.0, 15.0, 5.0]);
}

#[test]
fn a_polygon_point_driven_by_a_parameter_follows_it() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert_ok(
        "wedge.scad",
        "reach = 12;\nlinear_extrude(4) polygon([[0, 0], [reach, 0], [reach, 5], [0, 5]]);\n",
    );
    let doc = document(&bytes);
    assert_eq!(feature_types(&doc), ["sketch", "extrude"]);
    let points = doc["features"][0]["sketch"]["points"].as_array().unwrap();
    let driven: Vec<_> = points
        .iter()
        .filter(|p| p.get("exprs").is_some())
        .map(|p| p["exprs"].clone())
        .collect();
    assert_eq!(
        driven,
        [
            serde_json::json!({"x": "reach"}),
            serde_json::json!({"x": "reach"})
        ]
    );
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    close(volume(&base), 12.0 * 5.0 * 4.0, "plate at reach 12");
    let longer = eval(&cli, &bytes, &[("reach", "20")]);
    close(volume(&longer), 20.0 * 5.0 * 4.0, "plate at reach 20");
    same_box(&longer, [0.0, 0.0, 0.0], [20.0, 5.0, 4.0]);
}

#[test]
fn a_loop_count_driven_by_a_parameter_changes_the_number_of_copies() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert_ok(
        "row.scad",
        "n = 4;\nfor (i = [0 : n - 1]) translate([i * 8, 0, 0]) cube(5);\n",
    );
    let doc = document(&bytes);
    assert_eq!(feature(&doc, "pattern")["pattern"]["count1"], "n");
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    close(volume(&base), 4.0 * 125.0, "four cubes");
    same_box(&base, [0.0, 0.0, 0.0], [29.0, 5.0, 5.0]);
    let more = eval(&cli, &bytes, &[("n", "6")]);
    close(volume(&more), 6.0 * 125.0, "six cubes");
    same_box(&more, [0.0, 0.0, 0.0], [45.0, 5.0, 5.0]);
    let fewer = eval(&cli, &bytes, &[("n", "2")]);
    close(volume(&fewer), 2.0 * 125.0, "two cubes");
}

#[test]
fn a_loop_spacing_that_depends_on_a_parameter_is_named_as_a_loss() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert_ok(
        "pitch.scad",
        "n = 3;\npitch = 8;\nfor (i = [0 : n - 1]) translate([i * pitch, 0, 0]) cube(5);\n",
    );
    let doc = document(&bytes);
    assert_eq!(feature(&doc, "pattern")["pattern"]["count1"], "n");
    assert_eq!(feature(&doc, "pattern")["pattern"]["spacing1"], "8 mm");
    let notes: Vec<_> = report
        .losses()
        .iter()
        .filter(|l| l.code.as_deref() == Some("openscad/parameter-expression"))
        .map(|l| l.detail.clone())
        .collect();
    assert!(
        notes
            .iter()
            .any(|n| n.contains("spacing") && n.contains("`pitch`")),
        "{notes:?}"
    );
    check_replayed(&report);
}

#[test]
fn an_expression_solidcraft_cannot_take_keeps_its_value_and_says_so() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert_ok(
        "untaken.scad",
        "a = 5;\nfunction twice(x) = x * 2;\ncube([a % 3 + 10, twice(a), 4]);\n",
    );
    let doc = document(&bytes);
    let features = doc["features"].as_array().unwrap();
    assert_eq!(features[0]["length"], "12 mm");
    assert_eq!(features[0]["width"], "10 mm");
    assert_eq!(features[0]["height"], "4 mm");
    let notes: Vec<_> = report
        .losses()
        .iter()
        .filter(|l| l.code.as_deref() == Some("openscad/parameter-expression"))
        .map(|l| l.detail.clone())
        .collect();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(
        notes
            .iter()
            .any(|n| n.contains("`a % 3 + 10`") && n.contains("`a`")),
        "{notes:?}"
    );
    assert!(notes.iter().any(|n| n.contains("`twice(a)`")), "{notes:?}");
    check_replayed(&report);
}

#[test]
fn a_centered_box_and_a_scaled_cylinder_keep_their_parameters() {
    let _integration_test = crate::parallel_test();
    let (bytes, report) = convert_ok(
        "centered.scad",
        "w = 10;\nr = 3;\ntranslate([3 * w, 0, 0]) cube([w, 4, 2], center = true);\nscale([2, 2, 1]) cylinder(h = 5, r = r);\n",
    );
    let doc = document(&bytes);
    let boxed = feature(&doc, "box");
    assert_eq!(boxed["length"], "w");
    assert_eq!(boxed["corner"][0], "(3 * w) - w / 2");
    let cylinder = feature(&doc, "cylinder");
    assert_eq!(cylinder["radius"], "2 * r");
    check_replayed(&report);
    let Some(cli) = cli() else { return };
    let base = eval(&cli, &bytes, &[]);
    close(volume(&base), 80.0 + PI * 36.0 * 5.0, "box and cylinder");
    same_box(&base, [-6.0, -6.0, -1.0], [35.0, 6.0, 5.0]);
    let wider = eval(&cli, &bytes, &[("w", "20"), ("r", "4")]);
    close(volume(&wider), 160.0 + PI * 64.0 * 5.0, "edited");
    same_box(&wider, [-8.0, -8.0, -1.0], [70.0, 8.0, 5.0]);
}
