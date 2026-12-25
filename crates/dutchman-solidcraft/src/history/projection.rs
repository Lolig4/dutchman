//! Sketch curves the source projected from a face of the model, written as SolidCraft's own
//! projection of that face, which follows it when the design changes.
//!
//! The source records one face projection per face, with the sketch entities it made. The curves
//! stay the ones written from the source's own geometry. What is added is a link per record:
//! the face they came from, by a point on it, and each curve's persistent edge name, both read
//! from SolidCraft after it projects that face on a replay. Nothing is linked unless every
//! projected curve of the sketch is an edge of such a face with a name, the sketch solves as
//! before and every step that uses the sketch still gives the same bodies.
//!
//! Where no one face has them all, or SolidCraft names not every edge of it, single edges are
//! linked instead: those SolidCraft also names in a projection of their face. A link owns its
//! points, so each is a construction line of its own, and the points of the drawn reference lines
//! are tied to them. A line with no edge of its own (one side made of several edges, or an edge
//! without a name) follows through its ends, so every end has to be on a linked line.

use std::collections::{BTreeMap, BTreeSet};

use cadmpeg_ir::CadIr;
use serde_json::{json, Value};

use super::History;

/// How close (mm) an edge must run to a projected curve.
const NEAR: f64 = 1e-5;

/// Sine of the angle within which a face's normal is along the sketch's.
const PARALLEL: f64 = 1e-6;

/// Relative volume difference of a step's bodies that counts as unchanged.
const SAME_VOLUME: f64 = 1e-6;

/// A written sketch that holds curves the source projected.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pending {
    /// The written sketch feature.
    pub sketch: u64,
    /// Its projected curves, by their written ids, one group per projected face.
    pub faces: Vec<Vec<String>>,
    /// Projected source entities that became no single curve.
    pub missing: usize,
    /// Every written curve that projected entities became.
    pub curves: Vec<String>,
    /// Every written point that projected entities became.
    pub points: Vec<String>,
}

/// The sketch entities of each projection onto a sketch plane, by their ids (Fusion's
/// derivation records, one per projected face). A source that only includes or intersects
/// geometry is not one.
pub(crate) fn projections(ir: &CadIr) -> Vec<BTreeSet<String>> {
    let Some(space) = ir.native.namespace_any("f3d") else {
        return Vec::new();
    };
    let rows: Vec<Value> = space
        .arenas()
        .iter()
        .filter(|(name, _)| name.as_str() == "sketch_derivations")
        .flat_map(|(_, records)| records.iter())
        .filter_map(|record| serde_json::to_value(record).ok())
        .collect();
    let entities: BTreeMap<&str, &str> = ir
        .design
        .sketch_entities
        .iter()
        .filter_map(|e| Some((e.native_ref.as_ref()?.as_str(), e.id.as_str())))
        .collect();
    grouped(&rows, &entities)
}

/// The entities of each projecting record of `rows`; `entities` names them by native record.
fn grouped(rows: &[Value], entities: &BTreeMap<&str, &str>) -> Vec<BTreeSet<String>> {
    rows.iter()
        .filter(|row| {
            row.get("projected").and_then(Value::as_bool) == Some(true)
                && matches!(row.get("kind").and_then(Value::as_u64), Some(1 | 3))
        })
        .filter_map(|row| row.get("result_refs").and_then(Value::as_array))
        .map(|refs| {
            refs.iter()
                .filter_map(|r| entities.get(r.as_str()?).map(|id| (*id).to_owned()))
                .collect()
        })
        .collect()
}

/// The commands that show the sketch `id` and the faces and edges of the bodies after it.
pub(crate) type Runner<'a> =
    dyn FnMut(&History, &[u64], &[Value]) -> Result<Vec<Value>, String> + 'a;

/// A pending sketch on its way to being linked.
struct Job {
    /// The sketch's place among the history's features.
    at: usize,
    pending: Pending,
    /// The sketch and the features that use it.
    steps: Vec<u64>,
    /// The sketch as drawn, and with its projected geometry fixed.
    drawn: Value,
    fixed: Value,
    /// The sketch and its consumers as drawn, and how free the fixed sketch is.
    before: Observed,
    held_dof: Option<u64>,
    /// The constraints its link added.
    ties: usize,
    /// Why it is not linked.
    why: Option<String>,
}

