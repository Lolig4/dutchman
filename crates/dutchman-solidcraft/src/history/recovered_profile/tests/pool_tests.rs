//! Extrudes that work on several recorded bodies at once.

use super::*;
use crate::history::recovered_pool;

/// `body` with every identity of its rows under `tag`; the slot at the end of a face identity
/// stays what it was.
fn tagged(body: &Value, tag: &str, slot: usize) -> Value {
    fn walk(value: &mut Value, tag: &str) {
        match value {
            Value::String(text)
                if !matches!(text.as_str(), "forward" | "reversed" | "plane" | "line") =>
            {
                *text = format!("{tag}/{text}");
            }
            Value::Array(items) => items.iter_mut().for_each(|item| walk(item, tag)),
            Value::Object(map) => map.values_mut().for_each(|item| walk(item, tag)),
            _ => {}
        }
    }
    let mut body = body.clone();
    if let Some(topology) = body.get_mut("topology") {
        walk(topology, tag);
        topology["body"]["id"] = json!(format!("f3d:history-body:entity#h0001-{slot}"));
        topology["body"]["transform"] = json!([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0]
        ]);
    }
    body
}

fn owned(mut body: Value, key: &str, feature: &str) -> Value {
    body[key] = json!(feature);
    body
}

/// A block 10 by 6 by 4 before a cut, with the identities of its sides.
fn block_before() -> Value {
    prism(&[
        ([0.0, 0.0], 11),
        ([10.0, 0.0], 12),
        ([10.0, 6.0], 13),
        ([0.0, 6.0], 14),
    ])
}

/// The two pieces a slot across the whole block leaves. The slot has a small tab on one
/// side, which gives the cut walls in two directions.
fn pieces() -> [Value; 2] {
    [
        prism(&[
            ([0.0, 0.0], 11),
            ([4.0, 0.0], 21),
            ([4.0, 6.0], 13),
            ([0.0, 6.0], 14),
        ]),
        prism(&[
            ([6.0, 0.0], 11),
            ([10.0, 0.0], 12),
            ([10.0, 6.0], 13),
            ([6.0, 6.0], 22),
            ([6.0, 4.0], 23),
            ([7.0, 4.0], 24),
            ([7.0, 2.0], 25),
            ([6.0, 2.0], 26),
        ]),
    ]
}

fn split_model(slots: [usize; 2]) -> Value {
    let [left, right] = pieces();
    json!({"history_bodies": [
        owned(tagged(&block_before(), "before", 2), "consumed_by", "cut"),
        owned(tagged(&left, "left", slots[0]), "produced_by", "cut"),
        owned(tagged(&right, "right", slots[1]), "produced_by", "cut"),
    ]})
}

