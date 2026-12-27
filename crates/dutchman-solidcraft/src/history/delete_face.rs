//! Faces deleted from a body, as SolidCraft's delete-face feature.
//!
//! CADIR gives the faces as faces of the feature's own input topology, known by the geometry of
//! the edges around them ([`super::face_profile`]). SolidCraft picks a face by a point on it,
//! on the body as it rebuilds it before the feature, so each face is written as a point inside
//! it. A selection cadmpeg leaves native or unresolved is refused for that reason. When the input
//! state holds several bodies, which may lie on top of one another, the point alone does not say
//! which body loses the face: the face's owner body in that state is named, or the feature is
//! refused.
//!
//! Where the source recorded the bodies around the step, [`super::delete_rule`] is asked first:
//! a step that leaves the shape as it was is kept in the timeline without effect, active only
//! where the replay shows that it has none in SolidCraft either, and one that
//! takes a whole prism away while naming only part of it is written as an extrude of its end.

use serde_json::{json, Map, Value};

use super::delete_rule::{self, Shape};
use super::{face_profile, move_face, name, recovered_pool, sketch, Context, History, EDIT_KIND};

/// What is added to the name of a step kept without effect.
pub(super) const NO_CHANGE: &str = " (no change)";

/// The recorded bodies before and after `feature`, when the source records both in full.
fn recorded(feature: &Value, ctx: &Context) -> Option<(Shape, Shape)> {
    let id = feature.get("id")?.as_str()?;
    let shape = |consumed| delete_rule::shape(&recovered_pool::bodies(ctx, id, consumed));
    Some((shape(true)?, shape(false)?))
}

/// The record numbers of the faces the source names.
fn picked(selection: &Value) -> Option<Vec<u64>> {
    selection
        .pointer("/value/faces")?
        .as_array()?
        .iter()
        .map(|face| super::recorded::slot(face.as_str()?))
        .collect()
}

/// The extrude of the end face that takes away what the step took, when the recorded bodies
/// show the step took a prism the source names only in part.
fn extrude(
    feature: &Value,
    selection: &Value,
    owner: Option<&str>,
    ctx: &mut Context,
) -> Option<Value> {
    let (before, after) = recorded(feature, ctx)?;
    let picked = picked(selection)?;
    let (end, (frame, entities)) = delete_rule::end_extrudes(&before, &after, &picked)
        .into_iter()
        .find_map(|end| {
            let face = before.faces.iter().find(|face| face.slot == end.face)?;
            Some((end, delete_rule::outline_sketch(face)?))
        })?;
    let sketch_id = ctx.id();
    let (profile, _) = sketch::synthesized(
        sketch_id,
        &format!("Face Sketch{sketch_id}"),
        frame,
        &entities,
    )
    .ok()?;
    ctx.extra.push(profile);
    let id = ctx.id();
    let mut out = json!({
        "id": id,
        "name": name(feature).map(str::to_owned).unwrap_or_else(|| format!("Extrude{id}")),
        "type": "extrude",
        "suppressed": false,
        "sketch": sketch_id,
        "profiles": {"type": "all"},
        "extent": {
            "direction": if end.join { "positive" } else { "negative" },
            "distance": super::extrude::mm(end.distance),
        },
        "operation": if end.join { "join" } else { "cut" },
    });
    if let (Some(body), Some(fields)) = (owner, out.as_object_mut()) {
        fields.insert("targets".to_owned(), json!([body]));
    }
    Some(out)
}

pub(super) fn map(feature: &Value, definition: &Value, ctx: &mut Context) -> Result<Value, String> {
    let selection = definition.get("faces").ok_or("its faces are not given")?;
    // The source's picks name nothing; only the states around the step say what it did.
    let taken;
    let (definition, selection) = match selection.get("kind").and_then(Value::as_str) {
        Some("recorded") => {
            if stored_unchanged(feature) {
                return without_effect(feature, definition, ctx);
            }
            let (before, after) = recorded(feature, ctx)
                .ok_or("its picks are not resolved, and its bodies are not recorded in full")?;
            if delete_rule::unchanged(&before, &after) {
                return without_effect(feature, definition, ctx);
            }
            taken = vanished(feature, definition, &before, &after, ctx)?;
            (&taken, taken.get("faces").ok_or("its faces are not given")?)
        }
        _ => (definition, selection),
    };
    if let Some(parts) = move_face::by_body(definition, ctx) {
        return each_body(feature, &parts, ctx);
    }
    let owner = if ctx.target_version >= crate::SolidCraftVersion::V0_45_0 {
        move_face::owner_body(feature, selection, ctx)?
    } else {
        None
    };
    // Proven by the recorded bodies, surface by surface; without them never.
    let same = stored_unchanged(feature)
        || recorded(feature, ctx)
            .is_some_and(|(before, after)| delete_rule::unchanged(&before, &after));
    if !same {
        if let Some(extrude) = extrude(feature, selection, owner.as_deref(), ctx) {
            // Kept for the check: an extrude that does not rebuild the record gives way to
            // the source's own pick.
            ctx.as_picked = as_written(feature, definition, owner, false, ctx).ok();
            return Ok(extrude);
        }
    }
    as_written(feature, definition, owner, same, ctx)
}

