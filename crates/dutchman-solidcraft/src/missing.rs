//! Whether the written geometry holds everything the source does.
//!
//! The result decides, not the losses on the way: a part is incomplete when it opens with
//! fewer faces or bodies than the source holds, or when a source solid opens as an open
//! surface or without a volume. Faces that SolidCraft merges are not missing.

use cadmpeg_ir::declared_measures::{DeclaredQuantity, DeclaredTarget};
use cadmpeg_ir::geometry::{SolvedCurveGeometry, SolvedSurfaceGeometry};
use cadmpeg_ir::topology::BodyKind;
use dutchman_core::{MissingGeometry, Model, Report, Severity, Stage};

use crate::{verify::Opened, GEOMETRY};

/// What the source holds of one part.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Source {
    name: String,
    faces: u64,
    unread_faces: u64,
    unread_edges: u64,
    solids: u64,
    bodies: u64,
    /// The volume of its solids together, when the source states it.
    volume: Option<f64>,
}

impl Source {
    pub(crate) fn of(model: &Model) -> Self {
        let geometry = &model.ir.geometry;
        let unread_surfaces: std::collections::HashSet<_> = geometry
            .surfaces
            .iter()
            .filter(|surface| {
                matches!(
                    surface.geometry.solved(),
                    Some(SolvedSurfaceGeometry::Unknown { .. })
                )
            })
            .map(|surface| &surface.id)
            .collect();
        let unread_curves: std::collections::HashSet<_> = geometry
            .curves
            .iter()
            .filter(|curve| {
                matches!(
                    curve.geometry.solved(),
                    Some(SolvedCurveGeometry::Unknown { .. })
                )
            })
            .map(|curve| &curve.id)
            .collect();
        // The source's own bodies. A solid made of several regions may open as one body (built
        // from history) or as one per region (imported); both are whole.
        // A body without faces (a profile) has nothing SolidCraft could open.
        let shells: std::collections::HashMap<_, _> = geometry
            .shells
            .iter()
            .map(|shell| (&shell.id, &shell.region))
            .collect();
        let regions: std::collections::HashMap<_, _> = geometry
            .regions
            .iter()
            .map(|region| (&region.id, &region.body))
            .collect();
        let with_faces: std::collections::HashSet<_> = geometry
            .faces
            .iter()
            .filter_map(|face| {
                shells
                    .get(&face.shell)
                    .and_then(|region| regions.get(region))
            })
            .collect();
        let solids = geometry
            .bodies
            .iter()
            .filter(|body| body.kind == BodyKind::Solid && with_faces.contains(&&body.id))
            .count();
        let sheets = geometry
            .bodies
            .iter()
            .filter(|body| {
                matches!(body.kind, BodyKind::Sheet | BodyKind::General)
                    && with_faces.contains(&&body.id)
            })
            .count();
        Self {
            name: model.name.clone(),
            faces: geometry.faces.len() as u64,
            unread_faces: geometry
                .faces
                .iter()
                .filter(|face| unread_surfaces.contains(&face.surface))
                .count() as u64,
            unread_edges: geometry
                .edges
                .iter()
                .filter(|edge| {
                    edge.curve()
                        .is_some_and(|curve| unread_curves.contains(curve))
                })
                .count() as u64,
            solids: solids as u64,
            bodies: solids.saturating_add(sheets) as u64,
            volume: stated_volume(model),
        }
    }

    /// A record of this part with nothing missing yet.
    fn record(&self) -> MissingGeometry {
        MissingGeometry {
            name: self.name.clone(),
            faces: self.faces,
            solids: self.solids,
            bodies: self.bodies,
            ..MissingGeometry::default()
        }
    }
}

/// The volume the source states for all its solids together. Any other statement (of some
/// bodies, or of an earlier state) is not comparable.
fn stated_volume(model: &Model) -> Option<f64> {
    let mut volumes = model
        .ir
        .model
        .declared_measures
        .iter()
        .filter_map(|measure| {
            let DeclaredQuantity::Volume { value } = &measure.quantity else {
                return None;
            };
            let whole = match &measure.target {
                DeclaredTarget::Bodies { bodies } => model
                    .ir
                    .geometry
                    .bodies
                    .iter()
                    .filter(|body| body.kind == BodyKind::Solid)
                    .all(|body| bodies.contains(&body.id)),
                DeclaredTarget::Definition { .. } => model.ir.model.product_definitions.len() == 1,
                _ => false,
            };
            whole.then(|| value.get())
        });
    let volume = volumes.next()?;
    (volumes.next().is_none() && volume > 0.0).then_some(volume)
}

