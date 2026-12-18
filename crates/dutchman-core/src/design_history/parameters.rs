//! Complete parameter reads, and the binding of a dimension to a parameter's resolved value
//! for the projection ([`Binder`]). Only the binding is called by the projection; the scoped
//! [`read`] is not called by a converter yet.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use cadmpeg_ir::design::units::{Quantity, Unit, ValueKind};
use serde_json::Value;

use crate::contents::{ParameterAmount, ParameterEntry};
use crate::ir_read::{Fallback, ReadView, Scope, ScopeRead, Source};

use super::json::{kind, payload, text};

const MAX_RECORDS: usize = 100_000;
const MAX_TEXT: usize = 65_536;

/// Identity stays separate from display names: two owners may both have `width`.
#[derive(Debug, PartialEq)]
pub struct Parameter {
    pub id: String,
    pub owner: Option<String>,
    pub entry: ParameterEntry,
}

pub(crate) fn read(
    view: &ReadView,
    definition: &str,
    legacy: impl FnOnce(Scope<'_>) -> Vec<Parameter>,
) -> ScopeRead<Parameter, String> {
    view.read_design_first(definition, legacy, |scope, record| {
        if record.get("active_configuration").is_some() {
            return Err("parameter configuration overrides are not supported yet".into());
        }
        let timeline = super::timeline::scoped::read(view, definition, |_| Vec::new());
        if timeline.source != Source::Design && timeline.fallback != Some(Fallback::EmptyDesign) {
            return Err(format!(
                "parameter owner order is not established: {:?}",
                timeline.fallback
            ));
        }
        let members: Vec<_> = timeline.rows.iter().flat_map(|row| &row.members).collect();
        complete(scope, &members)
    })
}

fn complete(scope: Scope<'_>, members: &[&String]) -> Result<Vec<Parameter>, String> {
    let rows = scope.design.rows("parameters");
    if rows.len() > MAX_RECORDS || scope.design.rows("features").len() > MAX_RECORDS {
        return Err("the design has too many parameter records".into());
    }
    // Index once: a scope may hold many parameters and features.
    let mut ranks = BTreeMap::new();
    for (index, member) in members.iter().enumerate() {
        ranks.entry(member.as_str()).or_insert(index);
    }
    let mut features: BTreeMap<&str, (usize, Option<&str>)> = BTreeMap::new();
    for feature in scope.design.rows("features") {
        if let Some(id) = text(feature, "id") {
            let entry = features.entry(id).or_insert((0, text(feature, "name")));
            entry.0 = entry.0.saturating_add(1);
        }
    }
    let mut ids = BTreeSet::new();
    let mut positions = BTreeSet::new();
    let mut ordered = Vec::new();
    for row in rows {
        let id = text(row, "id").ok_or("a parameter has no id")?;
        if !ids.insert(id) {
            return Err(format!("the parameter id {id} is repeated"));
        }
        let definition = text(row, "scope").ok_or("a parameter has no scope")?;
        if definition != scope.definition {
            continue;
        }
        let owner = match row.get("owner") {
            None => None,
            Some(value) if kind(value) == Some("feature") => Some(
                payload(value)
                    .as_str()
                    .ok_or("a parameter owner has no id")?,
            ),
            Some(_) => return Err("this parameter owner kind is not supported yet".into()),
        };
        let rank = match owner {
            None => 0,
            Some(id) => ranks
                .get(id)
                .and_then(|index| index.checked_add(1))
                .ok_or_else(|| format!("the parameter owner {id} is outside the scope"))?,
        };
        let position = row
            .get("position")
            .and_then(Value::as_u64)
            .ok_or("a parameter's source position is not stated")?;
        if !positions.insert((rank, position)) {
            return Err("parameter positions within an owner are ambiguous".into());
        }
        ordered.push((rank, position, row, owner));
    }
    ordered.sort_by_key(|(rank, position, _, _)| (*rank, *position));
    let mut out = Vec::new();
    for (_, _, row, owner) in ordered {
        let feature = match owner {
            None => None,
            Some(id) => match features.get(id) {
                None => return Err("a parameter's feature is missing".into()),
                Some((count, _)) if *count > 1 => {
                    return Err(format!("the parameter owner {id} is ambiguous"));
                }
                Some((_, name)) => name.map(str::to_owned),
            },
        };
        let name = text(row, "name").ok_or("an unnamed parameter is not supported yet")?;
        if name.len() > MAX_TEXT {
            return Err("a parameter name is too long".into());
        }
        let (value, unit) = amount(row)?;
        let definition = row
            .get("definition")
            .ok_or("a parameter has no definition")?;
        let expression = match kind(definition) {
            Some("expression") => expression(payload(definition))?,
            Some("driven" | "unset") => String::new(),
            _ => return Err("this parameter definition is not supported yet".into()),
        };
        out.push(Parameter {
            id: text(row, "id").ok_or("a parameter has no id")?.into(),
            owner: owner.map(str::to_owned),
            entry: ParameterEntry {
                name: name.into(),
                value,
                unit,
                expression,
                feature,
            },
        });
    }
    Ok(out)
}

fn amount(row: &Value) -> Result<(Option<ParameterAmount>, Option<&'static str>), String> {
    let declared: ValueKind = serde_json::from_value(
        row.get("kind")
            .cloned()
            .ok_or("a parameter has no quantity kind")?,
    )
    .map_err(|e| e.to_string())?;
    if row
        .get("unit")
        .and_then(Value::as_array)
        .is_some_and(|unit| unit.len() > 16)
    {
        return Err("a parameter unit has too many factors".into());
    }
    let unit: Option<Unit> = row
        .get("unit")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?;
    let display = match declared {
        ValueKind::Quantity(quantity) => {
            let unit = unit.ok_or("a quantity parameter has no unit")?;
            if unit.0.len() > 16 {
                return Err("a parameter unit has too many factors".into());
            }
            // Admit the simple dimensions legacy readers represent; composite units fall back.
            let matches = if quantity == Quantity::REAL {
                unit.0.is_empty()
            } else {
                unit.0.len() == 1
                    && unit.0.first().is_some_and(|factor| {
                        factor.power.get() == 1 && factor.symbol.canonical().1 == quantity
                    })
            };
            if !matches {
                return Err("a parameter unit does not match its quantity".into());
            }
            if quantity == Quantity::LENGTH {
                Some("mm")
            } else if quantity == Quantity::ANGLE {
                Some("deg")
            } else if quantity == Quantity::REAL {
                None
            } else {
                return Err("this parameter quantity is not supported yet".into());
            }
        }
        _ if unit.is_some() => return Err("a nonquantity parameter states a unit".into()),
        _ => None,
    };
    let Some(value) = row.get("value") else {
        return Ok((None, None));
    };
    let value = match (declared, kind(value)) {
        (ValueKind::Quantity(_), Some("number")) => {
            let number = payload(value)
                .as_f64()
                .filter(|n| n.is_finite())
                .ok_or("a parameter cache is not a finite number")?;
            ParameterAmount::Number(if display == Some("deg") {
                number.to_degrees()
            } else {
                number
            })
        }
        (ValueKind::Integer, Some("integer")) => ParameterAmount::Integer(
            payload(value)
                .as_i64()
                .ok_or("a parameter cache is not an integer")?,
        ),
        (ValueKind::Boolean, Some("boolean")) => ParameterAmount::Boolean(
            payload(value)
                .as_bool()
                .ok_or("a parameter cache is not Boolean")?,
        ),
        (ValueKind::Text, Some("text")) => ParameterAmount::Text(
            payload(value)
                .as_str()
                .ok_or("a parameter cache is not text")?
                .into(),
        ),
        _ => return Err("a parameter cache does not match its quantity kind".into()),
    };
    Ok((Some(value), display))
}

fn expression(value: &Value) -> Result<String, String> {
    // Preserve source text without interpreting its dialect or substituting its cache.
    match kind(value) {
        Some("source") => {
            let tokens = value
                .get("tokens")
                .and_then(Value::as_array)
                .ok_or("a source expression has no tokens")?;
            if tokens.len() > MAX_RECORDS {
                return Err("a source expression has too many tokens".into());
            }
            let mut result = String::new();
            for token in tokens {
                if kind(token) != Some("text") {
                    return Err("source reference spelling is not supported yet".into());
                }
                let part = payload(token)
                    .as_str()
                    .ok_or("an expression token has no text")?;
                if result.len().saturating_add(part.len()) > MAX_TEXT {
                    return Err("a parameter expression is too long".into());
                }
                result.push_str(part);
            }
            Ok(result)
        }
        _ => Err("the original text of a neutral expression is not stated".into()),
    }
}

/// Resolve a dimension by identity, never by a possibly colliding display name.
pub(crate) fn dimension<'a>(
    value: &Value,
    parameters: &'a [Parameter],
) -> Result<(Option<&'a Parameter>, bool), String> {
    if parameters.len() > MAX_RECORDS {
        return Err("too many parameters to bind a dimension".into());
    }
    match kind(value) {
        Some("literal") => Ok((None, false)),
        Some("parameter" | "negated") => {
            let id = payload(value)
                .as_str()
                .ok_or("a dimension has no parameter id")?;
            let mut matches = parameters.iter().filter(|parameter| parameter.id == id);
            let parameter = matches
                .next()
                .ok_or_else(|| format!("dimension parameter {id} is missing"))?;
            if matches.next().is_some() {
                return Err(format!("dimension parameter {id} is ambiguous"));
            }
            Ok((Some(parameter), kind(value) == Some("negated")))
        }
        _ => Err("this dimension kind is not supported yet".into()),
    }
}

