//! A blend selection that names faces and means every edge around them.
use super::json::{kind, payload, text};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::collections::BTreeSet;

const SMOOTH: f64 = 1e-6;
/// The most edges of a stored state a selection is read against.
const LIMIT: usize = 10_000;

const UNSTATED: &str = "its edge selection does not state whether it extends past the edges of its faces, and a tangent edge may go on from them";
const MIXED: &str = "its edge selection blends some of its edges on along their tangent chain and others only where they are, which one blend cannot state yet";

/// A selection whose faces stand for the edges around them.
pub(super) struct Stated {
    pub(super) selection: Value,
    /// Whether the blend runs on from those edges along the tangent edges that go on from
    /// them, as the state stored after it shows: `Some(true)` where it took every one,
    /// `Some(false)` where every one is still there, `None` where both readings select the
    /// same edges or the source states the propagation itself.
    pub(super) runs_on: Option<bool>,
}

/// `selection` with the faces its rule terms name replaced by the edges around them, read from
/// the state the feature starts from. `None` where no such term stands in it, or where the
/// source states the result itself.
pub(super) fn stated(
    selection: &Value,
    feature: &str,
    topologies: &[Value],
    after: Option<&Value>,
) -> Result<Option<Stated>, String> {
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
    let state = input_state(feature, topologies).ok_or(
        "its edge selection names faces, and its historical input topology is missing or ambiguous",
    )?;
    let mut runs_on = None;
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
            // Where the source does not state whether the blend runs on along tangent edges,
            // the edges it takes are the whole chain only if each of them goes on from them
            // already; otherwise the state stored after the blend says which of them it took.
            fields.insert("propagation".into(), json!({"kind": "off"}));
            let Some(proven) = runs_on_from(&edges, state, after) else {
                return Err(UNSTATED.into());
            };
            runs_on = agree(runs_on, proven)?;
            if proven == Some(true) {
                fields.insert(
                    "propagation".into(),
                    json!({"kind": "connected", "value": {}}),
                );
            }
        }
    }
    Ok(Some(Stated {
        selection: read,
        runs_on,
    }))
}

/// The one state `feature` starts from, where the projection stored exactly one.
pub(super) fn input_state<'a>(feature: &str, topologies: &'a [Value]) -> Option<&'a Value> {
    let mut inputs = topologies.iter().filter(|state| {
        text(state, "input_of") == Some(feature) && state.get("selection_at").is_none()
    });
    match (inputs.next(), inputs.next()) {
        (Some(state), None) => Some(state),
        _ => None,
    }
}

/// Whether the blend of `edges` runs on along the tangent edges that go on from them, as the
/// state stored after it shows: those are gone where it took them, and still there, possibly
/// shortened, where it did not. `None` where the recorded states cannot tell, `Some(None)` where
/// no tangent edge goes on from them, so both readings select the same edges.
pub(super) fn runs_on_from(
    edges: &[&str],
    before: &Value,
    after: Option<&Value>,
) -> Option<Option<bool>> {
    let neighbours = tangent_neighbours(edges, before)?;
    if neighbours.is_empty() {
        return Some(None);
    }
    let held: BTreeSet<&str> = after
        .and_then(|state| state.get("edges"))
        .and_then(Value::as_array)
        .filter(|held| held.len() <= LIMIT)?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    // A state that still holds an edge the blend takes is not the state this blend left.
    if !edges.iter().all(|edge| !held.contains(edge)) {
        return None;
    }
    let taken = neighbours
        .iter()
        .filter(|edge| !held.contains(*edge))
        .count();
    match taken {
        0 => Some(Some(false)),
        taken if taken == neighbours.len() => Some(Some(true)),
        _ => None,
    }
}

/// The reading two parts of one selection prove, where they prove the same one.
pub(super) fn agree(one: Option<bool>, other: Option<bool>) -> Result<Option<bool>, String> {
    match (one, other) {
        (Some(one), Some(other)) if one != other => Err(MIXED.into()),
        (one, other) => Ok(one.or(other)),
    }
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

/// The edges of `state` outside `edges` that go on tangent from an end of one of them: a blend
/// that extends past `edges` runs on along those. `None` where an edge ends at no stated vertex
/// or states no tangent, so what goes on from `edges` cannot be told.
fn tangent_neighbours<'a>(edges: &[&str], state: &'a Value) -> Option<Vec<&'a str>> {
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
    let mut at_vertex: BTreeMap<String, Vec<(&str, Option<[f64; 3]>)>> = BTreeMap::new();
    for sample in outside {
        let edge = text(sample, "edge")?;
        for (vertex, along) in ends(sample) {
            // An edge that ends at no stated vertex may end at any.
            at_vertex.entry(vertex?).or_default().push((edge, along));
        }
    }
    let mut found: Vec<&str> = Vec::new();
    for sample in inside {
        for (vertex, along) in ends(sample) {
            let along = along?;
            for (edge, other) in at_vertex.get(&vertex?).into_iter().flatten() {
                if parallel(along, (*other)?) && !found.contains(edge) {
                    found.push(edge);
                }
            }
        }
    }
    Some(found)
}