/// Links the projected curves of every pending sketch that can be linked without changing any
/// step, and says which sketches stay fixed. `run` runs a script on the history up to the last
/// of the given features.
///
/// All sketches are tried together, in one replay each as drawn, fixed and linked. Those that
/// fail are tried again one by one, on top of the ones kept.
pub(crate) fn link(history: &mut History, run: &mut Runner<'_>) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for pending in std::mem::take(&mut history.projections) {
        let feature = history
            .features
            .iter()
            .enumerate()
            .find(|(_, f)| f.get("id").and_then(Value::as_u64) == Some(pending.sketch));
        if let Some((at, feature)) = feature {
            let steps = std::iter::once(pending.sketch)
                .chain(consumers(history, pending.sketch))
                .collect::<Vec<u64>>();
            found.push((at, feature.clone(), pending, steps));
        }
    }
    let mut kept = Vec::new();
    let all: Vec<&[u64]> = found
        .iter()
        .map(|(_, _, _, steps)| steps.as_slice())
        .collect();
    let drawn = observe_all(history, &all, run);
    let mut jobs = Vec::new();
    for ((at, drawn_feature, pending, steps), before) in found.into_iter().zip(drawn) {
        // One sketch's trouble must not take the others with it.
        match before.or_else(|_| observe(history, &steps, run)) {
            Ok(before) => jobs.push(Job {
                at,
                pending,
                steps,
                fixed: drawn_feature.clone(),
                drawn: drawn_feature,
                before,
                held_dof: None,
                ties: 0,
                why: None,
            }),
            Err(why) => kept.push((at, why)),
        }
    }
    let again = hold_all(history, &mut jobs, run);
    let mut again_linked = link_all(history, &mut jobs, &again, run);
    again_linked.extend(again);
    again_linked.sort_unstable();
    for &k in &again_linked {
        if let Some(job) = jobs.get_mut(k) {
            keep_sketch(history, job, run);
        }
    }
    if !again_linked.is_empty() {
        confirm(history, &mut jobs, run);
    }
    kept.extend(
        jobs.into_iter()
            .filter_map(|job| job.why.map(|why| (job.at, why))),
    );
    kept.sort_by_key(|(at, _)| *at);
    kept.into_iter()
        .map(|(at, why)| {
            let name = history
                .features
                .get(at)
                .and_then(|f| f.get("name")?.as_str());
            (name.unwrap_or_default().to_owned(), why)
        })
        .collect()
}

fn put(history: &mut History, at: usize, feature: &Value) {
    if let Some(place) = history.features.get_mut(at) {
        *place = feature.clone();
    }
}

fn stays_free(why: &str) -> String {
    format!("its reference curves stay free to move: {why}")
}

fn stays_fixed(why: &str) -> String {
    format!("its reference curves are written fixed: {why}")
}

/// Fixes every sketch's projected geometry and keeps that where it changes nothing; gives the
/// sketches to try one by one.
fn hold_all(history: &mut History, jobs: &mut [Job], run: &mut Runner<'_>) -> Vec<usize> {
    for job in jobs.iter_mut() {
        match history.features.get_mut(job.at) {
            Some(feature) => {
                if let Err(why) = hold(feature, &job.pending) {
                    job.why = Some(why);
                    put(history, job.at, &job.drawn);
                }
            }
            None => job.why = Some("the written sketch is malformed".to_owned()),
        }
    }
    let tried: Vec<usize> = (0..jobs.len())
        .filter(|&k| jobs.get(k).is_some_and(|job| job.why.is_none()))
        .collect();
    let steps: Vec<&[u64]> = tried
        .iter()
        .filter_map(|&k| jobs.get(k).map(|job| job.steps.as_slice()))
        .collect();
    let seen = observe_all(history, &steps, run);
    let mut again = Vec::new();
    for (k, held) in tried.into_iter().zip(seen) {
        let Some(job) = jobs.get_mut(k) else {
            continue;
        };
        match held.and_then(|held| unchanged(&job.before, &held).map(|()| held)) {
            Ok(held) => {
                job.held_dof = held.dof;
                if let Some(feature) = history.features.get(job.at) {
                    job.fixed = feature.clone();
                }
            }
            Err(_) => {
                put(history, job.at, &job.drawn);
                again.push(k);
            }
        }
    }
    again
}

/// Links every held sketch and keeps the links that prove out together; gives the sketches
/// to try one by one. Those without a link stay fixed.
fn link_all(
    history: &mut History,
    jobs: &mut [Job],
    skip: &[usize],
    run: &mut Runner<'_>,
) -> Vec<usize> {
    let tried: Vec<usize> = (0..jobs.len())
        .filter(|&k| !skip.contains(&k) && jobs.get(k).is_some_and(|job| job.why.is_none()))
        .collect();
    // Every link is made on the sketches as drawn.
    for &k in &tried {
        if let Some(job) = jobs.get(k) {
            put(history, job.at, &job.drawn);
        }
    }
    let mut made = Vec::new();
    for &k in &tried {
        let Some(job) = jobs.get_mut(k) else {
            continue;
        };
        let linked = survey(history, &job.pending, &job.steps, run).and_then(|survey| {
            link_faces(history, job.at, &survey, run)
                .map(|()| 0)
                .or_else(|why| {
                    put(history, job.at, &job.drawn);
                    link_edges(history, job.at, &job.pending, &survey, run).map_err(|_| why)
                })
        });
        match linked {
            Ok(ties) => {
                job.ties = ties;
                made.push((k, history.features.get(job.at).cloned()));
            }
            Err(why) => job.why = Some(stays_fixed(&why)),
        }
        put(history, job.at, &job.drawn);
    }
    for &k in &tried {
        if let Some(job) = jobs.get(k) {
            put(history, job.at, &job.fixed);
        }
    }
    for (k, linked) in &made {
        if let (Some(job), Some(linked)) = (jobs.get(*k), linked) {
            put(history, job.at, linked);
        }
    }
    let steps: Vec<&[u64]> = made
        .iter()
        .filter_map(|(k, _)| jobs.get(*k).map(|job| job.steps.as_slice()))
        .collect();
    let seen = observe_all(history, &steps, run);
    let mut again = Vec::new();
    for (&(k, _), after) in made.iter().zip(seen) {
        let Some(job) = jobs.get(k) else {
            continue;
        };
        if after.and_then(|after| proves(job, after)).is_err() {
            put(history, job.at, &job.fixed);
            again.push(k);
        }
    }
    again
}

