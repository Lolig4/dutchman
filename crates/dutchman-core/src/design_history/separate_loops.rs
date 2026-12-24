//! What several separate closed loops in one stated boundary mean, proved from their exact
//! curves. Nothing here is sampled, and the order of the loops, their names, and their sizes
//! never decide anything: a boundary that is not proved is refused by name.
use super::{cross, dot, intersections, near, one_circle, sub, Curve, Ellipse, Loops, EPS, P};
use serde_json::{json, Value};
use std::f64::consts::{PI, TAU};

/// Farther out than this, rounding is no longer far below the sketch tolerance.
const LIMIT: f64 = 1e6;
/// Curve comparisons in one boundary. Pairs whose bounds are apart cost nothing.
const MAX_COMPARISONS: usize = 1 << 20;

const ITSELF: &str = "one of them touches or crosses itself";
const TOUCHING: &str = "two of them touch or cross";
const UNPROVED: &str = "whether one lies inside another is not proved for these curves";
const TOO_MANY: &str = "they have too many curves to compare";
const DEEP: &str = "they are nested more than one deep";
const MIXED: &str = "one lies inside another, but no single loop surrounds all the others";

/// Follow every use into its loop, as use positions and whether each runs backwards. `None`
/// unless every end meets exactly one other end and the stated directions of a loop agree.
fn chains(uses: &[(Value, P, P)]) -> Option<Vec<Vec<(usize, bool)>>> {
    // Two ends for each use, its start and then its end. The ends of a closed curve meet
    // each other.
    let ends: Vec<P> = uses.iter().flat_map(|(_, a, b)| [*a, *b]).collect();
    if ends.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return None;
    }
    let partners = ends
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut met = ends
                .iter()
                .enumerate()
                .filter(|(j, q)| *j != i && near(**q, *p))
                .map(|(j, _)| j);
            let partner = met.next()?;
            met.next().is_none().then_some(partner)
        })
        .collect::<Option<Vec<usize>>>()?;
    let mut seen = vec![false; uses.len()];
    let mut out = Vec::new();
    for first in 0..uses.len() {
        if seen.get(first) == Some(&true) {
            continue;
        }
        let mut steps = Vec::new();
        let (mut at, mut back) = (first, false);
        loop {
            let visited = seen.get_mut(at)?;
            if *visited {
                return None;
            }
            *visited = true;
            steps.push((at, back));
            let entry = *partners.get(2 * at + usize::from(!back))?;
            (at, back) = (entry / 2, entry % 2 == 1);
            if at == first {
                break;
            }
        }
        let mut stated = steps.iter().filter_map(|(i, back)| {
            let (row, _, _) = uses.get(*i)?;
            row.get("reversed").map(|_| *back)
        });
        if let Some(way) = stated.next() {
            if stated.any(|other| other != way) {
                return None;
            }
        }
        out.push(steps);
    }
    Some(out)
}