/// SolidCraft deletes faces of one body at a time, so a step that takes faces of several bodies is
/// one feature for each. They touch different bodies, so their order does not matter.
fn each_body(feature: &Value, parts: &[Value], ctx: &mut Context) -> Result<Value, String> {
    let same = stored_unchanged(feature)
        || recorded(feature, ctx)
            .is_some_and(|(before, after)| delete_rule::unchanged(&before, &after));
    let mut mapped = Vec::with_capacity(parts.len());
    for part in parts {
        let faces = part.get("faces").ok_or("its faces are not given")?;
        let owner = move_face::owner_body(feature, faces, ctx)?;
        mapped.push(as_written(feature, part, owner, same, ctx)?);
    }
    let last = mapped.pop().ok_or("its face selection is empty")?;
    ctx.extra.extend(mapped);
    Ok(last)
}

/// Whether the source stores the same bodies before and after `feature`.
fn stored_unchanged(feature: &Value) -> bool {
    feature
        .pointer("/source_properties")
        .and_then(|properties| properties.get(super::recorded::UNCHANGED))
        .and_then(Value::as_str)
        == Some("true")
}

/// A step that changes nothing and whose picks name no face: kept in the timeline, suppressed,
/// with no face at all.
fn without_effect(feature: &Value, definition: &Value, ctx: &mut Context) -> Result<Value, String> {
    let heal = definition
        .get("heal")
        .and_then(Value::as_bool)
        .ok_or("whether it heals the gap is not given")?;
    let id = ctx.id();
    let own = name(feature)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("DeleteFace{id}"));
    Ok(json!({
        "type": "delete_face",
        "suppressed": true,
        "faces": [],
        "heal": heal,
        "id": id,
        "name": format!("{own}{NO_CHANGE}"),
    }))
}

/// `definition` with the faces the record shows gone as its picks: those of the input state
/// whose records are not there after the step. Only for a step that made no face of its own,
/// and only when each of them is one face of the input state.
fn vanished(
    feature: &Value,
    definition: &Value,
    before: &Shape,
    after: &Shape,
    ctx: &Context,
) -> Result<Value, String> {
    const WHY: &str = "its picks are not resolved, and the faces its record shows gone";
    let gone = delete_rule::vanished(before, after)
        .ok_or_else(|| format!("{WHY} cannot be told from those it made"))?;
    let id = feature.get("id").and_then(Value::as_str);
    let mut states = ctx
        .arena("feature_input_topologies")
        .iter()
        .filter(|state| state.get("input_of").and_then(Value::as_str) == id);
    let state = states
        .next()
        .filter(|_| states.next().is_none())
        .ok_or_else(|| format!("{WHY} have no input state to be picked on"))?;
    let held: Vec<(u64, &Value)> = state
        .get("faces")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|face| Some((super::recorded::slot(face.as_str()?)?, face)))
        .collect();
    let faces: Vec<&Value> = gone
        .iter()
        .map(|slot| {
            let mut found = held.iter().filter(|(held, _)| held == slot);
            found
                .next()
                .filter(|_| found.next().is_none())
                .map(|(_, face)| *face)
                .ok_or_else(|| format!("{WHY} are not all in its input state"))
        })
        .collect::<Result<_, _>>()?;
    let mut out = definition.clone();
    out.as_object_mut()
        .ok_or("its definition is malformed")?
        .insert(
            "faces".to_owned(),
            json!({"kind": "historical", "value": {"state": state.get("id"), "faces": faces}}),
        );
    Ok(out)
}

