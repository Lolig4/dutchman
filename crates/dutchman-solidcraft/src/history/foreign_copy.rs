//! A body another component built, taken by a step of this one, written as a copy of that
//! body instead of the import of its recorded shape.
//!
//! The copy is a move that keeps its source, in the source's component right after the step
//! that leaves the body as the taker finds it, followed by a transfer into the taker's
//! component. Later changes to the source body come after the copy and don't reach it.

use std::collections::BTreeMap;

use serde_json::{json, Value};

/// On an import of another component's recorded body: the source feature that left the body
/// in that shape, or null where none is known.
pub(crate) const OF: &str = "_copy_of";
/// Beside [`OF`]: the source's id of the body.
pub(crate) const BODY: &str = "_copy_body";
/// On a feature written here: it needs the features before it in the source component.
const LINKED: &str = "_linked_copy";

fn component(feature: &Value) -> u64 {
    feature
        .get("component")
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

fn id(feature: &Value) -> Option<u64> {
    feature.get("id").and_then(Value::as_u64)
}

/// The one body a written feature leaves, by the name it gives or picks; of several the one that
/// is known by name to be the source's `wanted`.
fn body_of<'a>(
    feature: &'a Value,
    wanted: Option<&str>,
    known: &[(String, String)],
) -> Option<&'a str> {
    let names = feature
        .get("body_names")
        .or_else(|| feature.get("bodies"))?;
    match names.as_array()?.as_slice() {
        [name] => name.as_str(),
        names => {
            let is = |name: &&str| {
                known
                    .iter()
                    .any(|(id, held)| Some(id.as_str()) == wanted && held == name)
            };
            let mut found = names.iter().filter_map(Value::as_str).filter(is);
            found.next().filter(|_| found.next().is_none())
        }
    }
}

/// Replaces each marked import among `features` by a copy, where `written_from` holds the
/// source step, `known` the bodies made for other components (source id, name), and `admit` allows a body to go from the first component to the second, else
/// says why not. Gives each marked import's name with what became of it.
pub(crate) fn link(
    features: &mut Vec<Value>,
    written_from: &BTreeMap<String, Vec<u64>>,
    known: &[(String, String)],
    admit: &dyn Fn(u64, u64) -> Result<(), &'static str>,
    next_id: &mut u64,
) -> Vec<(String, Result<(), String>)> {
    let mut marked = Vec::new();
    for feature in features.iter_mut() {
        let own = id(feature);
        if let Some(of) = feature.as_object_mut().and_then(|f| f.remove(OF)) {
            let body = feature.as_object_mut().and_then(|f| f.remove(BODY));
            let text = |value: &Value| value.as_str().map(str::to_owned);
            marked.extend(own.map(|own| (own, text(&of), body.as_ref().and_then(text))));
        }
    }
    let outcomes = marked
        .into_iter()
        .filter_map(|(import, of, wanted)| {
            let name = features
                .iter()
                .find(|f| id(f) == Some(import))?
                .get("name")?
                .as_str()?
                .to_owned();
            let outcome = match of {
                Some(of) => {
                    let of = written_from.get(&of);
                    let name = |f: &Value| body_of(f, wanted.as_deref(), known).map(str::to_owned);
                    link_one(features, import, of, &name, admit, next_id)
                }
                None => Err("no step of the other component is known to leave it".to_owned()),
            };
            Some((name, outcome))
        })
        .collect();
    for feature in features.iter_mut() {
        if let Some(fields) = feature.as_object_mut() {
            fields.remove(LINKED);
        }
    }
    outcomes
}

/// The report's line for an import that stayed; none where a copy was written instead.
pub(crate) fn note(import: &str, outcome: &Result<(), String>) -> Option<String> {
    let why = outcome.as_ref().err()?;
    Some(format!(
        "{import}: the recorded shape of another component's body is imported; later edits of \
         its source do not reach it ({why})"
    ))
}

