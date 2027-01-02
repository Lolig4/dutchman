use std::cell::RefCell;
use std::sync::atomic::AtomicUsize;

use dutchman_core::Report;
use serde_json::{json, Value};

use super::*;

/// A source feature: `m` rebuilt, `x` blocked, `i` imported, `s` a sketch.
fn row(n: usize, state: char) -> FeatureOutcome {
    FeatureOutcome {
        source_id: Some(format!("f{n}")),
        selected_face_ids: Vec::new(),
        fillet_order_evidence: None,
        blend_diagnostics: Default::default(),
        output: Default::default(),
        name: Some(format!("Step {n}")),
        kind: if state == 's' { "sketch" } else { "extrude" }.to_owned(),
        status: if state == 'x' {
            FeatureStatus::Blocked
        } else {
            FeatureStatus::Mapped
        },
        reason: (state == 'x').then(|| format!("no {n}")),
        ordinal: Some(n as u64),
        variant: None,
        profile_unverified: false,
        body_unchecked: false,
        reapplied: false,
        imported: state == 'i',
        final_body: false,
        inferred: None,
    }
}

pub(crate) fn mapping(states: &str) -> Mapping {
    Mapping {
        causes: Default::default(),
        notes: Report::default(),
        result: Ok(History::default()),
        features: states.chars().enumerate().map(|(n, c)| row(n, c)).collect(),
        references: History::default(),
        keep_sketches: false,
    }
}

struct Run(Mapping);

impl Attempt for Run {
    fn mapping(&self) -> &Mapping {
        &self.0
    }

    fn unmapped(&self) -> Option<usize> {
        None
    }
}

/// A history whose steps in `hard` can only be bridged: it stops at the first of them that is
/// not, and everything after that is blocked too.
/// A step in `broken` also stops it when bridged: its import does not work.
fn replayed(count: usize, hard: &[usize], broken: &[usize], retries: &Retries) -> Mapping {
    let mut states = String::new();
    for n in 0..count {
        let bridged = retries.bridges.contains_key(&format!("f{n}"));
        if states.contains('x') || broken.contains(&n) || (hard.contains(&n) && !bridged) {
            states.push('x');
        } else {
            states.push(if bridged { 'i' } else { 'm' });
        }
    }
    let mut found = mapping(&states);
    if let Some(at) = stop(&found) {
        found.causes.insert(at, Cause::Refused);
    }
    found
}

fn states(run: &Run) -> String {
    run.0
        .features
        .iter()
        .map(|row| match row.status {
            FeatureStatus::Blocked => 'x',
            _ if row.imported => 'i',
            _ => 'm',
        })
        .collect()
}

/// Runs the loop over a synthetic history, and gives the run kept and the bridges of each
/// whole run.
fn bridged(count: usize, hard: &[usize], unrecorded: &[&str]) -> (String, Vec<Vec<String>>) {
    looped(count, hard, &[], unrecorded)
}

fn looped(
    count: usize,
    hard: &[usize],
    broken: &[usize],
    unrecorded: &[&str],
) -> (String, Vec<Vec<String>>) {
    let whole = RefCell::new(Vec::new());
    let kept = run(
        &|id| !unrecorded.contains(&id),
        &AtomicUsize::new(0),
        Run(replayed(count, hard, broken, &Retries::default())),
        |retries| {
            whole
                .borrow_mut()
                .push(retries.bridges.keys().cloned().collect());
            Ok::<_, ()>(Run(replayed(count, hard, broken, retries)))
        },
        |retries| {
            let found = replayed(count, hard, broken, retries);
            let Some(at) = stop(&found) else {
                return Ok(None);
            };
            let cause = found.causes.get(&at).copied();
            Ok(next_for(
                &found.features[at],
                at,
                cause,
                retries,
                || false,
                || 0,
            ))
        },
    )
    .unwrap();
    (states(&kept), whole.into_inner())
}