#[test]
fn a_cut_that_splits_a_body_is_read_from_all_its_pieces() {
    let model = split_model([2, 7]);
    let mut ctx = Context::testing(&model);
    let (_, selection) = map(&json!({"id": "cut"}), &blind(4.0, "cut"), &mut ctx).unwrap();
    assert_eq!(selection, json!({"type": "all"}));
    let sketch = &ctx.extra[0]["sketch"];
    assert_eq!(sketch["curves"].as_array().unwrap().len(), 8);
    let points: Vec<(f64, f64)> = sketch["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|point| point["id"] != "origin")
        .map(|point| {
            (
                point["pos"][0].as_f64().unwrap(),
                point["pos"][1].as_f64().unwrap(),
            )
        })
        .collect();
    let span = |pick: fn(&(f64, f64)) -> f64| {
        let values = points.iter().map(pick);
        values.clone().fold(f64::MIN, f64::max) - values.fold(f64::MAX, f64::min)
    };
    // The slot is 2 wide with a tab of 1 more, and runs the whole 6 of the block.
    let mut spans = [span(|p| p.0), span(|p| p.1)];
    spans.sort_by(f64::total_cmp);
    assert!(
        (spans[0] - 3.0).abs() < 1e-9 && (spans[1] - 6.0).abs() < 1e-9,
        "{spans:?}"
    );
    assert_eq!(ctx.measured, Some(KIND));
}

#[test]
fn bodies_placed_differently_are_not_read_together() {
    let mut model = split_model([2, 7]);
    model["history_bodies"][2]["topology"]["body"]["transform"][0][3] = json!(5.0);
    let mut ctx = Context::testing(&model);
    let why = map(&json!({"id": "cut"}), &blind(4.0, "cut"), &mut ctx).unwrap_err();
    assert!(why.contains("not placed alike"), "{why}");
}

#[test]
fn too_many_bodies_in_one_state_are_not_read_together() {
    let piece = tagged(&pieces()[0], "a", 3);
    let many: Vec<&Value> = std::iter::repeat_n(&piece, 17).collect();
    let why = recovered_pool::merged(&many, "why").unwrap_err();
    assert!(why.contains("17 recorded bodies"), "{why}");
    assert!(recovered_pool::merged(&many[..16], "why").is_ok());
}

#[test]
fn the_pieces_pair_with_stored_bodies_by_slot() {
    let model = split_model([2, 7]);
    let ctx = Context::testing(&model);
    let (volume, faces, merged) = recovered_pool::measures(&ctx, "cut", "7").unwrap();
    assert!(
        volume.is_some_and(|v| (v.volume - 88.0).abs() < 1e-9 && v.bound == 0.0),
        "{volume:?}"
    );
    assert_eq!((faces, merged), (Some(10), None));
    // A slot the feature recorded no body for has nothing to pair with.
    assert_eq!(recovered_pool::measures(&ctx, "cut", "9"), None);
    // Nor has a body whose number is that of another one in the state.
    let mut imported = split_model([2, 7]);
    imported["history_bodies"][2]["slot_of_another"] = json!(true);
    let ctx = Context::testing(&imported);
    assert_eq!(recovered_pool::measures(&ctx, "cut", "7"), None);
    assert!(recovered_pool::measures(&ctx, "cut", "2").is_some());
    // Two bodies of one slot are no pairing.
    let twice = split_model([7, 7]);
    let ctx = Context::testing(&twice);
    assert_eq!(recovered_pool::measures(&ctx, "cut", "7"), None);
}

#[test]
fn a_body_without_a_placement_lies_where_its_geometry_says() {
    let mut model = split_model([2, 7]);
    for body in model["history_bodies"].as_array_mut().unwrap() {
        body["topology"]["body"]
            .as_object_mut()
            .unwrap()
            .remove("transform");
    }
    let mut ctx = Context::testing(&model);
    assert!(map(&json!({"id": "cut"}), &blind(4.0, "cut"), &mut ctx).is_ok());
    // A placement that moves the body is still refused.
    let mut moved = split_model([2, 7]);
    moved["history_bodies"][0]["topology"]["body"]["transform"][0][3] = json!(1.0);
    moved["history_bodies"][1]["topology"]["body"]["transform"][0][3] = json!(1.0);
    moved["history_bodies"][2]["topology"]["body"]["transform"][0][3] = json!(1.0);
    let mut ctx = Context::testing(&moved);
    assert!(map(&json!({"id": "cut"}), &blind(4.0, "cut"), &mut ctx).is_err());
}

/// Two blocks of one state, a join that bridges them, and the one block it leaves: the
/// bridge between 4 and 6 is what the join took. The first block is the one the join
/// consumed; the second is recorded as another body of the same state.
fn bridged_model() -> Value {
    let left = prism(&[
        ([0.0, 0.0], 11),
        ([4.0, 0.0], 21),
        ([4.0, 6.0], 13),
        ([0.0, 6.0], 14),
    ]);
    let right = prism(&[
        ([6.0, 0.0], 11),
        ([10.0, 0.0], 12),
        ([10.0, 6.0], 13),
        ([6.0, 6.0], 22),
    ]);
    let state = |mut body: Value| {
        body["state"] = json!({"identifier": 7});
        body
    };
    json!({"history_bodies": [
        state(owned(tagged(&left, "left", 2), "consumed_by", "join")),
        state(owned(tagged(&right, "right", 3), "produced_by", "earlier")),
        owned(tagged(&block_before(), "after", 2), "produced_by", "join"),
    ]})
}

#[test]
fn a_join_that_merged_two_bodies_is_read_against_both_of_them() {
    let model = bridged_model();
    let mut ctx = Context::testing(&model);
    let feature = json!({"id": "join", "source_properties": {"consumed_bodies": "3"}});
    let (key, selection) = map(&feature, &blind(4.0, "join"), &mut ctx).unwrap();
    assert_eq!(selection, json!({"type": "all"}));
    assert!(ctx.sketches.contains_key(&key));
    // The bridge is 2 wide and 6 long.
    let points: Vec<(f64, f64)> = ctx.extra[0]["sketch"]["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|point| point["id"] != "origin")
        .map(|point| {
            (
                point["pos"][0].as_f64().unwrap(),
                point["pos"][1].as_f64().unwrap(),
            )
        })
        .collect();
    let span = |pick: fn(&(f64, f64)) -> f64| {
        let values = points.iter().map(pick);
        values.clone().fold(f64::MIN, f64::max) - values.fold(f64::MAX, f64::min)
    };
    let mut spans = [span(|p| p.0), span(|p| p.1)];
    spans.sort_by(f64::total_cmp);
    assert!(
        (spans[0] - 2.0).abs() < 1e-9 && (spans[1] - 6.0).abs() < 1e-9,
        "{spans:?}"
    );
    assert_eq!(ctx.measured, Some(KIND));
}

#[test]
fn bodies_that_disagree_with_the_extrude_are_refused() {
    // The bodies are 4 high; an extrude of 2 cannot have made them.
    let model = bridged_model();
    let mut ctx = Context::testing(&model);
    let feature = json!({"id": "join", "source_properties": {"consumed_bodies": "3"}});
    assert!(map(&feature, &blind(2.0, "join"), &mut ctx).is_err());
    assert!(ctx.extra.is_empty());
}

#[test]
fn a_join_takes_part_with_its_output_and_the_bodies_it_consumed() {
    let body = |slot: u32, maker: &str| {
        json!({"id": "row", "produced_by": maker,
            "topology": {"body": {"id": format!("{maker}-body-{slot}")}}})
    };
    let model = json!({"history_bodies": [body(8, "maker"), body(9, "maker"), body(8, "other")]});
    let mut ctx = Context::testing(&model);
    ctx.target_version = crate::SolidCraftVersion::V0_44_0;
    ctx.named_bodies = vec![
        ("out".into(), "Kept".into()),
        ("maker-body-8".into(), "Eaten".into()),
        ("maker-body-9".into(), "Apart".into()),
    ];
    let mut feature = json!({"id": "join", "outputs": ["out"], "dependencies": ["maker"],
        "source_properties": {"consumed_bodies": "8"},
        "definition": {"kind": "operation",
            "value": {"kind": "extrude", "value": {"op": "join"}}}});
    assert_eq!(
        crate::history::infer::stated_targets(&feature, &ctx),
        Some(vec!["Kept".to_owned(), "Eaten".to_owned()])
    );
    // A consumed body nothing names leaves the scope unstated.
    feature["source_properties"]["consumed_bodies"] = json!("7");
    assert_eq!(crate::history::infer::stated_targets(&feature, &ctx), None);
}

#[test]
fn a_consumed_body_is_found_when_the_join_names_several_others() {
    // The join also names a body beside the two it merges, and leaves that one as it was.
    let mut model = bridged_model();
    let beside = prism(&[
        ([20.0, 0.0], 31),
        ([24.0, 0.0], 32),
        ([24.0, 6.0], 33),
        ([20.0, 6.0], 34),
    ]);
    let mut before = owned(tagged(&beside, "beside", 4), "consumed_by", "join");
    before["state"] = json!({"identifier": 7});
    let after = owned(tagged(&beside, "still", 4), "produced_by", "join");
    model["history_bodies"]
        .as_array_mut()
        .unwrap()
        .extend([before, after]);
    let mut ctx = Context::testing(&model);
    let feature = json!({"id": "join", "source_properties": {"consumed_bodies": "3"}});
    map(&feature, &blind(4.0, "join"), &mut ctx).unwrap();
    // Only the bridge between the two is its profile.
    let points = ctx.extra[0]["sketch"]["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|point| point["id"] != "origin")
        .map(|point| {
            (
                point["pos"][0].as_f64().unwrap(),
                point["pos"][1].as_f64().unwrap(),
            )
        });
    let points: Vec<(f64, f64)> = points.collect();
    let span = |pick: fn(&(f64, f64)) -> f64| {
        let values = points.iter().map(pick);
        values.clone().fold(f64::MIN, f64::max) - values.fold(f64::MAX, f64::min)
    };
    let mut sides = [span(|p| p.0), span(|p| p.1)];
    sides.sort_by(f64::total_cmp);
    assert!(
        (sides[0] - 2.0).abs() < 1e-9 && (sides[1] - 6.0).abs() < 1e-9,
        "{sides:?}"
    );
}
