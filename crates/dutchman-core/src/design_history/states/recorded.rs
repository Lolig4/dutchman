//! The bodies a feature changed, as the stored states on both sides of it hold them.

use std::collections::BTreeSet;

use cadmpeg_ir::design::evaluation::StateBase;
use cadmpeg_ir::document::Topology;

use super::measures::{holders, touched, Holders};
use super::{input_evaluation, StateIndex};

/// One body in one stored state.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedBody {
    /// The body's id, the same in every state that holds it.
    pub id: String,
    /// The evaluation that holds the state; `None` for the design as it ends.
    pub evaluation: Option<String>,
    /// Where the state stands in the timeline: equal for two bodies of one state.
    pub state: usize,
    /// The records of the body alone.
    pub records: Topology,
}

/// The bodies a feature changed, made or consumed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recorded {
    /// Those bodies before the feature.
    pub before: Vec<RecordedBody>,
    /// Those bodies after it.
    pub after: Vec<RecordedBody>,
}

/// The records of `body` in `records`, with those it shares.
fn alone(records: &Topology, held: &Holders<'_>, body: &str) -> Topology {
    crate::ir_retain::geometry(records, &|id| {
        held.get(id)
            .is_some_and(|by| by.is_none_or(|by| by == body))
    })
}

impl StateIndex<'_> {
    /// The bodies that differ between the states before and after `feature`. `None` when the
    /// design does not store both.
    pub fn recorded(&self, feature: &str) -> Option<Recorded> {
        let place = self.outputs.places.get(feature)?;
        let before = input_evaluation(self, feature, None)?;
        let after = self.evaluations.at(place.scope, &place.after);
        let rank = |position| self.outputs.positions.get(position).copied();
        let (old, new) = (
            self.resolve(before)?,
            match after {
                Some(after) => Some(self.resolve(after)?),
                None => None,
            },
        );
        let (old, new) = (
            old.state.records(),
            new.as_ref()
                .map_or(&self.ir.geometry, |state| state.state.records()),
        );
        let (held_old, held_new) = (holders(old), holders(new));
        // Each state is stated as a change of a later one: the changes between the two states
        // name the bodies that can differ.
        let mut bodies: Option<BTreeSet<&str>> = Some(BTreeSet::new());
        let mut at = before;
        let mut seen = BTreeSet::new();
        while after.is_none_or(|after| after.id != at.id) {
            if !seen.insert(at.id.as_str()) {
                return None;
            }
            let content = at.content.as_ref()?;
            bodies = bodies.and_then(|mut bodies| {
                bodies.extend(touched(&content.delta, &[&held_old, &held_new])?);
                Some(bodies)
            });
            match &content.base {
                StateBase::Evaluation(base) => {
                    at = self.evaluations.ids.get(base.as_str()).copied()?;
                }
                // The design as it ends is the state after its last feature only.
                StateBase::Current(end) if after.is_none() && *end == place.after => break,
                _ => return None,
            }
        }
        let ids = |records: &Topology| -> BTreeSet<String> {
            let ids = records.bodies.iter().map(|body| body.id.as_str());
            ids.filter(|id| bodies.as_ref().is_none_or(|bodies| bodies.contains(id)))
                .map(str::to_owned)
                .collect()
        };
        let (had, has) = (ids(old), ids(new));
        let before_rank = match &before.of {
            cadmpeg_ir::design::refs::Evaluated::State(position) => rank(position)?,
            _ => return None,
        };
        let after_rank = rank(&place.after)?;
        let mut found = Recorded::default();
        for id in had.union(&has) {
            let one = had.contains(id).then(|| alone(old, &held_old, id));
            let other = has.contains(id).then(|| alone(new, &held_new, id));
            if one == other {
                continue;
            }
            found.before.extend(one.map(|records| RecordedBody {
                id: id.clone(),
                evaluation: Some(before.id.as_str().to_owned()),
                state: before_rank,
                records,
            }));
            found.after.extend(other.map(|records| RecordedBody {
                id: id.clone(),
                evaluation: after.map(|after| after.id.as_str().to_owned()),
                state: after_rank,
                records,
            }));
        }
        Some(found)
    }
}
