//! Internal, transactional timeline reading. The existing projection stays unchanged.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::ir_read::{ReadView, Scope, ScopeRead};

use super::super::json::{kind, member, payload, text};

const MAX_DEPTH: usize = 16;
const MAX_RECORDS: usize = 100_000;

/// A rollback is a position in this container's direct membership, not a feature status.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ContainerPosition {
    pub(crate) container: String,
    pub(crate) rollback: Rollback,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Rollback {
    Unstated,
    End,
    Before {
        kind: String,
        id: String,
        index: usize,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Timeline {
    pub(crate) definition: String,
    pub(crate) members: Vec<String>,
    /// Includes nested containers; no feature is removed or marked suppressed.
    pub(crate) positions: Vec<ContainerPosition>,
}

/// Read one scope completely or retain its legacy reading and the precise reason.
pub(crate) fn read(view: &ReadView, definition: &str) -> ScopeRead<Timeline, String> {
    view.read_design_first(definition, |scope, record| {
        let timeline = timeline(scope, record)?;
        if timeline.members.is_empty() {
            Ok(Vec::new())
        } else {
            Ok(vec![timeline])
        }
    })
}

fn list<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| format!("the timeline's {key} list is not stated"))
}

fn timeline(scope: Scope<'_>, record: &Value) -> Result<Timeline, String> {
    let configurations: Vec<&Value> = scope.design.rows("configurations").iter().collect();
    if let Some(reason) = crate::design_history::configuration::overridden(&configurations, record)
    {
        return Err(reason);
    }
    if scope.design.rows("containers").len() > MAX_RECORDS
        || scope.design.rows("features").len() > MAX_RECORDS
    {
        return Err("the design has too many records".to_owned());
    }
    let mut containers = BTreeMap::new();
    for container in scope.design.rows("containers") {
        if containers.len() >= MAX_RECORDS {
            return Err("the design has too many containers".to_owned());
        }
        let id = text(payload(container), "id").ok_or("a container has no id")?;
        if containers.insert(id, container).is_some() {
            return Err(format!("the container id {id} is repeated"));
        }
    }
    let mut features = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for feature in scope.design.rows("features") {
        if features.len() >= MAX_RECORDS {
            return Err("the design has too many features".to_owned());
        }
        let id = text(feature, "id").ok_or("a feature has no id")?;
        if !features.insert(id) {
            duplicates.insert(id);
        }
    }
    let mut walk = Walk {
        containers,
        features,
        duplicates,
        independent: scope
            .design
            .rows("features")
            .iter()
            .filter(|feature| super::independent_group_feature(feature))
            .filter_map(|feature| text(feature, "id"))
            .collect(),
        visited: BTreeSet::new(),
        seen: BTreeSet::new(),
        positions: Vec::new(),
        count: 0,
    };
    let mut members = Vec::new();
    // Match projection: one productive timeline may stand beside independent
    // groups. Visit the timeline first without assigning an order to two body roots.
    let mut roots = Vec::new();
    let mut groups = Vec::new();
    for root in list(record, "roots")? {
        let id = root.as_str().ok_or("a scope root has no container id")?;
        let independent = walk.containers.get(id).is_some_and(|container| {
            let body = payload(container);
            kind(container) == Some("unordered")
                && text(body, "kind") == Some("group")
                && body
                    .get("members")
                    .and_then(Value::as_array)
                    .is_some_and(|members| {
                        members.iter().all(|entry| {
                            member(entry).is_some_and(|(what, target)| {
                                what == "feature" && walk.independent.contains(target)
                            })
                        })
                    })
        });
        if independent {
            groups.push(id);
        } else {
            roots.push(id);
        }
    }
    if roots.is_empty() && groups.len() > 1 {
        return Err("order is not established across scope roots".to_owned());
    }
    for id in roots {
        let branch = walk.container(id, 0)?;
        if !members.is_empty() && !branch.is_empty() {
            return Err("order is not established across scope roots".to_owned());
        }
        members.extend(branch);
    }
    for id in groups {
        members.extend(walk.container(id, 0)?);
    }
    Ok(Timeline {
        definition: scope.definition.to_owned(),
        members,
        positions: walk.positions,
    })
}

