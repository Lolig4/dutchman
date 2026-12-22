//! Conservative candidate loops when design history has no reader-specific loop table.
use serde_json::{json, Value};

// This is only candidate discovery. Existing loop-region proof and body comparison
// still decide whether any candidate may be kept. Limit quadratic endpoint matching.
const MAX_LINES: usize = 256;

pub(in crate::history) fn recover(entities: &[&Value]) -> Option<Value> {
    let mut edges = Vec::new();
    for entity in entities {
        if entity.get("construction").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let geometry = entity.get("geometry")?;
        if geometry.get("kind").and_then(Value::as_str) != Some("line") {
            return None;
        }
        let point = |key| {
            let p = geometry.get(key)?;
            let u = p.get("u")?.as_f64()?;
            let v = p.get("v")?.as_f64()?;
            (u.is_finite() && v.is_finite()).then_some([u, v])
        };
        let a = point("start")?;
        let b = point("end")?;
        if a == b || edges.len() >= MAX_LINES {
            return None;
        }
        edges.push((entity.get("id")?.as_str()?, a, b));
    }
    if edges.is_empty() {
        return None;
    }
    // Exact endpoint correspondence only: no tolerance-based snapping or branch choice.
    for (_, a, b) in &edges {
        for endpoint in [a, b] {
            if edges
                .iter()
                .flat_map(|(_, a, b)| [a, b])
                .filter(|p| *p == endpoint)
                .count()
                != 2
            {
                return None;
            }
        }
    }
    let mut profiles = Vec::new();
    while !edges.is_empty() {
        let (id, start, mut end) = edges.remove(0);
        let mut ring = vec![json!({"entity":id})];
        while end != start {
            // Recover only consistently directed rings. Reverse-oriented cases
            // keep the existing refusal rather than inventing boundary orientation.
            let at = edges.iter().position(|(_, a, _)| *a == end)?;
            let (id, _, next) = edges.remove(at);
            ring.push(json!({"entity":id}));
            end = next;
        }
        if ring.len() < 3 {
            return None;
        }
        profiles.push(json!(ring));
    }
    Some(json!({"profiles":profiles}))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn recovers_separate_rings_and_refuses_branches_and_open_chains() {
        let square = |offset: f64| {
            let p = [
                [offset, 0.0],
                [offset + 1.0, 0.0],
                [offset + 1.0, 1.0],
                [offset, 1.0],
            ];
            (0..4)
                .map(|i| {
                    json!({"id":format!("{offset}-{i}"),"geometry":{
                "kind":"line","start":{"u":p[i][0],"v":p[i][1]},
                "end":{"u":p[(i+1)%4][0],"v":p[(i+1)%4][1]}}})
                })
                .collect::<Vec<_>>()
        };
        let mut entities = square(0.0);
        entities.extend(square(3.0));
        let refs = entities.iter().collect::<Vec<_>>();
        let recovered = recover(&refs).unwrap();
        assert_eq!(recovered["profiles"].as_array().unwrap().len(), 2);
        assert_eq!(recovered["profiles"][0][0]["entity"], "0-0");
        assert_eq!(
            super::super::super::crossing::loop_regions(&recovered, &refs),
            Some(vec![vec![0], vec![1]])
        );
        let mut crossed = square(0.0);
        crossed.extend(square(0.5));
        let refs = crossed.iter().collect::<Vec<_>>();
        let recovered = recover(&refs).unwrap();
        assert!(super::super::super::crossing::loop_regions(&recovered, &refs).is_none());
        entities.pop();
        assert!(recover(&entities.iter().collect::<Vec<_>>()).is_none());
        entities = square(0.0);
        entities.push(json!({"id":"branch","geometry":{"kind":"line",
            "start":{"u":0.0,"v":0.0},"end":{"u":2.0,"v":2.0}}}));
        assert!(recover(&entities.iter().collect::<Vec<_>>()).is_none());
        let mut excessive = square(0.0);
        while excessive.len() <= MAX_LINES {
            excessive.extend(square(3.0));
        }
        assert!(recover(&excessive.iter().collect::<Vec<_>>()).is_none());
        let mut nonfinite = square(0.0);
        nonfinite[0]["geometry"]["start"]["u"] = Value::Null;
        assert!(recover(&nonfinite.iter().collect::<Vec<_>>()).is_none());
    }
}
