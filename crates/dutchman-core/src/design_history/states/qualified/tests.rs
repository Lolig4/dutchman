//! The loss texts are the ones cadmpeg 0.7.15 writes, with made-up ids. A new pin whose texts
//! differ makes the states unusable: `the_losses_of_real_designs_are_understood` in
//! `measures/tests.rs` notices that.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::design_history::tests::{block, feature_id};
use crate::{Report, Severity};

const SCOPE: &str = "test:design:product-definition#1";
const STREAM: &str = "Asset[Active]/Breps.BlobParts/BREP.1.smbh";

fn read(rows: &[(&str, &str)], top: bool) -> Qualifiers {
    let mut report = Report::default();
    for (code, detail) in rows {
        report.push_coded(Severity::Info, *code, code, *detail);
    }
    Qualifiers::read(report.losses(), &block(None), "Synthetic", top)
}

fn of(code: &str, text: &str) -> Option<Assumed> {
    read(&[(code, &format!("scope {SCOPE}: {text}"))], true).of(SCOPE, |_| true)
}

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

#[test]
fn nothing_reported_means_nothing_is_assumed() {
    let none = read(
        &[
            ("f3d/history.sketch-owner-assumed", "scope x: unrelated"),
            ("f3d/history.timeline-group-unread", "timeline x: unrelated"),
            ("history/body-mismatch", "scope y: unrelated"),
        ],
        true,
    );
    assert_eq!(none.of(SCOPE, |_| true), Some(Assumed::default()));
}

#[test]
fn inferred_and_held_states_name_their_features() {
    let one = feature_id(1);
    for (code, text) in [
        (
            "f3d/history.state-inferred",
            format!("the state after feature {one} is taken to be state 7 of {STREAM}: its parameter scope binds none of them."),
        ),
        (
            "f3d/history.state-inferred",
            format!("the states after features {one}, {one} are inferred: its stored states do not meet."),
        ),
        (
            "f3d/history.state-held",
            format!("features {one} store no history state: the state after each is taken to be the state that each history holds at it, as such an item changes no history."),
        ),
    ] {
        let found = of(code, &text).unwrap();
        assert!(found.inferred.iter().map(|(id, _)| id).eq([&one]), "{text}");
        assert!(found.bodies.is_empty() && !found.too_few);
    }
}

#[test]
fn inherited_and_given_away_bodies_are_named() {
    let both = set(&["test:model:body#1", "test:model:body#2"]);
    let ids = "test:model:body#1, test:model:body#2";
    for (code, text) in [
        (
            "f3d/history.state-body-inherited",
            format!("the states after its timeline items hold the current bodies {ids} as the current geometry does, also before the item that makes them: they lie in no model blob with a history, and no timeline item is joined to them."),
        ),
        (
            "f3d/history.state-member-body-inherited",
            format!("the states after its timeline items hold the current bodies {ids} as the current geometry does, also before the item that places them: they lie in other documents of the archive."),
        ),
        (
            "f3d/history.state-body-consumer-unresolved",
            format!("the states after its timeline items keep the bodies {ids} whose removal has no one known timeline item: the head of {STREAM} holds them, and the consuming scopes record 7 of Design/BulkStream.dat, record 9 of Design/BulkStream.dat select them."),
        ),
        (
            "f3d/history.state-owner-assumed",
            format!("the states after its timeline items give the bodies {ids} of {STREAM} the owner {SCOPE} of the current bodies of that history; the file states no owner for them."),
        ),
        (
            "f3d/assembly.component-body-owner-fallback",
            format!("the states after its timeline items give the consumed bodies {ids} of {STREAM} the owner {SCOPE} that their entity cluster places them in, because their body-map pairs state no Body-container component owner."),
        ),
    ] {
        assert_eq!(of(code, &text).unwrap().bodies, both, "{text}");
    }
}

#[test]
fn the_bodies_of_several_losses_of_one_scope_are_collected() {
    let code = "f3d/history.state-body-consumer-unresolved";
    let loss = |body: &str| {
        format!("scope {SCOPE}: the states after its timeline items keep the bodies {body} whose removal has no one known timeline item: the head of {STREAM} holds them, and the consuming scopes record 7 of Design/BulkStream.dat select them.")
    };
    let (one, two) = (loss("test:model:body#1"), loss("test:model:body#2"));
    let found = read(&[(code, &one), (code, &two)], true).of(SCOPE, |_| true);
    assert_eq!(
        found.unwrap().bodies,
        set(&["test:model:body#1", "test:model:body#2"])
    );
}

#[test]
fn omitted_bodies_leave_only_the_count_unusable() {
    for text in [
        format!("the states after its timeline items omit the bodies test:model:body#9 of the head of {STREAM}: the owner of their body-map pairs is not known."),
        format!("the states after its timeline items join no body to the body-map pairs 4:2 of {STREAM}: their keys select no body of its head."),
        format!("the states after its timeline items omit the states of {STREAM}, whose head names no body: its stored states contradict each other."),
    ] {
        let found = of("f3d/history.state-body-omitted", &text).unwrap();
        // The omitted body is in no state, so it need not be one the document holds.
        assert_eq!(found, Assumed { too_few: true, ..Assumed::default() });
    }
}

