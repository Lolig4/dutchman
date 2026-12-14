use crate::i18n::Text;
use crate::updates::{
    model::{Action, Offer},
    source::{Checked, Context, Source},
};
pub struct SolidCraft {
    pub installed: Option<[u64; 2]>,
}

/// What the update check says about an installed SolidCraft minor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Supported and not behind what Dutchman recommends.
    Current,
    /// At the recommended minor while a newer supported minor exists.
    Recommended,
    /// Older than the target; the offer points to this minor.
    Offer([u64; 2]),
}

/// Judge `installed` against Dutchman's default target and the newest supported minor.
/// While the default trails the newest (a newer release is too slow for routine use), the
/// default is the target: users on it are up to date, and older ones are offered it.
pub fn standing(installed: [u64; 2], default: [u64; 2], newest: [u64; 2]) -> Standing {
    let target = default.min(newest);
    if installed < target {
        Standing::Offer(target)
    } else if installed == target && target < newest {
        Standing::Recommended
    } else {
        Standing::Current
    }
}

/// The first two numbers of an installed version such as `0.52.1` or `v0.52`.
pub fn minor_of(version: &str) -> Option<[u64; 2]> {
    let mut parts = version.trim_start_matches('v').split('.');
    Some([parts.next()?.parse().ok()?, parts.next()?.parse().ok()?])
}

/// The recommended minor to name in Settings for this installed version, if it is on it.
pub fn recommended_for(version: &str) -> Option<[u64; 2]> {
    let installed = minor_of(version)?;
    let default = dutchman_solidcraft::DEFAULT_SOLIDCRAFT;
    (standing(installed, default, dutchman_solidcraft::NEWEST_SOLIDCRAFT) == Standing::Recommended)
        .then_some(default)
}

impl Source for SolidCraft {
    fn id(&self) -> &'static str {
        "solidcraft"
    }
    fn applicable(&self) -> bool {
        self.installed.is_some()
    }
    fn check(&self, _: &Context) -> Result<Checked, String> {
        let Some(installed) = self.installed else {
            return Ok(Checked::Current);
        };
        let Standing::Offer(target) = standing(
            installed,
            dutchman_solidcraft::DEFAULT_SOLIDCRAFT,
            dutchman_solidcraft::NEWEST_SOLIDCRAFT,
        ) else {
            return Ok(Checked::Current);
        };
        let label = |[major, minor]: [u64; 2]| format!("{major}.{minor}");
        Ok(Checked::Offer(Offer {
            item: self.id().into(),
            installed: label(installed),
            version: label(target),
            summary: crate::updates::say(Text::UpdatesSolidCraftNewer, &[]),
            action: Action::Releases("https://github.com/tangency-labs/solidcraft/releases".into()),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_default_below_the_newest_makes_the_default_the_target() {
        let (default, newest) = ([0, 52], [0, 53]);
        assert_eq!(standing([0, 52], default, newest), Standing::Recommended);
        assert_eq!(standing([0, 51], default, newest), Standing::Offer([0, 52]));
        assert_eq!(standing([0, 18], default, newest), Standing::Offer([0, 52]));
        assert_eq!(standing([0, 53], default, newest), Standing::Current);
        assert_eq!(standing([0, 54], default, newest), Standing::Current);
    }

    #[test]
    fn when_the_default_is_the_newest_behavior_is_unchanged() {
        let newest = [0, 53];
        assert_eq!(standing([0, 53], newest, newest), Standing::Current);
        assert_eq!(standing([0, 52], newest, newest), Standing::Offer([0, 53]));
    }

    #[test]
    fn current_default_is_recommended_and_offered_to_older_installations() {
        let default = dutchman_solidcraft::DEFAULT_SOLIDCRAFT;
        let newest = dutchman_solidcraft::NEWEST_SOLIDCRAFT;
        assert_eq!(standing([0, 60], default, newest), Standing::Recommended);
        assert_eq!(standing([0, 52], default, newest), Standing::Offer([0, 60]));
        assert_eq!(standing(newest, default, newest), Standing::Current);
    }

    #[test]
    fn versions_are_read_from_their_first_two_numbers() {
        assert_eq!(minor_of("0.52.3"), Some([0, 52]));
        assert_eq!(minor_of("v0.52"), Some([0, 52]));
        assert_eq!(minor_of("latest"), None);
    }
}
