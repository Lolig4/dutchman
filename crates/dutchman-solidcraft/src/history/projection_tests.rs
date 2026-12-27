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
        curves: ["l1", "l2", "l3", "l4"].map(str::to_owned).to_vec(),
        ..Pending::default()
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
    let mut rows = rows.to_vec();
    rows[3]["projects_support"] = json!(true);
    rows[0]["provenance"] = json!({"status": "unresolved", "reason": "sketch_entity"});
    let entities = ["a", "b", "c", "d"].map(|name| (name, name)).into();
    assert_eq!(
        grouped(&rows, &entities),
        [("a", false), ("d", true)]
            .map(|(name, of_support)| Projection {
                entities: [name.to_owned()].into(),
                of_support,
                of_sketch: name == "a",
            })
            .to_vec()
    );
}

#[test]
fn each_sketch_keeps_the_projection_of_its_own_face() {
    let sketch = |id: &str| {
        json!({"id": id, "placement": {"kind": "resolved", "frame": {
            "origin": {"x": 0.0, "y": 0.0, "z": 0.0}, "normal": {"x": 0.0, "y": 0.0, "z": 1.0},
            "u_axis": {"x": 1.0, "y": 0.0, "z": 0.0}}}})
    };
    let circle = |sketch: &str, id: &str, u: f64| {
        json!({"id": id, "sketch": sketch, "construction": false, "geometry":
            {"kind": "circle", "center": {"u": u, "v": 0.0}, "radius": 1.0}})
    };
    let model = json!({"sketches": [sketch("s"), sketch("t")], "sketch_entities": [
        circle("s", "a", 0.0), circle("s", "b", 4.0), circle("t", "c", 0.0)]});
    let mut ctx = crate::history::Context::new(&model);
    ctx.projected = [("a", true), ("b", false), ("c", true)]
        .map(|(entity, of_support)| Projection {
            entities: [entity.to_owned()].into(),
            of_support,
            of_sketch: false,
        })
        .to_vec();
    for id in ["s", "t"] {
        let binding = json!({"sketch": {"kind": "planar", "sketch": id}});
        let feature = json!({"id": id, "name": id});
        crate::history::sketch::map(&feature, &binding, &mut ctx, &mut Default::default()).unwrap();
    }
    let kept = |at: usize| (&ctx.projections[at].curves, &ctx.projections[at].support);
    assert_eq!(kept(0).0.len(), 2);
    assert_eq!(*kept(0).1, kept(0).0[..1]);
    assert_eq!(kept(1).0.len(), 1);
    assert_eq!(kept(1).1, kept(1).0);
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

/// An edge of a mock body: its name, ends, middle and length.
type Edge = (&'static str, [f64; 3], [f64; 3], [f64; 3], f64);

fn straight(name: &'static str, a: [f64; 3], b: [f64; 3]) -> Edge {
    (name, a, b, mid(a, b), distance(a, b))
}

/// A sketch on the XY plane with the points `points`, `curves` and `constraints`, of whose curves
/// each group in `groups` was projected.
fn drawing(points: &[[f64; 2]], curves: Value, constraints: Value, groups: &[&[&str]]) -> History {
    let mut history = History::default();
    let points: Vec<Value> = (1..)
        .zip(points)
        .map(|(i, at)| json!({"id": format!("p{i}"), "pos": at, "fixed": false}))
        .collect();
    history.features = vec![
        json!({"id": 3, "type": "sketch", "name": "Outline", "sketch": {
            "points": points, "curves": curves, "constraints": constraints}}),
        json!({"id": 4, "type": "extrude", "sketch": 3}),
    ];
    let owned = |group: &&[&str]| group.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    let faces: Vec<Vec<String>> = groups.iter().map(owned).collect();
    history.projections = vec![Pending {
        sketch: 3,
        curves: faces.concat(),
        faces,
        ..Pending::default()
    }];
    history
}

/// SolidCraft with one body of `edges`, whose faces are given by name and normal. It shows the
/// sketch as written, with the projections the script asks for.
fn scene<'a>(
    faces: &'a [(&'static str, [f64; 3])],
    edges: &'a [Edge],
) -> impl FnMut(&History, &[u64], &[Value]) -> Result<Vec<Value>, String> + 'a {
    move |history, _, script| {
        let sketch = &history.features[0]["sketch"];
        let list = |key: &str| sketch[key].as_array().unwrap().clone();
        let spot = |face: &str| json!([0.25, faces.iter().position(|f| f.0 == face), 0.0]);
        let mut points: Vec<Value> = list("points")
            .iter()
            .map(|p| {
                json!({"id": p["id"], "at": p["pos"], "world": [p["pos"][0], p["pos"][1], 0.0]})
            })
            .collect();
        let ids: Vec<Value> = points.iter().map(|p| p["id"].clone()).collect();
        let id = |place: &Value| ids[place.as_u64().unwrap() as usize].clone();
        let mut curves: Vec<Value> = list("curves")
            .iter()
            .map(|c| {
                if c["type"] == "circle" {
                    json!({"id": c["id"], "type": "circle", "center": id(&c["c"]), "radius": c["r"]})
                } else {
                    let mut row = json!({"id": c["id"], "type": c["type"],
                        "start": id(&c["a"]), "end": id(&c["b"])});
                    if c["type"] == "arc" {
                        row["center"] = id(&c["c"]);
                    }
                    row
                }
            })
            .collect();
        let mut links = Vec::new();
        let sources = script
            .iter()
            .filter(|c| c["command"] == "sketch.project")
            .flat_map(|c| c["params"]["refs"].as_array().unwrap());
        for source in sources {
            let link = format!("j{}", links.len() + 1);
            let mut place = |at: [f64; 3]| {
                let id = format!("{link}-p{}", points.len());
                points.push(json!({"id": id, "link": link, "at": [at[0], at[1]],
                    "world": [at[0], at[1], 0.0]}));
                id
            };
            if source.get("vertex").is_some() {
                let at: [f64; 3] = serde_json::from_value(source["vertex"].clone()).unwrap();
                let meet: Vec<&str> = edges
                    .iter()
                    .filter(|e| e.1 == at || e.2 == at)
                    .map(|e| e.0)
                    .collect();
                place(at);
                links.push(json!({"id": link, "vertex_name": meet.join("&")}));
                continue;
            }
            let face = faces
                .iter()
                .find(|f| spot(f.0) == source["face"])
                .map(|f| f.0);
            let face = face.unwrap();
            let is_picked = |e: &&Edge| faces_of(e.0).contains(&face);
            let mut names = Vec::new();
            for (name, a, b, middle, _) in edges.iter().filter(is_picked) {
                let id = format!("{link}-{}", names.len());
                curves.push(if a == b {
                    json!({"id": id, "type": "circle", "link": link,
                        "center": place(mid(*a, *middle)), "radius": distance(*a, *middle) / 2.0})
                } else if distance(mid(*a, *b), *middle) > NEAR {
                    let round = XY.round_through([*a, *b], *middle, None).unwrap();
                    let from = XY.angle(round.center, *a);
                    let forth = (from - round.from).abs() < 1e-9;
                    let (a, b) = if forth { (a, b) } else { (b, a) };
                    json!({"id": id, "type": "arc", "link": link, "radius": round.radius,
                        "center": place(round.center), "start": place(*a), "end": place(*b)})
                } else {
                    json!({"id": id, "type": "line", "link": link, "start": place(*a), "end": place(*b)})
                });
                names.push(*name);
            }
            // The edges of a face named so are joined.
            if face.starts_with("joined") {
                links.push(json!({"id": link, "face_name": face}));
                continue;
            }
            let made = json!({"id": link, "curve_edges": names, "face_name": face});
            links.push(made);
        }
        Ok(script
            .iter()
            .map(
                |command| match command["command"].as_str().unwrap_or_default() {
                    "sketch.inspect" => json!({"status": "solved", "dof": 0,
                    "constraints": sketch["constraints"], "points": points, "curves": curves,
                    "links": links,
                    "world_plane": {"x_dir": [1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0]}}),
                    "document.inspect" => {
                        json!({"bodies": [{"name": "Body1", "faces": 6, "volume_mm3": 8.0}]})
                    }
                    "model.edges" => json!({"edges": edges
                    .iter()
                    .map(|(name, a, b, middle, length)| {
                        json!({"name": name, "start": a, "end": b, "mid": middle, "length": length})
                    })
                    .collect::<Vec<_>>()}),
                    "model.faces" => json!({"faces": faces
                    .iter()
                    .map(|(name, normal)| {
                        json!({"name": name, "point": spot(name), "plane_normal": normal})
                    })
                    .collect::<Vec<_>>()}),
                    _ => json!({}),
                },
            )
            .collect())
    }
}

