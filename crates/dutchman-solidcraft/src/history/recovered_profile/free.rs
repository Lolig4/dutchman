//! Free curves in the boundary of a recorded face, and the side faces they were swept into.
use super::*;

/// The nearest (mm) a line of sight comes to a free curve and still tells its two sides apart:
/// far more than the chords between the points of one lie off it.
const CLEAR: f64 = 1e-3;
/// Points taken on each span of a spline, and on a whole one at most.
const SPAN_POINTS: usize = 256;
const MOST_POINTS: usize = 16_384;
/// Lines taken for a whole spline at most.
const MOST_CHORDS: usize = 512;

/// An unweighted spline with clamped ends.
#[derive(Clone, Debug)]
pub(super) struct Curve {
    degree: usize,
    knots: Vec<f64>,
    pub(super) poles: Vec<V3>,
    /// Points along the curve, from its one end to its other.
    pub(super) along: Vec<V3>,
}

/// The poles of a curve or of one row of a surface, when their weights are all the same.
fn poles(rows: &Value, rational: bool) -> Option<Vec<V3>> {
    let rows = rows.as_array()?;
    if !rational {
        return rows.iter().map(|row| v3(Some(row))).collect();
    }
    let weight = |row: &Value| row.get("weight")?.as_f64();
    let first = weight(rows.first()?).filter(|weight| *weight > 0.0)?;
    rows.iter()
        .map(|row| {
            (weight(row)? == first)
                .then(|| v3(row.get("point")))
                .flatten()
        })
        .collect()
}

fn is_rational(poles: &Value) -> bool {
    poles.get("kind").and_then(Value::as_str) == Some("rational")
}

/// The way a free curve was swept to make the recorded `surface`: its poles then lie in pairs
/// one and the same step apart.
pub(super) fn swept(surface: &Value) -> Option<V3> {
    if surface.get("kind")?.as_str()? != "nurbs" {
        return None;
    }
    let grid = surface.get("poles")?;
    let rational = is_rational(grid);
    let rows = grid
        .get("rows")?
        .as_array()?
        .iter()
        .map(|row| poles(row, rational))
        .collect::<Option<Vec<_>>>()?;
    let degree = |key: &str| surface.get(key).and_then(Value::as_u64);
    let steps: Vec<V3> = if degree("v_degree") == Some(1) && rows.iter().all(|row| row.len() == 2) {
        rows.iter()
            .filter_map(|row| Some(sub(*row.get(1)?, *row.first()?)))
            .collect()
    } else if let (Some(1), [first, second]) = (degree("u_degree"), rows.as_slice()) {
        first.iter().zip(second).map(|(a, b)| sub(*b, *a)).collect()
    } else {
        return None;
    };
    let first = *steps.first()?;
    steps
        .iter()
        .all(|step| norm(sub(*step, first)) <= NEAR)
        .then(|| unit(first))
        .flatten()
}

impl Curve {
    /// The part of the recorded `curve` over `range`.
    pub(super) fn read(curve: &Value, [from, to]: [f64; 2]) -> Option<Self> {
        if curve.get("periodic").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        let degree = usize::try_from(curve.get("degree")?.as_u64()?).ok()?;
        let knots: Vec<f64> = curve
            .get("knots")?
            .as_array()?
            .iter()
            .map(Value::as_f64)
            .collect::<Option<_>>()?;
        let list = curve.get("poles")?;
        let poles = poles(list.get("points")?, is_rational(list))?;
        if degree == 0 || poles.len() <= degree || knots.len() != poles.len() + degree + 1 {
            return None;
        }
        // A range runs to its ends only within the rounding of the recording.
        let (first, last) = (*knots.get(degree)?, *knots.get(poles.len())?);
        let slack = 1e-9 * (last - first).abs();
        let seat = |t: f64| {
            [first, last]
                .into_iter()
                .find(|end| (t - end).abs() <= slack)
                .unwrap_or(t)
        };
        // Two coordinates at a time: the planar spline code does the rest.
        let part = |pick: fn(&V3) -> [f64; 2]| {
            crate::history::sketch::clamped_between(
                degree,
                knots.clone(),
                poles.iter().map(pick).collect(),
                [seat(from), seat(to)],
            )
        };
        let (knots, flat) = part(|[x, y, _]| [*x, *y])?;
        let (_, rest) = part(|[_, _, z]| [*z, 0.0])?;
        let poles: Vec<V3> = flat
            .into_iter()
            .zip(rest)
            .map(|([x, y], [z, _])| [x, y, z])
            .collect();
        let along = along(degree, &knots, &poles)?;
        Some(Self {
            degree,
            knots,
            poles,
            along,
        })
    }

