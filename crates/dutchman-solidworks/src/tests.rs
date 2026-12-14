#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

#[path = "../../dutchman-solidcraft/tests/common/mod.rs"]
mod common;

use std::collections::BTreeMap;

use dutchman_core::{Error, Mode, Model, Report, Writer};
use serde_json::{json, Value};

use super::{generate, SolidWorksWriter};

// Synthetic CADIR, following dutchman-freecad's tests. The B-rep is cadmpeg's generated cube;
// the history is authored here to test macro text only.
/// A synthetic part: a sketched circle extruded 5 mm, beside the unit cube's final shape.
fn pad() -> Model {
    pad_with(
        json!({"kind": "one_sided", "side": {"termination": {"kind": "blind", "length": 5.0}}}),
    )
}

/// [`pad`] with another extent.
fn pad_with(extent: Value) -> Model {
    let mut wire =
        dutchman_core::ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
    let arena = &mut wire["model"];
    arena["sketches"] = json!([{
        "id": "synthetic:test:sketch#1",
        "name": "Profile",
        "placement": {"kind": "resolved", "frame": {
            "origin": {"x": 0.0, "y": 0.0, "z": 0.0},
            "normal": {"x": 0.0, "y": 0.0, "z": 1.0},
            "u_axis": {"x": 1.0, "y": 0.0, "z": 0.0}
        }},
        "profiles": [[{"entity": "synthetic:test:sketch-entity#1", "reversed": false}]]
    }]);
    arena["sketch_entities"] = json!([{"id": "synthetic:test:sketch-entity#1", "sketch": "synthetic:test:sketch#1", "construction": false, "geometry": {"kind": "circle", "center": {"u": 5.0, "v": 0.0}, "radius": 2.0}, "endpoint_refs": []}]);
    arena["features"] = json!([
        {"id": "synthetic:test:feature#1", "ordinal": 0, "name": "Profile", "suppressed": false, "definition": {"kind": "operation", "value": {"kind": "sketch", "value": {"sketch": {"kind": "planar", "sketch": "synthetic:test:sketch#1"}}}}, "dependencies": [], "source_properties": {}, "source_content": [], "outputs": []},
        {"id": "synthetic:test:feature#2", "ordinal": 1, "name": "Solid", "suppressed": false, "definition": {"kind": "operation", "value": {"kind": "extrude", "value": {"profile": {"kind":"planar", "value": {"kind": "sketch", "value": "synthetic:test:sketch#1"}}, "direction": {"kind": "profile_normal"}, "start": {"kind": "profile_plane"}, "extent": {"kind": "one_sided", "side": {"termination": {"kind": "blind", "length": 5.0}}}, "op": "new_body"}}}, "dependencies": [], "source_properties": {}, "source_content": [], "outputs": []}
    ]);
    arena["features"][1]["definition"]["value"]["value"]["extent"] = extent;
    model(&wire)
}

fn model(wire: &Value) -> Model {
    Model {
        ir: common::legacy::from_str(&wire.to_string()).unwrap(),
        fidelity: None,
        name: "Synthetic".to_owned(),
        source_file: None,
        source_step: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: None,
        assembly: None,
    }
}

fn written(model: &Model) -> Result<(String, Report), Error> {
    let mut bytes = Vec::new();
    let mut report = Report::default();
    SolidWorksWriter::new().write(model, &mut bytes, &mut report)?;
    Ok((String::from_utf8(bytes).unwrap(), report))
}

fn refusal(model: &Model) -> String {
    let error = written(model).expect_err("the writer refuses");
    let message = error.to_string();
    assert!(message.contains("not supported yet"), "{message}");
    assert!(
        !message.contains("corrupt") && !message.contains("invalid"),
        "{message}"
    );
    message
}

/// Mapped rows as the history mapper writes them, for the generator alone.
fn sketch_row(id: u64, name: &str, curves: Value, points: Value) -> Value {
    json!({"type": "sketch", "id": id, "name": name, "suppressed": false,
        "plane": {"type": "origin", "name": "XY"},
        "sketch": {"points": points, "curves": curves, "constraints": []}})
}

fn extrude_row(id: u64, sketch: u64, name: &str, operation: &str, extent: Value) -> Value {
    json!({"type": "extrude", "id": id, "sketch": sketch, "name": name, "suppressed": false,
        "operation": operation, "profiles": {"type": "all"}, "extent": extent})
}

fn points(positions: &[[f64; 2]]) -> Value {
    Value::Array(
        positions
            .iter()
            .enumerate()
            .map(|(index, pos)| json!({"id": format!("p{index}"), "fixed": index == 0, "pos": pos}))
            .collect(),
    )
}