const XY: Frame = Frame {
    x: [1.0, 0.0, 0.0],
    y: [0.0, 1.0, 0.0],
    normal: [0.0, 0.0, 1.0],
};
const UP: [f64; 3] = [0.0, 0.0, 1.0];
const BACK: [f64; 3] = [0.0, 1.0, 0.0];

fn round(radius: f64, length: f64) -> Edge {
    (
        "T|H",
        [5.0 + radius, 5.0, 2.0],
        [5.0 + radius, 5.0, 2.0],
        [5.0 - radius, 5.0, 2.0],
        length,
    )
}

#[test]
fn two_projected_lines_follow_the_one_edge_they_lie_on() {
    let drawn = |constraints: Value| {
        let curves = json!([{"id": "l1", "type": "line", "a": 0, "b": 1},
            {"id": "l2", "type": "line", "a": 1, "b": 2}]);
        let points = [[0.0, 0.0], [2.0, 0.0], [5.0, 0.0], [2.0, 3.0]];
        drawing(&points, curves, constraints, &[&["l1", "l2"]])
    };
    let edges = [straight("T|S", [0.0, 0.0, 1.0], [5.0, 0.0, 1.0])];
    let faces = [("T", UP)];
    // The point between them can slide, which the scene doesn't count.
    let sliding = |mut history: History| {
        let mut plain = scene(&faces, &edges);
        let found = link(
            &mut history,
            &mut |history: &History, steps: &[u64], script: &[Value]| {
                let sketch = &history.features[0]["sketch"];
                let slides = sketch["constraints"]
                    .as_array()
                    .is_some_and(|ties| ties.iter().any(|tie| tie["type"] == "point_on_curve"));
                let dof = match sketch["curves"][0]["fixed"] == true {
                    _ if slides => 1,
                    true => 0,
                    false => 6,
                };
                let mut shown = plain(history, steps, script)?;
                for shown in &mut shown {
                    if shown.get("dof").is_some() {
                        shown["dof"] = json!(dof);
                    }
                }
                Ok(shown)
            },
        );
        (history, found)
    };
    let (history, _) = sliding(drawn(json!([])));
    let ties = &history.features[0]["sketch"]["constraints"];
    assert_eq!(history.unlinked.first().map(|u| u.why.clone()), None);
    assert_eq!(ties.as_array().map(Vec::len), Some(3), "{ties}");
    assert_eq!(
        ties[1],
        json!({"id": "k2", "type": "point_on_curve", "p": 1, "c": 2})
    );
    // Something else stands on that point.
    let held = json!([{"id": "k1", "type": "coincident", "p": 3, "q": 1}]);
    let (history, found) = sliding(drawn(held));
    assert_eq!(history.features[0]["sketch"].get("links"), None);
    assert!(found[0].1.contains("not all of its ends"), "{}", found[0].1);
}

