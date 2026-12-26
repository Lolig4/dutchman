//! The curves SolidCraft finds a feature's picked sketch regions by.
//!
//! The converter writes a picked region as a point in it. After an edit that moves the outline
//! past the point, it lies in another region. A feature made in SolidCraft stores the curves
//! around each region and the side of them it lies on. So SolidCraft is asked for those of every
//! point, by a trial extrude that is never kept. Regions between the same curves are told apart
//! by those sides alone; which of them a point is in is asked of the solids over them. A point
//! that this does not settle stays a point.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde_json::{json, Value};

use crate::evaluator::{failed, SolidCraftEvaluator};

/// The most points asked about in one design.
const MOST: usize = 4096;

/// The most picks SolidCraft takes in one selection of several kinds.
const MOST_MIXED: usize = 256;

const TRIAL: &str = "Region trial";

/// A feature's points, by its place in the timeline.
struct Picking<'a> {
    at: usize,
    sketch: u64,
    points: Vec<&'a Value>,
}

/// A point of a sketch, by the sketch's id and the point as written.
type Spot = (u64, String);

fn picking(features: &[Value]) -> Vec<Picking<'_>> {
    features
        .iter()
        .enumerate()
        .filter_map(|(at, feature)| picks(at, feature))
        .collect()
}

fn picks(at: usize, feature: &Value) -> Option<Picking<'_>> {
    let profiles = feature.get("profiles")?;
    if profiles.get("type")?.as_str()? != "points" {
        return None;
    }
    Some(Picking {
        at,
        sketch: feature.get("sketch")?.as_u64()?,
        points: profiles.get("points")?.as_array()?.iter().collect(),
    })
}

/// The selections by curves of the features of `document` that pick regions by points, by the
/// place of the feature.
pub(crate) fn by_curves(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    document: &Value,
    timeout: Duration,
) -> BTreeMap<usize, Value> {
    let features: &[Value] = document
        .get("features")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    let picking = picking(features);
    let mut sketches: BTreeMap<u64, BTreeMap<String, &Value>> = BTreeMap::new();
    for feature in &picking {
        let points = sketches.entry(feature.sketch).or_default();
        points.extend(feature.points.iter().map(|p| (p.to_string(), *p)));
    }
    let count: usize = sketches.values().map(BTreeMap::len).sum();
    if count == 0 || count > MOST {
        return BTreeMap::new();
    }
    let place = |id: u64| {
        features
            .iter()
            .position(|f| f.get("id").and_then(Value::as_u64) == Some(id))
    };
    // Later sketches first: a trial moves only the steps after it.
    let mut order: Vec<(usize, u64)> = sketches
        .keys()
        .filter_map(|&id| Some((place(id)?, id)))
        .collect();
    order.sort_unstable_by(|a, b| b.cmp(a));
    let (mut found, alike) = alone(cli, design, &order, &sketches, timeout);
    found.extend(between_same_curves(cli, design, &alike, timeout));
    picking
        .iter()
        .filter_map(|feature| {
            let picks: Vec<Value> = feature
                .points
                .iter()
                .map(|point| {
                    found
                        .get(&(feature.sketch, point.to_string()))
                        .cloned()
                        .unwrap_or_else(|| json!({"type": "points", "points": [point]}))
                })
                .collect();
            Some((feature.at, selection(&picks)?))
        })
        .collect()
}

/// `picks`, each of one region, as one selection; `None` when it would hold points only.
fn selection(picks: &[Value]) -> Option<Value> {
    let kind = |pick: &Value| pick.get("type").and_then(Value::as_str).map(str::to_owned);
    let kinds: BTreeSet<Option<String>> = picks.iter().map(kind).collect();
    let joined = |key: &str| -> Vec<Value> {
        picks
            .iter()
            .filter_map(|pick| pick.get(key)?.as_array())
            .flatten()
            .cloned()
            .collect()
    };
    let mut kinds = kinds.into_iter();
    match (kinds.next()??.as_str(), kinds.next()) {
        ("points", None) => None,
        ("curves", None) => {
            // Sides are stated for every loop, empty where there are none, or left out.
            let sides: Vec<Value> = picks
                .iter()
                .map(|pick| {
                    pick.pointer("/sides/0")
                        .cloned()
                        .unwrap_or_else(|| json!([]))
                })
                .collect();
            let mut selection = json!({"type": "curves", "loops": joined("loops")});
            if sides.iter().any(|side| side != &json!([])) {
                selection["sides"] = json!(sides);
            }
            Some(selection)
        }
        ("sided_curves", None) => Some(json!({"type": "sided_curves", "loops": joined("loops")})),
        _ => (picks.len() <= MOST_MIXED).then(|| json!({"type": "mixed", "picks": picks})),
    }
}