/// Whether two unit directions lie on one line, so one edge goes on into the other.
fn parallel(one: [f64; 3], other: [f64; 3]) -> bool {
    let [a, b, c] = one;
    let [x, y, z] = other;
    let cross = [b * z - c * y, c * x - a * z, a * y - b * x];
    cross.iter().map(|value| value * value).sum::<f64>().sqrt() <= SMOOTH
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

    /// The edges the read selection names, and whether the blend runs on from them.
    fn edges(
        selection: &Value,
        state: &Value,
        after: Option<&Value>,
    ) -> Result<(Vec<String>, Option<bool>), String> {
        let read = stated(selection, "blend", std::slice::from_ref(state), after)?.unwrap();
        let seeds = read
            .selection
            .pointer("/picks/value/terms/0/seeds")
            .unwrap();
        Ok((
            seeds
                .as_array()
                .unwrap()
                .iter()
                .map(|seed| seed["target"]["value"].as_str().unwrap().to_owned())
                .collect(),
            read.runs_on,
        ))
    }

    #[test]
    fn a_face_stands_for_the_edges_around_it() {
        let rim = ["rim0", "rim1", "rim2", "rim3"];
        assert_eq!(
            edges(&selection(None), &state([0., 0., 1.]), None).unwrap(),
            (
                rim.iter()
                    .map(|edge| (*edge).to_owned())
                    .collect::<Vec<_>>(),
                None
            )
        );
        // A tangent spur leaves open whether the blend runs on along it.
        let smooth = state([-1., 0., 0.]);
        assert!(edges(&selection(None), &smooth, None)
            .unwrap_err()
            .contains("tangent"));
        // Unless the source states it.
        let chain = json!({"kind": "connected", "value": {}});
        assert_eq!(
            edges(&selection(Some(chain)), &smooth, None).unwrap().0,
            rim
        );
    }

    /// The state stored after a blend: the edges it took are gone, the ones it left are here.
    fn after(gone: &[&str]) -> Value {
        let held: Vec<&str> = [
            "rim0", "rim1", "rim2", "rim3", "spur0", "spur1", "spur2", "spur3",
        ]
        .into_iter()
        .filter(|edge| !gone.contains(edge))
        .collect();
        json!({"id": "blend:design-result", "output_of": "blend", "edges": held})
    }

    /// The square face whose rim goes on into a tangent spur at the first and the third corner.
    fn two_spurs() -> Value {
        let mut state = state([-1., 0., 0.]);
        for row in state["edge_geometry"].as_array_mut().unwrap() {
            if row["edge"] == json!("spur2") {
                row["tangent"] = json!({"x": -1., "y": 0., "z": 0.});
            }
        }
        state
    }

    #[test]
    fn the_stored_body_tells_whether_the_blend_ran_on_past_the_faces() {
        let smooth = state([-1., 0., 0.]);
        let rim = ["rim0", "rim1", "rim2", "rim3"];
        // Every tangent edge that goes on from the rim is still there: it blends only the rim.
        let listed = after(&rim);
        assert_eq!(
            edges(&selection(None), &smooth, Some(&listed)).unwrap().1,
            Some(false)
        );
        // The blend took it too: it ran on along the tangent chain.
        let chained = after(&["rim0", "rim1", "rim2", "rim3", "spur0"]);
        assert_eq!(
            edges(&selection(None), &smooth, Some(&chained)).unwrap().1,
            Some(true)
        );
        // A state that still holds an edge the blend takes is not the one this blend left.
        assert!(
            edges(&selection(None), &smooth, Some(&after(&["rim0", "spur0"])))
                .unwrap_err()
                .contains("tangent")
        );
        // One tangent edge taken and one left leaves both readings open.
        let mixed = after(&["rim0", "rim1", "rim2", "rim3", "spur0"]);
        assert!(edges(&selection(None), &two_spurs(), Some(&mixed))
            .unwrap_err()
            .contains("tangent"));
        // Both taken is the chain again.
        let chained = after(&["rim0", "rim1", "rim2", "rim3", "spur0", "spur2"]);
        assert_eq!(
            edges(&selection(None), &two_spurs(), Some(&chained))
                .unwrap()
                .1,
            Some(true)
        );
        // Both left is the listed reading.
        let listed = after(&rim);
        assert_eq!(
            edges(&selection(None), &two_spurs(), Some(&listed))
                .unwrap()
                .1,
            Some(false)
        );
    }

    #[test]
    fn a_face_the_input_does_not_hold_names_no_edges() {
        let mut state = state([0., 0., 1.]);
        state["faces"] = json!([]);
        assert!(edges(&selection(None), &state, None)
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
        assert_eq!(edges(read, &state, None).unwrap().0.len(), 4);
    }

    #[test]
    fn a_circle_goes_on_tangent_from_its_end() {
        let arc = json!({"curve_kind": "circle", "end": {"x": 0., "y": 5., "z": 0.},
            "carrier": {"curve": {"kind": "circle", "center": {"x": 0., "y": 0., "z": 0.},
                "axis": {"x": 0., "y": 0., "z": 1.}, "radius": 5.}}});
        assert_eq!(tangent_at(&arc, "end").unwrap().map(f64::abs), [1., 0., 0.]);
    }
}
