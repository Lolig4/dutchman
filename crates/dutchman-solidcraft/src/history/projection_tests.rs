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
}

fn solidcraft(
    fault: Fault,
) -> impl FnMut(&History, &[u64], &[Value]) -> Result<Vec<Value>, String> {
    move |history, _, script| {
        let linked = history.features[0].pointer("/sketch/links").is_some();
        let fixed = history.features[0]["sketch"]["curves"][0]["fixed"] == true;
        let points: Vec<Value> = CORNERS
            .iter()
            .enumerate()
            .map(|(i, at)| json!({"id": format!("p{}", i + 1), "world": at}))
            .collect();
        let line = |i: usize, link: Option<&str>| {
            json!({"id": format!("l{}", i + 1), "type": "line", "link": link,
                "start": format!("p{}", i + 1), "end": format!("p{}", (i + 1) % 4 + 1)})
        };
        let projecting = script.iter().any(|c| c["command"] == "sketch.project");
        let names: Vec<String> = (0..4)
            .map(|i| {
                if i == 2 && fault == Fault::Unnamed {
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
                    json!({"status": "solved", "dof": if linked || fixed { 0 } else { 2 }, "constraints": [],
                        "points": points, "curves": curves, "links": links})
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
                    {"name": "F1:top", "point": [0.5, 1.5, 0.0]},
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
fn reference_curves_stay_free_where_fixing_them_changes_a_step() {
    let mut history = history();
    let drawn = history.features.clone();
    let kept = link(&mut history, &mut solidcraft(Fault::Held));
    assert_eq!(kept.len(), 1);
    assert_eq!(history.features, drawn);
}

#[test]
fn only_projected_sketch_records_are_linked() {
    let row = |projected, kind, name| {
        json!({"projected": projected, "kind": kind, "result_refs": [name, null]})
    };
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
