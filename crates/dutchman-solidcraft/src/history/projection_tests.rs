use super::*;

/// A square of four projected lines and one drawn line, on the XY plane.
fn history() -> History {
    let mut history = History::default();
    history.features = vec![
        json!({"id": 3, "type": "sketch", "name": "Outline", "sketch": {
            "points": [
                {"id": "origin", "pos": [0.0, 0.0], "fixed": true},
                {"id": "p1", "pos": [0.0, 1.0]},
                {"id": "p2", "pos": [1.0, 1.0]},
                {"id": "p3", "pos": [1.0, 2.0]},
                {"id": "p4", "pos": [0.0, 2.0]},
                {"id": "p5", "pos": [9.0, 2.0]},
            ],
            "curves": [
                {"id": "l1", "type": "line", "a": 1, "b": 2},
                {"id": "l2", "type": "line", "a": 2, "b": 3},
                {"id": "l3", "type": "line", "a": 3, "b": 4},
                {"id": "l4", "type": "line", "a": 4, "b": 1},
                {"id": "l5", "type": "line", "a": 4, "b": 5},
            ],
            "constraints": [],
        }}),
        json!({"id": 4, "type": "extrude", "sketch": 3}),
    ];
    history.projections = vec![Pending {
        sketch: 3,
        faces: vec![["l1", "l2", "l3", "l4"].map(str::to_owned).to_vec()],
        missing: 0,
        curves: ["l1", "l2", "l3", "l4"].map(str::to_owned).to_vec(),
        points: Vec::new(),
    }];
    history
}

const CORNERS: [[f64; 3]; 4] = [
    [0.0, 1.0, 0.0],
    [1.0, 1.0, 0.0],
    [1.0, 2.0, 0.0],
    [0.0, 2.0, 0.0],
];

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    Unnamed,
    OtherBody,
    TwoFaces,
    /// The step gives another body once the curves can't move.
    Held,
    /// The first side is two edges.
    TwoPieces,
    /// The face's projection has no name for the first side.
    OneUnnamed,
    /// The face's projection has no name for the first and second side, which share a corner.
    Loose,
}

impl Fault {
    fn single_edges(self) -> bool {
        matches!(self, Fault::TwoPieces | Fault::OneUnnamed | Fault::Loose)
    }
}