/// Whether the linked sketch of `job`, seen as `after`, leaves every step as it was and is as
/// free as the fixed one.
fn proves(job: &Job, mut after: Observed) -> Result<(), String> {
    after.constraints = after.constraints.saturating_sub(job.ties);
    unchanged(&job.before, &after)?;
    if after.dof == job.held_dof {
        Ok(())
    } else {
        Err("the link holds other things than the reference curves".to_owned())
    }
}

/// Holds and links one sketch, on top of what the history holds now.
fn keep_sketch(history: &mut History, job: &mut Job, run: &mut Runner<'_>) {
    put(history, job.at, &job.drawn);
    let held = history
        .features
        .get_mut(job.at)
        .ok_or_else(|| "the written sketch is malformed".to_owned())
        .and_then(|feature| hold(feature, &job.pending))
        .and_then(|()| observe(history, &job.steps, run))
        .and_then(|held| unchanged(&job.before, &held).map(|()| held));
    match held {
        Ok(held) => {
            job.held_dof = held.dof;
            if let Some(feature) = history.features.get(job.at) {
                job.fixed = feature.clone();
            }
        }
        Err(why) => {
            put(history, job.at, &job.drawn);
            job.why = Some(stays_free(&why));
            return;
        }
    }
    put(history, job.at, &job.drawn);
    if let Err(why) = link_sketch(history, job, run) {
        put(history, job.at, &job.fixed);
        job.why = Some(stays_fixed(&why));
    }
}

/// After sketches were tried one by one, sees the links kept before them once more, and takes
/// back any that no longer prove out.
fn confirm(history: &mut History, jobs: &mut [Job], run: &mut Runner<'_>) {
    let linked: Vec<usize> = (0..jobs.len())
        .filter(|&k| jobs.get(k).is_some_and(|job| job.why.is_none()))
        .collect();
    let steps: Vec<&[u64]> = linked
        .iter()
        .filter_map(|&k| jobs.get(k).map(|job| job.steps.as_slice()))
        .collect();
    let seen = observe_all(history, &steps, run);
    for (k, after) in linked.into_iter().zip(seen) {
        let Some(job) = jobs.get_mut(k) else {
            continue;
        };
        if let Err(why) = after.and_then(|after| proves(job, after)) {
            put(history, job.at, &job.fixed);
            job.why = Some(stays_fixed(&why));
        }
    }
}

/// The features that take their profile or path from the sketch.
fn consumers(history: &History, sketch: u64) -> Vec<u64> {
    fn uses(value: &Value, sketch: u64) -> bool {
        match value {
            Value::Object(fields) => fields.iter().any(|(key, value)| {
                (matches!(key.as_str(), "sketch" | "path_sketch") && value.as_u64() == Some(sketch))
                    || uses(value, sketch)
            }),
            Value::Array(rows) => rows.iter().any(|row| uses(row, sketch)),
            _ => false,
        }
    }
    history
        .features
        .iter()
        .filter(|f| f.get("id").and_then(Value::as_u64) != Some(sketch))
        .filter(|f| uses(f, sketch))
        .filter_map(|f| f.get("id").and_then(Value::as_u64))
        .collect()
}

/// Fixes the curves and points that projected entities became.
fn hold(feature: &mut Value, pending: &Pending) -> Result<(), String> {
    const BAD: &str = "the written sketch is malformed";
    let sketch = feature.get_mut("sketch").ok_or(BAD)?;
    let named = |row: &Value, names: &[String]| {
        let id = row.get("id").and_then(Value::as_str);
        id.is_some_and(|id| names.iter().any(|name| name == id))
    };
    let mut ends = BTreeSet::new();
    for row in sketch
        .get_mut("curves")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?
    {
        if named(row, &pending.curves) {
            ends.extend(["a", "b", "c"].iter().filter_map(|k| row.get(*k)?.as_u64()));
            let row = row.as_object_mut().ok_or(BAD)?;
            row.insert("fixed".to_owned(), json!(true));
        }
    }
    for (index, row) in sketch
        .get_mut("points")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?
        .iter_mut()
        .enumerate()
    {
        if ends.contains(&(index as u64)) || named(row, &pending.points) {
            let row = row.as_object_mut().ok_or(BAD)?;
            row.insert("fixed".to_owned(), json!(true));
        }
    }
    Ok(())
}

/// Links one sketch by faces, else by edges, and keeps the first link that proves out.
fn link_sketch(history: &mut History, job: &mut Job, run: &mut Runner<'_>) -> Result<(), String> {
    let survey = survey(history, &job.pending, &job.steps, run)?;
    job.ties = 0;
    let by_face = link_faces(history, job.at, &survey, run)
        .and_then(|()| observe(history, &job.steps, run).and_then(|after| proves(job, after)));
    let Err(why) = by_face else {
        return Ok(());
    };
    put(history, job.at, &job.drawn);
    let by_edge = link_edges(history, job.at, &job.pending, &survey, run).and_then(|ties| {
        job.ties = ties;
        observe(history, &job.steps, run).and_then(|after| proves(job, after))
    });
    by_edge.map_err(|_| why)
}