/// The Delete Face of the source's own pick, suppressed when it changes nothing.
fn as_written(
    feature: &Value,
    definition: &Value,
    owner: Option<String>,
    same: bool,
    ctx: &mut Context,
) -> Result<Value, String> {
    let selection = definition.get("faces").ok_or("its faces are not given")?;
    let points = match selection.get("kind").and_then(Value::as_str) {
        Some("historical") => face_profile::interior_points(
            feature,
            selection.get("value").unwrap_or(&Value::Null),
            ctx,
        )?,
        found @ Some("native" | "unresolved") => {
            return Err(super::unsupported_selection("face", found))
        }
        Some("historical_partial") => {
            return Err("some of its faces are not resolved in its input topology".to_owned())
        }
        _ => {
            return Err("deleted faces must come from the feature's own input topology".to_owned())
        }
    };
    let heal = definition
        .get("heal")
        .and_then(Value::as_bool)
        .ok_or("whether it heals the gap is not given")?;
    let id = ctx.id();
    let mut out = Map::new();
    out.insert("type".to_owned(), json!("delete_face"));
    out.insert("suppressed".to_owned(), json!(same));
    out.insert("faces".to_owned(), json!(points));
    if let Some(body) = owner {
        out.insert("body".to_owned(), json!(body));
    }
    out.insert("heal".to_owned(), json!(heal));
    out.insert("id".to_owned(), json!(id));
    let mut own = name(feature)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("DeleteFace{id}"));
    if same {
        own.push_str(NO_CHANGE);
    }
    out.insert("name".to_owned(), json!(own));
    Ok(Value::Object(out))
}

/// Whether the history holds a Delete Face kept without effect. The pieces it would have joined
/// stay apart in the kernel from there on, while SolidCraft still shows them as one face.
pub(super) fn left_apart(features: &[Value]) -> bool {
    features.iter().any(|feature| {
        feature.get("type").and_then(Value::as_str) == Some("delete_face")
            && feature.get("suppressed").and_then(Value::as_bool) == Some(true)
            && feature
                .get("faces")
                .and_then(Value::as_array)
                .is_some_and(|faces| !faces.is_empty())
    })
}

/// After such a step, gives each body recorded after `feature` the face count with the pieces of
/// one surface that share an edge counted as one, which a replay may show in place of the
/// recorded count where its volume agrees.
pub(super) fn count_pieces_as_one(
    feature: &Value,
    ctx: &Context,
    centers: &mut [crate::verify::StoredBody],
) {
    let Some(id) = feature.get("id").and_then(Value::as_str) else {
        return;
    };
    let Some(entries) = feature
        .pointer("/source_properties/body_centers")
        .and_then(Value::as_str)
    else {
        return;
    };
    let keys: Vec<Option<u64>> = entries
        .split(';')
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.rsplit_once(':')?.0.trim().parse().ok())
        .collect();
    if keys.len() != centers.len() {
        return;
    }
    let bodies = recovered_pool::bodies(ctx, id, false);
    for (key, center) in keys.into_iter().zip(centers) {
        let own: Vec<&Value> = bodies
            .iter()
            .copied()
            .filter(|body| key.is_some() && recovered_pool::slot(body) == key)
            .collect();
        if let [body] = own.as_slice() {
            center.merged = super::recovered_profile::merged_faces(body);
        }
    }
}

/// Another way to write a run of Delete Face steps, to be shown to rebuild the body the source
/// recorded after the last of them.
pub(crate) struct Regrouped {
    pub(crate) history: History,
    /// The feature the check ends at.
    pub(crate) last: u64,
    /// Each source row of the run, the features it is now written as, and what to say of it.
    pub(crate) rows: Vec<(usize, u64, String)>,
    /// What was done, for the report.
    pub(crate) note: String,
}

/// Whether the feature is a Delete Face in effect whose result the source recorded.
fn recorded_delete(history: &History, feature: &Value) -> Option<u64> {
    let id = feature.get("id")?.as_u64()?;
    (feature.get("type")?.as_str()? == "delete_face"
        && feature.get("suppressed")?.as_bool() == Some(false)
        && history.measured.get(&id) == Some(&EDIT_KIND)
        && history.stored_bodies.contains_key(&id))
    .then_some(id)
}

/// The feature as one Delete Face of the picks of all `members`, in their order. `None` when
/// they work on different bodies or heal differently.
fn joined(members: &[&Value]) -> Option<Value> {
    let last = members.last()?;
    let mut faces = Vec::new();
    for member in members {
        if member.get("body") != last.get("body") || member.get("heal") != last.get("heal") {
            return None;
        }
        faces.extend(member.get("faces")?.as_array()?.iter().cloned());
    }
    let names: Vec<&str> = members
        .iter()
        .map(|member| member.get("name").and_then(Value::as_str))
        .collect::<Option<_>>()?;
    let mut one = (*last).clone();
    let fields = one.as_object_mut()?;
    fields.insert("faces".to_owned(), Value::Array(faces));
    fields.insert("name".to_owned(), json!(delete_rule::group_name(&names)));
    Some(one)
}

