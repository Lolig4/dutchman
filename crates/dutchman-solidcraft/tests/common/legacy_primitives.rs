//! State synthetic primitive fixtures using cadmpeg's typed design operands.
use serde_json::{json, Value};

use super::{lit, output};

/// A coil, which the design states as a helical sweep of a section given by size. The design
/// states positive lengths only, so travel against the axis turns the frame about its x axis,
/// which also turns the sense of the helix.
fn coil(value: &Value) -> Option<Value> {
    let construction = value.get("construction")?;
    let placement = construction.get("placement")?;
    let extent = construction.get("extent")?;
    let number = |key: &str| extent.get(key).and_then(Value::as_f64);
    let travel = [number("height"), number("pitch")];
    let down = travel.iter().flatten().any(|v| *v < 0.0);
    // Lengths that advance opposite ways are left unstated, as cadmpeg leaves them.
    let agree = !down || travel.iter().flatten().all(|v| *v < 0.0);
    let length = |key: &str| number(key).filter(|_| agree).map(|v| lit(json!(v.abs())));
    let turns = number("revolutions").map(|v| lit(json!(v)));
    let mut shape = match extent.get("kind")?.as_str()? {
        "spiral" => json!({"kind": "spiral", "value": {"law": {"kind": "pitch_turns",
            "pitch": lit(extent.get("radial_pitch")?.clone()), "turns": turns}}}),
        kind => {
            let (law, keys) = match kind {
                "revolutions_pitch" => ("pitch_turns", ["pitch", "revolutions"]),
                "revolutions_height" => ("height_turns", ["height", "revolutions"]),
                "height_pitch" => ("pitch_height", ["pitch", "height"]),
                _ => return None,
            };
            let mut data = json!({});
            for key in keys {
                if key == "revolutions" {
                    data["turns"] = turns.clone()?;
                } else if let Some(stated) = length(key) {
                    data[key] = stated;
                }
            }
            json!({"kind": "helix", "value": {"law": {"kind": law, "value": data}}})
        }
    };
    let taper = construction.get("taper")?.as_f64()?;
    if taper != 0.0 {
        shape["value"]["taper"] = json!({"kind": "angle", "value": lit(json!(taper))});
    }
    let section = construction.get("section")?;
    let section = match section.get("kind")?.as_str()? {
        "circular" => {
            let mut circle = json!({"diameter": lit(section.get("diameter")?.clone())});
            if let Some(inner) = section.get("inner_diameter") {
                circle["inner_diameter"] = lit(inner.clone());
            }
            json!({"kind": "circle", "value": circle})
        }
        "square" => json!({"kind": "square", "value": {"size": lit(section.get("size")?.clone())}}),
        triangle => json!({"kind": "triangle", "value": {"size": lit(section.get("size")?.clone()),
            "apex": if triangle == "internal_triangle" { "inward" } else { "outward" }}}),
    };
    let axis = placement.get("axis")?;
    let turned = |v: &Value| -> Option<Value> {
        let sign = if down { -1.0 } else { 1.0 };
        Some(
            json!({"x": sign * v.get("x")?.as_f64()?, "y": sign * v.get("y")?.as_f64()?,
            "z": sign * v.get("z")?.as_f64()?}),
        )
    };
    let z = turned(axis)?;
    let x = placement.get("radial")?;
    let c = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64);
    let y = json!({
        "x": c(&z, "y")? * c(x, "z")? - c(&z, "z")? * c(x, "y")?,
        "y": c(&z, "z")? * c(x, "x")? - c(&z, "x")? * c(x, "z")?,
        "z": c(&z, "x")? * c(x, "y")? - c(&z, "y")? * c(x, "x")?});
    let right = construction.get("clockwise")?.as_bool()? != down;
    let result = value.get("result")?;
    let boolean = match result.get("kind")?.as_str()? {
        "boolean" => {
            let mut targets = super::body::selection(result.get("targets")?, "body")?;
            // The fixture states input bodies, without claiming an earlier
            // feature generated them. Their identities resolve in that input.
            if let Some(picks) = targets["picks"]["value"].as_array_mut() {
                for pick in picks {
                    pick["target"] = json!({"kind":"native","value":{}});
                }
            }
            targets["kind"] = json!("selected");
            json!({"kind": "apply", "op": {"kind": result.get("operation")?}, "targets": targets})
        }
        _ => json!({"kind": "new_body"}),
    };
    Some(json!({"kind": "helical_sweep", "value": {
        "section": {"kind": "generated", "shape": section,
            "placement": construction.get("section_placement")?},
        "helix": {
            "placement": {"inputs": [], "after": [], "resolved_in": {}, "resolved": {
                "origin": placement.get("origin")?, "x_axis": x, "y_axis": y, "z_axis": z}},
            "start": {"kind": "radius", "radius": {"kind": "diameter",
                "value": lit(construction.get("diameter")?.clone())}},
            "shape": shape,
            "hand": lit(json!(if right { "right" } else { "left" }))},
        "output": {"body": {"kind": "solid"}, "boolean": boolean},
        "native_options": {}, "source_settings": {}}}))
}