/// A sketch as SolidCraft shows it, and the bodies it can project from.
struct Survey {
    id: u64,
    groups: Vec<Vec<Curve>>,
    sketch: Value,
    bodies: Vec<String>,
    topology: Vec<Value>,
}

fn survey(
    history: &History,
    pending: &Pending,
    steps: &[u64],
    run: &mut Runner<'_>,
) -> Result<Survey, String> {
    if pending.missing > 0 || pending.faces.is_empty() {
        return Err("not all of its projected curves are written as curves".to_owned());
    }
    let id = pending.sketch;
    let prefix = steps.get(..1).ok_or("it has no sketch")?;
    let shown = run(
        history,
        prefix,
        &[roll(id), inspect_sketch(id), inspect(false)],
    )?;
    let sketch = shown.get(1).ok_or("SolidCraft gave no sketch")?.clone();
    let groups = pending
        .faces
        .iter()
        .map(|ids| written_curves(&sketch, ids))
        .collect::<Result<Vec<_>, _>>()?;
    let bodies: Vec<String> = shown
        .get(2)
        .and_then(|v| v.get("bodies"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| b.get("name")?.as_str().map(str::to_owned))
        .collect();
    let mut script = vec![roll(id)];
    for body in &bodies {
        script.push(json!({"command": "model.edges", "params": {"body": body}}));
        script.push(json!({"command": "model.faces", "params": {"body": body}}));
    }
    let topology = run(history, prefix, &script)?;
    Ok(Survey {
        id,
        groups,
        sketch,
        bodies,
        topology,
    })
}

/// SolidCraft's projection onto the sketch of the faces or edges given by `refs` (body, kind
/// and point), one link each.
fn project(
    history: &History,
    id: u64,
    refs: &[(String, &str, Value)],
    run: &mut Runner<'_>,
) -> Result<Option<Value>, String> {
    let mut script = vec![roll(id)];
    for (body, kind, point) in refs {
        let mut source = json!({"body": body});
        source[*kind] = point.clone();
        script.push(json!({"command": "sketch.project", "params": {
            "sketch": id,
            "construction": true,
            "refs": [source],
        }}));
    }
    script.push(inspect_sketch(id));
    let mut projected = run(history, &[id], &script)?;
    let complete = projected.len() == script.len();
    Ok(projected.pop().filter(|_| complete))
}

/// Links each group of projected curves to the one face that has them as its edges.
fn link_faces(
    history: &mut History,
    at: usize,
    shown: &Survey,
    run: &mut Runner<'_>,
) -> Result<(), String> {
    let groups = &shown.groups;
    let faces = groups
        .iter()
        .map(|curves| source_face(curves, &shown.bodies, &shown.topology))
        .collect::<Result<Vec<_>, _>>()?;
    let refs: Vec<_> = faces
        .iter()
        .map(|(body, at)| (body.clone(), "face", at.clone()))
        .collect();
    let projected = project(history, shown.id, &refs, run)?;
    groups
        .iter()
        .zip(&faces)
        .enumerate()
        .try_for_each(|(k, (curves, (body, point)))| {
            let (face_name, names) = link_names(projected.as_ref(), groups.len() - k, curves)?;
            let link = json!({
                "kind": "project",
                "source": {"at": point, "body": body, "type": "face"},
                "face_name": face_name,
            });
            attach(&mut history.features[at], link, &names)
        })
}

/// The one model edge that runs along all of a written curve.
struct Edge<'a> {
    body: &'a str,
    name: &'a str,
    mid: &'a Value,
}

/// The edge of each curve that has exactly one, all on one body.
fn single_edges<'a>(curves: &'a [Curve], shown: &'a Survey) -> Result<Vec<Edge<'a>>, String> {
    let mut out = Vec::new();
    for curve in curves {
        let mut found = Vec::new();
        for (k, body) in shown.bodies.iter().enumerate() {
            let edges = shown
                .topology
                .get(2 * k + 1)
                .and_then(|r| r.get("edges")?.as_array())
                .ok_or("SolidCraft gave no edges")?;
            found.extend(
                edges
                    .iter()
                    .filter(|edge| runs_along(edge, curve))
                    .filter_map(|edge| {
                        Some(Edge {
                            body,
                            name: edge.get("name")?.as_str().filter(|n| !n.is_empty())?,
                            mid: edge.get("mid")?,
                        })
                    }),
            );
        }
        if found.len() == 1 {
            out.extend(found);
        }
    }
    let first = out.first().map(|edge| edge.body);
    if out.iter().any(|edge| Some(edge.body) != first) {
        return Err("its projected curves are edges of several bodies".to_owned());
    }
    Ok(out)
}

