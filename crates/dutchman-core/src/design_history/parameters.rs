//! Complete reads of a scope's design parameters, spreadsheet cells included, and the binding of
//! a dimension to a parameter's resolved value for the projection ([`Binder`]).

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
    /// The A1 address of the spreadsheet cell the parameter holds, when it is one.
    pub cell: Option<String>,
    /// The parameters its expression names, by identity, in order of first use.
    pub dependencies: Vec<String>,
    /// The declared length display unit, or the canonical display unit when undeclared.
    /// Evaluated values remain in canonical units.
    pub display_unit: Option<&'static str>,
    /// Explicit source capability to retain parameters without mapped sketches.
    pub retain_without_sketches: bool,
    /// A length or angle written as a number with no unit, where the source states no value.
    pub unit_missing: bool,
    pub entry: ParameterEntry,
}

pub(crate) fn read(view: &ReadView, definition: &str) -> ScopeRead<Parameter, String> {
    view.read_design_first(definition, |scope, record| {
        let configurations: Vec<&Value> = scope.design.rows("configurations").iter().collect();
        if let Some(reason) = super::configuration::overridden(&configurations, record) {
            return Err(reason);
        }
        let timeline = super::timeline::scoped::read(view, definition);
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
    // The container a parameter may be owned by, in arena order: after every feature.
    let mut containers: BTreeMap<&str, (usize, Option<&str>)> = BTreeMap::new();
    for (index, container) in scope.design.rows("containers").iter().enumerate() {
        let container = payload(container);
        if let Some(id) = text(container, "id") {
            containers.insert(id, (index, text(container, "name")));
        }
    }
    // The address of each spreadsheet cell, by the parameter that holds it.
    let mut cells: BTreeMap<&str, &str> = BTreeMap::new();
    for sheet in scope.design.rows("spreadsheets") {
        let list = sheet
            .get("cells")
            .and_then(Value::as_array)
            .ok_or("the spreadsheet's cells list is not stated")?;
        if list.len() > MAX_RECORDS {
            return Err("the spreadsheet has too many cells".into());
        }
        for cell in list {
            let (Some(address), Some(parameter)) = (text(cell, "address"), text(cell, "parameter"))
            else {
                return Err("a spreadsheet cell has no address or parameter".into());
            };
            if cells.insert(parameter, address).is_some() {
                return Err("a cell parameter belongs to more than one sheet".into());
            }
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
            None | Some(Value::Null) => None,
            Some(value) if matches!(kind(value), Some("feature" | "container")) => Some((
                kind(value) == Some("container"),
                payload(value)
                    .as_str()
                    .ok_or("a parameter owner has no id")?,
            )),
            Some(_) => return Err("this parameter owner kind is not supported yet".into()),
        };
        let rank = match owner {
            None => 0,
            Some((false, id)) => ranks
                .get(id)
                .and_then(|index| index.checked_add(1))
                .ok_or_else(|| format!("the parameter owner {id} is outside the scope"))?,
            Some((true, id)) => containers
                .get(id)
                .and_then(|(index, _)| index.checked_add(members.len())?.checked_add(1))
                .ok_or_else(|| format!("the parameter owner {id} is outside the scope"))?,
        };
        // A source that lists the parameters of an owner in several lists states no one
        // position for them; their order is then the order of their identities.
        let position = row.get("position").and_then(Value::as_u64);
        if let Some(position) = position {
            if !positions.insert((rank, position)) {
                return Err("parameter positions within an owner are ambiguous".into());
            }
        }
        ordered.push((rank, position.unwrap_or(u64::MAX), id, row, owner));
    }
    ordered.sort_by_key(|(rank, position, id, _, _)| (*rank, *position, *id));
    // Unlabeled positional sketch dimensions still have an identity. Give
    // them the conventional one-based constraint label without reading native bytes.
    if scope.design.rows("sketches").len() > MAX_RECORDS {
        return Err("the design has too many sketch records".into());
    }
    let sketch_owners: BTreeSet<_> = scope
        .design
        .rows("sketches")
        .iter()
        .filter_map(|sketch| text(sketch, "owner"))
        .collect();
    let mut implicit_names = BTreeMap::new();
    for row in rows {
        if text(row, "name").is_some() {
            continue;
        }
        let owner = row.pointer("/owner/value").and_then(Value::as_str);
        let sketch_owned = owner.is_some_and(|owner| sketch_owners.contains(owner));
        if sketch_owned {
            if let (Some(id), Some(position)) = (
                text(row, "id"),
                row.get("position")
                    .and_then(Value::as_u64)
                    .and_then(|position| position.checked_add(1)),
            ) {
                implicit_names.insert(id, format!("Constraint{position}"));
            }
        }
    }
    let mut spellings: BTreeMap<&str, Spelling<'_>> = BTreeMap::new();
    for row in rows {
        let Some(id) = text(row, "id") else { continue };
        let owner = row
            .get("owner")
            .filter(|owner| !owner.is_null())
            .map(|owner| payload(owner).as_str().unwrap_or(""));
        let owner_name = match row.get("owner") {
            Some(value) if kind(value) == Some("container") => owner
                .and_then(|id| containers.get(id))
                .and_then(|(_, name)| *name),
            Some(_) => owner
                .and_then(|id| features.get(id))
                .and_then(|(_, name)| *name),
            None => None,
        };
        spellings.insert(
            id,
            Spelling {
                name: text(row, "name").or_else(|| {
                    text(row, "id").and_then(|id| implicit_names.get(id).map(String::as_str))
                }),
                cell: cells.get(id).copied(),
                owner,
                owner_name,
            },
        );
    }
    let mut out = Vec::new();
    for (_, _, _, row, owner) in ordered {
        let feature = match owner {
            None => None,
            Some((true, id)) => containers
                .get(id)
                .and_then(|(_, name)| *name)
                .map(str::to_owned),
            Some((false, id)) => match features.get(id) {
                None => return Err("a parameter's feature is missing".into()),
                Some((count, _)) if *count > 1 => {
                    return Err(format!("the parameter owner {id} is ambiguous"));
                }
                Some((_, name)) => name.map(str::to_owned),
            },
        };
        let cell = text(row, "id").and_then(|id| cells.get(id).copied());
        // Only a spreadsheet cell has no alias to name it.
        let name = match (
            text(row, "name").or_else(|| {
                text(row, "id").and_then(|id| implicit_names.get(id).map(String::as_str))
            }),
            cell,
        ) {
            (Some(name), _) => name,
            (None, Some(_)) => "",
            (None, None) => return Err("an unnamed parameter is not supported yet".into()),
        };
        if name.len() > MAX_TEXT {
            return Err("a parameter name is too long".into());
        }
        let (value, unit) = amount(row)?;
        let definition = row
            .get("definition")
            .ok_or("a parameter has no definition")?;
        let (expression, dependencies) = match kind(definition) {
            Some("expression") => {
                let (pieces, unplaced) = pieces(payload(definition))?;
                let from = row
                    .get("owner")
                    .filter(|owner| !owner.is_null())
                    .map(|owner| payload(owner).as_str().unwrap_or(""));
                let mut dependencies: Vec<String> = Vec::new();
                for piece in &pieces {
                    if let Piece::Parameter(id) = piece {
                        if !dependencies.contains(id) {
                            dependencies.push(id.clone());
                        }
                    }
                }
                for id in unplaced {
                    if !dependencies.contains(&id) {
                        dependencies.push(id);
                    }
                }
                (render(&pieces, from, &spellings)?, dependencies)
            }
            Some("driven" | "unset") => (String::new(), Vec::new()),
            _ => return Err("this parameter definition is not supported yet".into()),
        };
        let unit_missing =
            value.is_none() && dimensioned(row) && states_only_numbers(definition, &expression);
        out.push(Parameter {
            unit_missing,
            id: text(row, "id").ok_or("a parameter has no id")?.into(),
            owner: owner.map(|(_, id)| id.to_owned()),
            cell: cell.map(str::to_owned),
            dependencies,
            display_unit: if unit == Some("mm") {
                match row.pointer("/unit/0/symbol").and_then(Value::as_str) {
                    Some("mm") => Some("mm"),
                    Some("cm") => Some("cm"),
                    Some("m") => Some("m"),
                    Some("in") => Some("in"),
                    Some("ft") => Some("ft"),
                    _ if row.get("unit").is_none() => Some("mm"),
                    _ => None,
                }
            } else if unit == Some("rad") {
                Some("rad")
            } else {
                None
            },
            retain_without_sketches: row
                .pointer("/source_settings/dutchman:retain_without_sketches/value/value")
                .and_then(Value::as_bool)
                == Some(true),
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

/// The value a parameter states. Onshape stores `0.0` beside an expression as a placeholder,
/// whatever the expression evaluates to.
pub(super) fn stated_value(row: &Value) -> Option<&Value> {
    row.get("value").filter(|value| {
        !(text(row, "id").is_some_and(|id| id.starts_with("onshape:"))
            && row.get("definition").and_then(kind) == Some("expression")
            && payload(value).as_f64() == Some(0.0))
    })
}

/// Whether the parameter is a length or an angle.
fn dimensioned(row: &Value) -> bool {
    row.get("kind")
        .cloned()
        .and_then(|declared| serde_json::from_value::<ValueKind>(declared).ok())
        .is_some_and(|declared| {
            matches!(declared, ValueKind::Quantity(quantity)
                if quantity == Quantity::LENGTH || quantity == Quantity::ANGLE)
        })
}

/// Whether `expression` is source text that names neither a unit nor a parameter. The source
/// reads its numbers in a document unit that the design does not state.
fn states_only_numbers(definition: &Value, expression: &str) -> bool {
    kind(payload(definition)) == Some("source")
        && expression.contains(|c: char| c.is_ascii_digit())
        && expression
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_ascii_whitespace() || "+-*/().,".contains(c))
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
            if let Some(unit) = &unit {
                if unit.0.len() > 16 {
                    return Err("a parameter unit has too many factors".into());
                }
                // A declaration must still match. Its absence says nothing about
                // the cache, which the schema stores in canonical units.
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
            }
            if quantity == Quantity::LENGTH {
                Some("mm")
            } else if quantity == Quantity::ANGLE {
                Some(if unit.is_some() { "deg" } else { "rad" })
            } else if quantity == Quantity::REAL {
                None
            } else {
                return Err("this parameter quantity is not supported yet".into());
            }
        }
        _ if unit.is_some() => return Err("a nonquantity parameter states a unit".into()),
        _ => None,
    };
    let Some(value) = stated_value(row) else {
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

/// A piece of an expression: source text, or a reference the design resolved.
enum Piece {
    Text(String),
    /// A parameter of this document, by identity.
    Parameter(String),
    /// A parameter of a document that was not read, by its source name.
    External(String),
}

/// The pieces of an expression and the references it states without placing them in its text.
fn pieces(value: &Value) -> Result<(Vec<Piece>, Vec<String>), String> {
    let mut out = Vec::new();
    let mut length = 0usize;
    let mut push = |piece: Piece, out: &mut Vec<Piece>| -> Result<(), String> {
        if let Piece::Text(text) | Piece::External(text) = &piece {
            length = length.saturating_add(text.len());
        }
        if length > MAX_TEXT || out.len() >= MAX_RECORDS {
            return Err("a parameter expression is too long".into());
        }
        out.push(piece);
        Ok(())
    };
    let mut unplaced = Vec::new();
    match kind(value) {
        Some("source") => {
            let inner = payload(value);
            let tokens = inner
                .get("tokens")
                .and_then(Value::as_array)
                .ok_or("a source expression has no tokens")?;
            if tokens.len() > MAX_RECORDS {
                return Err("a source expression has too many tokens".into());
            }
            for token in tokens {
                match kind(token) {
                    Some("text") => push(
                        Piece::Text(
                            payload(token)
                                .as_str()
                                .ok_or("an expression token has no text")?
                                .to_owned(),
                        ),
                        &mut out,
                    )?,
                    Some("reference") => push(reference(payload(token))?, &mut out)?,
                    _ => return Err("an expression token is neither text nor a reference".into()),
                }
            }
            for other in inner
                .get("unplaced")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice)
            {
                if let Piece::Parameter(id) = reference(other)? {
                    unplaced.push(id);
                }
            }
        }
        Some("neutral") => {
            let inner = payload(value);
            if inner
                .get("measures")
                .and_then(Value::as_array)
                .is_some_and(|measures| !measures.is_empty())
            {
                return Err("an expression measures the geometry".into());
            }
            let refs = inner
                .get("refs")
                .and_then(Value::as_array)
                .ok_or("a neutral expression states no references list")?;
            let text = inner
                .get("text")
                .and_then(Value::as_str)
                .ok_or("a neutral expression has no text")?;
            if text.len() > MAX_TEXT {
                return Err("a parameter expression is too long".into());
            }
            // `$i` is the i-th reference of the list.
            let mut rest = text;
            while let Some(at) = rest.find('$') {
                let (before, after) = rest.split_at(at);
                push(Piece::Text(before.to_owned()), &mut out)?;
                let digits = after[1..]
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(after.len() - 1);
                let index: usize = after[1..=digits]
                    .parse()
                    .map_err(|_| "a neutral expression has a malformed reference marker")?;
                let target = refs
                    .get(index)
                    .ok_or("a neutral expression names a reference it does not list")?;
                push(reference(target)?, &mut out)?;
                rest = &after[1 + digits..];
            }
            push(Piece::Text(rest.to_owned()), &mut out)?;
        }
        _ => return Err("this parameter expression is not supported yet".into()),
    }
    Ok((out, unplaced))
}

/// The reference a parameter reference states.
fn reference(value: &Value) -> Result<Piece, String> {
    if value
        .get("through")
        .is_some_and(|through| !through.is_null())
    {
        return Err("a reference through an occurrence path is not supported yet".into());
    }
    let target = value
        .get("target")
        .ok_or("a parameter reference has no target")?;
    match kind(target) {
        Some("parameter") => Ok(Piece::Parameter(
            payload(target)
                .as_str()
                .ok_or("a parameter reference has no id")?
                .to_owned(),
        )),
        Some("external") => Ok(Piece::External(
            text(payload(target), "name")
                .ok_or("an external reference has no name")?
                .to_owned(),
        )),
        _ => Err("this parameter reference is not supported yet".into()),
    }
}

/// What a reference to a parameter is spelled from.
struct Spelling<'a> {
    name: Option<&'a str>,
    cell: Option<&'a str>,
    owner: Option<&'a str>,
    owner_name: Option<&'a str>,
}

/// The expression text, with each reference spelled as the mapper binds it: by the name of its
/// parameter (the address of an unaliased cell), qualified by the name of its owner when the
/// expression is another owner's. The design layer keeps the resolved reference, not the
/// spelling the source used.
fn render(
    pieces: &[Piece],
    from: Option<&str>,
    spellings: &BTreeMap<&str, Spelling<'_>>,
) -> Result<String, String> {
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) | Piece::External(text) => out.push_str(text),
            Piece::Parameter(id) => {
                let target = spellings
                    .get(id.as_str())
                    .ok_or("an expression names a parameter the design does not state")?;
                let name = target
                    .name
                    .or(target.cell)
                    .ok_or("an expression names a parameter that has no name")?;
                match target.owner_name {
                    Some(owner)
                        if target.owner != from
                            && owner.chars().all(|c| c.is_alphanumeric() || c == '_') =>
                    {
                        out.push_str(owner);
                        out.push('.');
                        out.push_str(name);
                    }
                    _ => out.push_str(name),
                }
            }
        }
        if out.len() > MAX_TEXT {
            return Err("a parameter expression is too long".into());
        }
    }
    Ok(expression_units(&out))
}

