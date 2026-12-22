//! SolidCraft's Corner Join (`sheet_corner_join`): how two adjacent edge flanges meet at a
//! corner, as a butt joint with a gap or as a partial or full overlap. Written from a typed
//! corner seam whose every field is known; anything missing or assumed is refused.
//!
//! TODO: nothing hands this a seam yet. The pinned cadmpeg does not type an Inventor Corner
//! Seam, so such a feature still stops history as "native is not mapped yet". When cadmpeg
//! types it, build a [`CornerSeam`] from the sheet-metal operation labeled
//! `inventor:SheetMetalCornerSeam`, and set `assumed` whenever the conversion reports
//! `feature.corner-seam-controls-assumed` or `feature.corner-seam-gap-measure-assumed`. Inventor's
//! plain overlap/no-overlap choice also has no partial or full overlap length to say which
//! SolidCraft kind it is; that must be established before it is mapped. A mitred seam has no
//! SolidCraft kind yet.

#![cfg_attr(not(test), allow(dead_code))]

use serde_json::{json, Value};

use super::{name, Context};
use crate::VersionGate;

/// How the two flanges meet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum SeamKind {
    /// The flange edges meet with the gap between them.
    Butt,
    /// The covering flange covers `overlap` mm of the other's thickness.
    PartialOverlap,
    /// The covering flange covers the other's whole thickness.
    FullOverlap,
}

/// The corner relief shape of a SolidCraft sheet rule (`corner_relief_shape`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum CornerRelief {
    Notch,
    Round,
    Rectangular,
    Tear,
}

impl CornerRelief {
    /// The rule's value for this shape.
    pub(super) fn schema_name(self) -> &'static str {
        match self {
            Self::Notch => "notch",
            Self::Round => "round",
            Self::Rectangular => "rectangular",
            Self::Tear => "tear",
        }
    }
}

/// A corner seam as the writer needs it. A field left `None`, or `assumed`, is refused.
#[derive(Clone, Debug, Default)]
pub(super) struct CornerSeam {
    /// The central edge name (`<face>|<face>`) of the flange that covers the other.
    pub(super) covering: Option<String>,
    /// The central edge name of the covered flange.
    pub(super) covered: Option<String>,
    pub(super) kind: Option<SeamKind>,
    /// The overlap length in mm; required for a partial overlap only.
    pub(super) overlap: Option<f64>,
    /// The clearance between the flanges in mm.
    pub(super) gap: Option<f64>,
    pub(super) relief: Option<CornerRelief>,
    /// Whether the source reports any of these controls as assumed rather than read.
    pub(super) assumed: bool,
}

impl SeamKind {
    fn schema_name(self) -> &'static str {
        match self {
            Self::Butt => "butt",
            Self::PartialOverlap => "partial_overlap",
            Self::FullOverlap => "full_overlap",
        }
    }
}

fn rim(value: &Option<String>, what: &str) -> Result<String, String> {
    let text = value.as_deref().ok_or_else(|| {
        format!("its {what} flange edge is not given, so a corner seam is not supported yet")
    })?;
    let parts: Vec<&str> = text.split('|').collect();
    if parts.len() < 2 || parts.iter().any(|part| part.is_empty()) {
        return Err(format!(
            "its {what} flange edge is not a central edge name, so a corner seam is not supported yet"
        ));
    }
    Ok(text.to_owned())
}

fn millimetres(value: Option<f64>, what: &str) -> Result<f64, String> {
    value
        .filter(|v| v.is_finite() && *v >= 0.0)
        .ok_or_else(|| format!("its {what} is not given, so a corner seam is not supported yet"))
}

/// Maps `seam` to a SolidCraft corner join, or says why it cannot be.
pub(super) fn corner_join(
    feature: &Value,
    seam: &CornerSeam,
    ctx: &mut Context,
) -> Result<Value, String> {
    if seam.assumed {
        return Err(
            "its corner seam controls are assumed, not read, so a corner seam is not supported yet"
                .to_owned(),
        );
    }
    if !VersionGate::CornerJoin.supported(ctx.target_version) {
        return Err(
            "Corner Join needs SolidCraft 0.60.0 or newer; choose a newer target to keep this feature editable".to_owned(),
        );
    }
    let covering = rim(&seam.covering, "covering")?;
    let covered = rim(&seam.covered, "covered")?;
    if covering == covered {
        return Err(
            "its seam names one flange edge twice, so a corner seam is not supported yet"
                .to_owned(),
        );
    }
    let kind = seam
        .kind
        .ok_or("its seam kind is not given, so a corner seam is not supported yet")?;
    let gap = millimetres(seam.gap, "corner gap")?;
    seam.relief
        .ok_or("its corner relief shape is not given, so a corner seam is not supported yet")?;
    let overlap = match kind {
        SeamKind::PartialOverlap => Some(
            millimetres(seam.overlap, "overlap length")
                .ok()
                .filter(|v| *v > 0.0)
                .ok_or("its overlap length is not given, so a corner seam is not supported yet")?,
        ),
        SeamKind::Butt | SeamKind::FullOverlap => None,
    };
    if !ctx.builds {
        return Err("no earlier feature builds the sheet whose corner it joins".to_owned());
    }
    let id = ctx.id();
    let mut out = json!({
        "id": id,
        "name": name(feature).map(str::to_owned).unwrap_or_else(|| format!("CornerJoin{id}")),
        "type": "sheet_corner_join",
        "suppressed": false,
        "covering": covering,
        "covered": covered,
        "kind": kind.schema_name(),
        "gap": format!("{gap} mm"),
    });
    if let (Some(length), Some(fields)) = (overlap, out.as_object_mut()) {
        fields.insert("overlap".to_owned(), json!(format!("{length} mm")));
    }
    Ok(out)
}