#[test]
fn a_fillet_is_tried_without_its_chain_before_it_is_imported() {
    // Step 1 is a fillet that rebuilds only without its chain.
    let replayed = |retries: &Retries| {
        let mut found = mapping(if retries.unchained.contains_key("f1") {
            "mmm"
        } else {
            "mxx"
        });
        found.features[1].kind = "fillet".to_owned();
        if let Some(at) = stop(&found) {
            found.causes.insert(at, Cause::Refused);
        }
        found
    };
    let kept = run(
        &|_| true,
        &AtomicUsize::new(0),
        Run(replayed(&Retries::default())),
        |retries| Ok::<_, ()>(Run(replayed(retries))),
        |retries| {
            let found = replayed(retries);
            let Some(at) = stop(&found) else {
                return Ok(None);
            };
            let cause = found.causes.get(&at).copied();
            Ok(next_for(
                &found.features[at],
                at,
                cause,
                retries,
                || false,
                || 0,
            ))
        },
    )
    .unwrap();
    assert_eq!(states(&kept), "mmm");
}

#[test]
fn a_fillet_is_tried_in_every_arrangement_before_it_is_imported() {
    // Step 1 is a fillet that rebuilds only in one arrangement of its sets, or in none.
    let kept = |builds: Option<usize>| {
        let replayed = |retries: &Retries| {
            let way = retries.arranged.get("f1").copied();
            let mut found = mapping(if way.is_some() && way == builds {
                "mmm"
            } else if retries.bridges.contains_key("f1") {
                "mim"
            } else {
                "mxx"
            });
            found.features[1].kind = "fillet".to_owned();
            if let Some(at) = stop(&found) {
                found.causes.insert(at, Cause::Refused);
            }
            found
        };
        let ways = RefCell::new(Vec::new());
        let kept = run(
            &|_| true,
            &AtomicUsize::new(0),
            Run(replayed(&Retries::default())),
            |retries| Ok::<_, ()>(Run(replayed(retries))),
            |retries| {
                ways.borrow_mut()
                    .extend(retries.arranged.get("f1").copied());
                let found = replayed(retries);
                let Some(at) = stop(&found) else {
                    return Ok(None);
                };
                let cause = found.causes.get(&at).copied();
                let row = &found.features[at];
                Ok(next_for(row, at, cause, retries, || false, || 3))
            },
        )
        .unwrap();
        (states(&kept), ways.into_inner())
    };
    assert_eq!(kept(Some(2)), ("mmm".to_owned(), vec![1, 2]));
    // None builds: imported, and written as stated from then on.
    assert_eq!(kept(None), ("mim".to_owned(), vec![1, 2, 3, AS_STATED]));
}

#[test]
fn only_a_chain_that_is_on_is_switched_off() {
    let mut features = [
        serde_json::json!({"type": "fillet"}),
        serde_json::json!({"type": "extrude"}),
    ];
    assert!(super::super::unchain(features.iter_mut()));
    assert_eq!(features[0]["tangent_chain"], false);
    assert!(features[1].get("tangent_chain").is_none());
    assert!(!super::super::unchain(features.iter_mut()));
}

#[test]
fn a_chain_stays_on_where_the_record_has_no_measure_to_confirm_it() {
    let body = |faces| crate::verify::StoredBody {
        lengths: None,
        center: [0.0; 3],
        exact: false,
        volume: None,
        volume_bound: 0.0,
        faces,
        merged: None,
        complete: false,
    };
    let mut history = History {
        features: vec![serde_json::json!({"id": 7, "type": "fillet"})],
        ..History::default()
    };
    assert!(!super::super::unchain_recorded(&mut history, 7, 0));
    history.stored_bodies.insert(7, vec![body(None)]);
    assert!(!super::super::unchain_recorded(&mut history, 7, 0));
    assert!(history.features[0].get("tangent_chain").is_none());
    history.stored_bodies.insert(7, vec![body(Some(6))]);
    assert!(super::super::unchain_recorded(&mut history, 7, 0));
    assert_eq!(history.features[0]["tangent_chain"], false);
}