fn solidcraft(
    fault: Fault,
) -> impl FnMut(&History, &[u64], &[Value]) -> Result<Vec<Value>, String> {
    move |history, _, script| {
        let linked = history.features[0].pointer("/sketch/links").is_some();
        let fixed = history.features[0]["sketch"]["curves"][0]["fixed"] == true;
        let place = |id: String, at: [f64; 3]| json!({"id": id, "world": at, "at": [at[0], at[1]]});
        let points: Vec<Value> = (1..)
            .zip(CORNERS)
            .map(|(i, at)| place(format!("p{i}"), at))
            .collect();
        let line = |i: usize, link: Option<&str>| {
            json!({"id": format!("l{}", i + 1), "type": "line", "link": link,
                "start": format!("p{}", i + 1), "end": format!("p{}", (i + 1) % 4 + 1)})
        };
        let projecting = script
            .iter()
            .any(|c| c.pointer("/params/refs/0/face").is_some());
        let names: Vec<String> = (0..4)
            .map(|i| {
                if i == 2 && fault == Fault::Unnamed
                    || i == 0 && fault == Fault::OneUnnamed
                    || i < 2 && fault == Fault::Loose
                {
                    String::new()
                } else {
                    format!("F1:top|F1:side:l{i}")
                }
            })
            .collect();
        Ok(script
            .iter()
            .map(|command| match command["command"].as_str().unwrap_or_default() {
                "sketch.inspect" => {
                    let mut curves: Vec<Value> = (0..4).map(|i| line(i, None)).collect();
                    let mut links = Vec::new();
                    if projecting {
                        curves = (0..4).map(|i| line(i, Some("j1"))).collect();
                        links.push(json!({"id": "j1", "face_name": "F1:top",
                            "curve_edges": names}));
                    }
                    // Every edge projected on its own.
                    let asked = script
                        .iter()
                        .filter_map(|c| c.pointer("/params/refs/0/edge"));
                    let mut points = points.clone();
                    for (k, mid) in (1..).zip(asked) {
                        let side = (0..4)
                            .find(|&i| {
                                let (a, b) = (CORNERS[i], CORNERS[(i + 1) % 4]);
                                *mid == json!([0, 1, 2].map(|j| (a[j] + b[j]) / 2.0))
                            })
                            .unwrap_or(0);
                        points.push(place(format!("e{k}a"), CORNERS[side]));
                        points.push(place(format!("e{k}b"), CORNERS[(side + 1) % 4]));
                        curves.push(json!({"id": format!("e{k}c"), "type": "line",
                            "link": format!("e{k}"),
                            "start": format!("e{k}a"), "end": format!("e{k}b")}));
                        links.push(json!({"id": format!("e{k}")}));
                    }
                    json!({"status": "solved", "dof": if linked || fixed { 0 } else { 2 },
                        "constraints": history.features[0]["sketch"]["constraints"],
                        "points": points, "curves": curves, "links": links,
                        "world_plane": {"x_dir": [1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0]}})
                }
                "document.inspect" => {
                    let volume = if linked && fault == Fault::OtherBody || fixed && fault == Fault::Held
                    {
                        9.0
                    } else {
                        8.0
                    };
                    json!({"bodies": [{"name": "Body1", "faces": 6, "volume_mm3": volume}]})
                }
                "model.edges" if fault.single_edges() => {
                    let edge = |i: usize, a: [f64; 3], b: [f64; 3]| {
                        let mid = [0, 1, 2].map(|k| (a[k] + b[k]) / 2.0);
                        json!({"name": format!("F1:top|F1:side:l{i}"), "start": a, "end": b, "mid": mid})
                    };
                    let mut edges: Vec<Value> = (0..4)
                        .map(|i| edge(i, CORNERS[i], CORNERS[(i + 1) % 4]))
                        .collect();
                    if fault == Fault::TwoPieces {
                        let mid = [0.5, 1.0, 0.0];
                        edges[0] = edge(0, CORNERS[0], mid);
                        edges.push(edge(4, mid, CORNERS[1]));
                    }
                    json!({"edges": edges})
                }
                "model.edges" => {
                    let edges: Vec<Value> = (0..4)
                        .map(|i| {
                            let (a, b) = (CORNERS[i], CORNERS[(i + 1) % 4]);
                            let mid = [0, 1, 2].map(|k| (a[k] + b[k]) / 2.0);
                            json!({"name": format!("F1:top|F1:side:l{i}#[x|y]"),
                                "start": a, "end": b, "mid": mid})
                        })
                        .chain((0..4).filter(|_| fault == Fault::TwoFaces).map(|i| {
                            let (a, b) = (CORNERS[i], CORNERS[(i + 1) % 4]);
                            let mid = [0, 1, 2].map(|k| (a[k] + b[k]) / 2.0);
                            json!({"name": "F2:top|F2:side", "start": a, "end": b, "mid": mid})
                        }))
                        .collect();
                    json!({"edges": edges})
                }
                "model.faces" => json!({"faces": [
                    {"name": "F1:top", "point": [0.5, 1.5, 0.0], "plane_normal": [0.0, 0.0, 1.0]},
                    {"name": "F2:top", "point": [0.5, 1.5, 0.0]},
                ]}),
                _ => json!({}),
            })
            .collect())
    }
}

#[test]
fn projected_curves_link_to_the_one_face_that_has_them_as_edges() {
    let mut history = history();
    assert_eq!(link(&mut history, &mut solidcraft(Fault::None)), []);
    let sketch = &history.features[0]["sketch"];
    assert_eq!(
        sketch["links"][0],
        json!({"id": "j1", "kind": "project", "face_name": "F1:top",
            "source": {"at": [0.5, 1.5, 0.0], "body": "Body1", "type": "face"},
            "curve_edges": ["F1:top|F1:side:l0", "F1:top|F1:side:l1",
                "F1:top|F1:side:l2", "F1:top|F1:side:l3"]})
    );
    assert_eq!(sketch["curves"][0]["link"], "j1");
    assert_eq!(sketch["curves"][4].get("link"), None);
    assert_eq!(sketch["points"][4]["fixed"], true);
    assert_eq!(sketch["points"][5].get("link"), None);
    assert_eq!(sketch["counters"], json!({"j": 1, "l": 5, "p": 5}));
}