/// `rule` with its corner relief shape set to `relief`.
pub(super) fn with_relief(mut rule: Value, relief: CornerRelief) -> Value {
    if let Some(fields) = rule.as_object_mut() {
        fields.insert(
            "corner_relief_shape".to_owned(),
            json!(relief.schema_name()),
        );
    }
    rule
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::SolidCraftVersion;

    fn seam() -> CornerSeam {
        CornerSeam {
            covering: Some("top|side".to_owned()),
            covered: Some("top|front".to_owned()),
            kind: Some(SeamKind::Butt),
            overlap: None,
            gap: Some(0.5),
            relief: Some(CornerRelief::Round),
            assumed: false,
        }
    }

    fn map(seam: &CornerSeam, target: SolidCraftVersion, builds: bool) -> Result<Value, String> {
        let model = json!({});
        let mut ctx = Context::new(&model);
        ctx.target_version = target;
        ctx.builds = builds;
        corner_join(&json!({"name": "Seam"}), seam, &mut ctx)
    }

    fn newest() -> SolidCraftVersion {
        SolidCraftVersion::V0_60_0
    }

    #[test]
    fn a_complete_seam_still_refuses_an_older_target() {
        let error = map(&seam(), SolidCraftVersion::V0_52_0, true).unwrap_err();
        assert!(
            error.contains("Corner Join needs SolidCraft 0.60.0"),
            "{error}"
        );
    }

    #[test]
    fn a_butt_seam_writes_its_gap() {
        let out = map(&seam(), newest(), true).unwrap();
        assert_eq!(
            out,
            json!({"id": 1, "name": "Seam", "type": "sheet_corner_join", "suppressed": false,
                "covering": "top|side", "covered": "top|front", "kind": "butt", "gap": "0.5 mm"})
        );
    }

    #[test]
    fn an_overlap_seam_writes_kind_gap_and_length() {
        let partial = CornerSeam {
            kind: Some(SeamKind::PartialOverlap),
            overlap: Some(1.25),
            ..seam()
        };
        let out = map(&partial, newest(), true).unwrap();
        assert_eq!(out["kind"], "partial_overlap");
        assert_eq!(out["overlap"], "1.25 mm");
        assert_eq!(out["gap"], "0.5 mm");
        let full = CornerSeam {
            kind: Some(SeamKind::FullOverlap),
            overlap: Some(9.0),
            ..seam()
        };
        let out = map(&full, newest(), true).unwrap();
        assert_eq!(out["kind"], "full_overlap");
        assert!(out.get("overlap").is_none());
    }

    #[test]
    fn the_writer_needs_a_release_with_corner_join() {
        assert!(map(&seam(), SolidCraftVersion::V0_60_0, true).is_ok());
        let err = map(&seam(), SolidCraftVersion::V0_50_0, true).unwrap_err();
        assert!(err.contains("Corner Join needs SolidCraft 0.60.0"), "{err}");
    }

    #[test]
    fn a_missing_or_assumed_field_is_refused() {
        let cases = [
            CornerSeam {
                covering: None,
                ..seam()
            },
            CornerSeam {
                covered: None,
                ..seam()
            },
            CornerSeam {
                covered: Some("flat".to_owned()),
                ..seam()
            },
            CornerSeam {
                covered: seam().covering,
                ..seam()
            },
            CornerSeam {
                kind: None,
                ..seam()
            },
            CornerSeam {
                gap: None,
                ..seam()
            },
            CornerSeam {
                gap: Some(-1.0),
                ..seam()
            },
            CornerSeam {
                relief: None,
                ..seam()
            },
            CornerSeam {
                kind: Some(SeamKind::PartialOverlap),
                overlap: None,
                ..seam()
            },
            CornerSeam {
                kind: Some(SeamKind::PartialOverlap),
                overlap: Some(0.0),
                ..seam()
            },
            CornerSeam {
                assumed: true,
                ..seam()
            },
        ];
        for case in cases {
            let err = map(&case, newest(), true).unwrap_err();
            assert!(err.contains("not supported yet"), "{case:?}: {err}");
        }
        let err = map(&seam(), newest(), false).unwrap_err();
        assert!(err.contains("no earlier feature builds"), "{err}");
    }

    #[test]
    fn the_rule_takes_the_relief_shape() {
        let rule = super::super::sheet::rule("r", 2.0, None, None, None, None, false);
        assert_eq!(rule["corner_relief_shape"], "notch");
        for (relief, shape) in [
            (CornerRelief::Notch, "notch"),
            (CornerRelief::Round, "round"),
            (CornerRelief::Rectangular, "rectangular"),
            (CornerRelief::Tear, "tear"),
        ] {
            assert_eq!(
                with_relief(rule.clone(), relief)["corner_relief_shape"],
                shape
            );
        }
    }
}