/// One curve of a loop: the used part of its carrier, and whether the loop runs it backwards.
struct Piece {
    row: Value,
    curve: Curve,
    back: bool,
    low: P,
    high: P,
}
impl Piece {
    fn new(row: &Value, curve: Curve, walked_back: bool) -> Self {
        let (low, high) = match curve {
            Curve::Line(a, b) => ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1))),
            Curve::Round(c, r, ..)
            | Curve::Oval(Ellipse {
                center: c,
                radii: (r, _),
                ..
            }) => ((c.0 - r, c.1 - r), (c.0 + r, c.1 + r)),
        };
        // The ends of a use stated as reversed are already swapped.
        let stated = row.get("reversed").and_then(Value::as_bool) == Some(true);
        Self {
            row: row.clone(),
            curve,
            back: stated != walked_back,
            low,
            high,
        }
    }
    fn ends(&self) -> (P, P) {
        let (a, b) = self.curve.bounds();
        if self.back {
            (self.curve.at(b), self.curve.at(a))
        } else {
            (self.curve.at(a), self.curve.at(b))
        }
    }
    fn measurable(&self) -> bool {
        [self.low.0, self.low.1, self.high.0, self.high.1]
            .iter()
            .all(|v| v.abs() <= LIMIT)
    }
    fn clear_of(&self, other: &Self) -> bool {
        self.low.0 > other.high.0 + EPS
            || other.low.0 > self.high.0 + EPS
            || self.low.1 > other.high.1 + EPS
            || other.low.1 > self.high.1 + EPS
    }
    /// The signed angle this piece turns through as seen from `p`, which is not on it.
    fn turn(&self, p: P) -> f64 {
        let seen = |a: P, b: P| {
            let (a, b) = (sub(a, p), sub(b, p));
            cross(a, b).atan2(dot(a, b))
        };
        let inside = match self.curve {
            Curve::Line(a, b) => {
                let angle = seen(a, b);
                return if self.back { -angle } else { angle };
            }
            Curve::Round(c, r, ..) => {
                let d = sub(p, c);
                d.0.hypot(d.1) < r
            }
            Curve::Oval(e) => {
                let d = e.local(p);
                d.0.hypot(d.1) < 1.
            }
        };
        // From outside its carrier an arc turns as its chord does. From inside, a forward
        // arc always turns forward, so a chord seen backwards is a full turn short.
        let (a, b) = self.curve.bounds();
        let middle = (a + b) / 2.;
        let angle: f64 = [(a, middle), (middle, b)]
            .into_iter()
            .map(|(from, to)| {
                let angle = seen(self.curve.at(from), self.curve.at(to));
                if inside && angle < 0. {
                    angle + TAU
                } else {
                    angle
                }
            })
            .sum();
        if self.back {
            -angle
        } else {
            angle
        }
    }
    /// Twice the exact signed area between this piece and `origin`.
    fn sweep(&self, origin: P) -> f64 {
        let (start, end) = self.ends();
        let chord = cross(sub(start, origin), sub(end, origin));
        let (a, b) = self.curve.bounds();
        let bulge = match self.curve {
            Curve::Line(..) => 0.,
            Curve::Round(_, r, ..) => r * r * ((b - a) - (b - a).sin()),
            Curve::Oval(e) => e.radii.0 * e.radii.1 * ((b - a) - (b - a).sin()),
        };
        chord + if self.back { -bulge } else { bulge }
    }
}

/// Two curves in coordinates where both are lines or circles, the sketch tolerance there, and
/// the ellipse whose coordinates these are. A distance there times the minor radius never
/// exceeds the real distance, so curves farther apart than the tolerance there really are.
fn chart(a: Curve, b: Curve) -> Option<(Curve, Curve, f64, Option<Ellipse>)> {
    let e = match (a, b) {
        (Curve::Oval(e), Curve::Oval(f)) if e.axis == f.axis && e.radii == f.radii => e,
        (Curve::Oval(e), Curve::Line(..)) | (Curve::Line(..), Curve::Oval(e)) => e,
        (Curve::Oval(_), _) | (_, Curve::Oval(_)) => return None,
        _ => return Some((a, b, EPS, None)),
    };
    let local = |curve: Curve| match curve {
        Curve::Line(p, q) => Curve::Line(e.local(p), e.local(q)),
        Curve::Oval(f) => Curve::Round(e.local(f.center), 1., f.start, f.end, false),
        round => round,
    };
    Some((local(a), local(b), EPS / e.radii.1, Some(e)))
}

fn holds(curve: Curve, p: P) -> bool {
    curve.parameter(p).is_some_and(|t| near(curve.at(t), p))
}

