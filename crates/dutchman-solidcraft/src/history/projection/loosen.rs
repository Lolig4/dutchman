//! Holds a sketch does without.
//!
//! A sketch its source leaves short of dimensions gets holds, since a solver may settle that
//! freedom anywhere when a dimension changes ([`super::super::dof`]). A SolidCraft that moves
//! only what the changed dimension forces leaves the loose points where they are by itself. A
//! hold then adds nothing but one more equation to meet, so it is taken out. Whether that is so
//! is not read from a version: every dimension of the sketch is changed, with the holds and
//! without.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::super::History;
use super::{consumers, inspect_sketch, observe, places, put, roll, unchanged, Runner};

/// How far apart (mm) a point may lie in two solutions that count as the same.
const SAME: f64 = 1e-6;

/// A coordinate a hold keeps: the id of its point, and the axis.
type Kept = (String, usize);

/// Takes the holds out of every sketch that keeps what they hold in place without them,
/// whichever of its dimensions changes. The solution without them then meets the holds too; where
/// the rest of the sketch has two such solutions, either may be the one found.
pub(in crate::history) fn loosen(history: &mut History, run: &mut Runner<'_>) {
    for (sketch, holds) in std::mem::take(&mut history.holds) {
        let id = |feature: &Value| feature.get("id").and_then(Value::as_u64);
        let Some(at) = history.features.iter().position(|f| id(f) == Some(sketch)) else {
            continue;
        };
        let Some(held) = history.features.get(at).cloned() else {
            continue;
        };
        let (Some(loose), Some(kept)) = (without(&held, &holds), kept(&held, &holds)) else {
            continue;
        };
        let tried = with_holds(history, sketch, &held, run).and_then(|before| {
            put(history, at, &loose);
            stays_without(history, sketch, &held, (&kept, holds.len()), &before, run)
        });
        if tried != Ok(true) {
            put(history, at, &held);
        }
    }
}

/// `feature` without the constraints `holds`; `None` where it doesn't have them all.
fn without(feature: &Value, holds: &[String]) -> Option<Value> {
    let mut feature = feature.clone();
    let rows = feature
        .pointer_mut("/sketch/constraints")
        .and_then(Value::as_array_mut)?;
    let count = rows.len();
    rows.retain(|row| {
        let id = row.get("id").and_then(Value::as_str);
        !id.is_some_and(|id| holds.iter().any(|hold| hold == id))
    });
    (count - rows.len() == holds.len()).then_some(feature)
}

/// The coordinates of `feature`'s points that its constraints `holds` keep.
fn kept(feature: &Value, holds: &[String]) -> Option<Vec<Kept>> {
    let points = feature.pointer("/sketch/points")?.as_array()?;
    let rows = feature.pointer("/sketch/constraints")?.as_array()?;
    let mut kept = Vec::new();
    for row in rows {
        let id = row.get("id").and_then(Value::as_str);
        if !id.is_some_and(|id| holds.iter().any(|hold| hold == id)) {
            continue;
        }
        let axes: &[usize] = match row.get("type")?.as_str()? {
            "distance_x" => &[0],
            "distance_y" => &[1],
            "coincident" => &[0, 1],
            _ => return None,
        };
        // A hold runs from the origin, the first point.
        let ends = ["p", "q"].map(|key| row.get(key).and_then(Value::as_u64));
        let place = ends.into_iter().flatten().find(|&place| place != 0)?;
        let point = points.get(usize::try_from(place).ok()?)?.get("id")?;
        let point = point.as_str()?;
        kept.extend(axes.iter().map(|&axis| (point.to_owned(), axis)));
    }
    Some(kept)
}

/// What a sketch shows with its holds: its consumers' bodies, and itself after each edit.
struct Before {
    seen: super::Observed,
    edited: Vec<Value>,
}

fn with_holds(
    history: &History,
    sketch: u64,
    feature: &Value,
    run: &mut Runner<'_>,
) -> Result<Before, String> {
    let edited = edits(history, sketch, feature, run)?;
    let seen = observe(history, &steps(history, sketch), run)?;
    Ok(Before { seen, edited })
}

fn steps(history: &History, sketch: u64) -> Vec<u64> {
    std::iter::once(sketch)
        .chain(consumers(history, sketch))
        .collect()
}

/// Whether the sketch, now without its `count` holds, has the coordinates `kept` where they were
/// `before`, as drawn and after each edit, and gives the same bodies. An edit that doesn't solve with the holds says nothing about them.
fn stays_without(
    history: &History,
    sketch: u64,
    feature: &Value,
    (kept, count): (&[Kept], usize),
    before: &Before,
    run: &mut Runner<'_>,
) -> Result<bool, String> {
    let now = edits(history, sketch, feature, run)?;
    let solved = |shown: &Value| shown.get("status").and_then(Value::as_str) == Some("solved");
    let same = before.edited.len() == now.len()
        && before
            .edited
            .iter()
            .zip(&now)
            .all(|(held, loose)| !solved(held) || solved(loose) && in_place(kept, held, loose));
    if !same {
        return Ok(false);
    }
    let mut seen = observe(history, &steps(history, sketch), run)?;
    // It is freer now and has fewer constraints, by the holds.
    seen.dof = before.seen.dof;
    seen.constraints += count;
    unchanged(&before.seen, &seen).map(|()| true)
}

