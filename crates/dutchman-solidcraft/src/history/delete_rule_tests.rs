use serde_json::json;

use super::*;

/// A face on the plane through `corners`, facing `normal`, bounded by straight edges. An edge
/// is known by its two ends, so faces that share one name it alike.
fn flat(slot: u64, normal: V3, corners: &[V3]) -> Face {
    let ends = corners.iter().zip(corners.iter().cycle().skip(1));
    Face {
        slot,
        surface: Surface::Plane {
            origin: corners[0],
            normal,
        },
        edges: ends.map(|(a, b)| line(*a, *b)).collect(),
    }
}

fn line(start: V3, end: V3) -> Edge {
    let mut ends = [format!("{start:?}"), format!("{end:?}")];
    ends.sort();
    Edge {
        id: ends.join("/"),
        curve: Curve::Line { start, end },
    }
}

fn shape(faces: Vec<Face>) -> Shape {
    Shape { bodies: 1, faces }
}

/// A wall at x = 0 from y = `from` to `to`, 3 high, `lean` further out at its far end.
fn wall(slot: u64, from: f64, to: f64, lean: f64) -> Face {
    flat(
        slot,
        [-1.0, 0.0, 0.0],
        &[
            [0.0, from, 0.0],
            [lean, to, 0.0],
            [lean, to, 3.0],
            [0.0, from, 3.0],
        ],
    )
}

#[test]
fn two_pieces_of_one_wall_joined_change_nothing() {
    let pieces = shape(vec![wall(1, 0.0, 7.0, 0.0), wall(2, 7.0, 9.0, 0.0)]);
    let whole = shape(vec![wall(1, 0.0, 9.0, 0.0)]);
    assert!(unchanged(&pieces, &whole));
    assert!(unchanged(&whole, &pieces));
}

#[test]
fn a_sliver_leaning_less_than_the_tolerance_joins_its_neighbour() {
    let pieces = shape(vec![wall(1, 0.0, 7.0, 0.0), wall(2, 7.0, 7.1, 2e-6)]);
    let whole = shape(vec![wall(1, 0.0, 7.1, 0.0)]);
    assert!(unchanged(&pieces, &whole));
}

#[test]
fn a_wall_that_grew_or_moved_is_a_change() {
    let before = shape(vec![wall(1, 0.0, 7.0, 0.0)]);
    assert!(!unchanged(&before, &shape(vec![wall(1, 0.0, 7.01, 0.0)])));
    assert!(!unchanged(&before, &shape(vec![wall(1, 0.0, 6.99, 0.0)])));
    assert!(!unchanged(&before, &shape(vec![wall(1, 0.0, 7.0, 0.01)])));
    let other_side = flat(
        1,
        [1.0, 0.0, 0.0],
        &[
            [0.0, 0.0, 0.0],
            [0.0, 7.0, 0.0],
            [0.0, 7.0, 3.0],
            [0.0, 0.0, 3.0],
        ],
    );
    assert!(!unchanged(&before, &shape(vec![other_side])));
}

#[test]
fn nothing_is_judged_without_a_recorded_side() {
    let some = shape(vec![wall(1, 0.0, 7.0, 0.0)]);
    assert!(!unchanged(&some, &Shape::default()));
    assert!(!unchanged(&Shape::default(), &some));
    let two = Shape {
        bodies: 2,
        faces: some.faces.clone(),
    };
    assert!(!unchanged(&some, &two));
}

/// A notch 2 wide in x, open to z, with its end at x = 0 facing into it, a floor and one side:
/// the faces of the notch and one that survives.
fn notch(end_normal: V3, to: f64) -> Shape {
    let (y, z) = ([0.0, 4.0], [0.0, 5.0]);
    shape(vec![
        flat(
            1,
            end_normal,
            &[
                [0.0, y[0], z[0]],
                [0.0, y[1], z[0]],
                [0.0, y[1], z[1]],
                [0.0, y[0], z[1]],
            ],
        ),
        // The floor is round, about an axis square to the end.
        Face {
            surface: Surface::Cylinder {
                origin: [0.0, 2.0, 9.0],
                axis: [1.0, 0.0, 0.0],
                radius: 85.0_f64.sqrt(),
                inward: true,
            },
            ..flat(
                2,
                [0.0, 0.0, 1.0],
                &[
                    [0.0, y[0], z[0]],
                    [0.0, y[1], z[0]],
                    [to, y[1], z[0]],
                    [to, y[0], z[0]],
                ],
            )
        },
        flat(
            3,
            [0.0, -1.0, 0.0],
            &[
                [0.0, y[1], z[0]],
                [0.0, y[1], z[1]],
                [to, y[1], z[1]],
                [to, y[1], z[0]],
            ],
        ),
        flat(
            4,
            [0.0, 0.0, 1.0],
            &[
                [-9.0, 0.0, 5.0],
                [0.0, 0.0, 5.0],
                [0.0, 4.0, 5.0],
                [-9.0, 4.0, 5.0],
            ],
        ),
    ])
}