/// Records what is already known to be missing when the part is written: faces whose surface
/// was not read, and `open` solids written as open surfaces. SolidCraft's own measure
/// replaces this when it opens the part.
pub(crate) fn written(model: &Model, open: usize, report: &mut Report) {
    let source = Source::of(model);
    let count = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    if source.unread_faces > 0 {
        report.push_coded_at(
            Stage::Write,
            Severity::Degraded,
            GEOMETRY,
            "geometry/faces-not-read",
            format!(
                "{} of \"{}\" could not be read yet and {} left out",
                count(source.unread_faces, "face", "faces"),
                source.name,
                if source.unread_faces == 1 {
                    "is"
                } else {
                    "are"
                },
            ),
        );
    }
    if source.unread_edges > 0 {
        report.push_coded_at(
            Stage::Write,
            Severity::Degraded,
            GEOMETRY,
            "geometry/edges-not-read",
            format!(
                "{} of \"{}\" could not be read yet",
                count(
                    source.unread_edges,
                    "edge has a curve that",
                    "edges have a curve that"
                ),
                source.name,
            ),
        );
    }
    if source.unread_faces > 0 || open > 0 {
        report.record_missing_geometry(MissingGeometry {
            faces_missing: source.unread_faces,
            open_solids: open as u64,
            ..source.record()
        });
    }
}

/// Records the part as SolidCraft opens it: what is missing, or that nothing is.
pub(crate) fn opened(model: &Model, opened: &Opened, report: &mut Report) {
    report.record_missing_geometry(judge(&Source::of(model), opened));
}

/// Records that SolidCraft did not open the part, so what was read is all there is to go by.
pub(crate) fn unchecked(model: &Model, report: &mut Report) {
    let source = Source::of(model);
    let record = source.record();
    let known = report
        .missing_geometry()
        .find(|known| known.same_part(&record))
        .cloned();
    if known.is_none() && source.unread_faces == 0 && source.unread_edges == 0 {
        return;
    }
    let known = known.unwrap_or(record);
    report.record_missing_geometry(MissingGeometry {
        faces_missing: known.faces_missing.max(source.unread_faces),
        edges_unread: source.unread_edges,
        unchecked: true,
        ..known
    });
}

/// Records a part that is left out of its assembly with all its bodies.
pub(crate) fn left_out(part: &Model, report: &mut Report) {
    let source = Source::of(part);
    // A part with no faces (a sketch or profile only) has no geometry to miss.
    if source.bodies == 0 && source.faces == 0 {
        return;
    }
    report.record_missing_geometry(MissingGeometry {
        bodies_missing: source.bodies.max(1),
        bodies: source.bodies.max(1),
        ..source.record()
    });
}

/// Whether an assembly's parts need a look one by one: something is known to be missing, or
/// the opened design has a body without a volume that is not one of its `sheets`, or fewer
/// bodies than its distinct `parts` hold.
pub(crate) fn parts_in_doubt(
    parts: &[&Model],
    sheets: usize,
    opened: &Opened,
    report: &Report,
) -> bool {
    let bodies = parts.iter().fold(0u64, |total, part| {
        let expected = crate::expected_bodies(part);
        total.saturating_add(expected.solids.saturating_add(expected.sheets) as u64)
    });
    report.missing_geometry().next().is_some()
        || opened.omitted
        || opened.bodies.saturating_sub(opened.with_volume) > sheets as u64
        || opened.bodies < bodies
}

