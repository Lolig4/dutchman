//! The faces of a body with those of one surface counted once, by one rule for the recorded
//! bodies and the replayed ones.
//!
//! How many faces a kernel holds depends on where it splits them: one wall may be two, a full
//! round one two halves. SolidCraft joins the faces of one surface in the count it shows, and
//! how near two surfaces must be for that differs between its versions. So where only the
//! counts differ, both bodies are counted here by what the faces' own edges allow.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{json, Value};

use super::{
    has_face_count, replayed_edge, replayed_face, within, Placed, ReplayedEdge, ReplayedFace,
    StoredBody, VOLUME_TOLERANCE,
};
use crate::evaluator::transport_stop;
use crate::tolerances::{FACE_DIRECTION, FACE_POSITION_MM};
use crate::SolidCraftEvaluator;

type V3 = [f64; 3];

/// Bodies with more faces or edges than this keep the count SolidCraft shows.
const LIMIT: usize = 20_000;

fn dot(a: V3, b: V3) -> f64 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}

fn minus([ax, ay, az]: V3, [bx, by, bz]: V3) -> V3 {
    [ax - bx, ay - by, az - bz]
}

/// The surface of a face that can continue in its neighbor. Normals and axes have length one.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Surface {
    /// `normal` points out of the material.
    Plane {
        normal: V3,
        point: V3,
    },
    Cylinder {
        axis: V3,
        origin: V3,
        radius: f64,
    },
}

impl Surface {
    /// How far `p` is from the surface.
    pub(crate) fn off(&self, p: V3) -> f64 {
        match self {
            Surface::Plane { normal, point } => dot(minus(p, *point), *normal).abs(),
            Surface::Cylinder {
                axis,
                origin,
                radius,
            } => {
                let from = minus(p, *origin);
                let along = dot(from, *axis);
                let off = minus(from, axis.map(|part| part * along));
                (dot(off, off).sqrt() - radius).abs()
            }
        }
    }

    /// Whether `other` can be a part of the same surface, with its material on the same side.
    /// Round walls that share an edge have it there anyway.
    fn alike(&self, other: &Surface) -> bool {
        match (self, other) {
            (Surface::Plane { normal: a, .. }, Surface::Plane { normal: b, .. }) => {
                dot(*a, *b) > 0.0
            }
            (
                Surface::Cylinder {
                    axis: a, radius: r, ..
                },
                Surface::Cylinder {
                    axis: b, radius: s, ..
                },
            ) => {
                let square = 1.0 - dot(*a, *b).powi(2);
                (r - s).abs() <= FACE_POSITION_MM && square <= FACE_DIRECTION.powi(2)
            }
            _ => false,
        }
    }
}

/// An edge of a body: its ends and its middle, where they are known, and the faces that use it.
pub(crate) type Used = (Option<[V3; 3]>, Vec<usize>);

/// Whether two edges run along the same line, in either direction.
fn along([a, middle, b]: [V3; 3], [c, other, d]: [V3; 3]) -> bool {
    let near = |p: V3, q: V3| dot(minus(p, q), minus(p, q)) <= FACE_POSITION_MM.powi(2);
    near(middle, other) && ((near(a, c) && near(b, d)) || (near(a, d) && near(b, c)))
}

