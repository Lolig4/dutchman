//! Which regions of a profile the recorded bodies show the extrude took or added.
//!
//! The rims of the changed walls cut the profile plane into regions (an arrangement of lines
//! and arcs). For each region a point inside it gives a segment along the extrude axis through
//! the slab, and the two recorded bodies say where that segment lies in material: by counting
//! the faces a line along the axis crosses, exactly, on planes and cylinders. A cut takes a
//! region when the body before has material on its segment and the body after has none; a join
//! adds one when the body after has material along the whole segment and the one before has
//! not. A region the two bodies agree on is no part of the profile (when neither has material
//! there, it does not matter, and the smaller profile is taken). A region the bodies agree on
//! in part of its segment only is not a straight blind prism, and the slab is refused.
use super::*;
use std::f64::consts::TAU;

/// Why a rim is refused when its regions are the same in both bodies.
pub(super) const NOTHING_DIFFERS: &str =
    "no region of this slab differs between the bodies before and after the extrude";

/// What the regions give.
pub(super) enum Outcome {
    /// The edges that bound the regions the extrude took or added.
    Profile(Vec<Edge>),
    /// The slab cannot be the extrude's, for the reason given.
    Refused(String),
    /// The recorded bodies hold a face, or the rims a curve, this reading cannot follow.
    Unsupported,
}

/// A recorded body as its faces and the boundary edges of each.
#[derive(Clone, Copy)]
pub(super) struct Solid<'a, 'b> {
    pub(super) faces: &'a [Face<'b>],
    pub(super) edges: &'a [Vec<Edge>],
}

/// A body looked at along one direction, for the many lines [`crossings`] sends through it.
struct Sight<'a, 'b> {
    solid: Solid<'a, 'b>,
    axis: V3,
    /// The box around the boundary of each face, seen along the axis.
    boxes: Vec<Option<Frame>>,
}

impl<'a, 'b> Sight<'a, 'b> {
    fn along(solid: Solid<'a, 'b>, axis: V3) -> Self {
        let boxes = solid.edges.iter().map(|edges| around(axis, edges));
        Self {
            solid,
            axis,
            boxes: boxes.collect(),
        }
    }
}

/// Two directions square to a line of sight, each with the least and the greatest place along it.
type Frame = [(V3, f64, f64); 2];

/// How a region stands to the extrude.
#[derive(Clone, Copy, PartialEq)]
enum Class {
    In,
    Out,
    /// No material in either body along the segment: the profile may or may not include it.
    Free,
}

/// The graph of one piece over the axis `u`.
enum Graph {
    Line {
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
    },
    Round {
        cx: f64,
        cy: f64,
        radius: f64,
        upper: bool,
    },
}

impl Graph {
    fn at(&self, x: f64) -> f64 {
        match self {
            Graph::Line { x0, y0, x1, y1 } => y0 + (y1 - y0) * (x - x0) / (x1 - x0),
            Graph::Round {
                cx,
                cy,
                radius,
                upper,
            } => {
                // At an extreme of the circle the square root magnifies rounding of the
                // center to far more than the tolerance; the arc is a point there.
                let across = (x - cx).abs();
                let half = if radius - across <= NEAR {
                    0.0
                } else {
                    (radius * radius - across * across).max(0.0).sqrt()
                };
                if *upper {
                    cy + half
                } else {
                    cy - half
                }
            }
        }
    }
}

/// [`classify`] for each of `points`: whether the extrude changed what lies over it. A segment
/// that changed along part only refuses them all.
pub(super) fn changed(
    points: &[V3],
    axis: V3,
    slab: (f64, f64),
    op: &str,
    before: Solid<'_, '_>,
    after: Solid<'_, '_>,
) -> Result<Vec<bool>, String> {
    let (before, after) = (Sight::along(before, axis), Sight::along(after, axis));
    points
        .iter()
        .map(|&point| {
            // A point over which nothing can be told picks nothing: the replay's comparison
            // with the recorded body refuses a selection that lacks a region.
            Ok(classify(point, slab, op, &before, &after)? == Some(Class::In))
        })
        .collect()
}

/// The profile the bodies show within `slab` (where the extrude starts and where it ends along
/// `axis`), from the `rims` of the changed walls moved into the plane the slab ends in.
pub(super) fn profile(
    rims: &[Edge],
    axis: V3,
    slab: (f64, f64),
    op: &str,
    before: Solid<'_, '_>,
    after: Solid<'_, '_>,
) -> Outcome {
    match read(rims, axis, slab, op, false, before, after) {
        Ok(Some(edges)) => Outcome::Profile(edges),
        Ok(None) => Outcome::Unsupported,
        Err(why) => Outcome::Refused(why),
    }
}

/// How far a widened profile reaches past both bodies.
const MARGIN: f64 = 1.0;

