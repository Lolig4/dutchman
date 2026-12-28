//! A blend selection that names faces and means every edge around them.
use super::json::{kind, payload, text};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const SMOOTH: f64 = 1e-6;

/// `selection` with the faces its rule terms name replaced by the edges around them, read from
/// the state the feature starts from. `None` where no such term stands in it, or where the
/// source states the result itself.
pub(super) fn stated(
    selection: &Value,
    feature: &str,
    topologies: &[Value],
) -> Result<Option<Value>, String> {
    if selection.pointer("/picks/kind").and_then(Value::as_str) != Some("rule")
        || selection
            .pointer("/picks/value/resolved")
            .and_then(Value::as_array)
            .is_some_and(|picks| !picks.is_empty())
    {
        return Ok(None);
    }
    let around = |term: &Value| {
        term.pointer("/rule/kind").and_then(Value::as_str) == Some("of")
            && term.pointer("/rule/value/kind").and_then(Value::as_str) == Some("edge")
    };
    let mut read = selection.clone();
    let Some(terms) = read
        .pointer_mut("/picks/value/terms")
        .and_then(Value::as_array_mut)
        .filter(|terms| terms.len() <= 256 && terms.iter().any(around))
    else {
        return Ok(None);
    };
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input") {
        return Err(
            "its edge selection names faces of a pinned state, whose edges are not read yet".into(),
        );
    }
    let mut inputs = topologies.iter().filter(|state| {
        text(state, "input_of") == Some(feature) && state.get("selection_at").is_none()
    });
    let (Some(state), None) = (inputs.next(), inputs.next()) else {
        return Err("its edge selection names faces, and its historical input topology is missing or ambiguous".into());
    };
    let mut open = Vec::new();
    for term in terms.iter_mut().filter(|term| around(term)) {
        let seeds = term
            .get("seeds")
            .and_then(Value::as_array)
            .filter(|seeds| !seeds.is_empty() && seeds.len() <= 256)
            .ok_or("its edge selection names faces and states none")?;
        let mut edges: Vec<&str> = Vec::new();
        for seed in seeds {
            let face = seed_face(seed, state)?;
            for edge in edges_around(face, state)? {
                if !edges.contains(&edge) {
                    edges.push(edge);
                }
            }
        }
        let seeds: Vec<Value> = edges
            .iter()
            .map(|edge| json!({"target": {"kind": "edge", "value": edge}}))
            .collect();
        let fields = term
            .as_object_mut()
            .ok_or("its edge selection is not readable")?;
        fields.insert("rule".into(), json!({"kind": "explicit"}));
        fields.insert("seeds".into(), json!(seeds));
        if fields.get("propagation").is_none_or(Value::is_null) {
            fields.insert("propagation".into(), json!({"kind": "off"}));
            open.extend(edges);
        }
    }
    // The blend runs on along tangent edges. Where the source does not state whether it
    // does, the edges must be the whole chain already.
    if !open.is_empty() && !closed_under_tangency(&open, state) {
        return Err("its edge selection does not state whether it extends past the edges of its faces, and a tangent edge may go on from them".into());
    }
    Ok(Some(read))
}

/// The one face of `state` a seed names.
fn seed_face<'a>(seed: &'a Value, state: &Value) -> Result<&'a str, String> {
    const UNNAMED: &str =
        "its edge selection names faces that are not proven in its historical input topology";
    if ["context", "domain", "resolution"]
        .iter()
        .any(|key| seed.get(*key).is_some_and(|value| !value.is_null()))
    {
        return Err(UNNAMED.into());
    }
    let target = seed.get("target").ok_or(UNNAMED)?;
    let face = (kind(target) == Some("face"))
        .then(|| payload(target).as_str())
        .flatten()
        .ok_or(UNNAMED)?;
    // The state keeps only faces whose every edge is sampled.
    state
        .get("faces")
        .and_then(Value::as_array)
        .is_some_and(|faces| faces.iter().any(|held| held.as_str() == Some(face)))
        .then_some(face)
        .ok_or_else(|| UNNAMED.to_owned())
}

