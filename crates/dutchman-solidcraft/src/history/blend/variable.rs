//! Variable-radius fillets: SolidCraft takes one edge of an open tangent chain, the radius at
//! its `start` end and at the other (`radius`, `radius2`), and radii between them (`mid`) at
//! positions from 0 to 1 along the whole chain.

use serde_json::{json, Value};

use super::{
    circle_through, cross, dot, end_direction, near, number, on_segment, sub, unit, v3, Context,
    Input, ReplayedBodies, ANGLE, LIMIT, TRANSVERSE, V3,
};

const MALFORMED: &str = "variable fillets with malformed radius stations are not supported yet";
const NO_START: &str = "variable fillets need a proven chain direction: their radius stations are not bound to a source start vertex, which is not supported yet";
const UNRESOLVED_START: &str = "variable fillets whose stated chain start does not resolve to one vertex of their input edges are not supported yet";
const NOT_END: &str =
    "variable fillets whose stated chain start is not an end of their edge chain are not supported yet";
const CLOSED: &str = "variable fillets on a closed edge chain are not supported yet";
const BRANCHED: &str =
    "variable fillets on edges that branch instead of forming one open tangent chain are not supported yet";
const SEPARATE: &str = "variable fillets on several separate edge chains are not supported yet: their one stated start orders only one of them";
const SHARP: &str =
    "variable fillets on edges that do not form one open tangent chain are not supported yet";
const PART: &str = "variable fillets that take only part of a tangent chain are not supported yet: SolidCraft would run the radius along the whole chain";
const OUTSIDE: &str =
    "variable fillets with a radius station outside their edge chain are not supported yet";

/// Whether `group` states a variable radius.
pub(super) fn is(group: &Value) -> bool {
    group.pointer("/radius/kind").and_then(Value::as_str) == Some("variable")
}

/// A source radius law in SolidCraft's terms, not yet placed on its chain.
pub(super) struct RadiusLaw {
    /// The radius at the chain's start.
    pub(super) radius: String,
    end: String,
    mid: Vec<Value>,
    smooth: bool,
    start_vertex: String,
}

/// An ordered chain: its edges from the start, and the start's position.
pub(super) struct Chain {
    pub(super) edges: Vec<Input>,
    pub(super) start: V3,
}

/// The radius law of a `variable` radius, for a target that builds it.
pub(super) fn radius_law(
    law: &Value,
    target: crate::SolidCraftVersion,
) -> Result<RadiusLaw, String> {
    let stations = law.get("stations").ok_or(NO_START)?;
    let start = stations
        .get("chain_start")
        .filter(|v| !v.is_null())
        .ok_or(NO_START)?;
    if target < crate::SolidCraftVersion::V0_60_0 {
        return Err(format!(
            "variable fillets need SolidCraft 0.60.0 or newer (target {}); choose a newer target to keep this feature editable",
            target.minor()
        ));
    }
    let start_vertex = start
        .get("vertex")
        .and_then(Value::as_str)
        .ok_or(UNRESOLVED_START)?
        .to_owned();
    let smooth = match stations.pointer("/law/kind").and_then(Value::as_str) {
        Some("linear") => false,
        Some("smooth") => true,
        Some(other) => {
            let named = stations
                .pointer("/law/value")
                .and_then(Value::as_str)
                .unwrap_or(other);
            return Err(format!(
                "variable fillets with the {named:?} radius interpolation are not supported yet"
            ));
        }
        None => {
            return Err(
                "variable fillets that state no radius interpolation are not supported yet"
                    .to_owned(),
            )
        }
    };
    let points = stations
        .get("points")
        .and_then(Value::as_array)
        .filter(|points| (2..=LIMIT).contains(&points.len()))
        .ok_or(MALFORMED)?;
    let mut placed: Vec<(f64, f64)> = Vec::with_capacity(points.len());
    for point in points {
        match point.pointer("/at/kind").and_then(Value::as_str) {
            Some("parameter")
                if point.pointer("/at/value/along/kind").and_then(Value::as_str)
                    == Some("chain") => {}
            Some("parameter") => {
                return Err("variable fillets with radius stations along single edges, not as a length fraction of the whole chain, are not supported yet".to_owned())
            }
            Some("point") => {
                return Err("variable fillets with radius stations at constructed points, not as a length fraction of the chain, are not supported yet".to_owned())
            }
            _ => return Err("variable fillets with radius stations whose position is not established as a length fraction of the chain are not supported yet".to_owned()),
        }
        let at = number(point.pointer("/at/value/fraction")).ok_or(MALFORMED)?;
        if !(0.0..=1.0).contains(&at) {
            return Err(OUTSIDE.to_owned());
        }
        let radius = number(point.get("value"))
            .filter(|radius| *radius >= 0.0)
            .ok_or(
                "variable fillets with a missing or negative station radius are not supported yet",
            )?;
        if placed.last().is_some_and(|(last, _)| at <= *last) {
            return Err("variable fillets whose radius stations do not run in increasing order are not supported yet".to_owned());
        }
        placed.push((at, radius));
    }
    let ends = "variable fillets without a radius station at both ends of their chain are not supported yet";
    let [(first_at, first), middle @ .., (last_at, last)] = placed.as_slice() else {
        return Err(MALFORMED.to_owned());
    };
    if *first_at != 0.0 || *last_at != 1.0 {
        return Err(ends.to_owned());
    }
    if (*first == 0.0 && *last == 0.0) || middle.iter().any(|(_, radius)| *radius == 0.0) {
        return Err("variable fillets with a zero radius anywhere but one end of the chain are not supported yet".to_owned());
    }
    Ok(RadiusLaw {
        radius: format!("{first} mm"),
        end: format!("{last} mm"),
        mid: middle
            .iter()
            .map(|(at, radius)| json!([at, format!("{radius} mm")]))
            .collect(),
        smooth,
        start_vertex,
    })
}

