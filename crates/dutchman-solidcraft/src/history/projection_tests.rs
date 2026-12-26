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
        held: Vec::new(),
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
    /// Like `Unnamed`, but the projection states the faces across that side.
    Sided,
    /// The face has an edge besides the projected ones.
    Wider,
    /// The first side is two edges of one face and the last side is another face's.
    Shared,
    /// No face has an edge along the first and third side.
    Opposite,
    /// Like `Unnamed`, but another face has that side too.
    Backup,
    /// No body here has faces along the projected curves.
    Elsewhere,
}

type Side = (String, [f64; 3], [f64; 3]);

/// The faces of the mock body with their edges: name, start and end.
fn faces(fault: Fault) -> Vec<(&'static str, Vec<Side>)> {
    let side = |face: &str, i: usize, a: [f64; 3], b: [f64; 3]| {
        (format!("{face}:top|{face}:side:l{i}"), a, b)
    };
    let whole = |face: &str, i: usize| side(face, i, CORNERS[i], CORNERS[(i + 1) % 4]);
    let all = |face: &str| (0..4).map(|i| whole(face, i)).collect::<Vec<_>>();
    let half = [0.5, 1.0, 0.0];
    match fault {
        Fault::Elsewhere => Vec::new(),
        Fault::TwoFaces => vec![("F1", all("F1")), ("F2", all("F2"))],
        Fault::Wider => {
            let mut edges = all("F1");
            edges.push(side("F1", 9, [3.0, 3.0, 0.0], [4.0, 3.0, 0.0]));
            vec![("F1", edges)]
        }
        Fault::Shared => vec![
            (
                "F1",
                vec![
                    side("F1", 0, CORNERS[0], half),
                    whole("F1", 1),
                    whole("F1", 2),
                ],
            ),
            ("F3", vec![side("F3", 4, half, CORNERS[1]), whole("F3", 3)]),
        ],
        Fault::Backup => vec![
            ("F1", all("F1")),
            ("F3", vec![whole("F3", 1), whole("F3", 2), whole("F3", 3)]),
        ],
        Fault::Opposite => vec![("F1", vec![whole("F1", 1), whole("F1", 3)])],
        _ => vec![("F1", all("F1"))],
    }
}

fn mid(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|k| (a[k] + b[k]) / 2.0)
}

