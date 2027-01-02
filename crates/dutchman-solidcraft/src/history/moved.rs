//! Bodies the source ends with in another component: it moves them there, or makes them there with
//! a base feature that names no component. The history that makes them ends without them, but
//! nothing in it takes them away: no step of a component's own timeline does. A complete history
//! gets a Remove of exactly these bodies at its end; the component they are in has its own.
//!
//! Which bodies these are is what the source records ([`recorded`]), and a rebuilt body is taken
//! for one of them only where it has the recorded place, volume and faces ([`pair`]). A body too
//! many that is not recorded as moved stays, and is a difference.

use std::collections::{BTreeMap, BTreeSet};

use dutchman_core::design_history::states::{RecordedBody, StateIndex};
use dutchman_core::Model;
use serde_json::{json, Value};

use super::History;
use crate::verify::{profile_bodies_differ, Placed, StoredBody};

/// The step that takes them away.
pub(crate) const REMOVE: &str = "Remove bodies moved to other components";

/// The bodies made here that the source has in another component than `model` holds, each as the
/// last step here that changed it left it. One that the component ends with after all is none of them.
pub(crate) fn recorded(model: &Model) -> Vec<RecordedBody> {
    let states = StateIndex::new(&model.ir);
    let mut moved = states.bodies_elsewhere();
    for body in &model.ir.geometry.bodies {
        moved.remove(body.id.as_str());
    }
    let mut last: BTreeMap<String, RecordedBody> = BTreeMap::new();
    if moved.is_empty() {
        return Vec::new();
    }
    for feature in &model.ir.design.features {
        let after = states.recorded(feature.id.as_str()).map(|step| step.after);
        for body in after.into_iter().flatten() {
            let later = |known: &RecordedBody| known.state >= body.state;
            if moved.contains(&body.id) && !last.get(&body.id).is_some_and(later) {
                last.insert(body.id.clone(), body);
            }
        }
    }
    last.into_values().collect()
}

/// Whether the history goes on with the moved body `id`: it gave the body's name to the id the
/// source holds it under after the move as well, later in `named`.
pub(crate) fn handed_on(named: &[(String, String)], id: &str) -> bool {
    let Some(at) = named.iter().rposition(|(known, _)| known == id) else {
        return false;
    };
    let mut later = named.iter().skip(at);
    let name = later.next().map(|(_, name)| name);
    later.any(|(_, held)| Some(held) == name)
}

/// Which of the bodies `replayed` each of the `moved` ones is, by its source id and its measures.
/// A name the history gave the id (`named`) counts where its body has the measures; otherwise the
/// one body with them that the history does not know as another one. `Err` says why there is none
/// that is certain.
pub(crate) fn pair(
    moved: &[(String, StoredBody)],
    named: &[(String, String)],
    replayed: &[(String, Placed)],
) -> Vec<Result<String, &'static str>> {
    let once = |name: &str| replayed.iter().filter(|(other, _)| other == name).count() == 1;
    let own = |id: &str, name: &str| {
        named
            .iter()
            .any(|(known, held)| known == id && held == name)
    };
    let mut found: Vec<Result<String, &'static str>> = moved
        .iter()
        .map(|(id, stored)| {
            let fits: Vec<&String> = replayed
                .iter()
                .filter(|(name, placed)| once(name) && is(stored, placed))
                .map(|(name, _)| name)
                .collect();
            let mut by_name = fits.iter().filter(|name| own(id, name));
            if let (Some(name), None) = (by_name.next(), by_name.next()) {
                return Ok((*name).clone());
            }
            let others = |name: &str| {
                let mut known = named.iter().filter(|(_, held)| held == name);
                known.any(|(known, _)| !known.is_empty() && known != id)
            };
            let mut free = fits.iter().filter(|name| !others(name));
            match (free.next(), free.next()) {
                (Some(name), None) => Ok((*name).clone()),
                (Some(_), Some(_)) => Err("several rebuilt bodies have its place and measures"),
                (None, _) => Err("no rebuilt body has its place, volume and faces"),
            }
        })
        .collect();
    let taken: Vec<String> = found.iter().flatten().cloned().collect();
    for one in &mut found {
        if matches!(one, Ok(name) if taken.iter().filter(|other| *other == name).count() > 1) {
            *one = Err("one rebuilt body has the place and measures of two moved ones");
        }
    }
    found
}

/// Whether `placed` is the recorded body, with nothing left unmeasured.
fn is(stored: &StoredBody, placed: &Placed) -> bool {
    let measured = placed.center.is_some()
        && placed.size.is_some()
        && stored.volume.is_some()
        && placed.volume.is_some()
        && stored.faces.is_some()
        && placed.faces.is_some();
    measured
        && profile_bodies_differ(
            Some(std::slice::from_ref(stored)),
            Some(std::slice::from_ref(placed)),
        )
        .is_none()
}

impl History {
    /// Adds the step that takes the bodies `names` away, where the source's own last step stands:
    /// at the end, or before the rollback bar.
    pub(crate) fn take_out(&mut self, names: &[String]) {
        let id = self.next_id;
        self.next_id = id.saturating_add(1);
        let step = json!({"id": id, "name": REMOVE, "type": "remove", "suppressed": false,
            "bodies": names});
        let at = self.live_features().len();
        self.features.insert(at, step);
        if let Some(marker) = self.marker.as_mut().filter(|marker| **marker == at) {
            *marker = at.saturating_add(1);
        }
        self.taken_out = Some(id);
        let gone: BTreeSet<&str> = names.iter().map(String::as_str).collect();
        self.looks.retain(|name, _| !gone.contains(name.as_str()));
        self.hidden_bodies
            .retain(|name| !gone.contains(name.as_str()));
        self.face_looks.retain(|look| {
            let body = look.get("body").and_then(Value::as_str);
            !body.is_some_and(|body| gone.contains(body))
        });
    }

