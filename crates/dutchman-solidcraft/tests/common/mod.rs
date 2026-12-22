//! Design-layer input for tests: a model whose history is stated as CADIR `design` rows (the only
//! place a document keeps history now), built from small row builders.
//!
//! Shared by the integration tests (`mod common;`) and the unit tests (`src/testing.rs`).
#![allow(dead_code, clippy::unwrap_used, clippy::indexing_slicing)]

pub mod legacy;

use dutchman_core::Model;
use serde_json::{json, Value};

pub const SCOPE: &str = "synthetic:design:product-definition#1";
pub const TIMELINE: &str = "synthetic:design:container#1";

pub fn feature_id(n: u32) -> String {
    format!("synthetic:design:feature#{n}")
}

pub fn sketch_id(n: u32) -> String {
    format!("synthetic:design:sketch#{n}")
}

pub fn parameter_id(n: u32) -> String {
    format!("synthetic:design:parameter#{n}")
}

pub fn xyz(v: [f64; 3]) -> Value {
    json!({"x": v[0], "y": v[1], "z": v[2]})
}

pub fn lit(value: Value) -> Value {
    json!({"kind": "literal", "value": value})
}

/// A feature row whose operation is `operation`.
pub fn feature(n: u32, name: &str, operation: Value) -> Value {
    json!({"id": feature_id(n), "name": name, "definition": {"operation": operation}})
}

/// A feature of a kind the design states only by name.
pub fn native(n: u32, name: &str, kind: &str) -> Value {
    feature(n, name, native_operation(kind))
}

/// A native operation: the source's own kind, spelled `codec:name`.
pub fn native_operation(kind: &str) -> Value {
    let kind = if kind.contains(':') {
        kind.to_owned()
    } else {
        format!("test:{kind}")
    };
    json!({"kind": "native", "value": {"kind": kind, "native_options": {}, "source_settings": {}}})
}

/// A datum plane at `origin` facing `normal`, with its first axis along `x`.
pub fn datum_plane(n: u32, name: &str, origin: [f64; 3], normal: [f64; 3], x: [f64; 3]) -> Value {
    feature(
        n,
        name,
        json!({"kind": "datum", "value": {
            "element": {"kind": "plane", "value": {"inputs": [], "after": [], "resolved_in": {},
                "resolved": {"origin": xyz(origin), "normal": xyz(normal), "x_axis": xyz(x)}}},
            "native_options": {}, "source_settings": {}}}),
    )
}

/// The XY datum plane.
pub fn datum(n: u32, name: &str) -> Value {
    datum_plane(n, name, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0])
}

/// A planar sketch owned by `owner`, on the plane through `origin` facing `normal`.
pub fn sketch_on(
    n: u32,
    owner: u32,
    name: &str,
    origin: [f64; 3],
    normal: [f64; 3],
    x: [f64; 3],
) -> Value {
    let y = [
        normal[1] * x[2] - normal[2] * x[1],
        normal[2] * x[0] - normal[0] * x[2],
        normal[0] * x[1] - normal[1] * x[0],
    ];
    json!({"id": sketch_id(n), "owner": feature_id(owner), "name": name,
        "plane": {"kind": "placed", "inputs": [], "after": [], "resolved_in": {},
            "resolved": {"origin": xyz(origin), "x_axis": xyz(x), "y_axis": xyz(y), "z_axis": xyz(normal)}},
        "solve": {"status": "current"}, "loops": [], "native_options": {}, "source_settings": {}})
}

/// A sketch entity: a free line, circle or the like.
pub fn entity(sketch: u32, key: u32, curve: Value) -> Value {
    json!({"id": format!("synthetic:design:sketch-entity#{sketch}.{key}"), "sketch": sketch_id(sketch),
        "construction": false,
        "definition": {"kind": "free", "value": curve},
        "roles": [], "native_options": {}, "source_settings": {}})
}

pub fn line(sketch: u32, key: u32, a: [f64; 2], b: [f64; 2]) -> Value {
    entity(
        sketch,
        key,
        json!({"kind": "line", "value": {"start": {"u": a[0], "v": a[1]}, "end": {"u": b[0], "v": b[1]}}}),
    )
}

