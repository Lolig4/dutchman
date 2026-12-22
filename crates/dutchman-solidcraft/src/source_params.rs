//! The design parameters of a model as the parameter mapper reads them: one record each, with
//! the source's expression text and evaluated value, taken from the design layer.

use std::collections::{BTreeMap, BTreeSet};

use dutchman_core::contents::ParameterAmount;
use dutchman_core::Model;

/// An identity, as text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Id(String);

impl Id {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A finite number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Real(f64);

impl Real {
    pub(crate) fn get(self) -> f64 {
        self.0
    }
}

/// An evaluated value: lengths in millimeters, angles in radians.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ParameterValue {
    Length(Real),
    Angle(Real),
    Real(Real),
    Integer(i64),
    Boolean(bool),
    String(String),
}

/// The property of a length or angle that states neither a unit nor a value.
pub(crate) const UNIT_MISSING: &str = "unit_missing";

/// One design parameter.
#[derive(Clone, Debug)]
pub(crate) struct DesignParameter {
    pub(crate) id: Id,
    /// The feature that owns it; `None` for a design (user) parameter.
    pub(crate) owner: Option<Id>,
    /// The name of the owning feature, when it has one.
    pub(crate) owner_name: Option<String>,
    pub(crate) ordinal: u32,
    /// The A1 address of the spreadsheet cell the parameter holds, when it is one.
    pub(crate) cell: Option<String>,
    pub(crate) name: String,
    pub(crate) expression: String,
    pub(crate) value: Option<ParameterValue>,
    /// The parameters its expression names, by identity. The design layer keeps the resolved
    /// reference, not the spelling, so the expression is spelled by the name of what it names.
    pub(crate) dependencies: Vec<Id>,
    pub(crate) properties: BTreeMap<String, String>,
}

/// The model's design parameters, in the order the design layer states them.
pub(crate) fn of(model: &Model) -> Vec<DesignParameter> {
    joined(design(model), onshape(model))
}

/// The parameters of both sources. The features the Onshape reader mapped name its rows, so a
/// row replaces the design's record of the same parameter.
fn joined(mut design: Vec<DesignParameter>, rows: Vec<DesignParameter>) -> Vec<DesignParameter> {
    let stated: BTreeSet<&str> = rows.iter().map(|row| row.id.as_str()).collect();
    design.retain(|parameter| !stated.contains(parameter.id.as_str()));
    design.extend(rows);
    design
}

/// The parameters an Onshape bundle's variables and sketch dimensions state, which the reader
/// keeps with its model-history rows.
fn onshape(model: &Model) -> Vec<DesignParameter> {
    let rows = crate::onshape_rows::rows(model, "parameters");
    if rows.is_empty() {
        return Vec::new();
    }
    let names: BTreeMap<String, String> = crate::onshape_rows::rows(model, "features")
        .iter()
        .filter_map(|feature| {
            Some((
                feature.get("id")?.as_str()?.to_owned(),
                feature.get("name")?.as_str()?.to_owned(),
            ))
        })
        .collect();
    rows.iter()
        .filter_map(|row| {
            let id = row.get("id")?.as_str()?.to_owned();
            let owner = row.get("owner").and_then(|v| v.as_str()).map(str::to_owned);
            let amount = row.pointer("/value/value")?.as_f64()?;
            let value = match row.pointer("/value/kind")?.as_str()? {
                "length" => ParameterValue::Length(Real(amount)),
                "angle" => ParameterValue::Angle(Real(amount)),
                _ => ParameterValue::Real(Real(amount)),
            };
            Some(DesignParameter {
                owner_name: owner.as_ref().and_then(|owner| names.get(owner).cloned()),
                owner: owner.map(Id),
                id: Id(id),
                ordinal: u32::try_from(row.get("ordinal")?.as_u64()?).unwrap_or(u32::MAX),
                // An Onshape variable is never a spreadsheet cell.
                cell: None,
                name: row.get("name")?.as_str()?.to_owned(),
                expression: row.get("expression")?.as_str()?.to_owned(),
                value: Some(value),
                dependencies: row
                    .get("dependencies")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str())
                    .map(|v| Id(v.to_owned()))
                    .collect(),
                properties: row
                    .get("properties")
                    .and_then(|v| v.as_object())
                    .into_iter()
                    .flatten()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .collect(),
            })
        })
        .collect()
}

fn design(model: &Model) -> Vec<DesignParameter> {
    dutchman_core::design_history::parameters(&model.ir)
        .into_iter()
        .enumerate()
        .map(|(ordinal, parameter)| {
            let entry = parameter.entry;
            let value = entry.value.map(|amount| match (amount, entry.unit) {
                (ParameterAmount::Number(n), Some("mm")) => ParameterValue::Length(Real(n)),
                (ParameterAmount::Number(n), Some("rad")) => ParameterValue::Angle(Real(n)),
                (ParameterAmount::Number(n), Some("deg")) => {
                    ParameterValue::Angle(Real(n.to_radians()))
                }
                (ParameterAmount::Number(n), _) => ParameterValue::Real(Real(n)),
                (ParameterAmount::Integer(n), _) => ParameterValue::Integer(n),
                (ParameterAmount::Boolean(b), _) => ParameterValue::Boolean(b),
                (ParameterAmount::Text(t), _) => ParameterValue::String(t),
            });
            let retain_without_sketches =
                parameter.owner.is_none() && parameter.retain_without_sketches;
            let unit_missing = parameter.unit_missing;
            DesignParameter {
                id: Id(parameter.id),
                owner: parameter.owner.map(Id),
                owner_name: entry.feature,
                ordinal: u32::try_from(ordinal).unwrap_or(u32::MAX),
                cell: parameter.cell,
                name: entry.name,
                expression: entry.expression,
                value,
                dependencies: parameter.dependencies.into_iter().map(Id).collect(),
                properties: {
                    let mut properties = BTreeMap::new();
                    if let Some(unit) = parameter.display_unit {
                        properties.insert("display_unit".to_owned(), unit.to_owned());
                    }
                    if retain_without_sketches {
                        properties.insert("retain_without_sketches".to_owned(), "true".to_owned());
                    }
                    if unit_missing {
                        properties.insert(UNIT_MISSING.to_owned(), "true".to_owned());
                    }
                    properties
                },
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use crate::testing::{cube, design_parameter, designed, Amount};

    #[test]
    fn undeclared_angles_keep_their_type_and_canonical_display() {
        let mut row = design_parameter(1, Some("turn"), "", Amount::Angle(90.0), None);
        row.as_object_mut().unwrap().remove("unit");
        let model = designed(cube(), vec![], vec![row], vec![]);
        let parameters = of(&model);
        assert_eq!(parameters.len(), 1);
        assert_eq!(
            parameters[0].value,
            Some(ParameterValue::Angle(Real(std::f64::consts::FRAC_PI_2)))
        );
        assert_eq!(
            parameters[0]
                .properties
                .get("display_unit")
                .map(String::as_str),
            Some("rad")
        );
    }

    #[test]
    fn a_parameter_both_sources_state_is_listed_once() {
        let of = |rows: Vec<(u32, &str)>| {
            let rows = rows
                .into_iter()
                .map(|(key, text)| {
                    design_parameter(key, Some(text), text, Amount::Length(1.0), None)
                })
                .collect();
            design(&designed(cube(), vec![], rows, vec![]))
        };
        let joined = joined(
            of(vec![(1, "count"), (2, "len")]),
            of(vec![(2, "len"), (3, "wid")]),
        );
        let names: Vec<&str> = joined.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["count", "len", "wid"]);
    }
}
