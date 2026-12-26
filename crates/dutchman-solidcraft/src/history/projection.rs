//! Sketch curves the source projected from a face of the model, written as SolidCraft's own
//! projection of that face, which follows it when the design changes.
//!
//! The source records one face projection per face, with the sketch entities it made. The curves
//! stay the ones written from the source's own geometry, with their constraints. Added are
//! links, as construction curves of their own: SolidCraft's projections of whole faces, on a
//! replay. The points of the drawn reference curves are tied to the points of those curves, so
//! the drawn curves follow the faces.
//!
//! The faces are those parallel to the sketch plane, the nearest first, until their edges run
//! along all of every projected curve; one curve may take edges of several of them. No side is
//! left to follow only its neighbors: that would skew the outline where an edit moves or cuts
//! one of them. A corner is tied only where SolidCraft can find the linked curves ending there
//! again after an edit: it names the edge exactly, or states the faces across it. Nothing is
//! linked unless the sketch then solves, is as free as with the curves fixed, and every step
//! that uses it gives the same bodies.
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

pub(super) const NOWHERE: &str =
    "no faces parallel to it have edges along all of its projected curves";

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
        if why.contains(NOWHERE) {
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

/// Writes the links of the sketch at `at`, whole faces, and gives the number of ties.
fn make_link(
    history: &mut History,
    at: usize,
    pending: &Pending,
    steps: &[u64],
    run: &mut Runner<'_>,
) -> Result<usize, String> {
    let survey = survey(history, pending, steps, run)?;
    let mut faces = faces_along(&survey)?;
    let drawn = history.features.get(at).cloned().ok_or(OTHER)?;
    // The sides SolidCraft could not find again on the faces tried so far.
    let mut unfound = BTreeSet::new();
    for _ in 0..TRIES {
        let chosen =
            covering(&survey, &faces).map_err(|why| unnamed_sides(&unfound).unwrap_or(why))?;
        let picked: Vec<(String, Value)> = chosen
            .iter()
            .filter_map(|&k| faces.get(k).map(|f| (f.body.clone(), f.point.clone())))
            .collect();
        let lost = match link_faces(history, at, pending, &survey, &picked, run)? {
            Linked::All(ties) => return Ok(ties),
            Linked::Lost(lost) => lost,
        };
        put(history, at, &drawn);
        // Take those stretches from their faces and see whether other faces have them.
        let mut less = false;
        for (k, edge) in lost {
            let Some(face) = chosen.get(k).and_then(|&k| faces.get_mut(k)) else {
                continue;
            };
            face.spans.retain(|&(i, stretch)| {
                let Some(curve) = survey.curves.get(i) else {
                    return false;
                };
                let same = span(curve, &edge).is_some_and(|s| {
                    (s[0] - stretch[0]).abs() <= NEAR && (s[1] - stretch[1]).abs() <= NEAR
                });
                if same {
                    unfound.insert(curve.id.clone());
                    less = true;
                }
                !same
            });
        }
        if !less {
            break;
        }
    }
    Err(unnamed_sides(&unfound).unwrap_or_else(|| UNNAMED.to_owned()))
}

/// How often other faces are tried for sides SolidCraft cannot find again.
const TRIES: usize = 4;

fn unnamed_sides(sides: &BTreeSet<String>) -> Option<String> {
    let sides: Vec<&str> = sides.iter().map(String::as_str).collect();
    (!sides.is_empty()).then(|| format!("{UNNAMED} (along {})", sides.join(", ")))
}

enum Linked {
    /// The number of ties.
    All(usize),
    /// Not every side is along a curve SolidCraft can find again: those it can't, each with its
    /// face's place among the linked ones.
    Lost(Vec<(usize, Curve)>),
}

/// A sketch as SolidCraft shows it, and the bodies it can project from.
struct Survey {
    id: u64,
    /// The projected curves as drawn.
    curves: Vec<Curve>,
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
    let curves = written_curves(&sketch, &pending.curves)?;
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
        curves,
        sketch,
        bodies,
        topology,
    })
}