fn in_place(kept: &[Kept], a: &Value, b: &Value) -> bool {
    let (a, b) = (places(a), places(b));
    kept.iter().all(
        |(point, axis)| match (a.get(point.as_str()), b.get(point.as_str())) {
            (Some(a), Some(b)) => (a[*axis] - b[*axis]).abs() <= SAME,
            _ => false,
        },
    )
}

/// The sketch as drawn, and with each of its dimensions a tenth larger and a tenth smaller.
fn edits(
    history: &History,
    sketch: u64,
    feature: &Value,
    run: &mut Runner<'_>,
) -> Result<Vec<Value>, String> {
    let mut names = BTreeSet::new();
    for row in feature
        .pointer("/sketch/constraints")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if row.get("driven").and_then(Value::as_bool) != Some(true) {
            names.extend(row.get("param").and_then(Value::as_str));
        }
    }
    let mut script = vec![roll(sketch), inspect_sketch(sketch)];
    let set = |name: &str, expression: String| {
        json!({"command": "parameters.change",
            "params": {"name": name, "expression": expression}})
    };
    for name in names {
        let written = history
            .params
            .iter()
            .find(|param| param.get("name").and_then(Value::as_str) == Some(name))
            .and_then(|param| param.get("expr")?.as_str())
            .ok_or("a dimension has no parameter")?;
        for factor in ["1.1", "0.9"] {
            script.push(set(name, format!("({written}) * {factor}")));
            script.push(inspect_sketch(sketch));
            script.push(set(name, written.to_owned()));
        }
    }
    let shown = run(history, &[sketch], &script)?;
    if shown.len() != script.len() {
        return Err("SolidCraft stopped before the last edit".to_owned());
    }
    let looks = script
        .iter()
        .map(|command| command.get("command").and_then(Value::as_str) == Some("sketch.inspect"));
    Ok(shown
        .into_iter()
        .zip(looks)
        .filter_map(|(shown, look)| look.then_some(shown))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held() -> History {
        let mut history = History::default();
        history.params = vec![json!({"name": "W", "expr": "4 mm", "unit": "mm"})];
        history.features = vec![
            json!({"id": 3, "type": "sketch", "sketch": {"points": [{"id": "origin"},
                {"id": "p1"}, {"id": "p2"}, {"id": "p3"}], "constraints": [
                {"id": "k1", "type": "distance_x", "p": 1, "q": 2, "value": 4.0, "param": "W"},
                {"id": "k2", "type": "distance_y", "p": 3, "q": 0, "value": 1.0}]}}),
            json!({"id": 4, "type": "extrude", "sketch": 3}),
        ];
        history.holds = vec![(3, vec!["k2".to_owned()])];
        history
    }

    /// A solver that moves the loose point by `drift` when the width is edited and nothing holds
    /// it; with `stuck`, no edit solves while it is held.
    fn solver(
        drift: f64,
        stuck: bool,
    ) -> impl FnMut(&History, &[u64], &[Value]) -> Result<Vec<Value>, String> {
        move |history, _, script| {
            let rows = history.features[0].pointer("/sketch/constraints");
            let rows = rows.and_then(Value::as_array).map_or(0, Vec::len);
            let mut width = "4 mm".to_owned();
            let look = |command: &Value| match command["command"].as_str() {
                Some("parameters.change") => {
                    assert_eq!(command["params"]["name"], "W");
                    width = command["params"]["expression"].as_str().unwrap().to_owned();
                    json!({})
                }
                Some("sketch.inspect") => {
                    let edited = width != "4 mm";
                    let y = if edited && rows == 1 { drift } else { 0.0 };
                    let fails = edited && stuck && rows == 2;
                    json!({"status": if fails { "failed" } else { "solved" }, "dof": 2 - rows,
                        "constraints": vec![json!({}); rows],
                        // Another point takes the other of its two places.
                        "points": [{"id": "p3", "at": [4.0, y - 1.0]},
                            {"id": "p2", "at": [if rows == 1 { 1.0 } else { -1.0 }, 0.0]}]})
                }
                _ => json!({"bodies": [{"name": "Body1", "faces": 6, "volume_mm3": 8.0}]}),
            };
            Ok(script.iter().map(look).collect())
        }
    }

    #[test]
    fn a_hold_goes_where_the_loose_point_stays_by_itself() {
        for (drift, stuck, kept) in [
            (0.0, false, 1),
            (1e-9, false, 1),
            (0.3, false, 2),
            (0.3, true, 1),
        ] {
            let mut history = held();
            loosen(&mut history, &mut solver(drift, stuck));
            let rows = &history.features[0]["sketch"]["constraints"];
            assert_eq!(rows.as_array().map(Vec::len), Some(kept), "{drift} {stuck}");
            assert_eq!(rows[0]["id"], "k1");
        }
    }

    #[test]
    fn a_hold_stays_where_solidcraft_does_not_answer() {
        let mut history = held();
        let features = history.features.clone();
        loosen(&mut history, &mut |_: &History, _: &[u64], _: &[Value]| {
            Err("stopped".to_owned())
        });
        assert_eq!(history.features, features);
    }
}