pub(super) fn operation(kind: &str, value: &Value) -> Option<Value> {
    if kind == "coil" {
        return coil(value);
    }
    let radius = |v: &Value| json!({"kind": "radius", "value": lit(v.clone())});
    let (shape, frame) = match kind {
        "sphere" => (
            json!({"kind": "sphere", "value": {"radius": radius(value.get("radius")?)}}),
            centered_frame(value.get("center")?, &json!({"x": 0, "y": 0, "z": 1}))?,
        ),
        "torus" => (
            json!({"kind": "torus", "value": {"radii": [radius(value.get("major_radius")?), radius(value.get("minor_radius")?)]}}),
            centered_frame(value.get("center")?, value.get("axis")?)?,
        ),
        "block" => {
            let dimensions = value.get("dimensions")?.as_array()?;
            let sizes: Vec<_> = dimensions.iter().cloned().map(lit).collect();
            (
                json!({"kind": "box", "value": {"size": sizes}}),
                matrix_frame(value.get("placement")?)?,
            )
        }
        "primitive" => {
            let solid = value.get("solid")?;
            let shape = match solid.get("kind")?.as_str()? {
                "cylinder" => json!({"kind": "cylinder", "value": {
                    "radius": radius(solid.get("radius")?),
                    "height": lit(solid.get("height")?.clone()),
                    "angle": lit(solid.get("angle")?.clone())}}),
                "cone" => json!({"kind": "cone", "value": {
                    "radii": [radius(solid.get("radius1")?), radius(solid.get("radius2")?)],
                    "height": lit(solid.get("height")?.clone()),
                    "angle": lit(solid.get("angle")?.clone())}}),
                _ => return None,
            };
            (shape, matrix_frame(value.get("placement")?)?)
        }
        _ => return None,
    };
    Some(json!({"kind": "primitive", "value": {
        "shape": shape,
        "placement": {"inputs": [], "after": [], "resolved_in": {}, "resolved": frame},
        "output": output(&value["op"], Some(true))?,
        "native_options": {}, "source_settings": {}}}))
}

fn matrix_frame(matrix: &Value) -> Option<Value> {
    let column = |n| -> Option<Value> {
        Some(
            json!({"x": matrix.get(0)?.get(n)?, "y": matrix.get(1)?.get(n)?, "z": matrix.get(2)?.get(n)?}),
        )
    };
    Some(
        json!({"origin": column(3)?, "x_axis": column(0)?, "y_axis": column(1)?, "z_axis": column(2)?}),
    )
}

fn centered_frame(center: &Value, axis: &Value) -> Option<Value> {
    let z = [
        axis.get("x")?.as_f64()?,
        axis.get("y")?.as_f64()?,
        axis.get("z")?.as_f64()?,
    ];
    let norm = z[0].hypot(z[1]).hypot(z[2]);
    if !norm.is_finite() || norm == 0.0 {
        return None;
    }
    let z = z.map(|v| v / norm);
    // Choose a perpendicular x, then y = z cross x. These full primitives have no
    // angular seam operand, so this choice leaves their stated geometry unchanged.
    let x = if z[0].abs() < 0.9 {
        [0.0, z[2], -z[1]]
    } else {
        [-z[2], 0.0, z[0]]
    };
    let norm = x[0].hypot(x[1]).hypot(x[2]);
    let x = x.map(|v| v / norm);
    let y = [
        z[1] * x[2] - z[2] * x[1],
        z[2] * x[0] - z[0] * x[2],
        z[0] * x[1] - z[1] * x[0],
    ];
    let xyz = |v: [f64; 3]| json!({"x":v[0], "y":v[1], "z":v[2]});
    Some(json!({"origin": center, "x_axis": xyz(x), "y_axis": xyz(y), "z_axis": xyz(z)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitive_fixtures_use_the_current_typed_design_schema() {
        let matrix = json!([[1, 0, 0, 1], [0, 0, 1, 2], [0, -1, 0, 3]]);
        for (kind, value) in [
            (
                "sphere",
                json!({"center":{"x":5,"y":5,"z":5},"radius":5,"op":"new_body"}),
            ),
            (
                "torus",
                json!({"center":{"x":0,"y":0,"z":2},"axis":{"x":0,"y":0,"z":-1},"major_radius":10,"minor_radius":2,"op":"new_body"}),
            ),
            (
                "block",
                json!({"dimensions":[2,3,4],"placement":matrix,"op":"new_body"}),
            ),
            (
                "primitive",
                json!({"solid":{"kind":"cylinder","radius":2.5,"height":26,"angle":std::f64::consts::TAU},"placement":matrix,"op":"new_body"}),
            ),
            (
                "primitive",
                json!({"solid":{"kind":"cone","radius1":4,"radius2":1,"height":6,"angle":std::f64::consts::TAU},"placement":matrix,"op":"new_body"}),
            ),
        ] {
            let row = operation(kind, &value).unwrap();
            let typed: cadmpeg_ir::design::ops::swept::Primitive =
                serde_json::from_value(row["value"].clone()).unwrap();
            let wire = serde_json::to_value(&typed).unwrap();
            let restored: cadmpeg_ir::design::ops::swept::Primitive =
                serde_json::from_value(wire).unwrap();
            assert_eq!(restored, typed);
        }
    }
}