impl RadiusLaw {
    /// SolidCraft's `style` of this law from the chain end at `start`.
    pub(super) fn style(&self, start: V3) -> Value {
        let mut style = json!({"type": "variable", "radius2": self.end, "start": start});
        if let Some(fields) = style.as_object_mut() {
            if !self.mid.is_empty() {
                fields.insert("mid".to_owned(), json!(self.mid));
            }
            if self.smooth {
                fields.insert("smooth".to_owned(), json!(true));
            }
        }
        style
    }

    /// The selected `inputs` ordered into one open tangent chain from the stated start vertex,
    /// with no edge of the input topology running on from it.
    pub(super) fn along(
        &self,
        selection: &Value,
        inputs: Vec<Input>,
        ctx: &Context,
    ) -> Result<Chain, String> {
        if selection.get("kind").and_then(Value::as_str) != Some("historical") {
            return Err("variable fillets whose edges are not resolved in their input topology are not supported yet".to_owned());
        }
        let state_id = selection
            .pointer("/value/state")
            .and_then(Value::as_str)
            .ok_or(UNRESOLVED_START)?;
        let state = ctx
            .arena("feature_input_topologies")
            .iter()
            .find(|state| state.get("id").and_then(Value::as_str) == Some(state_id))
            .ok_or(UNRESOLVED_START)?;
        let samples = state
            .get("edge_geometry")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let start = samples
            .iter()
            .find_map(|sample| {
                ["start", "end"].into_iter().find_map(|end| {
                    let vertex = sample.get("ends_vertices")?.get(end)?.as_str()?;
                    (vertex == self.start_vertex)
                        .then(|| v3(sample.get(end)))
                        .flatten()
                })
            })
            .ok_or(UNRESOLVED_START)?;
        let edges = order(start, inputs)?;
        let selected = selection
            .pointer("/value/edges")
            .and_then(Value::as_array)
            .ok_or(MALFORMED)?;
        for sample in samples {
            if sample.get("edge").is_some_and(|id| selected.contains(id)) {
                continue;
            }
            let (Some(a), Some(b), Some(point)) = (
                v3(sample.get("start")),
                v3(sample.get("end")),
                v3(sample.get("interior")),
            ) else {
                continue;
            };
            for edge in &edges {
                for vertex in [edge.ends.0, edge.ends.1] {
                    if !(near(vertex, a) || near(vertex, b)) {
                        continue;
                    }
                    let along = leaving(edge.point, edge.ends, vertex).ok_or(SHARP)?;
                    // A neighbor whose direction cannot be told may run on from the chain.
                    let turns = leaving(point, (a, b), vertex)
                        .is_some_and(|other| dot(along, other).abs() <= TRANSVERSE);
                    if !turns {
                        return Err(PART.to_owned());
                    }
                }
            }
        }
        Ok(Chain { edges, start })
    }
}

