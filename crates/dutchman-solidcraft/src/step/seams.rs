//! Where each closed circle of a whole periodic face starts.
//!
//! SolidCraft closes such a face with a seam edge it adds itself, from the vertex of one of
//! the face's two circles to the vertex of the other. Where the two vertices stand at different
//! angles about the axis, the seam runs aslant and SolidCraft's kernel check refuses the body
//! before any boolean or blend. A closed circle's only vertex may stand anywhere on it, so it
//! is moved to one angle for all the circles such faces chain together.

use std::collections::{BTreeMap, HashMap};

type V = [f64; 3];

/// A length below which two points are one, and a circle's centre lies on an axis.
const NEAR: f64 = 1e-6;

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn along(a: V, b: V, t: f64) -> V {
    [a[0] + b[0] * t, a[1] + b[1] * t, a[2] + b[2] * t]
}

fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The entity numbers `text` refers to, in order.
fn refs(text: &str) -> impl Iterator<Item = u64> + '_ {
    text.split('#').skip(1).filter_map(|rest| {
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest.get(..end)?.parse().ok()
    })
}

/// The entities of a STEP file written one to a line: number to type and arguments.
struct Entities<'a>(HashMap<u64, (&'a str, &'a str)>);

impl<'a> Entities<'a> {
    fn new(step: &'a str) -> Self {
        Self(
            step.lines()
                .filter_map(|line| {
                    let (id, body) = line.strip_prefix('#')?.split_once('=')?;
                    let (kind, args) = body.trim().split_once('(')?;
                    Some((id.trim().parse().ok()?, (kind.trim(), args)))
                })
                .collect(),
        )
    }

    fn of(&self, id: u64, kind: &str) -> Option<&'a str> {
        let (found, args) = self.0.get(&id)?;
        (*found == kind).then_some(*args)
    }

    fn nth(&self, id: u64, kind: &str, n: usize) -> Option<u64> {
        refs(self.of(id, kind)?).nth(n)
    }

    /// The three numbers of a point or a direction.
    fn triple(&self, id: u64, kind: &str) -> Option<V> {
        let args = self.of(id, kind)?;
        let (_, list) = args.split_once('(')?;
        let mut numbers = list
            .split_once(')')?
            .0
            .split(',')
            .map(|n| n.trim().parse::<f64>());
        Some([
            numbers.next()?.ok()?,
            numbers.next()?.ok()?,
            numbers.next()?.ok()?,
        ])
    }

    /// The origin and unit axis of a placement.
    fn axis(&self, placement: u64) -> Option<(V, V)> {
        let at = self.nth(placement, "AXIS2_PLACEMENT_3D", 0)?;
        let way = self.nth(placement, "AXIS2_PLACEMENT_3D", 1)?;
        let way = self.triple(way, "DIRECTION")?;
        let length = dot(way, way).sqrt();
        (length > NEAR).then_some((self.triple(at, "CARTESIAN_POINT")?, way.map(|c| c / length)))
    }
}

/// A closed circle edge of a whole periodic face.
#[derive(Clone, Copy)]
struct Ring {
    vertex: u64,
    /// The foot of its vertex on the face's axis.
    foot: V,
    /// From the foot to the vertex.
    spoke: V,
}

impl Entities<'_> {
    /// The two closed circle edges that alone bound `face`, a face about an axis.
    fn rings(&self, face: u64) -> Option<[(u64, Ring); 2]> {
        let used: Vec<u64> = refs(self.of(face, "ADVANCED_FACE")?).collect();
        let [first, second, surface] = used.as_slice() else {
            return None;
        };
        let placement = ["CYLINDRICAL_SURFACE", "CONICAL_SURFACE", "TOROIDAL_SURFACE"]
            .iter()
            .find_map(|kind| self.nth(*surface, kind, 0))?;
        let (origin, axis) = self.axis(placement)?;
        let ring = |bound: u64| -> Option<(u64, Ring)> {
            let contour = self
                .nth(bound, "FACE_BOUND", 0)
                .or_else(|| self.nth(bound, "FACE_OUTER_BOUND", 0))?;
            let mut uses = refs(self.of(contour, "EDGE_LOOP")?);
            let (only, None) = (uses.next()?, uses.next()) else {
                return None;
            };
            let edge = refs(self.of(only, "ORIENTED_EDGE")?).last()?;
            let mut parts = refs(self.of(edge, "EDGE_CURVE")?);
            let (start, end, curve) = (parts.next()?, parts.next()?, parts.next()?);
            let (center, way) = self.axis(self.nth(curve, "CIRCLE", 0)?)?;
            let off = sub(center, along(origin, axis, dot(sub(center, origin), axis)));
            if start != end || dot(off, off).sqrt() > NEAR || dot(way, axis).abs() < 1.0 - 1e-9 {
                return None;
            }
            let point = self.nth(start, "VERTEX_POINT", 0)?;
            let point = self.triple(point, "CARTESIAN_POINT")?;
            let foot = along(origin, axis, dot(sub(point, origin), axis));
            Some((
                edge,
                Ring {
                    vertex: start,
                    foot,
                    spoke: sub(point, foot),
                },
            ))
        };
        Some([ring(*first)?, ring(*second)?])
    }
}

