//! Sketch curves the source projected from a face of the model, written as SolidCraft's own
//! projection of that face, which follows it when the design changes.
//!
//! The source records one face projection per face, with the sketch entities it made. The curves
//! stay the ones written from the source's own geometry, with their constraints. Added is one
//! link per record, as construction lines of its own: SolidCraft's projection of the face, on a
//! replay. The points of the drawn reference curves are tied to the points of those lines, so
//! the drawn curves follow the face.
//!
//! A corner is tied only where SolidCraft can find every linked curve ending there again after
//! an edit: it names the edge exactly, or states the faces across it. Nothing is linked unless
//! the sketch then solves, is as free as with the curves fixed, and every step that uses it gives
//! the same bodies.
//!
//! Where no one face has exactly the projected curves as its edges (one side made of several
//! faces), single edges are linked instead, those SolidCraft also names in a projection of their
//! face, and only where every projected curve has one of its own.
//!
//! The source's solver never moves a projected curve. So where one can't be linked it is written
//! fixed, on the same proof; a link must then leave the sketch exactly as free as fixing does.

use std::collections::{BTreeMap, BTreeSet};

use cadmpeg_ir::CadIr;
use serde_json::{json, Value};

use super::crosslink::Unlinked;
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
    /// The curves and points written fixed for want of a link.
    pub held: Vec<String>,
}

const NOWHERE: &str = "no single face of a body has exactly its projected curves as edges";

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
    for job in jobs {
        let Some(why) = job.why else {
            continue;
        };
        // Another part's steps may build the source.
        if why.ends_with(NOWHERE) {
            let name = history
                .features
                .get(job.at)
                .and_then(|f| f.get("name")?.as_str());
            history.unlinked.push(Unlinked {
                name: name.unwrap_or_default().to_owned(),
                pending: job.pending,
                why,
            });
        } else {
            kept.push((job.at, why));
        }
    }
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
                if let Err(why) = hold(feature, &mut job.pending) {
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
        let linked = make_link(history, job.at, &job.pending, &job.steps, run);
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
        .and_then(|feature| hold(feature, &mut job.pending))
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
fn hold(feature: &mut Value, pending: &mut Pending) -> Result<(), String> {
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
            newly_fixed(row, &mut pending.held);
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
            newly_fixed(row, &mut pending.held);
            let row = row.as_object_mut().ok_or(BAD)?;
            row.insert("fixed".to_owned(), json!(true));
        }
    }
    Ok(())
}

fn newly_fixed(row: &Value, held: &mut Vec<String>) {
    let id = row.get("id").and_then(Value::as_str);
    if let (Some(id), None | Some(false)) = (id, row.get("fixed").and_then(Value::as_bool)) {
        if !held.iter().any(|h| h == id) {
            held.push(id.to_owned());
        }
    }
}

/// Frees what was written fixed in the pending sketches, to try their links again.
pub(super) fn release(history: &mut History) {
    for pending in &mut history.projections {
        let held = std::mem::take(&mut pending.held);
        let sketch = history
            .features
            .iter_mut()
            .find(|f| f.get("id").and_then(Value::as_u64) == Some(pending.sketch))
            .and_then(|f| f.get_mut("sketch"));
        let Some(sketch) = sketch else {
            continue;
        };
        for key in ["curves", "points"] {
            let rows = sketch.get_mut(key).and_then(Value::as_array_mut);
            for row in rows.into_iter().flatten() {
                let id = row.get("id").and_then(Value::as_str);
                if id.is_some_and(|id| held.iter().any(|h| h == id)) {
                    if let Some(row) = row.as_object_mut() {
                        row.insert("fixed".to_owned(), json!(false));
                    }
                }
            }
        }
    }
}

/// Links one sketch and keeps the link if it proves out.
fn link_sketch(history: &mut History, job: &mut Job, run: &mut Runner<'_>) -> Result<(), String> {
    job.ties = make_link(history, job.at, &job.pending, &job.steps, run)?;
    observe(history, &job.steps, run).and_then(|after| proves(job, after))
}

