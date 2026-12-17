//! The OpenSCAD tree, flattened to solids: every primitive carries its whole placement, so
//! later stages never walk transforms. Two-dimensional shapes are pushed through their
//! extrusion, which is exact for twist-free, scale-free extrusions: the extrusion of a boolean
//! of profiles is the boolean of the extrusions.

use std::collections::BTreeMap;

use dutchman_core::Severity;
use solidcraft_scad::ir::{ArgSource, BooleanOp, Node, Primitive2, Primitive3, Value};

use super::geometry::{col, finite, invert, same, M};
use super::sym::{Params, Place, Q};
use super::Notes;

type Sources = BTreeMap<String, ArgSource>;

/// What a leaf of the flattened tree is, in its own frame (before its placement).
#[derive(Clone, Debug)]
pub(crate) enum Shape {
    /// An axis-aligned box from `lo` with edge lengths `size`.
    Box {
        lo: [Q; 3],
        size: [Q; 3],
    },
    /// A cylinder or cone standing on `z0` along local Z, with radii at its two ends.
    Cyl {
        z0: Q,
        h: Q,
        r1: Q,
        r2: Q,
    },
    Sphere {
        r: Q,
    },
    /// A planar profile (loops in local xy, even-odd) swept from `z0` up by `h`.
    Prism {
        loops: Vec<Vec<[Q; 2]>>,
        z0: Q,
        h: Q,
    },
    /// A profile in the local xz half plane (x is the radius) swept about local Z.
    Revolve {
        profile: Profile,
        angle: f64,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum Profile {
    Loops(Vec<Vec<[Q; 2]>>),
    Circle { center: [Q; 2], r: Q },
}

#[derive(Clone, Debug)]
pub(crate) struct Leaf {
    pub(crate) shape: Shape,
    /// Local frame to model.
    pub(crate) m: Place,
    pub(crate) color: Option<[f64; 4]>,
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum Expr {
    Leaf(Leaf),
    Op(BooleanOp, Vec<Expr>),
    /// `count` copies of `first`; copy `k` is `step^k` applied to it, in model space.
    Repeat {
        count: usize,
        /// How many copies, as the parameters give it.
        count_q: Q,
        step: Place,
        first: Box<Expr>,
    },
}

impl Expr {
    /// The expression with `by` applied to every leaf and carried into every repeat's step.
    pub(crate) fn placed(&self, by: &Place) -> Option<Expr> {
        Some(match self {
            Expr::Leaf(leaf) => Expr::Leaf(Leaf {
                shape: leaf.shape.clone(),
                m: by.then(&leaf.m),
                color: leaf.color,
            }),
            Expr::Op(op, kids) => Expr::Op(
                op.clone(),
                kids.iter()
                    .map(|kid| kid.placed(by))
                    .collect::<Option<Vec<_>>>()?,
            ),
            Expr::Repeat {
                count,
                count_q,
                step,
                first,
            } => Expr::Repeat {
                count: *count,
                count_q: count_q.clone(),
                step: by.conjugate(step)?,
                first: Box::new(first.placed(by)?),
            },
        })
    }

    /// Every leaf's colour, in order.
    pub(crate) fn colors(&self, out: &mut Vec<Option<[f64; 4]>>) {
        match self {
            Expr::Leaf(leaf) => out.push(leaf.color),
            Expr::Op(_, kids) => kids.iter().for_each(|kid| kid.colors(out)),
            Expr::Repeat { first, .. } => first.colors(out),
        }
    }
}

/// A 2D tree, with each profile's placement in the frame of the extrusion.
enum T2 {
    Leaf {
        shape: Primitive2,
        sources: Sources,
        m: Place,
        color: Option<[f64; 4]>,
    },
    Op(BooleanOp, Vec<T2>),
    Repeat {
        count: usize,
        count_q: Q,
        step: Place,
        first: Box<T2>,
    },
}

pub(crate) struct Flatten<'a> {
    pub(crate) notes: &'a mut Notes,
    pub(crate) params: &'a Params,
    /// Set while the first transform of a loop's body is next: its numbers come from the loop
    /// variable, which the pattern's step already carries.
    pub(crate) step_child: bool,
    /// The parameters the loop's own range depends on.
    pub(crate) loop_refs: Vec<String>,
    /// The most copies of a pattern that are written out one by one.
    pub(crate) budget: usize,
}

/// An argument without the dependencies that come through a loop variable: those are the
/// loop's own, carried by its pattern, and cannot be written over the parameters.
fn without_loop_variable(src: &ArgSource) -> ArgSource {
    let mut out = src.clone();
    if out.param_expr.is_none() {
        out.refs.clear();
    }
    out.items = out.items.iter().map(without_loop_variable).collect();
    out
}

/// Every parameter an argument and its elements depend on.
fn all_refs(src: &ArgSource, out: &mut Vec<String>) {
    for r in &src.refs {
        if !out.contains(r) {
            out.push(r.clone());
        }
    }
    for item in &src.items {
        all_refs(item, out);
    }
}

fn positive(v: f64) -> bool {
    v.is_finite() && v > 0.0
}

impl Flatten<'_> {
    fn lose(&mut self, severity: Severity, code: &'static str, detail: impl Into<String>) {
        self.notes.push(severity, code, detail.into());
    }

    /// An argument's value, tied to the parameters it was written from.
    fn q(&mut self, src: Option<&ArgSource>, value: f64, what: &str) -> Q {
        self.params.bind(src, value, what, self.notes)
    }

    /// A radius written as a radius or a diameter, the first of `keys` the call has. Each key
    /// comes with how much of the written number the radius is.
    fn radius(&mut self, sources: &Sources, keys: &[(&str, f64)], value: f64, what: &str) -> Q {
        for (key, share) in keys {
            if let Some(src) = sources.get(*key) {
                return self.q(Some(src), value / share, what).scaled(*share);
            }
        }
        Q::num(value)
    }

    /// The placement a transform makes. A translation's numbers stay tied to the parameters
    /// they were written from; the other transforms' arguments do not.
    fn transform(&mut self, matrix: &M, sources: &Sources) -> Place {
        let in_loop = std::mem::take(&mut self.step_child);
        let mut place = Place::plain(*matrix);
        for (key, src) in sources {
            let cleaned;
            let src = if in_loop {
                let mut refs = Vec::new();
                all_refs(src, &mut refs);
                refs.retain(|r| !self.loop_refs.contains(r));
                if !refs.is_empty() {
                    let names = refs
                        .iter()
                        .map(|r| format!("`{r}`"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.lose(
                        Severity::Degraded,
                        "openscad/parameter-expression",
                        format!(
                            "the spacing between a loop's copies (`{}`) depends on {names}: Dutchman writes the spacing as its value, so editing {names} will not move the copies",
                            src.expr.trim()
                        ),
                    );
                }
                cleaned = without_loop_variable(src);
                &cleaned
            } else {
                src
            };
            if src.refs.is_empty() {
                continue;
            }
            if key == "v" && place.translation_only() {
                let at = [matrix[0][3], matrix[1][3], matrix[2][3]];
                place.t = self
                    .params
                    .vector(Some(src), at, false, "a translate", self.notes);
            } else {
                let names = src
                    .refs
                    .iter()
                    .map(|r| format!("`{r}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                self.lose(
                    Severity::Degraded,
                    "openscad/parameter-expression",
                    format!(
                        "`{}` in a rotate, scale, mirror, or matrix transform depends on {names}: SolidCraft's moves take parameters only for a translation, so it is written as its value and editing {names} will not turn or stretch the solid",
                        src.expr.trim()
                    ),
                );
            }
        }
        place
    }

    /// A loop count that cannot follow its parameters, because the shape it repeats is written
    /// as it is.
    fn fixed_count(&mut self, count_q: &Q, count: usize) {
        if let Some(expression) = count_q.expression() {
            self.lose(
                Severity::Degraded,
                "openscad/parameter-expression",
                format!(
                    "a loop whose count is `{expression}` runs {count} {word_time} and is written as {count} {word_shape}: SolidCraft cannot repeat this one by a parameter's count, so editing the parameters will not change it",
                word_time = if count == 1 { "time" } else { "times" },
                word_shape = if count == 1 { "shape" } else { "shapes" }),
            );
        }
    }

    /// The solid a 3D node builds under `m`, or `None` when nothing of it can be kept.
    pub(crate) fn node(&mut self, node: &Node, m: &Place, color: Option<[f64; 4]>) -> Option<Expr> {
        match node {
            Node::Primitive3 { shape, sources, .. } => self.primitive(shape, sources, m, color),
            Node::Primitive2 { .. } => {
                self.lose(
                    Severity::Dropped,
                    "openscad/flat-shape",
                    "a 2D shape outside linear_extrude or rotate_extrude has no solid, so it is left out",
                );
                None
            }
            Node::Transform {
                matrix,
                child,
                sources,
                ..
            } => {
                let placed = m.then(&self.transform(matrix, sources));
                if !finite(&placed.m) {
                    self.lose(
                        Severity::Dropped,
                        "openscad/empty-solid",
                        "a transform leaves the range of numbers, so its solid is left out",
                    );
                    return None;
                }
                if invert(&placed.m).is_none() {
                    self.lose(
                        Severity::Dropped,
                        "openscad/empty-solid",
                        "a transform flattens its solid to nothing, so it is left out",
                    );
                    return None;
                }
                self.node(child, &placed, color)
            }
            Node::Color { rgba, child, .. } => {
                let own = rgba.iter().all(|v| v.is_finite()).then_some(*rgba);
                self.node(child, m, own.or(color))
            }
            Node::Boolean { op, children, .. } => self.boolean(op, children, m, color),
            Node::LinearExtrude {
                height,
                center,
                twist,
                scale,
                child2d,
                sources,
                ..
            } => {
                if !same(*twist, 0.0) {
                    self.lose(
                        Severity::Degraded,
                        "openscad/extrude-twist",
                        "linear_extrude with a twist is kept as a straight extrusion: SolidCraft's extrude has no twist",
                    );
                }
                if !(same(scale[0], 1.0) && same(scale[1], 1.0)) {
                    self.lose(
                        Severity::Degraded,
                        "openscad/extrude-scale",
                        "linear_extrude with a scale is kept at its start size: SolidCraft's extrude has no end scale",
                    );
                }
                if !positive(*height) {
                    self.lose(
                        Severity::Dropped,
                        "openscad/empty-solid",
                        "a linear_extrude with no height builds no solid, so it is left out",
                    );
                    return None;
                }
                let h = self.q(
                    sources.get("height"),
                    *height,
                    "the height of a linear_extrude",
                );
                let tree = self.tree2(child2d, &Place::identity(), color)?;
                self.extruded(&tree, m, &h, *center)
            }
            Node::RotateExtrude {
                angle,
                child2d,
                sources,
                ..
            } => {
                if let Some(src) = sources.get("angle").filter(|s| !s.refs.is_empty()) {
                    self.params.unbound(
                        src,
                        "the angle of a rotate_extrude",
                        Some(*angle),
                        self.notes,
                    );
                }
                let sweep = if *angle > 360.0 { 360.0 } else { *angle };
                if !positive(sweep) {
                    self.lose(
                        Severity::Dropped,
                        "openscad/empty-solid",
                        "a rotate_extrude with no sweep builds no solid, so it is left out",
                    );
                    return None;
                }
                let tree = self.tree2(child2d, &Place::identity(), color)?;
                self.revolved(&tree, m, sweep, &Place::identity())
            }
            Node::Projection { .. } => {
                self.lose(
                    Severity::Dropped,
                    "openscad/projection",
                    "projection is not converted: SolidCraft has no feature that flattens a solid to a profile, so it is left out",
                );
                None
            }
            Node::Pattern {
                count,
                step,
                child,
                sources,
                ..
            } => {
                let count_q = self.params.count(sources.get("range"), *count, self.notes);
                self.step_child = matches!(child.as_ref(), Node::Transform { .. });
                self.loop_refs = sources
                    .get("range")
                    .map(|s| s.refs.clone())
                    .unwrap_or_default();
                let first = self.node(child, m, color)?;
                self.repeat(*count, count_q, &Place::plain(*step), m, first)
            }
            Node::Unsupported {
                kind,
                reason,
                children,
                ..
            } => {
                let kept: Vec<Expr> = children
                    .iter()
                    .filter_map(|child| self.node(child, m, color))
                    .collect();
                self.stand_in(kind, reason, kept)
            }
        }
    }

    fn stand_in(&mut self, kind: &str, reason: &str, kept: Vec<Expr>) -> Option<Expr> {
        let reason = reason.trim_end_matches('.');
        if kept.is_empty() {
            self.lose(
                Severity::Dropped,
                "openscad/unsupported-dropped",
                format!("{kind} is not converted ({reason}) and holds no solid to keep, so it is left out"),
            );
            return None;
        }
        self.lose(
            Severity::Degraded,
            "openscad/unsupported-kept",
            format!("{kind} is not converted ({reason}): the solids inside it are kept as they are, without {kind} applied"),
        );
        Some(union(kept))
    }

    fn boolean(
        &mut self,
        op: &BooleanOp,
        children: &[Node],
        m: &Place,
        color: Option<[f64; 4]>,
    ) -> Option<Expr> {
        let mut kids: Vec<Option<Expr>> = children
            .iter()
            .map(|child| self.node(child, m, color))
            .collect();
        match op {
            BooleanOp::Union => {
                let kept: Vec<Expr> = kids.into_iter().flatten().collect();
                (!kept.is_empty()).then(|| union(kept))
            }
            BooleanOp::Difference => {
                if kids.is_empty() {
                    return None;
                }
                let first = kids.remove(0)?;
                let rest: Vec<Expr> = kids.into_iter().flatten().collect();
                if rest.is_empty() {
                    return Some(first);
                }
                let mut all = vec![first];
                all.extend(rest);
                Some(Expr::Op(BooleanOp::Difference, all))
            }
            BooleanOp::Intersection => {
                let total = kids.len();
                let kept: Vec<Expr> = kids.into_iter().flatten().collect();
                if kept.len() != total {
                    self.lose(
                        Severity::Dropped,
                        "openscad/empty-solid",
                        "an intersection with an operand that builds no solid is empty, so it is left out",
                    );
                    return None;
                }
                match kept.len() {
                    0 => None,
                    1 => kept.into_iter().next(),
                    _ => Some(Expr::Op(BooleanOp::Intersection, kept)),
                }
            }
        }
    }

    fn repeat(
        &mut self,
        count: usize,
        count_q: Q,
        step: &Place,
        m: &Place,
        first: Expr,
    ) -> Option<Expr> {
        if count == 0 {
            self.fixed_count(&count_q, count);
            return None;
        }
        if count == 1 {
            self.fixed_count(&count_q, count);
            return Some(first);
        }
        let Some(world) = m.conjugate(step) else {
            self.lose(
                Severity::Dropped,
                "openscad/empty-solid",
                "a pattern in a flattened frame is left out",
            );
            return None;
        };
        Some(Expr::Repeat {
            count,
            count_q,
            step: world,
            first: Box::new(first),
        })
    }

    fn primitive(
        &mut self,
        shape: &Primitive3,
        sources: &Sources,
        m: &Place,
        color: Option<[f64; 4]>,
    ) -> Option<Expr> {
        let leaf = |shape| {
            Some(Expr::Leaf(Leaf {
                shape,
                m: m.clone(),
                color,
            }))
        };
        match shape {
            Primitive3::Cube { size, center } => {
                if !size.iter().all(|s| positive(*s)) {
                    self.lose(
                        Severity::Dropped,
                        "openscad/empty-solid",
                        "a cube with no volume builds no solid, so it is left out",
                    );
                    return None;
                }
                let size = self.params.vector(
                    sources.get("size"),
                    *size,
                    true,
                    "the size of a cube",
                    self.notes,
                );
                let lo = if *center {
                    size.clone().map(|q| q.scaled(-0.5))
                } else {
                    [Q::num(0.0), Q::num(0.0), Q::num(0.0)]
                };
                leaf(Shape::Box { lo, size })
            }
            Primitive3::Sphere { r } => {
                if !positive(*r) {
                    self.lose(
                        Severity::Dropped,
                        "openscad/empty-solid",
                        "a sphere with no radius builds no solid, so it is left out",
                    );
                    return None;
                }
                let r = self.radius(
                    sources,
                    &[("d", 0.5), ("r", 1.0)],
                    *r,
                    "the radius of a sphere",
                );
                leaf(Shape::Sphere { r })
            }
            Primitive3::Cylinder { h, r1, r2, center } => {
                let radii = r1.is_finite()
                    && r2.is_finite()
                    && *r1 >= 0.0
                    && *r2 >= 0.0
                    && (*r1 > 0.0 || *r2 > 0.0);
                if !positive(*h) || !radii {
                    self.lose(
                        Severity::Dropped,
                        "openscad/empty-solid",
                        "a cylinder with no height or no radius builds no solid, so it is left out",
                    );
                    return None;
                }
                let hq = self.q(sources.get("h"), *h, "the height of a cylinder");
                let r1q = self.radius(
                    sources,
                    &[("d1", 0.5), ("r1", 1.0), ("d", 0.5), ("r", 1.0)],
                    *r1,
                    "the radius of a cylinder",
                );
                let r2q = self.radius(
                    sources,
                    &[("d2", 0.5), ("r2", 1.0), ("d", 0.5), ("r", 1.0)],
                    *r2,
                    "the radius of a cylinder",
                );
                leaf(Shape::Cyl {
                    z0: if *center {
                        hq.scaled(-0.5)
                    } else {
                        Q::num(0.0)
                    },
                    h: hq,
                    r1: r1q,
                    r2: r2q,
                })
            }
            Primitive3::Polyhedron { .. } => {
                self.lose(
                    Severity::Dropped,
                    "openscad/polyhedron",
                    "polyhedron is not converted: SolidCraft has no polyhedron feature and Dutchman does not build faceted solids, so it is left out. Export it from OpenSCAD as STL and open that in SolidCraft",
                );
                None
            }
        }
    }

    fn tree2(&mut self, node: &Node, m: &Place, color: Option<[f64; 4]>) -> Option<T2> {
        match node {
            Node::Primitive2 { shape, sources, .. } => Some(T2::Leaf {
                shape: shape.clone(),
                sources: sources.clone(),
                m: m.clone(),
                color,
            }),
            Node::Transform {
                matrix,
                child,
                sources,
                ..
            } => {
                let placed = m.then(&self.transform(matrix, sources));
                if !finite(&placed.m) {
                    return None;
                }
                self.tree2(child, &placed, color)
            }
            Node::Color { rgba, child, .. } => {
                let own = rgba.iter().all(|v| v.is_finite()).then_some(*rgba);
                self.tree2(child, m, own.or(color))
            }
            Node::Boolean { op, children, .. } => {
                let mut kids: Vec<Option<T2>> = children
                    .iter()
                    .map(|child| self.tree2(child, m, color))
                    .collect();
                match op {
                    BooleanOp::Union => {
                        let kept: Vec<T2> = kids.into_iter().flatten().collect();
                        (!kept.is_empty()).then_some(T2::Op(BooleanOp::Union, kept))
                    }
                    BooleanOp::Difference => {
                        if kids.is_empty() {
                            return None;
                        }
                        let first = kids.remove(0)?;
                        let mut all = vec![first];
                        all.extend(kids.into_iter().flatten());
                        Some(T2::Op(BooleanOp::Difference, all))
                    }
                    BooleanOp::Intersection => {
                        let total = kids.len();
                        let kept: Vec<T2> = kids.into_iter().flatten().collect();
                        (kept.len() == total && !kept.is_empty())
                            .then_some(T2::Op(BooleanOp::Intersection, kept))
                    }
                }
            }
            Node::Pattern {
                count,
                step,
                child,
                sources,
                ..
            } => {
                let count_q = self.params.count(sources.get("range"), *count, self.notes);
                self.step_child = matches!(child.as_ref(), Node::Transform { .. });
                self.loop_refs = sources
                    .get("range")
                    .map(|s| s.refs.clone())
                    .unwrap_or_default();
                let first = self.tree2(child, m, color)?;
                if *count == 0 {
                    return None;
                }
                let local = m.conjugate(&Place::plain(*step))?;
                Some(T2::Repeat {
                    count: *count,
                    count_q,
                    step: local,
                    first: Box::new(first),
                })
            }
            Node::Unsupported {
                kind,
                reason,
                children,
                ..
            } => {
                let kept: Vec<T2> = children
                    .iter()
                    .filter_map(|child| self.tree2(child, m, color))
                    .collect();
                let reason = reason.trim_end_matches('.');
                if kept.is_empty() {
                    self.lose(
                        Severity::Dropped,
                        "openscad/unsupported-dropped",
                        format!("{kind} is not converted ({reason}) and holds no profile to keep, so it is left out"),
                    );
                    return None;
                }
                self.lose(
                    Severity::Degraded,
                    "openscad/unsupported-kept",
                    format!("{kind} is not converted ({reason}): the profiles inside it are kept as they are, without {kind} applied"),
                );
                Some(T2::Op(BooleanOp::Union, kept))
            }
            _ => {
                self.lose(
                    Severity::Dropped,
                    "openscad/flat-shape",
                    "a solid inside a 2D profile has no outline, so it is left out",
                );
                None
            }
        }
    }

    /// Whether a profile's placement keeps the extrusion direction: no z in the xy action.
    fn plane_only(m: &M) -> bool {
        let z = col(m, 2);
        let origin_z = col(m, 3).get(2).copied().unwrap_or(0.0);
        let row = |i: usize| m.get(2).and_then(|r| r.get(i)).copied().unwrap_or(0.0);
        z[0].abs() < 1e-12
            && z[1].abs() < 1e-12
            && same(z[2], 1.0)
            && row(0).abs() < 1e-12
            && row(1).abs() < 1e-12
            && origin_z.abs() < 1e-12
    }

    /// The size of a square profile, with its sources.
    fn square_size(&mut self, sources: &Sources, size: [f64; 2]) -> [Q; 2] {
        self.params.vector(
            sources.get("size"),
            size,
            true,
            "the size of a square",
            self.notes,
        )
    }

    fn extruded(&mut self, tree: &T2, frame: &Place, h: &Q, centered: bool) -> Option<Expr> {
        match tree {
            T2::Leaf {
                shape,
                sources,
                m,
                color,
            } => {
                if !Self::plane_only(&m.m) {
                    self.lose(
                        Severity::Dropped,
                        "openscad/empty-solid",
                        "a 2D transform that moves a profile out of its plane is not converted, so its solid is left out",
                    );
                    return None;
                }
                let z0 = if centered {
                    h.scaled(-0.5)
                } else {
                    Q::num(0.0)
                };
                let color = *color;
                match shape {
                    Primitive2::Square { size, center } => {
                        if !size.iter().all(|s| positive(*s)) {
                            return None;
                        }
                        let [sx, sy] = self.square_size(sources, *size);
                        let lo = if *center {
                            [sx.scaled(-0.5), sy.scaled(-0.5), z0]
                        } else {
                            [Q::num(0.0), Q::num(0.0), z0]
                        };
                        Some(Expr::Leaf(Leaf {
                            shape: Shape::Box {
                                lo,
                                size: [sx, sy, h.clone()],
                            },
                            m: frame.then(m),
                            color,
                        }))
                    }
                    Primitive2::Circle { r } => {
                        if !positive(*r) {
                            return None;
                        }
                        let r = self.radius(
                            sources,
                            &[("d", 0.5), ("r", 1.0)],
                            *r,
                            "the radius of a circle",
                        );
                        Some(Expr::Leaf(Leaf {
                            shape: Shape::Cyl {
                                z0,
                                h: h.clone(),
                                r1: r.clone(),
                                r2: r,
                            },
                            m: frame.then(m),
                            color,
                        }))
                    }
                    Primitive2::Polygon { points, paths } => {
                        let loops = self.loops(points, paths, sources.get("points"))?;
                        let loops = loops
                            .into_iter()
                            .map(|l| l.into_iter().map(|p| m.apply2(&p)).collect())
                            .collect();
                        Some(Expr::Leaf(Leaf {
                            shape: Shape::Prism {
                                loops,
                                z0,
                                h: h.clone(),
                            },
                            m: frame.clone(),
                            color,
                        }))
                    }
                }
            }
            T2::Op(op, kids) => {
                let kids: Vec<Expr> = kids
                    .iter()
                    .filter_map(|kid| self.extruded(kid, frame, h, centered))
                    .collect();
                match (op, kids.len()) {
                    (_, 0) => None,
                    (_, 1) => kids.into_iter().next(),
                    (op, _) => Some(Expr::Op(op.clone(), kids)),
                }
            }
            T2::Repeat {
                count,
                count_q,
                step,
                first,
            } => {
                let first = self.extruded(first, frame, h, centered)?;
                self.repeat(*count, count_q.clone(), step, frame, first)
            }
        }
    }

    /// `pre` is a copy's placement within the profile's own plane (a pattern's step to a power).
    fn revolved(&mut self, tree: &T2, frame: &Place, angle: f64, pre: &Place) -> Option<Expr> {
        match tree {
            T2::Leaf {
                shape,
                sources,
                m,
                color,
            } => {
                let at = pre.then(m);
                if !Self::plane_only(&at.m) {
                    return None;
                }
                let profile = match shape {
                    Primitive2::Square { size, center } => {
                        if !size.iter().all(|s| positive(*s)) {
                            return None;
                        }
                        let [sx, sy] = self.square_size(sources, *size);
                        let (x0, y0) = if *center {
                            (sx.scaled(-0.5), sy.scaled(-0.5))
                        } else {
                            (Q::num(0.0), Q::num(0.0))
                        };
                        let (x1, y1) = (x0.add(&sx), y0.add(&sy));
                        let corners = [
                            [x0.clone(), y0.clone()],
                            [x1.clone(), y0],
                            [x1, y1.clone()],
                            [x0, y1],
                        ];
                        Profile::Loops(vec![corners.iter().map(|p| at.apply2(p)).collect()])
                    }
                    Primitive2::Circle { r } => {
                        let a = col(&at.m, 0);
                        let b = col(&at.m, 1);
                        let (la, lb) = (
                            (a[0] * a[0] + a[1] * a[1]).sqrt(),
                            (b[0] * b[0] + b[1] * b[1]).sqrt(),
                        );
                        let round =
                            same(la, lb) && (a[0] * b[0] + a[1] * b[1]).abs() < 1e-9 * la * lb;
                        if !positive(*r) || !round {
                            self.lose(
                                Severity::Dropped,
                                "openscad/non-rigid-transform",
                                "a circle stretched into an ellipse inside rotate_extrude is not converted, so it is left out",
                            );
                            return None;
                        }
                        let r = self.radius(
                            sources,
                            &[("d", 0.5), ("r", 1.0)],
                            *r,
                            "the radius of a circle",
                        );
                        Profile::Circle {
                            center: at.apply2(&[Q::num(0.0), Q::num(0.0)]),
                            r: r.scaled(la),
                        }
                    }
                    Primitive2::Polygon { points, paths } => {
                        let loops = self.loops(points, paths, sources.get("points"))?;
                        Profile::Loops(
                            loops
                                .into_iter()
                                .map(|l| l.into_iter().map(|p| at.apply2(&p)).collect())
                                .collect(),
                        )
                    }
                };
                let crosses = match &profile {
                    Profile::Loops(loops) => loops.iter().flatten().any(|p| p[0].v < -1e-9),
                    Profile::Circle { center, r } => center[0].v - r.v < -1e-9,
                };
                if crosses {
                    self.lose(
                        Severity::Dropped,
                        "openscad/revolve-crosses-axis",
                        "a rotate_extrude profile that reaches across the axis is not converted, so it is left out",
                    );
                    return None;
                }
                Some(Expr::Leaf(Leaf {
                    shape: Shape::Revolve { profile, angle },
                    m: frame.clone(),
                    color: *color,
                }))
            }
            T2::Op(op, kids) => {
                let kids: Vec<Expr> = kids
                    .iter()
                    .filter_map(|kid| self.revolved(kid, frame, angle, pre))
                    .collect();
                match (op, kids.len()) {
                    (_, 0) => None,
                    (_, 1) => kids.into_iter().next(),
                    (op, _) => Some(Expr::Op(op.clone(), kids)),
                }
            }
            T2::Repeat {
                count,
                count_q,
                step,
                first,
            } => {
                if *count > self.budget {
                    self.lose(
                        Severity::Dropped,
                        "openscad/pattern-too-large",
                        format!("a pattern of {count} profiles inside rotate_extrude is too large to write out, so it is left out"),
                    );
                    return None;
                }
                self.fixed_count(count_q, *count);
                let copies: Vec<Expr> = (0..*count)
                    .filter_map(|k| {
                        let moved = pre.then(&step.power(k));
                        self.revolved(first, frame, angle, &moved)
                    })
                    .collect();
                (!copies.is_empty()).then(|| union(copies))
            }
        }
    }

    /// The loops of a polygon: its `paths` as indices into `points`, or all points as one loop.
    /// A coordinate written from the parameters stays tied to them.
    fn loops(
        &mut self,
        points: &[Value],
        paths: &[Value],
        src: Option<&ArgSource>,
    ) -> Option<Vec<Vec<[Q; 2]>>> {
        let coordinates: Option<Vec<[f64; 2]>> = points
            .iter()
            .map(|point| match point {
                Value::List(xy) => match xy.as_slice() {
                    [Value::Number(x), Value::Number(y), ..] if x.is_finite() && y.is_finite() => {
                        Some([*x, *y])
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let bad = |this: &mut Self| {
            this.lose(
                Severity::Dropped,
                "openscad/polygon-invalid",
                "a polygon without usable points or paths is not converted, so it is left out",
            );
            None
        };
        let Some(coordinates) = coordinates else {
            return bad(self);
        };
        if let Some(whole) = src.filter(|s| !s.refs.is_empty() && s.items.is_empty()) {
            self.params
                .unbound(whole, "the points of a polygon", None, self.notes);
        }
        let coordinates: Vec<[Q; 2]> = coordinates
            .iter()
            .enumerate()
            .map(|(i, xy)| {
                self.params.vector(
                    src.and_then(|s| s.items.get(i)),
                    *xy,
                    false,
                    "a polygon point",
                    self.notes,
                )
            })
            .collect();
        let mut loops: Vec<Vec<[Q; 2]>> = Vec::new();
        if paths.is_empty() {
            loops.push(coordinates.clone());
        } else {
            for path in paths {
                let Value::List(indices) = path else {
                    return bad(self);
                };
                let mut ring = Vec::new();
                for index in indices {
                    let Value::Number(n) = index else {
                        return bad(self);
                    };
                    if !(n.is_finite() && *n >= 0.0 && n.fract() == 0.0) {
                        return bad(self);
                    }
                    let Some(point) = coordinates.get(*n as usize) else {
                        return bad(self);
                    };
                    ring.push(point.clone());
                }
                loops.push(ring);
            }
        }
        if loops.is_empty() || loops.iter().any(|l| l.len() < 3) {
            return bad(self);
        }
        Some(loops)
    }
}

pub(crate) fn union(mut kids: Vec<Expr>) -> Expr {
    if kids.len() == 1 {
        if let Some(only) = kids.pop() {
            return only;
        }
    }
    Expr::Op(BooleanOp::Union, kids)
}