/// A slot: a construction circle, two lines and two arcs, padded 10 mm and then extended 2 mm
/// the other way by a parameter.
fn slot_rows() -> Vec<Value> {
    let curves = json!([
        {"type": "line", "id": "c1", "a": 1, "b": 2, "construction": false},
        {"type": "arc", "id": "c2", "a": 2, "b": 3, "c": 5, "construction": false},
        {"type": "line", "id": "c3", "a": 3, "b": 4, "construction": false},
        {"type": "arc", "id": "c4", "a": 4, "b": 1, "c": 6, "construction": false},
        {"type": "circle", "id": "c5", "c": 0, "r": 1.25, "construction": true}
    ]);
    let points = points(&[
        [0.0, 0.0],
        [-10.0, -4.0],
        [10.0, -4.0],
        [10.0, 4.0],
        [-10.0, 4.0],
        [10.0, 0.0],
        [-10.0, 0.0],
    ]);
    vec![
        sketch_row(1, "Slot sketch", curves, points),
        extrude_row(
            2,
            1,
            "Slot",
            "new_body",
            json!({"direction": "positive", "distance": "10 mm"}),
        ),
        extrude_row(
            3,
            1,
            "Slot back",
            "join",
            json!({"direction": "negative", "distance": "back"}),
        ),
    ]
}

/// Two blind pockets in the slot, on either side of the XY plane.
fn pocket_rows() -> Vec<Value> {
    let mut rows = slot_rows();
    rows.push(sketch_row(
        4,
        "Pocket sketch",
        json!([
            {"type": "circle", "id": "c1", "c": 0, "r": 1.0, "construction": false}
        ]),
        points(&[[0.0, 0.0]]),
    ));
    rows.push(extrude_row(
        5,
        4,
        "Pocket front",
        "cut",
        json!({"direction": "positive", "distance": "3 mm"}),
    ));
    rows.push(extrude_row(
        6,
        4,
        "Pocket back",
        "cut",
        json!({"direction": "negative", "distance": "back / 2"}),
    ));
    rows
}

/// A 20 x 10 mm block padded 10 mm symmetric about XY, a boss run 8 mm up and 7 mm down, and
/// three through-all cuts: both ways, down only, and up with 2 mm down. Each feature has its
/// own sketch so a volunteer can check each feature's volume on its own.
fn extent_rows() -> Vec<Value> {
    let block = json!([
        {"type": "line", "id": "c1", "a": 0, "b": 1, "construction": false},
        {"type": "line", "id": "c2", "a": 1, "b": 2, "construction": false},
        {"type": "line", "id": "c3", "a": 2, "b": 3, "construction": false},
        {"type": "line", "id": "c4", "a": 3, "b": 0, "construction": false}
    ]);
    let circle = |radius: f64| json!([{"type": "circle", "id": "c1", "c": 0, "r": radius, "construction": false}]);
    vec![
        sketch_row(
            1,
            "Block sketch",
            block,
            points(&[[-10.0, -5.0], [10.0, -5.0], [10.0, 5.0], [-10.0, 5.0]]),
        ),
        extrude_row(
            2,
            1,
            "Block",
            "new_body",
            json!({"direction": "symmetric", "convention": "total_distance", "distance": "10 mm"}),
        ),
        sketch_row(3, "Boss sketch", circle(2.0), points(&[[5.0, 0.0]])),
        extrude_row(
            4,
            3,
            "Boss",
            "join",
            json!({"direction": "positive", "distance": "8 mm", "distance2": "7 mm"}),
        ),
        sketch_row(5, "Hole sketch", circle(1.0), points(&[[-5.0, 0.0]])),
        extrude_row(
            6,
            5,
            "Hole",
            "cut",
            json!({"direction": "symmetric", "convention": "total_distance", "distance": "0 mm", "through_all": true}),
        ),
        sketch_row(7, "Notch sketch", circle(1.0), points(&[[0.0, -3.0]])),
        extrude_row(
            8,
            7,
            "Notch",
            "cut",
            json!({"direction": "negative", "distance": "0 mm", "through_all": true}),
        ),
        sketch_row(9, "Groove sketch", circle(1.0), points(&[[0.0, 3.0]])),
        extrude_row(
            10,
            9,
            "Groove",
            "cut",
            json!({"direction": "positive", "distance": "0 mm", "through_all": true, "distance2": "2 mm"}),
        ),
    ]
}

fn generated(rows: &[Value]) -> Result<String, String> {
    let parameters = BTreeMap::from([("back".to_owned(), "(0.2 cm)".to_owned())]);
    generate::macro_text(rows, &parameters).map(|(script, _)| script)
}