/// The cut within `slab` with its profile taken out into the air round the bodies: everything
/// inside a rectangle past both of them but what stays material. It sweeps the same solid, and
/// its sides do not run along the body's outer faces, where a kernel may not close the result.
pub(super) fn widened(
    axis: V3,
    slab: (f64, f64),
    before: Solid<'_, '_>,
    after: Solid<'_, '_>,
) -> Option<Vec<Edge>> {
    let end = slab.1;
    let mut rims = traces(before.edges.iter().chain(after.edges).flatten(), axis, end)?;
    let away = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        .into_iter()
        .min_by(|p, q| dot(*p, axis).abs().total_cmp(&dot(*q, axis).abs()))?;
    let u = unit(sub(away, scale(axis, dot(away, axis))))?;
    let v = cross(axis, u);
    let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for edge in &rims {
        let (points, reach) = match edge {
            Edge::Line { start, end } => ([*start, *end], 0.0),
            Edge::Ellipse {
                center,
                major,
                minor,
                ..
            } => ([*center, *center], norm(*major).max(norm(*minor))),
            // The arrangement refuses a rim of this kind below.
            Edge::Free(curve) => {
                let (start, end) = curve.ends();
                ([start, end], 0.0)
            }
            Edge::Circle { center, radius, .. } | Edge::Arc { center, radius, .. } => {
                ([*center, *center], *radius)
            }
        };
        for p in points {
            for ((low, high), along) in low.iter_mut().zip(&mut high).zip([u, v]) {
                *low = low.min(dot(p, along) - reach - MARGIN);
                *high = high.max(dot(p, along) + reach + MARGIN);
            }
        }
    }
    let ([x0, y0], [x1, y1]) = (low, high);
    let corner = |x: f64, y: f64| add(add(scale(u, x), scale(v, y)), scale(axis, end));
    let corners = [
        corner(x0, y0),
        corner(x1, y0),
        corner(x1, y1),
        corner(x0, y1),
    ];
    for (start, end) in corners.iter().zip(corners.iter().cycle().skip(1)) {
        rims.push(Edge::Line {
            start: *start,
            end: *end,
        });
    }
    read(&rims, axis, slab, "cut", true, before, after)
        .ok()
        .flatten()
}