/// The other ways to write the run of Delete Face steps that starts at the step of the source
/// row `source`, in the order to try them ([`delete_rule::retries`]).
pub(crate) fn regroupings(history: &History, source: usize) -> Vec<Regrouped> {
    if let Some(found) = as_picked(history, source) {
        return vec![found];
    }
    let Some(first) = history.features.iter().position(|feature| {
        recorded_delete(history, feature)
            .is_some_and(|id| history.sources.get(&id) == Some(&source))
    }) else {
        return Vec::new();
    };
    let run: Vec<(&Value, u64, usize)> = history
        .features
        .iter()
        .skip(first)
        .map_while(|feature| {
            let id = recorded_delete(history, feature)?;
            Some((feature, id, *history.sources.get(&id)?))
        })
        .take(3)
        .collect();
    delete_rule::retries(0, run.len())
        .into_iter()
        .filter_map(|groups| regrouped(history, first, &run, &groups))
        .collect()
}

/// The source's own pick in place of the extrude written for the step of `source`.
fn as_picked(history: &History, source: usize) -> Option<Regrouped> {
    let (at, id, one) = history
        .features
        .iter()
        .enumerate()
        .find_map(|(at, feature)| {
            let id = feature.get("id")?.as_u64()?;
            (history.sources.get(&id) == Some(&source))
                .then(|| Some((at, id, history.as_picked.get(&id)?)))?
        })?;
    let sketch = history.features.get(at)?.get("sketch").cloned()?;
    let mut one = one.clone();
    one.as_object_mut()?.insert("id".to_owned(), json!(id));
    let note = format!(
        "'{}' is written as the source picks it: an extrude of its end face does not rebuild \
         the recorded body",
        one.get("name")?.as_str()?
    );
    let mut out = history.clone();
    out.as_picked.remove(&id);
    *out.features.get_mut(at)? = one;
    out.features
        .retain(|feature| feature.get("id") != Some(&sketch));
    Some(Regrouped {
        history: out,
        last: id,
        rows: vec![(source, id, "written as the source picks it".to_owned())],
        note,
    })
}