#[test]
fn a_refused_fillet_is_written_without_its_chain_where_the_record_confirms_it() {
    use super::super::infer::{Fit, Measure};
    let body = crate::verify::StoredBody {
        lengths: None,
        center: [0.0; 3],
        exact: false,
        volume: Some(5.0),
        volume_bound: 0.0,
        faces: None,
        merged: None,
        complete: false,
    };
    // The second source step, of two radii, is what SolidCraft refuses.
    let history = || History {
        features: vec![
            serde_json::json!({"id": 1, "type": "fillet", "name": "Rim"}),
            serde_json::json!({"id": 2, "type": "fillet", "name": "Foot"}),
            serde_json::json!({"id": 3, "type": "fillet", "name": "Foot (2)"}),
        ],
        sources: [(1, 0), (2, 1), (3, 1)].into(),
        stored_bodies: [(1, vec![body]), (3, vec![body])].into(),
        ..History::default()
    };
    let chains = |history: &History| -> Vec<bool> {
        let off = |feature: &serde_json::Value| feature.get("tangent_chain").is_none();
        history.features.iter().map(off).collect()
    };
    let matches = || {
        Ok(Fit::Matches(Measure {
            against: dutchman_core::InferredAgainst::StoredBodies,
            deviation: None,
        }))
    };
    let refusal = "feature \"Foot\" failed there: no room";
    let mut changed = history();
    let mut asked = Vec::new();
    let mut confirm = |_: &mut History, id: u64, _: bool, _: bool| {
        asked.push(id);
        matches()
    };
    let found = super::super::unchain_refused(&mut changed, refusal, &mut confirm);
    assert_eq!(found, Some(1));
    assert_eq!(chains(&changed), [true, false, false]);
    // It is refused without the chain too: nothing more to try.
    let again = super::super::unchain_refused(&mut changed, refusal, &mut confirm);
    assert_eq!(again, None);
    assert_eq!(
        asked,
        [3],
        "the body after the last of its features is compared"
    );
    // Another body, no record of one, or another step's refusal: the chain stays on.
    let mut other = |_: &mut History, _: u64, _: bool, _: bool| Ok(Fit::Differs(String::new()));
    let mut kept = history();
    let found = super::super::unchain_refused(&mut kept, refusal, &mut other);
    assert_eq!((found, chains(&kept)), (None, vec![true; 3]));
    let mut agree = |_: &mut History, _: u64, _: bool, _: bool| matches();
    let mut unknown = history();
    unknown.stored_bodies.clear();
    let found = super::super::unchain_refused(&mut unknown, refusal, &mut agree);
    assert_eq!((found, chains(&unknown)), (None, vec![true; 3]));
    let why = "feature \"Block\" failed there: no room";
    assert_eq!(
        super::super::unchain_refused(&mut unknown, why, &mut agree),
        None
    );
}

#[test]
fn a_probe_takes_the_blocked_steps_so_one_whole_run_bridges_them_all() {
    let (kept, whole) = bridged(6, &[1, 3], &[]);
    assert_eq!(kept, "mimimm");
    assert_eq!(whole, [["f1", "f3"]]);
}

#[test]
fn a_history_that_rebuilds_is_not_bridged() {
    let (kept, whole) = bridged(3, &[], &[]);
    assert_eq!(kept, "mmm");
    assert!(whole.is_empty());
}

#[test]
fn an_import_that_does_not_work_costs_no_whole_run() {
    let (kept, whole) = looped(4, &[1], &[1], &[]);
    assert_eq!(kept, "mxxx");
    assert!(whole.is_empty());
}

/// The loop with a probe of its own; the whole runs stop at the steps in `hard`.
fn probed(
    count: usize,
    hard: &[usize],
    mut probe: impl FnMut(&Retries, usize) -> Option<usize>,
) -> (String, Vec<Vec<String>>) {
    let whole = RefCell::new(Vec::new());
    let mut calls = 0;
    let kept = run(
        &|_| true,
        &AtomicUsize::new(0),
        Run(replayed(count, hard, &[], &Retries::default())),
        |retries| {
            whole
                .borrow_mut()
                .push(retries.bridges.keys().cloned().collect());
            Ok::<_, ()>(Run(replayed(count, hard, &[], retries)))
        },
        |retries| {
            calls += 1;
            Ok(probe(retries, calls).map(|at| {
                let reason = String::new();
                let cause = Cause::Refused;
                Next::Bridge(format!("f{at}"), Bridge { at, reason, cause })
            }))
        },
    )
    .unwrap();
    (states(&kept), whole.into_inner())
}

#[test]
fn a_probe_cannot_take_back_a_step_the_whole_run_confirmed() {
    // Behind the import of step 3, the probe calls the confirmed step 1 refused.
    let (kept, whole) = probed(6, &[3], |_, _| Some(1));
    assert_eq!(kept, "mmmimm");
    assert_eq!(whole, [["f3"]]);
}

#[test]
fn the_run_that_gets_furthest_is_kept() {
    let short = Run(mapping("mimxxx"));
    let long = Run(mapping("mimmmx"));
    let kept = further_of(further_of(None, long), short).unwrap();
    assert_eq!(states(&kept), "mimmmx");
    // An import nothing is rebuilt behind carries no history on.
    let useless = Run(mapping("mmmmmi"));
    assert_eq!(states(&further_of(Some(kept), useless).unwrap()), "mimmmx");
}

