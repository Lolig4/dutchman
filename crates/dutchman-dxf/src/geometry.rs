//! Exact neutral curves placed in millimeter page space.

use crate::entities::Entity;
use cadmpeg_ir::drawings::DrawingCurveGeometry;
use dutchman_core::drawing::Frame;

/// The most points an ellipse is written as.
const ELLIPSE_POINTS_PER_TURN: usize = 128;

/// The entity a curve of a view is written as. `frame` places the view on the page and `scale`
/// is the view's scale. `None` when the curve has no DXF form: a periodic NURBS curve.
pub(crate) fn curve(geometry: &DrawingCurveGeometry, frame: Frame, scale: f64) -> Option<Entity> {
    placed_curve(geometry, frame.origin, scale, frame.angle)
}

pub(crate) fn placed_curve(
    geometry: &DrawingCurveGeometry,
    [x, y]: [f64; 2],
    scale: f64,
    angle: f64,
) -> Option<Entity> {
    let place = |[u, v]: [f64; 2]| {
        [
            x + scale * (u * angle.cos() - v * angle.sin()),
            y + scale * (u * angle.sin() + v * angle.cos()),
        ]
    };
    Some(match geometry {
        DrawingCurveGeometry::Line { start, end } => Entity::Line {
            start: place(start.get()),
            end: place(end.get()),
        },
        DrawingCurveGeometry::Circle { center, radius } => Entity::Circle {
            center: place(center.get()),
            radius: radius.get() * scale,
        },
        DrawingCurveGeometry::Arc {
            center,
            radius,
            start,
            middle,
            end,
        } => {
            let [cx, cy] = center.get();
            let theta =
                |[px, py]: [f64; 2]| (py - cy).atan2(px - cx).to_degrees().rem_euclid(360.0);
            let a = theta(start.get());
            let b = theta(end.get());
            let m = theta(middle.get());
            let (a, b) = if (m - a).rem_euclid(360.0) < (b - a).rem_euclid(360.0) {
                (a, b)
            } else {
                (b, a)
            };
            Entity::Arc {
                center: place(center.get()),
                radius: radius.get() * scale,
                start_degrees: a + angle.to_degrees(),
                end_degrees: b + angle.to_degrees(),
            }
        }
        DrawingCurveGeometry::Polyline { points } => Entity::Polyline {
            points: points.iter().map(|p| place(p.get())).collect(),
            closed: false,
        },
        DrawingCurveGeometry::Ellipse {
            center,
            major,
            radii,
            range,
        } => {
            let [cx, cy] = center.get();
            let [mx, my] = major.get();
            let [rx, ry] = [radii[0].get(), radii[1].get()];
            let (start, end) =
                range.map_or((0.0, std::f64::consts::TAU), |[a, b]| (a.get(), b.get()));
            let steps = (((end - start).abs() / std::f64::consts::TAU)
                * ELLIPSE_POINTS_PER_TURN as f64)
                .ceil()
                .max(8.0) as usize;
            let closed = range.is_none();
            // A complete ellipse closes on its first point.
            let points = (0..=steps - usize::from(closed))
                .map(|step| {
                    let t = start + (end - start) * step as f64 / steps as f64;
                    let (sin, cos) = t.sin_cos();
                    place([
                        cx + rx * cos * mx - ry * sin * my,
                        cy + rx * cos * my + ry * sin * mx,
                    ])
                })
                .collect();
            Entity::Polyline { points, closed }
        }
        DrawingCurveGeometry::Nurbs { nurbs } => {
            if nurbs.periodic() {
                return None;
            }
            Entity::Spline {
                degree: u16::try_from(nurbs.degree()).ok()?,
                knots: nurbs.knots().as_slice().to_vec(),
                control_points: nurbs
                    .control_points()
                    .into_iter()
                    .map(|p| {
                        let p = p.get();
                        place([p.u, p.v])
                    })
                    .collect(),
                weights: nurbs
                    .weights()
                    .map(|weights| weights.into_iter().map(|w| w.get()).collect())
                    .unwrap_or_default(),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadmpeg_ir::{scalar::PositiveLength, units::FiniteVector};

    #[test]
    fn transforms_exact_curves_and_preserves_clockwise_arc_sweep() {
        let line = DrawingCurveGeometry::Line {
            start: FiniteVector::new([1.0, 2.0]).unwrap(),
            end: FiniteVector::new([3.0, 4.0]).unwrap(),
        };
        let frame = Frame {
            origin: [100.0, 50.0],
            angle: std::f64::consts::FRAC_PI_2,
        };
        let Some(Entity::Line { start, end }) = curve(&line, frame, 2.0) else {
            panic!("line expected")
        };
        assert!((start[0] - 96.0).abs() < 1e-10);
        assert!((start[1] - 52.0).abs() < 1e-10);
        assert!((end[0] - 92.0).abs() < 1e-10);
        assert!((end[1] - 56.0).abs() < 1e-10);
        let arc = DrawingCurveGeometry::Arc {
            center: FiniteVector::new([0.0, 0.0]).unwrap(),
            radius: PositiveLength::new(1.0).unwrap(),
            start: FiniteVector::new([1.0, 0.0]).unwrap(),
            middle: FiniteVector::new([0.0, -1.0]).unwrap(),
            end: FiniteVector::new([-1.0, 0.0]).unwrap(),
        };
        let Some(Entity::Arc {
            radius,
            start_degrees,
            end_degrees,
            ..
        }) = placed_curve(&arc, [0.0, 0.0], 2.0, 0.0)
        else {
            panic!("arc expected")
        };
        assert_eq!(radius, 2.0);
        assert_eq!(start_degrees, 180.0);
        assert_eq!(end_degrees, 0.0);
    }

    #[test]
    fn polylines_and_ellipses_are_written_as_polylines() {
        let polyline = DrawingCurveGeometry::Polyline {
            points: vec![
                FiniteVector::new([0.0, 0.0]).unwrap(),
                FiniteVector::new([1.0, 0.0]).unwrap(),
                FiniteVector::new([1.0, 1.0]).unwrap(),
            ],
        };
        let Some(Entity::Polyline { points, closed }) =
            placed_curve(&polyline, [10.0, 0.0], 2.0, 0.0)
        else {
            panic!("polyline expected")
        };
        assert!(!closed);
        assert_eq!(points, vec![[10.0, 0.0], [12.0, 0.0], [12.0, 2.0]]);
        let ellipse = DrawingCurveGeometry::Ellipse {
            center: FiniteVector::new([0.0, 0.0]).unwrap(),
            major: cadmpeg_ir::units::UnitVector2::new([1.0, 0.0]).unwrap(),
            radii: [
                PositiveLength::new(4.0).unwrap(),
                PositiveLength::new(2.0).unwrap(),
            ],
            range: None,
        };
        let Some(Entity::Polyline { points, closed }) =
            placed_curve(&ellipse, [0.0, 0.0], 1.0, 0.0)
        else {
            panic!("polyline expected")
        };
        assert!(closed);
        assert_eq!(points[0], [4.0, 0.0]);
        assert!(points
            .iter()
            .all(|[x, y]| (x / 4.0).powi(2) + (y / 2.0).powi(2) - 1.0 < 1e-9));
    }
}