/// Writes the link of the sketch at `at`: to the faces that have exactly its projected curves
/// as edges, or else to single edges. Gives the number of ties.
fn make_link(
    history: &mut History,
    at: usize,
    pending: &Pending,
    steps: &[u64],
    run: &mut Runner<'_>,
) -> Result<usize, String> {
    let survey = survey(history, pending, steps, run)?;
    let faces = survey
        .groups
        .iter()
        .map(|curves| source_face(curves, &survey.bodies, &survey.topology))
        .collect::<Result<Vec<_>, _>>();
    match faces {
        Ok(faces) => link_faces(history, at, pending, &survey, &faces, run),
        Err(why) => link_edges(history, at, pending, &survey, run).map_err(|loose| {
            if loose == NOWHERE {
                why
            } else {
                loose
            }
        }),
    }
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

const UNNAMED: &str = "SolidCraft cannot find every edge at its corners again after an edit";
const OTHER: &str = "SolidCraft's projection has other curves";

/// Links each face as a whole and ties the drawn curves to it; gives the number of ties.
fn link_faces(
    history: &mut History,
    at: usize,
    pending: &Pending,
    shown: &Survey,
    faces: &[(String, Value)],
    run: &mut Runner<'_>,
) -> Result<usize, String> {
    let refs: Vec<_> = faces
        .iter()
        .map(|(body, at)| (body.clone(), "face", at.clone()))
        .collect();
    let projected = project(history, shown.id, &refs, run)?.ok_or(OTHER)?;
    let feature = history.features.get_mut(at).ok_or(OTHER)?;
    let mut ends = Vec::new();
    for (k, ((body, point), group)) in faces.iter().zip(&shown.groups).enumerate() {
        let made = projected
            .get("links")
            .and_then(|links| links.get(k))
            .ok_or("SolidCraft did not link the face")?;
        let face = made
            .get("face_name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .ok_or(UNNAMED)?;
        let link = json!({
            "kind": "project",
            "source": {"at": point, "body": body, "type": "face"},
            "face_name": face,
        });
        ends.extend(add_link(feature, link, made, &projected, group)?);
    }
    tie_ends(feature, pending, shown, &ends)
}

/// A point of a written link: its place among the sketch's points, where it is on the plane,
/// and whether every linked curve on it can be found again.
struct End {
    point: usize,
    at: [f64; 2],
    held: bool,
}

/// Writes `link` with the curves and points SolidCraft's `made` link has in `projected`, as
/// construction curves; those must be exactly `curves`. Gives its points.
fn add_link(
    feature: &mut Value,
    mut link: Value,
    made: &Value,
    projected: &Value,
    curves: &[Curve],
) -> Result<Vec<End>, String> {
    const BAD: &str = "the written sketch is malformed";
    let id = made.get("id").ok_or(OTHER)?;
    let world = positions(projected);
    let flat = places(projected);
    let rows: Vec<&Value> = projected
        .get("curves")
        .and_then(Value::as_array)
        .ok_or(OTHER)?
        .iter()
        .filter(|row| row.get("link") == Some(id))
        .collect();
    let linked: Vec<Curve> = rows.iter().filter_map(|row| curve(row, &world)).collect();
    let matches = |a: &Curve, b: &Curve| a.straight == b.straight && same_ends(a.ends, b.ends);
    if rows.len() != curves.len()
        || linked.len() != rows.len()
        || !curves
            .iter()
            .all(|c| linked.iter().filter(|l| matches(l, c)).count() == 1)
    {
        return Err(OTHER.to_owned());
    }
    let listed = |key: &str, k: usize| made.get(key).and_then(|list| list.get(k));
    let (mut names, mut sides) = (Vec::new(), Vec::new());
    let mut points: BTreeMap<&str, End> = BTreeMap::new();
    let mut written = Vec::new();
    let sketch = feature.get_mut("sketch").ok_or(BAD)?;
    for (k, row) in rows.iter().enumerate() {
        let name = listed("curve_edges", k).and_then(Value::as_str);
        let across = listed("curve_sides", k)
            .cloned()
            .unwrap_or_else(|| json!([]));
        let held =
            name.is_some_and(|n| !n.is_empty()) || across.as_array().is_some_and(|a| !a.is_empty());
        names.push(name.unwrap_or_default().to_owned());
        sides.push(across);
        let kind = row.get("type").and_then(Value::as_str).ok_or(OTHER)?;
        let mut ends = Vec::new();
        for (field, key) in [("a", "start"), ("b", "end"), ("c", "center")] {
            let Some(old) = row.get(key).and_then(Value::as_str) else {
                continue;
            };
            let at = *flat.get(old).ok_or(OTHER)?;
            if !points.contains_key(old) {
                let point = add_point(sketch, at)?;
                points.insert(old, End { point, at, held });
            }
            let end = points.get_mut(old).ok_or(BAD)?;
            end.held &= held;
            ends.push((field, end.point));
        }
        written.push(add_curve(sketch, kind, &ends)?);
    }
    let fields = link.as_object_mut().ok_or(BAD)?;
    fields.insert("curve_edges".to_owned(), json!(names));
    if sides
        .iter()
        .any(|s| s.as_array().is_some_and(|a| !a.is_empty()))
    {
        fields.insert("curve_sides".to_owned(), json!(sides));
    }
    attach(feature, link, &written)?;
    Ok(points.into_values().collect())
}

/// Ties every point of the projected curves to a linked point at its place.
fn tie_ends(
    feature: &mut Value,
    pending: &Pending,
    shown: &Survey,
    ends: &[End],
) -> Result<usize, String> {
    const LOOSE: &str = "not all of its ends are on linked curves";
    let drawn = written_curves(&shown.sketch, &pending.curves)?;
    let names: BTreeSet<&str> = drawn
        .iter()
        .flat_map(|curve| curve.points.iter().map(String::as_str))
        .chain(pending.points.iter().map(String::as_str))
        .collect();
    let places = places(&shown.sketch);
    for name in &names {
        let here = *places.get(name).ok_or(LOOSE)?;
        let mut there = ends
            .iter()
            .filter(|end| (end.at[0] - here[0]).hypot(end.at[1] - here[1]) <= NEAR)
            .peekable();
        let on = there.peek().ok_or(LOOSE)?.point;
        if !there.all(|end| end.held) {
            return Err(UNNAMED.to_owned());
        }
        tie(feature, name, on)?;
    }
    Ok(names.len())
}

/// The one model edge that runs along all of a written curve.
struct Edge<'a> {
    curve: &'a Curve,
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
                            curve,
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
    const LOOSE: &str = "not every side of its outline has an edge SolidCraft names";
    let curves = written_curves(&shown.sketch, &pending.curves)?;
    let mut edges = single_edges(&curves, shown)?;
    if edges.is_empty() {
        return Err(NOWHERE.to_owned());
    }
    // A side with no link of its own would follow only its neighbors, and skews the outline
    // where an edit cuts a linked edge in pieces.
    if edges.len() < curves.len() {
        return Err(LOOSE.to_owned());
    }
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
    if edges.len() < curves.len() {
        return Err(LOOSE.to_owned());
    }
    let refs: Vec<_> = edges
        .iter()
        .map(|e| (e.body.to_owned(), "edge", e.mid.clone()))
        .collect();
    let projected = project(history, shown.id, &refs, run)?.ok_or(LOOSE)?;
    let feature = history.features.get_mut(at).ok_or(LOOSE)?;
    let mut ends = Vec::new();
    for (k, edge) in edges.iter().enumerate() {
        let made = projected
            .get("links")
            .and_then(|links| links.get(k))
            .ok_or(OTHER)?;
        let link = json!({
            "kind": "project",
            "source": {"at": edge.mid, "body": edge.body, "type": "edge"},
            "edge_name": edge.name,
        });
        let mut made = made.clone();
        made["curve_edges"] = json!([edge.name]);
        ends.extend(add_link(
            feature,
            link,
            &made,
            &projected,
            std::slice::from_ref(edge.curve),
        )?);
    }
    tie_ends(feature, pending, shown, &ends)
}

/// The highest number of the ids of `rows` that start with `prefix`.
fn highest(rows: &[Value], prefix: char) -> u64 {
    rows.iter()
        .filter_map(|row| row.get("id")?.as_str()?.strip_prefix(prefix)?.parse().ok())
        .max()
        .unwrap_or(0)
}

/// Adds a point to the sketch; gives its place among the points.
fn add_point(sketch: &mut Value, at: [f64; 2]) -> Result<usize, String> {
    const BAD: &str = "the written sketch is malformed";
    let points = sketch
        .get_mut("points")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?;
    let id = format!("p{}", highest(points, 'p') + 1);
    points.push(json!({"id": id, "pos": at, "fixed": false}));
    Ok(points.len() - 1)
}

/// Adds a construction curve of type `kind` on the points `ends` (field and place); gives its id.
fn add_curve(sketch: &mut Value, kind: &str, ends: &[(&str, usize)]) -> Result<String, String> {
    let curves = sketch
        .get_mut("curves")
        .and_then(Value::as_array_mut)
        .ok_or("the written sketch is malformed")?;
    let prefix = if kind == "arc" { 'a' } else { 'l' };
    let id = format!("{prefix}{}", highest(curves, prefix) + 1);
    let mut row = json!({"id": id, "type": kind, "construction": true});
    for &(field, point) in ends {
        row[field] = json!(point);
    }
    curves.push(row);
    Ok(id)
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
    let held = sketch
        .get("points")
        .and_then(|rows| rows.get(point)?.get("fixed"));
    if held.and_then(Value::as_bool) == Some(true) {
        return Err("a point of its projected curves is fixed already".to_owned());
    }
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
    /// Its end points, and the centre of an arc.
    points: Vec<String>,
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
        points: ["start", "end", "center"]
            .into_iter()
            .filter_map(|key| name(key).map(str::to_owned))
            .collect(),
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
        0 => Err(NOWHERE.to_owned()),
        _ => Err("several faces have exactly its projected curves as edges".to_owned()),
    }
}

