//! A part as real ones are recorded: several bodies, one of them without a volume that can be
//! read, a fillet SolidCraft refuses while its tangent chain is on, and a step behind it.

use super::infer::{built, judged, settle, Check, Fit, Host, Measure};
use super::{extrude, measure_unread, Context, History};
use crate::verify::{profile_bodies_differ, Placed, StoredBody};
use dutchman_core::{InferredAgainst, Report};
use serde_json::{json, Value};

/// The body with a volume in the record, the one the fillet left alone, of which only the place
/// is recorded, and the filleted one, whose recorded volume cannot be read.
const AT: [f64; 3] = [0.0, 9.0, 50.0];

fn recorded() -> Vec<StoredBody> {
    let body = |x, volume, faces: Option<u64>| StoredBody {
        lengths: None,
        center: [x, 0.0, 0.0],
        exact: true,
        volume,
        volume_bound: 0.0,
        faces,
        merged: faces.map(|faces| faces - 1),
        complete: false,
    };
    vec![
        body(AT[0], Some(5.0), Some(8)),
        body(AT[1], None, None),
        body(AT[2], None, Some(8)),
    ]
}

fn placed(x: f64, volume: f64) -> Placed {
    Placed {
        lengths: None,
        center: Some([x, 0.0, 0.0]),
        size: Some(10.0),
        volume: Some(volume),
        faces: Some(7),
        kernel_faces: Some(9),
    }
}

/// SolidCraft holding this part.
struct Part {
    /// The volume the filleted body gets without the chain; the record has 55.
    unchained: f64,
    /// Whether it refuses the step on trial too.
    refuses_step: bool,
    /// The recorded bodies it measures.
    measures: Vec<Placed>,
    measured: usize,
}

impl Part {
    fn new() -> Self {
        Self {
            unchained: 55.0,
            refuses_step: false,
            measures: vec![placed(AT[0], 5.0), placed(AT[2], 55.0)],
            measured: 0,
        }
    }
}

impl Host for Part {
    fn refuses(&mut self, prefix: &History) -> Option<String> {
        prefix.features.iter().find_map(|step| {
            let chained = step["type"] == "fillet" && step.get("tangent_chain").is_none();
            (chained || self.refuses_step && step["name"] == "Step").then(|| {
                let name = step["name"].as_str().unwrap();
                format!("feature \"{name}\" failed: no room")
            })
        })
    }

    fn fit(&mut self, prefix: &History, stored: Option<&[StoredBody]>, _: bool, _: bool) -> Fit {
        if let Some(why) = self.refuses(prefix) {
            return Fit::Differs(why);
        }
        let bodies = [(AT[0], 5.0), (AT[1], 1.0), (AT[2], self.unchained)];
        let bodies = bodies.map(|(x, volume)| placed(x, volume));
        match profile_bodies_differ(stored, Some(&bodies)) {
            Some(why) => Fit::Differs(why),
            None => Fit::Matches(Measure {
                against: InferredAgainst::StoredBodies,
                deviation: None,
            }),
        }
    }

    fn recorded_bodies(&mut self, _: &str) -> Vec<Placed> {
        self.measured += 1;
        self.measures.clone()
    }
}

/// The history up to the fillet, with its recorded bodies as far as they can be known.
fn part(host: &mut Check<'_>) -> History {
    let mut stored = recorded();
    measure_unread(&json!({"id": "f:rim"}), &mut stored, host);
    History {
        features: vec![json!({"id": 1, "type": "fillet", "name": "Rim"})],
        sources: [(1, 0)].into(),
        stored_bodies: [(1, stored)].into(),
        ..History::default()
    }
}

fn model() -> Value {
    json!({"features": [], "feature_result_topologies": [
        {"id": "r", "output_of": "f:block", "members": [{"kind": "body", "id": "1"}]}]})
}

/// What a trial of the step behind the fillet finds, whether the fillet still has its chain
/// then, and how many losses are told.
fn trial(host: Part) -> (Fit, bool, usize) {
    let after = part(&mut Part::new()).stored_bodies[&1].clone();
    behind(host, |step, ctx, report, history, host| {
        let (trial, fit) = judged(
            (step, None),
            ctx,
            report,
            history,
            &[],
            &mut None,
            host,
            |prefix, check| check.fit(prefix, Some(&after), false, false),
        )
        .unwrap();
        assert_eq!(trial.mapped["name"], "Step");
        fit
    })
}