fn regrouped(
    history: &History,
    first: usize,
    run: &[(&Value, u64, usize)],
    groups: &[delete_rule::Group],
) -> Option<Regrouped> {
    let covered: usize = groups.iter().map(Vec::len).sum();
    let steps = run.get(..covered)?;
    let &(_, last, end) = steps.last()?;
    let row = steps.first()?.2;
    let mut out = history.clone();
    let mut written = Vec::new();
    let mut rows = Vec::new();
    for (at, group) in groups.iter().enumerate() {
        let members: Vec<(&Value, usize)> = group
            .iter()
            .map(|step| run.get(*step).map(|(feature, _, row)| (*feature, *row)))
            .collect::<Option<_>>()?;
        // The ids stay in timeline order, so the record after the group stays on its last.
        let id = match groups.len() {
            1 => last,
            _ => steps.get(at)?.1,
        };
        let mut one = match members.as_slice() {
            [(only, _)] => (*only).clone(),
            several => joined(&several.iter().map(|(f, _)| *f).collect::<Vec<_>>())?,
        };
        let title = one.get("name")?.as_str()?.to_owned();
        one.as_object_mut()?.insert("id".to_owned(), json!(id));
        for (_, source) in members {
            let said = if group.len() > 1 {
                format!("written as one Delete Face with the steps next to it, '{title}'")
            } else {
                "written in swapped order with the step next to it".to_owned()
            };
            rows.push((source, id, said));
        }
        written.push(one);
    }
    let note = match groups {
        [_] => format!(
            "Delete Face steps that do not rebuild the recorded body one by one were written as \
             one, '{}'",
            written.first()?.get("name")?.as_str()?
        ),
        _ => format!(
            "Two Delete Face steps were written in swapped order, '{}' first: in the source's \
             order they do not rebuild the recorded body",
            written.first()?.get("name")?.as_str()?
        ),
    };
    for (_, id, _) in steps {
        out.sources.remove(id);
        if *id != last {
            out.measured.remove(id);
            out.stored_bodies.remove(id);
            out.stored_results.remove(id);
            out.changed_volumes.remove(id);
        }
    }
    // One step of the source's states now: only the record after the whole group exists.
    for feature in &written {
        out.sources.insert(feature.get("id")?.as_u64()?, end);
    }
    out.grouped.insert(end, row);
    out.features
        .splice(first..first.checked_add(covered)?, written);
    Some(Regrouped {
        history: out,
        last,
        rows,
        note,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn run_of(names: &[&str]) -> History {
        let mut history = History::default();
        for (row, name) in names.iter().enumerate() {
            let id = row as u64 + 1;
            history
                .features
                .push(json!({"id": id, "type": "delete_face", "name": name,
                "suppressed": false, "heal": true, "faces": [[row, 0, 0]]}));
            history.sources.insert(id, row);
            history.measured.insert(id, EDIT_KIND);
            history.stored_bodies.insert(id, Vec::new());
        }
        history
    }

    #[test]
    fn faces_of_several_bodies_are_deleted_one_body_at_a_time() {
        let side = |face: &str, from: [f64; 2], to: [f64; 2], z: f64| {
            let at = |p: [f64; 2]| json!({"x": p[0], "y": p[1], "z": z});
            json!({"edge": format!("{face} {from:?}"), "faces": [face], "supports": [],
                "start": at(from), "end": at(to),
                "interior": at([(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0]),
                "tangent": {"x": (to[0] - from[0]) / 4.0, "y": (to[1] - from[1]) / 4.0, "z": 0.0}})
        };
        let corners = [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]];
        let geometry: Vec<Value> = [("a", 1.0), ("b", 2.0), ("c", 3.0)]
            .iter()
            .flat_map(|(face, z)| {
                (0..4).map(move |i| side(face, corners[i], corners[(i + 1) % 4], *z))
            })
            .collect();
        let model = json!({"model": {"feature_input_topologies": [{
            "id": "state", "input_of": "step", "bodies": ["1", "2"], "faces": ["a", "b", "c"],
            "face_owners": [{"face": "a", "body": "1"}, {"face": "b", "body": "2"},
                {"face": "c", "body": "1"}],
            "edge_geometry": geometry}]}});
        let mut ctx = Context::testing(&model["model"]);
        ctx.named_bodies = vec![
            ("1".to_owned(), "First".to_owned()),
            ("2".to_owned(), "Second".to_owned()),
        ];
        let definition = json!({"heal": true, "faces": {"kind": "historical",
            "value": {"state": "state", "faces": ["a", "b", "c"]}}});
        let last = map(&json!({"id": "step"}), &definition, &mut ctx).unwrap();
        let [first] = ctx.extra.as_slice() else {
            panic!("{:?}", ctx.extra)
        };
        for (feature, body, heights) in [
            (first, "First", vec![1.0, 3.0]),
            (&last, "Second", vec![2.0]),
        ] {
            assert_eq!(feature["type"], "delete_face");
            assert_eq!(feature["body"], body);
            let picks: Vec<[f64; 3]> = serde_json::from_value(feature["faces"].clone()).unwrap();
            assert_eq!(picks.iter().map(|p| p[2]).collect::<Vec<_>>(), heights);
        }
    }

    #[test]
    fn a_run_is_offered_swapped_and_as_one() {
        let history = run_of(&["A", "B", "C"]);
        let offered = regroupings(&history, 0);
        let names = |one: &Regrouped| {
            one.history
                .features
                .iter()
                .map(|feature| feature["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let all: Vec<_> = offered.iter().map(names).collect();
        assert_eq!(
            all,
            [vec!["B", "A", "C"], vec!["A + B", "C"], vec!["A + B + C"]]
        );
        let merged = &offered[1].history;
        assert_eq!(merged.features[0]["faces"], json!([[0, 0, 0], [1, 0, 0]]));
        assert_eq!(offered[1].last, 2);
        assert_eq!(merged.sources.get(&2), Some(&1));
        assert!(!merged.stored_bodies.contains_key(&1));
        let swapped = &offered[0].history;
        assert_eq!(swapped.features[0]["id"], json!(1));
        assert!(!swapped.stored_bodies.contains_key(&1));
        assert!(swapped.stored_bodies.contains_key(&2));
    }

    #[test]
    fn an_extrude_gives_way_to_the_picked_faces() {
        let mut history = run_of(&["A"]);
        let picked = history.features[0].clone();
        history.features = vec![
            json!({"id": 9, "type": "sketch"}),
            json!({"id": 1, "type": "extrude", "sketch": 9, "name": "A"}),
        ];
        history.sources.insert(9, 0);
        history.as_picked.insert(1, picked);
        let offered = regroupings(&history, 0);
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].history.features.len(), 1);
        assert_eq!(offered[0].history.features[0]["type"], "delete_face");
        assert!(offered[0].history.as_picked.is_empty());
    }

    #[test]
    fn a_step_alone_or_without_a_record_is_left_as_it_is() {
        assert!(regroupings(&run_of(&["A"]), 0).is_empty());
        let mut history = run_of(&["A", "B"]);
        history.stored_bodies.remove(&2);
        assert!(regroupings(&history, 0).is_empty());
    }
}
