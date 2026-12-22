//! Evaluate only constructions that explicitly fix a local origin and both axes.
//! Incidence with a face, three points, or a mid-plane alone does not fix that frame.
use serde_json::{json, Value};

use super::json::{kind, number, payload, vector, xyz};

type V = [f64; 3];
fn cross([a, b, c]: V, [d, e, f]: V) -> V {
    [b * f - c * e, c * d - a * f, a * e - b * d]
}
fn dot(a: V, b: V) -> f64 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}
fn unit(v: V) -> Option<V> {
    let length = dot(v, v).sqrt();
    (length.is_finite() && length > 1e-12).then(|| v.map(|c| c / length))
}
fn triple(value: &Value) -> Option<V> {
    Some([
        number(value.get("x")?).ok()?,
        number(value.get("y")?).ok()?,
        number(value.get("z")?).ok()?,
    ])
}

pub(super) fn resolve(construction: &Value) -> Option<Value> {
    // Do not interpret source methods, solution branches, or configuration overrides.
    if construction.get("mode").is_some() || construction.get("solution").is_some() {
        return None;
    }
    let inputs = construction.get("inputs")?.as_array()?;
    if inputs.len() != 3 {
        return None;
    }
    let (mut origin, mut x, mut y) = (None, None, None);
    for input in inputs {
        let role = input.get("role")?;
        let subject = role.get("subject")?.as_str()?;
        let relation = kind(role.get("relation")?)?;
        let reference = input.get("reference");
        let value = input.get("value");
        let target = match subject {
            "origin" => &mut origin,
            "x_axis" => &mut x,
            "y_axis" => &mut y,
            _ => return None,
        };
        if target.is_some() {
            return None;
        }
        *target = Some(match (subject, relation, reference, value) {
            ("origin", "coordinates", None, Some(v))
                if kind(v) == Some("position") && input.get("reversed").is_none() =>
            {
                triple(payload(v))?
            }
            ("origin", "coincident", Some(r), None)
                if kind(r) == Some("built")
                    && kind(payload(r)) == Some("point")
                    && input.get("reversed").is_none() =>
            {
                vector(payload(r).get("resolved")?)?
            }
            ("x_axis" | "y_axis", "parallel", Some(r), None)
                if kind(r) == Some("built") && kind(payload(r)) == Some("direction") =>
            {
                let direction = unit(vector(payload(r).get("resolved")?)?)?;
                if input.get("reversed").and_then(Value::as_bool) == Some(true) {
                    direction.map(|v| -v)
                } else {
                    direction
                }
            }
            _ => return None,
        });
    }
    let mut origin = origin?;
    let mut x = unit(x?)?;
    let mut y = unit(y?)?;
    if dot(x, y).abs() > 1e-9 {
        return None;
    }
    let mut normal = unit(cross(x, y))?;
    for step in construction.get("after")?.as_array()? {
        let operation = kind(step)?;
        let step = payload(step);
        let axis = match step.get("axis")?.as_str()? {
            "x" => x,
            "y" => y,
            "z" => normal,
            _ => return None,
        };
        match operation {
            "translate" => {
                let distance = number(step.get("distance")?).ok()?;
                for (coordinate, component) in origin.iter_mut().zip(axis) {
                    *coordinate += component * distance;
                }
            }
            "rotate" => {
                let angle = number(step.get("angle")?).ok()?;
                let rotate = |v: V| {
                    let c = cross(axis, v);
                    let d = dot(axis, v) * (1.0 - angle.cos());
                    let mut result = [0.0; 3];
                    for (((out, v), c), a) in result.iter_mut().zip(v).zip(c).zip(axis) {
                        *out = v * angle.cos() + c * angle.sin() + a * d;
                    }
                    result
                };
                x = rotate(x);
                y = rotate(y);
                normal = unit(cross(x, y))?;
            }
            _ => return None,
        }
    }
    origin
        .iter()
        .all(|v| v.is_finite())
        .then(|| json!({"origin":xyz(origin),"normal":xyz(normal),"x_axis":xyz(x)}))
}