/// The unit direction in which a line or circular arc through `point` leaves its end `vertex`.
fn leaving(point: V3, ends: (V3, V3), vertex: V3) -> Option<V3> {
    if near(ends.0, ends.1) {
        return None;
    }
    if on_segment(point, ends) {
        let other = if near(vertex, ends.0) { ends.1 } else { ends.0 };
        return unit(sub(other, vertex));
    }
    let (center, normal) = circle_through(point, ends)?;
    let tangent = unit(cross(normal, sub(vertex, center)))?;
    // The arc's middle lies ahead of either end, for any arc short of a full turn.
    Some(if dot(tangent, sub(point, vertex)) < 0.0 {
        [-tangent[0], -tangent[1], -tangent[2]]
    } else {
        tangent
    })
}

fn touches(edge: &Input, at: V3) -> bool {
    near(edge.ends.0, at) || near(edge.ends.1, at)
}

/// `inputs` in order from `start`, each running on smoothly from the one before.
fn order(start: V3, mut inputs: Vec<Input>) -> Result<Vec<Input>, String> {
    if inputs
        .iter()
        .any(|edge| edge.is_closed() || near(edge.ends.0, edge.ends.1))
    {
        return Err(CLOSED.to_owned());
    }
    let degree = |at: V3| inputs.iter().filter(|edge| touches(edge, at)).count();
    let degrees: Vec<usize> = inputs
        .iter()
        .flat_map(|edge| [degree(edge.ends.0), degree(edge.ends.1)])
        .collect();
    if degrees.iter().any(|count| *count > 2) {
        return Err(BRANCHED.to_owned());
    }
    if degrees.iter().all(|count| *count == 2) {
        return Err(CLOSED.to_owned());
    }
    if degree(start) != 1 {
        return Err(NOT_END.to_owned());
    }
    let mut ordered: Vec<Input> = Vec::with_capacity(inputs.len());
    let mut at = start;
    while let Some(index) = inputs.iter().position(|edge| touches(edge, at)) {
        let edge = inputs.remove(index);
        if let Some(last) = ordered.last() {
            let smooth = leaving(last.point, last.ends, at)
                .zip(leaving(edge.point, edge.ends, at))
                .is_some_and(|(a, b)| dot(a, b) <= ANGLE - 1.0);
            if !smooth {
                return Err(SHARP.to_owned());
            }
        }
        at = if near(edge.ends.0, at) {
            edge.ends.1
        } else {
            edge.ends.0
        };
        ordered.push(edge);
    }
    if !inputs.is_empty() {
        return Err(SEPARATE.to_owned());
    }
    Ok(ordered)
}

