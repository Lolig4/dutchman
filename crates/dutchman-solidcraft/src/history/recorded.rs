//! The recorded bodies around each feature, in the form the history mapping reads them.
//!
//! The design layer keeps the states of a history as differences. The mapping asks for whole
//! bodies: which ones a feature made, changed or consumed, and where every body stood after it.
//! [`attach`] reads the states once and adds the answers to the JSON view of the model.

use dutchman_core::design_history::states::measures::StoredStep;
use dutchman_core::design_history::states::{RecordedBody, StateIndex};
use serde_json::{json, Map, Value};

/// The property of a feature whose states before and after are stored and the same.
pub(super) const UNCHANGED: &str = "recorded_unchanged";

/// The number of a record in its stored history, the same in every state: what its id ends in.
pub(super) fn slot(id: &str) -> Option<u64> {
    let digits = id.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    id.get(digits..)?.parse().ok()
}

/// The mark of a recorded body whose number is that of another body in the state after its step.
pub(super) const ANOTHER_SLOT: &str = "slot_of_another";

/// Whether the state `after` a step holds another body under the number of the body `id`, and not
/// that body: an imported body has the numbers of its own file, which the design's bodies have too.
fn slot_of_another(id: &str, after: &StoredStep) -> bool {
    let number = slot(id);
    after.bodies.iter().all(|body| body.id != id)
        && after
            .bodies
            .iter()
            .any(|body| number.is_some() && slot(&body.id) == number)
}

/// How far from its plane a flat spline surface may be, in millimetres, and how far its parts may
/// turn from each other.
const FLAT: f64 = 1e-6;