/// A dimension bound to a parameter, read as the number the design resolved it to.
#[derive(Debug, PartialEq)]
pub(super) struct Bound {
    /// The parameter's name in the source.
    pub name: String,
    /// The resolved value in design units (millimeters, radians), negated for a negated binding.
    pub value: f64,
}

/// The parameter a dimension binds, by identity, with the value the design resolved it to.
/// `None` for a literal. A parameter that does not state a resolved number is an `Err` that
/// names it, so the feature is declined with a reason the user can act on.
pub(super) fn bound(design: &Value, dimension: &Value) -> Result<Option<Bound>, String> {
    let negated = match kind(dimension) {
        Some("literal") => return Ok(None),
        Some("parameter") => false,
        Some("negated") => true,
        _ => return Err("this dimension kind is not supported yet".to_owned()),
    };
    let id = payload(dimension)
        .as_str()
        .ok_or("a dimension has no parameter id")?;
    let mut matches =
        super::json::rows(design, "parameters").filter(|row| text(row, "id") == Some(id));
    let row = matches
        .next()
        .ok_or_else(|| format!("dimension parameter {id} is missing"))?;
    if matches.next().is_some() {
        return Err(format!("dimension parameter {id} is ambiguous"));
    }
    let name = text(row, "name").unwrap_or(id);
    let (cache, _) =
        amount(row).map_err(|reason| format!("the parameter {name} is not readable: {reason}"))?;
    match cache {
        Some(ParameterAmount::Number(_)) => {}
        Some(_) => return Err(format!("the parameter {name} does not state a number")),
        None => return Err(format!("the parameter {name} has no resolved value")),
    }
    // The cache is stored in design units; `amount` only converted it for display.
    let value = row
        .get("value")
        .map(payload)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("the parameter {name} has no resolved value"))?;
    Ok(Some(Bound {
        name: name.to_owned(),
        value: if negated { -value } else { value },
    }))
}