/// Where two lines or arcs cross. Ends that only touch, and arcs of one circle, are left to
/// the distance between the curves. `None` when the crossing is not computable.
fn crossings(a: Curve, b: Curve) -> Option<Vec<P>> {
    match (a, b) {
        (Curve::Line(p, q), Curve::Line(r, s)) => {
            let (d, e) = (sub(q, p), sub(s, r));
            let (from, to) = (cross(d, sub(r, p)), cross(d, sub(s, p)));
            let (start, end) = (cross(e, sub(p, r)), cross(e, sub(q, r)));
            let opposite = |x: f64, y: f64| (x < 0. && y > 0.) || (x > 0. && y < 0.);
            Some(if opposite(from, to) && opposite(start, end) {
                vec![a.at(start / (start - end))]
            } else {
                vec![]
            })
        }
        (Curve::Round(c, r, ..), Curve::Round(d, s, ..)) if one_circle(c, r, d, s) => Some(vec![]),
        _ => Some(
            intersections(a, b)
                .ok()?
                .into_iter()
                .filter(|p| holds(a, *p) && holds(b, *p))
                .collect(),
        ),
    }
}

/// The distance from a point to a line or arc.
fn distance(p: P, curve: Curve) -> f64 {
    let to = |q: P| {
        let d = sub(p, q);
        d.0.hypot(d.1)
    };
    let (a, b) = curve.bounds();
    match curve {
        Curve::Line(q, r) => {
            let d = sub(r, q);
            let length = dot(d, d);
            if length > 0. {
                to(curve.at((dot(sub(p, q), d) / length).clamp(0., 1.)))
            } else {
                to(q)
            }
        }
        Curve::Round(c, r, ..) => {
            let d = sub(p, c);
            if (d.1.atan2(d.0) - a).rem_euclid(TAU) <= b - a {
                (d.0.hypot(d.1) - r).abs()
            } else {
                to(curve.at(a)).min(to(curve.at(b)))
            }
        }
        // `chart` leaves no ellipse; a distance of zero proves nothing apart.
        Curve::Oval(_) => 0.,
    }
}

/// The distance between two lines or arcs that do not cross. It is reached at an end of one of
/// them or on a line at right angles to both.
fn gap(a: Curve, b: Curve) -> f64 {
    let mut least = f64::INFINITY;
    for (one, other) in [(a, b), (b, a)] {
        let (start, end) = one.bounds();
        let mut points = vec![one.at(start), one.at(end)];
        if let Curve::Round(c, r, ..) = one {
            let normal = match other {
                Curve::Line(p, q) => {
                    let d = sub(q, p);
                    (-d.1, d.0)
                }
                Curve::Round(d, ..) => sub(d, c),
                Curve::Oval(_) => return 0.,
            };
            let length = normal.0.hypot(normal.1);
            if length > 0. {
                let step = (r * normal.0 / length, r * normal.1 / length);
                points.extend(
                    [(c.0 + step.0, c.1 + step.1), (c.0 - step.0, c.1 - step.1)]
                        .into_iter()
                        .filter(|p| holds(one, *p)),
                );
            }
        }
        for p in points {
            least = least.min(distance(p, other));
        }
    }
    least
}

/// Whether two pieces stay farther apart than the sketch tolerance. `None` when not proved.
fn apart(a: Curve, b: Curve) -> Option<bool> {
    let Some((a, b, tolerance, _)) = chart(a, b) else {
        // Only a proof that the whole carriers never meet is available for these.
        return intersections(a, b).ok()?.is_empty().then_some(true);
    };
    Some(crossings(a, b)?.is_empty() && gap(a, b) > tolerance)
}