#[test]
fn a_corner_where_an_arc_runs_into_a_line_is_the_one_solidcraft_has() {
    // The arc is around (0, 1); it touches the line at x = 0, the source ends it further on.
    let on = |angle: f64| [angle.sin(), 1.0 - angle.cos(), 1.0];
    let quarter = std::f64::consts::FRAC_PI_2;
    let edges = |past: f64| {
        let length = quarter - past;
        [
            (
                "T|R",
                on(past),
                on(quarter),
                on(past + length / 2.0),
                length,
            ),
            straight("T|S", [-4.0, 0.0, 1.0], on(past)),
        ]
    };
    let drawn = |past: f64| {
        let (from, to) = (on(past), on(quarter));
        let points = [[0.0, 1.0], [from[0], from[1]], [to[0], to[1]], [-4.0, 0.0]];
        let curves = json!([{"id": "a1", "type": "arc", "c": 0, "a": 1, "b": 2},
            {"id": "l1", "type": "line", "a": 3, "b": 1}]);
        drawing(&points, curves, json!([]), &[&["a1", "l1"]])
    };
    let faces = [("T", UP)];
    for past in [0.0009, -0.0009] {
        let mut history = drawn(past);
        assert_eq!(link(&mut history, &mut scene(&faces, &edges(0.0))), []);
        assert!(history.unlinked.is_empty(), "{:?}", history.unlinked);
        let sketch = &history.features[0]["sketch"];
        assert_eq!(sketch["constraints"].as_array().unwrap().len(), 4);
    }
    // Further along they are apart.
    let mut history = drawn(0.02);
    link(&mut history, &mut scene(&faces, &edges(0.0)));
    assert_eq!(history.unlinked.len(), 1);
}

