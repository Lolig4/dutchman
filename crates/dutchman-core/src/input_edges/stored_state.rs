//! Experimental scope transaction for stored evaluation states. No converter calls it.
//!
//! The pinned IR has no public bounded state composition API. Keep this adapter
//! local until that API is available; never infer a body's producer from its ID.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::ir_read::{ReadView, ScopeRead};

const MAX_RECORDS: usize = 100_000;
const MAX_DEPTH: usize = 64;
const MAX_WORK: usize = 1_000_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct State {
    /// Each evaluation owns its record versions, including persistent body IDs.
    pub(crate) records: BTreeMap<String, BTreeMap<String, Value>>,
    pub(crate) maps: BTreeMap<String, BTreeMap<String, Value>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FeatureState {
    pub(crate) feature: String,
    pub(crate) input: State,
    pub(crate) result: State,
}

/// Positions come from the timeline reader, never arena order. Configuration is
/// explicit: an absent configuration matches only an unconfigured evaluation.
pub(crate) struct Request {
    pub(crate) feature: String,
    pub(crate) input: Value,
    pub(crate) result: Value,
}

pub(crate) fn read(
    view: &ReadView,
    definition: &str,
    configuration: Option<&str>,
    requests: &[Request],
    legacy: impl FnOnce() -> Vec<FeatureState>,
) -> ScopeRead<FeatureState, String> {
    view.read_design_first(
        definition,
        |_| legacy(),
        |scope, _| {
            let mut forest = Forest::new(scope.design.rows("evaluations"))?;
            if requests.len() > MAX_RECORDS {
                return Err("too many feature state requests".to_owned());
            }
            let mut seen = BTreeSet::new();
            let mut output = Vec::new();
            for request in requests {
                if !seen.insert(&request.feature) {
                    return Err("a feature state request is repeated".to_owned());
                }
                let input = forest.at(definition, configuration, &request.input)?;
                let result = forest.at(definition, configuration, &request.result)?;
                output.push(FeatureState {
                    feature: request.feature.clone(),
                    input,
                    result,
                });
            }
            Ok(output)
        },
    )
}

/// Resolve the unique unconfigured evaluation immediately before a feature.
/// Uses the same bounded composer as the scoped history readers.
pub(crate) fn blend_input(design: &Value, feature: &str) -> Result<Value, String> {
    let evaluations = design
        .get("evaluations")
        .and_then(Value::as_array)
        .ok_or("the blend input evaluation is missing")?;
    let position = serde_json::json!({"kind":"state","value":{"kind":"before",
        "value":{"kind":"feature","value":feature}}});
    let mut forest = Forest::new(evaluations)?;
    let mut matches = evaluations
        .iter()
        .filter(|row| row.get("of") == Some(&position) && row.get("configuration").is_none());
    let evaluation = matches
        .next()
        .ok_or("the blend input evaluation is missing")?;
    if matches.next().is_some() {
        return Err("the blend input evaluation is ambiguous".into());
    }
    let state = forest.at(text(evaluation, "scope")?, None, &position)?;
    Ok(serde_json::json!(state
        .records
        .into_iter()
        .map(|(arena, records)| (arena, records.into_values().collect::<Vec<_>>()))
        .collect::<BTreeMap<_, _>>()))
}

type PositionKey = (String, Option<String>, String);

struct Forest<'a> {
    evaluations: BTreeMap<&'a str, &'a Value>,
    positions: BTreeMap<PositionKey, &'a str>,
    remaining: usize,
}

fn text<'a>(row: &'a Value, key: &str) -> Result<&'a str, String> {
    row.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("a stored state has no {key}"))
}

fn key(value: &Value) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| error.to_string())
}

impl<'a> Forest<'a> {
    fn new(rows: &'a [Value]) -> Result<Self, String> {
        if rows.len() > MAX_RECORDS {
            return Err("too many stored evaluations".to_owned());
        }
        let mut evaluations = BTreeMap::new();
        let mut positions = BTreeMap::new();
        for row in rows {
            let id = text(row, "id")?;
            if evaluations.insert(id, row).is_some() {
                return Err(format!("the evaluation {id} is repeated"));
            }
            let configuration = match row.get("configuration") {
                None => None,
                Some(value) => Some(
                    value
                        .as_str()
                        .ok_or("configuration is not stated")?
                        .to_owned(),
                ),
            };
            let position = row.get("of").ok_or("evaluation position is not stated")?;
            let identity = (
                text(row, "scope")?.to_owned(),
                configuration,
                key(position)?,
            );
            if positions.insert(identity, id).is_some() {
                return Err("several evaluations name the same state".to_owned());
            }
        }
        Ok(Self {
            evaluations,
            positions,
            remaining: MAX_WORK,
        })
    }

    fn charge(&mut self, count: usize) -> Result<(), String> {
        self.remaining = self
            .remaining
            .checked_sub(count)
            .ok_or("stored state reading exceeds the work cap")?;
        Ok(())
    }

