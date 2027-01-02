//! Recorded surfaces that are stated by how they are made.

use serde_json::{json, Value};

/// Gives each surface of `topology` recorded as a construction the geometry that is: what the
/// source stored of it, or for a spline swept along a straight way the spline surface with the
/// spline's poles, and the same a whole sweep further.
pub fn solve_surfaces(topology: &mut Value) {
    let rows = |key: &str| {
        let rows = topology.get(key).and_then(Value::as_array);
        rows.into_iter().flatten()
    };
    let named = |key: &str, id: &str| {
        rows(key).find(|row| row.get("id").and_then(Value::as_str) == Some(id))
    };
    let solved: Vec<Option<Value>> = rows("surfaces")
        .map(|surface| {
            let geometry = surface.get("geometry")?;
            if geometry.get("kind")?.as_str()? != "procedural" {
                return None;
            }
            if let Some(stored) = geometry
                .pointer("/value/cache")
                .filter(|row| row.is_object())
            {
                return Some(json!({"kind": "solved", "value": stored}));
            }
            let made = geometry.pointer("/value/construction")?.as_str()?;
            let made = named("procedural_surfaces", made)?.get("definition")?;
            if made.get("kind")?.as_str()? != "extrusion" {
                return None;
            }
            let curve = named("curves", made.get("directrix")?.as_str()?)?;
            extruded(
                curve.pointer("/geometry/value")?,
                made.get("direction")?,
                made.get("parameter_interval")?,
            )
        })
        .collect();
    let surfaces = topology.get_mut("surfaces").and_then(Value::as_array_mut);
    for (surface, solved) in surfaces.into_iter().flatten().zip(solved) {
        if let (Some(solved), Some(surface)) = (solved, surface.as_object_mut()) {
            surface.insert("geometry".to_owned(), solved);
        }
    }
}

/// The spline surface that `curve` sweeps along `direction`. An `interval` of the negative
/// parameters is the curve run backwards. Where it is a part of the curve, the surface is the
/// larger one of all of it: a face is bounded by its edges.
fn extruded(curve: &Value, direction: &Value, interval: &Value) -> Option<Value> {
    let number = |row: &Value, key: &str| row.get(key)?.as_f64();
    let degree = curve.get("degree")?.as_u64()?;
    let listed = curve.get("knots")?.as_array()?.iter().map(Value::as_f64);
    let mut knots: Vec<f64> = listed.collect::<Option<_>>()?;
    let poles = curve.get("poles")?;
    let points = poles.get("points")?.as_array()?;
    let domain = [
        *knots.get(usize::try_from(degree).ok()?)?,
        *knots.get(points.len())?,
    ];
    let periodic = curve.get("periodic").and_then(Value::as_bool) == Some(true);
    let limits = [interval.get(0)?.as_f64()?, interval.get(1)?.as_f64()?];
    let over = |[from, to]: [f64; 2]| from <= limits[0] && limits[0] < limits[1] && limits[1] <= to;
    let forwards = over(domain);
    let backwards = !forwards && over([-domain[1], -domain[0]]);
    if periodic || !backwards && !forwards {
        return None;
    }
    let moved = |p: &Value| {
        let at = |key: &str| Some(number(p, key)? + number(direction, key)?);
        Some(json!({"x": at("x")?, "y": at("y")?, "z": at("z")?}))
    };
    let mut rows = points
        .iter()
        .map(|pole| {
            Some(match pole.get("point") {
                Some(p) => json!([pole, {"point": moved(p)?, "weight": pole.get("weight")?}]),
                None => json!([pole, moved(pole)?]),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    if backwards {
        rows.reverse();
        knots = knots.iter().rev().map(|knot| -knot).collect();
    }
    Some(json!({"kind": "solved", "value": {
        "kind": "nurbs",
        "u_degree": degree,
        "v_degree": 1,
        "u_knots": knots,
        "v_knots": [0.0, 0.0, 1.0, 1.0],
        "u_periodic": false,
        "v_periodic": false,
        "normal_reversed": false,
        "poles": {"kind": poles.get("kind")?, "rows": rows},
    }}))
}

#[cfg(test)]
mod tests {
    use super::solve_surfaces;
    use serde_json::json;

    #[test]
    fn a_spline_swept_along_a_straight_way_is_read_as_the_surface_it_makes() {
        let at = |x: f64, y: f64| json!({"point": {"x": x, "y": y, "z": 0.0}, "weight": 1.0});
        let topology = |interval: [f64; 2], kind: &str| {
            json!({
                "surfaces": [
                    {"id": "flat", "geometry": {"kind": "solved", "value": {"kind": "plane"}}},
                    {"id": "arch", "geometry": {"kind": "procedural",
                        "value": {"construction": "made"}}}],
                "curves": [{"id": "line", "geometry": {"kind": "solved", "value": {
                    "kind": "nurbs", "degree": 2, "knots": [0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                    "poles": {"kind": "rational",
                        "points": [at(0.0, 0.0), at(1.0, 2.0), at(2.0, 0.0)]}}}}],
                "procedural_surfaces": [{"id": "made", "surface": "arch", "definition": {
                    "kind": kind, "directrix": "line", "parameter_interval": interval,
                    "direction": {"x": 0.0, "y": 0.0, "z": 7.0}}}]
            })
        };
        let mut read = topology([0.0, 1.0], "extrusion");
        solve_surfaces(&mut read);
        let arch = &read["surfaces"][1]["geometry"]["value"];
        assert_eq!(
            (&arch["u_degree"], &arch["v_degree"]),
            (&json!(2), &json!(1))
        );
        assert_eq!(arch["poles"]["rows"][1][0], at(1.0, 2.0));
        assert_eq!(arch["poles"]["rows"][1][1]["point"]["z"], 7.0);
        assert_eq!(read["surfaces"][0], topology([0.0, 1.0], "")["surfaces"][0]);
        let mut read = topology([-1.0, 0.0], "extrusion");
        solve_surfaces(&mut read);
        let arch = &read["surfaces"][1]["geometry"]["value"];
        assert_eq!(arch["u_knots"], json!([-1.0, -1.0, -1.0, 0.0, 0.0, 0.0]));
        assert_eq!(arch["poles"]["rows"][0][0], at(2.0, 0.0));
        assert_eq!(arch["poles"]["rows"][2][0], at(0.0, 0.0));
        // A part of the curve lies on the surface of the whole.
        let mut part = topology([0.0, 0.5], "extrusion");
        solve_surfaces(&mut part);
        assert_eq!(part["surfaces"][1]["geometry"]["value"]["u_knots"][5], 1.0);
        // What the source stored of the surface is taken as it is.
        let mut stored = topology([0.0, 1.0], "blend");
        stored["surfaces"][1]["geometry"]["value"]["cache"] = json!({"kind": "nurbs"});
        solve_surfaces(&mut stored);
        assert_eq!(
            stored["surfaces"][1]["geometry"],
            json!({"kind": "solved", "value": {"kind": "nurbs"}})
        );
        // More than the curve, and another way of making a surface.
        for kept in [
            topology([0.0, 1.5], "extrusion"),
            topology([0.0, 1.0], "sweep"),
        ] {
            let mut read = kept.clone();
            solve_surfaces(&mut read);
            assert_eq!(read, kept);
        }
    }
}