/// Whether two pieces that follow each other meet only at the ends they share.
fn meet_only_at(a: Curve, b: Curve, shared: &[P]) -> Option<bool> {
    if a.shares_stretch(b) {
        return Some(false);
    }
    let (a, b, tolerance, ellipse) = chart(a, b)?;
    let shared: Vec<P> = shared
        .iter()
        .map(|p| ellipse.map_or(*p, |e| e.local(*p)))
        .collect();
    let bend = |curve: Curve| match curve {
        Curve::Round(_, r, ..) => 1. / r,
        _ => 0.,
    };
    let bend = bend(a) + bend(b);
    // A line tangent to an arc crosses it twice within the tolerance. The second crossing is
    // the same contact when the curves cannot part by more than that in between.
    let same = |p: P| {
        shared.iter().any(|v| {
            let d = sub(p, *v);
            let chord = dot(d, d);
            chord <= 16. * tolerance * tolerance || chord * bend <= 32. * tolerance
        })
    };
    if !crossings(a, b)?.into_iter().all(same) {
        return Some(false);
    }
    Some([(a, b), (b, a)].into_iter().all(|(one, other)| {
        let (start, end) = one.bounds();
        [one.at(start), one.at(end)].into_iter().all(|p| {
            shared.iter().any(|v| {
                let d = sub(p, *v);
                dot(d, d) <= 16. * tolerance * tolerance
            }) || distance(p, other) > tolerance
        })
    }))
}

/// Prove that no two curves of the loops meet, except where one loop runs from one to the next.
fn prove_separate(rings: &[Vec<Piece>]) -> Result<(), &'static str> {
    let pieces: Vec<(usize, usize, &Piece)> = rings
        .iter()
        .enumerate()
        .flat_map(|(i, ring)| ring.iter().enumerate().map(move |(j, piece)| (i, j, piece)))
        .collect();
    if pieces.iter().any(|(_, _, piece)| !piece.measurable()) {
        return Err(UNPROVED);
    }
    let mut compared = 0usize;
    for (n, (ring, i, a)) in pieces.iter().enumerate() {
        for (other, j, b) in pieces.iter().skip(n + 1) {
            let mut shared = Vec::new();
            if ring == other {
                if *j == i + 1 {
                    shared.push(b.ends().0);
                }
                if *i == 0 && rings.get(*ring).map(Vec::len) == Some(j + 1) {
                    shared.push(a.ends().0);
                }
            }
            if shared.is_empty() && a.clear_of(b) {
                continue;
            }
            compared += 1;
            if compared > MAX_COMPARISONS {
                return Err(TOO_MANY);
            }
            let proved = if shared.is_empty() {
                apart(a.curve, b.curve)
            } else {
                meet_only_at(a.curve, b.curve, &shared)
            };
            match proved {
                Some(true) => {}
                Some(false) if ring == other => return Err(ITSELF),
                Some(false) => return Err(TOUCHING),
                None => return Err(UNPROVED),
            }
        }
    }
    Ok(())
}

/// Whether `p`, which is not on the loop, is inside it: how often the loop turns around it.
fn surrounds(ring: &[Piece], p: P) -> Option<bool> {
    let turns = ring.iter().map(|piece| piece.turn(p)).sum::<f64>() / TAU;
    let whole = turns.round();
    ((turns - whole).abs() <= 1e-3 && whole.abs() <= 1.).then_some(whole != 0.)
}

/// How many of the other loops each loop lies in. No loops meet, so one point settles a pair.
fn depths(rings: &[Vec<Piece>]) -> Result<Vec<usize>, &'static str> {
    let bounds: Vec<(P, P)> = rings
        .iter()
        .map(|ring| {
            ring.iter().fold(
                (
                    (f64::INFINITY, f64::INFINITY),
                    (f64::NEG_INFINITY, f64::NEG_INFINITY),
                ),
                |(low, high), piece| {
                    (
                        (low.0.min(piece.low.0), low.1.min(piece.low.1)),
                        (high.0.max(piece.high.0), high.1.max(piece.high.1)),
                    )
                },
            )
        })
        .collect();
    let mut compared = 0usize;
    rings
        .iter()
        .enumerate()
        .map(|(i, ring)| {
            let p = ring.first().ok_or(UNPROVED)?.ends().0;
            let mut depth = 0;
            for (j, (other, (low, high))) in rings.iter().zip(&bounds).enumerate() {
                if i == j || p.0 < low.0 || p.0 > high.0 || p.1 < low.1 || p.1 > high.1 {
                    continue;
                }
                compared = compared.saturating_add(other.len());
                if compared > MAX_COMPARISONS {
                    return Err(TOO_MANY);
                }
                depth += usize::from(surrounds(other, p).ok_or(UNPROVED)?);
            }
            Ok(depth)
        })
        .collect()
}