#[test]
fn circles_and_edges_solidcraft_joins_stay_fixed() {
    let round_edge = [round(3.0, TAU * 3.0)];
    let circle = json!([{"id": "c1", "type": "circle", "c": 0, "r": 3.0}]);
    let line = json!([{"id": "l1", "type": "line", "a": 0, "b": 1}]);
    let joined = [
        straight("joined|A", [0.0, 0.0, 1.0], [3.0, 0.0, 1.0]),
        straight("joined|B", [3.0, 0.0, 1.0], [5.0, 0.0, 1.0]),
    ];
    let mut round = drawing(&[[5.0, 5.0]], circle, json!([]), &[&["c1"]]);
    let mut single = drawing(&[[0.0, 0.0], [5.0, 0.0]], line, json!([]), &[&["l1"]]);
    let first = link(&mut round, &mut scene(&[("T", UP)], &round_edge));
    let second = link(&mut single, &mut scene(&[("joined", UP)], &joined));
    for (history, why) in [(round, first), (single, second)] {
        let sketch = &history.features[0]["sketch"];
        assert_eq!(sketch.get("links"), None);
        assert_eq!(sketch["curves"][0]["fixed"], true);
        assert!(why[0].1.contains(SINGLE_EDGES), "{}", why[0].1);
    }
}

#[test]
fn an_edge_numbered_among_those_of_two_faces_is_beside_both() {
    let known = BTreeSet::from(["F1:top", "F2:side:l1", "F3:side:l4~2"]);
    assert_eq!(
        faces_beside("F1:top|F2:side:l1~12", &known),
        ["F1:top", "F2:side:l1"]
    );
    assert_eq!(
        faces_beside("F1:top|F3:side:l4~2", &known),
        ["F1:top", "F3:side:l4~2"]
    );
    assert_eq!(
        faces_beside("F1:top|F9:side:l1~2", &known),
        ["F1:top", "F9:side:l1~2"]
    );
}

/// A wall standing on the sketch along y = 1, from x = 0 to 4, lower from x = 3 on.
fn wall() -> Vec<Edge> {
    vec![
        straight("W|B", [0.0, 1.0, 0.0], [4.0, 1.0, 0.0]),
        straight("W|L", [0.0, 1.0, 0.0], [0.0, 1.0, 5.0]),
        straight("W|T", [0.0, 1.0, 5.0], [3.0, 1.0, 5.0]),
        straight("W|S", [3.0, 1.0, 5.0], [3.0, 1.0, 2.0]),
        straight("W|Step", [3.0, 1.0, 2.0], [4.0, 1.0, 2.0]),
        straight("W|R", [4.0, 1.0, 2.0], [4.0, 1.0, 0.0]),
    ]
}

/// The wall's lines as the source projects them, all construction, and a drawn line from the
/// middle corner unless `loose`.
fn wall_drawing(loose: bool) -> History {
    let line = |id: &str, a: u64, b: u64, construction: bool| json!({"id": id, "type": "line", "a": a, "b": b, "construction": construction});
    let curves = vec![
        line("l1", 0, 1, true),
        line("l2", 1, 2, true),
        line("l3", 2, 0, true),
        // An upright edge has no length here.
        line("l4", 3, 4, true),
        line("l5", 5, 6, false),
    ];
    let mut constraints = json!([]);
    if !loose {
        constraints = json!([{"id": "k1", "type": "coincident", "p": 5, "q": 1}]);
    }
    let points = [
        [0.0, 1.0],
        [3.0, 1.0],
        [4.0, 1.0],
        [2.0, 1.0],
        [2.0, 1.0],
        [3.0, 1.0],
        [3.0, 9.0],
    ];
    drawing(
        &points,
        json!(curves),
        constraints,
        &[&["l1", "l2", "l3", "l4"]],
    )
}