/// Resolves the dimensions of one feature at a time and remembers which parameters they
/// bound, so the projected row can name them.
pub(super) struct Binder<'a> {
    design: &'a Value,
    used: RefCell<BTreeSet<String>>,
}

impl<'a> Binder<'a> {
    pub(super) fn new(design: &'a Value) -> Self {
        Self {
            design,
            used: RefCell::new(BTreeSet::new()),
        }
    }

    /// The number of a dimension: its literal, or the resolved value of the parameter it binds.
    /// A binder for a reader that resolves no parameters: a parameter-bound value declines,
    /// as before parameters were projected.
    pub(super) fn literal_only() -> Binder<'static> {
        static NONE: Value = Value::Null;
        Binder::new(&NONE)
    }

    pub(super) fn number(&self, dimension: &Value) -> Result<f64, String> {
        if self.design.is_null() {
            return super::json::number(dimension);
        }
        match bound(self.design, dimension)? {
            None => super::json::number(dimension),
            Some(found) => {
                self.used.borrow_mut().insert(found.name);
                Ok(found.value)
            }
        }
    }

    /// The names of the parameters bound since the last call, in name order.
    pub(super) fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.used.borrow_mut())
            .into_iter()
            .collect()
    }
}

#[cfg(test)]
mod tests;