fn trial(sketch: u64, pick: &Value) -> [Value; 2] {
    [
        json!({"command": "solid.extrude", "params": {
            "sketch": sketch, "distance": "1 mm", "operation": "new_body",
            "profiles": [pick], "exact_regions": true, "name": TRIAL}}),
        json!({"command": "timeline.inspect", "params": {"feature": TRIAL}}),
    ]
}

fn drop_trial() -> Value {
    json!({"command": "timeline.delete", "params": {"feature": TRIAL}})
}

/// What a trial stored, when it is one region by its curves.
fn stored<'a>(shown: &'a Value, kind: &str) -> Option<&'a Value> {
    let profiles = shown.pointer("/definition/profiles")?;
    (profiles.get("type")?.as_str()? == kind && profiles.get("loops")?.as_array()?.len() == 1)
        .then_some(profiles)
}

/// The body a trial made.
fn body_of(shown: &Value) -> Option<&str> {
    match shown
        .pointer("/definition/body_names")?
        .as_array()?
        .as_slice()
    {
        [name] => name.as_str(),
        _ => None,
    }
}

fn inside(class: &Value) -> bool {
    class.get("class").and_then(Value::as_str) == Some("inside")
}

/// The timeline rolled to just behind the feature at `at`.
fn rolled_behind(at: usize) -> Value {
    json!({"command": "timeline.rollback", "params": {"position": at.saturating_add(1)}})
}

/// The answers to `script`, when there is one to every command.
fn ask(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    script: &[Value],
    timeout: Duration,
) -> Option<Vec<Value>> {
    if script.is_empty() {
        return None;
    }
    let answers = cli.run(design, script, timeout, "region picks").ok()?;
    (answers.len() == script.len() && !answers.iter().any(failed)).then_some(answers)
}

/// A sketch with points in regions that share their curves with another region.
struct Alike {
    at: usize,
    sketch: u64,
    /// Those points, and where they are above the sketch, in the solids over its regions.
    points: Vec<(String, [f64; 3])>,
    /// The places of the regions that share their curves with another.
    regions: Vec<u64>,
}

/// The selections of the points whose regions their curves alone tell, and what is left.
fn alone(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    order: &[(usize, u64)],
    sketches: &BTreeMap<u64, BTreeMap<String, &Value>>,
    timeout: Duration,
) -> (BTreeMap<Spot, Value>, Vec<Alike>) {
    let (mut found, mut left) = (BTreeMap::new(), Vec::new());
    let mut script = Vec::new();
    for (at, id) in order {
        script.push(rolled_behind(*at));
        script.push(json!({"command": "sketch.inspect", "params": {"sketch": id}}));
        for point in sketches.get(id).into_iter().flat_map(BTreeMap::values) {
            script.extend(trial(*id, &json!({"point": point})));
            script.push(drop_trial());
        }
    }
    let Some(answers) = ask(cli, design, &script, timeout) else {
        return (found, left);
    };
    let mut answers = answers.iter();
    for (at, id) in order {
        let shown = answers.nth(1);
        let mut apart = Vec::new();
        for (name, point) in sketches.get(id).into_iter().flatten() {
            let trial = answers.nth(1);
            answers.next();
            match trial.and_then(|t| stored(t, "curves")) {
                Some(pick) => {
                    found.insert((*id, name.clone()), pick.clone());
                }
                None => apart.push((name, *point)),
            }
        }
        let Some(shown) = shown.filter(|_| !apart.is_empty()) else {
            continue;
        };
        let points = apart
            .into_iter()
            .filter_map(|(name, point)| Some((name.clone(), above(shown, point)?)))
            .collect();
        left.push(Alike {
            at: *at,
            sketch: *id,
            points,
            regions: sharing(shown),
        });
    }
    (found, left)
}