/// A square sketch of side `side` on the XY plane, owned by feature `owner`.
pub fn square_sketch(n: u32, owner: u32, side: f64) -> (Value, Vec<Value>) {
    let corners = [[0.0, 0.0], [side, 0.0], [side, side], [0.0, side]];
    let entities = (0..4)
        .map(|k| line(n, k as u32 + 1, corners[k], corners[(k + 1) % 4]))
        .collect();
    (
        sketch_on(n, owner, "Base", [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        entities,
    )
}

pub fn whole_sketch(n: u32) -> Value {
    json!({"at": {"kind": "input"},
        "picks": {"kind": "named", "value": [{"target": {"kind": "sketch", "value": sketch_id(n)}}]}})
}

pub fn new_body() -> Value {
    json!({"kind": "new_body"})
}

pub fn cut() -> Value {
    json!({"kind": "apply", "op": {"kind": "cut"}})
}

/// A blind span of `length` along the direction.
pub fn blind(length: f64) -> Value {
    json!({"kind": "between", "start": {"kind": "at_origin"},
        "end": {"kind": "amount", "value": lit(json!(length))}})
}

pub fn extrude(sketch: u32, span: Option<Value>, boolean: Value) -> Value {
    let mut value = json!({"profile": whole_sketch(sketch), "direction": {"kind": "profile_normal"},
        "origin": {"kind": "profile_plane"},
        "output": {"body": {"kind": "solid"}, "boolean": boolean},
        "native_options": {}, "source_settings": {}});
    if let Some(span) = span {
        value["span"] = span;
    }
    json!({"kind": "extrude", "value": value})
}

/// One design parameter as the source states it: its text, and the value it evaluated to
/// (`length`: millimeters, `angle`: radians, `real`: a plain number). `owner` is the feature that
/// owns it, none for a user parameter.
pub fn parameter(
    key: u32,
    name: &str,
    expression: &str,
    kind: &str,
    value: Option<f64>,
    owner: Option<u32>,
) -> Value {
    let (quantity, unit) = match kind {
        "length" => (
            json!({"length": 1, "mass": 0, "angle": 0, "time": 0}),
            json!([{"symbol": "mm", "power": 1}]),
        ),
        "angle" => (
            json!({"length": 0, "mass": 0, "angle": 1, "time": 0}),
            json!([{"symbol": "rad", "power": 1}]),
        ),
        _ => (
            json!({"length": 0, "mass": 0, "angle": 0, "time": 0}),
            json!([]),
        ),
    };
    let mut row = json!({"id": parameter_id(key), "scope": SCOPE, "position": key,
        "name": name, "kind": {"kind": "quantity", "value": quantity}, "unit": unit,
        "definition": {"kind": "expression", "value": {"kind": "source", "value": {"dialect": {"kind": "fusion"},
            "tokens": [{"kind": "text", "value": expression}], "unplaced": []}}},
        "native_options": {}, "source_settings": {}});
    if let Some(value) = value {
        row["value"] = json!({"kind": "number", "value": value});
    }
    if let Some(owner) = owner {
        row["owner"] = json!({"kind": "feature", "value": feature_id(owner)});
    }
    row
}

/// `model` with its history stated as `features` in timeline order, the `sketches` they use
/// (each with its entities) and `parameters`.
pub fn with_design(
    model: Model,
    features: Vec<Value>,
    sketches: Vec<(Value, Vec<Value>)>,
    parameters: Vec<Value>,
) -> Model {
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    let members: Vec<Value> = features
        .iter()
        .map(|f| json!({"kind": "feature", "value": f["id"]}))
        .collect();
    let design = &mut wire["design"];
    design["scopes"] = json!([{"definition": SCOPE, "roots": [TIMELINE], "active_arrangements": [],
        "occurrences": {}, "current": [], "unproduced": []}]);
    design["containers"] = json!([{"kind": "ordered", "value": {"id": TIMELINE, "kind": "timeline",
        "members": members, "folders": [], "rollback": {"kind": "end"}}}]);
    design["features"] = Value::Array(features);
    design["parameters"] = Value::Array(parameters);
    design["sketches"] = Value::Array(sketches.iter().map(|(s, _)| s.clone()).collect());
    design["sketch_entities"] = Value::Array(
        sketches
            .into_iter()
            .flat_map(|(_, entities)| entities)
            .collect(),
    );
    let ir = dutchman_core::ir_wire::from_str(&wire.to_string()).unwrap();
    Model { ir, ..model }
}

/// Complete a deliberately partial design fixture with empty arenas from the pinned IR.
pub fn design_fixture(mut wire: Value) -> cadmpeg_ir::CadIr {
    let example = serde_json::to_value(cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
    for (key, value) in example["design"].as_object().unwrap() {
        if wire["design"].get(key).is_none() {
            wire["design"][key] = if value.is_array() {
                json!([])
            } else if value.is_object() {
                json!({})
            } else {
                value.clone()
            };
        }
    }
    dutchman_core::ir_wire::from_value(wire).unwrap()
}
