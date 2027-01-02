#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;

/// A line of the 3D sketch `s` from `from` to `to`, with the length from `from` as its
/// parameter.
fn line(id: &str, from: [f64; 3], to: [f64; 3]) -> Value {
    let along = sub(to, from);
    let length = dot(along, along).sqrt();
    json!({"id":id,"sketch":"s","construction":false,"roles":[],
        "definition":{"kind":"free","value":{"kind":"bounded","value":{
            "carrier":{"kind":"line","origin":xyz(from),
                "direction":xyz(along.map(|part| part / length))},
            "range":[0.0,length]}}}})
}

/// The square (0,0) to (10,10) on the XY plane, as four lines of one 3D sketch.
fn square() -> Value {
    json!({"spatial_sketches":[{"id":"s","owner":"f","profiles":[]}],
        "spatial_sketch_entities":[
            line("e0", [0.0,0.0,0.0], [10.0,0.0,0.0]),
            line("e1", [10.0,0.0,0.0], [10.0,10.0,0.0]),
            line("e2", [10.0,10.0,0.0], [0.0,10.0,0.0]),
            line("e3", [0.0,10.0,0.0], [0.0,0.0,0.0])]})
}

/// The profile of a selection of `picks`.
fn profile(design: &Value, picks: &[Value]) -> Option<Result<(String, Value), String>> {
    super::profile(
        design,
        &json!({"at":{"kind":"input"},"picks":{"kind":"named","value":picks}}),
    )
}

fn pick(id: &str, [start, end]: [f64; 2]) -> Value {
    json!({"target":{"kind":"spatial_sketch_entity","value":id},
        "domain":{"kind":"edge_interval","value":{"start":start,"end":end}}})
}

/// The four sides in loop order, each from its interval's start to its end, or back where
/// `turned` says so.
fn sides(turned: [bool; 4]) -> Vec<Value> {
    ["e0", "e1", "e2", "e3"]
        .iter()
        .zip(turned)
        .map(|(id, turned)| {
            if turned {
                pick(id, [10.0, 0.0])
            } else {
                pick(id, [0.0, 10.0])
            }
        })
        .collect()
}

#[test]
fn a_loop_of_line_pieces_is_one_planar_profile_with_a_piece_each() {
    let (sketch, row) = profile(&square(), &sides([false; 4])).unwrap().unwrap();
    assert_eq!(sketch, "s");
    assert_eq!(row["kind"], "spatial_sketch_pieces");
    let pieces = row["value"]["pieces"].as_array().unwrap();
    assert_eq!(pieces.len(), 4);
    assert_eq!(pieces[0]["entity"], "e0");
    assert_eq!(pieces[0]["geometry"]["start"], xyz([0.0, 0.0, 0.0]));
    assert_eq!(pieces[0]["geometry"]["end"], xyz([10.0, 0.0, 0.0]));
    assert!(pieces.iter().all(|piece| piece["reversed"] == false));
    // Three of the loop's points that are not on one line state the plane it lies in.
    assert_eq!(row["value"]["plane"]["normal"], xyz([0.0, 0.0, 1.0]));
    assert_eq!(row["value"]["plane"]["u_axis"], xyz([1.0, 0.0, 0.0]));
    // An interval named the other way round is the same piece: the loop's order turns it.
    let (_, same) = profile(&square(), &sides([false, true, false, true]))
        .unwrap()
        .unwrap();
    assert_eq!(same["value"]["pieces"], row["value"]["pieces"]);
}

#[test]
fn pieces_that_do_not_meet_or_close_are_refused() {
    let mut short = sides([false; 4]);
    short[1] = pick("e1", [0.0, 9.0]);
    assert!(profile(&square(), &short)
        .unwrap()
        .unwrap_err()
        .contains("do not join in the order"));
    // Three sides of the square close nowhere.
    let mut open = sides([false; 4]);
    open.pop();
    assert!(profile(&square(), &open)
        .unwrap()
        .unwrap_err()
        .contains("do not close"));
    // A piece past the end of its own curve is not that curve's piece.
    let mut past = sides([false; 4]);
    past[0] = pick("e0", [0.0, 11.0]);
    assert!(profile(&square(), &past)
        .unwrap()
        .unwrap_err()
        .contains("past the end of its curve"));
}