/// The faces parallel to the sketch plane that the edges bound.
fn faces_beside(edges: &[Edge<'_>], shown: &Survey) -> Vec<(String, &'static str, Value)> {
    let plane = shown.sketch.get("world_plane");
    let axis = |key: &str| point(plane.and_then(|p| p.get(key)));
    let (Some(x), Some(y)) = (axis("x_dir"), axis("y_dir")) else {
        return Vec::new();
    };
    let normal = cross(x, y);
    let names: BTreeSet<&str> = edges.iter().flat_map(|e| faces_of(e.name)).collect();
    let mut out = Vec::new();
    for (k, body) in shown.bodies.iter().enumerate() {
        if edges.iter().all(|edge| edge.body != *body) {
            continue;
        }
        let faces = shown
            .topology
            .get(2 * k + 2)
            .and_then(|r| r.get("faces")?.as_array());
        for face in faces.into_iter().flatten() {
            let named = face.get("name").and_then(Value::as_str);
            let parallel = point(face.get("plane_normal"))
                .is_some_and(|n| distance(cross(n, normal), [0.0; 3]) <= PARALLEL);
            if let (true, true, Some(at)) = (
                named.is_some_and(|n| names.contains(n)),
                parallel,
                face.get("point"),
            ) {
                out.push(((*body).to_owned(), "face", at.clone()));
            }
        }
    }
    out
}

/// The ends of the projection of each edge, on the sketch plane; `projected` holds the
/// projection of each edge in turn.
fn edge_lines(projected: &Value, edges: usize) -> Result<Vec<[[f64; 2]; 2]>, String> {
    const OTHER: &str = "SolidCraft's projection has other curves";
    let links = projected
        .get("links")
        .and_then(Value::as_array)
        .ok_or(OTHER)?;
    let curves = projected
        .get("curves")
        .and_then(Value::as_array)
        .ok_or(OTHER)?;
    let at = places(projected);
    (0..edges)
        .map(|k| {
            let id = links.get(k).and_then(|l| l.get("id")).ok_or(OTHER)?;
            let mut own = curves.iter().filter(|row| row.get("link") == Some(id));
            let (Some(line), None) = (own.next(), own.next()) else {
                return Err(OTHER.to_owned());
            };
            let end = |key: &str| {
                let name = line.get(key).and_then(Value::as_str);
                name.and_then(|name| at.get(name).copied()).ok_or(OTHER)
            };
            Ok([end("start")?, end("end")?])
        })
        .collect()
}

/// The position on its plane of every point of an inspected sketch, by id.
fn places(sketch: &Value) -> BTreeMap<&str, [f64; 2]> {
    let pair = |p: &Value| {
        let at = p.get("at")?.as_array()?;
        Some([at.first()?.as_f64()?, at.get(1)?.as_f64()?])
    };
    sketch
        .get("points")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p.get("id")?.as_str()?, pair(p)?)))
        .collect()
}

/// Links single edges and ties the ends of the projected lines to them; says how many ties.
fn link_edges(
    history: &mut History,
    at: usize,
    pending: &Pending,
    shown: &Survey,
    run: &mut Runner<'_>,
) -> Result<usize, String> {
    const LOOSE: &str = "not all of its ends are on edges SolidCraft names";
    let curves = written_curves(&shown.sketch, &pending.curves)?;
    if !curves.iter().all(|curve| curve.straight) {
        return Err(LOOSE.to_owned());
    }
    let mut edges = single_edges(&curves, shown)?;
    // SolidCraft projects nothing twice into a sketch, so faces and edges take a run each.
    let faces = faces_beside(&edges, shown);
    let projected = project(history, shown.id, &faces, run)?.ok_or(LOOSE)?;
    let proven: BTreeSet<&str> = projected
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|link| link.get("curve_edges")?.as_array())
        .flatten()
        .filter_map(Value::as_str)
        .filter(|name| !name.is_empty())
        .collect();
    edges.retain(|edge| proven.contains(edge.name));
    if edges.is_empty() {
        return Err(LOOSE.to_owned());
    }
    let refs: Vec<_> = edges
        .iter()
        .map(|e| (e.body.to_owned(), "edge", e.mid.clone()))
        .collect();
    let projected = project(history, shown.id, &refs, run)?.ok_or(LOOSE)?;
    let lines = edge_lines(&projected, edges.len())?;

    // The drawn points to tie, by their ids.
    let ends: BTreeSet<&str> = curves
        .iter()
        .flat_map(|curve| curve.points.iter().map(String::as_str))
        .chain(pending.points.iter().map(String::as_str))
        .collect();
    let drawn = places(&shown.sketch);
    let near = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) <= NEAR;
    // For each, the linked line and which of its ends is there.
    let ties = ends
        .iter()
        .map(|name| {
            let here = *drawn.get(name).ok_or(LOOSE)?;
            lines
                .iter()
                .enumerate()
                .find_map(|(k, line)| {
                    let end = line.iter().position(|&end| near(end, here))?;
                    Some(((*name).to_owned(), k, end))
                })
                .ok_or_else(|| LOOSE.to_owned())
        })
        .collect::<Result<Vec<_>, String>>()?;

    let feature = &mut history.features[at];
    let mut made = Vec::new();
    for (edge, line) in edges.iter().zip(&lines) {
        let (id, points) = add_line(feature, *line)?;
        let link = json!({
            "kind": "project",
            "source": {"at": edge.mid, "body": edge.body, "type": "edge"},
            "edge_name": edge.name,
        });
        let names = [(id, edge.name.to_owned())].into();
        attach(feature, link, &names)?;
        made.push(points);
    }
    for (name, k, end) in &ties {
        let on = made.get(*k).and_then(|line| line.get(*end));
        tie(feature, name, *on.ok_or(LOOSE)?)?;
    }
    Ok(ties.len())
}

/// The highest number of the ids of `rows` that start with `prefix`.
fn highest(rows: &[Value], prefix: char) -> u64 {
    rows.iter()
        .filter_map(|row| row.get("id")?.as_str()?.strip_prefix(prefix)?.parse().ok())
        .max()
        .unwrap_or(0)
}