#[test]
fn synthetic_histories_match_macro_goldens() {
    let (pad, report) = written(&pad()).unwrap();
    assert_eq!(report.outcome().unwrap().mode, Mode::History);
    assert_eq!(report.outcome().unwrap().features.len(), 2);
    for (kind, script, golden) in [
        ("pad", pad, include_str!("../tests/golden/pad.swb")),
        (
            "extents",
            generated(&extent_rows()).unwrap(),
            include_str!("../tests/golden/extents.swb"),
        ),
        (
            "planes",
            generated(&plane_rows()).unwrap(),
            include_str!("../tests/golden/planes.swb"),
        ),
        (
            "pockets",
            generated(&pocket_rows()).unwrap(),
            include_str!("../tests/golden/pockets.swb"),
        ),
        (
            "revolve",
            generated(&revolve_rows()).unwrap(),
            include_str!("../tests/golden/revolve.swb"),
        ),
        (
            "slot",
            generated(&slot_rows()).unwrap(),
            include_str!("../tests/golden/slot.swb"),
        ),
    ] {
        if std::env::var_os("DUTCHMAN_SOLIDWORKS_BLESS").is_some() {
            let path = format!("{}/tests/golden/{kind}.swb", env!("CARGO_MANIFEST_DIR"));
            std::fs::write(path, &script).unwrap();
            continue;
        }
        assert_eq!(script, golden, "{kind}");
    }
}

#[test]
fn unmapped_history_two_bodies_and_assemblies_are_refused() {
    let mut wire = dutchman_core::ir_wire::to_value(&pad().ir).unwrap();
    wire["model"]["features"][1]["definition"] = json!({"kind": "operation", "value": {"kind": "native", "value": {"kind": "Synthetic unsupported feature", "parameters": {}}}});
    refusal(&model(&wire));

    let mut wire = dutchman_core::ir_wire::to_value(&pad().ir).unwrap();
    let mut second = wire["geometry"]["bodies"][0].clone();
    second["id"] = json!("synthetic:test:body#2");
    wire["geometry"]["bodies"]
        .as_array_mut()
        .unwrap()
        .push(second);
    assert!(refusal(&model(&wire)).contains("more than one body"));

    let part = pad();
    let assembly = Model {
        assembly: Some(dutchman_core::Assembly {
            own_part: None,
            parts: vec![part.clone()],
            placements: Vec::new(),
            joints: Vec::new(),
            links: Vec::new(),
            left_out: Vec::new(),
            held: Vec::new(),
            joint_notes: Vec::new(),
            stored_placements: Vec::new(),
            identities: Vec::new(),
            definitions: Vec::new(),
        }),
        ..part
    };
    assert!(refusal(&assembly).contains("assemblies"));
}

#[test]
fn forms_beyond_the_first_slice_are_refused_by_name() {
    let base = slot_rows();
    let with = |index: usize, key: &str, value: Value| {
        let mut rows = base.clone();
        rows[index][key] = value;
        generated(&rows).unwrap_err()
    };
    let extent = |extra: Value| {
        let mut extent = json!({"direction": "positive", "distance": "10 mm"});
        for (key, value) in extra.as_object().unwrap() {
            extent[key] = value.clone();
        }
        extent
    };
    for (error, expected) in [
        (
            with(1, "operation", json!("cut")),
            "cut extrusions before a solid",
        ),
        (
            with(2, "operation", json!("intersect")),
            "intersecting extrusions",
        ),
        (with(2, "operation", json!("new_body")), "second body"),
        (
            with(1, "extent", extent(json!({"direction": "symmetric"}))),
            "not measured by their total distance",
        ),
        (
            with(1, "extent", extent(json!({"through_all": true}))),
            "through-all boss extrusions",
        ),
        (
            with(1, "extent", extent(json!({"taper": "1 deg"}))),
            "tapered",
        ),
        (
            with(1, "extent", extent(json!({"taper2": "1 deg"}))),
            "tapered",
        ),
        (
            with(1, "extent", extent(json!({"to": {"type": "face"}}))),
            "up to a face",
        ),
        (
            with(1, "extent", extent(json!({"start_offset": "1 mm"}))),
            "start off",
        ),
        (
            with(1, "profiles", json!({"type": "curves", "ids": ["c1"]})),
            "selected sketch regions",
        ),
        (
            with(
                0,
                "plane",
                json!({"type": "offset", "base": {"type": "origin", "name": "XZ"}, "distance": "5 mm"}),
            ),
            "off the origin planes",
        ),
        (
            with(0, "plane", json!({"type": "origin", "name": "ZX"})),
            "off the origin planes",
        ),
        (with(0, "type", json!("loft")), "loft features"),
        (
            with(1, "extent", extent(json!({"distance": "1 furlong"}))),
            "\"1 furlong\"",
        ),
    ] {
        assert!(error.contains(expected), "{error}");
        assert!(error.contains("not supported yet"), "{error}");
    }
    let mut rows = base.clone();
    rows[0]["sketch"]["curves"][4] = json!({"type": "ellipse", "c": 0, "m": 5, "r": 2.0});
    assert!(generated(&rows)
        .unwrap_err()
        .contains("ellipse sketch curves are not supported yet"));
    let mut rows = base.clone();
    rows[1]["name"] = json!("Slot sketch");
    assert!(generated(&rows)
        .unwrap_err()
        .contains("duplicate feature names"));
    assert!(generated(&[]).is_err());
}