#[test]
fn lines_of_an_upright_face_follow_its_corners() {
    let mut history = wall_drawing(false);
    let found = link(&mut history, &mut scene(&[("W", BACK)], &wall()));
    assert_eq!(found, []);
    assert!(history.unlinked.is_empty());
    let sketch = &history.features[0]["sketch"];
    let links = sketch["links"].as_array().unwrap();
    assert_eq!(links.len(), 3);
    for (link, x) in links.iter().zip([0.0, 3.0, 4.0]) {
        assert_eq!(link["source"]["type"], "vertex");
        assert_eq!(link["source"]["at"][0], x);
        assert_ne!(link["vertex_name"], "");
    }
    let ties = sketch["constraints"].as_array().unwrap();
    assert_eq!(ties.len(), 4);
    assert_eq!((&ties[1]["p"], &ties[1]["q"]), (&json!(0), &json!(7)));
    assert_eq!(sketch["points"][7]["link"], "j1");
    // The line nothing refers to stays where it is.
    assert_eq!(sketch["curves"][3]["fixed"], true);
    assert_eq!(sketch["points"][3]["fixed"], true);
    assert_eq!(sketch["points"][0]["fixed"], false);
}

#[test]
fn lines_of_an_upright_face_that_nothing_refers_to_stay_fixed_without_a_source() {
    let mut history = wall_drawing(true);
    assert_eq!(link(&mut history, &mut scene(&[], &[])), []);
    assert!(history.unlinked.is_empty());
    let sketch = &history.features[0]["sketch"];
    assert_eq!(sketch.get("links"), None);
    assert!((0..4).all(|k| sketch["curves"][k]["fixed"] == true));
    assert_eq!(sketch["curves"][4].get("fixed"), None);
}

#[test]
fn an_upright_face_is_taken_only_where_it_is_the_one_with_all_corners() {
    let without = |name: &str| -> Vec<Edge> {
        let mut edges = wall();
        edges.retain(|edge| edge.0 != name);
        edges
    };
    // No corner in the middle joined by an upright edge; none at all there.
    let mut open = without("W|S");
    for edges in [open.clone(), {
        open.retain(|edge| edge.0 != "W|Step" && edge.0 != "W|T");
        open
    }] {
        let mut history = wall_drawing(false);
        link(&mut history, &mut scene(&[("W", BACK)], &edges));
        assert_eq!(history.unlinked.len(), 1);
        assert_eq!(history.features[0]["sketch"]["curves"][0]["fixed"], true);
    }
    // Two of them.
    let mut twice = wall();
    twice.extend(wall().into_iter().map(|edge| {
        let name: &'static str = Box::leak(edge.0.replace("W|", "V|").into_boxed_str());
        let off = |p: [f64; 3]| [p[0], p[1], p[2] + 9.0];
        (name, off(edge.1), off(edge.2), off(edge.3), edge.4)
    }));
    let mut history = wall_drawing(false);
    let faces = [("W", BACK), ("V", BACK)];
    let found = link(&mut history, &mut scene(&faces, &twice));
    assert!(
        found[0].1.contains("several upright faces"),
        "{}",
        found[0].1
    );
}

/// A roof over the rectangle from (0, 0) to (6, 4), rising along y.
fn roof(name: &'static str, low: f64) -> Vec<Edge> {
    let edge = |other: &str, a: [f64; 2], b: [f64; 2]| {
        let at = |p: [f64; 2]| [p[0], p[1], low + p[1]];
        let name: &'static str = Box::leak(format!("{name}|{other}").into_boxed_str());
        straight(name, at(a), at(b))
    };
    vec![
        edge("A", [0.0, 0.0], [6.0, 0.0]),
        edge("B", [6.0, 0.0], [6.0, 4.0]),
        edge("C", [6.0, 4.0], [0.0, 4.0]),
        edge("D", [0.0, 4.0], [0.0, 0.0]),
    ]
}