fn read(
    rims: &[Edge],
    axis: V3,
    slab: (f64, f64),
    op: &str,
    widen: bool,
    before: Solid<'_, '_>,
    after: Solid<'_, '_>,
) -> Result<Option<Vec<Edge>>, String> {
    let Some(arr) = arrangement(rims, axis, true) else {
        return Ok(None);
    };
    if !arr.free_rings.is_empty() || arr.pieces.is_empty() {
        return Ok(None);
    }
    let (lo, hi) = (slab.0.min(slab.1), slab.0.max(slab.1));
    let xy = |p: V3| (dot(p, arr.u), dot(p, arr.v));
    let flat: Vec<(f64, f64)> = arr.vertices.iter().map(|p| xy(*p)).collect();
    // Every piece as the graph of a function of x.
    let mut graphs: Vec<(Graph, f64, f64)> = Vec::new();
    for (a, b, piece) in &arr.pieces {
        let (Some(pa), Some(pb)) = (flat.get(*a), flat.get(*b)) else {
            return Ok(None);
        };
        let (xa, xb) = (pa.0.min(pb.0), pa.0.max(pb.0));
        let graph = match piece {
            Piece::Line => Graph::Line {
                x0: pa.0,
                y0: pa.1,
                x1: pb.0,
                y1: pb.1,
            },
            Piece::Arc {
                center,
                radius,
                sweep,
            } => {
                let c = xy(*center);
                let start = (pa.1 - c.1).atan2(pa.0 - c.0);
                Graph::Round {
                    cx: c.0,
                    cy: c.1,
                    radius: *radius,
                    upper: (start + sweep / 2.0).sin() > 0.0,
                }
            }
        };
        graphs.push((graph, xa, xb));
    }
    let mut xs: Vec<f64> = Vec::new();
    for (x, _) in &flat {
        if !xs.iter().any(|known| (known - x).abs() <= NEAR) {
            xs.push(*x);
        }
    }
    xs.sort_by(f64::total_cmp);
    let vertical = |k: usize| graphs.get(k).is_some_and(|(_, xa, xb)| xb - xa <= NEAR);
    let (before, after) = (Sight::along(before, axis), Sight::along(after, axis));
    // The cells of every vertical strip: the pieces that span it, bottom to top, and a class
    // for each gap between two of them.
    let mut strips: Vec<(Vec<usize>, Vec<Vec<Class>>)> = Vec::new();
    for pair in xs.windows(2) {
        let (x0, x1) = (
            *pair.first().ok_or("no strip")?,
            *pair.get(1).ok_or("no strip")?,
        );
        let mut span: Vec<usize> = (0..graphs.len())
            .filter(|k| {
                !vertical(*k)
                    && graphs
                        .get(*k)
                        .is_some_and(|(_, xa, xb)| *xa <= x0 + NEAR && *xb >= x1 - NEAR)
            })
            .collect();
        let middle = (x0 + x1) / 2.0;
        span.sort_by(|p, q| {
            let y = |k: &usize| graphs.get(*k).map_or(0.0, |(g, ..)| g.at(middle));
            y(p).total_cmp(&y(q))
        });
        let mut classes: Vec<Vec<Class>> = Vec::new();
        for gap in span.windows(2) {
            let (low, high) = (*gap.first().ok_or("no gap")?, *gap.get(1).ok_or("no gap")?);
            let mut found: Vec<Class> = Vec::new();
            for along in [0.5, 0.37, 0.63] {
                for across in [0.5, 0.41, 0.59] {
                    let x = x0 + (x1 - x0) * along;
                    let (yl, yh) = (
                        graphs.get(low).map_or(0.0, |(g, ..)| g.at(x)),
                        graphs.get(high).map_or(0.0, |(g, ..)| g.at(x)),
                    );
                    if yh - yl <= NEAR {
                        continue;
                    }
                    let y = yl + (yh - yl) * across;
                    let p0 = add(scale(arr.u, x), scale(arr.v, y));
                    if let Some(class) = classify(p0, (lo, hi), op, &before, &after)? {
                        found.push(class);
                    }
                }
            }
            // A cell no probe could be read in has nothing the faces could be counted at.
            if found.is_empty() {
                return Ok(None);
            }
            classes.push(found);
        }
        strips.push((span, classes));
    }
    // Cells that touch across the line between two strips, with no piece between them, are one
    // region of the arrangement.
    let mut ids: Vec<Vec<usize>> = Vec::new();
    let mut count = 0usize;
    for (_, classes) in &strips {
        ids.push((count..count.saturating_add(classes.len())).collect());
        count = count.saturating_add(classes.len());
    }
    let mut parent: Vec<usize> = (0..count).collect();
    fn root(parent: &mut [usize], mut at: usize) -> usize {
        while let Some(up) = parent.get(at).copied().filter(|up| *up != at) {
            at = up;
        }
        at
    }
    for (i, pair) in strips.windows(2).enumerate() {
        let (Some((left, _)), Some((right, _))) = (pair.first(), pair.get(1)) else {
            continue;
        };
        let line = *xs.get(i.saturating_add(1)).ok_or("no line")?;
        let verticals: Vec<(f64, f64)> = (0..graphs.len())
            .filter(|k| vertical(*k))
            .filter_map(|k| {
                let (a, b, _) = *arr.pieces.get(k)?;
                let (pa, pb) = (*flat.get(a)?, *flat.get(b)?);
                ((pa.0 - line).abs() <= NEAR).then_some((pa.1.min(pb.1), pa.1.max(pb.1)))
            })
            .collect();
        let y = |span: &[usize], j: usize| {
            span.get(j)
                .and_then(|k| graphs.get(*k))
                .map_or(0.0, |(g, ..)| g.at(line))
        };
        for (jl, _) in left.windows(2).enumerate() {
            for (jr, _) in right.windows(2).enumerate() {
                let (lo_y, hi_y) = (
                    y(left, jl).max(y(right, jr)),
                    y(left, jl.saturating_add(1)).min(y(right, jr.saturating_add(1))),
                );
                if hi_y - lo_y <= NEAR {
                    continue;
                }
                let mid = (lo_y + hi_y) / 2.0;
                if verticals
                    .iter()
                    .any(|(a, b)| *a - NEAR <= mid && mid <= *b + NEAR)
                {
                    continue;
                }
                let (l, r) = (
                    ids.get(i)
                        .and_then(|row| row.get(jl))
                        .copied()
                        .ok_or("no cell")?,
                    ids.get(i.saturating_add(1))
                        .and_then(|row| row.get(jr))
                        .copied()
                        .ok_or("no cell")?,
                );
                let (rl, rr) = (root(&mut parent, l), root(&mut parent, r));
                if let Some(slot) = parent.get_mut(rl) {
                    *slot = rr;
                }
            }
        }
    }
    // A region is in the profile when some point of it is and none is out; where the bodies
    // disagree about different points of one region, it is no straight blind prism.
    let mut has_in = vec![false; count];
    let mut has_out = vec![false; count];
    for (row, (_, classes)) in ids.iter().zip(&strips) {
        for (id, probes) in row.iter().zip(classes) {
            let at = root(&mut parent, *id);
            for class in probes {
                if let (Some(i), Some(o)) = (has_in.get_mut(at), has_out.get_mut(at)) {
                    match class {
                        Class::In => *i = true,
                        Class::Out => *o = true,
                        Class::Free => {}
                    }
                }
            }
        }
    }
    if has_in.iter().zip(&has_out).any(|(i, o)| *i && *o) {
        return Err("a region of the profile is part of the extrude at some of its points and not at others, so it is not a straight blind prism".to_owned());
    }
    if widen {
        for (inside, outside) in has_in.iter_mut().zip(&has_out) {
            *inside = !*outside;
        }
    }
    let strips: Vec<(Vec<usize>, Vec<Class>)> = strips
        .into_iter()
        .zip(&ids)
        .map(|((span, classes), row)| {
            let marks = classes
                .iter()
                .zip(row)
                .map(|(_, id)| {
                    let at = root(&mut parent, *id);
                    if has_in.get(at).copied().unwrap_or(false) {
                        Class::In
                    } else {
                        Class::Out
                    }
                })
                .collect();
            (span, marks)
        })
        .collect();
    // Which side of a piece a class is on, or out when the piece is the last of its strip.
    let side = |strip: usize, k: usize, above: bool| -> Option<Class> {
        let (span, classes) = strips.get(strip)?;
        let at = span.iter().position(|p| *p == k)?;
        let gap = if above { Some(at) } else { at.checked_sub(1) };
        Some(
            gap.and_then(|g| classes.get(g))
                .copied()
                .unwrap_or(Class::Out),
        )
    };
    let mut keep: Vec<bool> = Vec::new();
    let mut any_in = false;
    for k in 0..graphs.len() {
        let mut votes: Vec<bool> = Vec::new();
        if vertical(k) {
            let (a, b, _) = *arr.pieces.get(k).ok_or("no piece")?;
            let (pa, pb) = (
                *flat.get(a).ok_or("no vertex")?,
                *flat.get(b).ok_or("no vertex")?,
            );
            let at = xs
                .iter()
                .position(|x| (x - pa.0).abs() <= NEAR)
                .ok_or("no strip")?;
            let y = (pa.1 + pb.1) / 2.0;
            let class_at = |strip: Option<usize>| -> Class {
                let Some((span, classes)) = strip.and_then(|s| strips.get(s)) else {
                    return Class::Out;
                };
                for (j, gap) in span.windows(2).enumerate() {
                    let (Some(low), Some(high)) = (gap.first(), gap.get(1)) else {
                        continue;
                    };
                    let (yl, yh) = (
                        graphs.get(*low).map_or(0.0, |(g, ..)| g.at(pa.0)),
                        graphs.get(*high).map_or(0.0, |(g, ..)| g.at(pa.0)),
                    );
                    if yl - NEAR <= y && y <= yh + NEAR {
                        return classes.get(j).copied().unwrap_or(Class::Out);
                    }
                }
                Class::Out
            };
            let (left, right) = (class_at(at.checked_sub(1)), class_at(Some(at)));
            votes.push((left == Class::In) != (right == Class::In));
        } else {
            for strip in 0..strips.len() {
                let spans = strips.get(strip).is_some_and(|(span, _)| span.contains(&k));
                if spans {
                    let (below, above) = (side(strip, k, false), side(strip, k, true));
                    if let (Some(below), Some(above)) = (below, above) {
                        votes.push((below == Class::In) != (above == Class::In));
                    }
                }
            }
        }
        let first = votes.first().copied().unwrap_or(false);
        if votes.iter().any(|vote| *vote != first) {
            return Err("a piece of the profile has a region of the extrude on one side along one part of it and not along another, so the regions are not those of a straight blind prism".to_owned());
        }
        keep.push(first);
        any_in |= first;
    }
    if !any_in {
        return Err(NOTHING_DIFFERS.to_owned());
    }
    let mut edges: Vec<Edge> = Vec::new();
    for (k, kept) in keep.iter().enumerate() {
        if !*kept {
            continue;
        }
        let (a, b, piece) = *arr.pieces.get(k).ok_or("no piece")?;
        let (start, end) = (
            *arr.vertices.get(a).ok_or("no vertex")?,
            *arr.vertices.get(b).ok_or("no vertex")?,
        );
        edges.push(match piece {
            Piece::Line => Edge::Line { start, end },
            Piece::Arc {
                center,
                radius,
                sweep,
            } => Edge::Arc {
                center,
                radius,
                axis,
                from: start,
                to: end,
                sweep,
            },
        });
    }
    let edges = merged(edges);
    Ok(closed(&edges).then_some(edges))
}