/// Explain the first stated obstacle after the conservative resolver has declined.
/// This inspects construction facts only; it never solves a reference's geometry.
pub(super) fn unresolved_reason(construction: &Value) -> &'static str {
    if construction.get("mode").is_some() {
        return "its construction method needs a resolved value; not supported yet";
    }
    if construction.get("solution").is_some() {
        return "its construction selects a solution without a resolved value";
    }
    if construction
        .get("after")
        .and_then(Value::as_array)
        .is_some_and(|v| !v.is_empty())
    {
        return "its construction steps have no supported resolved result";
    }
    let Some(inputs) = construction.get("inputs").and_then(Value::as_array) else {
        return "its construction inputs are not readable";
    };
    if inputs.is_empty() {
        return "its construction has no inputs or resolved value";
    }
    for input in inputs {
        let Some(reference) = input.get("reference") else {
            continue;
        };
        if kind(reference) == Some("built") {
            if payload(reference).get("resolved").is_none() {
                return "its built reference has no resolved definition";
            }
            continue;
        }
        if kind(reference) != Some("picks") {
            continue;
        }
        let selection = payload(reference);
        if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input") {
            return "its construction pick is in a state other than its input";
        }
        if selection.get("native").is_some() {
            return "its construction has a native selection without a supported resolved value";
        }
        match selection.pointer("/picks/kind").and_then(Value::as_str) {
            Some("unread") => return "its construction picks were not read",
            Some("rule") => {
                return "its construction uses a selection rule without a supported resolved value"
            }
            _ => {}
        }
        if let Some(picks) = selection.pointer("/picks/value").and_then(Value::as_array) {
            if picks.is_empty() {
                return "its construction selection has no picks";
            }
            for pick in picks {
                if pick.get("context").is_some() {
                    return "its construction pick has another context; not supported yet";
                }
                if pick.get("domain").is_some() {
                    return "its construction pick is restricted to part of an entity; not supported yet";
                }
                if pick.get("witness").is_none() {
                    return "its construction pick has no stored geometric witness";
                }
                if pick
                    .pointer("/witness/surface/kind")
                    .and_then(Value::as_str)
                    .is_some_and(|kind| kind != "plane")
                {
                    return "its construction pick has a curved surface without a supported resolved result";
                }
            }
            if picks.len() > 1 {
                return "its several construction picks do not state one supported result";
            }
        }
    }
    "its construction does not fully state a supported origin and orientation"
}

#[cfg(test)]
mod reason_tests {
    use super::*;

    #[test]
    fn missing_construction_facts_have_distinct_reasons() {
        for (construction, expected) in [
            (json!({"inputs":[]}), "no inputs"),
            (json!({"mode":{}}), "method"),
            (json!({"solution":0}), "solution"),
            (json!({"after":[{}]}), "steps"),
            (json!({}), "not readable"),
            (
                json!({"inputs":[{"reference":{"kind":"built","value":{}}}]}),
                "built reference",
            ),
            (json!({"inputs":[{}]}), "origin and orientation"),
        ] {
            assert!(unresolved_reason(&construction).contains(expected));
        }
        for (selection, expected) in [
            (json!({"at":{"kind":"output"}}), "other than"),
            (
                json!({"at":{"kind":"input"},"native":{}}),
                "native selection",
            ),
            (
                json!({"at":{"kind":"input"},"picks":{"kind":"unread"}}),
                "not read",
            ),
            (
                json!({"at":{"kind":"input"},"picks":{"kind":"rule"}}),
                "selection rule",
            ),
            (
                json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[]}}),
                "no picks",
            ),
            (
                json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"context":{}}]}}),
                "context",
            ),
            (
                json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"domain":{}}]}}),
                "restricted",
            ),
            (
                json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{}]}}),
                "witness",
            ),
            (
                json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"witness":{}},{"witness":{}}]}}),
                "several",
            ),
        ] {
            let construction = json!({"inputs":[{"reference":{"kind":"picks","value":selection}}]});
            assert!(unresolved_reason(&construction).contains(expected));
        }
    }
}