struct Walk<'a> {
    containers: BTreeMap<&'a str, &'a Value>,
    features: BTreeSet<&'a str>,
    duplicates: BTreeSet<&'a str>,
    independent: BTreeSet<&'a str>,
    visited: BTreeSet<String>,
    seen: BTreeSet<String>,
    positions: Vec<ContainerPosition>,
    count: usize,
}

impl Walk<'_> {
    fn container(&mut self, id: &str, depth: usize) -> Result<Vec<String>, String> {
        if depth > MAX_DEPTH {
            return Err("the containers nest too deeply".to_owned());
        }
        if !self.visited.insert(id.to_owned()) {
            return Err(format!("the container {id} is repeated or cyclic"));
        }
        let container = self
            .containers
            .get(id)
            .copied()
            .ok_or_else(|| format!("the container {id} is not stated"))?;
        let ordered = match kind(container) {
            Some("ordered") => true,
            Some("unordered") => false,
            _ => return Err(format!("the container {id} kind is not supported yet")),
        };
        let body = payload(container);
        let entries = list(body, "members")?;
        let mut members = Vec::new();
        let mut local = BTreeMap::new();
        let mut productive = 0usize;
        for (index, entry) in entries.iter().enumerate() {
            self.count = self
                .count
                .checked_add(1)
                .ok_or("too many container members")?;
            if self.count > MAX_RECORDS {
                return Err("the scope has too many container members".to_owned());
            }
            let (what, target) = member(entry).ok_or("a container member has no kind or id")?;
            if local.insert((what, target), index).is_some() {
                return Err(format!("a member of container {id} is repeated"));
            }
            let start = members.len();
            match what {
                "feature" => {
                    if !self.features.contains(target) || self.duplicates.contains(target) {
                        return Err(format!("the feature {target} is missing or ambiguous"));
                    }
                    if !self.seen.insert(target.to_owned()) {
                        return Err(format!(
                            "the feature {target} belongs to multiple memberships"
                        ));
                    }
                    members.push(target.to_owned());
                }
                "container" => members.extend(self.container(target, depth + 1)?),
                _ => return Err(format!("the member kind {what} is not supported yet")),
            }
            if members.len() > start {
                productive += 1;
            }
        }
        // A group nested in a history, holding features only, is the Fusion decoder's set of
        // sketch owners that no timeline item places: independent members, so any order builds
        // the same history. A group at the root, or one holding containers, can order features
        // that depend on each other, and like any other unordered container states no order.
        let feature_group = text(body, "kind") == Some("group")
            && entries.iter().all(|entry| {
                member(entry).is_some_and(|(what, target)| {
                    what == "feature" && (depth > 0 || self.independent.contains(target))
                })
            });
        if !ordered && !feature_group && productive > 1 {
            return Err(format!(
                "order is not established in unordered container {id}"
            ));
        }
        let rollback = match body.get("rollback") {
            None => Rollback::Unstated,
            Some(value) => match kind(value) {
                Some("end") => Rollback::End,
                Some("before") if ordered => {
                    let (what, target) =
                        member(payload(value)).ok_or("rollback names no member")?;
                    let index = local
                        .get(&(what, target))
                        .copied()
                        .ok_or_else(|| format!("rollback names a member outside container {id}"))?;
                    Rollback::Before {
                        kind: what.to_owned(),
                        id: target.to_owned(),
                        index,
                    }
                }
                _ => {
                    return Err(format!(
                        "rollback position in container {id} is not supported yet"
                    ))
                }
            },
        };
        self.positions.push(ContainerPosition {
            container: id.to_owned(),
            rollback,
        });
        Ok(members)
    }
}

#[cfg(test)]
mod tests;