    pub(super) fn ends(&self) -> (V3, V3) {
        let end = |p: Option<&V3>| p.copied().unwrap_or_default();
        (end(self.poles.first()), end(self.poles.last()))
    }

    /// How far any of its points gets from its ends, at most.
    pub(super) fn size(&self) -> f64 {
        let (start, _) = self.ends();
        self.poles
            .iter()
            .map(|p| norm(sub(*p, start)))
            .fold(0.0, f64::max)
    }

    /// A point of the curve between its ends, the same from either.
    pub(super) fn middle(&self) -> Option<V3> {
        self.along.get(self.along.len() / 2).copied()
    }

    pub(super) fn moved(mut self, by: V3) -> Self {
        for p in self.poles.iter_mut().chain(&mut self.along) {
            *p = add(*p, by);
        }
        self
    }

    /// The height along the unit `axis` of the plane square to it that holds the curve.
    pub(super) fn height(&self, axis: V3) -> Option<f64> {
        let height = dot(*self.poles.first()?, axis);
        self.poles
            .iter()
            .all(|p| (dot(*p, axis) - height).abs() <= NEAR)
            .then_some(height)
    }

    /// Whether both are one curve, whichever way each runs.
    pub(super) fn same(&self, other: &Self) -> bool {
        let near = |(a, b): (&V3, &V3)| norm(sub(*a, *b)) <= NEAR;
        // Knots by their share of the domain, from either end.
        let shares = |curve: &Self, turned: bool| -> Vec<f64> {
            let (Some(first), Some(last)) = (curve.knots.first(), curve.knots.last()) else {
                return Vec::new();
            };
            let share = |knot: &f64| (knot - first) / (last - first);
            if turned {
                curve.knots.iter().rev().map(|k| 1.0 - share(k)).collect()
            } else {
                curve.knots.iter().map(share).collect()
            }
        };
        let alike = |turned: bool| {
            shares(self, false)
                .iter()
                .zip(&shares(other, turned))
                .all(|(a, b)| (a - b).abs() <= 1e-9)
        };
        self.degree == other.degree
            && self.poles.len() == other.poles.len()
            && (alike(false) && self.poles.iter().zip(&other.poles).all(near)
                || alike(true) && self.poles.iter().zip(other.poles.iter().rev()).all(near))
    }

    /// The sketch entity of the curve, with `at` giving the place of a point in the sketch.
    pub(super) fn entity(&self, at: impl Fn(V3) -> Value) -> Value {
        json!({"kind": "nurbs", "curve": {
            "degree": self.degree,
            "periodic": false,
            "knots": self.knots,
            "poles": {
                "kind": "non_rational",
                "points": self.poles.iter().map(|p| at(*p)).collect::<Vec<_>>(),
            },
        }})
    }

    /// How often a ray from `q` crosses the curve: along `ray` in the directions `ways` of the
    /// plane with `normal`. `None` beside the curve and where it leaves that plane.
    pub(super) fn crossed(
        &self,
        q: V3,
        normal: V3,
        ways: (V3, V3),
        ray: (f64, f64),
    ) -> Option<usize> {
        self.height(normal)?;
        let flat = |p: V3| {
            let d = sub(p, q);
            (dot(d, ways.0), dot(d, ways.1))
        };
        // Beside the ray and along it.
        let seen = |p: V3| {
            let (x, y) = flat(p);
            (x * ray.1 - y * ray.0, x * ray.0 + y * ray.1)
        };
        let mut count = 0usize;
        for (a, b) in self.along.iter().zip(self.along.iter().skip(1)) {
            if beside(flat(*a), flat(*b)) <= CLEAR {
                return None;
            }
            let ((s, t), (u, v)) = (seen(*a), seen(*b));
            // Half open, so a ray through a shared point counts once.
            if (s > 0.0) != (u > 0.0) && t + (v - t) * s / (s - u) > 0.0 {
                count += 1;
            }
        }
        // A ray through an end of the curve is no clean crossing.
        let (start, end) = self.ends();
        [start, end]
            .into_iter()
            .map(seen)
            .all(|(off, ahead)| off.abs() > 1e-9 || ahead < 0.0)
            .then_some(count)
    }
}