/// Adds a construction line with points of its own; gives its id and its points' places in
/// the sketch's points.
fn add_line(feature: &mut Value, ends: [[f64; 2]; 2]) -> Result<(String, [usize; 2]), String> {
    const BAD: &str = "the written sketch is malformed";
    let sketch = feature.get_mut("sketch").ok_or(BAD)?;
    let points = sketch
        .get_mut("points")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?;
    let (first, number) = (points.len(), highest(points, 'p'));
    for (k, at) in (1..).zip(ends) {
        points.push(json!({"id": format!("p{}", number + k), "pos": at, "fixed": false}));
    }
    let curves = sketch
        .get_mut("curves")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?;
    let id = format!("l{}", highest(curves, 'l') + 1);
    curves.push(json!({
        "id": id, "type": "line", "a": first, "b": first + 1, "construction": true,
    }));
    Ok((id, [first, first + 1]))
}

/// Constrains the sketch point `name` to lie on the point at place `on`.
fn tie(feature: &mut Value, name: &str, on: usize) -> Result<(), String> {
    const BAD: &str = "the written sketch is malformed";
    let sketch = feature.get_mut("sketch").ok_or(BAD)?;
    let point = sketch
        .get("points")
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter()
                .position(|row| row.get("id").and_then(Value::as_str) == Some(name))
        })
        .ok_or(BAD)?;
    let constraints = sketch
        .get_mut("constraints")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?;
    let number = highest(constraints, 'k') + 1;
    constraints.push(json!({
        "id": format!("k{number}"), "type": "coincident", "p": point, "q": on,
    }));
    let counters = sketch
        .get_mut("counters")
        .and_then(Value::as_object_mut)
        .ok_or(BAD)?;
    counters.insert("k".to_owned(), json!(number));
    Ok(())
}

fn roll(id: u64) -> Value {
    crate::replay::roll_commands(id)[0].clone()
}

fn inspect(measure: bool) -> Value {
    json!({"command": "document.inspect", "params": {"measure": measure}})
}

fn inspect_sketch(id: u64) -> Value {
    json!({"command": "sketch.inspect", "params": {"sketch": id}})
}

/// The sketch's state and each consumer's bodies.
struct Observed {
    status: String,
    dof: Option<u64>,
    constraints: usize,
    bodies: Vec<Vec<(String, Option<u64>, f64)>>,
}

/// The commands that show a sketch and its consumers' bodies.
fn look(steps: &[u64]) -> Vec<Value> {
    let Some((&sketch, consumers)) = steps.split_first() else {
        return Vec::new();
    };
    let mut script = vec![roll(sketch), inspect_sketch(sketch)];
    for &step in consumers {
        script.push(roll(step));
        script.push(inspect(true));
    }
    script
}

/// Each sketch of `all` and its consumers, seen in one replay.
fn observe_all(
    history: &History,
    all: &[&[u64]],
    run: &mut Runner<'_>,
) -> Vec<Result<Observed, String>> {
    if all.is_empty() {
        return Vec::new();
    }
    let script: Vec<Value> = all.iter().flat_map(|steps| look(steps)).collect();
    let results = run(history, &all.concat(), &script);
    let mut rest = results.as_deref().unwrap_or_default();
    all.iter()
        .map(|steps| {
            let (own, after) = rest.split_at(look(steps).len().min(rest.len()));
            rest = after;
            match &results {
                Ok(_) => observed(steps, own),
                Err(why) => Err(why.clone()),
            }
        })
        .collect()
}

fn observe(history: &History, steps: &[u64], run: &mut Runner<'_>) -> Result<Observed, String> {
    observed(steps, &run(history, steps, &look(steps))?)
}

/// What the results of [`look`] show.
fn observed(steps: &[u64], results: &[Value]) -> Result<Observed, String> {
    let consumers = steps.len().checked_sub(1).ok_or("it has no sketch")?;
    let shown = results.get(1).ok_or("SolidCraft gave no sketch")?;
    let bodies = (0..consumers)
        .map(|k| {
            let rolled = results.get(2 * k + 2);
            if let Some(failing) = rolled.and_then(|r| r.get("failing")?.as_array()) {
                if !failing.is_empty() {
                    return Err("a step fails".to_owned());
                }
            }
            let rows = results
                .get(2 * k + 3)
                .and_then(|r| r.get("bodies")?.as_array())
                .ok_or("SolidCraft gave no bodies")?;
            Ok(rows
                .iter()
                .map(|b| {
                    (
                        b.get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        b.get("faces").and_then(Value::as_u64),
                        b.get("volume_mm3").and_then(Value::as_f64).unwrap_or(0.0),
                    )
                })
                .collect())
        })
        .collect::<Result<_, String>>()?;
    Ok(Observed {
        status: shown
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        dof: shown.get("dof").and_then(Value::as_u64),
        constraints: shown
            .get("constraints")
            .and_then(Value::as_array)
            .map_or(0, Vec::len),
        bodies,
    })
}

