//! The face a sketch lies on, where the source says that it lies on one.
//!
//! The source projects that face into the sketch, and marks the projection. The face is the one
//! flat face in the plane of the sketch, facing the same way, whose edges run along all of its
//! lines and arcs. A sketch for which there is no such face, or more than one, keeps its fixed
//! plane.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::super::History;
use super::{
    faces_along, surveys, whole, written_curves, Curve, Face, Pending, Runner, Survey, NEAR,
};

/// A sketch on a face, and the written curves of the projection of that face.
pub(in crate::history) struct Support {
    sketch: u64,
    curves: Vec<String>,
}

/// The sketches of `history` on a face. They are known until the projections are linked.
pub(in crate::history) fn waiting(history: &History) -> Vec<Support> {
    let support = |pending: &Pending| {
        (!pending.support.is_empty()).then(|| Support {
            sketch: pending.sketch,
            curves: pending.support.clone(),
        })
    };
    history.projections.iter().filter_map(support).collect()
}

/// Puts each sketch of `supports` on its face, in the same place, and says which stay on a fixed
/// plane.
pub(in crate::history) fn place(
    history: &mut History,
    supports: &[Support],
    run: &mut Runner<'_>,
) -> Vec<(String, String)> {
    let fixed =
        |feature: &Value| feature.pointer("/plane/type").and_then(Value::as_str) == Some("custom");
    let mut sketches: Vec<(usize, &Support)> = Vec::new();
    for support in supports {
        let at = history.features.iter().position(|feature| {
            feature.get("id").and_then(Value::as_u64) == Some(support.sketch) && fixed(feature)
        });
        sketches.extend(at.map(|at| (at, support)));
    }
    if sketches.is_empty() {
        return Vec::new();
    }
    let ids: Vec<u64> = sketches.iter().map(|(_, support)| support.sketch).collect();
    let shown: Vec<Result<Survey, String>> = match surveys(history, &ids, run) {
        Ok(shown) => shown.into_iter().map(Ok).collect(),
        // One sketch's trouble must not take the others with it.
        Err(_) => ids
            .iter()
            .map(|id| {
                let mut one = surveys(history, &[*id], run)?;
                one.pop()
                    .ok_or_else(|| "SolidCraft gave no sketch".to_owned())
            })
            .collect(),
    };
    let mut left = Vec::new();
    for ((at, support), shown) in sketches.into_iter().zip(shown) {
        let point = shown.and_then(|shown| point_on(shown, &support.curves));
        let Some(feature) = history.features.get_mut(at) else {
            continue;
        };
        match point {
            Ok(point) => {
                if let Some(plane) = feature.get_mut("plane").and_then(Value::as_object_mut) {
                    plane.insert("type".to_owned(), json!("face"));
                    plane.insert("at".to_owned(), point);
                }
            }
            Err(why) => {
                let name = feature.get("name").and_then(Value::as_str);
                left.push((name.unwrap_or_default().to_owned(), why));
            }
        }
    }
    left
}

/// A point on the one face the sketch can lie on, by the projection `curves` of that face.
fn point_on(mut shown: Survey, curves: &[String]) -> Result<Value, String> {
    // A circle is a hole of the face, or all of its outline.
    for id in curves {
        if let Ok(written) = written_curves(&shown.sketch, std::slice::from_ref(id)) {
            shown.curves.extend(written);
        }
    }
    if shown.curves.is_empty() {
        return Err("no line or arc of it is written".to_owned());
    }
    let mut found = beneath(&shown)?;
    if found.is_empty() {
        // Its corners can lie a little off SolidCraft's, and SolidCraft can have several of its
        // edges in one piece.
        shown.loose = shown
            .curves
            .iter()
            .map(|curve| curve.id.clone())
            .collect::<BTreeSet<_>>();
        found = beneath(&shown)?;
    }
    match found.as_slice() {
        [face] => Ok(face.point.clone()),
        [] => Err("no face in its plane has edges along all of the curves of that face".to_owned()),
        _ => Err("several faces could be the one it lies on".to_owned()),
    }
}

/// The faces in the plane of the sketch whose edges run along all of its curves.
fn beneath(shown: &Survey) -> Result<Vec<Face>, String> {
    let mut faces = faces_along(shown)?;
    faces.retain(|face| {
        let along = |(i, curve): (usize, &Curve)| {
            let spans = face.spans.iter().filter(|span| span.0 == i);
            whole(curve, spans.map(|span| span.1).collect())
        };
        face.same_way && face.off <= NEAR && shown.curves.iter().enumerate().all(along)
    });
    Ok(faces)
}