#[test]
fn a_sketch_stays_fixed_where_the_link_is_not_proven() {
    for fault in [Fault::Unnamed, Fault::OtherBody, Fault::TwoFaces] {
        let mut history = history();
        let kept = link(&mut history, &mut solidcraft(fault));
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, "Outline");
        let sketch = &history.features[0]["sketch"];
        assert_eq!(sketch.get("links"), None);
        assert_eq!(sketch["curves"][0]["fixed"], true);
        assert_eq!(sketch["curves"][4].get("fixed"), None);
        assert_eq!(sketch["points"][1]["fixed"], true);
        assert_eq!(sketch["points"][5].get("fixed"), None);
    }
}

#[test]
fn a_side_without_an_edge_of_its_own_follows_the_edges_beside_it() {
    for fault in [Fault::TwoPieces, Fault::OneUnnamed] {
        let mut history = history();
        assert_eq!(link(&mut history, &mut solidcraft(fault)), []);
        let sketch = &history.features[0]["sketch"];
        let links = sketch["links"].as_array().unwrap();
        assert_eq!(links.len(), 3);
        assert_eq!(
            links[0],
            json!({"id": "j1", "kind": "project", "edge_name": "F1:top|F1:side:l1",
                "source": {"at": [1.0, 1.5, 0.0], "body": "Body1", "type": "edge"},
                "curve_edges": ["F1:top|F1:side:l1"]})
        );
        // The drawn lines stay; each link has a construction line with points of its own.
        assert_eq!(sketch["curves"][1].get("link"), None);
        assert_eq!(
            sketch["curves"][5],
            json!({"id": "l6", "type": "line", "a": 6, "b": 7, "construction": true,
                "link": "j1"})
        );
        assert_eq!(
            sketch["points"][6],
            json!({"id": "p6", "pos": [1.0, 1.0], "fixed": true, "link": "j1"})
        );
        // Every corner of the reference lines is tied to an end of one.
        let ties: Vec<&Value> = sketch["constraints"].as_array().unwrap().iter().collect();
        assert_eq!(ties.len(), 4);
        assert_eq!(
            ties[1],
            &json!({"id": "k2", "type": "coincident", "p": 2, "q": 6})
        );
    }
}

#[test]
fn a_corner_no_named_edge_ends_at_keeps_the_sketch_fixed() {
    let mut history = history();
    assert_eq!(link(&mut history, &mut solidcraft(Fault::Loose)).len(), 1);
    assert_eq!(history.features[0]["sketch"].get("links"), None);
    assert_eq!(history.features[0]["sketch"]["curves"][0]["fixed"], true);
}

#[test]
fn reference_curves_stay_free_where_fixing_them_changes_a_step() {
    let mut history = history();
    let drawn = history.features.clone();
    let kept = link(&mut history, &mut solidcraft(Fault::Held));
    assert_eq!(kept.len(), 1);
    assert_eq!(history.features, drawn);
}