/// Makes the curves `curves` (and their points) those of `link`.
fn attach(feature: &mut Value, mut link: Value, curves: &[String]) -> Result<(), String> {
    const BAD: &str = "the written sketch is malformed";
    let sketch = feature.get_mut("sketch").ok_or(BAD)?;
    let links = sketch
        .get("links")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let id = format!("j{}", links + 1);
    let mut ends = BTreeSet::new();
    for row in sketch
        .get_mut("curves")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?
    {
        let own = row.get("id").and_then(Value::as_str);
        if own.is_some_and(|own| curves.iter().any(|c| c == own)) {
            ends.extend(["a", "b", "c"].iter().filter_map(|k| row.get(*k)?.as_u64()));
            row.as_object_mut()
                .ok_or(BAD)?
                .insert("link".to_owned(), json!(id));
        }
    }
    let mut highest_of: BTreeMap<String, u64> = BTreeMap::new();
    let mut note = |row: &Value| {
        let name = row.get("id").and_then(Value::as_str).unwrap_or_default();
        let digits = name.trim_start_matches(|c: char| !c.is_ascii_digit());
        if let Ok(n) = digits.parse::<u64>() {
            let prefix = name[..name.len() - digits.len()].to_owned();
            let held = highest_of.entry(prefix).or_default();
            *held = (*held).max(n);
        }
    };
    for row in sketch.get("curves").and_then(Value::as_array).ok_or(BAD)? {
        note(row);
    }
    for (index, row) in sketch
        .get_mut("points")
        .and_then(Value::as_array_mut)
        .ok_or(BAD)?
        .iter_mut()
        .enumerate()
    {
        note(row);
        if ends.contains(&(index as u64)) {
            let row = row.as_object_mut().ok_or(BAD)?;
            row.insert("link".to_owned(), json!(id));
            row.insert("fixed".to_owned(), json!(true));
        }
    }
    link.as_object_mut()
        .ok_or(BAD)?
        .insert("id".to_owned(), json!(id));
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
    highest_of.insert("j".to_owned(), links as u64 + 1);
    for (prefix, n) in highest_of {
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