/// What `ask` finds of the step behind the fillet, whether the fillet still has its chain then,
/// and how many losses are told.
fn behind<T>(
    mut host: Part,
    ask: impl FnOnce(&Value, &Context<'_>, &mut Report, &mut History, &mut Part) -> T,
) -> (T, bool, usize) {
    let model = model();
    let mut ctx = Context::testing(&model);
    let block = json!({"id": "f:block", "name": "Block", "outputs": []});
    extrude::body_names(&block, &mut ctx, "new_body").unwrap();
    let step = json!({"id": "f:step", "ordinal": 2, "name": "Step", "suppressed": false,
        "definition": {"kind": "operation", "value": {"kind": "delete_body", "value": {
            "bodies": {"kind": "generated", "value": {
                "bodies": [{"feature": "f:block", "local_id": "1"}], "native": "n"}},
            "mode": "delete_selected"}}},
        "dependencies": [], "source_properties": {}, "source_content": [], "outputs": []});
    let mut history = part(&mut host);
    let mut report = Report::default();
    let found = ask(&step, &ctx, &mut report, &mut history, &mut host);
    let chained = history.features[0].get("tangent_chain").is_none();
    (found, chained, report.losses().len())
}

#[test]
fn only_the_body_without_a_readable_volume_is_measured() {
    let mut host = Part::new();
    let history = part(&mut host);
    let volumes = |stored: &[StoredBody]| stored.iter().map(|b| b.volume).collect::<Vec<_>>();
    assert_eq!(
        volumes(&history.stored_bodies[&1]),
        [Some(5.0), None, Some(55.0)]
    );
    assert_eq!(host.measured, 1);
    // Nothing is asked where every recorded shape has its volume.
    let mut read = recorded();
    read.truncate(2);
    assert!(!measure_unread(
        &json!({"id": "f:rim"}),
        &mut read,
        &mut host
    ));
    assert_eq!(host.measured, 1);
    // No measured body, or more than one, where the record has it.
    for measures in [
        vec![placed(AT[0], 5.0), placed(20.0, 55.0)],
        vec![placed(AT[2], 55.0), placed(AT[2], 56.0)],
    ] {
        let mut host = Part {
            measures,
            ..Part::new()
        };
        let history = part(&mut host);
        assert_eq!(volumes(&history.stored_bodies[&1]), [Some(5.0), None, None]);
    }
}

#[test]
fn a_recovered_profile_is_held_to_every_body_with_recorded_faces() {
    for (measures, held) in [(Part::new().measures, true), (Vec::new(), false)] {
        let mut history = part(&mut Part {
            measures,
            ..Part::new()
        });
        let stored = |history: &History| history.recovered()[0].stored.is_some();
        history.measured.insert(1, super::EDIT_KIND);
        assert!(stored(&history));
        history.measured.insert(1, super::recovered_profile::KIND);
        assert_eq!(stored(&history), held);
    }
}

#[test]
fn a_trial_counts_against_its_step_only_where_that_step_itself_fails() {
    // The fillet before it is refused: it is settled, and the step tried again.
    let (fit, chained, notes) = trial(Part::new());
    assert!(matches!(fit, Fit::Matches(_)));
    assert_eq!((chained, notes), (false, 1));
    // The step itself is refused, once the fillet is settled.
    let (fit, chained, _) = trial(Part {
        refuses_step: true,
        ..Part::new()
    });
    assert!(matches!(fit, Fit::Differs(why) if why.starts_with("feature \"Step\" failed")));
    assert!(!chained);
}

#[test]
fn a_fillet_the_record_does_not_confirm_keeps_its_chain() {
    // Another body than the recorded one; and, without the measured volume, the joined faces
    // alone, which prove none. Nothing is known of the step then.
    for host in [
        Part {
            unchained: 56.0,
            ..Part::new()
        },
        Part {
            measures: Vec::new(),
            ..Part::new()
        },
    ] {
        let (fit, chained, notes) = trial(host);
        assert!(matches!(fit, Fit::Unknown));
        assert_eq!((chained, notes), (true, 0));
    }
}

#[test]
fn a_replay_that_stops_at_the_fillet_settles_it_the_same_way() {
    let model = model();
    let ctx = Context::testing(&model);
    let why = "feature \"Rim\" failed: no room";
    for (unchained, settled) in [(55.0, true), (56.0, false)] {
        let mut host = Part {
            unchained,
            ..Part::new()
        };
        let mut history = part(&mut host);
        let mut report = Report::default();
        let done = settle(why, &ctx, &mut report, &mut history, &[], &mut host);
        assert_eq!(done, settled);
        assert_eq!(history.features[0].get("tangent_chain").is_some(), settled);
        assert_eq!(report.losses().len(), usize::from(settled));
    }
}

#[test]
fn a_step_behind_a_fillet_that_stays_refused_is_not_taken_for_built() {
    let refusal = |host| {
        behind(host, |step, ctx, report, history, host| {
            built(step, ctx, report, history, &[], host).unwrap().1
        })
    };
    assert_eq!(refusal(Part::new()), (None, false, 1));
    // The record doesn't confirm the fillet without its chain, so it stays as it was.
    let (why, chained, notes) = refusal(Part {
        unchained: 56.0,
        ..Part::new()
    });
    assert!(why.unwrap().starts_with("feature \"Rim\" failed"));
    assert_eq!((chained, notes), (true, 0));
}

#[test]
fn a_measured_body_is_not_given_to_two_recorded_ones() {
    // Two shapes near each other, of which only one could be measured: which one is not known.
    let mut stored = recorded();
    stored[2].center = [AT[1] + 0.2, 0.0, 0.0];
    stored[1].faces = Some(8);
    let mut host = Part {
        measures: vec![placed(AT[1] + 0.1, 55.0)],
        ..Part::new()
    };
    let feature = json!({"id": "f:rim"});
    assert!(!measure_unread(&feature, &mut stored, &mut host));
    assert!(stored[1..].iter().all(|body| body.volume.is_none()));
}