#[test]
fn a_frame_plane_equal_to_xy_is_the_front_plane() {
    let mut rows = slot_rows();
    rows[0]["plane"] = json!({"plane": {"origin": [0.0, 0.0, 0.0], "x_dir": [1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0]}});
    assert_eq!(generated(&rows).unwrap(), generated(&slot_rows()).unwrap());
    rows[0]["plane"]["plane"]["origin"] = json!([0.0, 0.0, 3.0]);
    assert!(generated(&rows)
        .unwrap_err()
        .contains("off the origin planes"));
    // XZ and YZ frames are the Top and Right planes; the same plane with its axes turned
    // or flipped is not one of them.
    for (x_dir, y_dir, named) in [
        ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], Some("XZ")),
        ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], Some("YZ")),
        ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], None),
        ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0], None),
    ] {
        let mut rows = slot_rows();
        rows[0]["plane"] =
            json!({"plane": {"origin": [0.0, 0.0, 0.0], "x_dir": x_dir, "y_dir": y_dir}});
        let result = generated(&rows);
        match named {
            Some(name) => {
                rows[0]["plane"] = json!({"type": "origin", "name": name});
                assert_eq!(result.unwrap(), generated(&rows).unwrap());
            }
            None => assert!(result.unwrap_err().contains("off the origin planes")),
        }
    }
}

/// A 20 x 10 mm block 6 mm tall standing on XY, a 4 x 3 mm boss sketched on XZ off center
/// and run 15 mm up +Y, and a 2 x 2 mm notch sketched on YZ and cut 5 mm along +X. No profile
/// is symmetric about any axis, so a turned or mirrored plane changes the volume.
fn plane_rows() -> Vec<Value> {
    let rectangle = |id: u64, name: &str, plane: &str, low: [f64; 2], high: [f64; 2]| {
        let mut row = sketch_row(
            id,
            name,
            json!([
                {"type": "line", "id": "c1", "a": 0, "b": 1, "construction": false},
                {"type": "line", "id": "c2", "a": 1, "b": 2, "construction": false},
                {"type": "line", "id": "c3", "a": 2, "b": 3, "construction": false},
                {"type": "line", "id": "c4", "a": 3, "b": 0, "construction": false}
            ]),
            points(&[
                [low[0], low[1]],
                [high[0], low[1]],
                [high[0], high[1]],
                [low[0], high[1]],
            ]),
        );
        row["plane"] = json!({"type": "origin", "name": plane});
        row
    };
    let blind = |distance: &str| json!({"direction": "positive", "distance": distance});
    vec![
        rectangle(1, "Block sketch", "XY", [0.0, 0.0], [20.0, 10.0]),
        extrude_row(2, 1, "Block", "new_body", blind("6 mm")),
        // XZ's v axis is -Z: this is X 2 to 6, Z 2 to 5.
        rectangle(3, "Boss sketch", "XZ", [2.0, -5.0], [6.0, -2.0]),
        extrude_row(4, 3, "Boss", "join", blind("15 mm")),
        // YZ's axes are +Y and +Z: this is Y 8 to 12, Z 1 to 3.
        rectangle(5, "Notch sketch", "YZ", [8.0, 1.0], [12.0, 3.0]),
        extrude_row(6, 5, "Notch", "cut", blind("5 mm")),
    ]
}

#[test]
fn origin_plane_sketches_open_on_the_template_planes() {
    let script = generated(&plane_rows()).unwrap();
    for line in [
        "    OpenSketch\n    AddLine 0, 0, 0.02, 0, False\n",
        "    OpenSketchOn 2\n    AddLine 0.002, -0.005, 0.006, -0.005, False\n",
        // On the Right plane, history (u, v) is sketch (-v, u).
        "    OpenSketchOn 3\n    AddLine -0.001, 0.008, -0.001, 0.012, False\n",
        "Private Function OriginPlane(ByVal Index As Long) As Object\n",
    ] {
        assert!(script.contains(line), "{line}");
    }
    // Macros with only XY sketches leave the plane helpers out.
    assert!(!generated(&slot_rows()).unwrap().contains("OriginPlane"));
}

fn revolve_row(id: u64, sketch: u64, name: &str, operation: &str, axis: Value) -> Value {
    json!({"type": "revolve", "id": id, "sketch": sketch, "name": name, "suppressed": false,
        "profiles": {"type": "all"}, "axis": axis, "angle": "360 deg", "operation": operation,
        "convention": "sketch_normal"})
}