#[test]
fn a_loss_that_no_longer_reads_makes_its_scope_unusable() {
    for (code, text) in [
        // Another wording, a feature the design doesn't have, and an empty list.
        ("f3d/history.state-inferred", "feature 1 has an inferred state."),
        (
            "f3d/history.state-inferred",
            "the state after feature test:design:feature#77 is taken to be state 1 of x: y.",
        ),
        (
            "f3d/history.state-body-inherited",
            "the states after its timeline items hold the current bodies  as the current geometry does",
        ),
        ("f3d/history.state-body-omitted", "some bodies are missing."),
    ] {
        assert_eq!(of(code, text), None, "{code}: {text}");
    }
    let unknown_body = read(
        &[(
            "f3d/history.state-body-inherited",
            &format!("scope {SCOPE}: the states after its timeline items hold the current bodies test:model:body#5 as the current geometry does, also"),
        )],
        true,
    );
    assert_eq!(
        unknown_body.of(SCOPE, |body| body == "test:model:body#1"),
        None
    );
    assert!(unknown_body.of(SCOPE, |_| true).is_some());
}

#[test]
fn codes_that_take_nothing_away_are_read_whatever_their_text() {
    for code in [
        "f3d/history.state-poses-assumed",
        "f3d/history.state-name-inherited",
        "f3d/assembly.component-body-owner-placement-agreed",
    ] {
        let found = read(&[(code, "worded in any way")], true);
        assert_eq!(
            found.of(SCOPE, |_| true),
            Some(Assumed::default()),
            "{code}"
        );
        assert!(!found.owners_unsure && found.unreadable().is_empty());
    }
}

#[test]
fn an_owner_taken_from_a_roster_is_not_certain() {
    let code = "f3d/assembly.component-body-owner-roster-assumed";
    let text = "1 solved body binding(s) are in a Body container whose owner is not a component \
                definition; the component definition of the roster that lists that owner is \
                assumed to own them, and each occurrence of it places them (DR-114)";
    let read = read(&[(code, text)], true);
    assert!(read.owners_unsure && !read.unusable && read.unreadable.is_empty());
}

#[test]
fn an_uncertain_owner_leaves_the_states_but_not_their_owners() {
    for (code, text) in [
        (
            "f3d/assembly.component-body-owner-unresolved",
            "2 solved body bindings have no unique admitted Body-container component owner.",
        ),
        // The other text of the code that also names bodies of states, and any new one.
        (
            "f3d/assembly.component-body-owner-fallback",
            "2 solved body bindings keep their stored frames because their Body-container component ownership is unadmitted.",
        ),
    ] {
        let found = read(&[(code, text)], true);
        assert!(found.owners_unsure, "{code}");
        assert_eq!(found.of(SCOPE, |_| true), Some(Assumed::default()));
        assert!(found.unreadable().is_empty());
        // A referenced design's owners say nothing about this one's.
        let other = format!("xref Bracket: {text}");
        assert!(!read(&[(code, &other)], true).owners_unsure);
        let own = format!("xref Synthetic: {text}");
        assert!(read(&[(code, &own)], false).owners_unsure);
    }
    let moved = format!("scope {SCOPE}: the states after its items hand over the bodies x.");
    let found = read(
        &[("f3d/assembly.component-body-owner-fallback", &moved)],
        true,
    );
    assert!(found.owners_unsure);
}

#[test]
fn a_damaged_history_or_an_open_marker_leaves_no_state() {
    let damaged = "An ASM history span remains opaque because record framing failed: x.";
    let code = "f3d/history.record-framing-failed";
    assert_eq!(read(&[(code, damaged)], true).of(SCOPE, |_| true), None);
    let other = format!("xref Bracket: {damaged}");
    assert!(read(&[(code, &other)], true).of(SCOPE, |_| true).is_some());

    let design = block(None);
    let timeline = design.design.scopes[0].roots[0].as_str();
    for (code, text) in [
        (
            "f3d/history.rollback-unread",
            "rollback marker not read; stated built through its last item",
        ),
        (
            "f3d/history.rollback-bound-unread",
            "the item before the first rolled-back item is unread; the rollback marker can stand before it",
        ),
    ] {
        let known = format!("timeline {timeline}: {text}");
        let found = read(&[(code, &known)], true);
        assert_eq!(found.of(SCOPE, |_| true), None);
        assert!(found.unreadable().is_empty());
        // Any scope may be the one of a timeline that isn't known.
        let unknown = format!("timeline test:other: {text}");
        assert_eq!(read(&[(code, &unknown)], true).of(SCOPE, |_| true), None);
    }
}