fn unchanged(before: &Observed, after: &Observed) -> Result<(), String> {
    if after.status != "solved" {
        return Err("the sketch does not solve with the link".to_owned());
    }
    // The link fixes the points it projects, so fewer may be free; more would be a lost hold.
    if after.dof > before.dof || after.constraints != before.constraints {
        return Err(format!(
            "the sketch is held differently with the link (dof {:?} to {:?}, {} to {} constraints)",
            before.dof, after.dof, before.constraints, after.constraints
        ));
    }
    let same = before.bodies.len() == after.bodies.len()
        && before.bodies.iter().zip(&after.bodies).all(|(a, b)| {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    a.0 == b.0
                        && a.1 == b.1
                        && (a.2 - b.2).abs() <= SAME_VOLUME * a.2.abs().max(1.0)
                })
        });
    if same {
        Ok(())
    } else {
        Err("a step gives other bodies with the link".to_owned())
    }
}

type Point = [f64; 3];

/// A written curve: its id, the world points at its ends and its sketch points there.
struct Curve {
    id: String,
    ends: [Point; 2],
    points: [String; 2],
    straight: bool,
    center: Option<Point>,
}

fn point(value: Option<&Value>) -> Option<Point> {
    let rows = value?.as_array()?;
    Some([
        rows.first()?.as_f64()?,
        rows.get(1)?.as_f64()?,
        rows.get(2)?.as_f64()?,
    ])
}

/// The world position of every point of an inspected sketch, by id.
fn positions(sketch: &Value) -> BTreeMap<&str, Point> {
    sketch
        .get("points")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p.get("id")?.as_str()?, point(p.get("world"))?)))
        .collect()
}

fn curve(row: &Value, at: &BTreeMap<&str, Point>) -> Option<Curve> {
    let name = |key: &str| row.get(key).and_then(Value::as_str);
    let end = |key: &str| name(key).and_then(|id| at.get(id));
    let straight = match row.get("type")?.as_str()? {
        "line" => true,
        "arc" => false,
        _ => return None,
    };
    Some(Curve {
        id: row.get("id")?.as_str()?.to_owned(),
        ends: [*end("start")?, *end("end")?],
        points: [name("start")?.to_owned(), name("end")?.to_owned()],
        straight,
        center: end("center").copied(),
    })
}

fn written_curves(sketch: &Value, ids: &[String]) -> Result<Vec<Curve>, String> {
    let at = positions(sketch);
    let rows = sketch
        .get("curves")
        .and_then(Value::as_array)
        .ok_or("SolidCraft gave no curves")?;
    ids.iter()
        .map(|id| {
            rows.iter()
                .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
                .and_then(|row| curve(row, &at))
                .ok_or_else(|| "only projected lines and arcs can be linked".to_owned())
        })
        .collect()
}

fn distance(a: Point, b: Point) -> f64 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b) * (a - b))
        .sum::<f64>()
        .sqrt()
}

fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn same_ends(a: [Point; 2], b: [Point; 2]) -> bool {
    (distance(a[0], b[0]) <= NEAR && distance(a[1], b[1]) <= NEAR)
        || (distance(a[0], b[1]) <= NEAR && distance(a[1], b[0]) <= NEAR)
}

/// Whether a model edge (start, end and middle) runs along `curve`.
fn runs_along(edge: &Value, curve: &Curve) -> bool {
    let (Some(start), Some(end), Some(mid)) = (
        point(edge.get("start")),
        point(edge.get("end")),
        point(edge.get("mid")),
    ) else {
        return false;
    };
    let half = [0, 1, 2].map(|i| (start[i] + end[i]) / 2.0);
    let straight = distance(mid, half) <= NEAR;
    same_ends(curve.ends, [start, end])
        && straight == curve.straight
        && curve.center.filter(|_| !straight).is_none_or(|center| {
            (distance(mid, center) - distance(curve.ends[0], center)).abs() <= NEAR
        })
}