/// Require the rebuilt edges `chosen`, as (body, edge) indices, to be on one body with no other
/// edge running on from them: SolidCraft carries a variable radius along the whole chain.
pub(super) fn prove_whole(
    chosen: &[(usize, usize)],
    bodies: &ReplayedBodies,
) -> Result<(), String> {
    let Some(&(body, _)) = chosen.first() else {
        return Err(PART.to_owned());
    };
    if chosen.iter().any(|(other, _)| *other != body) {
        return Err(SEPARATE.to_owned());
    }
    let (_, edges) = bodies.get(body).ok_or(PART)?;
    for &(_, index) in chosen {
        let edge = edges.get(index).ok_or(PART)?;
        for vertex in [edge.start, edge.end] {
            for (other_index, other) in edges.iter().enumerate() {
                if chosen.contains(&(body, other_index))
                    || !(near(vertex, other.start) || near(vertex, other.end))
                {
                    continue;
                }
                let turns = end_direction(edge, vertex)
                    .zip(end_direction(other, vertex))
                    .is_some_and(|(a, b)| dot(a, b).abs() <= TRANSVERSE);
                if !turns {
                    return Err(PART.to_owned());
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::super::{Context, Pending};
    use crate::verify::ReplayedEdge;
    use crate::SolidCraftVersion;

    fn xyz(p: [f64; 3]) -> Value {
        json!({"x": p[0], "y": p[1], "z": p[2]})
    }

    fn key(p: [f64; 3]) -> String {
        format!("v{},{},{}", p[0], p[1], p[2])
    }

    /// An input edge sample from `start` to `end`, in its stored direction.
    fn sample(id: &str, start: [f64; 3], end: [f64; 3], mid: [f64; 3], tangent: [f64; 3]) -> Value {
        json!({"edge": id, "start": xyz(start), "end": xyz(end), "interior": xyz(mid),
            "tangent": xyz(tangent), "supports": [], "faces": [],
            "ends_vertices": {"start": key(start), "end": key(end)}})
    }

    fn straight(id: &str, start: [f64; 3], end: [f64; 3]) -> Value {
        sample(
            id,
            start,
            end,
            [0, 1, 2].map(|k| (start[k] + end[k]) / 2.0),
            [0, 1, 2].map(|k| end[k] - start[k]),
        )
    }

    /// A line along x to (10, 0, 0), and a quarter circle running on from it, stored from its far
    /// end (15, 5, 0) back to the line: the two stored directions disagree.
    fn chain() -> Vec<Value> {
        let h = std::f64::consts::FRAC_1_SQRT_2;
        vec![
            straight("line", [0.0; 3], [10.0, 0.0, 0.0]),
            sample(
                "arc",
                [15.0, 5.0, 0.0],
                [10.0, 0.0, 0.0],
                [10.0 + 5.0 * h, 5.0 - 5.0 * h, 0.0],
                [-h, -h, 0.0],
            ),
        ]
    }

    fn station(at: f64, radius: f64) -> Value {
        json!({"at": {"kind": "parameter", "value": {"along": {"kind": "chain"}, "fraction": at}},
            "value": radius})
    }

    fn stations(start: [f64; 3], radii: &[(f64, f64)], law: &str) -> Value {
        let points: Vec<_> = radii.iter().map(|(at, r)| station(*at, *r)).collect();
        json!({"points": points, "law": {"kind": law}, "chain_start": {"vertex": key(start)}})
    }

    /// Fillet `f` of the `picked` edges among `samples` with `stations`: the written feature and
    /// its pending proof.
    fn fillet(
        samples: &[Value],
        picked: &[&str],
        stations: Value,
        target: SolidCraftVersion,
    ) -> Result<(Value, Pending), String> {
        let ids: Vec<_> = samples.iter().map(|s| s["edge"].clone()).collect();
        let model = json!({"feature_input_topologies": [{"id": "st", "input_of": "f",
            "edges": ids, "edge_geometry": samples, "bodies": [], "faces": [], "vertices": []}]});
        let mut ctx = Context::testing(&model);
        ctx.target_version = target;
        let feature = json!({"id": "f", "name": "Round", "definition": {"kind": "operation",
            "value": {"kind": "fillet", "value": {"groups": [{
                "edges": {"kind": "historical", "value": {"state": "st", "edges": picked, "native": "n"}},
                "radius": {"kind": "variable", "stations": stations}}]}}},
            "dependencies": [], "source_properties": {}, "source_content": [], "outputs": [],
            "ordinal": 0});
        let out = super::super::map(
            &feature,
            super::super::super::operation(&feature),
            &mut ctx,
            &mut dutchman_core::Report::default(),
        )?;
        let pending = ctx.blends.pop().ok_or("no pending blend")?;
        Ok((out, pending))
    }

    fn refusal(samples: &[Value], picked: &[&str], stations: Value) -> String {
        let reason = fillet(samples, picked, stations, SolidCraftVersion::V0_60_0).unwrap_err();
        assert!(reason.starts_with("variable fillets"), "{reason}");
        reason
    }

    const ENDS: [(f64, f64); 2] = [(0.0, 2.0), (1.0, 5.0)];

    #[test]
    fn one_edge_is_written_from_either_stated_end() {
        let edge = [straight("a", [0.0; 3], [10.0, 0.0, 0.0])];
        for start in [[0.0; 3], [10.0, 0.0, 0.0]] {
            let (out, pending) = fillet(
                &edge,
                &["a"],
                stations(start, &ENDS, "linear"),
                SolidCraftVersion::V0_60_0,
            )
            .unwrap();
            assert_eq!(out["edges"], json!([[5.0, 0.0, 0.0]]));
            assert_eq!(out["radius"], "2 mm");
            assert_eq!(
                out["style"],
                json!({"type": "variable", "radius2": "5 mm", "start": start})
            );
            assert!(out.get("tangent_chain").is_none());
            assert!(pending.chain);
        }
    }

    #[test]
    fn a_tangent_chain_is_ordered_from_the_start_whatever_its_stored_directions() {
        for (start, order) in [([0.0; 3], [true, false]), ([15.0, 5.0, 0.0], [false, true])] {
            let (out, pending) = fillet(
                &chain(),
                &["line", "arc"],
                stations(start, &ENDS, "linear"),
                SolidCraftVersion::V0_60_0,
            )
            .unwrap();
            let straight: Vec<_> = pending.edges.iter().map(|e| e.straight).collect();
            assert_eq!(straight, order);
            assert_eq!(out["edges"].as_array().unwrap().len(), 1);
            assert_eq!(out["style"]["start"], json!(start));
        }
    }

    #[test]
    fn middle_stations_are_written_linear_or_smooth() {
        let radii = [(0.0, 1.0), (0.25, 3.0), (1.0, 4.0)];
        for (law, smooth) in [("linear", None), ("smooth", Some(&json!(true)))] {
            let (out, _) = fillet(
                &chain(),
                &["line", "arc"],
                stations([0.0; 3], &radii, law),
                SolidCraftVersion::V0_60_0,
            )
            .unwrap();
            assert_eq!(out["style"]["mid"], json!([[0.25, "3 mm"]]));
            assert_eq!(out["style"].get("smooth"), smooth);
        }
    }

    #[test]
    fn an_end_may_close_to_the_corner() {
        let (out, _) = fillet(
            &chain(),
            &["line", "arc"],
            stations([0.0; 3], &[(0.0, 0.0), (1.0, 4.0)], "linear"),
            SolidCraftVersion::V0_60_0,
        )
        .unwrap();
        assert_eq!(out["radius"], "0 mm");
    }

    #[test]
    fn older_targets_keep_a_named_refusal() {
        let target: SolidCraftVersion = "0.59.0".parse().unwrap();
        let reason = fillet(
            &chain(),
            &["line", "arc"],
            stations([0.0; 3], &ENDS, "linear"),
            target,
        )
        .unwrap_err();
        assert!(
            reason.contains("need SolidCraft 0.60.0 or newer"),
            "{reason}"
        );
    }

    #[test]
    fn a_missing_or_unresolved_start_is_refused() {
        let mut without = stations([0.0; 3], &ENDS, "linear");
        without.as_object_mut().unwrap().remove("chain_start");
        let reason = refusal(&chain(), &["line", "arc"], without);
        assert!(
            reason.contains("not bound to a source start vertex"),
            "{reason}"
        );
        for start in [json!({}), json!({"vertex": "elsewhere"})] {
            let mut unresolved = stations([0.0; 3], &ENDS, "linear");
            unresolved["chain_start"] = start;
            let reason = refusal(&chain(), &["line", "arc"], unresolved);
            assert!(
                reason.contains("does not resolve to one vertex"),
                "{reason}"
            );
        }
    }

    #[test]
    fn a_start_inside_the_chain_is_refused() {
        let reason = refusal(
            &chain(),
            &["line", "arc"],
            stations([10.0, 0.0, 0.0], &ENDS, "linear"),
        );
        assert!(reason.contains("not an end"), "{reason}");
    }

    #[test]
    fn edges_that_are_not_one_open_tangent_chain_are_refused() {
        let corner = [
            straight("a", [0.0; 3], [10.0, 0.0, 0.0]),
            straight("b", [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]),
        ];
        let reason = refusal(&corner, &["a", "b"], stations([0.0; 3], &ENDS, "linear"));
        assert!(
            reason.contains("do not form one open tangent chain"),
            "{reason}"
        );
        let apart = [
            straight("a", [0.0; 3], [10.0, 0.0, 0.0]),
            straight("b", [0.0, 5.0, 0.0], [10.0, 5.0, 0.0]),
        ];
        let reason = refusal(&apart, &["a", "b"], stations([0.0; 3], &ENDS, "linear"));
        assert!(reason.contains("separate edge chains"), "{reason}");
        let mut branch = corner.to_vec();
        branch.push(straight("c", [10.0, 0.0, 0.0], [20.0, 0.0, 0.0]));
        let reason = refusal(
            &branch,
            &["a", "b", "c"],
            stations([0.0; 3], &ENDS, "linear"),
        );
        assert!(reason.contains("branch"), "{reason}");
    }

    #[test]
    fn a_closed_chain_is_refused() {
        let corners = [[0.0; 3], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]];
        let ring = [
            straight("a", corners[0], corners[1]),
            straight("b", corners[1], corners[2]),
            straight("c", corners[2], corners[0]),
        ];
        let reason = refusal(&ring, &["a", "b", "c"], stations([0.0; 3], &ENDS, "linear"));
        assert!(reason.contains("closed edge chain"), "{reason}");
    }

    #[test]
    fn part_of_a_tangent_chain_is_refused() {
        let reason = refusal(&chain(), &["line"], stations([0.0; 3], &ENDS, "linear"));
        assert!(reason.contains("only part of a tangent chain"), "{reason}");
    }

    #[test]
    fn stations_that_cannot_be_placed_are_refused() {
        let of = |radii: &[(f64, f64)]| {
            refusal(
                &chain(),
                &["line", "arc"],
                stations([0.0; 3], radii, "linear"),
            )
        };
        assert!(of(&[(0.0, 1.0), (1.5, 2.0)]).contains("outside their edge chain"));
        assert!(of(&[(0.25, 1.0), (1.0, 2.0)]).contains("both ends"));
        assert!(of(&[(0.0, 1.0), (0.5, 0.0), (1.0, 2.0)]).contains("zero radius"));
        assert!(of(&[(0.0, 1.0), (0.5, 2.0), (0.5, 3.0), (1.0, 2.0)]).contains("increasing"));
        let mut along_edge = stations([0.0; 3], &ENDS, "linear");
        along_edge["points"][0]["at"]["value"]["along"] = json!({"kind": "edge"});
        assert!(refusal(&chain(), &["line", "arc"], along_edge).contains("single edges"));
        let mut point = stations([0.0; 3], &ENDS, "linear");
        point["points"][0]["at"] = json!({"kind": "point", "value": {}});
        assert!(refusal(&chain(), &["line", "arc"], point).contains("constructed points"));
    }

    #[test]
    fn other_interpolation_laws_are_refused_by_name() {
        let mut native = stations([0.0; 3], &ENDS, "native");
        native["law"]["value"] = json!("conic");
        assert!(refusal(&chain(), &["line", "arc"], native).contains("\"conic\""));
        let mut none = stations([0.0; 3], &ENDS, "linear");
        none.as_object_mut().unwrap().remove("law");
        assert!(refusal(&chain(), &["line", "arc"], none).contains("no radius interpolation"));
    }

    fn rebuilt(start: [f64; 3], end: [f64; 3]) -> ReplayedEdge {
        ReplayedEdge {
            start,
            end,
            mid: [0, 1, 2].map(|k| (start[k] + end[k]) / 2.0),
            length: super::super::distance(start, end),
            name: String::new(),
            index: None,
            circle: None,
        }
    }

    #[test]
    fn the_rebuilt_body_must_not_run_on_from_the_chain() {
        let edge = [straight("a", [0.0; 3], [10.0, 0.0, 0.0])];
        let (_, pending) = fillet(
            &edge,
            &["a"],
            stations([0.0; 3], &ENDS, "linear"),
            SolidCraftVersion::V0_60_0,
        )
        .unwrap();
        let line = rebuilt([0.0; 3], [10.0, 0.0, 0.0]);
        let corner = rebuilt([10.0, 0.0, 0.0], [10.0, 10.0, 0.0]);
        let bodies = vec![("Body".to_owned(), vec![line.clone(), corner])];
        let proven = super::super::prove(&pending, &bodies, &[]).unwrap();
        assert_eq!(proven[0].points, [[5.0, 0.0, 0.0]]);
        let onward = rebuilt([10.0, 0.0, 0.0], [20.0, 0.0, 0.0]);
        let bodies = vec![("Body".to_owned(), vec![line, onward])];
        let reason = super::super::prove(&pending, &bodies, &[]).unwrap_err();
        assert!(reason.contains("only part of a tangent chain"), "{reason}");
    }
}