/// The pairs of faces that meet along a line. More than two do where another wall of the body
/// only touches it, as a round one does along its tangent; the faces beside it still continue in
/// each other. One kernel holds a single edge with all of them there, another an edge for every
/// two.
pub(crate) fn meeting(mut edges: Vec<Used>) -> Vec<(usize, usize)> {
    let height = |(line, _): &Used| line.map_or(f64::INFINITY, |[_, [x, ..], _]| x);
    edges.sort_by(|a, b| height(a).total_cmp(&height(b)));
    let mut pairs = Vec::new();
    for (at, edge) in edges.iter().enumerate() {
        let (line, users) = edge;
        let mut users = users.clone();
        let beside = edges.iter().skip(at.saturating_add(1));
        for other in beside.take_while(|other| height(other) - height(edge) <= FACE_POSITION_MM) {
            if line.zip(other.0).is_some_and(|(a, b)| along(a, b)) {
                users.extend(&other.1);
            }
        }
        users.sort_unstable();
        users.dedup();
        while let Some(last) = users.pop() {
            pairs.extend(users.iter().map(|other| (*other, last)));
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    pairs
}

/// How many faces fewer there are when those that share an edge and lie on one surface count
/// as one. `shared` pairs the faces by their edges, and `holds` says whether a surface holds
/// the whole boundary of a face. Faces are joined only while the surface of one of them holds
/// every one, so that a run of walls that each bend a little is not one face.
pub(crate) fn joined(
    surfaces: &[Option<Surface>],
    shared: &[(usize, usize)],
    holds: impl Fn(&Surface, usize) -> bool,
) -> usize {
    let mut groups: Vec<usize> = (0..surfaces.len()).collect();
    let mut joined = 0usize;
    for (a, b) in shared {
        let (Some(&first), Some(&second)) = (groups.get(*a), groups.get(*b)) else {
            continue;
        };
        if first == second {
            continue;
        }
        let members: Vec<(usize, Option<Surface>)> = groups
            .iter()
            .zip(surfaces)
            .enumerate()
            .filter(|(_, (group, _))| **group == first || **group == second)
            .map(|(at, (_, surface))| (at, *surface))
            .collect();
        let in_one = members.iter().any(|(_, host)| {
            host.is_some_and(|host| {
                members.iter().all(|(at, other)| {
                    other.is_some_and(|other| host.alike(&other)) && holds(&host, *at)
                })
            })
        });
        if in_one {
            for group in &mut groups {
                if *group == second {
                    *group = first;
                }
            }
            joined = joined.saturating_add(1);
        }
    }
    joined
}

/// The number of `faces` of a replayed body when those of one surface count as one. `None`
/// when a face's name does not tell it apart from another.
fn count(faces: &[ReplayedFace], edges: &[ReplayedEdge]) -> Option<u64> {
    if faces.len() > LIMIT || edges.len() > LIMIT {
        return None;
    }
    let mut named = HashMap::new();
    for (at, face) in faces.iter().enumerate() {
        if named.insert(face.name.as_str(), at).is_some() {
            return None;
        }
    }
    let surfaces: Vec<Option<Surface>> = faces
        .iter()
        .map(|face| match (face.cylinder, face.normal) {
            (Some(round), _) => Some(Surface::Cylinder {
                axis: round.axis,
                origin: round.origin,
                radius: round.radius,
            }),
            (_, Some(normal)) => Some(Surface::Plane {
                normal,
                point: face.point,
            }),
            _ => None,
        })
        .collect();
    let mut around: Vec<Vec<V3>> = vec![Vec::new(); faces.len()];
    let mut used: Vec<Used> = Vec::new();
    for edge in edges {
        let mut sides = Vec::new();
        for name in edge.faces()? {
            let at = *named.get(name)?;
            if !sides.contains(&at) {
                sides.push(at);
            }
        }
        for at in &sides {
            around
                .get_mut(*at)?
                .extend([edge.start, edge.mid, edge.end]);
        }
        used.push((Some([edge.start, edge.mid, edge.end]), sides));
    }
    let shared = meeting(used);
    let fewer = joined(&surfaces, &shared, |surface, at| {
        around.get(at).is_some_and(|points| {
            !points.is_empty() && points.iter().all(|p| surface.off(*p) <= FACE_POSITION_MM)
        })
    });
    u64::try_from(faces.len().checked_sub(fewer)?).ok()
}

/// What to say of bodies whose faces SolidCraft did not list when asked to count them.
pub(crate) const UNCOUNTED: &str =
    "SolidCraft did not list the faces of a body that agrees with the source but for their number";

/// Counts the faces of those `bodies` anew that differ from their recorded body in nothing but
/// the number of faces. False without an answer, as from a machine too busy to give one in time:
/// they keep the count they have, which then tells nothing.
#[must_use]
pub(crate) fn recount(
    cli: &(impl SolidCraftEvaluator + ?Sized),
    timeout: Duration,
    design: &[u8],
    stored: &[StoredBody],
    bodies: &mut [Placed],
) -> bool {
    !only_miscounted(stored, bodies) || recount_each(cli, timeout, design, stored, bodies)
}

/// Whether `bodies` differ from `stored` in nothing but the number of faces.
fn only_miscounted(stored: &[StoredBody], bodies: &[Placed]) -> bool {
    let differs = |bodies: &[Placed]| super::profile_bodies_differ(Some(stored), Some(bodies));
    let uncounted: Vec<Placed> = bodies.iter().map(uncounted).collect();
    differs(bodies).is_some() && differs(&uncounted).is_none()
}

/// As [`recount`], for the bodies `design` holds after each of `steps`: the feature, the bodies
/// recorded after it and those replayed there. All of them take two calls.
pub(crate) fn recount_steps(
    cli: &(impl SolidCraftEvaluator + ?Sized),
    timeout: Duration,
    design: &[u8],
    steps: &mut [(u64, &[StoredBody], Vec<Placed>)],
) {
    let mut open: Vec<_> = steps
        .iter_mut()
        .filter(|(_, stored, bodies)| only_miscounted(stored, bodies))
        .collect();
    for chunk in open.chunks_mut(super::checkpoints::LIMIT) {
        let ids: Vec<u64> = chunk.iter().map(|(id, ..)| *id).collect();
        let counts = after_steps(cli, timeout, design, &ids);
        for ((_, stored, bodies), counts) in chunk.iter_mut().zip(counts) {
            let Some(counts) = counts.filter(|counts| counts.len() == bodies.len()) else {
                continue;
            };
            for (body, counted) in bodies.iter_mut().zip(counts) {
                if let Some(counted) = counted {
                    take_count(stored, body, counted);
                }
            }
        }
    }
}

/// Whether `body` is `stored` but for its number of faces.
fn miscounts(stored: &StoredBody, body: &Placed) -> bool {
    let differs = |body: &Placed| {
        let (stored, body) = (std::slice::from_ref(stored), std::slice::from_ref(body));
        super::profile_bodies_differ(Some(stored), Some(body)).is_some()
    };
    let other = stored.faces.is_some() && body.faces != stored.merged.or(stored.faces);
    stored.volume.is_some() && (differs(body) || other) && !differs(&uncounted(body))
}

/// Gives `body` the `counted` joined faces where one of `stored` has as many. Joined faces
/// compare with joined faces only, not with the recorded count before.
fn take_count(stored: &[StoredBody], body: &mut Placed, counted: u64) {
    let fits = |stored: &StoredBody| {
        stored.merged.or(stored.faces) == Some(counted) && miscounts(stored, body)
    };
    if stored.iter().any(fits) {
        body.faces = Some(counted);
    }
}

/// `body` without its face counts.
fn uncounted(body: &Placed) -> Placed {
    Placed {
        faces: None,
        kernel_faces: None,
        ..*body
    }
}

/// As [`recount`], for each body that one of `stored` is but for its number of faces, whatever
/// the other bodies are. Also where SolidCraft's own count is the one the source stores without
/// joining any: then the joined ones are the counts to compare.
#[must_use]
pub(crate) fn recount_each(
    cli: &(impl SolidCraftEvaluator + ?Sized),
    timeout: Duration,
    design: &[u8],
    stored: &[StoredBody],
    bodies: &mut [Placed],
) -> bool {
    if !bodies
        .iter()
        .any(|body| stored.iter().any(|stored| miscounts(stored, body)))
    {
        return true;
    }
    // One more try: an answer that did not come in time may come the next time. A host that
    // can't list faces has answered, and its own count stands.
    (0..2).any(
        |_| match counted_anew(cli, timeout, design, stored, bodies) {
            Ok(()) => true,
            Err(why) => !transport_stop(&why),
        },
    )
}

/// One try of [`recount_each`]; why there are no counts.
fn counted_anew(
    cli: &(impl SolidCraftEvaluator + ?Sized),
    timeout: Duration,
    design: &[u8],
    stored: &[StoredBody],
    bodies: &mut [Placed],
) -> Result<(), String> {
    const UNREAD: &str = "SolidCraft's list of faces is not usable";
    let miscounted = |body: &Placed| stored.iter().any(|stored| miscounts(stored, body));
    let measured = match super::evaluate(cli, timeout, "prefix", design)? {
        super::Evaluation::Done(measured) => measured,
        super::Evaluation::Failed(why) => return Err(why),
    };
    let (placed, Some(names)) = super::placed_bodies(&measured) else {
        return Err(UNREAD.to_owned());
    };
    let named: Vec<(usize, &str)> = placed
        .iter()
        .zip(&names)
        .filter_map(|(placed, name)| {
            let same = |body: &Placed| body == placed && miscounted(body);
            Some((bodies.iter().position(same)?, name.as_str()))
        })
        .collect();
    let script: Vec<Value> = named
        .iter()
        .flat_map(|(_, name)| {
            ["model.faces", "model.edges"]
                .map(|command| json!({"command": command, "params": {"body": name}}))
        })
        .collect();
    if script.is_empty() {
        return Ok(());
    }
    let results = cli.run(design, &script, timeout, "faces")?;
    if results.len() != script.len() {
        return Err(UNREAD.to_owned());
    }
    let mut counts = Vec::new();
    for ((at, name), pair) in named.iter().zip(results.chunks(2)) {
        let [faces, edges] = pair else {
            return Err(UNREAD.to_owned());
        };
        let of = |row: &Value| row.get("body").and_then(Value::as_str) == Some(*name);
        if !of(faces) || !of(edges) {
            return Err(UNREAD.to_owned());
        }
        let rows = |row: &Value, key: &str| row.get(key).and_then(Value::as_array).cloned();
        let (faces, edges) = (rows(faces, "faces"), rows(edges, "edges"));
        let (Some(faces), Some(edges)) = (faces, edges) else {
            return Err(UNREAD.to_owned());
        };
        let faces: Result<Vec<_>, _> = faces.iter().map(replayed_face).collect();
        let edges: Result<Vec<_>, _> = edges.iter().map(replayed_edge).collect();
        // A list that can't be read is an answer too: asking again gives the same.
        if let (Ok(faces), Ok(edges)) = (faces, edges) {
            counts.extend(count(&faces, &edges).map(|counted| (*at, counted)));
        }
    }
    for (at, counted) in counts {
        take_count(stored, bodies.get_mut(at).ok_or(UNREAD)?, counted);
    }
    Ok(())
}

/// The joined face counts of the bodies `design` holds after each of the features `after`, in
/// the order SolidCraft lists them.
pub(crate) fn after_steps(
    cli: &(impl SolidCraftEvaluator + ?Sized),
    timeout: Duration,
    design: &[u8],
    after: &[u64],
) -> Vec<Option<Vec<Option<u64>>>> {
    let steps = match super::replay_edges(cli, timeout, design, after, true, false) {
        // Fewer states at a time take less of the time one answer has.
        Err(why) if transport_stop(&why) && after.len() > 1 => {
            let (first, second) = after.split_at(after.len().div_ceil(2));
            return [first, second]
                .into_iter()
                .flat_map(|part| after_steps(cli, timeout, design, part))
                .collect();
        }
        steps => steps.unwrap_or_default(),
    };
    steps
        .into_iter()
        .map(|step| {
            let step = step.ok()?;
            let bodies = step.bodies.iter().zip(&step.faces);
            Some(
                bodies
                    .map(|((_, edges), faces)| count(faces, edges))
                    .collect(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(name: &str, normal: Option<V3>, point: V3) -> Value {
        json!({"name": name, "area": 1.0, "plane_normal": normal, "point": point})
    }

    fn edge(name: &str, start: V3, end: V3) -> Value {
        let mid = [0, 1, 2].map(|at| f64::midpoint(start[at], end[at]));
        json!({"name": name, "start": start, "mid": mid, "end": end, "length": 1.0})
    }

    fn counted((faces, edges): &(Vec<Value>, Vec<Value>)) -> Option<u64> {
        let faces: Vec<_> = faces
            .iter()
            .map(|row| replayed_face(row).unwrap())
            .collect();
        let edges: Vec<_> = edges
            .iter()
            .map(|row| replayed_edge(row).unwrap())
            .collect();
        count(&faces, &edges)
    }

    /// Two faces square to y that meet at x = 5; the far end of the second is `off` mm out of
    /// the plane of the first.
    fn wall(off: f64) -> (Vec<Value>, Vec<Value>) {
        let tilt = off / 5.0;
        (
            vec![
                face("a", Some([0.0, 1.0, 0.0]), [2.0, 0.0, 1.0]),
                face("b", Some([-tilt, 1.0, 0.0]), [5.0, 0.0, 1.0]),
                face("other", None, [10.0, 0.0, 1.0]),
            ],
            vec![
                edge("a|b", [5.0, 0.0, 0.0], [5.0, 0.0, 2.0]),
                edge("a|other", [0.0, 0.0, 0.0], [0.0, 0.0, 2.0]),
                edge("b|other", [10.0, off, 0.0], [10.0, off, 2.0]),
            ],
        )
    }

    #[test]
    fn faces_of_one_plane_count_once() {
        assert_eq!(counted(&wall(3e-6)), Some(2));
        assert_eq!(counted(&wall(1e-3)), Some(3));
    }

    #[test]
    fn faces_that_only_look_alike_stay_apart() {
        let mut behind = wall(0.0);
        behind.0[1]["plane_normal"] = json!([0.0, -1.0, 0.0]);
        assert_eq!(counted(&behind), Some(3), "material on the other side");
        let mut apart = wall(0.0);
        apart.1.remove(0);
        assert_eq!(counted(&apart), Some(3), "no shared edge");
        let mut twice = wall(0.0);
        twice.0[2]["name"] = json!("a");
        assert_eq!(counted(&twice), None, "a name given twice");
    }

    #[test]
    fn a_wall_that_only_touches_an_edge_does_not_part_its_faces() {
        assert_eq!(
            meeting(vec![(None, vec![4, 7, 4, 2])]),
            [(2, 4), (2, 7), (4, 7)]
        );
        assert_eq!(meeting(vec![(None, vec![3, 3])]), []);
        let mut touched = wall(0.0);
        touched.1[0]["name"] = json!("a|b|other");
        assert_eq!(counted(&touched), Some(2));
        // The same with an edge for either wall, one of them running the other way.
        let (from, to) = ([5.0, 0.0, 0.0], [5.0, 0.0, 2.0]);
        touched.1[0] = edge("a|other~2", from, to);
        touched.1.push(edge("b|other~2", to, from));
        assert_eq!(counted(&touched), Some(2));
        // An edge that only starts at the same point is another line.
        touched.1.pop();
        touched.1.push(edge("b|other~2", from, [5.0, 0.0, 1.0]));
        assert_eq!(counted(&touched), Some(3));
    }

    /// The round wall of a pin of radius 2 and its two ends: one face, or two halves, the
    /// second of radius `second`.
    fn pin(second: Option<f64>) -> (Vec<Value>, Vec<Value>) {
        let round = |name: &str, radius: f64| {
            json!({"name": name, "area": 1.0, "plane_normal": null, "point": [radius, 0.0, 1.0],
                "cylinder": {"origin": [0.0, 0.0, 0.0], "axis": [0.0, 0.0, 1.0], "radius": radius}})
        };
        let rim = |name: &str, z: f64, radius: f64, to: f64| {
            json!({"name": name, "start": [2.0, 0.0, z], "mid": [0.0, radius, z],
                "end": [to, 0.0, z], "length": 1.0})
        };
        let mut faces = vec![
            face("low", Some([0.0, 0.0, -1.0]), [0.0; 3]),
            face("high", Some([0.0, 0.0, 1.0]), [0.0, 0.0, 3.0]),
            round("a", 2.0),
        ];
        let edges = if let Some(radius) = second {
            faces.push(round("b", radius));
            vec![
                rim("a|low", 0.0, 2.0, -2.0),
                rim("a|high", 3.0, 2.0, -2.0),
                rim("b|low", 0.0, -radius, -2.0),
                rim("b|high", 3.0, -radius, -2.0),
                edge("a|b~1", [2.0, 0.0, 0.0], [2.0, 0.0, 3.0]),
                edge("a|b~2", [-2.0, 0.0, 0.0], [-2.0, 0.0, 3.0]),
            ]
        } else {
            vec![rim("a|low", 0.0, -2.0, 2.0), rim("a|high", 3.0, -2.0, 2.0)]
        };
        (faces, edges)
    }

    #[test]
    fn a_round_wall_counts_once_whether_whole_or_in_halves() {
        assert_eq!(counted(&pin(None)), Some(3));
        assert_eq!(counted(&pin(Some(2.0))), Some(3));
        assert_eq!(counted(&pin(Some(2.1))), Some(4), "another radius");
        let mut normal = pin(Some(2.0));
        normal.0[2]["plane_normal"] = json!([0.0, 1.0, 0.0]);
        assert_eq!(counted(&normal), Some(3), "a round face with a normal");
    }

    #[derive(Debug)]
    struct Shown(Vec<Value>, Vec<Value>, f64);
    impl SolidCraftEvaluator for Shown {
        fn evaluate(&self, _: &[u8], _: Duration, _: &str) -> Result<Value, String> {
            // The center of mass is not the middle of the box, which bodies are compared by.
            Ok(
                json!({"timeline": [], "bodies": [{"name": "B", "closed": true, "faces": 3,
                "kernel": {"faces": 3}, "volume_mm3": self.2, "center_of_mass": [9.0, 9.0, 9.0],
                "bbox": {"min": [0.0, 1.0, 2.0], "max": [2.0, 3.0, 4.0]}}]}),
            )
        }
        fn run(&self, _: &[u8], _: &[Value], _: Duration, _: &str) -> Result<Vec<Value>, String> {
            Ok(vec![
                json!({"body": "B", "faces": self.0}),
                json!({"body": "B", "edges": self.1}),
            ])
        }
    }

    #[test]
    fn a_body_is_counted_anew_only_where_nothing_else_differs() {
        let stored = |merged| StoredBody {
            center: [1.0, 2.0, 3.0],
            lengths: None,
            exact: true,
            volume: Some(100.0),
            volume_bound: 0.0,
            faces: Some(4),
            merged: Some(merged),
            complete: true,
        };
        let (faces, edges) = wall(3e-6);
        let after = |merged, volume| {
            let cli = Shown(faces.clone(), edges.clone(), volume);
            let measured = crate::verify::replay(&cli, Duration::from_secs(1), &[]).1;
            let mut bodies = measured.unwrap();
            assert!(recount(
                &cli,
                Duration::from_secs(1),
                &[],
                &[stored(merged)],
                &mut bodies,
            ));
            (
                bodies[0].faces,
                crate::verify::profile_bodies_differ(Some(&[stored(merged)]), Some(&bodies))
                    .is_none(),
            )
        };
        assert_eq!(after(2, 100.0), (Some(2), true));
        assert_eq!(after(1, 100.0), (Some(3), false), "still another count");
        assert_eq!(after(2, 90.0), (Some(3), false), "another volume");

        // Among other recorded bodies, one of which is nowhere, the one that fits is counted.
        let cli = Shown(faces.clone(), edges.clone(), 100.0);
        let mut bodies = crate::verify::replay(&cli, Duration::from_secs(1), &[])
            .1
            .unwrap();
        let mut elsewhere = stored(2);
        elsewhere.center = [50.0; 3];
        let both = [elsewhere, stored(2)];
        let second = Duration::from_secs(1);
        assert!(recount(&cli, second, &[], &both, &mut bodies));
        assert_eq!(bodies[0].faces, Some(3));
        assert!(recount_each(&cli, second, &[], &both, &mut bodies));
        assert_eq!(bodies[0].faces, Some(2));
    }

    /// Answers like [`Shown`], but not in time for the first few lists and never for more than
    /// `1` states at once.
    #[derive(Debug)]
    struct Busy(Shown, std::sync::atomic::AtomicUsize, usize);
    impl SolidCraftEvaluator for Busy {
        fn evaluate(&self, d: &[u8], t: Duration, label: &str) -> Result<Value, String> {
            self.0.evaluate(d, t, label)
        }
        fn run(
            &self,
            d: &[u8],
            script: &[Value],
            t: Duration,
            l: &str,
        ) -> Result<Vec<Value>, String> {
            use std::sync::atomic::Ordering;
            if self.1.load(Ordering::Relaxed) > 0 {
                self.1.fetch_sub(1, Ordering::Relaxed);
                return Err("SolidCraft timed out".to_owned());
            }
            let states = script
                .iter()
                .filter(|c| c["command"] == "timeline.roll_to")
                .count();
            if states > self.2 {
                return Err("SolidCraft timed out".to_owned());
            }
            if states == 0 {
                return self.0.run(d, script, t, l);
            }
            let bodies = self.0.evaluate(d, t, l)?;
            Ok(script
                .iter()
                .map(|command| match command["command"].as_str() {
                    Some("document.inspect") => bodies.clone(),
                    Some("model.faces") => json!({"body": "B", "faces": self.0 .0}),
                    Some("model.edges") => json!({"body": "B", "edges": self.0 .1}),
                    _ => json!({}),
                })
                .collect())
        }
    }

    #[test]
    fn a_count_that_does_not_come_in_time_is_no_difference() {
        let stored = [StoredBody {
            center: [1.0, 2.0, 3.0],
            lengths: None,
            exact: true,
            volume: Some(100.0),
            volume_bound: 0.0,
            faces: Some(4),
            merged: Some(2),
            complete: true,
        }];
        let (faces, edges) = wall(3e-6);
        let second = Duration::from_secs(1);
        let busy = |fails: usize| Busy(Shown(faces.clone(), edges.clone(), 100.0), fails.into(), 1);
        let after = |fails| {
            let cli = busy(fails);
            let mut bodies = crate::verify::replay(&cli, second, &[]).1.unwrap();
            let answered = recount(&cli, second, &[], &stored, &mut bodies);
            (answered, bodies[0].faces)
        };
        assert_eq!(after(1), (true, Some(2)), "asked once more");
        assert_eq!(after(2), (false, Some(3)));
        let (outcome, bodies, _) =
            crate::verify::source_checkpoint(&busy(2), second, &[], &[], &stored);
        assert!(
            matches!(outcome, crate::verify::Outcome::Unverified(_)),
            "{outcome:?}"
        );
        assert!(bodies.is_none());
        // Several states that take too long together are counted one by one.
        let counts = after_steps(&busy(0), second, &[], &[7, 8, 9]);
        assert_eq!(counts, vec![Some(vec![Some(2)]); 3]);
    }
}