fn judge(source: &Source, opened: &Opened) -> MissingGeometry {
    let bodies_missing = source.bodies.saturating_sub(opened.bodies);
    let without_volume = source
        .solids
        .saturating_sub(opened.with_volume)
        // A body that is missing has no volume either; it is counted once.
        .saturating_sub(bodies_missing);
    let no_volume = opened.closed_without_volume.min(without_volume);
    let short = opened
        .faces
        .map_or(0, |faces| source.faces.saturating_sub(faces));
    let solids_whole = bodies_missing == 0 && without_volume == 0;
    let volume_matches = source.volume.map(|stated| {
        (opened.volume - stated).abs() <= crate::VOLUME_TOLERANCE * stated.max(opened.volume)
    });
    let complete = solids_whole
        && (volume_matches == Some(true)
            // Every face was read and every solid closes: SolidCraft merged faces that share
            // a surface.
            || (volume_matches.is_none() && source.unread_faces == 0 && !opened.omitted)
            || (opened.faces.is_some() && short == 0));
    if complete {
        return source.record();
    }
    MissingGeometry {
        faces_missing: short.max(source.unread_faces),
        open_solids: without_volume.saturating_sub(no_volume),
        no_volume,
        bodies_missing,
        ..source.record()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Source {
        Source {
            name: "Cover".to_owned(),
            faces: 27,
            solids: 1,
            bodies: 1,
            ..Source::default()
        }
    }

    fn solid(faces: u64) -> Opened {
        Opened {
            bodies: 1,
            with_volume: 1,
            closed_without_volume: 0,
            faces: Some(faces),
            volume: 1000.0,
            omitted: false,
            empty: 0,
        }
    }

    fn message(source: &Source, opened: &Opened) -> Option<String> {
        let found = judge(source, opened);
        (!found.is_none()).then(|| found.message())
    }

    #[test]
    fn a_solid_that_opens_as_a_surface_names_its_missing_faces() {
        let source = Source {
            unread_faces: 4,
            ..source()
        };
        let opened = Opened {
            with_volume: 0,
            volume: 0.0,
            ..solid(22)
        };
        assert_eq!(
            message(&source, &opened).as_deref(),
            Some("5 of 27 faces are missing from \"Cover\"; it opens as an open surface, not a solid.")
        );
    }

    #[test]
    fn an_open_solid_with_every_face_is_still_incomplete() {
        let opened = Opened {
            with_volume: 0,
            ..solid(27)
        };
        assert_eq!(
            message(&source(), &opened).as_deref(),
            Some("\"Cover\" opens as an open surface, not a solid.")
        );
    }

    #[test]
    fn a_closed_solid_without_a_volume_is_incomplete() {
        let opened = Opened {
            with_volume: 0,
            closed_without_volume: 1,
            ..solid(27)
        };
        assert_eq!(
            message(&source(), &opened).as_deref(),
            Some("SolidCraft can't measure a volume for \"Cover\", so it isn't a complete solid.")
        );
    }

    #[test]
    fn a_missing_body_is_incomplete() {
        let source = Source {
            solids: 3,
            bodies: 3,
            ..source()
        };
        let opened = Opened {
            bodies: 2,
            with_volume: 2,
            ..solid(27)
        };
        assert_eq!(
            message(&source, &opened).as_deref(),
            Some("1 of 3 bodies is missing from \"Cover\".")
        );
    }

    #[test]
    fn merged_faces_of_a_closed_solid_are_not_missing() {
        assert_eq!(message(&source(), &solid(20)), None);
        // Even with a face that was not read, when the volume is the one the source states.
        let stated = Source {
            unread_faces: 1,
            volume: Some(1000.0),
            ..source()
        };
        assert_eq!(message(&stated, &solid(26)), None);
    }

    #[test]
    fn fewer_faces_without_a_matching_volume_are_missing() {
        let unread = Source {
            unread_faces: 2,
            ..source()
        };
        let expected = Some("2 of 27 faces are missing from \"Cover\".");
        assert_eq!(message(&unread, &solid(25)).as_deref(), expected);
        let stated = Source {
            volume: Some(1200.0),
            ..source()
        };
        assert_eq!(message(&stated, &solid(25)).as_deref(), expected);
    }

    #[test]
    fn faces_that_solidcraft_leaves_out_are_missing_however_the_rest_closes() {
        let opened = Opened {
            omitted: true,
            ..solid(25)
        };
        assert_eq!(
            message(&source(), &opened).as_deref(),
            Some("2 of 27 faces are missing from \"Cover\".")
        );
    }

    #[test]
    fn unread_geometry_that_nothing_checked_is_incomplete() {
        let record = MissingGeometry {
            edges_unread: 2,
            unchecked: true,
            ..source().record()
        };
        assert_eq!(
            record.message(),
            "2 edges of \"Cover\" are incomplete: we can't read their curves yet; SolidCraft didn't check the result."
        );
    }

    #[test]
    fn surfaces_need_no_volume() {
        let sheets = Source {
            solids: 0,
            ..source()
        };
        let opened = Opened {
            with_volume: 0,
            volume: 0.0,
            ..solid(27)
        };
        assert_eq!(message(&sheets, &opened), None);
    }

    #[test]
    fn several_solids_count_the_open_ones() {
        let source = Source {
            solids: 3,
            bodies: 3,
            faces: 135,
            unread_faces: 47,
            ..source()
        };
        let opened = Opened {
            bodies: 2,
            with_volume: 0,
            faces: Some(74),
            volume: 0.0,
            ..solid(74)
        };
        assert_eq!(
            message(&source, &opened).as_deref(),
            Some("1 of 3 bodies is missing from \"Cover\"; 61 of 135 faces are missing; 2 of its 3 solids open as open surfaces.")
        );
    }

    #[test]
    fn the_check_replaces_what_was_known_while_writing() {
        let mut report = Report::default();
        let known = |faces_missing, unchecked| MissingGeometry {
            faces_missing,
            unchecked,
            ..source().record()
        };
        report.record_missing_geometry(known(4, false));
        assert_eq!(report.missing_geometry().count(), 1);
        // No check adds its note and keeps what was known.
        report.record_missing_geometry(known(4, true));
        assert_eq!(
            report.missing_geometry_message().as_deref(),
            Some("4 of 27 faces are missing from \"Cover\"; SolidCraft didn't check the result.")
        );
        report.record_missing_geometry(source().record());
        assert_eq!(report.missing_geometry_message(), None);
        assert_eq!(report.incomplete_message(), None);
    }
}
