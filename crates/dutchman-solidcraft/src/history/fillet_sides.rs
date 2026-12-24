//! One source fillet written as two, its concave edges before its convex ones or after them.
//!
//! Where two rounds of one source fillet are wider together than the face between them, the
//! source rounds one side and rolls the other round on against it. SolidCraft's one fillet
//! cuts the face between them differently; two fillets, one after the other, give the source's
//! shape. Which side came first is not stored, so both orders are tried, and one is kept only
//! when it rebuilds the body the source recorded.

use serde_json::{json, Value};

use super::{numbered_name, History};

type V3 = [f64; 3];

/// The features one source fillet was written as, next to each other in `features`.
struct Rounds {
    /// The index of the first.
    first: usize,
    count: usize,
    points: Vec<V3>,
}

fn kind(feature: &Value) -> Option<&str> {
    feature.get("type").and_then(Value::as_str)
}

/// A feature without what tells the features of one fillet apart: what has to agree for them
/// to be written as one list of edges.
fn settings(feature: &Value) -> Value {
    let mut out = feature.clone();
    if let Some(fields) = out.as_object_mut() {
        for key in ["id", "name", "edges"] {
            fields.remove(key);
        }
    }
    out
}

fn rounds(history: &History, source: usize) -> Option<Rounds> {
    let made = |feature: &Value| {
        feature
            .get("id")
            .and_then(Value::as_u64)
            .and_then(|id| history.sources.get(&id))
            == Some(&source)
    };
    let first = history.features.iter().position(made)?;
    let count = history
        .features
        .iter()
        .skip(first)
        .take_while(|feature| made(feature))
        .count();
    let own = history.features.get(first..first.checked_add(count)?)?;
    if history.features.iter().filter(|f| made(f)).count() != count {
        return None;
    }
    let template = own.first()?;
    if kind(template) != Some("fillet") || own.iter().any(|f| settings(f) != settings(template)) {
        return None;
    }
    let mut points = Vec::new();
    for feature in own {
        for point in feature.get("edges")?.as_array()? {
            points.push(serde_json::from_value(point.clone()).ok()?);
        }
    }
    Some(Rounds {
        first,
        count,
        points,
    })
}

/// How far a pick may lie from the straight edge it names.
const ON_EDGE_MM: f64 = 1e-4;

fn vector(value: &Value) -> Option<V3> {
    Some([
        value.get("x")?.as_f64()?,
        value.get("y")?.as_f64()?,
        value.get("z")?.as_f64()?,
    ])
}

fn minus(a: V3, b: V3) -> V3 {
    let ([a, b, c], [d, e, f]) = (a, b);
    [a - d, b - e, c - f]
}

fn dot(a: V3, b: V3) -> f64 {
    let ([a, b, c], [d, e, f]) = (a, b);
    a * d + b * e + c * f
}

fn cross(a: V3, b: V3) -> V3 {
    let ([a, b, c], [d, e, f]) = (a, b);
    [b * f - c * e, c * d - a * f, a * e - b * d]
}

/// The row of `topology`'s list `list` whose id is `id`.
fn row<'a>(topology: &'a Value, list: &str, id: &Value) -> Option<&'a Value> {
    topology
        .get(list)?
        .as_array()?
        .iter()
        .find(|row| row.get("id") == Some(id))
}

/// Whether the straight edge of the recorded body `recorded` through `point` is convex, from
/// how its two planar faces are oriented: seen from outside, a face lies to the left of the
/// way its loop runs, `normal x way`, and at a convex edge that points away from the other
/// face's outward normal. `None` when `point` is on no or several such edges, a face is not
/// planar, or the two faces do not say the same.
fn convex(recorded: &Value, point: V3) -> Option<bool> {
    let topology = recorded.get("topology")?;
    let position = |vertex: &Value| {
        let vertex = row(topology, "vertices", vertex)?;
        vector(row(topology, "points", vertex.get("point")?)?.get("position")?)
    };
    let mut on = topology
        .get("edges")?
        .as_array()?
        .iter()
        .filter_map(|edge| {
            let curve = row(topology, "curves", edge.pointer("/carrier/curve")?)?;
            if curve.pointer("/geometry/value/kind")?.as_str()? != "line" {
                return None;
            }
            let start = position(edge.pointer("/ends/start")?)?;
            let way = minus(position(edge.pointer("/ends/end")?)?, start);
            let from = minus(point, start);
            let along = dot(from, way) / dot(way, way);
            let off = cross(from, way);
            let near = (0.0..=1.0).contains(&along)
                && dot(off, off) <= ON_EDGE_MM * ON_EDGE_MM * dot(way, way);
            near.then_some((edge.get("id")?, way))
        });
    let (Some((edge, way)), None) = (on.next(), on.next()) else {
        return None;
    };
    let reversed = |value: &Value| match value.get("sense").and_then(Value::as_str) {
        None | Some("forward") => Some(1.0),
        Some("reversed") => Some(-1.0),
        Some(_) => None,
    };
    let mut sides = Vec::new();
    for coedge in topology.get("coedges")?.as_array()? {
        if coedge.get("edge") != Some(edge) {
            continue;
        }
        let ring = row(topology, "loops", coedge.get("owner_loop")?)?;
        let face = row(topology, "faces", ring.get("face")?)?;
        let surface = row(topology, "surfaces", face.get("surface")?)?;
        let surface = surface.pointer("/geometry/value")?;
        if surface.get("kind")?.as_str()? != "plane" {
            return None;
        }
        let out = reversed(face)?;
        let normal = vector(surface.get("normal")?)?.map(|c| c * out);
        let turn = reversed(coedge)?;
        sides.push((normal, way.map(|c| c * turn)));
    }
    let [(a, way_a), (b, way_b)] = sides.as_slice() else {
        return None;
    };
    // The sine of the angle between the faces, from each side.
    let size = dot(way, way).sqrt();
    let first = dot(cross(*a, *way_a), *b) / size;
    let second = dot(cross(*b, *way_b), *a) / size;
    let clear = first.abs() > 1e-6 && second.abs() > 1e-6;
    (clear && (first < 0.0) == (second < 0.0)).then_some(first < 0.0)
}

