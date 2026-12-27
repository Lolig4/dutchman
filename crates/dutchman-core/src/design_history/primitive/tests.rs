use super::*;

fn empty_plan() -> super::super::Plan {
    super::super::Plan::new(&json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]}))
    .unwrap()
}

fn project(value: &Value, binder: &Binder<'_>) -> Result<(Value, Vec<String>), String> {
    super::project(value, "consumer", &empty_plan(), binder)
}

fn piece(
    value: &Value,
    sketch: &str,
    name: &str,
    binder: &Binder<'_>,
) -> Result<Option<Piece>, String> {
    super::piece(value, "consumer", &empty_plan(), sketch, name, binder)
}

#[test]
fn missing_shape_is_refused() {
    let design = json!({});
    let binder = Binder::new(&design);
    assert!(project(&json!({}), &binder).is_err());
}
#[test]
fn sphere_diameter_becomes_radius() {
    let design = json!({});
    let binder = Binder::new(&design);
    let row = project(&json!({"shape":{"kind":"sphere","value":{"radius":{"kind":"diameter","value":{"kind":"literal","value":12}}}},"output":{"boolean":{"kind":"new_body"}},"native_options":{},"source_settings":{}}), &binder).unwrap().0;
    assert_eq!(row.pointer("/value/radius"), Some(&json!(6.0)));
}
#[test]
fn placed_shapes_preserve_dimensions() {
    let design = json!({});
    let binder = Binder::new(&design);
    let n = |v| json!({"kind":"literal","value":v});
    let r = |v| json!({"kind":"radius","value":n(v)});
    for (shape, expected) in [
        (
            json!({"kind":"box","value":{"size":[n(2),n(3),n(4)]}}),
            "block",
        ),
        (
            json!({"kind":"cylinder","value":{"radius":r(2),"height":n(4),"angle":n(7)}}),
            "primitive",
        ),
        (
            json!({"kind":"cone","value":{"radii":[r(2),r(1)],"height":n(4),"angle":n(7)}}),
            "primitive",
        ),
        (
            json!({"kind":"torus","value":{"radii":[r(5),r(1)]}}),
            "torus",
        ),
    ] {
        let row = project(&json!({"shape":shape,"output":{"boolean":{"kind":"new_body"}},"native_options":{},"source_settings":{}}), &binder).unwrap().0;
        assert_eq!(kind(&row), Some(expected));
    }
}
#[test]
fn incomplete_and_unknown_shapes_are_refused() {
    let design = json!({});
    let binder = Binder::new(&design);
    for shape in [
        json!({"kind":"sphere","value":{"longitude":{"kind":"literal","value":1}}}),
        json!({"kind":"ellipsoid","value":{}}),
    ] {
        assert!(project(&json!({"shape":shape,"output":{"boolean":{"kind":"new_body"}},"native_options":{},"source_settings":{}}), &binder).is_err());
    }
}

fn degrees(angle: f64) -> Value {
    json!({"kind": "literal", "value": angle.to_radians()})
}

fn millimeters(length: f64) -> Value {
    json!({"kind": "radius", "value": {"kind": "literal", "value": length}})
}

fn sphere(latitudes: Option<[f64; 2]>, longitude: Option<f64>) -> Value {
    bounded(
        json!({"kind": "sphere", "value": {"radius": millimeters(10.0)}}),
        latitudes,
        longitude,
    )
}

fn torus(latitudes: Option<[f64; 2]>, longitude: Option<f64>) -> Value {
    bounded(
        json!({"kind": "torus", "value": {"radii": [millimeters(10.0), millimeters(2.0)]}}),
        latitudes,
        longitude,
    )
}

fn bounded(mut shape: Value, latitudes: Option<[f64; 2]>, longitude: Option<f64>) -> Value {
    if let Some(latitudes) = latitudes {
        shape["value"]["latitudes"] = json!(latitudes.map(degrees));
    }
    if let Some(longitude) = longitude {
        shape["value"]["longitude"] = degrees(longitude);
    }
    json!({"shape": shape, "output": {"boolean": {"kind": "new_body"}},
        "native_options": {}, "source_settings": {}})
}

fn piece_of(value: &Value) -> Result<Option<Piece>, String> {
    let design = json!({});
    piece(value, "ball/profile", "Ball profile", &Binder::new(&design))
}