/// The place in the world half a millimetre above `point` on the sketch plane of `shown`.
fn above(shown: &Value, point: &Value) -> Option<[f64; 3]> {
    let plane = shown.get("world_plane")?;
    let axis =
        |key: &str| -> Option<[f64; 3]> { serde_json::from_value(plane.get(key)?.clone()).ok() };
    let (origin, x, y) = (axis("origin")?, axis("x_dir")?, axis("y_dir")?);
    let up = [
        x[1] * y[2] - x[2] * y[1],
        x[2] * y[0] - x[0] * y[2],
        x[0] * y[1] - x[1] * y[0],
    ];
    let at: [f64; 2] = serde_json::from_value(point.clone()).ok()?;
    let on = |o: f64, x: f64, y: f64, up: f64| o + at[0] * x + at[1] * y + 0.5 * up;
    Some([
        on(origin[0], x[0], y[0], up[0]),
        on(origin[1], x[1], y[1], up[1]),
        on(origin[2], x[2], y[2], up[2]),
    ])
}

/// The places of the regions of an inspected sketch that lie between the same curves as another.
fn sharing(shown: &Value) -> Vec<u64> {
    let mut places: BTreeMap<Vec<&str>, Vec<u64>> = BTreeMap::new();
    let regions = shown.get("profiles").and_then(Value::as_array);
    for region in regions.into_iter().flatten() {
        let curves = region.get("curves").and_then(Value::as_array);
        let mut curves: Vec<&str> = curves
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        curves.sort_unstable();
        if let Some(index) = region.get("index").and_then(Value::as_u64) {
            places.entry(curves).or_default().push(index);
        }
    }
    let mut out: Vec<u64> = places
        .into_values()
        .filter(|p| p.len() > 1)
        .flatten()
        .collect();
    out.sort_unstable();
    out
}