/// The edges with the pieces that continue one another joined: lines running on in one
/// direction and arcs of one circle, where no third edge meets them.
pub(super) fn merged(mut edges: Vec<Edge>) -> Vec<Edge> {
    let near = |p: V3, q: V3| norm(sub(p, q)) <= NEAR;
    loop {
        let mut made: Option<(usize, usize, Edge)> = None;
        'search: for i in 0..edges.len() {
            for j in i.saturating_add(1)..edges.len() {
                let (Some(a), Some(b)) = (edges.get(i), edges.get(j)) else {
                    continue;
                };
                let others = |joint: V3| {
                    edges
                        .iter()
                        .enumerate()
                        .filter(|(k, edge)| {
                            let (p, q) = edge.ends();
                            *k != i && *k != j && (near(p, joint) || near(q, joint))
                        })
                        .count()
                };
                let join = match (a, b) {
                    (Edge::Line { start: s1, end: e1 }, Edge::Line { start: s2, end: e2 }) => [
                        (*s1, *e1, *s2, *e2),
                        (*e1, *s1, *s2, *e2),
                        (*s1, *e1, *e2, *s2),
                        (*e1, *s1, *e2, *s2),
                    ]
                    .iter()
                    .find_map(|(far1, joint1, joint2, far2)| {
                        let (d1, d2) = (sub(*joint1, *far1), sub(*far2, *joint2));
                        (near(*joint1, *joint2)
                            && norm(cross(d1, d2)) <= ANGLE * norm(d1) * norm(d2)
                            && dot(d1, d2) > 0.0
                            && others(*joint1) == 0)
                            .then_some(Edge::Line {
                                start: *far1,
                                end: *far2,
                            })
                    }),
                    (
                        Edge::Arc {
                            center: c1,
                            radius: r1,
                            axis: a1,
                            from: f1,
                            to: t1,
                            sweep: w1,
                        },
                        Edge::Arc {
                            center: c2,
                            radius: r2,
                            axis: a2,
                            from: f2,
                            to: t2,
                            sweep: w2,
                        },
                    ) if near(*c1, *c2)
                        && (r1 - r2).abs() <= NEAR
                        && norm(sub(*a1, *a2)) <= ANGLE
                        && w1 + w2 >= TAU - 1e-6 =>
                    {
                        // Two arcs that close one circle are that circle.
                        (near(*t1, *f2) && near(*t2, *f1) && others(*t1) == 0 && others(*t2) == 0)
                            .then_some(Edge::Circle {
                                center: *c1,
                                radius: *r1,
                                start: *f1,
                                axis: *a1,
                            })
                    }
                    (
                        Edge::Arc {
                            center: c1,
                            radius: r1,
                            axis: a1,
                            from: f1,
                            to: t1,
                            sweep: w1,
                        },
                        Edge::Arc {
                            center: c2,
                            radius: r2,
                            axis: a2,
                            from: f2,
                            to: t2,
                            sweep: w2,
                        },
                    ) if near(*c1, *c2)
                        && (r1 - r2).abs() <= NEAR
                        && norm(sub(*a1, *a2)) <= ANGLE
                        && w1 + w2 < TAU - 1e-6 =>
                    {
                        if near(*t1, *f2) && others(*t1) == 0 {
                            Some(Edge::Arc {
                                center: *c1,
                                radius: *r1,
                                axis: *a1,
                                from: *f1,
                                to: *t2,
                                sweep: w1 + w2,
                            })
                        } else if near(*t2, *f1) && others(*t2) == 0 {
                            Some(Edge::Arc {
                                center: *c1,
                                radius: *r1,
                                axis: *a1,
                                from: *f2,
                                to: *t1,
                                sweep: w1 + w2,
                            })
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if let Some(edge) = join {
                    made = Some((i, j, edge));
                    break 'search;
                }
            }
        }
        let Some((i, j, edge)) = made else {
            return edges;
        };
        edges.remove(j);
        if let Some(slot) = edges.get_mut(i) {
            *slot = edge;
        }
    }
}

/// Every edge of the given boundaries as it lies seen along `axis`, flattened to the plane
/// through `height`, each once: lines and arcs and circles about the axis. `None` when there
/// are too many.
pub(super) fn traces<'a>(
    boundaries: impl Iterator<Item = &'a Edge>,
    axis: V3,
    height: f64,
) -> Option<Vec<Edge>> {
    /// Most edges the arrangement is asked to cut.
    const MOST: usize = 1500;
    let lift = |p: V3| add(p, scale(axis, height - dot(p, axis)));
    let mut out: Vec<Edge> = Vec::new();
    for edge in boundaries {
        let flat = match edge {
            Edge::Line { start, end } => {
                let (a, b) = (lift(*start), lift(*end));
                if norm(sub(a, b)) <= NEAR {
                    continue;
                }
                Edge::Line { start: a, end: b }
            }
            // No rim is read from the projection of an ellipse or a free curve.
            Edge::Ellipse { .. } | Edge::Free(_) => continue,
            Edge::Circle {
                center,
                radius,
                start,
                axis: a,
            } => {
                if norm(cross(*a, axis)) > ANGLE {
                    continue;
                }
                Edge::Circle {
                    center: lift(*center),
                    radius: *radius,
                    start: lift(*start),
                    axis: *a,
                }
            }
            Edge::Arc {
                center,
                radius,
                axis: a,
                from,
                to,
                sweep,
            } => {
                if norm(cross(*a, axis)) > ANGLE {
                    continue;
                }
                Edge::Arc {
                    center: lift(*center),
                    radius: *radius,
                    axis: *a,
                    from: lift(*from),
                    to: lift(*to),
                    sweep: *sweep,
                }
            }
        };
        if !out.iter().any(|known| same_edge(known, &flat)) {
            out.push(flat);
            if out.len() > MOST {
                return None;
            }
        }
    }
    Some(out)
}

/// The class of the region around the point at `p0` on the plane through the origin square to
/// `axis`, from the material of both bodies on its segment through `slab`. `None` when a face
/// of a body cannot be told from the segment's line (it runs along an edge).
fn classify(
    p0: V3,
    slab: (f64, f64),
    op: &str,
    before: &Sight<'_, '_>,
    after: &Sight<'_, '_>,
) -> Result<Option<Class>, String> {
    let Some(before) = crossings(before, p0) else {
        return Ok(None);
    };
    let Some(after) = crossings(after, p0) else {
        return Ok(None);
    };
    let (Some(then), Some(now)) = (material(&before, slab), material(&after, slab)) else {
        return Ok(None);
    };
    let same = then.len() == now.len()
        && then
            .iter()
            .zip(&now)
            .all(|(a, b)| (a.0 - b.0).abs() <= NEAR && (a.1 - b.1).abs() <= NEAR);
    let full = |parts: &[(f64, f64)]| matches!(parts, [(a, b)] if (a - slab.0.min(slab.1)).abs() <= NEAR && (b - slab.0.max(slab.1)).abs() <= NEAR);
    // Outside the slab the two bodies agree, or the slab is only part of what the extrude did.
    let wide = (-1.0e7, 1.0e7);
    if let (Some(then_all), Some(now_all)) = (material(&before, wide), material(&after, wide)) {
        let (lo, hi) = (slab.0.min(slab.1), slab.0.max(slab.1));
        let beyond = |parts: &[(f64, f64)]| -> Vec<(f64, f64)> {
            let mut out = Vec::new();
            for (a, b) in parts {
                if *a < lo - NEAR {
                    out.push((*a, b.min(lo)));
                }
                if *b > hi + NEAR {
                    out.push((a.max(hi), *b));
                }
            }
            out
        };
        let (then_out, now_out) = (beyond(&then_all), beyond(&now_all));
        let alike = then_out.len() == now_out.len()
            && then_out
                .iter()
                .zip(&now_out)
                .all(|(a, b)| (a.0 - b.0).abs() <= NEAR && (a.1 - b.1).abs() <= NEAR);
        if !alike {
            return Err("the bodies before and after the extrude differ beyond this slab along part of the profile, so the slab is only part of the extrude".to_owned());
        }
    }
    let takes = if op == "join" {
        full(&now) && !full(&then)
    } else {
        now.is_empty() && !then.is_empty()
    };
    if takes {
        Ok(Some(Class::In))
    } else if same {
        Ok(Some(if then.is_empty() {
            Class::Free
        } else {
            Class::Out
        }))
    } else {
        Err("a region of the profile holds material before and after the extrude along part of its segment only, so it is not a straight blind prism".to_owned())
    }
}

/// The stretches within `slab` that lie in material, on a line that crosses the body at `hits`.
fn material(hits: &[f64], slab: (f64, f64)) -> Option<Vec<(f64, f64)>> {
    let (lo, hi) = (slab.0.min(slab.1), slab.0.max(slab.1));
    let mut cuts = vec![lo];
    cuts.extend(
        hits.iter()
            .copied()
            .filter(|t| *t > lo + NEAR && *t < hi - NEAR),
    );
    cuts.push(hi);
    let mut out: Vec<(f64, f64)> = Vec::new();
    for pair in cuts.windows(2) {
        let (a, b) = (*pair.first()?, *pair.get(1)?);
        let middle = (a + b) / 2.0;
        if hits.iter().filter(|t| **t > middle).count() % 2 == 1 {
            match out.last_mut() {
                Some(last) if (last.1 - a).abs() <= NEAR => last.1 = b,
                _ => out.push((a, b)),
            }
        }
    }
    Some(out)
}

/// The heights, in order, at which the line of sight through `p0` crosses the faces of the body.
fn crossings(sight: &Sight<'_, '_>, p0: V3) -> Option<Vec<f64>> {
    let axis = sight.axis;
    let mut hits = Vec::new();
    let faces = sight.solid.faces.iter().zip(sight.solid.edges);
    for ((face, edges), its) in faces.zip(&sight.boxes) {
        // A face on a plane, a cylinder or a cone lies within the box of its boundary.
        let ruled = face.ruled();
        if ruled && beside(p0, its.as_ref()) || passes(p0, axis, face.round) && !ruled {
            continue;
        }
        if let Some((normal, origin)) = face.plane {
            let slope = dot(axis, normal);
            if slope.abs() <= ANGLE {
                if dot(sub(p0, origin), normal).abs() <= NEAR {
                    return None;
                }
                continue;
            }
            let t = dot(sub(origin, p0), normal) / slope;
            if in_plane_face(add(p0, scale(axis, t)), normal, edges)? {
                hits.push(t);
            }
        } else if let (Some(a), Some((origin, radius))) = (face.cylinder, face.round) {
            let w = sub(p0, origin);
            let (wp, dp) = (
                sub(w, scale(a, dot(w, a))),
                sub(axis, scale(a, dot(axis, a))),
            );
            if norm(cross(a, axis)) <= ANGLE {
                if (norm(wp) - radius).abs() <= NEAR {
                    return None;
                }
                continue;
            }
            let (qa, qb, qc) = (
                dot(dp, dp),
                2.0 * dot(wp, dp),
                dot(wp, wp) - radius * radius,
            );
            let disc = qb * qb - 4.0 * qa * qc;
            if disc < -1e-12 {
                continue;
            }
            if disc.abs() <= 1e-12 {
                return None;
            }
            for t in [
                (-qb - disc.sqrt()) / (2.0 * qa),
                (-qb + disc.sqrt()) / (2.0 * qa),
            ] {
                if in_round_face(add(p0, scale(axis, t)), a, origin, edges)? {
                    hits.push(t);
                }
            }
        } else if face.parallel_to(axis) {
            // Swept along the line of sight: the line runs in it or never meets it.
            let near = edges
                .iter()
                .filter(|edge| matches!(edge, Edge::Free(_)))
                .any(|edge| free::seen_near(edge, p0, axis));
            if near {
                return None;
            }
        } else {
            // A surface of another kind that the line may meet: what it meets there is unread.
            return None;
        }
    }
    hits.sort_by(f64::total_cmp);
    Some(hits)
}

/// Whether the line along the unit `axis` through `p0` stays outside `ball`.
fn passes(p0: V3, axis: V3, ball: Option<(V3, f64)>) -> bool {
    ball.is_some_and(|(center, radius)| {
        let way = sub(p0, center);
        norm(sub(way, scale(axis, dot(way, axis)))) > radius + NEAR
    })
}

/// The box around `edges`, seen along `axis`.
fn around(axis: V3, edges: &[Edge]) -> Option<Frame> {
    let (u, v) = frame(axis)?;
    let [mut low, mut high] = [[f64::INFINITY; 2], [f64::NEG_INFINITY; 2]];
    for edge in edges {
        let spread = match edge {
            Edge::Line { .. } => 0.0,
            Edge::Arc { radius, .. } | Edge::Circle { radius, .. } => *radius,
            Edge::Ellipse { major, .. } => norm(*major),
            Edge::Free(curve) => curve.size(),
        };
        let at = match edge {
            Edge::Line { start, end } => [*start, *end],
            Edge::Arc { center, .. }
            | Edge::Circle { center, .. }
            | Edge::Ellipse { center, .. } => [*center, *center],
            Edge::Free(curve) => [curve.ends().0, curve.ends().1],
        };
        for p in at {
            for (k, way) in [u, v].into_iter().enumerate() {
                let (low, high) = (low.get_mut(k)?, high.get_mut(k)?);
                *low = low.min(dot(p, way) - spread);
                *high = high.max(dot(p, way) + spread);
            }
        }
    }
    let ([u0, v0], [u1, v1]) = (low, high);
    Some([(u, u0, u1), (v, v0, v1)])
}

/// Whether the line of sight through `p0` passes by the box `its`.
fn beside(p0: V3, its: Option<&Frame>) -> bool {
    its.is_some_and(|its| {
        its.iter().any(|(way, low, high)| {
            let at = dot(p0, *way);
            at < low - NEAR || at > high + NEAR
        })
    })
}

pub(super) fn frame(normal: V3) -> Option<(V3, V3)> {
    let helper = if normal[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let e1 = unit(cross(normal, helper))?;
    Some((e1, cross(normal, e1)))
}

/// Whether `q`, a point of the plane with `normal`, lies in the face bounded by `edges`: the
/// parity of the boundary a ray from it crosses. `None` on or beside the boundary, and where a
/// ray would graze a vertex or a curve.
pub(super) fn in_plane_face(q: V3, normal: V3, edges: &[Edge]) -> Option<bool> {
    let (e1, e2) = frame(normal)?;
    let flat = |p: V3| (dot(p, e1), dot(p, e2));
    let q2 = flat(q);
    let d = (0.7f64.cos(), 0.7f64.sin());
    let cross2 = |a: (f64, f64), b: (f64, f64)| a.0 * b.1 - a.1 * b.0;
    let mut count = 0usize;
    for edge in edges {
        match edge {
            Edge::Ellipse { .. } => return None,
            Edge::Free(curve) => count += curve.crossed(q, normal, (e1, e2), d)?,
            Edge::Line { start, end } => {
                let (a, b) = (flat(*start), flat(*end));
                let r = (b.0 - a.0, b.1 - a.1);
                let len = (r.0 * r.0 + r.1 * r.1).sqrt();
                // Nearer than NEAR to the segment: on the boundary.
                let t_near =
                    (((q2.0 - a.0) * r.0 + (q2.1 - a.1) * r.1) / (len * len)).clamp(0.0, 1.0);
                let foot = (a.0 + r.0 * t_near, a.1 + r.1 * t_near);
                if ((q2.0 - foot.0).powi(2) + (q2.1 - foot.1).powi(2)).sqrt() <= NEAR {
                    return None;
                }
                let den = cross2(d, r);
                if den.abs() <= 1e-12 * len {
                    continue;
                }
                let ray = cross2((a.0 - q2.0, a.1 - q2.1), r) / den;
                let t = cross2((a.0 - q2.0, a.1 - q2.1), d) / den;
                // A ray through an end of the segment is no clean crossing.
                if (-1e-9..=1e-9).contains(&t) || (1.0 - 1e-9..=1.0 + 1e-9).contains(&t) {
                    if ray > 0.0 {
                        return None;
                    }
                    continue;
                }
                if ray > 0.0 && t > 0.0 && t < 1.0 {
                    count += 1;
                }
            }
            Edge::Circle {
                center,
                radius,
                axis,
                ..
            }
            | Edge::Arc {
                center,
                radius,
                axis,
                ..
            } => {
                if norm(cross(*axis, normal)) > ANGLE {
                    return None;
                }
                let c = flat(*center);
                let w = (q2.0 - c.0, q2.1 - c.1);
                let (b, k) = (
                    w.0 * d.0 + w.1 * d.1,
                    w.0 * w.0 + w.1 * w.1 - radius * radius,
                );
                let disc = b * b - k;
                if disc < 0.0 {
                    continue;
                }
                if disc <= 1e-12 {
                    return None;
                }
                for s in [-b - disc.sqrt(), -b + disc.sqrt()] {
                    if s.abs() <= NEAR {
                        return None;
                    }
                    if s < 0.0 {
                        continue;
                    }
                    let x = (q2.0 + s * d.0 - c.0, q2.1 + s * d.1 - c.1);
                    match edge {
                        Edge::Arc {
                            from, sweep, axis, ..
                        } => {
                            let f = flat(*from);
                            let start = (f.1 - c.1).atan2(f.0 - c.0);
                            let here = x.1.atan2(x.0);
                            let turned = if dot(*axis, normal) > 0.0 {
                                (here - start).rem_euclid(TAU)
                            } else {
                                (start - here).rem_euclid(TAU)
                            };
                            let slack = 1e-9;
                            if turned.min(TAU - turned) <= slack || (turned - sweep).abs() <= slack
                            {
                                return None;
                            }
                            if turned < *sweep {
                                count += 1;
                            }
                        }
                        _ => count += 1,
                    }
                }
            }
        }
    }
    Some(count % 2 == 1)
}

/// Whether `q`, a point of the cylinder about `axis` through `origin`, lies in the face
/// bounded by `edges` (circles about the axis and lines along it): the parity of the circles
/// above it, along the axis, over its angle.
fn in_round_face(q: V3, axis: V3, origin: V3, edges: &[Edge]) -> Option<bool> {
    let (e1, e2) = frame(axis)?;
    let angle = |p: V3| dot(sub(p, origin), e2).atan2(dot(sub(p, origin), e1));
    let height = |p: V3| dot(sub(p, origin), axis);
    let (theta, h) = (angle(q), height(q));
    let radius = norm(sub(sub(q, origin), scale(axis, h))).max(NEAR);
    let slack = NEAR / radius;
    let mut count = 0usize;
    for edge in edges {
        match edge {
            Edge::Line { start, end } => {
                let along = sub(*end, *start);
                if norm(cross(along, axis)) > ANGLE * norm(along) {
                    return None;
                }
                let off = (angle(*start) - theta).rem_euclid(TAU);
                if off.min(TAU - off) <= slack {
                    return None;
                }
            }
            Edge::Ellipse { .. } | Edge::Free(_) => return None,
            Edge::Circle {
                center,
                axis: round,
                ..
            } => {
                if norm(cross(*round, axis)) > ANGLE {
                    return None;
                }
                let at = height(*center);
                if (at - h).abs() <= NEAR {
                    return None;
                }
                if at > h {
                    count += 1;
                }
            }
            Edge::Arc {
                center,
                axis: round,
                from,
                sweep,
                ..
            } => {
                if norm(cross(*round, axis)) > ANGLE {
                    return None;
                }
                let turned = if dot(*round, axis) > 0.0 {
                    (theta - angle(*from)).rem_euclid(TAU)
                } else {
                    (angle(*from) - theta).rem_euclid(TAU)
                };
                if turned.min(TAU - turned) <= slack || (turned - sweep).abs() <= slack {
                    return None;
                }
                if turned < *sweep {
                    let at = height(*center);
                    if (at - h).abs() <= NEAR {
                        return None;
                    }
                    if at > h {
                        count += 1;
                    }
                }
            }
        }
    }
    Some(count % 2 == 1)
}

/// [`material`], for the tests of this module's parent.
#[cfg(test)]
pub(super) fn material_for_test(
    solid: Solid<'_, '_>,
    p0: V3,
    axis: V3,
    slab: (f64, f64),
) -> Option<Vec<(f64, f64)>> {
    material(&crossings(&Sight::along(solid, axis), p0)?, slab)
}

#[cfg(test)]
mod tests {
    use super::Graph;

    /// A center that does not add back exactly leaves the arc's end a rounding error inside
    /// the circle, where the square root would put the graph far from the point it is.
    #[test]
    fn an_arc_is_a_point_at_its_leftmost_and_rightmost_positions() {
        let (cx, cy, radius) = (1000.0 / 3.0, 2.0, 7.0);
        for upper in [true, false] {
            let graph = Graph::Round {
                cx,
                cy,
                radius,
                upper,
            };
            for x in [cx - radius + 1e-12, cx + radius - 1e-12] {
                assert!((graph.at(x) - cy).abs() < 1e-12, "{upper} {x}");
            }
            let top = if upper { cy + radius } else { cy - radius };
            assert!((graph.at(cx) - top).abs() < 1e-12, "{upper}");
        }
    }

    #[test]
    fn a_line_past_the_box_of_a_boundary_or_the_ball_of_a_surface_meets_no_face() {
        let corners = [[0.0, 0.0, 5.0], [2.0, 0.0, 5.0], [2.0, 2.0, 7.0]];
        let edges: Vec<super::Edge> = corners
            .windows(2)
            .map(|pair| super::Edge::Line {
                start: pair[0],
                end: pair[1],
            })
            .collect();
        let up = [0.0, 0.0, 1.0];
        assert!(!super::beside(
            [1.0, 1.0, 0.0],
            super::around(up, &edges).as_ref()
        ));
        assert!(super::beside(
            [3.0, 1.0, 0.0],
            super::around(up, &edges).as_ref()
        ));
        let ball = Some(([0.0, 0.0, 9.0], 2.0));
        assert!(!super::passes([1.0, 1.0, 0.0], up, ball));
        assert!(super::passes([3.0, 0.0, 0.0], up, ball));
        assert!(!super::passes([3.0, 0.0, 0.0], up, None));
    }
}