/// The two faces an edge name separates: its parts at the top level.
fn faces_of(name: &str) -> Vec<&str> {
    let mut depth = 0usize;
    let mut parts = Vec::new();
    let mut from = 0;
    for (i, c) in name.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            '|' if depth == 0 => {
                parts.push(&name[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&name[from..]);
    parts
}

/// The one face whose edges are exactly the projected curves: its body and a point on it.
fn source_face(
    curves: &[Curve],
    bodies: &[String],
    topology: &[Value],
) -> Result<(String, Value), String> {
    let mut found = Vec::new();
    for (k, body) in bodies.iter().enumerate() {
        let edges = topology
            .get(2 * k + 1)
            .and_then(|r| r.get("edges")?.as_array())
            .ok_or("SolidCraft gave no edges")?;
        let faces = topology
            .get(2 * k + 2)
            .and_then(|r| r.get("faces")?.as_array())
            .ok_or("SolidCraft gave no faces")?;
        for face in faces {
            let Some(name) = face.get("name").and_then(Value::as_str) else {
                continue;
            };
            let bounds: Vec<&Value> = edges
                .iter()
                .filter(|edge| {
                    edge.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|edge| faces_of(edge).contains(&name))
                })
                .collect();
            let exactly = bounds.len() == curves.len()
                && curves
                    .iter()
                    .all(|curve| bounds.iter().filter(|e| runs_along(e, curve)).count() == 1);
            if let (true, Some(at)) = (exactly, face.get("point")) {
                found.push(((*body).to_owned(), at.clone()));
            }
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err("no single face of a body has exactly its projected curves as edges".to_owned()),
        _ => Err("several faces have exactly its projected curves as edges".to_owned()),
    }
}

/// The name SolidCraft gives the face of the `from_end`th link from the last one, and the edge
/// name of each of `curves`.
fn link_names(
    sketch: Option<&Value>,
    from_end: usize,
    curves: &[Curve],
) -> Result<(String, BTreeMap<String, String>), String> {
    const UNNAMED: &str = "SolidCraft names not every edge of the face, so an edit would lose one";
    let sketch = sketch.ok_or("SolidCraft gave no projection")?;
    let link = sketch
        .get("links")
        .and_then(Value::as_array)
        .and_then(|links| links.get(links.len().checked_sub(from_end)?))
        .ok_or("SolidCraft did not link the face")?;
    let face = link
        .get("face_name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or(UNNAMED)?;
    let id = link.get("id").and_then(Value::as_str).unwrap_or_default();
    let names = link
        .get("curve_edges")
        .and_then(Value::as_array)
        .ok_or(UNNAMED)?;
    let at = positions(sketch);
    let linked: Vec<Option<Curve>> = sketch
        .get("curves")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| row.get("link").and_then(Value::as_str) == Some(id))
        .map(|row| curve(row, &at))
        .collect();
    if linked.len() != curves.len() || names.len() != curves.len() {
        return Err("SolidCraft's projection has other curves".to_owned());
    }
    let mut out = BTreeMap::new();
    for curve in curves {
        let mut same = linked.iter().zip(names).filter(|(l, _)| {
            l.as_ref()
                .is_some_and(|l| l.straight == curve.straight && same_ends(l.ends, curve.ends))
        });
        let (Some((_, name)), None) = (same.next(), same.next()) else {
            return Err("SolidCraft's projection has other curves".to_owned());
        };
        let name = name.as_str().filter(|n| !n.is_empty()).ok_or(UNNAMED)?;
        out.insert(curve.id.clone(), name.to_owned());
    }
    Ok((face.to_owned(), out))
}

/// Makes the curves named in `names` (and their points) those of `link`, in the sketch's order.
fn attach(
    feature: &mut Value,
    mut link: Value,
    names: &BTreeMap<String, String>,
) -> Result<(), String> {
    const BAD: &str = "the written sketch is malformed";
    let sketch = feature.get_mut("sketch").ok_or(BAD)?;
    let links = sketch
        .get("links")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let id = format!("j{}", links + 1);
    let mut order = Vec::new();
    let mut ends = BTreeSet::new();
    let mut highest: BTreeMap<String, u64> = BTreeMap::new();
    let mut note = |name: &str| {
        let digits = name.trim_start_matches(|c: char| !c.is_ascii_digit());
        if let Ok(n) = digits.parse::<u64>() {
            let prefix = name[..name.len() - digits.len()].to_owned();
            let held = highest.entry(prefix).or_default();
            *held = (*held).max(n);
        }
    };
    for row in sketch
        .get_mut("curves")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?
    {
        let curve = row.get("id").and_then(Value::as_str).unwrap_or_default();
        note(curve);
        if let Some(edge) = names.get(curve) {
            order.push(edge.clone());
            for key in ["a", "b", "c"] {
                if let Some(point) = row.get(key).and_then(Value::as_u64) {
                    ends.insert(point);
                }
            }
            row.as_object_mut()
                .ok_or(BAD)?
                .insert("link".to_owned(), json!(id));
        }
    }
    for (index, row) in sketch
        .get_mut("points")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?
        .iter_mut()
        .enumerate()
    {
        note(row.get("id").and_then(Value::as_str).unwrap_or_default());
        if ends.contains(&(index as u64)) {
            let row = row.as_object_mut().ok_or(BAD)?;
            row.entry("link").or_insert_with(|| json!(id));
            row.insert("fixed".to_owned(), json!(true));
        }
    }
    let fields = link.as_object_mut().ok_or(BAD)?;
    fields.insert("id".to_owned(), json!(id));
    fields.insert("curve_edges".to_owned(), json!(order));
    let sketch = sketch.as_object_mut().ok_or(BAD)?;
    sketch
        .entry("links")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or(BAD)?
        .push(link);
    let counters = sketch
        .entry("counters")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or(BAD)?;
    highest.insert("j".to_owned(), links as u64 + 1);
    for (prefix, n) in highest {
        let held = counters.get(&prefix).and_then(Value::as_u64).unwrap_or(0);
        counters.insert(prefix, json!(held.max(n)));
    }
    Ok(())
}

/// A persistent face or edge name with every feature it mentions numbered `offset` higher.
pub(crate) fn shift_name(name: &str, offset: u64) -> String {
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    let mut boundary = true;
    while let Some(c) = rest.chars().next() {
        let digits = if boundary && c == 'F' {
            let after = &rest[1..];
            after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len()
        } else {
            0
        };
        let id = rest.get(1..=digits).and_then(|d| d.parse::<u64>().ok());
        match id {
            Some(id) if matches!(rest[digits + 1..].chars().next(), Some(':' | '.')) => {
                out.push('F');
                out.push_str(&id.saturating_add(offset).to_string());
                rest = &rest[digits + 1..];
                boundary = false;
            }
            _ => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
                boundary = matches!(c, '|' | '[' | ',' | '@' | '(');
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;