/// SolidCraft's projection onto the sketch of the faces given by `refs` (body and point), one
/// link each.
fn project(
    history: &History,
    id: u64,
    refs: &[(String, Value)],
    run: &mut Runner<'_>,
) -> Result<Option<Value>, String> {
    let mut script = vec![roll(id)];
    for (body, point) in refs {
        let source = json!({"body": body, "face": point});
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
) -> Result<Linked, String> {
    let refs: Vec<_> = faces
        .iter()
        .map(|(body, at)| (body.clone(), at.clone()))
        .collect();
    let projected = project(history, shown.id, &refs, run)?.ok_or(OTHER)?;
    let feature = history.features.get_mut(at).ok_or(OTHER)?;
    let mut ends = Vec::new();
    let (mut held, mut lost) = (Vec::new(), Vec::new());
    for (k, (body, point)) in faces.iter().enumerate() {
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
        let (points, curves) = add_link(feature, link, made, &projected)?;
        ends.extend(points);
        for (curve, found) in curves {
            if found {
                held.push(curve);
            } else {
                lost.push((k, curve));
            }
        }
    }
    let along = |curve: &Curve| held.iter().filter_map(|h| span(curve, h)).collect();
    if !shown.curves.iter().all(|c| whole(c, along(c))) {
        return Ok(Linked::Lost(lost));
    }
    tie_ends(feature, pending, shown, &ends).map(Linked::All)
}

/// A point of a written link: its place among the sketch's points, where it is on the plane,
/// and whether every linked curve on it can be found again.
struct End {
    point: usize,
    at: [f64; 2],
    held: bool,
}

/// What [`add_link`] wrote: its points, and its lines and arcs with whether each can be found
/// again.
type Added = (Vec<End>, Vec<(Curve, bool)>);

/// Writes `link` with the curves and points SolidCraft's `made` link has in `projected`, as
/// construction curves.
fn add_link(
    feature: &mut Value,
    mut link: Value,
    made: &Value,
    projected: &Value,
) -> Result<Added, String> {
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
    if rows.is_empty() {
        return Err(OTHER.to_owned());
    }
    let mut found = Vec::new();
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
        if !matches!(kind, "line" | "arc" | "circle") {
            return Err("a face beside it has edges that can't be written".to_owned());
        }
        found.extend(curve(row, &world).map(|c| (c, held)));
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
        let radius = row.get("radius").filter(|_| kind == "circle");
        written.push(add_curve(sketch, kind, &ends, radius)?);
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
    Ok((points.into_values().collect(), found))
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
        there.peek().ok_or(LOOSE)?;
        let on = there.find(|end| end.held).ok_or(UNNAMED)?.point;
        tie(feature, name, on)?;
    }
    Ok(names.len())
}

/// A flat face parallel to the sketch plane, and the stretches of the projected curves its
/// edges run along.
struct Face {
    body: String,
    point: Value,
    /// Its distance from the sketch plane.
    off: f64,
    spans: Vec<(usize, [f64; 2])>,
}

