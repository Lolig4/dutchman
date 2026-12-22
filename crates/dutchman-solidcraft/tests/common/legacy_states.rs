//! Synthetic stored states for the sampled input topology used by history fixtures.
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

/// A historical pick names a particular capture, not whichever state happens
/// to be at its consumer after an edit. Retain that capture's timeline anchor.
pub(super) fn anchor_selections(wire: &mut Value) {
    let mut features = rows(&wire["model"], "features");
    features.sort_by_key(|feature| feature["ordinal"].as_u64().unwrap_or(0));
    let mut last = BTreeMap::new();
    let mut before = BTreeMap::new();
    for feature in features {
        let Some(id) = feature["id"].as_str() else {
            continue;
        };
        let owner = feature["product_definition"]
            .as_str()
            .unwrap_or("root")
            .to_owned();
        if let Some(previous) = last.insert(owner, id.to_owned()) {
            before.insert(
                id.to_owned(),
                json!({"kind":"pinned","value":{
                "kind":"after","value":{"kind":"feature","value":previous}}}),
            );
        }
    }
    let anchors: BTreeMap<_, _> = arr(&wire["model"], "feature_input_topologies")
        .iter()
        .filter_map(|state| {
            Some((
                state["id"].as_str()?.to_owned(),
                (
                    state["input_of"].as_str()?.to_owned(),
                    before.get(state["input_of"].as_str()?)?.clone(),
                ),
            ))
        })
        .collect();
    fn visit(value: &mut Value, anchors: &BTreeMap<String, (String, Value)>, consumer: &str) {
        if value["kind"] == "historical" {
            if let Some(at) = value
                .pointer("/value/state")
                .and_then(Value::as_str)
                .and_then(|id| anchors.get(id))
                .filter(|(owner, _)| owner != consumer)
                .map(|(_, at)| at.clone())
            {
                value["value"]["test_selection_at"] = at;
            }
        }
        match value {
            Value::Array(rows) => rows
                .iter_mut()
                .for_each(|row| visit(row, anchors, consumer)),
            Value::Object(fields) => fields
                .values_mut()
                .for_each(|row| visit(row, anchors, consumer)),
            _ => {}
        }
    }
    if let Some(features) = wire
        .pointer_mut("/model/features")
        .and_then(Value::as_array_mut)
    {
        for feature in features {
            let id = feature["id"].as_str().unwrap_or_default().to_owned();
            visit(feature, &anchors, &id);
        }
    }
}

