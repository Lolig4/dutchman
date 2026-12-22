//! Internal visibility snapshot; never called by conversion.
use crate::ir_read::{ReadView, Scope, ScopeRead};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hidden {
    pub bodies: BTreeSet<String>,
    pub suppressed_features: BTreeSet<String>,
    /// Preserve the occurrence authoring state, including unstated values.
    pub occurrences: Value,
    pub concealed_occurrences: BTreeSet<String>,
}

pub(super) fn read(view: &ReadView, definition: &str) -> ScopeRead<Hidden, String> {
    view.read_design_first(definition, |scope, record| {
        if view.has_native_namespace("fcstd") {
            return Err("native container visibility is not supported yet".into());
        }
        let mut strings = Vec::new();
        super::retention::references(record, 0, &mut strings)?;
        if record.get("active_configuration").is_some()
            || record
                .get("active_arrangements")
                .and_then(Value::as_array)
                .is_some_and(|v| !v.is_empty())
        {
            return Err("configured visibility is not supported yet".into());
        }
        let occurrences = record
            .get("occurrences")
            .filter(|v| v.is_object())
            .ok_or("scope occurrence state is not stated")?
            .clone();
        let concealed_occurrences = occurrence_visibility(scope, &occurrences)?;
        // Current body visibility remains a geometry fact, not a feature output guess.
        let mut bodies = BTreeSet::new();
        let owned = scope
            .model
            .rows("product_definitions")
            .iter()
            .find(|row| row.get("id").and_then(Value::as_str) == Some(definition))
            .and_then(|row| row.get("bodies"))
            .and_then(Value::as_array)
            .ok_or("scope body membership is not stated")?;
        if owned.len() > 100_000 {
            return Err("visibility membership limit reached".into());
        }
        let owned_ids: BTreeSet<&str> = owned
            .iter()
            .map(|body| body.as_str().ok_or("a body membership has no identity"))
            .collect::<Result<_, _>>()?;
        if owned_ids.len() != owned.len() {
            return Err("a body membership is repeated".into());
        }
        let geometry = scope.geometry.rows("bodies");
        if geometry.len() > 100_000 {
            return Err("visibility body limit reached".into());
        }
        let mut seen = BTreeSet::new();
        for body in geometry {
            if body
                .get("visible")
                .is_some_and(|value| !value.is_null() && !value.is_boolean())
            {
                return Err("body visibility is not supported yet".into());
            }
            let id = body
                .get("id")
                .and_then(Value::as_str)
                .ok_or("a body has no identity")?;
            if !seen.insert(id) {
                return Err("a body identity is repeated".into());
            }
            if owned_ids.contains(id) && body.get("visible").and_then(Value::as_bool) == Some(false)
            {
                bodies.insert(id.to_owned());
            }
        }
        for member in owned {
            let id = member.as_str().ok_or("a body membership has no identity")?;
            if !seen.contains(id) {
                return Err("an owned visibility body is missing".into());
            }
        }
        let instances: Vec<_> = scope
            .model
            .rows("occurrences")
            .iter()
            .filter(|row| {
                row.pointer("/prototype/definition").and_then(Value::as_str) == Some(definition)
            })
            .collect();
        if !instances.is_empty()
            && instances.iter().all(|row| {
                row.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| concealed_occurrences.contains(id))
            })
        {
            bodies.extend(owned.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        let timeline = super::timeline::scoped::read(view, definition);
        if timeline.source != crate::ir_read::Source::Design {
            return Err(format!(
                "visibility timeline is incomplete: {:?}",
                timeline.fallback
            ));
        }
        let members: BTreeSet<_> = timeline
            .rows
            .iter()
            .flat_map(|r| r.members.iter())
            .collect();
        let mut suppressed_features = BTreeSet::new();
        for feature in scope.design.rows("features") {
            let id = feature
                .get("id")
                .and_then(Value::as_str)
                .ok_or("a feature has no identity")?;
            if !members.iter().any(|member| member.as_str() == id) {
                continue;
            }
            let suppressed =
                super::suppressed(feature)?.ok_or("feature suppression is not stated")?;
            if suppressed {
                suppressed_features.insert(id.to_owned());
            }
        }
        Ok(vec![Hidden {
            bodies,
            suppressed_features,
            occurrences,
            concealed_occurrences,
        }])
    })
}

/// Resolve the complete occurrence graph before exposing any inherited state.
fn occurrence_visibility(scope: Scope<'_>, overrides: &Value) -> Result<BTreeSet<String>, String> {
    let rows = scope.model.rows("occurrences");
    if rows.len() > 100_000 {
        return Err("visibility occurrence limit reached".into());
    }
    let mut parents = BTreeMap::new();
    let mut hidden = BTreeSet::new();
    for row in rows {
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .ok_or("an occurrence has no identity")?;
        let parent = row.pointer("/parent/occurrence").and_then(Value::as_str);
        if parents.insert(id, parent).is_some() {
            return Err("an occurrence identity is repeated".into());
        }
        let state = overrides.get(id);
        if let Some(state) = state {
            let fields = state
                .as_object()
                .ok_or("occurrence state is not supported yet")?;
            if fields
                .keys()
                .any(|key| !matches!(key.as_str(), "visible" | "suppressed"))
            {
                return Err("occurrence state fields are not supported yet".into());
            }
        }
        let flag = |key: &str| -> Result<Option<bool>, String> {
            match state
                .and_then(|state| state.get(key))
                .or_else(|| row.get(key))
            {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Bool(value)) => Ok(Some(*value)),
                Some(value) if value.get("kind").and_then(Value::as_str) == Some("literal") => {
                    value
                        .get("value")
                        .and_then(Value::as_bool)
                        .map(Some)
                        .ok_or_else(|| "occurrence state is not supported yet".into())
                }
                _ => Err("occurrence state is not supported yet".into()),
            }
        };
        if flag("visible")? == Some(false) || flag("suppressed")? == Some(true) {
            hidden.insert(id.to_owned());
        }
    }
    if overrides
        .as_object()
        .into_iter()
        .flat_map(|map| map.keys())
        .any(|id| !parents.contains_key(id.as_str()))
    {
        return Err("an occurrence override has no occurrence".into());
    }
    for id in parents.keys() {
        let mut current = Some(*id);
        let mut path = BTreeSet::new();
        let mut concealed = false;
        while let Some(node) = current {
            if path.len() >= 64 || !path.insert(node) {
                return Err("occurrence ancestry is cyclic or exceeds the depth limit".into());
            }
            concealed |= hidden.contains(node);
            current = *parents.get(node).ok_or("an occurrence parent is missing")?;
        }
        if concealed {
            hidden.insert((*id).to_owned());
        }
    }
    Ok(hidden)
}

/// Read one complete scope from a decoded document, declining unsupported facts atomically.
/// This snapshot includes geometry; ordinary history readers do not pay that cost.
pub fn snapshot(
    ir: &cadmpeg_ir::CadIr,
    definition: &str,
) -> Result<ScopeRead<Hidden, String>, serde_json::Error> {
    let view = ReadView::from_document(serde_json::to_value(ir)?);
    Ok(read(&view, definition))
}