#[test]
fn lines_projected_from_an_inclined_face_follow_it_where_they_are_its_whole_outline() {
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let slope = [0.0, -half, half];
    let lines = [(1, 0, 1), (2, 1, 2), (3, 2, 3), (4, 3, 0)]
        .map(|(i, a, b)| json!({"id": format!("l{i}"), "type": "line", "a": a, "b": b}));
    let all = ["l1", "l2", "l3", "l4"];
    let linked = |groups: &[&[&str]], faces: &[(&'static str, [f64; 3])], edges: &[Edge]| {
        let mut history = drawing(&PLACES, json!(lines), json!([]), groups);
        let found = link(&mut history, &mut scene(faces, edges));
        let sketch = history.features[0]["sketch"].clone();
        let why = found.into_iter().map(|(_, why)| why);
        let why: Vec<String> = why
            .chain(history.unlinked.into_iter().map(|u| u.why))
            .collect();
        (sketch, why)
    };
    let (sketch, why) = linked(&[&all], &[("R", slope)], &roof("R", 1.0));
    assert_eq!(why, Vec::<String>::new());
    assert_eq!(sketch["links"].as_array().map(Vec::len), Some(1));
    assert_eq!(sketch["links"][0]["face_name"], "R");
    // The source projected its lines from two faces, so this one is not their source.
    let halves: [&[&str]; 2] = [&all[..2], &all[2..]];
    let (sketch, why) = linked(&halves, &[("R", slope)], &roof("R", 1.0));
    assert_eq!(sketch.get("links"), None);
    assert!(why[0].contains(NOWHERE), "{}", why[0]);
    // Another edge of the face lies elsewhere.
    let mut wider = roof("R", 1.0);
    wider.push(straight("R|E", [2.0, 1.0, 2.0], [3.0, 1.0, 2.0]));
    let (sketch, _) = linked(&[&all], &[("R", slope)], &wider);
    assert_eq!(sketch.get("links"), None);
    // Two such faces, one above the other.
    let mut two = roof("R", 1.0);
    two.extend(roof("Q", 5.0));
    let (sketch, why) = linked(&[&all], &[("R", slope), ("Q", slope)], &two);
    assert_eq!(sketch.get("links"), None);
    assert!(why[0].contains("several faces"), "{}", why[0]);
}

/// The outline of a face, of which the edges but the last are along the lines.
fn outline() -> Vec<Edge> {
    vec![
        straight("T|A", [0.0, 0.0, 0.0], [6.0, 0.0, 0.0]),
        straight("T|B", [6.0, 0.0, 0.0], [6.0, 4.0, 0.0]),
        straight("T|C", [6.0, 4.0, 0.0], [0.0, 4.0, 0.0]),
        straight("T|D", [0.0, 4.0, 0.0], [0.0, 0.0, 0.0]),
        // Another face in the plane, along a part of one of the lines.
        straight("U|A", [0.0, 0.0, 0.0], [6.0, 0.0, 0.0]),
        straight("U|E", [6.0, 0.0, 0.0], [6.0, -3.0, 0.0]),
    ]
}

/// Where a sketch goes that the source says lies on a face, with the corners `points`.
fn placed(points: [[f64; 2]; 4], faces: &[(&'static str, [f64; 3])]) -> (Value, Vec<String>) {
    let lines = [(1, 0, 1), (2, 1, 2), (3, 2, 3), (4, 3, 0)]
        .map(|(i, a, b)| json!({"id": format!("l{i}"), "type": "line", "a": a, "b": b}));
    let names = ["l1", "l2", "l3", "l4"];
    let mut history = drawing(&points, json!(lines), json!([]), &[&names]);
    history.features[0]["plane"] = json!({"type": "custom", "plane": FRAME.clone()});
    history.projections[0].support = names.map(str::to_owned).to_vec();
    let supports = support::waiting(&history);
    let left = support::place(&mut history, &supports, &mut scene(faces, &outline()));
    assert_eq!(history.features[0]["plane"]["plane"], *FRAME);
    let left = left.into_iter().map(|(_, why)| why).collect();
    (history.features[0]["plane"].clone(), left)
}

static FRAME: std::sync::LazyLock<Value> = std::sync::LazyLock::new(
    || json!({"origin": [0.0, 0.0, 0.0], "x_dir": [1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0]}),
);

const PLACES: [[f64; 2]; 4] = [[0.0, 0.0], [6.0, 0.0], [6.0, 4.0], [0.0, 4.0]];

#[test]
fn a_sketch_lies_on_the_face_whose_projection_the_source_marks() {
    let (plane, left) = placed(PLACES, &[("U", UP), ("T", UP)]);
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(
        (&plane["type"], &plane["at"]),
        (&json!("face"), &json!([0.25, 1, 0.0]))
    );
}

#[test]
fn a_sketch_keeps_its_plane_where_its_face_is_not_certain() {
    let down = UP.map(|v| -v);
    let mut short = PLACES;
    short[2] = [6.0, 5.0];
    for (corners, faces) in [
        // It faces the other way.
        (PLACES, vec![("U", UP), ("T", down)]),
        // Its edges are not along all of the lines.
        (short, vec![("U", UP), ("T", UP)]),
    ] {
        let (plane, left) = placed(corners, &faces);
        assert_eq!(plane["type"], "custom");
        assert_eq!(left.len(), 1);
    }
    // Two faces have the same edges.
    let mut history = drawing(
        &PLACES[..2],
        json!([{"id": "l1", "type": "line", "a": 0, "b": 1}]),
        json!([]),
        &[&["l1"]],
    );
    history.features[0]["plane"] = json!({"type": "custom", "plane": FRAME.clone()});
    history.projections[0].support = vec!["l1".to_owned()];
    let supports = support::waiting(&history);
    let left = support::place(
        &mut history,
        &supports,
        &mut scene(&[("T", UP), ("U", UP)], &outline()),
    );
    assert_eq!(history.features[0]["plane"]["type"], "custom");
    assert!(left[0].1.contains("several faces"), "{}", left[0].1);
}

#[test]
fn an_arc_follows_an_edge_in_two_pieces() {
    let at = |turn: f64| {
        let angle = turn * TAU;
        [5.0 + 3.0 * angle.cos(), 5.0 + 3.0 * angle.sin(), 2.0]
    };
    let piece = |name: &'static str, from: f64, to: f64| -> Edge {
        let length = (to - from).abs() * TAU * 3.0;
        (name, at(from), at(to), at((from + to) / 2.0), length)
    };
    let drawn = || {
        let points = [
            [5.0, 5.0],
            [at(0.0)[0], at(0.0)[1]],
            [at(0.25)[0], at(0.25)[1]],
        ];
        let arc = json!([{"id": "c1", "type": "arc", "c": 0, "a": 1, "b": 2}]);
        drawing(&points, arc, json!([]), &[&["c1"]])
    };
    let mut history = drawn();
    let quarter = [piece("T|A", 0.0, 0.1), piece("T|B", 0.25, 0.1)];
    assert_eq!(link(&mut history, &mut scene(&[("T", UP)], &quarter)), []);
    let ties = history.features[0]["sketch"]["constraints"].as_array();
    assert_eq!(ties.unwrap().len(), 3);
    // The rest of the circle is not along it.
    let mut history = drawn();
    link(
        &mut history,
        &mut scene(&[("T", UP)], &[piece("T|A", 0.25, 1.0)]),
    );
    assert_eq!(history.unlinked.len(), 1);
}

/// Two parallel sketches 5 apart, the second with the projection of an arc of the first.
#[test]
fn a_projected_curve_of_another_sketch_is_the_one_exactly_across() {
    let arc = |id: &str, radius: f64, link: Value| {
        json!({"id": id, "type": "arc", "start": format!("{id}a"), "end": format!("{id}b"),
            "center": "c", "radius": radius, "link": link})
    };
    let sketch = |z: f64, curves: Vec<Value>| {
        let mut points = vec![json!({"id": "c", "world": [0.0, 0.0, z]})];
        for curve in &curves {
            let (id, r) = (
                curve["id"].as_str().unwrap(),
                curve["radius"].as_f64().unwrap(),
            );
            points.push(json!({"id": format!("{id}a"), "world": [r, 0.0, z]}));
            points.push(json!({"id": format!("{id}b"), "world": [0.0, r, z]}));
        }
        json!({"points": points, "curves": curves,
            "world_plane": {"x_dir": [1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0]}})
    };
    let own = sketch(5.0, vec![arc("a9", 3.0, Value::Null)]);
    let drawn = written_curves(&own, &["a9".to_owned()]).unwrap().remove(0);
    let find = |sketches: &[Value]| {
        let sketches: Vec<(u64, &Value)> = (1..).zip(sketches).collect();
        traced(&own, &drawn, &sketches)
    };
    let free = |id: &str, r: f64| arc(id, r, Value::Null);
    let source = sketch(0.0, vec![free("a1", 2.0), free("a2", 3.0)]);
    let copy = sketch(1.0, vec![arc("a1", 3.0, json!("j1"))]);
    assert_eq!(find(&[source.clone()]), Ok((1, "a2".to_owned())));
    // Another projection of the same curve is not its source.
    assert_eq!(
        find(&[copy.clone(), source.clone()]),
        Ok((2, "a2".to_owned()))
    );
    assert!(find(&[source.clone(), source])
        .unwrap_err()
        .contains("several"));
    assert!(find(&[sketch(0.0, vec![free("a1", 2.0)])])
        .unwrap_err()
        .contains("no curve"));
}