/// Gives each surface of `topology` recorded as a spline swept along a straight way the spline
/// surface that is: the spline's poles, and the same a whole sweep further.
fn solve_extrusions(topology: &mut Value) {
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

/// The spline surface that `curve`, over the whole of its `interval`, sweeps along `direction`.
/// An interval of the negative parameters is the curve run backwards.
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
    let over = |[from, to]: [f64; 2]| *interval == json!([from, to]);
    let backwards = over([-domain[1], -domain[0]]);
    if periodic || !backwards && !over(domain) {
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

/// Gives each surface of `topology` recorded as a spline surface that is flat the plane it lies
/// in: the source sweeps a straight line along a path into one, and the walls beside it are planes.
fn flatten(topology: &mut Value) {
    let surfaces = topology.get_mut("surfaces").and_then(Value::as_array_mut);
    for surface in surfaces.into_iter().flatten() {
        let flat = surface.pointer("/geometry/value").and_then(plane_of);
        if let (Some(flat), Some(surface)) = (flat, surface.as_object_mut()) {
            surface.insert("geometry".to_owned(), flat);
        }
    }
}

/// The plane the spline surface `value` lies in, with its normal, when all its poles do.
fn plane_of(value: &Value) -> Option<Value> {
    type V3 = [f64; 3];
    let pair = |f: fn(f64, f64) -> f64, [a, b, c]: V3, [d, e, g]: V3| [f(a, d), f(b, e), f(c, g)];
    let minus = |a: V3, b: V3| pair(|a, b| a - b, a, b);
    let dot = |a: V3, b: V3| pair(|a, b| a * b, a, b).iter().sum::<f64>();
    let cross = |[a, b, c]: V3, [d, e, f]: V3| [b * f - c * e, c * d - a * f, a * e - b * d];
    let unit = |a: V3| {
        let size = dot(a, a).sqrt();
        (size > FLAT).then(|| a.map(|part| part / size))
    };
    if value.get("kind")?.as_str()? != "nurbs" {
        return None;
    }
    let pole = |pole: &Value| -> Option<V3> {
        // A pole of no or of negative weight can lie in the plane of a surface that leaves it.
        if pole
            .get("weight")
            .is_some_and(|weight| weight.as_f64().is_none_or(|weight| weight <= 0.0))
        {
            return None;
        }
        let at = pole.get("point").unwrap_or(pole);
        Some([
            at.get("x")?.as_f64()?,
            at.get("y")?.as_f64()?,
            at.get("z")?.as_f64()?,
        ])
    };
    let rows = value.pointer("/poles/rows")?.as_array()?;
    let net: Vec<Vec<V3>> = rows
        .iter()
        .map(|row| row.as_array()?.iter().map(pole).collect())
        .collect::<Option<_>>()?;
    // The cells of the net add up to the area it covers, turned as the surface is.
    let mut area = [0.0; 3];
    let mut size = 0.0;
    for (row, next) in net.iter().zip(net.iter().skip(1)) {
        let cells = row.windows(2).zip(next.windows(2));
        for (near, far) in cells {
            let ([a, b], [c, d]) = (near, far) else {
                return None;
            };
            let cell = cross(minus(*d, *a), minus(*b, *c));
            area = pair(|a, b| a + b, area, cell);
            size += dot(cell, cell).sqrt();
        }
    }
    // One folded over itself has no side of its own.
    if dot(area, area).sqrt() < (1.0 - FLAT) * size {
        return None;
    }
    let mut normal = unit(area)?;
    let origin = *net.first()?.first()?;
    let mut poles = net.iter().flatten();
    if !poles.all(|p| dot(minus(*p, origin), normal).abs() <= FLAT) {
        return None;
    }
    if value.get("normal_reversed").and_then(Value::as_bool) == Some(true) {
        normal = normal.map(|part| -part);
    }
    let mut ways = net.iter().flatten().map(|p| minus(*p, origin));
    let along = unit(ways.find(|way| dot(*way, *way).sqrt() > FLAT)?)?;
    let row = |[x, y, z]: V3| json!({"x": x, "y": y, "z": z});
    Some(json!({"kind": "solved", "value": {
        "kind": "plane", "origin": row(origin), "normal": row(normal), "u_axis": row(along)}}))
}

/// One recorded body as a row of `history_bodies`: `key` names the feature that `produced_by`
/// or `consumed_by` it.
fn row(body: &RecordedBody, key: &str, feature: &str, ends: bool) -> Option<Value> {
    let mut topology = serde_json::to_value(&body.records).ok()?;
    let fields = topology.as_object_mut()?;
    let own = fields.remove("bodies")?.as_array()?.first()?.clone();
    fields.insert("body".to_owned(), own);
    solve_extrusions(&mut topology);
    flatten(&mut topology);
    let mut row = json!({
        "id": format!("recorded:{key}:{feature}:{}", body.id),
        "state": {"identifier": body.state},
        "evaluation": body.evaluation,
        "topology": topology,
    });
    let fields = row.as_object_mut()?;
    fields.insert(key.to_owned(), json!(feature));
    if ends {
        fields.insert("state_of".to_owned(), json!(body.id));
    }
    Some(row)
}

/// The row of a body the cut `feature` left nothing of: a result without faces, in the state
/// `after` the step. The states themselves do not hold such a body any more.
fn emptied(body: &RecordedBody, after: Option<usize>, feature: &str) -> Option<Value> {
    let own = body.records.bodies.first()?.clone();
    let nothing = RecordedBody {
        id: body.id.clone(),
        evaluation: None,
        state: after.or(body.state.checked_add(1))?,
        records: cadmpeg_ir::document::Topology {
            bodies: vec![own],
            ..Default::default()
        },
    };
    let mut row = row(&nothing, "produced_by", feature, false)?;
    row.get_mut("topology")?
        .as_object_mut()?
        .insert("faces".to_owned(), json!([]));
    Some(row)
}

/// Where each body of `step` stands: the entries `slot:x,y,z` and the slots with an exact box.
fn centers(step: &StoredStep) -> Option<(String, String)> {
    let mut entries = Vec::new();
    for body in &step.bodies {
        let slot = slot(&body.id)?;
        let bounds = body.bounds.as_ref()?;
        // The box that is known to contain the body can be far larger than it: the body's middle
        // is that of the box it reaches.
        let (low, high) = bounds.inner.unwrap_or(bounds.outer);
        let at: Vec<String> = low
            .iter()
            .zip(high)
            .map(|(low, high)| f64::midpoint(*low, high).to_string())
            .collect();
        let exact = crate::verify::states::exact_box(bounds).is_some();
        entries.push((slot, at.join(","), exact));
    }
    entries.sort_by_key(|(slot, ..)| *slot);
    let exact: Vec<String> = entries
        .iter()
        .filter(|(.., exact)| *exact)
        .map(|(slot, ..)| slot.to_string())
        .collect();
    let all: Vec<String> = entries
        .iter()
        .map(|(slot, at, _)| format!("{slot}:{at}"))
        .collect();
    Some((all.join(";"), exact.join(",")))
}

/// Whether the decoder says that the profile of the extrude `feature` names curves its sketch
/// does not hold, or that bound no region of it: such a pick stays native, or reads without them.
pub(super) fn lost_curves(feature: &Value, losses: &[dutchman_core::Loss]) -> bool {
    super::operation_kind(feature) == Some("extrude")
        && losses.iter().any(|loss| {
            // The code for an unresolved region covers other reasons too: only its text tells.
            loss.code.as_deref().is_some_and(|code| {
                code.ends_with("feature.profile-region-identities-stale")
                    || code.contains("feature.profile-")
                        && ["does not hold", "match no unique region"]
                            .iter()
                            .any(|text| loss.detail.contains(text))
            }) && super::base::names_feature(loss, feature)
        })
}

/// Adds to the JSON `model` the recorded bodies around each feature as `history_bodies`, and to
/// each feature the slots it changed (`affected_bodies`) and where the bodies stood after it
/// (`body_centers`), which `step` reads. What the source does not record is left out. An extrude
/// whose profile names curves its sketch lost, as `losses` say, is marked
/// (`profile_from_bodies`) once the bodies after it are recorded.
pub(super) fn attach(
    model: &mut Value,
    states: &StateIndex<'_>,
    ends: &dyn Fn(&str) -> bool,
    step: &mut dyn FnMut(&str) -> Option<StoredStep>,
    losses: &[dutchman_core::Loss],
) {
    let mut bodies = Vec::new();
    let mut lost = super::lost_bodies::LostBodies::new(states.moved_bodies());
    let features = model.get_mut("features").and_then(Value::as_array_mut);
    for feature in features.into_iter().flatten() {
        let Some(id) = feature.get("id").and_then(Value::as_str).map(str::to_owned) else {
            continue;
        };
        // A state the reader does not vouch for says nothing about the step.
        let Some(after) = step(&id) else {
            continue;
        };
        let mut properties: Map<String, Value> = Map::new();
        if let Some(recorded) = states.recorded(&id) {
            let incomplete = lost.follow(feature, &recorded);
            let mut slots: Vec<u64> = recorded
                .before
                .iter()
                .chain(&recorded.after)
                .filter_map(|body| slot(&body.id))
                .collect();
            slots.sort_unstable();
            slots.dedup();
            if !slots.is_empty() {
                let list: Vec<String> = slots.iter().map(u64::to_string).collect();
                properties.insert("affected_bodies".to_owned(), json!(list.join(",")));
            }
            if slots.is_empty() && after.complete && !after.may_be_short && incomplete.is_none() {
                properties.insert("transition_geometry".to_owned(), json!("unchanged"));
            }
            if !recorded.after.is_empty() && lost_curves(feature, losses) {
                properties.insert("profile_from_bodies".to_owned(), json!("deleted_curves"));
            }
            if let Some(why) = &incomplete {
                properties.insert(super::lost_bodies::INCOMPLETE.to_owned(), json!(why));
            }
            // Both states are stored, and no body differs between them.
            if recorded.before.is_empty() && recorded.after.is_empty() && incomplete.is_none() {
                properties.insert(UNCHANGED.to_owned(), json!("true"));
            }
            // What a join takes in is gone after it.
            let join = super::operation(feature).get("op").and_then(Value::as_str) == Some("join");
            let gone: Vec<String> = recorded
                .before
                .iter()
                .filter(|body| recorded.after.iter().all(|left| left.id != body.id))
                .filter_map(|body| slot(&body.id).map(|slot| slot.to_string()))
                .collect();
            if join && !gone.is_empty() {
                properties.insert("consumed_bodies".to_owned(), json!(gone.join(",")));
            }
            let removes = matches!(
                super::operation(feature).get("op").and_then(Value::as_str),
                Some("cut" | "intersect")
            );
            if removes {
                let state = recorded.after.first().map(|body| body.state);
                let gone = recorded
                    .before
                    .iter()
                    .filter(|body| recorded.after.iter().all(|left| left.id != body.id));
                bodies.extend(gone.filter_map(|body| emptied(body, state, &id)));
            }
            for (key, side) in [
                ("consumed_by", &recorded.before),
                ("produced_by", &recorded.after),
            ] {
                bodies.extend(side.iter().filter_map(|body| {
                    let mut row = row(body, key, &id, ends(&body.id))?;
                    if key == "produced_by" && slot_of_another(&body.id, &after) {
                        row.as_object_mut()?
                            .insert(ANOTHER_SLOT.to_owned(), json!(true));
                    }
                    Some(row)
                }));
            }
        }
        if let Some((all, exact)) = centers(&after) {
            properties.insert("body_centers".to_owned(), json!(all));
            properties.insert("body_centers_exact".to_owned(), json!(exact));
        }
        let Some(fields) = feature.as_object_mut().filter(|_| !properties.is_empty()) else {
            continue;
        };
        let own = fields
            .entry("source_properties")
            .or_insert_with(|| json!({}));
        for (name, value) in properties {
            if let Some(own) = own.as_object_mut() {
                own.entry(name).or_insert(value);
            }
        }
    }
    if let Some(fields) = model.as_object_mut().filter(|_| !bodies.is_empty()) {
        fields.insert("history_bodies".to_owned(), Value::Array(bodies));
    }
}

#[cfg(test)]
mod tests {
    use super::{centers, flatten, lost_curves, slot, solve_extrusions};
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
        solve_extrusions(&mut read);
        let arch = &read["surfaces"][1]["geometry"]["value"];
        assert_eq!(
            (&arch["u_degree"], &arch["v_degree"]),
            (&json!(2), &json!(1))
        );
        assert_eq!(arch["poles"]["rows"][1][0], at(1.0, 2.0));
        assert_eq!(arch["poles"]["rows"][1][1]["point"]["z"], 7.0);
        assert_eq!(read["surfaces"][0], topology([0.0, 1.0], "")["surfaces"][0]);
        let mut read = topology([-1.0, 0.0], "extrusion");
        solve_extrusions(&mut read);
        let arch = &read["surfaces"][1]["geometry"]["value"];
        assert_eq!(arch["u_knots"], json!([-1.0, -1.0, -1.0, 0.0, 0.0, 0.0]));
        assert_eq!(arch["poles"]["rows"][0][0], at(2.0, 0.0));
        assert_eq!(arch["poles"]["rows"][2][0], at(0.0, 0.0));
        // A part of the curve, and another way of making a surface.
        for kept in [
            topology([0.0, 0.5], "extrusion"),
            topology([0.0, 1.0], "sweep"),
        ] {
            let mut read = kept.clone();
            solve_extrusions(&mut read);
            assert_eq!(read, kept);
        }
    }

    #[test]
    fn a_bodys_middle_is_that_of_the_box_it_reaches() {
        use dutchman_core::design_history::states::measures::{
            MeasuredBody, StoredBox, StoredStep,
        };
        let of = |outer, inner| {
            centers(&StoredStep {
                bodies: vec![MeasuredBody {
                    id: "recorded:body#4".to_owned(),
                    bounds: Some(StoredBox { outer, inner }),
                    faces: None,
                    shown: None,
                    volume: None,
                    centroid: None,
                    pieces: 1,
                    as_it_ends: false,
                }],
                ..StoredStep::default()
            })
            .unwrap()
        };
        let body = ([0.0; 3], [10.0, 20.0, 30.0]);
        let loose = ([0.0; 3], [10.0, 60.0, 30.0]);
        let slot = slot("recorded:body#4").unwrap();
        let (middle, far) = (format!("{slot}:5,10,15"), format!("{slot}:5,30,15"));
        assert_eq!(of(body, Some(body)), (middle.clone(), slot.to_string()));
        assert_eq!(of(loose, Some(body)), (middle, String::new()));
        assert_eq!(of(loose, None), (far, String::new()));
    }

    #[test]
    fn a_flat_spline_surface_is_read_as_its_plane() {
        // A strip that bends within the plane z = y, and one pole of it lifted out by `off`.
        let strip = |off: f64, reversed: bool, weight: f64| {
            let at = |x: f64, y: f64, off: f64| json!({"point": {"x": x, "y": y, "z": y + off}, "weight": weight});
            json!({"surfaces": [{"id": "strip", "geometry": {"kind": "solved", "value": {
                "kind": "nurbs", "u_degree": 2, "v_degree": 1, "normal_reversed": reversed,
                "poles": {"kind": "rational", "rows": [
                    [at(0.0, 0.0, 0.0), at(0.0, 2.0, 0.0)],
                    [at(3.0, 1.0, off), at(3.0, 3.0, 0.0)],
                    [at(6.0, 0.0, 0.0), at(6.0, 2.0, 0.0)]]}}}}]})
        };
        for (reversed, side) in [(false, 1.0), (true, -1.0)] {
            let mut read = strip(0.0, reversed, 1.0);
            flatten(&mut read);
            let plane = &read["surfaces"][0]["geometry"]["value"];
            assert_eq!(plane["kind"], "plane");
            let part = |key: &str| plane["normal"][key].as_f64().unwrap() * side;
            let half = 0.5f64.sqrt();
            assert!((part("y") + half).abs() < 1e-12 && (part("z") - half).abs() < 1e-12);
            assert!(part("x").abs() < 1e-12);
        }
        for kept in [strip(1e-3, false, 1.0), strip(0.0, false, -1.0)] {
            let mut read = kept.clone();
            flatten(&mut read);
            assert_eq!(read, kept);
        }
    }

    #[test]
    fn a_body_of_another_file_does_not_stand_for_the_one_with_its_number() {
        let body = |id: &str| dutchman_core::design_history::states::measures::MeasuredBody {
            id: id.to_owned(),
            bounds: None,
            faces: None,
            shown: None,
            volume: None,
            centroid: None,
            pieces: 1,
            as_it_ends: false,
        };
        let after = super::StoredStep {
            bodies: vec![body("design:body#1"), body("design:body#2")],
            counted: true,
            complete: true,
            may_be_short: false,
        };
        assert!(super::slot_of_another("import:body#1", &after));
        assert!(!super::slot_of_another("design:body#1", &after));
        assert!(!super::slot_of_another("import:body#3", &after));
    }

    #[test]
    fn a_body_a_cut_leaves_nothing_of_stays_on_record_without_faces() {
        let own = json!({"id": "test:brep:body#4", "kind": "solid"});
        let body = super::RecordedBody {
            id: "test:brep:body#4".to_owned(),
            evaluation: None,
            state: 6,
            records: cadmpeg_ir::document::Topology {
                bodies: vec![serde_json::from_value(own).unwrap()],
                ..Default::default()
            },
        };
        let row = super::emptied(&body, None, "cut").unwrap();
        assert_eq!(row["produced_by"], "cut");
        assert_eq!(row["state"]["identifier"], 7);
        assert_eq!(row["topology"]["body"]["id"], "test:brep:body#4");
        assert_eq!(row["topology"]["faces"], json!([]));
        let row = super::emptied(&body, Some(9), "cut").unwrap();
        assert_eq!(row["state"]["identifier"], 9);
    }

    #[test]
    fn only_a_profile_loss_that_names_the_extrude_says_it_lost_curves() {
        let extrude = |kind: &str| {
            json!({"id": "f#4", "definition": {"kind": "operation",
            "value": {"kind": kind, "value": {}}}})
        };
        let loss = |code: &str, detail: &str| dutchman_core::Loss {
            severity: dutchman_core::Severity::Degraded,
            subject: code.to_owned(),
            code: Some(code.to_owned()),
            detail: detail.to_owned(),
            stage: dutchman_core::Stage::Decode,
        };
        let unresolved = "f3d/feature.profile-region-unresolved";
        let lost = "Feature f#4 keeps its profile as a native pick: its curve selections name the curve identities {7}, which its Sketch does not hold.";
        assert!(lost_curves(&extrude("extrude"), &[loss(unresolved, lost)]));
        assert!(!lost_curves(&extrude("revolve"), &[loss(unresolved, lost)]));
        assert!(!lost_curves(
            &extrude("extrude"),
            &[loss("f3d/history.other", lost)]
        ));
        let stale = loss(
            "f3d/feature.profile-region-identities-stale",
            "Feature f#4 uses the atomic regions certified by its stored Cut transition because its region selection contains stale curve identities.",
        );
        assert!(lost_curves(&extrude("extrude"), &[stale]));
        let rings = "Feature f#4 keeps its profile as a native pick: its boundary rings match no unique region.";
        assert!(lost_curves(&extrude("extrude"), &[loss(unresolved, rings)]));
        for other in [
            "Feature f#41 keeps its profile as a native pick: its curve selections name the curve identities {7}, which its Sketch does not hold.",
            "Feature f#4 keeps its profile as a native pick: its sketch is not stored.",
        ] {
            assert!(!lost_curves(&extrude("extrude"), &[loss(unresolved, other)]));
        }
    }

    #[test]
    fn a_slot_is_the_number_an_id_ends_in() {
        assert_eq!(slot("f3d:brep:entity#12"), Some(12));
        assert_eq!(slot("part@f3d:brep:entity#h4-7"), Some(7));
        assert_eq!(slot("body"), None);
    }
}