fn link_one(
    features: &mut Vec<Value>,
    import: u64,
    written: Option<&Vec<u64>>,
    left_by: &dyn Fn(&Value) -> Option<String>,
    admit: &dyn Fn(u64, u64) -> Result<(), &'static str>,
    next_id: &mut u64,
) -> Result<(), String> {
    let at = |features: &[Value], wanted: u64| features.iter().position(|f| id(f) == Some(wanted));
    let taken = at(features, import).ok_or("the import is gone")?;
    let step = written
        .into_iter()
        .flatten()
        .filter_map(|&step| at(features, step))
        .max()
        .ok_or("the step that leaves that body is not written")?;
    let (Some(source), Some(target)) = (features.get(step), features.get(taken)) else {
        return Err("the import is gone".to_owned());
    };
    let (from, to) = (component(source), component(target));
    if from == to {
        return Err("that body belongs to the same component".to_owned());
    }
    admit(from, to)?;
    let body = left_by(source).ok_or("the step that leaves that body names no single body")?;
    let copy = body_of(target, None, &[])
        .ok_or("the import names no single body")?
        .to_owned();
    // The source component's features up to the step, which have to come before the taker.
    let late: Vec<usize> = (taken..=step)
        .filter(|&i| features.get(i).is_some_and(|f| component(f) == from))
        .collect();
    if late
        .iter()
        .any(|&i| features.get(i).is_some_and(|f| f.get(LINKED).is_some()))
    {
        return Err("the two components take bodies from each other".to_owned());
    }
    let mut moved: Vec<Value> = late.iter().rev().map(|&i| features.remove(i)).collect();
    moved.reverse();
    let after = if moved.is_empty() {
        step + 1
    } else {
        let after = taken + moved.len();
        features.splice(taken..taken, moved);
        after
    };
    let mut new_id = || {
        let id = *next_id;
        *next_id += 1;
        id
    };
    let (move_id, transfer_id) = (new_id(), new_id());
    let identity = json!([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0]
    ]);
    let written = [
        json!({"id": move_id, "name": format!("Copy of {copy}"), "type": "move", "suppressed": false,
            "component": from, "bodies": [body], "body_names": [copy], "copy": true,
            "translate": ["0 mm", "0 mm", "0 mm"]}),
        json!({"id": transfer_id, "name": format!("Transfer of {copy}"), "type": "body_transfer",
            "suppressed": false, "component": to, "bodies": [copy], "from": from, "to": to,
            "transform": identity, LINKED: true}),
    ];
    features.splice(after..after, written);
    let taken = at(features, import).ok_or("the import is gone")?;
    features.remove(taken);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feature(id: u64, component: u64, body: &str) -> Value {
        json!({"id": id, "name": format!("F{id}"), "component": component, "body_names": [body]})
    }

    fn import(id: u64, component: u64, body: &str, of: &str) -> Value {
        let mut row = feature(id, component, body);
        row[OF] = json!(of);
        row
    }

    fn written(of: &str, id: u64) -> BTreeMap<String, Vec<u64>> {
        [(of.to_owned(), vec![id])].into()
    }

    fn names(features: &[Value]) -> Vec<String> {
        let name = |f: &Value| f["name"].as_str().unwrap_or("").to_owned();
        features.iter().map(name).collect()
    }

    #[test]
    fn an_import_becomes_a_copy_right_after_the_step_that_leaves_the_body() {
        // The source component is written after the taker, and changes its body again.
        let mut features = vec![
            import(1, 1, "Tool (2)", "move"),
            feature(2, 1, "Target"),
            feature(3, 2, "Tool"),
            feature(4, 2, "Tool"),
        ];
        let mut next = 5;
        let done = link(
            &mut features,
            &written("move", 3),
            &[],
            &|_, _| Ok(()),
            &mut next,
        );
        assert_eq!(done, [("F1".to_owned(), Ok(()))]);
        assert_eq!(
            names(&features),
            ["F3", "Copy of Tool (2)", "Transfer of Tool (2)", "F2", "F4"]
        );
        assert_eq!(features[1]["bodies"], json!(["Tool"]));
        assert_eq!(features[1]["component"], json!(2));
        assert_eq!(features[2]["to"], json!(1));
        assert_eq!(next, 7);
    }

    #[test]
    fn an_import_stays_where_its_source_step_is_not_written() {
        let mut features = vec![import(1, 1, "Tool", "move")];
        let done = link(&mut features, &BTreeMap::new(), &[], &|_, _| Ok(()), &mut 2);
        assert_eq!(
            done[0].1,
            Err("the step that leaves that body is not written".to_owned())
        );
        assert_eq!(features, [feature(1, 1, "Tool")]);
    }

    #[test]
    fn components_that_take_bodies_from_each_other_keep_the_import() {
        // 1 takes what 2 builds only after 2 has taken what 1 builds after that.
        let mut features = vec![
            import(1, 1, "B (2)", "b"),
            feature(2, 1, "A"),
            import(3, 2, "A (2)", "a"),
            feature(4, 2, "B"),
        ];
        let mut from = written("a", 2);
        from.extend(written("b", 4));
        let done = link(&mut features, &from, &[], &|_, _| Ok(()), &mut 5);
        assert_eq!(done[0].1, Ok(()));
        assert_eq!(
            done[1].1,
            Err("the two components take bodies from each other".to_owned())
        );
        assert!(features
            .iter()
            .all(|f| f.get(OF).is_none() && f.get(LINKED).is_none()));
    }

    #[test]
    fn only_an_import_that_stays_gets_a_line_in_the_report() {
        let mut unknown = feature(1, 1, "Tool");
        unknown["name"] = json!("Cut import of body 7 (recorded shape)");
        unknown[OF] = Value::Null;
        let mut features = vec![
            unknown,
            import(2, 1, "Other", "move"),
            feature(3, 2, "Source"),
        ];
        let done = link(
            &mut features,
            &written("move", 3),
            &[],
            &|_, _| Ok(()),
            &mut 4,
        );
        let lines: Vec<String> = done.iter().filter_map(|(n, o)| note(n, o)).collect();
        assert_eq!(lines.len(), 1, "{done:?}");
        assert!(lines[0].starts_with("Cut import of body 7"), "{lines:?}");
        assert!(lines[0].contains("later edits of its source do not reach it"));
    }

    #[test]
    fn a_step_that_leaves_several_bodies_gives_the_one_known_by_name() {
        let build = || {
            let mut source = feature(1, 2, "A");
            source["body_names"] = json!(["A", "B"]);
            let mut taker = import(2, 1, "Tool", "move");
            taker[BODY] = json!("source-b");
            vec![source, taker]
        };
        let known = [("source-b".to_owned(), "B".to_owned())];
        let admit = |_: u64, _: u64| Ok(());
        let mut features = build();
        let done = link(&mut features, &written("move", 1), &known, &admit, &mut 3);
        assert_eq!(done[0].1, Ok(()));
        assert_eq!(features[1]["bodies"], json!(["B"]));

        let mut features = build();
        let done = link(&mut features, &written("move", 1), &[], &admit, &mut 3);
        assert!(done[0].1.is_err());
        assert!(features.iter().all(|f| f.get(BODY).is_none()));
    }
}
