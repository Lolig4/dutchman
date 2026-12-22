//! Structural diagnostics over decoded design records. No native bytes are read here.
use serde_json::{json, Value};
use std::collections::BTreeMap;
fn rows<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}
fn point(v: Option<&Value>) -> Option<[f64; 2]> {
    let v = v?;
    Some([v.get("u")?.as_f64()?, v.get("v")?.as_f64()?])
}
fn ends(e: &Value) -> Option<([f64; 2], [f64; 2])> {
    let g = e.pointer("/definition/value")?;
    if g.get("kind")?.as_str()? != "line" {
        return None;
    }
    Some((
        point(g.pointer("/value/start"))?,
        point(g.pointer("/value/end"))?,
    ))
}
fn near(a: [f64; 2], b: [f64; 2]) -> bool {
    a.into_iter().zip(b).all(|(a, b)| (a - b).abs() <= 1e-7)
}
fn closed(edges: &[&Value]) -> Option<bool> {
    if edges.len() > 4096 {
        return None;
    }
    let mut remaining = edges.iter().map(|e| ends(e)).collect::<Option<Vec<_>>>()?;
    let Some((start, mut end)) = remaining.pop() else {
        return Some(false);
    };
    while !remaining.is_empty() {
        let matches: Vec<_> = remaining
            .iter()
            .enumerate()
            .filter_map(|(i, (a, b))| {
                if near(*a, end) {
                    Some((i, *b))
                } else if near(*b, end) {
                    Some((i, *a))
                } else {
                    None
                }
            })
            .collect();
        let [(index, next)] = matches.as_slice() else {
            return Some(false);
        };
        end = *next;
        remaining.remove(*index);
    }
    Some(near(start, end))
}
fn local_axis(
    design: &Value,
    sketch: Option<&str>,
    operation: &Value,
) -> Option<([f64; 2], [f64; 2])> {
    let frame = rows(design, "sketches")
        .find(|s| s.get("id").and_then(Value::as_str) == sketch)?
        .pointer("/plane/resolved")?;
    let axis = operation.pointer("/value/axis/resolved")?;
    let component = |v: &Value, key| v.get(key)?.as_f64();
    let dot = |v: &Value, origin: Option<&Value>, basis: &Value| -> Option<f64> {
        ["x", "y", "z"]
            .into_iter()
            .map(|key| {
                Some(
                    (component(v, key)?
                        - match origin {
                            Some(o) => component(o, key)?,
                            None => 0.0,
                        })
                        * component(basis, key)?,
                )
            })
            .try_fold(0.0, |sum, n| Some(sum + n?))
    };
    let origin = axis.get("origin")?;
    let direction = axis.get("direction")?;
    let x = frame.get("x_axis")?;
    let y = frame.get("y_axis")?;
    let a = [
        dot(origin, Some(frame.get("origin")?), x)?,
        dot(origin, Some(frame.get("origin")?), y)?,
    ];
    let b = [
        a.first()? + dot(direction, None, x)?,
        a.get(1)? + dot(direction, None, y)?,
    ];
    (!near(a, b)).then_some((a, b))
}
pub fn counts(design: &Value, operation: &Value) -> Value {
    let picks: Vec<_> = operation
        .pointer("/value/profile/picks")
        .into_iter()
        .flat_map(|v| rows(v, "value"))
        .collect();
    let sketch = picks.iter().find_map(|p| {
        p.pointer("/target/value/sketch")
            .and_then(Value::as_str)
            .or_else(|| {
                (p.pointer("/target/kind").and_then(Value::as_str) == Some("sketch"))
                    .then(|| p.pointer("/target/value").and_then(Value::as_str))
                    .flatten()
            })
            .or_else(|| {
                let id = p.pointer("/target/value")?.as_str()?;
                rows(design, "sketch_entities")
                    .find(|e| e.get("id").and_then(Value::as_str) == Some(id))?
                    .get("sketch")?
                    .as_str()
            })
    });
    let entities: Vec<_> = rows(design, "sketch_entities")
        .filter(|e| e.get("sketch").and_then(Value::as_str) == sketch)
        .take(4097)
        .collect();
    let mut kinds = BTreeMap::<&str, usize>::new();
    for e in &entities {
        let kind = e
            .pointer("/definition/value/kind")
            .and_then(Value::as_str)
            .filter(|k| {
                matches!(
                    *k,
                    "line"
                        | "circle"
                        | "arc"
                        | "ellipse"
                        | "elliptical_arc"
                        | "nurbs"
                        | "point"
                        | "reference_line"
                )
            })
            .unwrap_or("other");
        *kinds.entry(kind).or_default() += 1;
    }
    let axis_ids: Vec<_> = operation
        .pointer("/value/axis")
        .into_iter()
        .flat_map(|v| rows(v, "inputs"))
        .filter_map(|i| i.pointer("/reference/value/picks"))
        .flat_map(|v| rows(v, "value"))
        .filter_map(|p| p.pointer("/target/value").and_then(Value::as_str))
        .collect();
    let axis = entities
        .iter()
        .find(|e| {
            e.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| axis_ids.contains(&id))
        })
        .and_then(|e| ends(e))
        .or_else(|| local_axis(design, sketch, operation));
    let boundary_ids: Vec<_> = picks
        .iter()
        .flat_map(|p| p.pointer("/target/value/region").into_iter())
        .flat_map(|r| rows(r, "outer"))
        .filter_map(|e| e.get("entity").and_then(Value::as_str))
        .collect();
    let raw_boundary: Vec<_> = entities
        .iter()
        .copied()
        .filter(|e| {
            e.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| boundary_ids.contains(&id))
                || (boundary_ids.is_empty()
                    && e.get("construction").and_then(Value::as_bool) != Some(true))
        })
        .collect();
    let is_point =
        |e: &&Value| e.pointer("/definition/value/kind").and_then(Value::as_str) == Some("point");
    let boundary: Vec<_> = raw_boundary
        .iter()
        .copied()
        .filter(|e| !is_point(e))
        .collect();
    let point_count = raw_boundary.len().saturating_sub(boundary.len());
    let isolated_count = raw_boundary
        .iter()
        .filter(|e| is_point(e))
        .filter(|e| {
            let position = e
                .pointer("/definition/value/value")
                .and_then(|v| point(Some(v)));
            let linked = rows(e, "roles").any(|r| {
                matches!(
                    r.pointer("/role/kind").and_then(Value::as_str),
                    Some("start" | "end")
                ) && r.get("of").and_then(Value::as_str).is_some_and(|id| {
                    boundary
                        .iter()
                        .any(|c| c.get("id").and_then(Value::as_str) == Some(id))
                })
            });
            !linked
                && !position.is_some_and(|p| {
                    boundary
                        .iter()
                        .filter_map(|c| ends(c))
                        .any(|(a, b)| near(p, a) || near(p, b))
                })
        })
        .count();
    let on_axis = |e: &&Value| {
        if e.get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| axis_ids.contains(&id))
        {
            return true;
        }
        let Some(([ax, ay], [bx, by])) = axis else {
            return false;
        };
        let Some((c, d)) = ends(e) else {
            return false;
        };
        let length = (bx - ax).hypot(by - ay);
        length > 1e-7
            && [c, d].into_iter().all(|[px, py]| {
                ((bx - ax) * (py - ay) - (by - ay) * (px - ax)).abs() / length <= 1e-7
            })
    };
    let without_axis: Vec<_> = boundary.iter().copied().filter(|e| !on_axis(e)).collect();
    let axis_edge = boundary.len() != without_axis.len();
    let relation = if axis_edge {
        "boundary edge"
    } else if let Some((a, b)) = axis {
        let signs: Option<Vec<_>> = boundary
            .iter()
            .map(|e| ends(e))
            .collect::<Option<Vec<_>>>()
            .map(|pairs| {
                pairs
                    .into_iter()
                    .flat_map(|(c, d)| [c, d])
                    .map(|p| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]))
                    .collect()
            });
        match signs {
            Some(s) if s.iter().any(|v| *v > 1e-7) && s.iter().any(|v| *v < -1e-7) => {
                "inside or crossing boundary"
            }
            Some(s) if s.iter().any(|v| v.abs() <= 1e-7) => "on boundary",
            Some(_) => "outside boundary",
            None => "not proven for curved boundary",
        }
    } else {
        "axis sketch line not resolved"
    };
    json!({"curve_kinds":kinds,
        "profile_pick_count":picks.len(),
        "profile_target_kind":picks.first().and_then(|p| p.pointer("/target/kind")).and_then(Value::as_str).map(|k| match k { "sketch"|"sketch_region"|"sketch_entity"|"feature_result"|"native" => k, _ => "other" }),
        "boundary_endpoint_point_count":point_count,"isolated_point_count":boundary.iter().all(|e| ends(e).is_some()).then_some(isolated_count),
        "profile_has_native_annotation":operation.pointer("/value/profile/native").is_some(),
        "axis_pick_count":axis_ids.len(),
        "boundary_construction_count":boundary.iter().filter(|e| e.get("construction").and_then(Value::as_bool)==Some(true)).count(),"construction_count":entities.iter().filter(|e| e.get("construction").and_then(Value::as_bool)==Some(true)).count(),
        "axis_relation":relation,"boundary_curve_count":boundary.len(),"line_boundary_closed":closed(&boundary),
        "line_boundary_closed_without_axis":closed(&without_axis),"closure_check":"unique endpoint chain; not a replacement for the region proof"})
}