fn rows(v: &Value, key: &str) -> Vec<Value> {
    v[key].as_array().cloned().unwrap_or_default()
}
/// The array under `key` without copying it.
fn arr<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or_default()
}
fn point(v: &Value) -> [f64; 3] {
    ["x", "y", "z"].map(|k| v[k].as_f64().unwrap())
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(a: [f64; 3]) -> [f64; 3] {
    let n = dot(a, a).sqrt();
    a.map(|v| v / n)
}
fn xyz(a: [f64; 3]) -> Value {
    json!({"x":a[0],"y":a[1],"z":a[2]})
}

/// Recover the line or circular carrier from the three synthetic samples.
/// Whether a stated carrier still passes through the row's own `interior` and runs along its
/// `tangent`. A test that edits those samples of a regenerated row states a new edge; the carrier
/// written beside them is then the old one and must not win. The ends are not checked: a row may
/// state a carrier and two vertices that disagree on purpose.
fn carrier_holds(curve: &Value, s: &Value) -> bool {
    let vector = |v: &Value| {
        let p = ["x", "y", "z"].map(|k| v.get(k).and_then(Value::as_f64));
        Some([p[0]?, p[1]?, p[2]?])
    };
    let Some(interior) = s.get("interior").and_then(vector) else {
        return true;
    };
    let tangent = s.get("tangent").and_then(vector);
    match curve.get("kind").and_then(Value::as_str) {
        Some("line") => {
            let (Some(origin), Some(direction)) = (
                curve.get("origin").and_then(vector),
                curve.get("direction").and_then(vector),
            ) else {
                return true;
            };
            let length = dot(direction, direction).sqrt();
            if length < 1e-12 {
                return true;
            }
            let d = sub(interior, origin);
            let along = dot(d, direction) / length;
            let straight = tangent.is_none_or(|t| {
                let c = cross(t, direction);
                dot(c, c).sqrt() < 1e-6 * length * dot(t, t).sqrt().max(1e-12)
            });
            straight && dot(d, d) - along * along < 1e-9
        }
        Some("circle") => {
            let (Some(center), Some(axis), Some(radius)) = (
                curve.get("center").and_then(vector),
                curve.get("axis").and_then(vector),
                curve.get("radius").and_then(Value::as_f64),
            ) else {
                return true;
            };
            let length = dot(axis, axis).sqrt();
            if length < 1e-12 {
                return true;
            }
            let d = sub(interior, center);
            (dot(d, axis) / length).abs() < 1e-6
                && (dot(d, d).sqrt() - radius).abs() < 1e-6
                && tangent.is_none_or(|t| {
                    let tl = dot(t, t).sqrt();
                    let radial = dot(d, d).sqrt();
                    tl < 1e-12
                        || ((dot(t, axis) / (tl * length)).abs() < 1e-6
                            && (radial < 1e-12 || (dot(t, d) / (tl * radial)).abs() < 1e-6))
                })
        }
        _ => true,
    }
}

fn carrier(s: &Value) -> (Value, [f64; 2]) {
    if let Some(curve) = s.pointer("/carrier/curve").filter(|c| carrier_holds(c, s)) {
        if let Some(range) = s.pointer("/carrier/range").and_then(Value::as_array) {
            if let (Some(a), Some(b)) = (
                range.first().and_then(Value::as_f64),
                range.get(1).and_then(Value::as_f64),
            ) {
                return (curve.clone(), [a, b]);
            }
        }
    }
    let a = point(&s["start"]);
    let b = point(&s["end"]);
    let m = point(&s["interior"]);
    let u = sub(m, a);
    let v = sub(b, a);
    let n = cross(u, v);
    let nn = dot(n, n);
    if nn < 1e-16 {
        if dot(v, v) > 1e-16 {
            return (
                json!({"kind":"line","origin":xyz(a),"direction":xyz(unit(v))}),
                [0.0, dot(v, v).sqrt()],
            );
        }
        // Closed circle: the interior is its antipode and the tangent fixes the plane.
        let center = std::array::from_fn(|i| (a[i] + m[i]) * 0.5);
        let x = unit(sub(a, center));
        // Samples carry the tangent at the interior point (the antipode),
        // where the circle tangent is opposite to the one at its start.
        let z = unit(cross(point(&s["tangent"]), x));
        return (
            json!({"kind":"circle","center":xyz(center),"axis":xyz(z),"ref_direction":xyz(x),"radius":dot(sub(a,center),sub(a,center)).sqrt()}),
            [0.0, std::f64::consts::TAU],
        );
    }
    let p = cross(v, n);
    let q = cross(n, u);
    let center = std::array::from_fn(|i| a[i] + (dot(u, u) * p[i] + dot(v, v) * q[i]) / (2.0 * nn));
    let x = unit(sub(a, center));
    let z = unit(n);
    let y = cross(z, x);
    let angle = |p| {
        let d = sub(p, center);
        dot(d, y).atan2(dot(d, x)).rem_euclid(std::f64::consts::TAU)
    };
    (
        json!({"kind":"circle","center":xyz(center),"axis":xyz(z),"ref_direction":xyz(x),"radius":dot(sub(a,center),sub(a,center)).sqrt()}),
        [0.0, angle(b)],
    )
}

pub(super) fn translate(wire: &mut Value, inputs: Value) {
    let mut evaluations = rows(&wire["design"], "evaluations");
    // Input snapshots are regenerated from the current projection. Their indices can
    // move when a fixture inserts a feature; do not keep an old id at another position.
    evaluations.retain(|evaluation| {
        !evaluation["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("test:input-"))
    });

    // Index each feature's container and position once: fixtures with thousands of
    // positions made a per-input search over every container member quadratic.
    let design = &wire["design"];
    let mut placed: HashMap<&str, (&Value, usize)> = HashMap::new();
    for container in arr(design, "containers") {
        let members = arr(&container["value"], "members");
        let mut first: HashMap<&str, usize> = HashMap::new();
        for (at, member) in members.iter().enumerate() {
            if let Some(value) = member["value"].as_str() {
                first.entry(value).or_insert(at);
            }
        }
        for member in members.iter().filter(|m| m["kind"] == "feature") {
            if let Some(value) = member["value"].as_str() {
                placed.entry(value).or_insert((container, first[value]));
            }
        }
    }
    // The newest evaluation per (scope, position): replacing in a list scanned per
    // input was quadratic too.
    let mut fresh: Vec<Option<Value>> = Vec::new();
    let mut fresh_at: HashMap<String, usize> = HashMap::new();

    for (index, input) in inputs.as_array().into_iter().flatten().enumerate() {
        let feature = &input["input_of"];
        let Some(&(container, at)) = feature.as_str().and_then(|f| placed.get(f)) else {
            continue;
        };
        let members = arr(&container["value"], "members");
        let position = if at == 0 {
            json!({"kind":"start","value":container["value"]["id"]})
        } else {
            json!({"kind":"after","value":members[at-1]})
        };
        let scope = arr(design, "scopes")
            .iter()
            .find(|s| arr(s, "roots").contains(&container["value"]["id"]))
            .unwrap();
        let id = |kind: &str, n: usize| format!("test:input-{index}:{kind}#{n}");
        let mut bodies = rows(input, "bodies");
        if bodies.is_empty() {
            bodies = rows(&wire["geometry"], "bodies")
                .iter()
                .map(|b| b["id"].clone())
                .collect();
        }
        if bodies.is_empty() {
            bodies.push(json!(id("body", 0)));
        }
        let mut records = serde_json::to_value(cadmpeg_ir::document::Topology::default()).unwrap();
        for arena in [
            "curves", "points", "vertices", "edges", "coedges", "surfaces", "loops", "faces",
        ] {
            records[arena] = json!([]);
        }
        records["bodies"] = json!(bodies
            .iter()
            .map(|b| json!({"id":b,"kind":"solid"}))
            .collect::<Vec<_>>());
        records["regions"] = json!(bodies
            .iter()
            .enumerate()
            .map(|(i, b)| json!({"id":id("region",i),"body":b,"shells":[id("shell",i)]}))
            .collect::<Vec<_>>());
        records["shells"] = json!(bodies
            .iter()
            .enumerate()
            .map(|(i, _)| json!({"id":id("shell",i),"region":id("region",i),"members":[]}))
            .collect::<Vec<_>>());
        let mut boundaries: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        let mut vertices: BTreeMap<String, String> = BTreeMap::new();
        // Membership is authoritative: samples retained by a negative fixture must
        // not resurrect an edge that the fixture explicitly removed.
        let selected_edges = rows(input, "edges");
        let samples: Vec<_> = rows(input, "edge_geometry")
            .into_iter()
            .filter(|s| selected_edges.contains(&s["edge"]))
            .collect();
        for (i, sample) in samples.iter().enumerate() {
            let (curve, range) = carrier(sample);
            records["curves"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":id("curve",i),"geometry":{"kind":"solved","value":curve}}));
            let mut ends = Vec::new();
            for key in ["start", "end"] {
                let position = sample[key].clone();
                let coordinate = serde_json::to_string(&point(&position)).unwrap();
                let next = vertices.len();
                let vertex = vertices.entry(coordinate).or_insert_with(|| {
                    records["points"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"id":id("point",next),"position":position}));
                    records["vertices"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"id":id("vertex",next),"point":id("point",next)}));
                    id("vertex", next)
                });
                ends.push(vertex.clone());
            }
            records["edges"].as_array_mut().unwrap().push(json!({"id":sample["edge"],"carrier":{"curve":id("curve",i),"param_range":range},"ends":{"start":ends[0],"end":ends[1]}}));
            let faces = rows(sample, "faces");
            for (j, face) in faces.iter().enumerate() {
                let co = id("coedge", i * 100 + j);
                boundaries
                    .entry(face.as_str().unwrap().to_owned())
                    .or_default()
                    .push(json!(co));
                records["coedges"].as_array_mut().unwrap().push(json!({"id":co,"owner_loop":format!("test:input-{index}:loop#{}", face.as_str().unwrap().replace('#', "_")),"edge":sample["edge"],"radial_next":id("coedge",i*100+(j+1)%faces.len()),"sense":"forward","pcurves":[]}));
            }
        }
        // Membership may be known even when no carrier was sampled. State free
        // edges explicitly rather than dropping the source's edge inventory.
        let unsampled_edges: Vec<_> = selected_edges
            .iter()
            .filter(|id| !samples.iter().any(|sample| sample["edge"] == **id))
            .cloned()
            .collect();
        for edge in &unsampled_edges {
            records["edges"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":edge,"carrier":{}}));
        }
        for face in rows(input, "faces") {
            let name = face.as_str().unwrap();
            let ring = format!("test:input-{index}:loop#{}", name.replace('#', "_"));
            let surface = format!("test:input-{index}:surface#{}", name.replace('#', "_"));
            let geometry = rows(input, "face_geometry")
                .into_iter()
                .find(|f| f["face"] == face);
            let shape = geometry
                .as_ref()
                .and_then(|f| f.get("surface").filter(|s| !s.is_null()).cloned())
                .or_else(|| infer_surface(wire, input, &face));
            // Membership survives even when the sampled boundary cannot establish
            // a carrier (for example a deliberately warped splitting face).
            let shape = shape.unwrap_or_else(|| json!({"kind":"unknown"}));
            let coedges = boundaries.remove(name).unwrap_or_default();
            records["surfaces"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":surface,"geometry":{"kind":"solved","value":shape}}));
            if !coedges.is_empty() {
                records["loops"].as_array_mut().unwrap().push(json!({"id":ring,"face":face,"boundary":{"kind":"ring","coedges":coedges,"vertex_uses":[]}}));
            }
            let owner = rows(input, "face_owners")
                .into_iter()
                .find(|o| o["face"] == face);
            let body_index = owner
                .as_ref()
                .and_then(|o| bodies.iter().position(|b| *b == o["body"]))
                .or_else(|| {
                    (bodies.len() == 1 && rows(input, "face_owners").is_empty()).then_some(0)
                });
            // Faces belong to shells through Face.shell; shell members hold only
            // wire edges, free vertices and SubD, not duplicate face references.
            records["faces"].as_array_mut().unwrap().push(json!({"id":face,"shell":body_index.map(|i| id("shell",i)).unwrap_or_else(|| id("shell",bodies.len())),"surface":surface,"sense":if geometry.as_ref().is_some_and(|g|g["reversed"]==true){"reversed"}else{"forward"},"loops":if coedges.is_empty() {json!({"kind":"partial_unspecified","loops":[]})} else {json!({"kind":"classified","outer":ring,"inner":[]})}}));
        }
        // Edges without face adjacency are explicit wire members, not orphan records.
        let wires: Vec<_> = samples
            .into_iter()
            .filter(|s| rows(s, "faces").is_empty())
            .map(|s| json!({"kind":"wire_edge","id":s["edge"]}))
            .collect();
        records["shells"][0]["members"]
            .as_array_mut()
            .unwrap()
            .extend(wires);
        records["shells"][0]["members"]
            .as_array_mut()
            .unwrap()
            .extend(
                unsampled_edges
                    .into_iter()
                    .map(|edge| json!({"kind":"wire_edge","id":edge})),
            );
        for arena in records
            .as_object_mut()
            .unwrap()
            .values_mut()
            .filter_map(Value::as_array_mut)
        {
            arena.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        }
        let key = json!([scope["definition"], {"kind":"state","value":position}]).to_string();
        if let Some(old) = fresh_at.insert(key, fresh.len()) {
            fresh[old] = None;
        }
        fresh.push(Some(json!({"id":id("evaluation",0),"scope":scope["definition"],"status":"current","of":{"kind":"state","value":position},"content":{"base":{"kind":"empty"},"delta":{"records":records,"removed":[],"names":[],"owners":bodies.iter().filter_map(|b| b.as_str().map(|id| (id.to_owned(), scope["definition"].clone()))).collect::<serde_json::Map<String, Value>>(),"members":{},"instance_bodies":[],"poses":[]}}})));
    }
    evaluations.retain(|e| !fresh_at.contains_key(&json!([e["scope"], e["of"]]).to_string()));
    evaluations.extend(fresh.into_iter().flatten());
    super::store_evaluations(wire, evaluations);
}

// Missing surfaces in old sampled rows come from the synthetic body's carriers.
// Prefer the carrier on which all samples lie; never replace an explicit surface.
fn infer_surface(wire: &Value, input: &Value, face: &Value) -> Option<Value> {
    let samples: Vec<_> = rows(input, "edge_geometry")
        .into_iter()
        .filter(|s| rows(s, "faces").contains(face))
        .collect();
    let points: Vec<_> = samples
        .iter()
        .flat_map(|s| [point(&s["start"]), point(&s["interior"]), point(&s["end"])])
        .collect();
    if points.is_empty() {
        return None;
    }
    // Two coaxial circular rims state a cylinder, not a nearby final-body plane.
    let circles: Vec<_> = samples
        .iter()
        .map(|s| carrier(s).0)
        .filter(|c| c["kind"] == "circle")
        .collect();
    if let [a, b] = circles.as_slice() {
        let axis = point(&a["axis"]);
        let delta = sub(point(&b["center"]), point(&a["center"]));
        let on_cylinder = a["radius"].as_f64().is_some_and(|radius| {
            points.iter().all(|p| {
                let radial = cross(sub(*p, point(&a["center"])), axis);
                (dot(radial, radial).sqrt() - radius).abs() < 1e-7
            })
        });
        if on_cylinder
            && a["radius"] == b["radius"]
            && dot(delta, delta) > 1e-12
            && dot(cross(delta, axis), cross(delta, axis)) < 1e-12
            && dot(
                cross(axis, point(&b["axis"])),
                cross(axis, point(&b["axis"])),
            ) < 1e-12
        {
            return Some(json!({"kind":"cylinder", "origin":a["center"],
                "axis":a["axis"], "ref_direction":a["ref_direction"], "radius":a["radius"]}));
        }
    }
    // A historical planar cap need not coincide with any final-body surface.
    // Derive its carrier from three non-collinear samples and check every sample.
    let origin = points[0];
    for a in &points {
        let x = sub(*a, origin);
        let x_len = dot(x, x).sqrt();
        if x_len < 1e-10 {
            continue;
        }
        for b in &points {
            let normal = cross(x, sub(*b, origin));
            let length = dot(normal, normal).sqrt();
            if length < 1e-10 {
                continue;
            }
            let normal = normal.map(|v| v / length);
            if points
                .iter()
                .all(|p| dot(sub(*p, origin), normal).abs() < 1e-7)
            {
                return Some(json!({"kind":"plane", "origin":xyz(origin),
                    "normal":xyz(normal), "u_axis":xyz(x.map(|v| v / x_len))}));
            }
        }
    }
    rows(&wire["geometry"], "surfaces")
        .into_iter()
        .filter_map(|s| {
            let g = s["geometry"]["value"].clone();
            if g["kind"] != "plane" {
                return None;
            }
            let origin = point(&g["origin"]);
            let normal = point(&g["normal"]);
            let error: f64 = points
                .iter()
                .map(|p| dot(sub(*p, origin), normal).abs())
                .sum();
            Some((error, g))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .filter(|(error, _)| *error < 1e-7)
        .map(|(_, g)| g)
}

/// Qualify historical labels once, before translating either selections or states.
/// Names and opaque native payloads are intentionally left as supplied by the test.
pub(super) fn qualify(wire: &mut Value) {
    let mut labels = BTreeMap::new();
    for state in rows(&wire["model"], "feature_input_topologies") {
        for (arena, kind) in [
            ("edges", "edge"),
            ("faces", "face"),
            ("vertices", "vertex"),
            ("bodies", "body"),
        ] {
            for id in rows(&state, arena) {
                if let Some(id) = id.as_str().filter(|s| !s.contains('#')) {
                    labels.insert(id.to_owned(), format!("test:historical:{kind}#{id}"));
                }
            }
        }
    }
    // Selection-only labels need the same qualification even when no state exists.
    fn selections(v: &Value, labels: &mut BTreeMap<String, String>) {
        match v {
            Value::Array(a) => {
                for v in a {
                    selections(v, labels);
                }
            }
            Value::Object(o) => {
                for (key, v) in o {
                    if ["name", "native", "codec"].contains(&key.as_str()) {
                        continue;
                    }
                    if let Some(kind) = match key.as_str() {
                        "edges" => Some("edge"),
                        "faces" => Some("face"),
                        "vertices" => Some("vertex"),
                        "bodies" => Some("body"),
                        _ => None,
                    } {
                        for id in v
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .filter(|s| !s.contains('#'))
                        {
                            labels
                                .entry(id.to_owned())
                                .or_insert_with(|| format!("test:historical:{kind}#{id}"));
                        }
                    }
                    selections(v, labels);
                }
            }
            _ => {}
        }
    }
    selections(wire, &mut labels);
    fn visit(v: &mut Value, labels: &BTreeMap<String, String>) {
        match v {
            Value::String(s) => {
                if let Some(id) = labels.get(s) {
                    *s = id.clone();
                }
            }
            Value::Array(a) => {
                for v in a {
                    visit(v, labels);
                }
            }
            Value::Object(o) => {
                for (k, v) in o {
                    if !["name", "native", "codec", "kind"].contains(&k.as_str()) {
                        visit(v, labels);
                    }
                }
            }
            _ => {}
        }
    }
    visit(wire, &labels);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_labels_do_not_rename_rollback_kinds() {
        let mut wire = json!({"model":{"feature_input_topologies":[{"faces":["end"]}]},
            "design":{"containers":[{"value":{"rollback":{"kind":"end"}}}]}});
        qualify(&mut wire);
        assert_eq!(
            wire["design"]["containers"][0]["value"]["rollback"]["kind"],
            "end"
        );
        assert_eq!(
            wire["model"]["feature_input_topologies"][0]["faces"][0],
            "test:historical:face#end"
        );
    }

    #[test]
    fn absent_samples_do_not_choose_a_final_body_plane() {
        let wire = json!({"geometry":{"surfaces":[{"geometry":{"value":{
            "kind":"plane", "origin":{"x":0.,"y":0.,"z":10.},
            "normal":{"x":0.,"y":0.,"z":1.}}}}]}});
        assert!(infer_surface(&wire, &json!({"edge_geometry":[]}), &json!("face")).is_none());
        let input = json!({"edge_geometry":[{"faces":["face"],
            "start":{"x":0.,"y":0.,"z":4.},
            "interior":{"x":1.,"y":0.,"z":4.},
            "end":{"x":2.,"y":0.,"z":4.}}]});
        assert!(infer_surface(&wire, &input, &json!("face")).is_none());
    }

    #[test]
    fn selection_only_labels_are_qualified_without_a_stored_input() {
        let mut wire = json!({"model":{"features":[{"name":"lower","edges":["lower"]}]}});
        qualify(&mut wire);
        assert_eq!(
            wire["model"]["features"][0]["edges"][0],
            "test:historical:edge#lower"
        );
        assert_eq!(wire["model"]["features"][0]["name"], "lower");
    }

    #[test]
    fn historical_labels_match_selections_without_renaming_display_names() {
        let mut wire = json!({"model": {"feature_input_topologies": [{"edges":["lower"],"faces":["wall"]}],
            "features":[{"name":"lower","selection":{"edges":["lower"],"faces":["wall"]}}]}});
        qualify(&mut wire);
        assert_eq!(wire["model"]["features"][0]["name"], "lower");
        assert_eq!(
            wire["model"]["features"][0]["selection"]["edges"][0],
            "test:historical:edge#lower"
        );
        assert_eq!(
            wire["model"]["feature_input_topologies"][0]["faces"][0],
            "test:historical:face#wall"
        );
    }

    #[test]
    fn input_states_use_the_position_before_the_feature_and_keep_all_bodies() {
        let mut wire = serde_json::to_value(cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
        wire["design"]["containers"] = json!([{"kind":"ordered","value":{"id":"test:design:container#1",
            "members":[{"kind":"feature","value":"test:design:feature#1"},{"kind":"feature","value":"test:design:feature#2"}]}}]);
        wire["design"]["scopes"] =
            json!([{"definition":"test:design:product#1","roots":["test:design:container#1"]}]);
        wire["design"]["evaluations"] = json!([]);
        translate(
            &mut wire,
            json!([{"input_of":"test:design:feature#2", "bodies":["test:design:body#1","test:design:body#2"]}]),
        );
        let evaluation = &wire["design"]["evaluations"][0];
        assert_eq!(
            evaluation["of"]["value"],
            json!({"kind":"after","value":{"kind":"feature","value":"test:design:feature#1"}})
        );
        let _: cadmpeg_ir::design::evaluation::Evaluation =
            serde_json::from_value(evaluation.clone()).unwrap();
        assert_eq!(
            evaluation["content"]["delta"]["records"]["bodies"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn captured_faces_record_their_owning_shell() {
        let mut wire = json!({"geometry":{"bodies":[]}, "design":{
            "containers":[{"kind":"ordered","value":{"id":"test:design:container#1",
                "members":[{"kind":"feature","value":"test:design:feature#1"}]}}],
            "scopes":[{"definition":"test:design:product#1","roots":["test:design:container#1"]}]}});
        translate(
            &mut wire,
            json!([{"input_of":"test:design:feature#1",
            "bodies":["test:design:body#1"],"faces":["test:design:face#1"],
            "face_geometry":[{"face":"test:design:face#1", "surface":{
                "kind":"plane","origin":xyz([0.,0.,0.]),
                "normal":xyz([0.,0.,1.]),"u_axis":xyz([1.,0.,0.])}}]}]),
        );
        let records = &wire["design"]["evaluations"][0]["content"]["delta"]["records"];
        assert_eq!(records["shells"][0]["members"], json!([]));
        assert_eq!(records["faces"][0]["id"], "test:design:face#1");
        assert_eq!(records["faces"][0]["shell"], records["shells"][0]["id"]);
        let _: cadmpeg_ir::document::Topology = serde_json::from_value(records.clone()).unwrap();
        let _: cadmpeg_ir::design::evaluation::Evaluation =
            serde_json::from_value(wire["design"]["evaluations"][0].clone()).unwrap();
    }

    #[test]
    fn closed_circle_follows_the_supplied_tangent() {
        let (curve, range) = carrier(&json!({"start":xyz([1.,0.,0.]),"end":xyz([1.,0.,0.]),
            "interior":xyz([-1.,0.,0.]),"tangent":xyz([0.,-1.,0.])}));
        assert_eq!(curve["axis"], xyz([0., 0., 1.]));
        assert_eq!(range, [0., std::f64::consts::TAU]);
    }
}

/// Captured B-reps state either a consumer's input or a producer's independent tool result.
pub(super) fn consumed_captures(wire: &mut Value, source: &Value) {
    let mut groups: BTreeMap<(String, bool, usize), Vec<Value>> = BTreeMap::new();
    for (capture_index, capture) in source
        .pointer("/model/history_bodies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        for (key, tool) in [("consumed_by", false), ("produced_by", true)] {
            if let Some(feature) = capture[key].as_str() {
                groups
                    .entry((
                        feature.to_owned(),
                        tool,
                        if tool { capture_index } else { 0 },
                    ))
                    .or_default()
                    .push({
                        let topology = capture["topology"].clone();
                        // The design layer expresses an earlier state using the same
                        // body identity, rather than a model-view state_of alias.
                        if let (Some(old), Some(current)) = (
                            topology.pointer("/body/id").and_then(Value::as_str),
                            capture.get("state_of").and_then(Value::as_str),
                        ) {
                            fn rename(value: &mut Value, old: &str, current: &str) {
                                match value {
                                    Value::String(id) if id.as_str() == old => {
                                        *id = current.to_owned()
                                    }
                                    Value::Array(rows) => {
                                        for row in rows {
                                            rename(row, old, current);
                                        }
                                    }
                                    Value::Object(fields) => {
                                        for row in fields.values_mut() {
                                            rename(row, old, current);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            let mut renamed = topology.clone();
                            rename(&mut renamed, old, current);
                            renamed
                        } else {
                            topology
                        }
                    });
            }
        }
    }
    let mut evaluations = rows(&wire["design"], "evaluations");
    for ((consumer, tool, capture_index), captures) in groups {
        let Some(container) = wire["design"]["containers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|container| {
                rows(&container["value"], "members")
                    .iter()
                    .any(|member| member["kind"] == "feature" && member["value"] == consumer)
            })
        else {
            continue;
        };
        let Some(scope) = wire["design"]["scopes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|scope| rows(scope, "roots").contains(&container["value"]["id"]))
        else {
            continue;
        };
        let mut records = serde_json::to_value(cadmpeg_ir::document::Topology::default()).unwrap();
        let mut owners = serde_json::Map::new();
        for mut capture in captures {
            let body = capture["body"].take();
            capture.as_object_mut().unwrap().remove("body");
            owners.insert(
                body["id"].as_str().unwrap().to_owned(),
                scope["definition"].clone(),
            );
            capture["bodies"] = json!([body]);
            for (arena, additions) in capture.as_object().unwrap() {
                let Some(additions) = additions.as_array() else {
                    continue;
                };
                let target = records
                    .as_object_mut()
                    .unwrap()
                    .entry(arena.clone())
                    .or_insert_with(|| json!([]));
                for row in additions {
                    if !target
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|existing| existing["id"] == row["id"])
                    {
                        target.as_array_mut().unwrap().push(row.clone());
                    }
                }
                target
                    .as_array_mut()
                    .unwrap()
                    .sort_by_key(|row| row["id"].as_str().unwrap_or_default().to_owned());
            }
        }
        let mut delta =
            serde_json::to_value(cadmpeg_ir::design::evaluation::StateDelta::default()).unwrap();
        delta["records"] = records;
        delta["owners"] = json!(owners);
        let members = rows(&container["value"], "members");
        let at = members
            .iter()
            .position(|member| member["kind"] == "feature" && member["value"] == consumer)
            .unwrap();
        let position = if at == 0 {
            json!({"kind":"start","value":container["value"]["id"]})
        } else {
            json!({"kind":"after","value":members[at-1]})
        };
        let of = if tool {
            json!({"kind":"tool","value":consumer})
        } else {
            json!({"kind":"state","value":position})
        };
        let identity = consumer.replace('#', "_");
        let evaluation_id = if tool {
            format!("test:produced:evaluation#{identity}_{capture_index}")
        } else {
            format!("test:consumed:evaluation#{identity}")
        };
        evaluations.retain(|evaluation| {
            if tool {
                evaluation["id"] != evaluation_id
                    && !(evaluation["scope"] == scope["definition"]
                        && evaluation["of"] == of
                        && (evaluation["id"]
                            .as_str()
                            .is_some_and(|id| id.starts_with("test:legacy-output-"))
                            || evaluation.get("native_ref").is_some()))
            } else {
                evaluation["id"] != evaluation_id
                    && (evaluation["scope"] != scope["definition"] || evaluation["of"] != of)
            }
        });
        evaluations.push(json!({"id":evaluation_id,
            "scope":scope["definition"],"of":of,"status":"current",
            "content":{"base":{"kind":"empty"},"delta":delta}}));
    }
    super::store_evaluations(wire, evaluations);
}

#[cfg(test)]
mod consumed_capture_tests {
    use super::*;

    #[test]
    fn produced_captures_keep_independent_tool_evaluations() {
        let producer = "test:design:feature#base";
        let scope = "test:design:product-definition#1";
        let container = "test:design:container#1";
        let mut wire = json!({"design":{
            "containers":[{"kind":"ordered","value":{"id":container,"members":[{"kind":"feature","value":producer}]}}],
            "scopes":[{"definition":scope,"roots":[container]}],"evaluations":[]}});
        let capture = |id: &str| {
            json!({"produced_by":producer,
            "topology":{"body":{"id":id,"kind":"solid"}}})
        };
        let source = json!({"model":{"history_bodies":[
            capture("test:geometry:body#a"),capture("test:geometry:body#b")]}});
        consumed_captures(&mut wire, &source);
        let evaluations = wire["design"]["evaluations"].clone();
        assert_eq!(evaluations.as_array().unwrap().len(), 2);
        for evaluation in evaluations.as_array().unwrap() {
            assert_eq!(evaluation["of"], json!({"kind":"tool","value":producer}));
            let _: cadmpeg_ir::design::evaluation::Evaluation =
                serde_json::from_value(evaluation.clone()).unwrap();
        }
        consumed_captures(&mut wire, &source);
        assert_eq!(wire["design"]["evaluations"], evaluations);
    }

    #[test]
    fn consumed_snapshots_keep_distinct_bodies_before_the_consumer() {
        let consumer = "test:design:feature#split";
        let scope = "test:design:product-definition#1";
        let container = "test:design:container#1";
        let mut wire = json!({"geometry":{"bodies":[{"id":"test:geometry:body#final","kind":"solid"}]},
            "design":{"containers":[{"kind":"ordered","value":{"id":container,"members":[{"kind":"feature","value":consumer}]}}],
            "scopes":[{"definition":scope,"roots":[container]}], "evaluations":[]}});
        let capture =
            |id: &str| json!({"consumed_by":consumer,"topology":{"body":{"id":id,"kind":"solid"}}});
        let source = json!({"model":{"history_bodies":[capture("test:geometry:body#a"),
            capture("test:geometry:body#a"),capture("test:geometry:body#b")]}});
        consumed_captures(&mut wire, &source);
        let evaluation = &wire["design"]["evaluations"][0];
        assert_eq!(
            evaluation["of"],
            json!({"kind":"state","value":{"kind":"start","value":container}})
        );
        let _: cadmpeg_ir::design::evaluation::Evaluation =
            serde_json::from_value(evaluation.clone()).unwrap();
        let delta = &evaluation["content"]["delta"];
        let _: cadmpeg_ir::design::evaluation::StateDelta =
            serde_json::from_value(delta.clone()).unwrap();
        assert_eq!(delta["records"]["bodies"].as_array().unwrap().len(), 2);
        assert_eq!(delta["owners"].as_object().unwrap().len(), 2);
        assert!(delta["records"]["bodies"]
            .as_array()
            .unwrap()
            .iter()
            .all(|body| body["id"] != "test:geometry:body#final"));
    }
}

#[cfg(test)]
mod plane_cap_regression {
    use super::*;

    #[test]
    fn sampled_cap_can_be_absent_from_final_surfaces() {
        let wire = json!({"geometry":{"surfaces":[]}});
        let input = json!({"edge_geometry":[
            {"faces":["cap"], "start":xyz([0.,0.,8.]),
             "interior":xyz([5.,0.,8.]), "end":xyz([10.,0.,8.])},
            {"faces":["cap"], "start":xyz([10.,0.,8.]),
             "interior":xyz([10.,5.,8.]), "end":xyz([10.,10.,8.])}
        ]});
        let surface = infer_surface(&wire, &input, &json!("cap")).unwrap();
        assert_eq!(surface["kind"], "plane");
        assert_eq!(surface["origin"]["z"], 8.);
        assert_eq!(surface["normal"], xyz([0., 0., 1.]));
    }
}