/// One oriented edge of a face's loop: the loop, the edge and the `.T.`/`.F.` it is used with.
#[derive(Clone, Copy)]
struct Use<'a> {
    id: u64,
    contour: u64,
    edge: u64,
    sense: &'a str,
}

/// `step` with a face that uses two identical edges, one each way, using one of them twice.
///
/// An edge that more than two faces use, as where a hole touches a wall along a line, is
/// written as one edge for each pair of its uses. Pairing the face's two uses with two other
/// faces leaves it with coincident edges, which SolidCraft's kernel check refuses; the face
/// takes one edge as its seam instead, and the two other faces share the other.
pub(super) fn paired(step: String) -> String {
    let entities = Entities::new(&step);
    // Each oriented edge a face uses, and the edges that are written alike.
    let mut faces: BTreeMap<u64, Vec<Use>> = BTreeMap::new();
    for (&face, &(kind, args)) in &entities.0 {
        if kind != "ADVANCED_FACE" {
            continue;
        }
        let mut bounds: Vec<u64> = refs(args).collect();
        bounds.pop();
        let uses = faces.entry(face).or_default();
        for bound in bounds {
            let Some(contour) = entities
                .nth(bound, "FACE_BOUND", 0)
                .or_else(|| entities.nth(bound, "FACE_OUTER_BOUND", 0))
            else {
                continue;
            };
            for id in refs(entities.of(contour, "EDGE_LOOP").unwrap_or_default()) {
                let Some(args) = entities.of(id, "ORIENTED_EDGE") else {
                    continue;
                };
                let sense = if args.contains(".T.") { ".T." } else { ".F." };
                if let Some(edge) = refs(args).last() {
                    uses.push(Use {
                        id,
                        contour,
                        edge,
                        sense,
                    });
                }
            }
        }
    }
    let written = |edge: u64| entities.of(edge, "EDGE_CURVE");
    let mut moved: BTreeMap<u64, u64> = BTreeMap::new();
    for (&face, uses) in &faces {
        for (i, first) in uses.iter().enumerate() {
            let Some(second) = uses.iter().skip(i + 1).find(|second| {
                second.contour == first.contour
                    && second.edge != first.edge
                    && second.sense != first.sense
                    && written(second.edge).is_some()
                    && written(second.edge) == written(first.edge)
            }) else {
                continue;
            };
            // The other face's use of the first edge changes places with the second use.
            let mut others =
                faces
                    .iter()
                    .filter(|(&other, _)| other != face)
                    .flat_map(|(_, uses)| {
                        uses.iter()
                            .filter(|u| u.edge == first.edge && u.sense == second.sense)
                    });
            let (Some(other), None) = (others.next(), others.next()) else {
                continue;
            };
            if [first.id, second.id, other.id]
                .iter()
                .any(|id| moved.contains_key(id))
            {
                continue;
            }
            moved.insert(second.id, first.edge);
            moved.insert(other.id, second.edge);
        }
    }
    if moved.is_empty() {
        return step;
    }
    let mut out = String::with_capacity(step.len());
    for line in step.split_inclusive('\n') {
        let id = line
            .strip_prefix('#')
            .and_then(|rest| rest.split_once('='))
            .and_then(|(id, _)| id.trim().parse::<u64>().ok());
        if let Some(to) = id.and_then(|id| moved.get(&id)) {
            if let Some((head, tail)) = line.rsplit_once('#') {
                let rest = tail.trim_start_matches(|c: char| c.is_ascii_digit());
                out.push_str(&format!("{head}#{to}{rest}"));
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

/// `step` with the closed circles of each chain of whole periodic faces starting at one angle
/// about their axis. A vertex another edge also uses stays; a chain with two such at
/// different angles is left as it is.
pub(super) fn aligned(step: String) -> String {
    let entities = Entities::new(&step);
    let mut faces: Vec<u64> = entities
        .0
        .iter()
        .filter(|(_, (kind, _))| *kind == "ADVANCED_FACE")
        .map(|(id, _)| *id)
        .collect();
    faces.sort_unstable();

    // The rings, and which of them one chain of faces holds.
    let mut rings: BTreeMap<u64, Ring> = BTreeMap::new();
    let mut chain: BTreeMap<u64, u64> = BTreeMap::new();
    let root = |chain: &BTreeMap<u64, u64>, mut edge: u64| {
        while let Some(&up) = chain.get(&edge) {
            if up == edge {
                break;
            }
            edge = up;
        }
        edge
    };
    for face in faces {
        let Some([(a, first), (b, second)]) = entities.rings(face) else {
            continue;
        };
        for (edge, ring) in [(a, first), (b, second)] {
            rings.insert(edge, ring);
            chain.entry(edge).or_insert(edge);
        }
        let (a, b) = (root(&chain, a), root(&chain, b));
        chain.insert(a.max(b), a.min(b));
    }
    if rings.is_empty() {
        return step;
    }

    let mut edges_at: HashMap<u64, usize> = HashMap::new();
    for (kind, args) in entities.0.values() {
        if *kind == "EDGE_CURVE" {
            let mut ends: Vec<u64> = refs(args).take(2).collect();
            ends.dedup();
            for vertex in ends {
                *edges_at.entry(vertex).or_default() += 1;
            }
        }
    }
    let shared = |ring: &Ring| edges_at.get(&ring.vertex).is_some_and(|&n| n > 1);
    let unit = |v: V| {
        let length = dot(v, v).sqrt();
        v.map(|c| c / length)
    };

    let mut chains: BTreeMap<u64, Vec<Ring>> = BTreeMap::new();
    for (&edge, &ring) in &rings {
        chains.entry(root(&chain, edge)).or_default().push(ring);
    }
    let mut next = entities.0.keys().max().copied().unwrap_or(0);
    let mut moved: BTreeMap<u64, u64> = BTreeMap::new();
    let mut added = String::new();
    for members in chains.values() {
        let Some(lead) = members.iter().find(|ring| shared(ring)).or(members.first()) else {
            continue;
        };
        let way = unit(lead.spoke);
        let fits = |ring: &Ring| {
            let off = sub(unit(ring.spoke), way);
            dot(off, off).sqrt() * dot(ring.spoke, ring.spoke).sqrt() <= NEAR
        };
        if members.iter().any(|ring| shared(ring) && !fits(ring)) {
            continue;
        }
        for ring in members.iter().filter(|ring| !fits(ring)) {
            let to = along(ring.foot, way, dot(ring.spoke, ring.spoke).sqrt());
            next += 2;
            let point = next - 1;
            added.push_str(&format!(
                "#{point} = CARTESIAN_POINT('',({:?},{:?},{:?}));\n#{next} = VERTEX_POINT('',#{point});\n",
                to[0], to[1], to[2]
            ));
            moved.insert(ring.vertex, next);
        }
    }
    if moved.is_empty() {
        return step;
    }

    let mut out = String::with_capacity(step.len() + added.len());
    for line in step.split_inclusive('\n') {
        if line.trim() == "ENDSEC;" && !added.is_empty() && out.contains("DATA;") {
            out.push_str(&added);
            added.clear();
        }
        if line.contains("EDGE_CURVE(") {
            let mut ends: Vec<u64> = refs(line).skip(1).take(2).collect();
            ends.dedup();
            if let [vertex] = ends.as_slice() {
                if let Some(to) = moved.get(vertex) {
                    out.push_str(
                        &line.replace(&format!("#{vertex},#{vertex},"), &format!("#{to},#{to},")),
                    );
                    continue;
                }
            }
        }
        out.push_str(line);
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A tube of radius 2 and height 5 whose top circle starts at `top` and whose side
    /// face is bounded by its two circles alone; `extra` adds lines to the data.
    fn tube(top: V, extra: &str) -> String {
        let [x, y, z] = top;
        format!(
            "DATA;
#1 = CARTESIAN_POINT('',(0.,0.,0.));
#2 = DIRECTION('',(0.,0.,1.));
#3 = DIRECTION('',(1.,0.,0.));
#4 = AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5 = CARTESIAN_POINT('',(0.,0.,5.));
#6 = AXIS2_PLACEMENT_3D('',#5,#2,#3);
#7 = CYLINDRICAL_SURFACE('',#4,2.);
#8 = CIRCLE('',#4,2.);
#9 = CIRCLE('',#6,2.);
#10 = CARTESIAN_POINT('',(2.,0.,0.));
#11 = VERTEX_POINT('',#10);
#12 = CARTESIAN_POINT('',({x:?},{y:?},{z:?}));
#13 = VERTEX_POINT('',#12);
#14 = EDGE_CURVE('',#11,#11,#8,.T.);
#15 = EDGE_CURVE('',#13,#13,#9,.T.);
#16 = ORIENTED_EDGE('',*,*,#14,.T.);
#17 = ORIENTED_EDGE('',*,*,#15,.F.);
#18 = EDGE_LOOP('',(#16));
#19 = EDGE_LOOP('',(#17));
#20 = FACE_BOUND('',#18,.T.);
#21 = FACE_BOUND('',#19,.T.);
#22 = ADVANCED_FACE('',(#20,#21),#7,.T.);
{extra}ENDSEC;
"
        )
    }

    fn start_of(step: &str, edge: u64) -> V {
        let entities = Entities::new(step);
        let vertex = entities.nth(edge, "EDGE_CURVE", 0).unwrap();
        let point = entities.nth(vertex, "VERTEX_POINT", 0).unwrap();
        entities.triple(point, "CARTESIAN_POINT").unwrap()
    }

    #[test]
    fn circles_of_a_whole_face_are_started_at_one_angle() {
        let out = aligned(tube([0.0, 2.0, 5.0], ""));
        let (bottom, top) = (start_of(&out, 14), start_of(&out, 15));
        assert!(
            sub(bottom, [2.0, 0.0, 0.0]).iter().all(|c| c.abs() < 1e-12),
            "{bottom:?}"
        );
        assert!(
            sub(top, [2.0, 0.0, 5.0]).iter().all(|c| c.abs() < 1e-12),
            "{top:?}"
        );
        // The new entities stand in the data section.
        assert!(out.trim_end().ends_with("ENDSEC;"), "{out}");
    }

    #[test]
    fn circles_already_at_one_angle_are_written_as_they_were() {
        let step = tube([2.0, 0.0, 5.0], "");
        assert_eq!(aligned(step.clone()), step);
    }

    /// A hole's face bounded by two identical lines, each shared with its own wall face.
    const TANGENT: &str = "DATA;
#1 = EDGE_CURVE('',#101,#102,#103,.T.);
#2 = EDGE_CURVE('',#101,#102,#103,.T.);
#11 = ORIENTED_EDGE('',*,*,#1,.T.);
#12 = ORIENTED_EDGE('',*,*,#2,.F.);
#13 = ORIENTED_EDGE('',*,*,#1,.F.);
#14 = ORIENTED_EDGE('',*,*,#2,.T.);
#21 = EDGE_LOOP('',(#11,#12));
#22 = EDGE_LOOP('',(#13));
#23 = EDGE_LOOP('',(#14));
#31 = FACE_BOUND('',#21,.T.);
#32 = FACE_BOUND('',#22,.T.);
#33 = FACE_BOUND('',#23,.T.);
#41 = ADVANCED_FACE('',(#31),#201,.F.);
#42 = ADVANCED_FACE('',(#32),#202,.T.);
#43 = ADVANCED_FACE('',(#33),#202,.T.);
ENDSEC;
";

    #[test]
    fn a_face_with_two_identical_edges_takes_one_as_its_seam() {
        let out = paired(TANGENT.to_owned());
        let entities = Entities::new(&out);
        let edge = |id: u64| entities.nth(id, "ORIENTED_EDGE", 0).unwrap();
        // The first face uses one edge both ways, and the two walls share the other.
        assert_eq!((edge(11), edge(12)), (1, 1), "{out}");
        assert_eq!((edge(13), edge(14)), (2, 2), "{out}");
        assert_eq!(out.lines().count(), TANGENT.lines().count());
        // Edges on different curves are two edges.
        let apart = TANGENT.replace(
            "#2 = EDGE_CURVE('',#101,#102,#103",
            "#2 = EDGE_CURVE('',#101,#102,#104",
        );
        assert_eq!(paired(apart.clone()), apart);
    }

    #[test]
    fn a_vertex_another_edge_uses_stays_and_the_other_circle_moves_to_it() {
        // A line ends at the top circle's vertex, so the bottom one is moved.
        let line = "#23 = EDGE_CURVE('',#13,#99,#98,.T.);\n";
        let out = aligned(tube([0.0, 2.0, 5.0], line));
        let (bottom, top) = (start_of(&out, 14), start_of(&out, 15));
        assert!(
            sub(top, [0.0, 2.0, 5.0]).iter().all(|c| c.abs() < 1e-12),
            "{top:?}"
        );
        assert!(
            sub(bottom, [0.0, 2.0, 0.0]).iter().all(|c| c.abs() < 1e-12),
            "{bottom:?}"
        );
        // Both held: nothing moves.
        let both = "#23 = EDGE_CURVE('',#13,#99,#98,.T.);\n#24 = EDGE_CURVE('',#11,#97,#98,.T.);\n";
        let step = tube([0.0, 2.0, 5.0], both);
        assert_eq!(aligned(step.clone()), step);
    }
}