/// Two sketches like the one of [`history`], each with its own consumer; `faults` says what
/// is wrong with each. Counts the replays that measure the bodies.
fn link_two(faults: [Fault; 2]) -> (History, Vec<(String, String)>, usize) {
    let mut history = history();
    let mut second = history.features.clone();
    second[0]["id"] = json!(5);
    second[0]["name"] = json!("Second");
    second[1] = json!({"id": 6, "type": "extrude", "sketch": 5});
    history.features.extend(second);
    let mut pending = history.projections[0].clone();
    pending.sketch = 5;
    history.projections.push(pending);
    let mut replays = 0;
    let kept = link(&mut history, &mut |history, after, script| {
        replays += usize::from(script.iter().any(|c| c["params"]["measure"] == true));
        // Each part of the script from one rollback to the next is about one sketch.
        let mut results = Vec::new();
        let mut from = 0;
        for to in 1..=script.len() {
            let rolls = |c: &Value| c["command"] == "timeline.roll_to";
            if script.get(to).is_some_and(|c| !rolls(c)) {
                continue;
            }
            let rolled = script[from]["params"]["feature"].as_u64();
            let which = usize::from(rolled > Some(4));
            let mut own = History::default();
            own.features = history.features[2 * which..2 * which + 2].to_vec();
            results.extend(solidcraft(faults[which])(&own, after, &script[from..to])?);
            from = to;
        }
        Ok(results)
    });
    (history, kept, replays)
}

#[test]
fn sketches_are_tried_together_in_three_replays() {
    let (history, kept, replays) = link_two([Fault::None, Fault::None]);
    assert_eq!(kept, []);
    assert_eq!(replays, 3);
    for at in [0, 2] {
        assert_eq!(history.features[at]["sketch"]["links"][0]["id"], "j1");
    }
}

#[test]
fn a_sketch_that_fails_leaves_the_others_linked() {
    for fault in [Fault::OtherBody, Fault::Held] {
        let (history, kept, _) = link_two([Fault::None, fault]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, "Second");
        assert_eq!(history.features[0]["sketch"]["links"][0]["id"], "j1");
        assert_eq!(history.features[2]["sketch"].get("links"), None);
        let fixed = &history.features[2]["sketch"]["curves"][0]["fixed"];
        assert_eq!(*fixed == true, fault == Fault::OtherBody);
    }
}

#[test]
fn only_projected_sketch_records_are_linked() {
    let row = |projected, kind, name| json!({"projected": projected, "kind": kind, "result_refs": [name, null]});
    let rows = [
        row(true, 1, "a"),
        row(false, 1, "b"),
        row(true, 2, "c"),
        row(true, 3, "d"),
    ];
    let entities = ["a", "b", "c", "d"].map(|name| (name, name)).into();
    assert_eq!(
        grouped(&rows, &entities),
        ["a", "d"].map(|name| [name.to_owned()].into()).to_vec()
    );
}

#[test]
fn an_edge_name_follows_its_features_into_the_assembly() {
    assert_eq!(
        shift_name("F3:side:l1|F12:top#[F4:side:l2,F5:start@F26.1]", 100),
        "F103:side:l1|F112:top#[F104:side:l2,F105:start@F126.1]"
    );
    assert_eq!(shift_name("Fillet:1|F2", 5), "Fillet:1|F2");
}

/// Every feature number in the edge and face names anywhere in `value`.
fn named_features(value: &Value, found: &mut Vec<u64>) {
    match value {
        Value::String(text) => {
            let starts = text
                .match_indices('F')
                .filter(|(at, _)| !text[..*at].ends_with(|c: char| c.is_alphanumeric()));
            for (at, _) in starts {
                let name = &text[at + 1..];
                let rest = name.trim_start_matches(|c: char| c.is_ascii_digit());
                if rest.starts_with(':') {
                    found.extend(name[..name.len() - rest.len()].parse::<u64>().ok());
                }
            }
        }
        Value::Array(rows) => rows.iter().for_each(|row| named_features(row, found)),
        Value::Object(fields) => fields.values().for_each(|row| named_features(row, found)),
        _ => {}
    }
}

#[test]
fn every_name_a_link_is_written_with_moves_into_the_assembly() {
    for fault in [Fault::None, Fault::TwoPieces, Fault::OneUnnamed] {
        let mut history = history();
        link(&mut history, &mut solidcraft(fault));
        let features = |history: &History| {
            let mut found = Vec::new();
            for feature in &history.features {
                named_features(feature, &mut found);
            }
            found
        };
        let alone = features(&history);
        assert!(!alone.is_empty());
        history.relocate(100, 2, "Part", &mut Default::default());
        let moved: Vec<u64> = alone.iter().map(|id| id + 100).collect();
        assert_eq!(features(&history), moved);
    }
}