/// Spell bracketed quantity literals in the expression syntax the history view uses.
fn expression_units(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('[') {
        out.push_str(before);
        if before.chars().last().is_some_and(|c| c.is_ascii_digit()) {
            if let Some((unit, tail)) = after.split_once(']') {
                if matches!(unit, "mm" | "cm" | "m" | "in" | "ft" | "deg" | "rad" | "ul") {
                    out.push(' ');
                    out.push_str(unit);
                    rest = tail;
                    continue;
                }
            }
        }
        out.push('[');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// A dimension bound to a parameter, read as the number the design resolved it to.
#[derive(Debug, PartialEq)]
pub(super) struct Bound {
    /// The parameter's name in the source.
    pub name: String,
    /// The resolved value in design units (millimeters, radians), negated for a negated binding.
    pub value: f64,
}

/// The id without its member-document qualifier: `f3d:<document>@model:parameter#1` and
/// `f3d:model:parameter#1` name the same parameter of a document read on its own and read as
/// a member of an assembly.
pub(super) fn unqualified(id: &str) -> std::borrow::Cow<'_, str> {
    match id.split_once(':') {
        Some((codec, rest)) => match rest.split_once('@') {
            Some((member, local)) if !member.contains(':') => {
                std::borrow::Cow::Owned(format!("{codec}:{local}"))
            }
            _ => std::borrow::Cow::Borrowed(id),
        },
        None => std::borrow::Cow::Borrowed(id),
    }
}

/// The parameter row `id` names, in whichever scope of the design holds it: the row of that
/// exact id, else the one row that differs from it only by a member-document qualifier.
fn find<'a>(design: &'a Value, id: &str) -> Result<&'a Value, String> {
    let all = || super::json::rows(design, "parameters");
    let mut exact = all().filter(|row| text(row, "id") == Some(id));
    if let Some(row) = exact.next() {
        return match exact.next() {
            None => Ok(row),
            Some(_) => Err(format!("dimension parameter {id} is ambiguous")),
        };
    }
    let wanted = unqualified(id);
    let mut near = all().filter(|row| text(row, "id").is_some_and(|c| unqualified(c) == wanted));
    let row = near
        .next()
        .ok_or_else(|| format!("dimension parameter {id} is missing"))?;
    match near.next() {
        None => Ok(row),
        Some(_) => Err(format!("dimension parameter {id} is ambiguous")),
    }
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
    let row = find(design, id)?;
    let name = text(row, "name").unwrap_or(id);
    let (cache, _) =
        amount(row).map_err(|reason| format!("the parameter {name} is not readable: {reason}"))?;
    match cache {
        Some(ParameterAmount::Number(_) | ParameterAmount::Integer(_)) => {}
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

    /// The word a dimension states, such as the hand of a helix: its literal, or the resolved
    /// text of the parameter it binds.
    pub(super) fn name<'b>(&self, dimension: &'b Value) -> Result<&'b str, String>
    where
        'a: 'b,
    {
        let stated = payload(dimension)
            .as_str()
            .ok_or("a dimension states no text and no parameter")?;
        match kind(dimension) {
            Some("literal") => Ok(stated),
            Some("parameter") => {
                let row = find(self.design, stated)?;
                let name = text(row, "name").unwrap_or(stated);
                let value = row
                    .get("value")
                    .filter(|value| kind(value) == Some("text"))
                    .and_then(|value| payload(value).as_str())
                    .ok_or_else(|| format!("the parameter {name} does not state a text"))?;
                self.used.borrow_mut().insert(name.to_owned());
                Ok(value)
            }
            _ => Err("this dimension kind is not supported yet".to_owned()),
        }
    }

    /// The value of a dimension that no other parameter drives: a literal, or a parameter whose
    /// expression names no parameter and measures nothing.
    pub(super) fn constant(&self, dimension: &Value) -> Option<f64> {
        if kind(dimension) == Some("literal") {
            return super::json::number(dimension).ok();
        }
        let expression = find(self.design, payload(dimension).as_str()?)
            .ok()?
            .pointer("/definition/value/value")?;
        let none = |key: &str| {
            expression
                .get(key)
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
        };
        if !(none("refs") && none("measures")) {
            return None;
        }
        bound(self.design, dimension)
            .ok()
            .flatten()
            .map(|found| found.value)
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