/// The histories to try for `source`'s fillet, `recorded` being the body the source recorded
/// before it: its concave edges rounded first and the convex ones after, then the other way
/// about. Empty unless its edges are of both kinds and every one is classified.
pub(crate) fn split(history: &History, source: usize, recorded: &Value) -> Vec<History> {
    // A fillet already written as two is not split again.
    if history.split_fillets.contains(&source) {
        return Vec::new();
    }
    let Some(rounds) = rounds(history, source) else {
        return Vec::new();
    };
    let mut sides: [Vec<V3>; 2] = Default::default();
    for &point in &rounds.points {
        let Some(outward) = convex(recorded, point) else {
            return Vec::new();
        };
        let [concave, rounded] = &mut sides;
        if outward { rounded } else { concave }.push(point);
    }
    let [concave, rounded] = sides;
    if concave.is_empty() || rounded.is_empty() {
        return Vec::new();
    }
    [[&concave, &rounded], [&rounded, &concave]]
        .into_iter()
        .filter_map(|order| two(history, &rounds, order))
        .collect()
}

/// `history` with the fillet's features replaced by one for each list of `edges`, in that
/// order. The second keeps the last feature's id, which the recorded bodies are kept under.
fn two(history: &History, rounds: &Rounds, edges: [&Vec<V3>; 2]) -> Option<History> {
    let mut out = history.clone();
    let end = rounds.first.checked_add(rounds.count)?;
    let template = out.features.get(rounds.first)?.clone();
    let last = out.features.get(end.checked_sub(1)?)?.clone();
    let base = template
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Fillet");
    let source = *out.sources.get(&last.get("id")?.as_u64()?)?;
    // Past every feature there is, whatever the counter says.
    let used = out
        .features
        .iter()
        .filter_map(|f| f.get("id").and_then(Value::as_u64));
    let id = used
        .max()
        .map_or(0, |id| id.saturating_add(1))
        .max(out.next_id);
    out.next_id = id.checked_add(1)?;
    out.sources.insert(id, source);
    out.split_fillets.insert(source);
    let second_name = numbered_name(base, |name| {
        name == base
            || out.features.iter().enumerate().any(|(i, f)| {
                !(rounds.first..end).contains(&i)
                    && f.get("name").and_then(Value::as_str) == Some(name)
            })
    });
    let write = |name: &str, id: Value, points: &[V3]| {
        let mut feature = template.clone();
        if let Some(fields) = feature.as_object_mut() {
            fields.insert("name".to_owned(), json!(name));
            fields.insert("id".to_owned(), id);
            fields.insert("edges".to_owned(), json!(points));
        }
        feature
    };
    let [one, other] = edges;
    let new = [
        write(base, json!(id), one),
        write(&second_name, last.get("id")?.clone(), other),
    ];
    out.features.splice(rounds.first..end, new);
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;

    /// An L-shaped block, 10 high: its caps are not convex, its wall edge at (4, 4) is
    /// concave, and the top edge from (10, 4) to (4, 4) beside it is convex.
    fn block() -> Value {
        let outline: [[f64; 2]; 6] = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 4.0],
            [4.0, 4.0],
            [4.0, 10.0],
            [0.0, 10.0],
        ];
        let n = outline.len();
        let xyz = |v: V3| json!({"x": v[0], "y": v[1], "z": v[2]});
        let mut lists: [Vec<Value>; 7] = Default::default();
        let [points, vertices, edges, coedges, loops, faces, surfaces] = &mut lists;
        for (level, z) in [0.0, 10.0].into_iter().enumerate() {
            for (i, [x, y]) in outline.iter().enumerate() {
                let id = level * n + i;
                points.push(json!({"id": id, "position": xyz([*x, *y, z])}));
                vertices.push(json!({"id": id, "point": id}));
            }
        }
        let mut edge = |start: usize, end: usize| {
            let id = edges.len();
            edges.push(json!({"id": id, "ends": {"start": start, "end": end},
                "carrier": {"curve": 0}}));
            id
        };
        let low: Vec<_> = (0..n).map(|i| edge(i, (i + 1) % n)).collect();
        let high: Vec<_> = (0..n).map(|i| edge(n + i, n + (i + 1) % n)).collect();
        let up: Vec<_> = (0..n).map(|i| edge(i, n + i)).collect();
        let mut face = |normal: V3, ring: Vec<(usize, &str)>| {
            let id = faces.len();
            faces.push(json!({"id": id, "surface": id, "sense": "forward"}));
            surfaces.push(json!({"id": id,
                "geometry": {"value": {"kind": "plane", "normal": xyz(normal)}}}));
            loops.push(json!({"id": id, "face": id}));
            for (edge, sense) in ring {
                coedges.push(json!({"edge": edge, "sense": sense, "owner_loop": id}));
            }
        };
        face(
            [0.0, 0.0, 1.0],
            high.iter().map(|&e| (e, "forward")).collect(),
        );
        face(
            [0.0, 0.0, -1.0],
            low.iter().map(|&e| (e, "reversed")).collect(),
        );
        for i in 0..n {
            let next = (i + 1) % n;
            let ([x, y], [u, v]) = (outline[i], outline[next]);
            let length = (u - x).hypot(v - y);
            face(
                [(v - y) / length, (x - u) / length, 0.0],
                vec![
                    (low[i], "forward"),
                    (up[next], "forward"),
                    (high[i], "reversed"),
                    (up[i], "reversed"),
                ],
            );
        }
        json!({"topology": {"points": points, "vertices": vertices, "edges": edges,
            "coedges": coedges, "loops": loops, "faces": faces, "surfaces": surfaces,
            "curves": [{"id": 0, "geometry": {"value": {"kind": "line"}}}]}})
    }

    #[test]
    fn the_side_of_an_edge_comes_from_how_its_faces_are_oriented() {
        let block = block();
        assert_eq!(convex(&block, [4.0, 4.0, 5.0]), Some(false));
        assert_eq!(convex(&block, [7.0, 4.0, 10.0]), Some(true));
        assert_eq!(convex(&block, [7.0, 4.0, 0.0]), Some(true));
        assert_eq!(convex(&block, [10.0, 0.0, 5.0]), Some(true));
        // A corner is on three edges, and this point on none.
        assert_eq!(convex(&block, [4.0, 4.0, 10.0]), None);
        assert_eq!(convex(&block, [2.0, 2.0, 5.0]), None);
    }

    fn history() -> History {
        let fillet = |id: u64, name: &str, points: Value| {
            json!({"id": id, "name": name, "type": "fillet", "radius": "r", "body": "Body",
                "edges": points})
        };
        History {
            features: vec![
                json!({"id": 1, "name": "Block", "type": "extrude"}),
                fillet(2, "Round", json!([[7.0, 4.0, 10.0]])),
                fillet(3, "Round (2)", json!([[4.0, 4.0, 5.0]])),
            ],
            next_id: 4,
            sources: BTreeMap::from([(1, 0), (2, 1), (3, 1)]),
            ..History::default()
        }
    }

    #[test]
    fn a_fillet_of_both_kinds_of_edge_is_tried_concave_first_then_convex_first() {
        let tries = split(&history(), 1, &block());
        assert_eq!(tries.len(), 2);
        let picks = |h: &History, at: usize| h.features[at]["edges"].clone();
        let [concave, convex] = [json!([[4.0, 4.0, 5.0]]), json!([[7.0, 4.0, 10.0]])];
        assert_eq!(
            (picks(&tries[0], 1), picks(&tries[0], 2)),
            (concave.clone(), convex.clone())
        );
        assert_eq!(
            (picks(&tries[1], 1), picks(&tries[1], 2)),
            (convex, concave)
        );
        for tried in &tries {
            assert_eq!(tried.features.len(), 3);
            // Both keep the one parameter and body; the second keeps the last one's id.
            assert_eq!(tried.features[1]["radius"], "r");
            assert_eq!(tried.features[2]["radius"], "r");
            assert_eq!(tried.features[1]["id"], 4);
            assert_eq!(tried.features[2]["id"], 3);
            assert_eq!(tried.features[1]["name"], "Round");
            assert_eq!(tried.features[2]["name"], "Round (2)");
            assert_eq!(tried.sources.get(&4), Some(&1));
            // Nothing that was split is split again.
            assert!(split(tried, 1, &block()).is_empty());
        }
    }

    #[test]
    fn a_fillet_of_one_kind_of_edge_or_of_unlike_features_is_left_alone() {
        let mut one = history();
        one.features[2]["edges"] = json!([[7.0, 4.0, 10.0]]);
        one.features.remove(1);
        assert!(split(&one, 1, &block()).is_empty());
        let mut unlike = history();
        unlike.features[2]["radius"] = json!("s");
        assert!(split(&unlike, 1, &block()).is_empty());
        // A curved face beside an edge says nothing of its side.
        let mut curved = block();
        curved["topology"]["surfaces"][0]["geometry"]["value"]["kind"] = json!("torus");
        assert!(split(&history(), 1, &curved).is_empty());
    }
}