/// The loop's rows, counterclockwise around a region and clockwise around a hole. The sign of
/// the exact enclosed area gives only the direction the loop runs in now.
fn directed(ring: &[Piece], hole: bool) -> Result<Value, &'static str> {
    let origin = ring.first().ok_or(UNPROVED)?.ends().0;
    let twice: f64 = ring.iter().map(|piece| piece.sweep(origin)).sum();
    let reach = ring.iter().fold(0_f64, |reach, piece| {
        reach
            .max(piece.high.0 - piece.low.0)
            .max(piece.high.1 - piece.low.1)
    });
    // Ends that meet only within the tolerance leave this much of the area open.
    let open = 4. * EPS * reach * ring.len() as f64;
    if twice.is_nan() || twice.abs() <= open {
        return Err(UNPROVED);
    }
    let flip = (twice > 0.) == hole;
    let mut rows: Vec<Value> = ring
        .iter()
        .map(|piece| {
            let mut row = piece.row.clone();
            if let Some(fields) = row.as_object_mut() {
                fields.insert("reversed".into(), json!(piece.back != flip));
            }
            row
        })
        .collect();
    if flip {
        rows.reverse();
    }
    Ok(json!(rows))
}

fn meaning(rings: &[Vec<Piece>]) -> Result<Loops, &'static str> {
    prove_separate(rings)?;
    let depths = depths(rings)?;
    if depths.iter().any(|depth| *depth > 1) {
        return Err(DEEP);
    }
    let outlines = depths.iter().filter(|depth| **depth == 0).count();
    let mut outer = Vec::new();
    let mut holes = Vec::new();
    for (ring, depth) in rings.iter().zip(&depths) {
        if *depth == 0 {
            outer.push(directed(ring, false)?);
        } else {
            holes.push(directed(ring, true)?);
        }
    }
    if holes.is_empty() {
        return Ok(Loops::Several(outer));
    }
    match (outlines, outer.pop()) {
        (1, Some(outer)) => Ok(Loops::Holed { outer, holes }),
        _ => Err(MIXED),
    }
}

