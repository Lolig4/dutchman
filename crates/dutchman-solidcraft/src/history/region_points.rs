//! Points in the regions of a sketch that an outline covers.
//!
//! An outline need not follow whole curves of the sketch it was drawn on: a region can end where
//! a line crosses another one. SolidCraft divides a sketch at every crossing, so the outline is
//! then named by a point in each piece of the sketch that lies inside it.

use std::f64::consts::TAU;

use super::crossing::{meetings, Piece};
use super::sketch::P2;
use crate::memo::{Key, Memo};

/// How far (mm) an outline lies from the sketch curves it runs along.
const REACH: f64 = crate::tolerances::FACE_POSITION_MM;
/// The shortest stretch (mm) of a curve that bounds a region.
const SHORTEST: f64 = 10.0 * REACH;
/// The nearest (mm) a point comes to a curve.
const CLEAR: f64 = 2.5e-4;
/// Outlines and sketches with more curves than this are left alone.
const CURVES: usize = 1_000;
/// Selections of more points than this are left alone.
const POINTS: usize = 200;
/// Sketches that give more places to look from than this are left alone.
const SAMPLES: usize = 6_000;

fn far(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn length(piece: Piece) -> f64 {
    match piece {
        Piece::Line(a, b) => far(a, b),
        Piece::Arc(_, r, _, sweep) => r * sweep,
    }
}

/// The point `along` mm from the start, and the direction the piece runs there.
fn at(piece: Piece, along: f64) -> (P2, P2) {
    match piece {
        Piece::Line(a, b) => {
            let length = far(a, b).max(f64::MIN_POSITIVE);
            let u = [(b[0] - a[0]) / length, (b[1] - a[1]) / length];
            ([a[0] + u[0] * along, a[1] + u[1] * along], u)
        }
        Piece::Arc(c, r, start, _) => {
            let (sin, cos) = (start + along / r).sin_cos();
            ([c[0] + r * cos, c[1] + r * sin], [-sin, cos])
        }
    }
}

/// How far along the piece a point on it lies.
fn along(piece: Piece, p: P2) -> f64 {
    match piece {
        Piece::Line(a, _) => far(a, p),
        Piece::Arc(c, r, start, _) => {
            let turn = ((p[1] - c[1]).atan2(p[0] - c[0]) - start).rem_euclid(TAU);
            // The start itself, seen from just before it.
            r * if r * (TAU - turn) <= REACH { 0.0 } else { turn }
        }
    }
}

fn distance(piece: Piece, p: P2) -> f64 {
    let [a, b] = [0.0, length(piece)].map(|end| far(at(piece, end).0, p));
    let beside = match piece {
        Piece::Line(from, to) => {
            let length = far(from, to).max(f64::MIN_POSITIVE);
            let u = [(to[0] - from[0]) / length, (to[1] - from[1]) / length];
            let d = [p[0] - from[0], p[1] - from[1]];
            let t = d[0] * u[0] + d[1] * u[1];
            (0.0..=length)
                .contains(&t)
                .then(|| (d[0] * u[1] - d[1] * u[0]).abs())
        }
        Piece::Arc(c, r, start, sweep) => {
            let turn = ((p[1] - c[1]).atan2(p[0] - c[0]) - start).rem_euclid(TAU);
            (turn <= sweep).then(|| (far(p, c) - r).abs())
        }
    };
    beside.unwrap_or(f64::INFINITY).min(a).min(b)
}

/// The stretches of `piece` between its meetings with `others`, as distances from its start.
fn stretches(piece: Piece, others: impl Iterator<Item = Piece>) -> Vec<(f64, f64)> {
    cut(piece, others, SHORTEST)
}

/// The [`stretches`] of `piece` that are longer than `shortest`.
fn cut(piece: Piece, others: impl Iterator<Item = Piece>, shortest: f64) -> Vec<(f64, f64)> {
    let whole = length(piece);
    let mut cuts = vec![0.0, whole];
    cuts.extend(
        others
            .flat_map(|other| meetings(piece, other, REACH))
            .map(|p| along(piece, p).min(whole)),
    );
    cuts.sort_by(f64::total_cmp);
    cuts.iter()
        .zip(cuts.iter().skip(1))
        .map(|(a, b)| (*a, *b))
        .filter(|(a, b)| b - a > shortest)
        .collect()
}

/// Which of `curves` the closed `outline` runs along. `None` when a stretch of it runs along none.
pub(super) fn under(outline: &[Piece], curves: &[Piece]) -> Option<Vec<usize>> {
    if outline.len() > CURVES || curves.len() > CURVES {
        return None;
    }
    let mut used = std::collections::BTreeSet::new();
    for edge in outline {
        for (from, to) in stretches(*edge, curves.iter().copied()) {
            let (middle, _) = at(*edge, f64::midpoint(from, to));
            let mut found = false;
            for (index, curve) in curves.iter().enumerate() {
                if distance(*curve, middle) <= REACH {
                    found = true;
                    used.insert(index);
                }
            }
            if !found {
                return None;
            }
        }
    }
    Some(used.into_iter().collect())
}

/// Whether `p` lies inside the rings that `outline` makes, one inside another being a hole.
/// `None` when no direction tried misses all the corners.
fn inside(p: P2, outline: &[Piece]) -> Option<bool> {
    let reach = outline
        .iter()
        .flat_map(|edge| match *edge {
            Piece::Line(a, b) => [far(a, p), far(b, p)],
            Piece::Arc(c, r, ..) => [far(c, p) + r, 0.0],
        })
        .fold(1.0, f64::max);
    [0.37_f64, 1.93, 3.41, 5.23].into_iter().find_map(|turn| {
        let (sin, cos) = turn.sin_cos();
        let ray = Piece::Line(p, [p[0] + 2.0 * reach * cos, p[1] + 2.0 * reach * sin]);
        let clear = outline.iter().all(|edge| {
            [0.0, length(*edge)]
                .into_iter()
                .all(|end| distance(ray, at(*edge, end).0) > SHORTEST)
        });
        let hits = || {
            outline
                .iter()
                .map(|edge| meetings(ray, *edge, 0.0).len())
                .sum::<usize>()
        };
        clear.then(|| hits() % 2 == 1)
    })
}

/// The corners of the box around a piece, of an arc's whole circle.
fn around(piece: Piece) -> [P2; 2] {
    match piece {
        Piece::Line(a, b) => [
            [a[0].min(b[0]), a[1].min(b[1])],
            [a[0].max(b[0]), a[1].max(b[1])],
        ],
        Piece::Arc(c, r, ..) => [[c[0] - r, c[1] - r], [c[0] + r, c[1] + r]],
    }
}

/// Whether pieces in these boxes are too far apart to meet: by much more than [`REACH`].
fn apart([a, b]: [P2; 2], [c, d]: [P2; 2]) -> bool {
    a[0] > d[0] + CLEAR || c[0] > b[0] + CLEAR || a[1] > d[1] + CLEAR || c[1] > b[1] + CLEAR
}

/// One of `samples` for each region among them. Two that see each other lie in one region, and
/// so do two that a chain of such pairs joins, as in a region that bends round a corner; a
/// selection must not name a region twice.
fn one_each(samples: &[P2], curves: &[Piece]) -> Vec<P2> {
    let mut region: Vec<usize> = (0..samples.len()).collect();
    // Every two samples look past every curve, and most curves are nowhere near.
    let boxed: Vec<_> = curves
        .iter()
        .map(|curve| (*curve, around(*curve)))
        .collect();
    for (i, p) in samples.iter().enumerate() {
        for (j, q) in samples.iter().enumerate().take(i) {
            let (Some(&a), Some(&b)) = (region.get(i), region.get(j)) else {
                continue;
            };
            let seen = || {
                let sight = Piece::Line(*p, *q);
                let room = around(sight);
                boxed.iter().all(|(curve, its)| {
                    apart(room, *its) || meetings(sight, *curve, REACH).is_empty()
                })
            };
            if a != b && seen() {
                region.iter_mut().filter(|r| **r == a).for_each(|r| *r = b);
            }
        }
    }
    let mut named = std::collections::BTreeSet::new();
    samples
        .iter()
        .zip(region)
        .filter(|(_, region)| named.insert(*region))
        .map(|(p, _)| *p)
        .collect()
}

/// A point in each region that `curves` close, and some in the plane around them.
pub(super) fn every(curves: &[Piece]) -> Option<Vec<P2>> {
    let corners = curves.iter().flat_map(|curve| match *curve {
        Piece::Line(a, b) => [a, b],
        Piece::Arc(c, r, ..) => [[c[0] - r, c[1] - r], [c[0] + r, c[1] + r]],
    });
    let [mut low, mut high] = [[f64::INFINITY; 2], [f64::NEG_INFINITY; 2]];
    for [u, v] in corners {
        low = [low[0].min(u), low[1].min(v)];
        high = [high[0].max(u), high[1].max(v)];
    }
    let [a, c] = [[low[0] - 1.0, low[1] - 1.0], [high[0] + 1.0, high[1] + 1.0]];
    let (b, d) = ([c[0], a[1]], [a[0], c[1]]);
    let frame = [
        Piece::Line(a, b),
        Piece::Line(b, c),
        Piece::Line(c, d),
        Piece::Line(d, a),
    ];
    inside_of(&frame, curves)
}

/// A point in each region that `curves` divide the inside of `outline` into.
pub(super) fn inside_of(outline: &[Piece], curves: &[Piece]) -> Option<Vec<P2>> {
    static FOUND: Memo<Option<Vec<P2>>> = Memo::new();
    let key = [outline, curves]
        .into_iter()
        .fold(Key::new(), |key, pieces| key.with(&written(pieces)));
    FOUND.get(Some(key), || find_inside(outline, curves))
}

/// A point in each region that curves running on from `outline` divide its inside into. `None`
/// where a curve inside it touches none of those: it can bound a hole the outline leaves out,
/// unless `all_holes` says that the outline has every hole.
pub(super) fn divided(outline: &[Piece], curves: &[Piece], all_holes: bool) -> Option<Vec<P2>> {
    if outline.len() > CURVES || curves.len() > CURVES {
        return None;
    }
    let near: Vec<Piece> = curves
        .iter()
        .filter(|curve| {
            outline
                .iter()
                .any(|edge| !apart(around(*edge), around(**curve)))
                || inside(at(**curve, 0.0).0, outline) != Some(false)
        })
        .copied()
        .collect();
    let mut joined: Vec<Piece> = Vec::new();
    let mut loose = near.clone();
    let mut from = outline.to_vec();
    while !from.is_empty() {
        let (met, rest): (Vec<Piece>, Vec<Piece>) = loose.into_iter().partition(|curve| {
            from.iter().any(|other| {
                !apart(around(*other), around(*curve))
                    && !meetings(*other, *curve, REACH).is_empty()
            })
        });
        joined.extend(&met);
        (loose, from) = (rest, met);
    }
    let points = inside_of(outline, &near)?;
    (all_holes || inside_of(outline, &joined)?.len() == points.len()).then_some(points)
}

/// Whether `p` lies inside the first of `rings` and in none of the others, its holes, which may
/// overlap. `None` where that can't be told.
pub(super) fn within(rings: &[Vec<Piece>], p: P2) -> Option<bool> {
    let (outer, holes) = rings.split_first()?;
    let mut held = inside(p, outer)?;
    for hole in holes {
        held &= !inside(p, hole)?;
    }
    Some(held)
}

/// Whether the inside of the closed `outline` is one region of a sketch that also draws
/// `curves`. They may touch the outline from outside, and one may end free inside it, where it
/// bounds nothing. None may run along the outline: SolidCraft would then name that stretch by
/// either curve. False where that can't be told.
pub(super) fn undivided(outline: &[Piece], curves: &[Piece]) -> bool {
    curves.iter().enumerate().all(|(index, curve)| {
        let room = around(*curve);
        let edges = || {
            let near = outline.iter().copied();
            near.filter(move |edge| !apart(room, around(*edge)))
        };
        let others = || {
            let rest = curves.iter().enumerate();
            rest.filter(move |(other, _)| *other != index)
                .map(|(_, other)| *other)
        };
        let whole = length(*curve);
        let on_outline = |along: f64| {
            let (p, _) = at(*curve, along);
            edges().any(|edge| distance(edge, p) <= REACH)
        };
        cut(*curve, edges(), REACH).into_iter().all(|(from, to)| {
            if on_outline(f64::midpoint(from, to)) {
                return false;
            }
            let (middle, _) = at(*curve, f64::midpoint(from, to));
            match inside(middle, outline) {
                Some(false) => true,
                // It comes in once, meets no other curve in there, and its own end is free.
                Some(true) => {
                    let free = match (on_outline(from), on_outline(to)) {
                        (true, false) => whole - to <= REACH,
                        (false, true) => from <= REACH,
                        _ => false,
                    };
                    free && others()
                        .filter(|other| !apart(room, around(*other)))
                        .flat_map(|other| meetings(*curve, other, SHORTEST))
                        .map(|p| along(*curve, p))
                        .all(|met| met < from - SHORTEST || met > to + SHORTEST)
                }
                None => false,
            }
        })
    })
}

/// Every number of `pieces`, in order.
fn written(pieces: &[Piece]) -> Vec<u8> {
    let mut out = Vec::new();
    for piece in pieces {
        let (kind, numbers) = match *piece {
            Piece::Line([a, b], [c, d]) => (0, [a, b, c, d, 0.0]),
            Piece::Arc([u, v], radius, from, sweep) => (1, [u, v, radius, from, sweep]),
        };
        out.push(kind);
        out.extend(numbers.into_iter().flat_map(f64::to_le_bytes));
    }
    out
}

fn find_inside(outline: &[Piece], curves: &[Piece]) -> Option<Vec<P2>> {
    if outline.len() > CURVES || curves.len() > CURVES {
        return None;
    }
    let mut samples: Vec<P2> = Vec::new();
    for (index, curve) in curves.iter().enumerate() {
        let others = || {
            curves
                .iter()
                .enumerate()
                .filter(move |(other, _)| *other != index)
                .map(|(_, other)| *other)
        };
        for (from, to) in stretches(*curve, others()) {
            let (middle, _) = at(*curve, f64::midpoint(from, to));
            // A curve that runs along this one bounds the same regions.
            let room = others()
                .map(|other| distance(other, middle))
                .filter(|gap| *gap > REACH)
                .fold(to - from, f64::min)
                .min(match *curve {
                    Piece::Arc(_, r, ..) => r,
                    Piece::Line(..) => f64::INFINITY,
                });
            let step = room / 4.0;
            if step < CLEAR {
                continue;
            }
            // Beside the middle, and beside both ends: a region that bends is seen along
            // from corner to corner.
            for (along, aside) in [
                (f64::midpoint(from, to), step),
                (from + step, step / 4.0),
                (to - step, step / 4.0),
            ] {
                let (beside, [u, v]) = at(*curve, along);
                for side in [aside, -aside] {
                    let p = [beside[0] - v * side, beside[1] + u * side];
                    let on_a_curve = curves.iter().any(|curve| distance(*curve, p) <= SHORTEST);
                    if on_a_curve || !inside(p, outline)? {
                        continue;
                    }
                    samples.push(p);
                    if samples.len() > SAMPLES {
                        return None;
                    }
                }
            }
        }
    }
    let points = one_each(&samples, curves);
    (!points.is_empty() && points.len() <= POINTS).then_some(points)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn ring(corners: &[P2]) -> Vec<Piece> {
        let next = corners.iter().cycle().skip(1);
        corners
            .iter()
            .zip(next)
            .map(|(a, b)| Piece::Line(*a, *b))
            .collect()
    }

    fn within(p: P2, low: P2, high: P2) -> bool {
        (0..2).all(|k| low[k] < p[k] && p[k] < high[k])
    }

    #[test]
    fn a_sliver_beside_a_region_has_a_point_of_its_own() {
        // A strip of 0.077 by 0.003 at its wide end, between a square and a slanted line.
        let square = ring(&[[0.0, 0.0], [5.0, 0.0], [5.0, 5.0], [0.0, 5.0]]);
        let mut curves = square.clone();
        curves.push(Piece::Line([2.0, 0.0], [2.0, 0.077]));
        curves.push(Piece::Line([2.003, 0.0], [2.0, 0.077]));
        let points = inside_of(&square, &curves).unwrap();
        assert_eq!(points.len(), 2, "{points:?}");
        assert!(points
            .iter()
            .any(|p| within(*p, [2.0, 0.0], [2.003, 0.077])));
    }

    /// Two long lines each way, crossing like a hash sign.
    fn hash() -> Vec<Piece> {
        vec![
            Piece::Line([-5.0, 0.0], [15.0, 0.0]),
            Piece::Line([-5.0, 10.0], [15.0, 10.0]),
            Piece::Line([0.0, -5.0], [0.0, 15.0]),
            Piece::Line([10.0, -5.0], [10.0, 15.0]),
        ]
    }

    #[test]
    fn a_curve_whose_box_is_apart_from_a_line_never_meets_it() {
        // A fixed sequence of numbers in 0..1.
        let mut state = 1_u64;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 40) as f64 / (1_u64 << 24) as f64
        };
        let (mut skipped, mut met) = (0, 0);
        for _ in 0..20_000 {
            let mut point = || [10.0 * next(), 10.0 * next()];
            let (sight, other) = (Piece::Line(point(), point()), Piece::Line(point(), point()));
            let [centre, sizes] = [point(), point()];
            let arc = Piece::Arc(
                centre,
                0.1 + sizes[0] / 5.0,
                sizes[1] / 2.0,
                0.1 + sizes[0] / 2.0,
            );
            for curve in [other, arc] {
                let meets = !meetings(sight, curve, REACH).is_empty();
                met += usize::from(meets);
                if apart(around(sight), around(curve)) {
                    skipped += 1;
                    assert!(!meets);
                }
            }
        }
        assert!(skipped > 5_000 && met > 5_000, "{skipped} {met}");
        // A touch at the very edge of the box is still looked at.
        let wall = Piece::Line([0.0, 0.0], [0.0, 5.0]);
        let round = Piece::Arc([-1.0 - 0.5 * REACH, 2.0], 1.0, 0.0, TAU);
        assert!(!apart(around(wall), around(round)));
        assert!(!meetings(wall, round, REACH).is_empty());
    }

    #[test]
    fn an_outline_along_parts_of_lines_gets_a_point_between_them() {
        let outline = ring(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        let curves = hash();
        assert_eq!(under(&outline, &curves).unwrap(), [0, 1, 2, 3]);
        let points = inside_of(&outline, &curves).unwrap();
        assert_eq!(points.len(), 1, "{points:?}");
        assert!(within(points[0], [0.0, 0.0], [10.0, 10.0]));
    }

    #[test]
    fn every_piece_a_curve_divides_the_outline_into_gets_a_point() {
        let outline = ring(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        let mut curves = hash();
        curves.push(Piece::Line([4.0, -5.0], [4.0, 15.0]));
        curves.push(Piece::Arc([7.0, 5.0], 1.0, 0.0, TAU));
        // The dividing curves are none of the outline's own.
        assert_eq!(under(&outline, &curves).unwrap(), [0, 1, 2, 3]);
        let points = inside_of(&outline, &curves).unwrap();
        let round = |p: &&P2| far(**p, [7.0, 5.0]) < 1.0;
        assert_eq!(points.iter().filter(round).count(), 1);
        assert!(points.iter().any(|p| within(*p, [0.0, 0.0], [4.0, 10.0])));
        assert!(points
            .iter()
            .any(|p| within(*p, [4.0, 0.0], [10.0, 10.0]) && !round(&p)));
        assert!(points.iter().all(|p| within(*p, [0.0, 0.0], [10.0, 10.0])));
    }

    #[test]
    fn a_hole_and_an_edge_the_sketch_lacks_are_kept_out() {
        let mut outline = ring(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        let hole = Piece::Arc([5.0, 5.0], 2.0, 0.0, TAU);
        outline.push(hole);
        // The hole is in the outline and not in the sketch.
        assert_eq!(under(&outline, &hash()), None);
        let mut curves = hash();
        curves.push(hole);
        assert_eq!(under(&outline, &curves).unwrap().len(), 5);
        let points = inside_of(&outline, &curves).unwrap();
        assert!(points.iter().all(|p| far(*p, [5.0, 5.0]) > 2.0));
        // An edge that leaves the line half way is not covered.
        let short = [
            Piece::Line([-5.0, 0.0], [6.0, 0.0]),
            Piece::Line([-5.0, 10.0], [15.0, 10.0]),
            Piece::Line([0.0, -5.0], [0.0, 15.0]),
            Piece::Line([10.0, -5.0], [10.0, 15.0]),
        ];
        assert_eq!(under(&outline[..4], &short), None);
    }

    #[test]
    fn an_outline_the_other_curves_only_touch_is_one_region() {
        let outline = ring(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        let one = |curves: &[Piece]| undivided(&outline, curves);
        // On from a corner, away from the middle of a side, a circle resting on one, far off,
        // and around all of it.
        assert!(one(&[
            Piece::Line([10.0, 0.0], [20.0, 0.0]),
            Piece::Line([10.0, 5.0], [15.0, 5.0]),
            Piece::Arc([5.0, 12.0], 2.0, 0.0, TAU),
            Piece::Line([30.0, 0.0], [30.0, 10.0]),
            Piece::Arc([5.0, 5.0], 50.0, 0.0, TAU),
        ]));
        // Running over by less than a position can be told is still a touch.
        assert!(one(&[Piece::Line([10.0 - 0.1 * REACH, 5.0], [15.0, 5.0])]));
        // Across it, a hole in it, and along one of its sides.
        assert!(!one(&[Piece::Line([-5.0, 5.0], [15.0, 5.0])]));
        assert!(!one(&[Piece::Arc([5.0, 5.0], 1.0, 0.0, TAU)]));
        assert!(!one(&[Piece::Line([10.0, 2.0], [10.0, 20.0])]));
    }

    #[test]
    fn a_line_that_ends_free_inside_an_outline_divides_nothing() {
        let outline = ring(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        let one = |curves: &[Piece]| undivided(&outline, curves);
        let into = Piece::Line([15.0, 5.0], [6.0, 5.0]);
        let back = Piece::Line([6.0, 5.0], [15.0, 5.0]);
        assert!(one(&[into]) && one(&[back]));
        // Inside a circle too, up to its centre.
        let round = [Piece::Arc([0.0, 0.0], 3.0, 0.0, TAU)];
        assert!(undivided(&round, &[Piece::Line([0.0, 0.0], [9.0, 0.0])]));
        // Another curve goes on from its end, or meets it on the way.
        assert!(!one(&[into, Piece::Line([6.0, 5.0], [6.0, 12.0])]));
        assert!(!one(&[into, Piece::Line([8.0, 5.0], [8.0, 2.0])]));
        // Its end lies on the far side, just short of it, or it never touches the outline.
        assert!(!one(&[Piece::Line([15.0, 5.0], [0.0, 5.0])]));
        assert!(!one(&[Piece::Line([15.0, 5.0], [0.5 * REACH, 5.0])]));
        assert!(!one(&[Piece::Line([4.0, 5.0], [6.0, 5.0])]));
    }

    #[test]
    fn a_region_that_bends_round_a_corner_is_named_once() {
        // A square with a smaller one in a corner leaves an L, whose arms do not see each other.
        let outline = ring(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        let mut curves = outline.clone();
        curves.extend(ring(&[[0.0, 0.0], [8.0, 0.0], [8.0, 8.0], [0.0, 8.0]]));
        let points = inside_of(&outline, &curves).unwrap();
        assert_eq!(points.len(), 2, "{points:?}");
    }

    #[test]
    fn an_arc_of_a_whole_circle_bounds_its_half() {
        let disc = Piece::Arc([0.0, 0.0], 5.0, 0.0, TAU);
        let across = Piece::Line([-8.0, 0.0], [8.0, 0.0]);
        let outline = [
            Piece::Arc([0.0, 0.0], 5.0, 0.0, TAU / 2.0),
            Piece::Line([-5.0, 0.0], [5.0, 0.0]),
        ];
        let curves = [disc, across];
        assert_eq!(under(&outline, &curves).unwrap(), [0, 1]);
        let points = inside_of(&outline, &curves).unwrap();
        assert!(points
            .iter()
            .all(|p| p[1] > 0.0 && far(*p, [0.0, 0.0]) < 5.0));
    }
}