#[test]
fn a_step_without_recorded_bodies_stays_the_stop() {
    let (kept, whole) = bridged(4, &[1], &["f1"]);
    assert_eq!(kept, "mxxx");
    assert!(whole.is_empty());
}

#[test]
fn an_import_that_nothing_rebuilt_follows_is_taken_out_again() {
    let (kept, _) = bridged(3, &[2], &[]);
    assert_eq!(kept, "mmx");
    let (kept, _) = bridged(5, &[1, 4], &[]);
    assert_eq!(kept, "mimmx");
}

#[test]
fn an_earlier_bridge_drops_the_ones_chosen_after_it() {
    let at = |at| Bridge {
        at,
        reason: String::new(),
        cause: Cause::Refused,
    };
    let mut retries = Retries::default();
    retries.bridge("a".into(), at(2));
    retries.bridge("b".into(), at(5));
    retries.bridge("c".into(), at(3));
    assert_eq!(retries.bridges.keys().collect::<Vec<_>>(), ["a", "c"]);
}

#[test]
fn every_other_reading_is_tried_before_a_bridge() {
    let mut blocked = row(0, 'x');
    let none = Retries::default();
    let refused = Some(Cause::Refused);
    blocked.reason = Some(format!("{} it", super::super::CONTRADICTED));
    assert_eq!(
        next_for(&blocked, 0, refused, &none, || false, || 0),
        Some(Next::Contradicted("f0".into()))
    );
    let mut read = Retries::default();
    read.contradicted.insert("f0".into());
    assert!(matches!(
        next_for(&blocked, 0, refused, &read, || false, || 0),
        Some(Next::Bridge(..))
    ));
    blocked.kind = "fillet".to_owned();
    assert_eq!(
        next_for(&blocked, 0, refused, &read, || true, || 0),
        Some(Next::MergeFillets)
    );
    read.merge_fillets = true;
    let Some(Next::Unchain(id, stated)) = next_for(&blocked, 0, refused, &read, || true, || 0)
    else {
        panic!("the chain is switched off before anything else");
    };
    assert_eq!(id, "f0");
    assert!(read.unchain(id.clone(), stated.clone()));
    assert!(!read.unchain(id.clone(), stated.clone()));
    assert_eq!(
        next_for(&blocked, 0, refused, &read, || true, || 1),
        Some(Next::Arrange("f0".into(), 1))
    );
    read.arranged.insert("f0".into(), 1);
    // An arrangement that stops for want of an edge is followed by the next one all the same.
    assert_eq!(
        next_for(&blocked, 0, None, &read, || true, || 2),
        Some(Next::Arrange("f0".into(), 2))
    );
    assert!(matches!(
        next_for(&blocked, 0, refused, &read, || true, || 1),
        Some(Next::Bridge(..))
    ));
    // The import gives what stopped the fillet as stated, not what stopped the last way tried.
    let last = Bridge {
        at: 0,
        reason: "the last arrangement took the edge away".into(),
        cause: Cause::Refused,
    };
    read.bridge(id.clone(), last);
    assert_eq!(read.bridges.get(&id), Some(&stated));
}

#[test]
fn the_report_names_every_imported_step_by_how_it_failed() {
    let mut found = mapping("mimim");
    let said = |cause| {
        Bridge {
            at: 0,
            reason: "why".into(),
            cause,
        }
        .said()
    };
    found.features[1].reason = Some(said(Cause::Refused));
    found.features[3].reason = Some(said(Cause::Differs));
    let mut report = Report::default();
    note(&found, &mut report);
    let entries: Vec<_> = report
        .losses()
        .iter()
        .map(|loss| (loss.subject.as_str(), loss.code.as_deref().unwrap_or("")))
        .collect();
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert!(entries[0].0.contains("Step 1"), "{entries:?}");
    assert!(entries[0].1.ends_with("history/step-imported-refused"));
    assert!(entries[1].0.contains("Step 3"), "{entries:?}");
    assert!(entries[1].1.ends_with("history/step-imported-differs"));
    found.result = Err("flattened".into());
    let mut report = Report::default();
    note(&found, &mut report);
    assert!(report.losses().is_empty());
}