/// Read a boundary whose uses form several closed loops. `None` when they do not, so the
/// caller's own refusal stands. `spans` holds the used part of the carrier of each use.
pub(super) fn read(
    uses: &[(Value, P, P)],
    spans: &[(Curve, Curve)],
) -> Option<Result<Loops, String>> {
    let chains = chains(uses).filter(|chains| chains.len() > 1)?;
    let count = chains.len();
    let rings = chains
        .into_iter()
        .map(|steps| {
            let alone = steps.len() == 1;
            steps
                .into_iter()
                .map(|(i, back)| {
                    let ((row, _, _), (_, curve)) = (uses.get(i)?, spans.get(i)?);
                    let (a, b) = curve.bounds();
                    // One curve closes a loop only by a full turn, not by having no length.
                    if alone && (matches!(curve, Curve::Line(..)) || b - a <= PI) {
                        return None;
                    }
                    Some(Piece::new(row, *curve, back))
                })
                .collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?;
    Some(meaning(&rings).map_err(|why| {
        format!(
            "its boundary is {count} separate closed loops, and {why}; this is not supported yet"
        )
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::super::{loops, ring, whole_loops};
    use super::*;
    use std::collections::BTreeMap;

    type Curves = BTreeMap<String, Value>;

    fn line(a: P, b: P) -> Value {
        json!({"kind":"line","start":{"u":a.0,"v":a.1},"end":{"u":b.0,"v":b.1}})
    }
    fn circle(center: P, radius: f64) -> Value {
        json!({"kind":"circle","center":{"u":center.0,"v":center.1},"radius":radius})
    }
    fn arc(center: P, radius: f64, start: f64, end: f64) -> Value {
        json!({"kind":"arc","center":{"u":center.0,"v":center.1},"radius":radius,
            "start_angle":start.to_radians(),"end_angle":end.to_radians()})
    }
    fn rectangle(name: &str, low: P, high: P) -> Vec<(String, Value)> {
        let corners = [low, (high.0, low.1), high, (low.0, high.1)];
        (0..4)
            .map(|i| (format!("{name}{i}"), line(corners[i], corners[(i + 1) % 4])))
            .collect()
    }
    /// A slot of two lines and two half circles, with one line drawn against the others.
    fn slot(name: &str, center: P) -> Vec<(String, Value)> {
        let (x, y) = center;
        vec![
            (format!("{name}0"), line((x + 2., y - 1.), (x - 2., y - 1.))),
            (format!("{name}1"), arc((x + 2., y), 1., -90., 90.)),
            (format!("{name}2"), line((x + 2., y + 1.), (x - 2., y + 1.))),
            (format!("{name}3"), arc((x - 2., y), 1., 90., 270.)),
        ]
    }
    fn select(curves: Vec<(String, Value)>) -> (Value, Curves) {
        let boundary = json!(curves
            .iter()
            .map(|(id, _)| json!({"entity":id}))
            .collect::<Vec<_>>());
        (boundary, curves.into_iter().collect())
    }
    fn read_all(curves: Vec<(String, Value)>) -> Result<Loops, String> {
        let (boundary, curves) = select(curves);
        whole_loops(&boundary, &curves, false)
    }
    fn refused(curves: Vec<(String, Value)>, why: &str) {
        let error = read_all(curves).unwrap_err();
        assert!(error.contains(why), "{error}");
        assert!(error.contains("not supported yet"), "{error}");
    }
    /// Twice the area the resolved rows enclose, positive counterclockwise.
    fn area(rows: &Value, curves: &Curves) -> f64 {
        let pieces: Vec<_> = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let curve = Curve::read(&curves[row["entity"].as_str().unwrap()]).unwrap();
                let (a, b) = curve.bounds();
                Piece::new(row, curve.span(a, b), false)
            })
            .collect();
        for (i, piece) in pieces.iter().enumerate() {
            let next = pieces[(i + 1) % pieces.len()].ends().0;
            assert!(near(piece.ends().1, next), "the rows do not follow on");
        }
        pieces.iter().map(|piece| piece.sweep((0., 0.))).sum()
    }

    #[test]
    fn a_circle_inside_a_rectangle_is_its_hole_in_either_order() {
        for hole_first in [false, true] {
            let mut all = rectangle("side", (0., 0.), (10., 8.));
            let hole = ("hole".to_owned(), circle((5., 4.), 2.));
            all.insert(if hole_first { 0 } else { 4 }, hole);
            let (boundary, curves) = select(all);
            let Loops::Holed { outer, holes } = whole_loops(&boundary, &curves, false).unwrap()
            else {
                panic!("one region with a hole")
            };
            assert!((area(&outer, &curves) - 160.).abs() < 1e-9);
            assert_eq!(holes, [json!([{"entity":"hole","reversed":true}])]);
            // A caller that needs one loop still gets the existing refusal.
            assert!(ring(&boundary, &curves)
                .unwrap_err()
                .contains("separate closed loops=2"));
        }
    }

    #[test]
    fn holes_of_lines_and_arcs_run_against_the_outline() {
        let mut all = slot("left", (6., 5.));
        // Draw the outline clockwise: the direction comes from the geometry.
        let corners = [(0., 0.), (0., 10.), (24., 10.), (24., 0.)];
        all.extend((0..4).map(|i| (format!("side{i}"), line(corners[i], corners[(i + 1) % 4]))));
        all.extend(slot("right", (16., 5.)));
        let (boundary, curves) = select(all);
        let Loops::Holed { outer, holes } = whole_loops(&boundary, &curves, false).unwrap() else {
            panic!("one region with holes")
        };
        assert!((area(&outer, &curves) - 480.).abs() < 1e-9);
        assert_eq!(holes.len(), 2);
        for hole in &holes {
            assert_eq!(hole.as_array().unwrap().len(), 4);
            assert!((area(hole, &curves) + 2. * (8. + PI)).abs() < 1e-9);
            // Resolving a directed loop again changes nothing.
            let Loops::One(again) = whole_loops(hole, &curves, true).unwrap() else {
                panic!("one loop")
            };
            assert_eq!(again, *hole);
        }
    }

    #[test]
    fn disjoint_loops_are_several_regions() {
        let read = read_all(vec![
            ("a".into(), circle((0., 0.), 1.)),
            ("b".into(), circle((4., 0.), 1.)),
        ]);
        assert_eq!(
            read.unwrap(),
            Loops::Several(vec![
                json!([{"entity":"a","reversed":false}]),
                json!([{"entity":"b","reversed":false}])
            ])
        );
        // The bounds of these overlap, but neither loop reaches into the other.
        let mut hook = Vec::new();
        let corners = [(0., 0.), (9., 0.), (9., 9.), (6., 9.), (6., 3.), (0., 3.)];
        for i in 0..6 {
            hook.push((format!("h{i}"), line(corners[i], corners[(i + 1) % 6])));
        }
        hook.push(("beside".into(), circle((3., 6.), 2.)));
        assert!(matches!(read_all(hook).unwrap(), Loops::Several(all) if all.len() == 2));
    }

    #[test]
    fn a_hole_past_the_chord_of_an_arc_is_still_inside() {
        // A half disk: the hole lies between the arc and lines from its ends to the middle.
        let mut all = vec![
            ("arc".to_owned(), arc((0., 0.), 10., 0., 180.)),
            ("base".to_owned(), line((-10., 0.), (10., 0.))),
            ("hole".to_owned(), circle((6., 6.), 1.)),
        ];
        assert!(
            matches!(read_all(all.clone()).unwrap(), Loops::Holed { holes, .. } if holes.len() == 1)
        );
        all[2].1 = circle((8.5, 8.5), 1.);
        assert!(matches!(read_all(all).unwrap(), Loops::Several(_)));
    }

    #[test]
    fn fragments_keep_their_intervals_in_every_loop() {
        let mut all = rectangle("side", (0., 0.), (10., 10.));
        all.push(("hole".into(), circle((4., 5.), 1.)));
        all.push(("across".into(), line((8., -1.), (8., 11.))));
        let curves: Curves = all.into_iter().collect();
        let piece =
            |id: &str, k: u32, n: u32| json!({"entity":id,"fragment":{"index":k,"count":n}});
        let boundary = json!([
            piece("side0", 0, 2),
            piece("across", 1, 3),
            piece("side2", 1, 2),
            piece("side3", 0, 1),
            piece("hole", 0, 1)
        ]);
        let Loops::Holed { outer, holes } = loops(&boundary, &curves, false).unwrap() else {
            panic!("one region with a hole")
        };
        assert_eq!(outer.as_array().unwrap().len(), 4);
        assert!(outer
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["interval"].is_array() && row["reversed"].is_boolean()));
        assert_eq!(
            holes,
            [json!([{"entity":"hole","interval":[0.,TAU],"reversed":true}])]
        );
    }

    #[test]
    fn stated_directions_are_followed_and_a_contradiction_is_refused() {
        let mut boundary: Vec<Value> = (0..4)
            .map(|i| json!({"entity":format!("side{i}"),"reversed":false}))
            .collect();
        boundary.push(json!({"entity":"hole","reversed":false}));
        let mut all = rectangle("side", (0., 0.), (10., 8.));
        all.push(("hole".into(), circle((5., 4.), 2.)));
        let curves: Curves = all.into_iter().collect();
        let Loops::Holed { holes, .. } = loops(&json!(boundary), &curves, false).unwrap() else {
            panic!("one region with a hole")
        };
        assert_eq!(holes[0][0]["reversed"], true);
        boundary[1]["reversed"] = json!(true);
        assert!(loops(&json!(boundary), &curves, false)
            .unwrap_err()
            .contains("not uniquely closed"));
    }

    #[test]
    fn nesting_that_is_not_one_outline_with_holes_is_refused() {
        let disk = |name: &str, x: f64, r: f64| (name.to_owned(), circle((x, 0.), r));
        refused(
            vec![disk("a", 0., 3.), disk("b", 0., 1.), disk("c", 0., 2.)],
            "nested more than one deep",
        );
        refused(
            vec![disk("a", 0., 3.), disk("b", 0., 1.), disk("c", 9., 2.)],
            "no single loop surrounds all the others",
        );
    }

    #[test]
    fn loops_that_touch_or_cross_are_refused() {
        let disk = |name: &str, x: f64, r: f64| (name.to_owned(), circle((x, 0.), r));
        for other in [
            disk("b", 2., 1.),
            // Tangent from inside, crossing, and closer than the sketch tolerance.
            disk("b", -0.5, 0.5),
            disk("b", 1.5, 1.),
            disk("b", 2. + EPS / 2., 1.),
        ] {
            refused(vec![disk("a", 0., 1.), other], "touch or cross");
        }
        // A circle tangent to the middle of a side, and one through it.
        for y in [2., 1.] {
            let mut all = rectangle("side", (0., 0.), (10., 8.));
            all.push(("hole".into(), circle((5., y), 2.)));
            refused(all, "touch or cross");
        }
        // Two squares that share part of a side line, and two that share one corner. The
        // corner has four ends, so it is not a set of separate loops at all.
        let mut all = rectangle("a", (0., 0.), (4., 4.));
        all.extend(rectangle("b", (4., 1.), (8., 3.)));
        assert!(read_all(all).is_err());
        let mut all = rectangle("a", (0., 0.), (4., 4.));
        all.extend(rectangle("b", (4., 4.), (8., 8.)));
        assert!(read_all(all)
            .unwrap_err()
            .contains("junctions with more than two incident ends=1"));
    }

    #[test]
    fn a_loop_that_crosses_itself_is_refused() {
        let corners = [(0., 0.), (4., 4.), (4., 0.), (0., 4.)];
        let mut all: Vec<_> = (0..4)
            .map(|i| (format!("s{i}"), line(corners[i], corners[(i + 1) % 4])))
            .collect();
        all.push(("far".into(), circle((20., 0.), 1.)));
        refused(all, "crosses itself");
    }

    #[test]
    fn ellipses_nest_only_when_their_separation_is_proved() {
        let oval = json!({"kind":"ellipse","center":{"u":10.,"v":8.},"major_angle":0.5,
            "major_radius":4.,"minor_radius":2.});
        let mut all = rectangle("side", (0., 0.), (20., 16.));
        all.push(("oval".into(), oval.clone()));
        assert!(matches!(read_all(all).unwrap(), Loops::Holed { .. }));
        let mut narrow = rectangle("side", (0., 0.), (20., 9.));
        narrow.push(("oval".into(), oval.clone()));
        refused(narrow, "touch or cross");
        // The circle lies between the two radii, where only a sampled answer exists.
        refused(
            vec![
                ("oval".into(), oval),
                ("round".into(), circle((10., 8.), 3.)),
            ],
            "is not proved for these curves",
        );
    }

    #[test]
    fn hostile_sizes_are_refused_and_do_not_stop_the_reader() {
        for huge in [1e9, 1e200, f64::MAX] {
            assert!(read_all(vec![
                ("a".into(), circle((huge, 0.), 1.)),
                ("b".into(), circle((-huge, 0.), 1.)),
            ])
            .is_err());
        }
        // Many concentric circles stop at the comparison budget.
        let nested: Vec<_> = (0..1600)
            .map(|i| (format!("c{i}"), circle((0., 0.), 1. + f64::from(i))))
            .collect();
        refused(nested, "too many curves to compare");
    }
}