/// The volume the section encloses when it turns: the angle times the integral of u over the
/// section, which is that of u²/2 dv around its edges. Each edge must start where the last
/// one ended.
fn volume(piece: &Piece) -> f64 {
    let uv = |p: &Value| [p["u"].as_f64().unwrap(), p["v"].as_f64().unwrap()];
    let mut points: Vec<[f64; 2]> = Vec::new();
    for entity in &piece.entities {
        let geometry = &entity["geometry"];
        let edge: Vec<[f64; 2]> = if geometry["kind"] == "line" {
            vec![uv(&geometry["start"]), uv(&geometry["end"])]
        } else {
            let [u, v] = uv(&geometry["center"]);
            let radius = geometry["radius"].as_f64().unwrap();
            let start = geometry["start_angle"].as_f64().unwrap_or(0.0);
            let end = geometry["end_angle"].as_f64().unwrap_or(TAU);
            (0..=4000)
                .map(|i| start + (end - start) * f64::from(i) / 4000.0)
                .map(|angle| [u + radius * angle.cos(), v + radius * angle.sin()])
                .collect()
        };
        if let Some(last) = points.last() {
            assert!((last[0] - edge[0][0]).hypot(last[1] - edge[0][1]) < 1e-9);
        }
        points.extend(edge);
    }
    let (first, last) = (points[0], points[points.len() - 1]);
    assert!((last[0] - first[0]).hypot(last[1] - first[1]) < 1e-9);
    let moment: f64 = points
        .windows(2)
        .map(|w| {
            (w[0][0].powi(2) + w[0][0] * w[1][0] + w[1][0].powi(2)) / 6.0 * (w[1][1] - w[0][1])
        })
        .sum();
    let angle = piece
        .revolve
        .pointer("/value/construction/value/extent/termination/angle")
        .and_then(Value::as_f64)
        .unwrap();
    moment * angle
}

#[test]
fn pieces_of_a_sphere_or_torus_become_a_revolved_section() {
    // Flat ends across the axis: the third is 5√3 mm tall on a 10 mm disk. The torus pieces
    // are sectors of the tube, whose centroid lies 4r/3π out from its center (Pappus).
    let tall = 75.0_f64.sqrt();
    let quarter_tube = PI * (10.0 + 8.0 / (3.0 * PI));
    for (value, edges, expected) in [
        (sphere(Some([0.0, 90.0]), None), 3, 2_094.395_102),
        (sphere(None, Some(90.0)), 2, 1_047.197_551),
        (
            sphere(Some([0.0, 60.0]), Some(360.0)),
            4,
            PI * (100.0 * tall - tall.powi(3) / 3.0),
        ),
        (
            sphere(Some([-90.0, 0.0]), Some(180.0)),
            3,
            2_094.395_102 / 2.0,
        ),
        (torus(None, Some(90.0)), 1, 20.0 * PI * PI),
        (torus(Some([0.0, 90.0]), Some(180.0)), 3, PI * quarter_tube),
        (torus(Some([-180.0, 180.0]), Some(270.0)), 1, 60.0 * PI * PI),
    ] {
        let piece = piece_of(&value).unwrap().unwrap();
        assert_eq!(piece.entities.len(), edges, "{value}");
        assert_eq!(
            piece.sketch["profiles"][0].as_array().unwrap().len(),
            edges,
            "{value}"
        );
        let got = volume(&piece);
        assert!(
            (got - expected).abs() < 1e-2,
            "{got} vs {expected}: {value}"
        );
        assert_eq!(piece.revolve["value"]["op"], "new_body");
    }
}

#[test]
fn a_piece_stands_in_its_placement() {
    let mut value = sphere(Some([0.0, 90.0]), Some(90.0));
    let axis = |x: f64, y: f64, z: f64| json!({"x": x, "y": y, "z": z});
    value["placement"] = json!({"resolved_in": {}, "resolved": {"origin": axis(1.0, 2.0, 3.0),
        "x_axis": axis(0.0, 1.0, 0.0), "y_axis": axis(0.0, 0.0, 1.0),
        "z_axis": axis(1.0, 0.0, 0.0)}});
    value["output"] = json!({"boolean": {"kind": "apply", "op": {"kind": "cut"}}});
    let piece = piece_of(&value).unwrap().unwrap();
    assert_eq!(
        piece.sketch["placement"]["frame"],
        json!({"origin": axis(1.0, 2.0, 3.0), "normal": axis(0.0, 0.0, -1.0),
            "u_axis": axis(0.0, 1.0, 0.0)})
    );
    assert_eq!(
        piece.revolve["value"]["construction"]["value"]["axis"],
        json!({"origin": axis(1.0, 2.0, 3.0), "direction": axis(1.0, 0.0, 0.0)})
    );
    assert_eq!(piece.revolve["value"]["op"], "cut");
}