fn samples(state: &Value) -> impl Iterator<Item = &Value> {
    state
        .get("edge_geometry")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn edges_around<'a>(face: &str, state: &'a Value) -> Result<Vec<&'a str>, String> {
    let mut edges = Vec::new();
    for sample in samples(state) {
        let beside = sample
            .get("faces")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|row| row.as_str() == Some(face))
            .count();
        match beside {
            0 => {}
            1 => edges.extend(text(sample, "edge")),
            _ => return Err("its edge selection names a face that closes on itself, whose seam is not supported yet".into()),
        }
    }
    if edges.is_empty() {
        return Err("its edge selection names a face without edges".into());
    }
    Ok(edges)
}

/// Whether no edge outside `edges` goes on tangent from the end of one of them.
fn closed_under_tangency(edges: &[&str], state: &Value) -> bool {
    let held: BTreeSet<&str> = edges.iter().copied().collect();
    let ends = |sample: &Value| {
        ["start", "end"].map(|at| {
            let vertex = sample
                .pointer(&format!("/ends_vertices/{at}"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            (vertex, tangent_at(sample, at))
        })
    };
    let (inside, outside): (Vec<&Value>, Vec<&Value>) = samples(state)
        .partition(|sample| text(sample, "edge").is_some_and(|edge| held.contains(edge)));
    let mut at_vertex: std::collections::BTreeMap<String, Vec<Option<[f64; 3]>>> =
        std::collections::BTreeMap::new();
    for sample in outside {
        for (vertex, along) in ends(sample) {
            // An edge that ends at no stated vertex may end at any.
            let Some(vertex) = vertex else { return false };
            at_vertex.entry(vertex).or_default().push(along);
        }
    }
    inside.into_iter().flat_map(ends).all(|(vertex, along)| {
        let Some(vertex) = vertex else { return false };
        at_vertex.get(&vertex).is_none_or(|beside| {
            beside.iter().all(|other| match (along, other) {
                (Some([a, b, c]), Some([x, y, z])) => {
                    let cross = [b * z - c * y, c * x - a * z, a * y - b * x];
                    cross.iter().map(|value| value * value).sum::<f64>().sqrt() > SMOOTH
                }
                _ => false,
            })
        })
    })
}

/// The unit direction of a line or a circle at one of its ends.
fn tangent_at(sample: &Value, at: &str) -> Option<[f64; 3]> {
    let xyz = |value: &Value| {
        Some([
            value.get("x")?.as_f64()?,
            value.get("y")?.as_f64()?,
            value.get("z")?.as_f64()?,
        ])
    };
    let along = match text(sample, "curve_kind")? {
        "line" => xyz(sample.get("tangent")?)?,
        "circle" => {
            let circle = payload(sample.pointer("/carrier/curve")?);
            let circle = if circle.is_null() {
                sample.pointer("/carrier/curve")?
            } else {
                circle
            };
            let [a, b, c] = xyz(circle.get("axis").or_else(|| circle.get("normal"))?)?;
            let [ox, oy, oz] = xyz(circle.get("center")?)?;
            let [px, py, pz] = xyz(sample.get(at)?)?;
            let [x, y, z] = [px - ox, py - oy, pz - oz];
            [b * z - c * y, c * x - a * z, a * y - b * x]
        }
        _ => return None,
    };
    let length = along.iter().map(|value| value * value).sum::<f64>().sqrt();
    (length > 0.0).then(|| along.map(|value| value / length))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square face with a spur from each corner; `spur` is the direction of the one at the
    /// first corner.
    fn state(spur: [f64; 3]) -> Value {
        let corners = [[0., 0.], [10., 0.], [10., 10.], [0., 10.]];
        let point = |[x, y]: [f64; 2]| json!({"x": x, "y": y, "z": 0.});
        let mut rows = Vec::new();
        for (at, (from, to)) in corners
            .iter()
            .zip(corners.iter().cycle().skip(1))
            .enumerate()
        {
            let along =
                json!({"x": (to[0] - from[0]) / 10., "y": (to[1] - from[1]) / 10., "z": 0.});
            rows.push(
                json!({"edge": format!("rim{at}"), "curve_kind": "line", "tangent": along,
                "start": point(*from), "end": point(*to), "faces": ["top", format!("side{at}")],
                "ends_vertices": {"start": format!("v{at}"), "end": format!("v{}", (at + 1) % 4)}}),
            );
            let [x, y, z] = if at == 0 { spur } else { [0., 0., 1.] };
            rows.push(json!({"edge": format!("spur{at}"), "curve_kind": "line",
                "tangent": {"x": x, "y": y, "z": z}, "faces": [format!("side{at}")],
                "ends_vertices": {"start": format!("v{at}"), "end": format!("w{at}")}}));
        }
        json!({"input_of": "blend", "faces": ["top"], "edge_geometry": rows})
    }

    fn selection(propagation: Option<Value>) -> Value {
        let mut term = json!({"rule": {"kind": "of", "value": {"kind": "edge"}},
            "seeds": [{"target": {"kind": "face", "value": "top"}}]});
        if let Some(propagation) = propagation {
            term["propagation"] = propagation;
        }
        json!({"at": {"kind": "input"}, "picks": {"kind": "rule",
            "value": {"terms": [term], "excluded": []}}})
    }

    fn edges(selection: &Value, state: &Value) -> Result<Vec<String>, String> {
        let read = stated(selection, "blend", std::slice::from_ref(state))?.unwrap();
        let seeds = read.pointer("/picks/value/terms/0/seeds").unwrap();
        Ok(seeds
            .as_array()
            .unwrap()
            .iter()
            .map(|seed| seed["target"]["value"].as_str().unwrap().to_owned())
            .collect())
    }

    #[test]
    fn a_face_stands_for_the_edges_around_it() {
        let rim = ["rim0", "rim1", "rim2", "rim3"];
        assert_eq!(edges(&selection(None), &state([0., 0., 1.])).unwrap(), rim);
        // A tangent spur leaves open whether the blend runs on along it.
        let smooth = state([-1., 0., 0.]);
        assert!(edges(&selection(None), &smooth)
            .unwrap_err()
            .contains("tangent"));
        // Unless the source states it.
        let chain = json!({"kind": "connected", "value": {}});
        assert_eq!(edges(&selection(Some(chain)), &smooth).unwrap(), rim);
    }

    #[test]
    fn a_face_the_input_does_not_hold_names_no_edges() {
        let mut state = state([0., 0., 1.]);
        state["faces"] = json!([]);
        assert!(edges(&selection(None), &state)
            .unwrap_err()
            .contains("not proven"));
    }

    #[test]
    fn a_native_face_seed_is_proven_as_a_face() {
        let state = state([0., 0., 1.]);
        let mut native = selection(None);
        native["picks"]["value"]["terms"][0]["seeds"] = json!([{"target": {"kind": "native", "value": {}}, "resolved": [{"kind": "face", "value": "top"}]}]);
        let operation =
            json!({"kind": "fillet", "value": {"sets": [{"kind": "edges", "edges": native}]}});
        let read = super::super::native_picks::normalize(
            &operation,
            "blend",
            std::slice::from_ref(&state),
        );
        let read = read.pointer("/value/sets/0/edges").unwrap();
        assert_eq!(edges(read, &state).unwrap().len(), 4);
    }

    #[test]
    fn a_circle_goes_on_tangent_from_its_end() {
        let arc = json!({"curve_kind": "circle", "end": {"x": 0., "y": 5., "z": 0.},
            "carrier": {"curve": {"kind": "circle", "center": {"x": 0., "y": 0., "z": 0.},
                "axis": {"x": 0., "y": 0., "z": 1.}, "radius": 5.}}});
        assert_eq!(tangent_at(&arc, "end").unwrap().map(f64::abs), [1., 0., 0.]);
    }
}