#[test]
fn unread_states_say_what_is_missing() {
    let one = feature_id(1);
    let code = "f3d/history.state-unread";
    for text in [
        format!("the states after features {one} are not stated: they store no history state, and the members and poses after them are not read."),
        format!("the state after feature {one} is not stated: its scope tail is not read. The item is taken to commit no history state, and the states of the other items are their own stored states."),
        format!("the states after features {one}, {one} are not stated: they lie in a timeline after the first of the scope."),
    ] {
        let found = of(code, &text).unwrap();
        assert_eq!(found, Assumed { missing: true, ..Assumed::default() }, "{text}");
    }
    let before = format!("the state before feature {one} is not stated: state 3 of {STREAM} holds a body, and no earlier timeline item has a state of that history.");
    let at = |history: Option<&str>| BTreeSet::from([(one.clone(), history.map(str::to_owned))]);
    // A stream whose name can't be tied to the ids of its bodies names no history.
    let other = before.replace(STREAM, "x.smbh");
    assert_eq!(of(code, &other).unwrap().unborn, at(None));
    assert_eq!(of(code, &before).unwrap().unborn, at(Some("1.smbh")));
    let tail = format!("no timeline position joins the states 8, 9 of {STREAM}, which it stores after state 7 of feature {one}. They are the states of scopes that the timeline does not list, or of items whose scope tail is not read; the current state is taken to hold their change.");
    let code = "f3d/history.state-tail-assumed";
    assert_eq!(
        of(code, &tail).unwrap(),
        Assumed {
            short: at(Some("1.smbh")),
            ..Assumed::default()
        }
    );
    let other = tail.replace(STREAM, "x.smbh");
    assert_eq!(of(code, &other).unwrap().short, at(None));
    assert_eq!(
        history_of("f3d:brep/0-1.smbh/brep:entity#2"),
        Some("0-1.smbh")
    );
    assert_eq!(history_of("f3d:brep:entity#2"), None);
    let unknown = tail.replace(&one, "test:design:feature#77");
    assert_eq!(of(code, &unknown), None);
}

#[test]
fn a_scope_without_states_has_none_whatever_the_reason() {
    let code = "f3d/history.states-unread";
    for (text, understood) in [
        (
            "the states after its timeline items are not stated: it has no current body.",
            true,
        ),
        ("its document has no history sources.", true),
        ("its stored states are not read: x", true),
        ("worded in another way.", false),
    ] {
        let detail = format!("scope {SCOPE}: {text}");
        let found = read(&[(code, &detail)], true);
        assert_eq!(found.of(SCOPE, |_| true), None, "{text}");
        assert_eq!(found.unreadable().is_empty(), understood, "{text}");
    }
    // This one is about bodies the design ends with that no state holds.
    let few = "the stored states do not establish production of bodies test:model:body#1.";
    assert_eq!(
        of(code, few),
        Some(Assumed {
            too_few: true,
            ..Assumed::default()
        })
    );
}

#[test]
fn a_new_code_of_a_known_family_is_never_ignored() {
    for code in [
        "f3d/history.state-guessed",
        "f3d/history.states-merged",
        "f3d/history.rollback-moved",
        "f3d/history.record-skipped",
        "f3d/assembly.component-body-owner-swapped",
    ] {
        let scoped = format!("scope {SCOPE}: something new.");
        for detail in [scoped.as_str(), "something new."] {
            let found = read(&[(code, detail)], true);
            assert_eq!(found.of(SCOPE, |_| true), None, "{code}");
            assert_eq!(found.unreadable().len(), 1, "{code}");
        }
        assert!(read(&[(code, "xref Bracket: something new.")], true)
            .of(SCOPE, |_| true)
            .is_some());
    }
}

#[test]
fn a_loss_about_another_design_is_left_to_that_design() {
    let code = "f3d/history.state-inferred";
    let text = |scope: &str| {
        format!(
            "scope {scope}: the state after feature {} is taken to be state 1 of x: y.",
            feature_id(1)
        )
    };
    let other = format!("xref Bracket: {}", text("other:definition#1"));
    // The converted design, with a loss of a design it references.
    assert!(read(&[(code, &other)], true).of(SCOPE, |_| true).is_some());
    // Its own scope is recognized behind any prefix.
    let own = format!("xref Synthetic: {}", text(SCOPE));
    let found = read(&[(code, &own)], false).of(SCOPE, |_| true).unwrap();
    assert!(found.inferred.iter().map(|(id, _)| id).eq([&feature_id(1)]));
    // A loss that can only be about this design, and names no scope it has.
    let lost = format!("xref Synthetic: {}", text("other:definition#1"));
    assert_eq!(read(&[(code, &lost)], false).of(SCOPE, |_| true), None);
    let bare = text("other:definition#1");
    assert_eq!(read(&[(code, &bare)], true).of(SCOPE, |_| true), None);
    assert!(read(&[(code, &bare)], false).of(SCOPE, |_| true).is_some());
}