#[test]
fn an_imported_body_has_the_recorded_volume_and_faces() {
    let stored = StoredBody {
        lengths: None,
        center: [0.0; 3],
        exact: true,
        volume: Some(1000.0),
        volume_bound: 0.0,
        faces: Some(8),
        merged: Some(6),
        complete: true,
    };
    let placed = |volume, faces| Placed {
        lengths: None,
        center: None,
        size: None,
        volume: Some(volume),
        faces: Some(faces),
        kernel_faces: None,
    };
    assert!(same_measures(&stored, &placed(1000.0005, 6)));
    assert!(!same_measures(&stored, &placed(1000.01, 6)));
    // Joined faces are the ones to compare, where any of the recorded ones join.
    assert!(!same_measures(&stored, &placed(1000.0, 8)));
    assert!(!same_measures(&stored, &placed(1000.0, 7)));
    // The kernel's own faces compare with those recorded, not with the joined ones.
    let held = |kernel| Placed {
        kernel_faces: Some(kernel),
        ..placed(1000.0, 7)
    };
    assert!(same_measures(&stored, &held(8)));
    assert!(!same_measures(&stored, &held(6)));
}

#[test]
fn a_new_body_gets_a_name_no_body_has() {
    let taken = |name: &str| ["Body", "Body (2)"].contains(&name);
    assert_eq!(free_name("Body", taken), "Body (3)");
    assert_eq!(free_name("Lid", taken), "Lid");
}

/// The synthetic cube, restated after `change` edits its geometry as JSON.
fn restated(change: impl FnOnce(&mut Value)) -> String {
    let mut model = crate::testing::cube();
    let mut geometry = serde_json::to_value(&model.ir.geometry).unwrap();
    change(&mut geometry);
    model.ir.geometry = serde_json::from_value(geometry).unwrap();
    crate::step::restate(&model, &mut Report::default()).unwrap()
}

fn torus(minor: f64) -> String {
    let mut model = crate::testing::cube();
    let face = model.ir.geometry.faces.first().unwrap();
    let surface_id = face.surface.clone();
    let surface = model
        .ir
        .geometry
        .surfaces
        .iter_mut()
        .find(|surface| surface.id == surface_id)
        .unwrap();
    surface.geometry = cadmpeg_ir::geometry::SurfaceGeometry::Solved(
        cadmpeg_ir::geometry::SolvedSurfaceGeometry::Torus(
            cadmpeg_ir::geometry::analytic::TorusSurface::try_new(
                cadmpeg_ir::math::Point3::new(0.0, 0.0, 0.0),
                cadmpeg_ir::math::Vector3::new(0.0, 0.0, 1.0),
                cadmpeg_ir::math::Vector3::new(1.0, 0.0, 0.0),
                5.0,
                minor,
            )
            .unwrap(),
        ),
    );
    crate::step::restate(&model, &mut Report::default()).unwrap()
}

/// The radius a STEP text gives its torus, and the sense of the face on it.
fn torus_face(text: &str) -> (f64, String) {
    let line = text
        .lines()
        .find(|line| line.contains("TOROIDAL_SURFACE("))
        .unwrap();
    let id = line.split('=').next().unwrap().trim();
    let radius = line.rsplit_once(',').unwrap().1;
    let radius = radius.trim_end_matches([';', ')']).parse().unwrap();
    let face = text
        .lines()
        .find(|line| line.contains("ADVANCED_FACE(") && line.contains(&format!(",{id},")))
        .unwrap();
    (radius, face.rsplit_once(',').unwrap().1.to_owned())
}

/// The sense of a decoded face is already the one against the outward normal,
/// whatever the sign of the tube radius, so the restatement must not turn it.
#[test]
fn a_torus_of_negative_tube_radius_is_imported_with_a_positive_one() {
    let (radius, sense) = torus_face(&torus(1.0));
    let (stated_radius, stated_sense) = torus_face(&torus(-1.0));
    assert_eq!((radius, stated_radius), (1.0, 1.0));
    assert_eq!(sense, stated_sense);
}