#[test]
fn whole_shapes_that_state_their_bounds_stay_primitives() {
    let design = json!({});
    let binder = Binder::new(&design);
    for (value, expected) in [
        (sphere(Some([-90.0, 90.0]), Some(360.0)), "sphere"),
        (torus(Some([-180.0, 180.0]), Some(360.0)), "torus"),
        (torus(None, Some(360.0)), "torus"),
    ] {
        assert!(piece_of(&value).unwrap().is_none());
        assert_eq!(kind(&project(&value, &binder).unwrap().0), Some(expected));
    }
}

#[test]
fn bounds_that_make_no_solid_are_refused() {
    let mut unread = sphere(Some([0.0, 90.0]), None);
    unread["shape"]["value"]["latitudes"][1] = Value::Null;
    let mut spindle = torus(None, Some(90.0));
    spindle["shape"]["value"]["radii"][1] = millimeters(11.0);
    let mut unknown = sphere(None, Some(90.0));
    unknown["skew"] = json!(1);
    assert!(piece_of(&unknown).is_err());
    for (value, reason) in [
        (sphere(Some([30.0, 30.0]), None), "enclose no solid"),
        (sphere(Some([60.0, 30.0]), None), "enclose no solid"),
        (sphere(Some([0.0, 100.0]), None), "pass the poles"),
        (sphere(None, Some(0.0)), "makes no solid"),
        (sphere(None, Some(-90.0)), "makes no solid"),
        (sphere(None, Some(400.0)), "makes no solid"),
        (torus(Some([90.0, 90.0]), None), "enclose no solid"),
        (torus(Some([-200.0, 200.0]), None), "pass a full turn"),
        (torus(None, Some(0.0)), "makes no solid"),
        (unread, "not resolved"),
        (spindle, "crosses its own axis"),
    ] {
        let got = piece_of(&value).err().unwrap();
        assert!(got.contains(reason), "{got}: {value}");
    }
}

#[test]
fn the_section_and_the_turn_name_their_own_parameters() {
    let parameter = |id: &str, name: &str, length: u8, angle: u8, value: f64| {
        json!({"id": id, "name": name, "kind": {"kind": "quantity",
                "value": {"length": length, "mass": 0, "angle": angle, "time": 0}},
            "value": {"kind": "number", "value": value}})
    };
    let design = json!({"parameters": [
        parameter("p1", "Radius", 1, 0, 10.0),
        parameter("p2", "Angle3", 0, 1, FRAC_PI_2),
    ]});
    let binder = Binder::new(&design);
    let mut value = sphere(None, None);
    value["shape"]["value"]["radius"]["value"] = json!({"kind": "parameter", "value": "p1"});
    value["shape"]["value"]["longitude"] = json!({"kind": "parameter", "value": "p2"});
    let piece = piece(&value, "ball/profile", "Ball profile", &binder)
        .unwrap()
        .unwrap();
    assert_eq!(piece.bound, ["Radius"]);
    assert_eq!(binder.take(), ["Angle3"]);
}

#[test]
fn primitives_and_partial_primitive_revolves_share_the_input_target_proof() {
    let mut plan = empty_plan();
    plan.input_topologies = vec![json!({"input_of":"consumer","bodies":["a"]})];
    let design = json!({});
    let binder = Binder::new(&design);
    for partial in [false, true] {
        let mut value = sphere(None, partial.then_some(90.0));
        value["output"] = json!({"boolean":{"kind":"apply","op":{"kind":"cut"},
            "targets":{"kind":"selected","at":{"kind":"input"},"picks":{"kind":"unread"}}}});
        if partial {
            let piece = super::piece(
                &value,
                "consumer",
                &plan,
                "ball/profile",
                "Ball profile",
                &binder,
            )
            .unwrap()
            .unwrap();
            assert_eq!(piece.revolve["value"]["op"], "cut");
        } else {
            let (row, _) = super::project(&value, "consumer", &plan, &binder).unwrap();
            assert_eq!(row["value"]["op"], "cut");
        }
        let mut multiple = empty_plan();
        multiple.input_topologies = vec![json!({"input_of":"consumer","bodies":["a","b"]})];
        if partial {
            assert!(super::piece(
                &value,
                "consumer",
                &multiple,
                "ball/profile",
                "Ball profile",
                &binder
            )
            .is_err());
        } else {
            assert!(super::project(&value, "consumer", &multiple, &binder).is_err());
        }
    }
}
