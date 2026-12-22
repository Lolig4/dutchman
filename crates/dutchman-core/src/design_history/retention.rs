//! Experimental dependency closure for reproduction and scoped retention.
use crate::ir_read::{ReadView, ScopeRead};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const MAX_RECORDS: usize = 100_000;
const MAX_DEPTH: usize = 64;

/// Retained identities, including design-only records and their scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retained {
    pub ids: BTreeSet<String>,
}

/// Build a complete closure before publishing any retained identities.
pub(super) fn read(
    view: &ReadView,
    definition: &str,
    seeds: &[String],
) -> ScopeRead<Retained, String> {
    view.read_design_first(definition, |scope, record| {
        if record.get("active_configuration").is_some()
            || record
                .get("active_arrangements")
                .and_then(Value::as_array)
                .is_some_and(|v| !v.is_empty())
        {
            return Err("configured retention is not supported yet".into());
        }
        if seeds.len() > MAX_RECORDS {
            return Err("retention seed limit reached".into());
        }
        let mut rows = BTreeMap::new();
        for arena in [
            "scopes",
            "containers",
            "features",
            "sketches",
            "sketch_entities",
            "sketch_constraints",
            "spatial_sketches",
            "spatial_sketch_entities",
            "spatial_sketch_constraints",
            "parameters",
            "spreadsheets",
            "evaluations",
            "sheet_metal_rules",
            "programs",
            "configurations",
            "arrangements",
            "publications",
        ] {
            for row in scope.design.rows(arena) {
                if rows.len() >= MAX_RECORDS {
                    return Err("retention record limit reached".into());
                }
                // Containers use a tagged payload; scopes are keyed by definition.
                let value = row.get("value").filter(|v| v.is_object()).unwrap_or(row);
                let id = value
                    .get("id")
                    .or_else(|| value.get("definition"))
                    .and_then(Value::as_str)
                    .ok_or("a retained record has no identity")?;
                if rows.insert(id, row).is_some() {
                    return Err("a retained identity is repeated".into());
                }
            }
        }
        // Model and geometry references are part of a reproduction too. Design rows
        // restate model identities and take precedence over those legacy rows.
        let mut model_rows = BTreeMap::new();
        for arena in scope.model.arenas() {
            for row in arena {
                let id = row
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("a retained record has no identity")?;
                if model_rows.insert(id, row).is_some() {
                    return Err("a retained model identity is repeated".into());
                }
                if model_rows.len() > MAX_RECORDS {
                    return Err("retention record limit reached".into());
                }
            }
        }
        for layer in [scope.model, scope.geometry] {
            for arena in layer.arenas() {
                for row in arena {
                    let id = row
                        .get("id")
                        .and_then(Value::as_str)
                        .ok_or("a retained record has no identity")?;
                    rows.entry(id).or_insert(row);
                    if rows.len() > MAX_RECORDS {
                        return Err("retention record limit reached".into());
                    }
                }
            }
        }
        let roots = record
            .get("roots")
            .and_then(Value::as_array)
            .ok_or("retention scope roots are not stated")?;
        if roots.len() > MAX_RECORDS {
            return Err("retention root limit reached".into());
        }
        for root in roots {
            let id = root.as_str().ok_or("a retention root has no identity")?;
            if !rows.contains_key(id) {
                return Err("a retention scope root is missing".into());
            }
        }
        let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (arena, parent) in [("regions", "body"), ("faces", "shell")] {
            for row in scope.geometry.rows(arena) {
                if let (Some(parent), Some(id)) = (
                    row.get(parent).and_then(Value::as_str),
                    row.get("id").and_then(Value::as_str),
                ) {
                    children.entry(parent).or_default().push(id);
                }
            }
        }
        let mut ids = BTreeSet::new();
        let mut queue = seeds.to_vec();
        queue.push(definition.to_owned());
        while let Some(id) = queue.pop() {
            if ids.contains(&id) {
                continue;
            }
            let row = rows.get(id.as_str()).ok_or("a retention seed is missing")?;
            queue.extend(
                children
                    .get(id.as_str())
                    .into_iter()
                    .flatten()
                    .map(|id| (*id).to_owned()),
            );
            ids.insert(id);
            let mut strings = Vec::new();
            references(row, 0, &mut strings)?;
            // The scope restates authoring membership, while its definition owns
            // the current geometry. Both are required for a reproduction.
            if let Some(identity) = row
                .get("id")
                .or_else(|| row.get("definition"))
                .and_then(Value::as_str)
            {
                if let Some(model_row) = model_rows.get(identity) {
                    references(model_row, 0, &mut strings)?;
                }
            }
            for reference in strings {
                if rows.contains_key(reference) && !ids.contains(reference) {
                    queue.push(reference.to_owned());
                }
            }
            if queue.len() > MAX_RECORDS {
                return Err("retention reference limit reached".into());
            }
        }
        Ok(vec![Retained { ids }])
    })
}

pub(super) fn references<'a>(
    value: &'a Value,
    depth: usize,
    out: &mut Vec<&'a str>,
) -> Result<(), String> {
    let mut pending = vec![(value, depth)];
    let mut count = 0usize;
    while let Some((value, depth)) = pending.pop() {
        count = count
            .checked_add(1)
            .ok_or("retention value limit reached")?;
        if depth > MAX_DEPTH || count > MAX_RECORDS || out.len() >= MAX_RECORDS {
            return Err("retention value limit reached".into());
        }
        match value {
            Value::String(s) => out.push(s),
            Value::Array(values) => {
                if values.len() > MAX_RECORDS.saturating_sub(pending.len()) {
                    return Err("retention value limit reached".into());
                }
                pending.extend(values.iter().map(|value| (value, depth + 1)));
            }
            Value::Object(values) => {
                if values.len() > MAX_RECORDS.saturating_sub(pending.len()) {
                    return Err("retention value limit reached".into());
                }
                pending.extend(
                    values
                        .iter()
                        .filter(|(key, _)| !matches!(key.as_str(), "name" | "label"))
                        .map(|(_, value)| (value, depth + 1)),
                );
            }
            _ => {}
        }
    }
    Ok(())
}

/// Read one complete scope from a decoded document, declining unsupported facts atomically.
/// This snapshot includes geometry; ordinary history readers do not pay that cost.
pub fn snapshot(
    ir: &cadmpeg_ir::CadIr,
    definition: &str,
    seeds: &[String],
) -> Result<ScopeRead<Retained, String>, serde_json::Error> {
    let view = ReadView::from_document(serde_json::to_value(ir)?);
    Ok(read(&view, definition, seeds))
}