#[test]
fn an_edge_a_solid_touches_itself_along_is_written_twice() {
    let edges = |text: &str| text.matches("EDGE_CURVE(").count();
    let plain = restated(|_| {});
    // Two more faces on one edge of the cube, as where a solid touches itself.
    let touching = restated(|geometry| {
        let list = |geometry: &Value, name: &str| geometry[name].as_array().unwrap().clone();
        let coedges = list(geometry, "coedges");
        let edge = coedges[0]["edge"].clone();
        let on_edge: Vec<Value> = coedges
            .iter()
            .filter(|c| c["edge"] == edge)
            .cloned()
            .collect();
        let loops: Vec<Value> = list(geometry, "loops")
            .into_iter()
            .filter(|l| on_edge.iter().any(|c| c["owner_loop"] == l["id"]))
            .collect();
        let faces: Vec<Value> = list(geometry, "faces")
            .into_iter()
            .filter(|f| loops.iter().any(|l| l["face"] == f["id"]))
            .collect();
        let copied: Vec<Value> = coedges
            .iter()
            .filter(|c| loops.iter().any(|l| l["id"] == c["owner_loop"]))
            .cloned()
            .collect();
        let ids: Vec<String> = faces
            .iter()
            .chain(&loops)
            .chain(&copied)
            .map(|row| row["id"].as_str().unwrap().to_owned())
            .collect();
        for (name, rows) in [("faces", faces), ("loops", loops), ("coedges", copied)] {
            let mut text = serde_json::to_string(&rows).unwrap();
            for id in &ids {
                text = text.replace(&format!("\"{id}\""), &format!("\"{id}-again\""));
            }
            let rows: Vec<Value> = serde_json::from_str(&text).unwrap();
            geometry[name].as_array_mut().unwrap().extend(rows);
        }
        // The four uses of the edge, in one ring.
        let uses: Vec<String> = on_edge
            .iter()
            .map(|c| c["id"].as_str().unwrap().to_owned())
            .collect();
        let ring = [
            uses[0].clone(),
            uses[1].clone(),
            format!("{}-again", uses[0]),
            format!("{}-again", uses[1]),
        ];
        for coedge in geometry["coedges"].as_array_mut().unwrap() {
            if let Some(at) = ring.iter().position(|id| coedge["id"] == json!(id)) {
                coedge["radial_next"] = json!(ring[(at + 1) % 4]);
            }
        }
    });
    assert_eq!(edges(&touching), edges(&plain) + 1);
}

#[test]
fn only_steps_after_the_last_import_can_have_left_pieces_apart() {
    let rows: Vec<Value> = (1..=4).map(|id| serde_json::json!({"id": id})).collect();
    let after = |bridged: &[u64]| {
        let bridged = bridged.iter().copied().collect();
        since_import(&rows, &bridged).len()
    };
    assert_eq!(
        (after(&[]), after(&[2]), after(&[1, 3]), after(&[4])),
        (4, 2, 1, 0)
    );
}

/// One row per kind of stop: only a written step that was refused or came out different may be
/// bridged.
#[test]
fn only_a_refused_or_differing_step_may_be_bridged() {
    let blocked = row(0, 'x');
    let tried = Retries::default();
    for (cause, bridged) in [
        (Some(Cause::Refused), true),
        (Some(Cause::Differs), true),
        (Some(Cause::Incomplete), false),
        // An unread or unnamed operand, an unsupported kind: the mapping's own refusal.
        (None, false),
    ] {
        let next = next_for(&blocked, 0, cause, &tried, || false, || 0);
        assert_eq!(next.is_some(), bridged, "{cause:?}");
    }
}

#[test]
fn a_step_the_mapping_refused_stays_the_stop_without_a_probe() {
    for (cause, unmapped) in [
        (None, None),
        (Some(Cause::Incomplete), None),
        (Some(Cause::Refused), Some(1)),
    ] {
        struct Stopped(Mapping, Option<usize>);
        impl Attempt for Stopped {
            fn mapping(&self) -> &Mapping {
                &self.0
            }
            fn unmapped(&self) -> Option<usize> {
                self.1
            }
        }
        let mut found = mapping("mxx");
        found.causes.extend(cause.map(|cause| (1, cause)));
        let kept = run(
            &|_| true,
            &AtomicUsize::new(0),
            Stopped(found, unmapped),
            |_| Err("no whole run"),
            |_| Err("no probe"),
        );
        assert!(kept.is_ok(), "{cause:?}");
    }
}

#[test]
fn a_step_whose_stored_states_lack_a_body_is_not_imported() {
    assert!(whole_states(&serde_json::json!({"source_properties": {}})).is_ok());
    let lacking = serde_json::json!({"source_properties": {"recorded_incomplete": "1"}});
    assert!(whole_states(&lacking).is_err());
}