    fn at(
        &mut self,
        scope: &str,
        configuration: Option<&str>,
        position: &Value,
    ) -> Result<State, String> {
        let identity = (
            scope.to_owned(),
            configuration.map(str::to_owned),
            key(position)?,
        );
        let id = self
            .positions
            .get(&identity)
            .copied()
            .ok_or("the requested stored state is absent")?;
        self.resolve(id, scope, configuration)
    }

    fn resolve(
        &mut self,
        mut id: &'a str,
        scope: &str,
        configuration: Option<&str>,
    ) -> Result<State, String> {
        let mut visited = BTreeSet::new();
        let mut chain = Vec::new();
        loop {
            self.charge(1)?;
            if !visited.insert(id) {
                return Err("the stored state chain is cyclic".to_owned());
            }
            if chain.len() >= MAX_DEPTH {
                return Err("the stored state chain exceeds the depth cap".to_owned());
            }
            let row = self
                .evaluations
                .get(id)
                .copied()
                .ok_or("a stored state base is absent")?;
            if text(row, "scope")? != scope
                || row.get("configuration").and_then(Value::as_str) != configuration
            {
                return Err(
                    "a stored state base belongs to another scope or configuration".to_owned(),
                );
            }
            if text(row, "status")? != "current" {
                return Err("the stored state is stale or failed".to_owned());
            }
            let content = row
                .get("content")
                .filter(|v| v.is_object())
                .ok_or("the evaluation has no stored content")?;
            chain.push(content.get("delta").ok_or("the stored delta is absent")?);
            let base = content.get("base").ok_or("the stored base is absent")?;
            match text(base, "kind")? {
                "empty" => break,
                "evaluation" => id = text(base, "value")?,
                // No public current-extent helper exists at this pin. Do not
                // substitute all current geometry for a position's extent.
                "current" => {
                    return Err("current state extent resolution is not supported yet".to_owned())
                }
                _ => return Err("the stored state base is not supported yet".to_owned()),
            }
        }
        let mut state = State::default();
        for delta in chain.into_iter().rev() {
            self.apply(&mut state, delta)?;
        }
        Ok(state)
    }

    fn apply(&mut self, state: &mut State, delta: &Value) -> Result<(), String> {
        let removed = delta
            .get("removed")
            .and_then(Value::as_array)
            .ok_or("the removed records are not stated")?;
        self.charge(removed.len())?;
        for reference in removed {
            let id = text(reference, "value")?;
            for arena in state.records.values_mut() {
                self.charge(1)?;
                arena.remove(id);
            }
        }
        let records = delta
            .get("records")
            .and_then(Value::as_object)
            .ok_or("the delta topology is not stated")?;
        self.charge(records.len())?;
        for (arena, rows) in records {
            let rows = rows.as_array().ok_or("a topology arena is not a list")?;
            self.charge(rows.len())?;
            let target = state.records.entry(arena.clone()).or_default();
            let mut seen = BTreeSet::new();
            for row in rows {
                let id = text(row, "id")?;
                if !seen.insert(id) {
                    return Err("a delta repeats a topology record".to_owned());
                }
                target.insert(id.to_owned(), row.clone());
            }
        }
        for name in ["names", "owners", "members", "instance_bodies", "poses"] {
            let changes = delta
                .get(name)
                .ok_or_else(|| format!("the delta's {name} are not stated"))?;
            let target = state.maps.entry(name.to_owned()).or_default();
            let mut seen = BTreeSet::new();
            match changes {
                Value::Object(entries) if matches!(name, "owners" | "members") => {
                    self.charge(entries.len())?;
                    for (id, value) in entries {
                        update(target, id.clone(), value);
                    }
                }
                Value::Array(entries) if !matches!(name, "owners" | "members") => {
                    self.charge(entries.len())?;
                    for entry in entries {
                        let pair = entry
                            .as_array()
                            .filter(|p| p.len() == 2)
                            .ok_or("a state map entry has no key and value")?;
                        let id = key(pair.first().ok_or("a state map key is absent")?)?;
                        if !seen.insert(id.clone()) {
                            return Err("a state map key is repeated".to_owned());
                        }
                        update(
                            target,
                            id,
                            pair.get(1).ok_or("a state map value is absent")?,
                        );
                    }
                }
                _ => return Err(format!("the delta's {name} map is not supported yet")),
            }
        }
        let count = state
            .records
            .values()
            .map(BTreeMap::len)
            .sum::<usize>()
            .checked_add(state.maps.values().map(BTreeMap::len).sum::<usize>())
            .ok_or("too many stored state records")?;
        if count > MAX_RECORDS {
            return Err("too many stored state records".to_owned());
        }
        Ok(())
    }
}

fn update(target: &mut BTreeMap<String, Value>, id: String, value: &Value) {
    if value.is_null() {
        target.remove(&id);
    } else {
        target.insert(id, value.clone());
    }
}

#[cfg(test)]
mod tests;