/// How far the origin lies from the segment between two points.
fn beside(a: (f64, f64), b: (f64, f64)) -> f64 {
    let r = (b.0 - a.0, b.1 - a.1);
    let length = r.0 * r.0 + r.1 * r.1;
    let t = if length > 0.0 {
        (-(a.0 * r.0 + a.1 * r.1) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a.0 + r.0 * t).hypot(a.1 + r.1 * t)
}

/// Whether the line along the unit `axis` through `p` passes close to the free curve `edge`.
pub(super) fn seen_near(edge: &Edge, p: V3, axis: V3) -> bool {
    let (Edge::Free(curve), Some((u, v))) = (edge, classify::frame(axis)) else {
        return true;
    };
    let flat = |q: V3| {
        let d = sub(q, p);
        (dot(d, u), dot(d, v))
    };
    curve
        .along
        .iter()
        .zip(curve.along.iter().skip(1))
        .any(|(a, b)| beside(flat(*a), flat(*b)) <= CLEAR)
}

/// The ends of lines along the clamped spline that `poles` control, with even `knots` where none
/// are given. No line lies more than `off` beside it. `None` when that takes too many.
pub(in crate::history) fn chords(
    degree: usize,
    knots: Option<Vec<f64>>,
    poles: &[V3],
    off: f64,
) -> Option<Vec<V3>> {
    let spans = poles
        .len()
        .checked_sub(degree)
        .filter(|n| degree > 0 && *n > 0)?;
    let knots = knots.unwrap_or_else(|| {
        (0..=poles.len() + degree)
            .map(|at| at.saturating_sub(degree).min(spans) as f64)
            .collect()
    });
    if knots.len() != poles.len() + degree + 1 {
        return None;
    }
    let mut out = vec![*poles.first()?];
    for (span, from, to) in filled(degree, &knots, poles) {
        let at = |t: f64| on_span(degree, &knots, poles, span, t);
        // The parts of the span still to do, the next one last, each with its ends.
        let mut parts: Vec<[f64; 2]> = (0..4_u32)
            .rev()
            .map(|n| [n, n + 1].map(|n| from + (to - from) * f64::from(n) / 4.0))
            .collect();
        while let Some([low, high]) = parts.pop() {
            let middle = f64::midpoint(low, high);
            let (start, end) = (*out.last()?, at(high)?);
            let (way, over) = (sub(end, start), sub(at(middle)?, start));
            let length = norm(way);
            if length <= off || norm(cross(way, over)) / length <= off {
                out.push(end);
            } else {
                parts.extend([[middle, high], [low, middle]]);
            }
            if out.len().saturating_add(parts.len()) > MOST_CHORDS {
                return None;
            }
        }
    }
    Some(out)
}

/// The spans of a clamped spline that have a length: the index of each and its ends.
fn filled(degree: usize, knots: &[f64], poles: &[V3]) -> Vec<(usize, f64, f64)> {
    (degree..poles.len())
        .filter_map(|span| Some((span, *knots.get(span)?, *knots.get(span + 1)?)))
        .filter(|(_, from, to)| to > from)
        .collect()
}

/// The point at `t` on a span of a clamped spline, by De Boor's scheme.
fn on_span(degree: usize, knots: &[f64], poles: &[V3], span: usize, t: f64) -> Option<V3> {
    let mut row = poles.get(span - degree..=span)?.to_vec();
    for level in 1..=degree {
        for at in (level..=degree).rev() {
            let low = *knots.get(span - degree + at)?;
            let high = *knots.get(span + 1 + at - level)?;
            let share = (t - low) / (high - low);
            *row.get_mut(at)? = add(
                scale(*row.get(at - 1)?, 1.0 - share),
                scale(*row.get(at)?, share),
            );
        }
    }
    row.get(degree).copied()
}

/// Points along a clamped spline, evenly over each of its spans.
fn along(degree: usize, knots: &[f64], poles: &[V3]) -> Option<Vec<V3>> {
    let spans = filled(degree, knots, poles);
    let each = SPAN_POINTS.min(MOST_POINTS / spans.len().max(1)).max(4) & !1;
    let mut out = vec![*poles.first()?];
    for (span, from, to) in spans {
        for step in 1..=each {
            let t = from + (to - from) * step as f64 / each as f64;
            out.push(on_span(degree, knots, poles, span, t)?);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arch(knots: Value, range: [f64; 2]) -> Option<Curve> {
        let pole = |x: f64, y: f64| json!({"point": {"x": x, "y": y, "z": 3.0}, "weight": 1.0});
        Curve::read(
            &json!({"kind": "nurbs", "degree": 2, "knots": knots, "poles": {"kind": "rational",
                "points": [pole(-2.0, 0.0), pole(0.0, 4.0), pole(2.0, 0.0)]}}),
            range,
        )
    }

    #[test]
    fn a_free_edge_is_read_over_its_range_alone() {
        let whole = arch(json!([0, 0, 0, 1, 1, 1]), [0.0, 1.0]).unwrap();
        assert!(norm(sub(whole.middle().unwrap(), [0.0, 2.0, 3.0])) < 1e-12);
        let half = arch(json!([0, 0, 0, 1, 1, 1]), [0.0, 0.5]).unwrap();
        assert!(norm(sub(half.ends().1, [0.0, 2.0, 3.0])) < 1e-12);
        assert_eq!(half.poles.len(), 3);
        assert!(arch(json!([0, 0, 0, 1, 1, 1]), [0.0, 1.5]).is_none());
    }

    #[test]
    fn lines_along_a_free_curve_stay_as_close_as_asked() {
        // x = 2t, y = 4t(1 - t) * 2 over one span.
        let poles = [[0.0, 0.0, 0.0], [1.0, 4.0, 0.0], [2.0, 0.0, 0.0]];
        let arch = |x: f64| 2.0 * x * (2.0 - x);
        let (rough, fine) = (
            chords(2, None, &poles, 1e-1).unwrap(),
            chords(2, None, &poles, 1e-3).unwrap(),
        );
        assert!(rough.len() < fine.len());
        for (points, off) in [(&rough, 1e-1), (&fine, 1e-3)] {
            assert_eq!(points.first(), poles.first());
            assert_eq!(points.last(), poles.last());
            for pair in points.windows(2) {
                let [x, y, _] = scale(add(pair[0], pair[1]), 0.5);
                assert!((arch(x) - y).abs() <= 5.0 * off, "{x} {y}");
                assert!((arch(pair[0][0]) - pair[0][1]).abs() < 1e-12);
            }
        }
        assert!(chords(2, None, &poles, 1e-10).is_none());
        assert!(chords(3, None, &poles, 1.0).is_none());
        // Few where the curve runs straight, however much it bends elsewhere.
        let bent = [
            [0.0, 0.0],
            [5.0, 0.0],
            [10.0, 0.0],
            [10.1, 0.0],
            [10.1, 9.0],
        ];
        let bent = bent.map(|[x, y]| [x, y, 0.0]);
        let points = chords(2, None, &bent, 1e-4).unwrap();
        assert!(points.iter().filter(|[x, ..]| *x < 7.0).count() <= 5);
        assert!(points.len() > 20, "{points:?}");
        // Knots of its own that say the same.
        let knots = Some(vec![2.0, 2.0, 2.0, 7.0, 7.0, 7.0]);
        assert_eq!(chords(2, knots, &poles, 1e-3).as_ref(), Some(&fine));
        assert!(chords(2, Some(vec![0.0; 5]), &poles, 1.0).is_none());
    }

    #[test]
    fn a_free_curve_is_the_same_one_from_either_end() {
        let one = arch(json!([0, 0, 0, 1, 1, 1]), [0.0, 1.0]).unwrap();
        let other = arch(json!([-3, -3, -3, 5, 5, 5]), [-3.0, 5.0]).unwrap();
        assert!(one.same(&other));
        let mut turned = one.clone();
        turned.poles.reverse();
        assert!(one.same(&turned));
        assert!(!one.same(&one.clone().moved([0.0, 0.0, 1.0])));
        assert_eq!(one.height([0.0, 0.0, 1.0]), Some(3.0));
        assert_eq!(one.height([0.0, 1.0, 0.0]), None);
    }

    #[test]
    fn a_face_under_an_arch_holds_the_points_below_it() {
        let curve = arch(json!([0, 0, 0, 1, 1, 1]), [0.0, 1.0]).unwrap();
        let edges = [
            Edge::Free(curve),
            Edge::Line {
                start: [2.0, 0.0, 3.0],
                end: [-2.0, 0.0, 3.0],
            },
        ];
        let up = [0.0, 0.0, 1.0];
        let inside = |x: f64, y: f64| classify::in_plane_face([x, y, 3.0], up, &edges);
        assert_eq!(inside(0.1, 1.9), Some(true));
        assert_eq!(inside(0.1, 2.1), Some(false));
        assert_eq!(inside(1.5, 1.0), Some(false));
        assert_eq!(inside(-0.7, 0.4), Some(true));
        assert_eq!(inside(0.0, 2.0), None);
    }

    #[test]
    fn only_a_surface_of_equal_steps_is_swept() {
        let surface = |top: f64| {
            let row = |x: f64, y: f64, z: f64| json!([{"x": x, "y": y, "z": 0.0}, {"x": x, "y": y, "z": z}]);
            json!({"kind": "nurbs", "u_degree": 2, "v_degree": 1, "poles": {"kind": "non_rational",
                "rows": [row(-2.0, 0.0, 5.0), row(0.0, 4.0, top), row(2.0, 0.0, 5.0)]}})
        };
        assert_eq!(swept(&surface(5.0)), Some([0.0, 0.0, 1.0]));
        assert_eq!(swept(&surface(6.0)), None);
    }
}