fn without(shape: &Shape, slots: &[u64]) -> Shape {
    let mut left = shape.clone();
    left.faces.retain(|face| !slots.contains(&face.slot));
    left
}

#[test]
fn a_notch_that_vanishes_is_filled_from_its_end() {
    let before = notch([1.0, 0.0, 0.0], 2.0);
    let after = without(&before, &[1, 2, 3]);
    let found = vec![EndExtrude {
        face: 1,
        distance: 2.0,
        join: true,
    }];
    assert_eq!(end_extrudes(&before, &after, &[1]), found);
    // Whichever face of the notch the source names.
    assert_eq!(end_extrudes(&before, &after, &[2]), found);
}

#[test]
fn material_behind_the_end_is_cut_away() {
    let before = notch([1.0, 0.0, 0.0], -2.0);
    let after = without(&before, &[1, 2, 3]);
    assert_eq!(
        end_extrudes(&before, &after, &[1]),
        vec![EndExtrude {
            face: 1,
            distance: 2.0,
            join: false
        }]
    );
}

#[test]
fn no_extrude_without_a_prism_the_step_does_not_name() {
    let before = notch([1.0, 0.0, 0.0], 2.0);
    let after = without(&before, &[1, 2, 3]);
    // Every vanished face is named: an ordinary Delete Face.
    assert!(end_extrudes(&before, &after, &[1, 2, 3]).is_empty());
    // A named face that stays.
    assert!(end_extrudes(&before, &after, &[4]).is_empty());
    // A face of its own came out of the step.
    let mut made = after.clone();
    made.faces.push(wall(9, 0.0, 1.0, 0.0));
    assert!(end_extrudes(&before, &made, &[1]).is_empty());
    // Walls of different depths.
    let mut uneven = before.clone();
    uneven.faces[2] = flat(
        3,
        [0.0, -1.0, 0.0],
        &[
            [0.0, 4.0, 0.0],
            [0.0, 4.0, 5.0],
            [3.0, 4.0, 5.0],
            [3.0, 4.0, 0.0],
        ],
    );
    assert!(end_extrudes(&uneven, &after, &[1]).is_empty());
}

#[test]
fn a_run_is_retried_swapped_then_grouped() {
    assert!(retries(1, 2).is_empty());
    assert_eq!(
        retries(0, 2),
        vec![vec![vec![1], vec![0]], vec![vec![0, 1]]]
    );
    assert_eq!(
        retries(1, 5),
        vec![
            vec![vec![2], vec![1]],
            vec![vec![1, 2]],
            vec![vec![1, 2, 3]]
        ]
    );
    assert_eq!(group_name(&["Heal 1", "Heal 2"]), "Heal 1 + Heal 2");
}

#[test]
fn the_end_face_is_sketched_on_its_plane() {
    let face = wall(1, 0.0, 7.0, 0.0);
    let ((origin, x, y), entities) = outline_sketch(&face).unwrap();
    assert_eq!(origin, [0.0; 3]);
    assert_eq!((cross(x, y), entities.len()), ([-1.0, 0.0, 0.0], 4));
    let mut odd = face;
    odd.edges[0].curve = Curve::Other("spline".to_owned());
    assert_eq!(outline_sketch(&odd), None);
}