#[test]
fn pieces_out_of_one_plane_or_on_one_line_state_no_detour() {
    let mut lifted = square();
    lifted["spatial_sketch_entities"][2] = line("e2", [10.0, 10.0, 5.0], [0.0, 10.0, 5.0]);
    assert!(profile(&lifted, &sides([false; 4]))
        .unwrap()
        .unwrap_err()
        .contains("do not lie in one plane"));
    // Two lines on one line bound no region and state no plane.
    let flat = json!({"spatial_sketches":[{"id":"s","owner":"f","profiles":[]}],
        "spatial_sketch_entities":[
            line("e0", [0.0,0.0,0.0], [10.0,0.0,0.0]),
            line("e1", [10.0,0.0,0.0], [0.0,0.0,0.0])]});
    let there_and_back = vec![pick("e0", [0.0, 10.0]), pick("e1", [0.0, 10.0])];
    assert!(profile(&flat, &there_and_back)
        .unwrap()
        .unwrap_err()
        .contains("state no plane"));
}

/// A spline over an arched row of poles, closed by a line back along the same chord.
fn spline_and_line() -> Value {
    json!({"spatial_sketches":[{"id":"s","owner":"f","profiles":[]}],
        "spatial_sketch_entities":[
            {"id":"e","sketch":"s","construction":false,"roles":[],
                "definition":{"kind":"free","value":{"kind":"bounded","value":{
                    "carrier":{"kind":"nurbs","degree":3,
                        "knots":[0.0,0.0,0.0,0.0,1.0,1.0,1.0,1.0],
                        "poles":{"kind":"polynomial","points":[
                            xyz([0.0,0.0,0.0]), xyz([3.0,5.0,0.0]),
                            xyz([7.0,5.0,0.0]), xyz([10.0,0.0,0.0])]}}}}}},
            line("e1", [10.0,0.0,0.0], [0.0,0.0,0.0])]})
}

#[test]
fn a_whole_spline_is_a_piece_and_a_part_of_one_is_not() {
    let design = spline_and_line();
    let whole = [pick("e", [0.0, 1.0]), pick("e1", [0.0, 10.0])];
    let (_, row) = profile(&design, &whole).unwrap().unwrap();
    assert_eq!(row["value"]["pieces"][0]["geometry"]["kind"], "nurbs");
    assert_eq!(row["value"]["pieces"][1]["geometry"]["kind"], "line");
    assert_eq!(row["value"]["plane"]["normal"], xyz([0.0, 0.0, -1.0]));
    assert!(
        profile(&design, &[pick("e", [0.5, 1.0]), pick("e1", [0.0, 10.0])])
            .unwrap()
            .unwrap_err()
            .contains("part of a spline")
    );
}

#[test]
fn an_arc_piece_is_the_part_of_its_curve_the_pick_names() {
    let arc = json!({"kind":"arc","center":xyz([0.0,0.0,0.0]),"normal":xyz([0.0,0.0,1.0]),
        "reference_direction":xyz([1.0,0.0,0.0]),"radius":5.0,
        "start_angle":0.0,"end_angle":std::f64::consts::FRAC_PI_2});
    let half = piece(&arc, [0.0, std::f64::consts::FRAC_PI_4]).unwrap();
    assert_eq!(half.geometry["kind"], "arc");
    assert_eq!(half.geometry["end_angle"], std::f64::consts::FRAC_PI_4);
    assert!((half.ends.0[0] - 5.0).abs() < 1e-9);
    assert!((half.ends.1[0] - 5.0 / 2.0_f64.sqrt()).abs() < 1e-9);
    // The whole arc, and the whole circle it is a part of, are pieces too.
    let whole = piece(&arc, [0.0, std::f64::consts::FRAC_PI_2]).unwrap();
    assert!(whole.ends.1[0].abs() < 1e-9);
    let circle = json!({"kind":"circle","center":xyz([0.0,0.0,0.0]),
        "normal":xyz([0.0,0.0,1.0]),"reference_direction":xyz([1.0,0.0,0.0]),"radius":5.0});
    let round = piece(&circle, [0.0, std::f64::consts::TAU]).unwrap();
    assert_eq!(round.geometry["kind"], "circle");
    // A piece that leaves its arc is not that arc's piece.
    assert!(piece(&arc, [0.0, 2.0])
        .unwrap_err()
        .contains("past the end"));
}