fn solidcraft(
    fault: Fault,
) -> impl FnMut(&History, &[u64], &[Value]) -> Result<Vec<Value>, String> {
    move |history, _, script| {
        let linked = history.features[0].pointer("/sketch/links").is_some();
        let fixed = history.features[0]["sketch"]["curves"][0]["fixed"] == true;
        let place = |id: String, at: [f64; 3]| json!({"id": id, "world": at, "at": [at[0], at[1]]});
        // Each face has a point of its own.
        let spot = |k: usize| json!([0.5, 1.5 + 0.01 * k as f64, 0.0]);
        Ok(script
            .iter()
            .map(|command| match command["command"].as_str().unwrap_or_default() {
                "sketch.inspect" => {
                    let mut points: Vec<Value> = (1..)
                        .zip(CORNERS)
                        .map(|(i, at)| place(format!("p{i}"), at))
                        .collect();
                    let mut curves: Vec<Value> = (0..4)
                        .map(|i| {
                            json!({"id": format!("l{}", i + 1), "type": "line",
                                "start": format!("p{}", i + 1), "end": format!("p{}", (i + 1) % 4 + 1)})
                        })
                        .collect();
                    let mut links = Vec::new();
                    // A projection has lines and points of its own, one link per face.
                    let asked = script.iter().filter_map(|c| c.pointer("/params/refs/0/face"));
                    for (n, at) in (1..).zip(asked) {
                        let (_, edges) = faces(fault)
                            .into_iter()
                            .enumerate()
                            .find(|(k, _)| spot(*k) == *at)
                            .map(|(_, face)| face)
                            .unwrap_or_default();
                        let link = format!("j{n}");
                        let mut names = Vec::new();
                        for (i, (name, a, b)) in edges.iter().enumerate() {
                            let id = format!("{link}-{i}");
                            points.push(place(format!("{id}a"), *a));
                            points.push(place(format!("{id}b"), *b));
                            curves.push(json!({"id": id, "type": "line", "link": link,
                                "start": format!("{id}a"), "end": format!("{id}b")}));
                            let unnamed = name == "F1:top|F1:side:l2"
                                && matches!(fault, Fault::Unnamed | Fault::Sided | Fault::Backup);
                            names.push(if unnamed { String::new() } else { name.clone() });
                        }
                        let face = names.first().and_then(|n| n.split(':').next()).map(str::to_owned);
                        let mut made = json!({"id": link, "curve_edges": names,
                            "face_name": format!("{}:top", face.unwrap_or_default())});
                        if fault == Fault::Sided {
                            made["curve_sides"] = json!([[], [], ["F1:side:l2"], []]);
                        }
                        links.push(made);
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
                "model.edges" => {
                    let edges: Vec<Value> = faces(fault)
                        .into_iter()
                        .flat_map(|(_, edges)| edges)
                        .map(|(name, a, b)| {
                            json!({"name": name, "start": a, "end": b, "mid": mid(a, b)})
                        })
                        .collect();
                    json!({"edges": edges})
                }
                "model.faces" => {
                    let faces: Vec<Value> = faces(fault)
                        .iter()
                        .enumerate()
                        .map(|(k, (face, _))| {
                            json!({"name": format!("{face}:top"), "point": spot(k),
                                "plane_normal": [0.0, 0.0, 1.0]})
                        })
                        .collect();
                    json!({"faces": faces})
                }
                _ => json!({}),
            })
            .collect())
    }
}

#[test]
fn the_drawn_lines_are_tied_to_a_link_of_the_one_face_that_has_them_as_edges() {
    let mut history = history();
    assert_eq!(link(&mut history, &mut solidcraft(Fault::None)), []);
    let sketch = &history.features[0]["sketch"];
    assert_eq!(
        sketch["links"],
        json!([{"id": "j1", "kind": "project", "face_name": "F1:top",
            "source": {"at": [0.5, 1.5, 0.0], "body": "Body1", "type": "face"},
            "curve_edges": ["F1:top|F1:side:l0", "F1:top|F1:side:l1",
                "F1:top|F1:side:l2", "F1:top|F1:side:l3"]}])
    );
    // The drawn lines stay as they were; the link's are construction lines with own points.
    assert_eq!(sketch["curves"][0].get("link"), None);
    assert_eq!(
        sketch["curves"][5],
        json!({"id": "l6", "type": "line", "a": 6, "b": 7, "construction": true, "link": "j1"})
    );
    assert_eq!(
        sketch["points"][6],
        json!({"id": "p6", "pos": [0.0, 1.0], "fixed": true, "link": "j1"})
    );
    let ties = sketch["constraints"].as_array().unwrap();
    assert_eq!(ties.len(), 4);
    assert_eq!(ties[0]["type"], "coincident");
    assert_eq!(ties[0]["p"], 1);
    assert_eq!(sketch["counters"], json!({"j": 1, "k": 4, "l": 9, "p": 13}));
}

#[test]
fn a_side_without_a_name_is_linked_where_the_faces_across_it_are_known() {
    let mut history = history();
    assert_eq!(link(&mut history, &mut solidcraft(Fault::Sided)), []);
    let link = &history.features[0]["sketch"]["links"][0];
    assert_eq!(link["curve_edges"][2], "");
    assert_eq!(link["curve_sides"], json!([[], [], ["F1:side:l2"], []]));
}

#[test]
fn a_face_with_further_edges_is_linked_whole() {
    let mut history = history();
    assert_eq!(link(&mut history, &mut solidcraft(Fault::Wider)), []);
    let sketch = &history.features[0]["sketch"];
    assert_eq!(sketch["links"].as_array().unwrap().len(), 1);
    assert_eq!(
        sketch["links"][0]["curve_edges"].as_array().unwrap().len(),
        5
    );
    assert_eq!(sketch["constraints"].as_array().unwrap().len(), 4);
}

#[test]
fn several_faces_give_the_sides_of_one_outline() {
    let mut history = history();
    assert_eq!(link(&mut history, &mut solidcraft(Fault::Shared)), []);
    let sketch = &history.features[0]["sketch"];
    let links = sketch["links"].as_array().unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!(links[0]["face_name"], "F1:top");
    assert_eq!(links[1]["face_name"], "F3:top");
    assert_eq!(sketch["constraints"].as_array().unwrap().len(), 4);
}

#[test]
fn another_face_is_tried_for_a_side_that_cannot_be_found_again() {
    let mut history = history();
    assert_eq!(link(&mut history, &mut solidcraft(Fault::Backup)), []);
    let sketch = &history.features[0]["sketch"];
    let links = sketch["links"].as_array().unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!(links[1]["curve_edges"][1], "F3:top|F3:side:l2");
    assert_eq!(sketch["constraints"].as_array().unwrap().len(), 4);
}

#[test]
fn a_side_without_an_edge_keeps_the_sketch_fixed_and_says_which() {
    let mut history = history();
    assert_eq!(link(&mut history, &mut solidcraft(Fault::Opposite)), []);
    assert!(history.unlinked[0].why.contains("(not along l1, l3)"));
    let sketch = &history.features[0]["sketch"];
    assert_eq!(sketch.get("links"), None);
    assert_eq!(sketch["curves"][0]["fixed"], true);
}

#[test]
fn a_sketch_stays_fixed_where_the_link_is_not_proven() {
    for fault in [Fault::Unnamed, Fault::OtherBody, Fault::TwoFaces] {
        let mut history = history();
        let kept = link(&mut history, &mut solidcraft(fault));
        if fault == Fault::Unnamed {
            assert!(kept[0].1.ends_with("(along l3)"), "{}", kept[0].1);
        }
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
fn a_sketch_with_no_source_here_waits_for_the_other_parts_and_can_be_freed() {
    let mut history = history();
    let drawn = history.features.clone();
    assert_eq!(link(&mut history, &mut solidcraft(Fault::Elsewhere)), []);
    assert_eq!(history.unlinked.len(), 1);
    let sketch = &history.features[0]["sketch"];
    assert_eq!(sketch["curves"][0]["fixed"], true);
    assert_eq!(sketch["points"][1]["fixed"], true);
    history.projections = vec![history.unlinked[0].pending.clone()];
    release(&mut history);
    for key in ["curves", "points"] {
        let freed = history.features[0]["sketch"][key].as_array().unwrap();
        let before = drawn[0]["sketch"][key].as_array().unwrap();
        for (freed, before) in freed.iter().zip(before) {
            assert_eq!(freed["fixed"] == true, before["fixed"] == true);
        }
    }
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
    for fault in [Fault::None, Fault::Shared, Fault::Sided] {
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

#[test]
fn a_sketch_waiting_for_the_other_parts_keeps_its_number_in_the_assembly() {
    // Several parts of one source file, and one of a file of its own.
    for file in [Some("one"), None] {
        let mut history = history();
        link(&mut history, &mut solidcraft(Fault::Elsewhere));
        let (mut taken, mut written) = Default::default();
        history.relocate_part(100, 2, "Part", &mut taken, file, &mut written);
        assert_eq!(history.features[0]["id"], 103);
        assert_eq!(history.unlinked[0].pending.sketch, 103);
    }
}