    /// Drops that step again: a history that stops earlier has all its bodies taken away.
    pub(crate) fn put_back(&mut self) {
        let Some(id) = self.taken_out.take() else {
            return;
        };
        let is = |feature: &Value| feature.get("id").and_then(Value::as_u64) == Some(id);
        if let Some(at) = self.features.iter().position(is) {
            self.features.remove(at);
            if let Some(marker) = self.marker.as_mut().filter(|marker| **marker > at) {
                *marker = marker.saturating_sub(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    /// A 10 mm cube around `x`, as the source records it and as a replay measures it.
    fn stored(x: f64) -> StoredBody {
        StoredBody::measured(&placed(x)).unwrap()
    }

    fn placed(x: f64) -> Placed {
        Placed {
            lengths: Some([10.0; 3]),
            center: Some([x, 5.0, 5.0]),
            size: Some(300.0_f64.sqrt()),
            volume: Some(1000.0),
            faces: Some(6),
            kernel_faces: None,
        }
    }

    fn replayed(bodies: &[(&str, f64)]) -> Vec<(String, Placed)> {
        let one = |(name, x): &(&str, f64)| ((*name).to_owned(), placed(*x));
        bodies.iter().map(one).collect()
    }

    fn named(names: &[(&str, &str)]) -> Vec<(String, String)> {
        let one = |(id, name): &(&str, &str)| ((*id).to_owned(), (*name).to_owned());
        names.iter().map(one).collect()
    }

    #[test]
    fn each_moved_body_is_the_one_with_its_place_and_measures() {
        let moved = [
            ("a".to_owned(), stored(5.0)),
            ("b".to_owned(), stored(45.0)),
        ];
        let bodies = replayed(&[("Two", 45.0), ("Kept", 25.0), ("One", 5.0)]);
        let found = pair(&moved, &[], &bodies);
        assert_eq!(found, [Ok("One".to_owned()), Ok("Two".to_owned())]);
        // The history's name for an id counts only for a body with its measures.
        let swapped = named(&[("a", "Two"), ("b", "One")]);
        assert!(pair(&moved, &swapped, &bodies).iter().all(Result::is_err));
        // Another volume, another face count or an unmeasured one is another body.
        let changes: [fn(&mut Placed); 4] = [
            |body| body.volume = Some(900.0),
            |body| body.faces = Some(9),
            |body| body.volume = None,
            |body| body.faces = None,
        ];
        for change in changes {
            let mut other = bodies.clone();
            change(&mut other[2].1);
            let found = pair(&moved, &named(&[("a", "One")]), &other);
            assert!(found[0].is_err());
            assert_eq!(found[1], Ok("Two".to_owned()));
        }
    }

    #[test]
    fn two_equal_bodies_in_one_place_are_told_by_name_or_not_at_all() {
        let moved = [("a".to_owned(), stored(5.0))];
        let bodies = replayed(&[("One", 5.0), ("Two", 5.0)]);
        assert!(pair(&moved, &[], &bodies)[0].is_err());
        for name in ["One", "Two"] {
            let found = pair(&moved, &named(&[("a", name)]), &bodies);
            assert_eq!(found, [Ok(name.to_owned())]);
        }
        // What the history knows as another body is none of the moved ones.
        let found = pair(&moved, &named(&[("b", "One")]), &bodies);
        assert_eq!(found, [Ok("Two".to_owned())]);
        assert!(pair(&moved, &named(&[("b", "One"), ("c", "Two")]), &bodies)[0].is_err());
        // One body doesn't stand for two moved ones.
        let both = [("a".to_owned(), stored(5.0)), ("b".to_owned(), stored(5.0))];
        let found = pair(&both, &[], &replayed(&[("One", 5.0)]));
        assert!(found.iter().all(Result::is_err));
    }

    #[test]
    fn the_step_that_takes_bodies_away_stands_last_and_goes_again() {
        for (marker, at) in [(None, 3), (Some(2), 2)] {
            let mut history = History {
                features: (1..4)
                    .map(|id| json!({"id": id, "type": "extrude"}))
                    .collect(),
                next_id: 4,
                marker,
                hidden_bodies: ["Moved".to_owned(), "Kept".to_owned()].into(),
                ..History::default()
            };
            history.take_out(&["Moved".to_owned()]);
            let step = &history.features[at];
            assert_eq!(
                (&step["type"], &step["name"]),
                (&json!("remove"), &json!(REMOVE))
            );
            assert_eq!(step["bodies"], json!(["Moved"]));
            assert_eq!((step["id"].as_u64(), history.next_id), (Some(4), 5));
            assert_eq!(history.marker, marker.map(|marker| marker + 1));
            assert_eq!(history.hidden_bodies.iter().collect::<Vec<_>>(), ["Kept"]);
            history.put_back();
            assert!(history
                .features
                .iter()
                .all(|step| step["type"] == "extrude"));
            assert_eq!((history.features.len(), history.marker), (3, marker));
        }
    }
}