/// The selections of points in regions that share their curves with another region: that of the
/// one region whose solid the point is in.
fn between_same_curves(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    left: &[Alike],
    timeout: Duration,
) -> BTreeMap<Spot, Value> {
    let mut found: BTreeMap<Spot, Value> = BTreeMap::new();
    // `second` is asked about each trial after it is made, given its number.
    let script = |second: &dyn Fn(&Alike, usize) -> Value| -> Vec<Value> {
        let mut script = Vec::new();
        let mut count = 0;
        for sketch in left {
            script.push(rolled_behind(sketch.at));
            for region in &sketch.regions {
                let [make, _] = trial(sketch.sketch, &json!(region));
                script.extend([make, second(sketch, count), drop_trial()]);
                count += 1;
            }
        }
        script
    };
    // SolidCraft numbers the bodies it makes, so what a trial's is called is asked first.
    let look = script(&|sketch, _| {
        let [_, look] = trial(sketch.sketch, &Value::Null);
        look
    });
    let Some(shown) = ask(cli, design, &look, timeout) else {
        return found;
    };
    let shown: Vec<&Value> = shown
        .iter()
        .filter(|a| a.get("definition").is_some())
        .collect();
    let bodies: Vec<&str> = shown.iter().filter_map(|shown| body_of(shown)).collect();
    if bodies.len()
        != left
            .iter()
            .map(|sketch| sketch.regions.len())
            .sum::<usize>()
    {
        return found;
    }
    let classify = script(&|sketch, count| {
        let points: Vec<[f64; 3]> = sketch.points.iter().map(|(_, at)| *at).collect();
        json!({"command": "inspect.classify_points",
            "params": {"body": bodies.get(count), "points": points}})
    });
    let Some(answers) = ask(cli, design, &classify, timeout) else {
        return found;
    };
    let mut trials = shown
        .iter()
        .zip(answers.iter().filter_map(|a| a.get("results")?.as_array()));
    for sketch in left {
        let mut held: BTreeMap<&str, Vec<Option<&Value>>> = BTreeMap::new();
        for (shown, classes) in trials.by_ref().take(sketch.regions.len()) {
            let pick = stored(shown, "sided_curves");
            for ((name, _), class) in sketch.points.iter().zip(classes) {
                if inside(class) {
                    held.entry(name).or_default().push(pick);
                }
            }
        }
        for (name, picks) in held {
            if let [Some(pick)] = picks.as_slice() {
                found.insert((sketch.sketch, name.to_owned()), (*pick).clone());
            }
        }
    }
    found
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A sketch of three regions. The first lies between curves of its own; the others, left
    /// and right of x = 20, between the same ones.
    #[derive(Debug, Default)]
    struct Host {
        /// Every region holds every point.
        everywhere: bool,
        asked: Mutex<Vec<Value>>,
    }

    fn region(x: f64) -> usize {
        usize::from(x > 10.0) + usize::from(x > 20.0)
    }

    impl SolidCraftEvaluator for Host {
        fn evaluate(&self, _: &[u8], _: Duration, _: &str) -> Result<Value, String> {
            Err("not asked for".to_owned())
        }

        fn run(
            &self,
            _: &[u8],
            commands: &[Value],
            _: Duration,
            _: &str,
        ) -> Result<Vec<Value>, String> {
            self.asked.lock().unwrap().extend(commands.iter().cloned());
            let mut shown = Value::Null;
            let (mut trial, mut made) = (0, 0);
            Ok(commands
                .iter()
                .map(|command| match command["command"].as_str().unwrap() {
                    "sketch.inspect" => json!({
                        "world_plane": {"origin": [0.0, 0.0, 3.0], "x_dir": [1.0, 0.0, 0.0],
                            "y_dir": [0.0, 1.0, 0.0]},
                        "profiles": [{"index": 0, "curves": ["l1"]},
                            {"index": 1, "curves": ["c1", "l2"]},
                            {"index": 2, "curves": ["l2", "c1"]}]}),
                    "solid.extrude" => {
                        let pick = &command["params"]["profiles"][0];
                        let by_point = pick["point"][0].as_f64().map(region);
                        made += 1;
                        trial = by_point.unwrap_or_else(|| pick.as_u64().unwrap() as usize);
                        let sided = json!([{"curve": "l2", "side": if trial == 1 {"left"} else {"right"}}]);
                        shown = match (trial, by_point) {
                            (0, _) => json!({"type": "curves", "loops": [["l1"]],
                                "sides": [[{"curve": "l1", "side": "left"}]]}),
                            (_, Some(_)) => json!({"type": "points", "points": [pick["point"]]}),
                            _ => json!({"type": "sided_curves", "loops": [sided]}),
                        };
                        json!({"ok": true})
                    }
                    "timeline.inspect" => json!({"error": null,
                        "definition": {"profiles": shown, "body_names": [format!("Body{made}")]}}),
                    "inspect.classify_points" => {
                        assert_eq!(command["params"]["body"], format!("Body{made}"));
                        let points = command["params"]["points"].as_array().unwrap();
                        let class = |at: &Value| {
                            assert_eq!(at[2], 3.5);
                            let there = region(at[0].as_f64().unwrap()) == trial;
                            json!({"class": if self.everywhere || there { "inside" } else { "outside" }})
                        };
                        json!({"results": points.iter().map(class).collect::<Vec<_>>()})
                    }
                    _ => json!({}),
                })
                .collect())
        }
    }

    fn design(points: &[Value]) -> Value {
        let mut features = vec![json!({"id": 7, "type": "sketch"})];
        features.extend(points.iter().map(|points| {
            json!({"type": "extrude", "sketch": 7,
                "profiles": {"type": "points", "points": points}})
        }));
        json!({ "features": features })
    }

    fn asked(host: &Host, points: &[Value]) -> BTreeMap<usize, Value> {
        by_curves(host, &[], &design(points), Duration::from_secs(1))
    }

    #[test]
    fn points_become_the_curves_around_their_regions() {
        let found = asked(&Host::default(), &[json!([[1.0, 1.0]])]);
        assert_eq!(
            found[&1],
            json!({"type": "curves", "loops": [["l1"]],
                "sides": [[{"curve": "l1", "side": "left"}]]})
        );
    }

    #[test]
    fn regions_between_the_same_curves_are_told_apart_by_the_point() {
        let host = Host::default();
        let found = asked(
            &host,
            &[json!([[25.0, 1.0]]), json!([[1.0, 1.0], [15.0, 1.0]])],
        );
        assert_eq!(
            found[&1],
            json!({"type": "sided_curves", "loops": [[{"curve": "l2", "side": "right"}]]})
        );
        assert_eq!(found[&2]["type"], "mixed");
        assert_eq!(found[&2]["picks"][0]["type"], "curves");
        assert_eq!(
            found[&2]["picks"][1]["loops"],
            json!([[{"curve": "l2", "side": "left"}]])
        );
    }

    #[test]
    fn a_point_that_could_be_in_several_regions_stays_a_point() {
        let host = Host {
            everywhere: true,
            ..Host::default()
        };
        let found = asked(
            &host,
            &[json!([[25.0, 1.0]]), json!([[1.0, 1.0], [15.0, 1.0]])],
        );
        assert!(!found.contains_key(&1));
        assert_eq!(
            found[&2]["picks"][1],
            json!({"type": "points", "points": [[15.0, 1.0]]})
        );
    }

    #[test]
    fn a_design_without_such_picks_is_not_asked_about() {
        let host = Host::default();
        assert!(asked(&host, &[]).is_empty());
        assert!(host.asked.lock().unwrap().is_empty());
    }
}
