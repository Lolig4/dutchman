//! What a decoded model holds, listed without converting it: its bodies, its parameters, and
//! which timeline features the source suppresses. Everything here is read from CADIR as
//! cadmpeg reports it; nothing is measured, mapped or written.

use std::collections::BTreeSet;

use cadmpeg_ir::topology::BodyKind;

use crate::Model;

/// One body of the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyEntry {
    /// Its name in the source, when it has one.
    pub name: Option<String>,
    /// `solid`, `sheet`, `wire` or `general` (mixed-dimensional topology).
    pub kind: &'static str,
    /// The source hides it.
    pub hidden: bool,
}

/// A parameter's evaluated value, in the unit [`ParameterEntry::unit`] names.
#[derive(Clone, Debug, PartialEq)]
pub enum ParameterAmount {
    Number(f64),
    Integer(i64),
    Boolean(bool),
    Text(String),
}

/// One design parameter of the model.
#[derive(Clone, Debug, PartialEq)]
pub struct ParameterEntry {
    /// Its name in the source.
    pub name: String,
    /// Its evaluated value, when the source stores one.
    pub value: Option<ParameterAmount>,
    /// `mm` for a length, `deg` for an angle, `None` for a plain number, a count, a flag or text.
    pub unit: Option<&'static str>,
    /// The source's expression or literal text, as written there.
    pub expression: String,
    /// The name of the feature it belongs to, `None` for a design (user) parameter.
    pub feature: Option<String>,
}

/// The model's own bodies, in the order the model holds them.
pub fn bodies(model: &Model) -> Vec<BodyEntry> {
    model
        .ir
        .geometry
        .bodies
        .iter()
        .map(|body| BodyEntry {
            name: body.name.clone(),
            kind: match body.kind {
                BodyKind::Solid => "solid",
                BodyKind::Sheet => "sheet",
                BodyKind::Wire => "wire",
                BodyKind::General => "general",
            },
            hidden: body.visible == Some(false),
        })
        .collect()
}

/// The product definitions that state a design scope, in arena order.
fn scopes(view: &crate::ir_read::ReadView) -> Vec<String> {
    view.design()
        .rows("scopes")
        .iter()
        .filter_map(|row| row.get("definition").and_then(|d| d.as_str()))
        .map(str::to_owned)
        .collect()
}

/// The model's parameters, read through the design layer: each scope's design parameters first,
/// then each feature's, in source order. A scope the design layer cannot state completely
/// contributes no parameters.
pub fn parameters(model: &Model) -> Vec<ParameterEntry> {
    let Ok(view) = crate::ir_read::ReadView::new(&model.ir) else {
        return Vec::new();
    };
    scopes(&view)
        .iter()
        .flat_map(|definition| {
            crate::design_history::parameters_read(&view, definition)
                .into_iter()
                .map(|parameter| parameter.entry)
        })
        .collect()
}

/// The timeline ordinals of the features the source suppresses, read through the design layer.
pub fn suppressed(model: &Model) -> BTreeSet<u64> {
    let Ok(view) = crate::ir_read::ReadView::new(&model.ir) else {
        return BTreeSet::new();
    };
    let mut out = BTreeSet::new();
    for definition in scopes(&view) {
        for timeline in crate::design_history::timeline_read(&view, &definition) {
            for (ordinal, id) in timeline.members.iter().enumerate() {
                let flagged = view
                    .design()
                    .rows("features")
                    .iter()
                    .find(|row| row.get("id").and_then(|v| v.as_str()) == Some(id))
                    .and_then(|row| row.get("suppressed"))
                    .and_then(crate::design_history::literal_bool);
                if flagged == Some(true) {
                    out.insert(ordinal as u64);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Format, Report};

    #[test]
    fn the_cube_is_one_solid_with_no_parameters() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/generated_unit_cube.f3d");
        let model = crate::read(Format::FusionArchive, &path, &mut Report::default()).unwrap();
        let listed = bodies(&model);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].kind, "solid");
        assert!(!listed[0].hidden);
        assert!(parameters(&model).is_empty());
        assert!(suppressed(&model).is_empty());
    }
}