fn dot(a: Point, b: Point) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn minus(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// The stretch of `curve` that `edge` runs along, by the distance from its start. An arc is run
/// along as a whole or not at all.
fn span(curve: &Curve, edge: &Curve) -> Option<[f64; 2]> {
    let length = distance(curve.ends[0], curve.ends[1]);
    if curve.straight != edge.straight {
        return None;
    }
    if !curve.straight {
        let centred = match (curve.center, edge.center) {
            (Some(a), Some(b)) => distance(a, b) <= NEAR,
            _ => false,
        };
        return (centred && same_ends(curve.ends, edge.ends)).then_some([0.0, length]);
    }
    if length <= NEAR {
        return None;
    }
    let toward = minus(curve.ends[1], curve.ends[0]).map(|v| v / length);
    let mut along = [0.0; 2];
    for (place, end) in along.iter_mut().zip(edge.ends) {
        let from = minus(end, curve.ends[0]);
        *place = dot(from, toward);
        if dot(from, from) - *place * *place > NEAR * NEAR {
            return None;
        }
    }
    let [low, high] = [along[0].min(along[1]), along[0].max(along[1])];
    (high - low > NEAR && low >= -NEAR && high <= length + NEAR).then_some([low, high])
}

/// The length of `curve` that the stretches `spans` take together.
fn covered(mut spans: Vec<[f64; 2]>) -> f64 {
    spans.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let (mut total, mut end) = (0.0, f64::NEG_INFINITY);
    for [low, high] in spans {
        total += (high - low.max(end)).max(0.0);
        end = end.max(high);
    }
    total
}

/// Whether `spans` take all of `curve`.
fn whole(curve: &Curve, spans: Vec<[f64; 2]>) -> bool {
    covered(spans) >= distance(curve.ends[0], curve.ends[1]) - NEAR
}

/// The flat faces parallel to the sketch plane that have edges along the projected curves.
fn faces_along(shown: &Survey) -> Result<Vec<Face>, String> {
    let plane = shown.sketch.get("world_plane");
    let axis = |key: &str| point(plane.and_then(|p| p.get(key)));
    let (Some(x), Some(y)) = (axis("x_dir"), axis("y_dir")) else {
        return Err("SolidCraft gave no sketch plane".to_owned());
    };
    let normal = cross(x, y);
    let Some(origin) = shown.curves.first().map(|c| c.ends[0]) else {
        return Err("it has no projected curves".to_owned());
    };
    let height = |p: Point| dot(minus(p, origin), normal);
    let onto = |p: Point| {
        let h = height(p);
        [0, 1, 2].map(|i| p[i] - h * normal[i])
    };
    let mut out = Vec::new();
    for (k, body) in shown.bodies.iter().enumerate() {
        let edges = shown
            .topology
            .get(2 * k + 1)
            .and_then(|r| r.get("edges")?.as_array())
            .ok_or("SolidCraft gave no edges")?;
        let faces = shown
            .topology
            .get(2 * k + 2)
            .and_then(|r| r.get("faces")?.as_array())
            .ok_or("SolidCraft gave no faces")?;
        // The edges that lie along a projected curve, under the faces they bound.
        let mut beside: BTreeMap<&str, Vec<(usize, [f64; 2])>> = BTreeMap::new();
        for edge in edges {
            let Some(name) = edge.get("name").and_then(Value::as_str) else {
                continue;
            };
            let (Some(start), Some(end), Some(mid)) = (
                point(edge.get("start")),
                point(edge.get("end")),
                point(edge.get("mid")),
            ) else {
                continue;
            };
            let half = [0, 1, 2].map(|i| (start[i] + end[i]) / 2.0);
            let straight = distance(mid, half) <= NEAR;
            for (i, curve) in shown.curves.iter().enumerate() {
                let projected = Curve {
                    id: String::new(),
                    ends: [onto(start), onto(end)],
                    points: Vec::new(),
                    straight,
                    // An arc's middle tells it from the other one between the same ends.
                    center: curve.center.filter(|&c| {
                        !straight
                            && (distance(onto(mid), c) - distance(curve.ends[0], c)).abs() <= NEAR
                    }),
                };
                if let Some(stretch) = span(curve, &projected) {
                    for face in faces_of(name) {
                        beside.entry(face).or_default().push((i, stretch));
                    }
                }
            }
        }
        for face in faces {
            let spans = face
                .get("name")
                .and_then(Value::as_str)
                .and_then(|name| beside.get(name));
            let across = point(face.get("plane_normal"))
                .is_some_and(|n| distance(cross(n, normal), [0.0; 3]) <= PARALLEL);
            let (Some(spans), Some(point_on), true) = (spans, face.get("point"), across) else {
                continue;
            };
            let Some(at) = point(Some(point_on)) else {
                continue;
            };
            out.push(Face {
                body: body.clone(),
                point: point_on.clone(),
                off: height(at).abs(),
                spans: spans.clone(),
            });
        }
    }
    Ok(out)
}

/// The faces to link: the nearest to the sketch plane first, among equals the one that adds
/// most, until every projected curve has edges along all of it.
fn covering(shown: &Survey, faces: &[Face]) -> Result<Vec<usize>, String> {
    let mut left: Vec<usize> = (0..faces.len()).collect();
    let mut taken: Vec<Vec<[f64; 2]>> = vec![Vec::new(); shown.curves.len()];
    let mut out = Vec::new();
    let gain = |face: &Face, taken: &[Vec<[f64; 2]>]| -> f64 {
        taken
            .iter()
            .enumerate()
            .map(|(i, held)| {
                let added = face.spans.iter().filter(|s| s.0 == i).map(|s| s.1);
                covered(held.iter().copied().chain(added).collect()) - covered(held.clone())
            })
            .sum()
    };
    let same = |a: &Face, b: &Face| {
        let has = |of: &Face, s: &(usize, [f64; 2])| {
            of.spans.iter().any(|o| {
                o.0 == s.0 && (o.1[0] - s.1[0]).abs() <= NEAR && (o.1[1] - s.1[1]).abs() <= NEAR
            })
        };
        a.spans.iter().all(|s| has(b, s)) && b.spans.iter().all(|s| has(a, s))
    };
    loop {
        let best = left
            .iter()
            .enumerate()
            .filter_map(|(place, &k)| Some((place, k, faces.get(k)?)))
            .filter(|(_, _, face)| gain(face, &taken) > NEAR)
            .min_by(|(_, _, a), (_, _, b)| {
                let off = if (a.off - b.off).abs() <= NEAR {
                    std::cmp::Ordering::Equal
                } else {
                    a.off.total_cmp(&b.off)
                };
                off.then_with(|| gain(b, &taken).total_cmp(&gain(a, &taken)))
            });
        let Some((place, k, face)) = best else {
            break;
        };
        left.remove(place);
        if left
            .iter()
            .filter_map(|&other| faces.get(other))
            .any(|other| (other.off - face.off).abs() <= NEAR && same(other, face))
        {
            return Err("several faces could be the source of its projected curves".to_owned());
        }
        for (i, stretch) in &face.spans {
            if let Some(held) = taken.get_mut(*i) {
                held.push(*stretch);
            }
        }
        out.push(k);
    }
    let missing: Vec<&str> = shown
        .curves
        .iter()
        .zip(taken)
        .filter(|(curve, spans)| !whole(curve, spans.clone()))
        .map(|(curve, _)| curve.id.as_str())
        .collect();
    if missing.is_empty() {
        Ok(out)
    } else {
        Err(format!("{NOWHERE} (not along {})", missing.join(", ")))
    }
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
fn add_curve(
    sketch: &mut Value,
    kind: &str,
    ends: &[(&str, usize)],
    radius: Option<&Value>,
) -> Result<String, String> {
    let curves = sketch
        .get_mut("curves")
        .and_then(Value::as_array_mut)
        .ok_or("the written sketch is malformed")?;
    let prefix = match kind {
        "arc" => 'a',
        "circle" => 'c',
        _ => 'l',
    };
    let id = format!("{prefix}{}", highest(curves, prefix) + 1);
    let mut row = json!({"id": id, "type": kind, "construction": true});
    for &(field, point) in ends {
        row[field] = json!(point);
    }
    if let Some(radius) = radius {
        row["r"] = radius.clone();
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