/// A recorded body of one face: a quarter disc on a reversed plane.
fn recorded(minor_radius: f64) -> serde_json::Value {
    let point = |x: f64, y: f64| json!({"x": x, "y": y, "z": 0.0});
    let z = json!({"x": 0.0, "y": 0.0, "z": 1.0});
    let x = json!({"x": 1.0, "y": 0.0, "z": 0.0});
    json!({"topology": {
        "faces": [
            {"id": "b:entity#7", "sense": "reversed", "surface": "s",
             "loops": {"kind": "unspecified", "loops": ["l"]}},
            {"id": "b:entity#8", "sense": "forward", "surface": "t",
             "loops": {"kind": "unspecified", "loops": []}}
        ],
        "loops": [{"id": "l", "boundary": {"coedges": ["a", "b"]}}],
        "coedges": [{"id": "a", "edge": "arc"}, {"id": "b", "edge": "straight"}],
        "edges": [
            {"id": "arc", "carrier": {"curve": "c", "param_range": [0.0, 1.5]},
             "ends": {"start": "v", "end": "w"}},
            {"id": "straight", "carrier": {"curve": "d", "param_range": [0.0, 1.0]},
             "ends": {"start": "w", "end": "v"}}
        ],
        "curves": [
            {"id": "c", "geometry": {"kind": "solved", "value": {
                "kind": "circle", "center": point(0.0, 0.0), "axis": z, "ref_direction": x,
                "radius": 2.0}}},
            {"id": "d", "geometry": {"kind": "solved", "value": {"kind": "line"}}}
        ],
        "surfaces": [
            {"id": "s", "geometry": {"kind": "solved", "value": {
                "kind": "plane", "origin": point(0.0, 0.0), "normal": z}}},
            {"id": "t", "geometry": {"kind": "solved", "value": {
                "kind": "torus", "center": point(0.0, 0.0), "axis": z,
                "major_radius": 5.0, "minor_radius": minor_radius}}}
        ],
        "vertices": [{"id": "v", "point": "p"}, {"id": "w", "point": "q"}],
        "points": [
            {"id": "p", "position": point(2.0, 0.0)},
            {"id": "q", "position": point(0.0, 2.0)}
        ]
    }})
}

#[test]
fn a_recorded_body_is_read_with_its_faces_and_outlines() {
    let body = recorded(-1.0);
    let read = super::shape(&[&body]).unwrap();
    assert_eq!(read.bodies, 1);
    assert_eq!(read.faces[0].slot, 7);
    assert_eq!(
        read.faces[0].surface,
        Surface::Plane {
            origin: [0.0; 3],
            normal: [0.0, 0.0, -1.0]
        }
    );
    assert!(matches!(read.faces[0].edges[0].curve, Curve::Arc { .. }));
    assert_eq!(
        read.faces[0].edges[1].curve,
        Curve::Line {
            start: [0.0, 2.0, 0.0],
            end: [2.0, 0.0, 0.0]
        }
    );
    // A negative tube radius turns the torus inside out.
    assert!(matches!(
        read.faces[1].surface,
        Surface::Torus { minor, inward: true, .. } if minor == 1.0
    ));
}

#[test]
fn a_body_that_cannot_be_read_in_full_is_not_judged() {
    let mut body = recorded(1.0);
    body["topology"]["edges"] = json!([]);
    assert_eq!(super::shape(&[&body]), None);
}

#[test]
fn faces_are_gone_only_where_the_step_made_none() {
    let before = notch([1.0, 0.0, 0.0], 2.0);
    let after = without(&before, &[1, 2, 3]);
    assert_eq!(vanished(&before, &after), Some(vec![1, 2, 3]));
    assert_eq!(vanished(&before, &before), None);
    assert_eq!(vanished(&after, &before), None);
}

#[test]
fn a_spline_is_a_line_where_all_its_poles_are_on_it() {
    let ends = ([0.0; 3], [4.0, 0.0, 0.0]);
    let at = |x: f64, y: f64| json!({"x": x, "y": y, "z": 0.0});
    let plain = |middle| json!({"poles": {"points": [at(0.0, 0.0), middle, at(4.0, 0.0)]}});
    assert_eq!(straight(&plain(at(1.0, 0.0)), ends), Some(true));
    assert_eq!(straight(&plain(at(1.0, 0.5)), ends), Some(false));
    // Past its end it runs there and back.
    assert_eq!(straight(&plain(at(5.0, 0.0)), ends), Some(false));
    let weighted = |weight: f64| {
        let pole = |x: f64, weight: f64| json!({"point": at(x, 0.0), "weight": weight});
        json!({"poles": {"points": [pole(0.0, 1.0), pole(2.0, weight), pole(4.0, 1.0)]}})
    };
    assert_eq!(straight(&weighted(0.5), ends), Some(true));
    assert_eq!(straight(&weighted(-0.5), ends), Some(false));
}
