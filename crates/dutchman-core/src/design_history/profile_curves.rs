//! The curves a feature's sketch profile was picked by, as the source's own record names them.
//!
//! The record keeps naming the curves of a region after they were deleted from the sketch. Such a
//! region can't be read any more, but two features that name one region of one sketch by the same
//! curves have the same profile.

use cadmpeg_ir::CadIr;
use serde_json::Value;

/// Where the f3d reader keeps the records that hold these names.
pub(crate) const ARENA: &str = "design_parameter_scopes";

/// A profile by its sketch and, for each of its regions, the curves around it.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileCurves {
    sketch: String,
    regions: Vec<Vec<Side>>,
}

/// One curve around a region and how the region's boundary uses it.
#[derive(Clone, Debug, PartialEq, PartialOrd, Eq, Ord)]
struct Side {
    curve: u64,
    kind: u64,
    uses: Vec<u64>,
}

/// The curves of the profile that the source record `native_ref` of an extrude picks, or `None`
/// where the record names no closed selection of them.
#[must_use]
pub fn of(ir: &CadIr, native_ref: &str) -> Option<ProfileCurves> {
    let space = ir.native.namespace_any("f3d")?;
    let (_, records) = space
        .arenas()
        .iter()
        .find(|(arena, _)| arena.as_str() == ARENA)?;
    let record = records.iter().find(|record| record.id() == native_ref)?;
    read(&record.field("extrude_profile")?)
}

fn read(profile: &Value) -> Option<ProfileCurves> {
    let sketch = profile.get("entity_id")?.as_str()?.to_owned();
    let mut regions = profile
        .pointer("/region_selection/regions")?
        .as_array()?
        .iter()
        .map(|region| {
            let mut sides = region
                .get("members")?
                .as_array()?
                .iter()
                .map(side)
                .collect::<Option<Vec<_>>>()?;
            sides.sort_unstable();
            (!sides.is_empty()).then_some(sides)
        })
        .collect::<Option<Vec<_>>>()?;
    regions.sort_unstable();
    (!regions.is_empty()).then_some(ProfileCurves { sketch, regions })
}

fn side(member: &Value) -> Option<Side> {
    Some(Side {
        curve: member.get("curve_primary_id")?.as_u64()?,
        kind: member.get("kind")?.as_u64()?,
        uses: member
            .get("incidence_words")?
            .as_array()?
            .iter()
            .map(Value::as_u64)
            .collect::<Option<_>>()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn profile(sketch: &str, regions: &[&[(u64, u64)]]) -> Value {
        let regions: Vec<Value> = regions
            .iter()
            .map(|region| {
                let members: Vec<Value> = region
                    .iter()
                    .map(|(curve, part)| {
                        json!({"curve_primary_id": curve, "kind": 3,
                            "incidence_words": [0, part]})
                    })
                    .collect();
                json!({"members": members})
            })
            .collect();
        json!({"entity_id": sketch, "region_selection": {"regions": regions}})
    }

    #[test]
    fn one_region_is_the_same_profile_in_whatever_order_it_is_stated() {
        let one = read(&profile(
            "s",
            &[&[(1, 1), (2, 1), (3, 1)], &[(4, 1), (5, 1)]],
        ));
        assert!(one.is_some());
        let turned = profile("s", &[&[(5, 1), (4, 1)], &[(3, 1), (1, 1), (2, 1)]]);
        assert_eq!(one, read(&turned));
        for other in [
            profile("t", &[&[(1, 1), (2, 1), (3, 1)], &[(4, 1), (5, 1)]]),
            profile("s", &[&[(1, 1), (2, 1), (3, 1)]]),
            // The same curves, but another piece of one of them.
            profile("s", &[&[(1, 2), (2, 1), (3, 1)], &[(4, 1), (5, 1)]]),
        ] {
            assert_ne!(one, read(&other));
        }
    }

    #[test]
    fn a_record_that_names_no_curves_says_nothing() {
        assert_eq!(read(&profile("s", &[])), None);
        assert_eq!(read(&profile("s", &[&[(1, 1)], &[]])), None);
        assert_eq!(read(&json!({"entity_id": "s"})), None);
        assert_eq!(of(&CadIr::empty(), "scope"), None);
    }
}