/// A tube turned a full turn about the Y axis, a boss turned on the YZ plane about the same
/// axis, and a groove cut 90 degrees symmetric about the XY plane, turned about a construction
/// line of its own sketch. Expected volume 128π + 27π - 10π = 145π mm³.
fn revolve_rows() -> Vec<Value> {
    let y_axis = json!({"type": "line", "origin": [0.0, 0.0, 0.0], "dir": [0.0, 1.0, 0.0]});
    let rectangle = |id: u64, name: &str, low: [f64; 2], high: [f64; 2]| {
        sketch_row(
            id,
            name,
            json!([
                {"type": "line", "id": "c1", "a": 0, "b": 1, "construction": false},
                {"type": "line", "id": "c2", "a": 1, "b": 2, "construction": false},
                {"type": "line", "id": "c3", "a": 2, "b": 3, "construction": false},
                {"type": "line", "id": "c4", "a": 3, "b": 0, "construction": false}
            ]),
            points(&[
                [low[0], low[1]],
                [high[0], low[1]],
                [high[0], high[1]],
                [low[0], high[1]],
            ]),
        )
    };
    // YZ's axes are +Y and +Z: this is Y 4 to 7, Z 0 to 3.
    let mut boss = rectangle(3, "Boss sketch", [4.0, 0.0], [7.0, 3.0]);
    boss["plane"] = json!({"type": "origin", "name": "YZ"});
    let mut groove = rectangle(5, "Groove sketch", [4.0, 1.0], [6.0, 3.0]);
    groove["sketch"]["points"] = points(&[
        [4.0, 1.0],
        [6.0, 1.0],
        [6.0, 3.0],
        [4.0, 3.0],
        [0.0, 0.0],
        [0.0, 4.0],
    ]);
    groove["sketch"]["curves"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type": "line", "id": "c5", "a": 4, "b": 5, "construction": true}));
    let mut cut = revolve_row(
        6,
        5,
        "Groove",
        "cut",
        json!({"type": "sketch_line", "curve": "c5"}),
    );
    cut["angle"] = json!("90 deg");
    cut["symmetric"] = json!(true);
    vec![
        rectangle(1, "Tube sketch", [2.0, 0.0], [6.0, 4.0]),
        revolve_row(2, 1, "Tube", "new_body", y_axis.clone()),
        boss,
        revolve_row(4, 3, "Boss", "join", y_axis),
        groove,
        cut,
    ]
}

#[test]
fn revolves_draw_their_axis_and_call_their_own_helper() {
    let script = generated(&revolve_rows()).unwrap();
    for line in [
        "Dim Axes(0 To 2) As Object\n",
        // The model Y axis, drawn as a construction line after the profile.
        "    AddLine 0.002, 0.004, 0.002, 0, False\n    Set Axes(0) = AxisLine(0, 0, 0, 0.01, True)\n",
        // On the Right plane, history (u, v) is sketch (-v, u).
        "    Set Axes(1) = AxisLine(0, 0, 0, 0.01, True)\n",
        "    Set Axes(2) = AxisLine(0, 0, 0, 0.004, True)\n",
        "    Set Made(1) = Revolve(Made(0), Axes(0), Title, 0, 360, False, False)\n",
        "    Set Made(3) = Revolve(Made(2), Axes(1), Title, 0, 360, False, True)\n",
        "    Set Made(5) = Revolve(Made(4), Axes(2), Title, 6, 90, True, False)\n",
    ] {
        assert!(script.contains(line), "{line}\n{script}");
    }
    assert!(!script.contains("AddLine 0, 0, 0, 0.004"), "{script}");

    // A sketch line two revolves share is one axis.
    let mut rows = revolve_rows();
    let mut again = rows[5].clone();
    again["id"] = json!(7);
    again["name"] = json!("Groove again");
    rows.push(again);
    let script = generated(&rows).unwrap();
    assert_eq!(
        script.matches("AxisLine(0, 0, 0, 0.004").count(),
        1,
        "{script}"
    );
    assert!(script.contains("Set Made(6) = Revolve(Made(4), Axes(2), Title, 6, 90, True, False)\n"));

    // Macros without revolves keep their text.
    for rows in [slot_rows(), plane_rows()] {
        let script = generated(&rows).unwrap();
        assert!(
            !script.contains("Axes") && !script.contains("Revolve"),
            "{script}"
        );
    }
}

#[test]
fn revolves_beyond_full_and_symmetric_turns_are_refused_by_name() {
    let base = revolve_rows();
    let with = |index: usize, key: &str, value: Value| {
        let mut rows = base.clone();
        rows[index][key] = value;
        generated(&rows).unwrap_err()
    };
    let line =
        |origin: [f64; 3], dir: [f64; 3]| json!({"type": "line", "origin": origin, "dir": dir});
    for (error, expected) in [
        (
            with(1, "angle", json!("180 deg")),
            "one-sided revolves of less than a full turn",
        ),
        (
            with(1, "angle", json!("-360 deg")),
            "one-sided revolves of less than a full turn",
        ),
        (with(1, "angle", json!("-(Angle1)")), "set by a parameter"),
        (
            with(5, "angle", json!("-90 deg")),
            "without a positive angle",
        ),
        (with(5, "angle", json!("400 deg")), "beyond a full turn"),
        (
            with(1, "profiles", json!({"type": "curves", "ids": ["c1"]})),
            "revolves of selected sketch regions",
        ),
        (with(1, "curves", json!(["c1"])), "open sketch curves"),
        (with(1, "_face_side", json!(true)), "revolves of a face"),
        (with(1, "convention", json!("axis")), "angle conventions"),
        (
            with(1, "operation", json!("cut")),
            "cut revolves before a solid",
        ),
        (with(3, "operation", json!("new_body")), "second body"),
        (
            with(3, "operation", json!("intersect")),
            "intersecting revolves",
        ),
        (
            with(1, "axis", line([0.0, 0.0, 1.0], [0.0, 1.0, 0.0])),
            "off their sketch plane",
        ),
        (
            with(1, "axis", line([0.0, 0.0, 0.0], [0.0, 0.0, 1.0])),
            "off their sketch plane",
        ),
        (
            with(1, "axis", line([4.0, 0.0, 0.0], [0.0, 1.0, 0.0])),
            "profile crosses the axis",
        ),
        (
            with(5, "axis", json!({"type": "sketch_line", "curve": "c9"})),
            "not a line of their sketch",
        ),
        (
            with(1, "axis", json!({"type": "edge"})),
            "these revolve axes",
        ),
        (
            with(1, "type", json!("surface_revolve")),
            "surface_revolve features",
        ),
    ] {
        assert!(error.contains(expected), "{expected}: {error}");
        assert!(error.contains("not supported yet"), "{error}");
    }
}

#[test]
fn full_and_symmetric_cadir_revolves_reach_the_macro() {
    for (extent, call) in [
        (
            json!({"kind": "one_sided", "termination": {"kind": "angle", "angle": std::f64::consts::TAU}}),
            "Revolve(Made(0), Axes(0), Title, 0, 360, False, False)\n",
        ),
        (
            json!({"kind": "symmetric", "termination": {"kind": "angle", "angle": std::f64::consts::FRAC_PI_2}}),
            "Revolve(Made(0), Axes(0), Title, 6, 90, False, False)\n",
        ),
    ] {
        let mut wire = dutchman_core::ir_wire::to_value(&pad().ir).unwrap();
        wire["model"]["features"][1]["definition"] = json!({"kind": "operation", "value": {"kind": "revolve", "value": {"op": "new_body", "construction": {"kind": "resolved", "value": {
            "profile": {"kind": "sketch", "value": "synthetic:test:sketch#1"},
            "axis": {"origin": {"x": 0.0, "y": 0.0, "z": 0.0}, "direction": {"x": 0.0, "y": 1.0, "z": 0.0}},
            "extent": extent}}}}});
        let (script, _) = written(&model(&wire)).unwrap();
        assert!(
            script.contains("    Set Axes(0) = AxisLine(0, 0, 0, 0.01, True)\n"),
            "{script}"
        );
        assert!(script.contains(call), "{script}");
    }
}

#[test]
fn cadir_sketches_on_xz_and_yz_reach_the_macro() {
    for (normal, u_axis, opened, circle) in [
        (
            json!({"x": 0.0, "y": 1.0, "z": 0.0}),
            json!({"x": 1.0, "y": 0.0, "z": 0.0}),
            "    OpenSketchOn 2\n",
            "    AddCircle 0.005, 0, 0.002, False\n",
        ),
        (
            json!({"x": 1.0, "y": 0.0, "z": 0.0}),
            json!({"x": 0.0, "y": 1.0, "z": 0.0}),
            "    OpenSketchOn 3\n",
            "    AddCircle 0, 0.005, 0.002, False\n",
        ),
    ] {
        let mut wire = dutchman_core::ir_wire::to_value(&pad().ir).unwrap();
        let frame = &mut wire["model"]["sketches"][0]["placement"]["frame"];
        frame["normal"] = normal;
        frame["u_axis"] = u_axis;
        let (script, _) = written(&model(&wire)).unwrap();
        assert!(script.contains(opened), "{script}");
        assert!(script.contains(circle), "{script}");
        assert!(
            script.contains("Set Made(1) = Extrude(Made(0), Title, 0.005, False, False)\n"),
            "{script}"
        );
    }
}

#[test]
fn hostile_names_are_data_only() {
    let mut rows = slot_rows();
    let hostile = "x\"\r\nMsgBox \"owned\"\n' é ✓ 𝄞 \u{0} end";
    rows[0]["name"] = json!(hostile);
    let long = "A".repeat(5000);
    rows[1]["name"] = json!(long);
    let script = generated(&rows).unwrap();
    assert!(script.lines().all(|line| line.len() < 300));
    assert!(!script
        .lines()
        .any(|line| line.trim_start().starts_with("MsgBox \"owned")));
    assert!(script.contains("    Title = \"x\"\"\" & ChrW(13) & \"\" & ChrW(10) & \"MsgBox \"\"owned\"\"\" & ChrW(10) & \"' \" & ChrW(233) & \" \" & ChrW(10003) & \" \" & ChrW(55348) & \"\" & ChrW(56606) & \" \" & ChrW(0) & \" end\"\n"));
    // Names never reach comments, where they would be the rest of the line.
    assert!(script
        .lines()
        .filter(|line| line.trim_start().starts_with('\''))
        .all(|line| !line.contains("owned") && !line.contains("AAAA")));
    assert_eq!(script.matches("    Title = Title & \"").count(), 5000 / 32);
}

#[test]
fn sizes_resolve_parameters_and_units_in_meters() {
    let parameters = BTreeMap::from([
        ("width".to_owned(), "2 in".to_owned()),
        ("half".to_owned(), "width / 2".to_owned()),
        ("loop".to_owned(), "loop".to_owned()),
    ]);
    let mm = |value: &str| generate::quantity(value, &parameters, 0);
    assert_eq!(mm("5 mm").unwrap(), 5.0);
    assert_eq!(mm("1.5 cm").unwrap(), 15.0);
    assert_eq!(mm("0.25 m").unwrap(), 250.0);
    assert_eq!(mm("width").unwrap(), 50.8);
    assert_eq!(mm("-(width)").unwrap(), -50.8);
    assert_eq!(mm("half").unwrap(), 25.4);
    assert!(mm("loop").unwrap_err().contains("not supported yet"));
    assert!(mm("1 mm / 0 mm").unwrap_err().contains("divides by zero"));
    assert!(mm("1 ft").unwrap_err().contains("not supported yet"));
    assert_eq!(generate::meters(5.0).unwrap(), "0.005");
    assert_eq!(generate::meters(-0.0).unwrap(), "0");
    assert_eq!(generate::meters(-2.5).unwrap(), "-0.0025");
    assert_eq!(generate::meters(1234.5678).unwrap(), "1.2345678");
    assert!(generate::meters(f64::NAN).is_err());
    assert!(generate::meters(1e30).is_err());
}

#[test]
fn long_sketches_are_split_across_procedures_and_suppressed_rows_are_left_out() {
    let positions: Vec<[f64; 2]> = (0..=450).map(|i| [f64::from(i), 0.0]).collect();
    let curves: Vec<Value> = (1..450)
        .map(|i| json!({"type": "line", "id": format!("c{i}"), "a": i, "b": i + 1, "construction": false}))
        .collect();
    let mut rows = vec![
        sketch_row(1, "Long", Value::Array(curves), points(&positions)),
        sketch_row(2, "Hidden", json!([]), points(&[[0.0, 0.0]])),
    ];
    rows[1]["suppressed"] = json!(true);
    let (script, notes) = generate::macro_text(&rows, &BTreeMap::new()).unwrap();
    assert_eq!(script.matches("AddLine ").count(), 449);
    for chunk in 1..=3 {
        assert!(script.contains(&format!("\n    Feature1Part{chunk}\n")));
        assert!(script.contains(&format!("\nPrivate Sub Feature1Part{chunk}()\n")));
    }
    assert!(!script.contains("Feature1Part4"));
    assert!(!script.contains("Feature2"));
    assert_eq!(notes.len(), 1);
    assert!(notes[0].1.contains("suppressed"));
}

#[test]
fn blind_cuts_keep_extent_guards_and_require_a_solid() {
    let base = pocket_rows();
    for extent in [
        json!({"distance": "0 mm"}),
        json!({"distance": "-1 mm"}),
        json!({"distance": "1 mm", "taper": "1 deg"}),
        json!({"distance": "1 mm", "start_offset": "1 mm"}),
        json!({"distance": "1 mm", "to": {"type": "face"}}),
    ] {
        let mut rows = base.clone();
        rows[4]["extent"] = extent;
        assert!(generated(&rows).unwrap_err().contains("not supported yet"));
    }
    let mut rows = base.clone();
    rows[4]["sketch"] = json!(999);
    assert!(generated(&rows).unwrap_err().contains("sketch is not in"));
    let mut rows = base.clone();
    rows[4]["profiles"] = json!({"type": "curves", "ids": ["c1"]});
    assert!(generated(&rows)
        .unwrap_err()
        .contains("selected sketch regions"));
    let mut rows = slot_rows();
    rows[1]["suppressed"] = json!(true);
    rows[2]["operation"] = json!("cut");
    assert!(generated(&rows).unwrap_err().contains("before a solid"));
}

#[test]
fn other_extrusion_ends_call_their_own_helpers() {
    let script = generated(&extent_rows()).unwrap();
    for call in [
        "Set Made(1) = ExtrudeEnds(Made(0), Title, 6, 0.01, -1, 0, False, False)\n",
        "Set Made(3) = ExtrudeEnds(Made(2), Title, 0, 0.008, 0, 0.007, False, True)\n",
        "Set Made(5) = CutEnds(Made(4), Title, 1, 0, 1, 0, False)\n",
        "Set Made(7) = CutEnds(Made(6), Title, 1, 0, -1, 0, True)\n",
        "Set Made(9) = CutEnds(Made(8), Title, 1, 0, 0, 0.002, False)\n",
    ] {
        assert!(script.contains(call), "{call}");
    }
    // Helpers a macro does not call are left out.
    assert!(!script.contains("Private Function Cut("));
    let slot = generated(&slot_rows()).unwrap();
    assert!(!slot.contains("Ends(") && !slot.contains("Cut("));
    let pockets = generated(&pocket_rows()).unwrap();
    assert!(pockets.contains("Private Function Cut(") && !pockets.contains("Ends("));
}

#[test]
fn extrusion_ends_without_a_safe_placement_are_refused_by_name() {
    let base = extent_rows();
    let with = |index: usize, extent: Value| {
        let mut rows = base.clone();
        rows[index]["extent"] = extent;
        generated(&rows).unwrap_err()
    };
    for (error, expected) in [
        (
            with(
                1,
                json!({"direction": "symmetric", "convention": "half", "distance": "10 mm"}),
            ),
            "not measured by their total distance",
        ),
        (
            with(
                1,
                json!({"direction": "positive", "convention": "total_distance", "distance": "10 mm"}),
            ),
            "these extrusion extents",
        ),
        (
            with(
                3,
                json!({"direction": "symmetric", "convention": "total_distance", "distance": "8 mm", "distance2": "7 mm"}),
            ),
            "symmetric extrusions with a second distance",
        ),
        (
            with(
                3,
                json!({"direction": "negative", "distance": "8 mm", "distance2": "7 mm"}),
            ),
            "first side runs against the sketch normal",
        ),
        (
            with(
                3,
                json!({"direction": "positive", "distance": "8 mm", "distance2": "0 mm"}),
            ),
            "without a positive second depth",
        ),
        (
            with(
                3,
                json!({"direction": "positive", "distance": "0 mm", "through_all": true}),
            ),
            "through-all boss extrusions",
        ),
        (
            with(
                1,
                json!({"direction": "symmetric", "convention": "total_distance", "distance": "0 mm"}),
            ),
            "without a positive depth",
        ),
        (
            with(
                9,
                json!({"direction": "negative", "distance": "0 mm", "through_all": true, "distance2": "2 mm"}),
            ),
            "first side runs against the sketch normal",
        ),
        (
            with(1, json!({"direction": "sideways", "distance": "10 mm"})),
            "sideways extrusion directions",
        ),
    ] {
        assert!(error.contains(expected), "{error}");
        assert!(error.contains("not supported yet"), "{error}");
    }
    let mut rows = base.clone();
    rows[1]["operation"] = json!("cut");
    assert!(generated(&rows).unwrap_err().contains("before a solid"));
}

#[test]
fn symmetric_and_two_sided_cadir_extrusions_reach_the_macro() {
    for (extent, call) in [
        (
            json!({"kind": "symmetric", "side": {"termination": {"kind": "blind", "length": 4.0}}}),
            // CADIR's symmetric length is the total distance, as the mid plane end takes it.
            "Set Made(1) = ExtrudeEnds(Made(0), Title, 6, 0.004, -1, 0, False, False)\n",
        ),
        (
            json!({"kind": "two_sided",
                "first": {"termination": {"kind": "blind", "length": 4.0}},
                "second": {"termination": {"kind": "blind", "length": 6.0}}}),
            "Set Made(1) = ExtrudeEnds(Made(0), Title, 0, 0.004, 0, 0.006, False, False)\n",
        ),
    ] {
        let (script, _) = written(&pad_with(extent)).unwrap();
        assert!(script.contains(call), "{script}");
    }
}
