//! Failures SolidCraft itself reports when it replays a feature, told apart from Dutchman's
//! own mapping limits.

/// A reason that came from SolidCraft refusing a replayed feature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// The reason as shown to a user: names SolidCraft, without its internal site number.
    pub text: String,
    /// A stable, name-free category.
    pub category: &'static str,
    /// The upstream issue that tracks the refusal, when one is known.
    pub upstream: Option<&'static str>,
}

/// The category of a SolidCraft refusal no known pattern matches.
pub const GENERIC_CATEGORY: &str = "solidcraft-refused";

/// One known refusal: SolidCraft's message contains `pattern`.
struct Known {
    pattern: &'static str,
    category: &'static str,
    upstream: &'static str,
}

/// Known refusals, first match wins. Add a row to recognise another one.
const KNOWN: &[Known] = &[
    Known {
        pattern: "is larger than the faces beside its edges allow",
        category: "fillet-overflows-neighboring-face",
        upstream: "https://github.com/tangency-labs/solidcraft/issues/4782",
    },
    Known {
        pattern: "the blend is larger than the neighbouring faces",
        category: "fillet-overflows-neighboring-face",
        upstream: "https://github.com/tangency-labs/solidcraft/issues/4782",
    },
    Known {
        pattern: "the blend is larger than the neighboring faces",
        category: "fillet-overflows-neighboring-face",
        upstream: "https://github.com/tangency-labs/solidcraft/issues/4782",
    },
];

/// A refusal found inside a longer reason: the text before it, the refusal, the text after.
fn split(reason: &str) -> Option<(&str, Refusal, String)> {
    let start = reason.find("feature \"")?;
    let rest = reason.get(start + "feature \"".len()..)?;
    let close = rest.find('"')?;
    let name = rest.get(..close)?;
    let after = rest.get(close + 1..)?;
    let message = after
        .strip_prefix(" failed: ")
        .or_else(|| after.strip_prefix(" failed there: "))?;
    // SolidCraft's message ends at its site number; without one it runs to the end.
    let (message, tail) = match site_at(message) {
        Some((open, end)) => (message.get(..open)?, message.get(end..)?),
        None => (message, ""),
    };
    let message = message.trim();
    let message = message
        .strip_prefix("not supported yet: ")
        .unwrap_or(message);
    let known = KNOWN.iter().find(|k| message.contains(k.pattern));
    // A blend too wide for its faces is said plainly; what follows SolidCraft's text stays.
    let (shown, rest) = match blend(message) {
        Some((shown, end)) => (shown, message.get(end..)?),
        None => (message.to_owned(), ""),
    };
    let tail = if rest.is_empty() {
        tail.to_owned()
    } else {
        format!("{rest}{tail}")
    };
    Some((
        reason.get(..start)?,
        Refusal {
            text: format!("SolidCraft refused feature \"{name}\": {shown}"),
            category: known.map_or(GENERIC_CATEGORY, |k| k.category),
            upstream: known.map(|k| k.upstream),
        },
        tail,
    ))
}

/// What SolidCraft says when a finished blend cannot be joined to the body: no size, and the
/// usual cause is a blend wider than a face beside its edges.
const NO_SEW: &str = "does not sew into the body along its creases and rails";

/// A fillet or chamfer refusal about the size of its faces, reworded, and where SolidCraft's
/// own sentence ends in `message`. `None` for every other message.
fn blend(message: &str) -> Option<(String, usize)> {
    // A chamfer's kernel text can mention the fillet code it runs through, not the reverse.
    let (what, size) = if message.contains("chamfer") {
        ("chamfer", "distance")
    } else if message.contains("fillet") {
        ("fillet", "radius")
    } else {
        return None;
    };
    let larger = "is larger than the faces beside its edges allow";
    let (wide, sure) = if message.contains(larger) {
        (larger, true)
    } else if message.contains(NO_SEW) {
        (NO_SEW, false)
    } else {
        return None;
    };
    let mut end = message.rfind(wide)? + wide.len();
    let mut shown = if sure {
        format!("the {what} {size} is wider than a face beside its edges")
    } else {
        format!(
            "SolidCraft could not join the {what} to the body; the {size} is probably wider \
             than a face beside its edges"
        )
    };
    for label in ["at the edge at ", "limited by the face containing "] {
        if let Some((point, after)) = point_after(message, label) {
            shown.push_str(&format!(", {label}{point}"));
            end = end.max(after);
        }
    }
    let mut largest = None;
    for label in [
        format!("the largest {size} that fits is "),
        format!("the geometry limits the {size} to "),
    ] {
        if let Some((value, after)) = millimetres_after(message, &label) {
            largest = Some(value);
            end = end.max(after);
        }
    }
    for note in [
        "a contact line leaves the face it rolls on",
        "off a face they share",
        "a smaller size may still fail at corners",
    ] {
        if let Some(at) = message.find(note) {
            end = end.max(at + note.len());
        }
    }
    // The pick SolidCraft appends after the edge.
    if let Some(open) = message
        .get(end..)
        .filter(|rest| rest.starts_with(" [pick "))
    {
        end += open.find(']')? + 1;
    }
    match largest {
        Some(value) => {
            shown.push_str(&format!(
                ". The largest {size} that fits is {value} mm; use that or less"
            ));
            if message.contains("may still fail at corners") {
                shown.push_str(" (a smaller size may still fail at corners)");
            }
        }
        None => shown.push_str(&format!(". Try a smaller {size}")),
    }
    Some((shown, end))
}

/// The `(x, y, z)` that follows `label`, and where it ends.
fn point_after<'a>(message: &'a str, label: &str) -> Option<(&'a str, usize)> {
    let open = message.find(label)? + label.len();
    let rest = message.get(open..)?;
    if !rest.starts_with('(') {
        return None;
    }
    let len = rest.find(')')? + 1;
    Some((rest.get(..len)?, open + len))
}

/// The number of millimetres that follows `label`, and where its unit ends.
fn millimetres_after<'a>(message: &'a str, label: &str) -> Option<(&'a str, usize)> {
    let open = message.find(label)? + label.len();
    let rest = message.get(open..)?;
    let len = rest.find(" mm")?;
    let value = rest.get(..len)?;
    value.parse::<f64>().ok()?;
    Some((value, open + len + " mm".len()))
}

/// What the SolidCraft CLI said about a feature, when `reason` is such a failure
/// (`feature "X" failed: ...`, or `failed there:`, possibly inside a longer reason).
pub fn classify(reason: &str) -> Option<Refusal> {
    split(reason).map(|(_, refusal, _)| refusal)
}

/// `reason` with a SolidCraft refusal inside it reworded for a user, the text around it kept.
pub fn clean(reason: &str) -> String {
    match split(reason) {
        Some((before, refusal, after)) => format!("{before}{}{after}", refusal.text),
        None => reason.to_owned(),
    }
}

/// Where a ` (site N)` starts in `text`, and where it ends.
fn site_at(text: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    while let Some(found) = text.get(from..)?.find(" (site ") {
        let open = from + found;
        let digits = text.get(open + " (site ".len()..)?;
        let n = digits.bytes().take_while(u8::is_ascii_digit).count();
        if n > 0 && digits.get(n..)?.starts_with(')') {
            return Some((open, open + " (site ".len() + n + 1));
        }
        from = open + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_refusal_gets_its_category_link_and_loses_the_site() {
        let r = classify(
            "feature \"Fillet1\" failed: not supported yet: the blend is larger than the \
             neighbouring faces (site 387)",
        )
        .unwrap();
        assert_eq!(
            r.text,
            "SolidCraft refused feature \"Fillet1\": the blend is larger than the neighbouring faces"
        );
        assert_eq!(r.category, "fillet-overflows-neighboring-face");
        assert_eq!(
            r.upstream,
            Some("https://github.com/tangency-labs/solidcraft/issues/4782")
        );
    }

    #[test]
    fn the_american_refusal_text_gets_the_same_category() {
        let r = classify(
            "feature \"Fillet1\" failed: not supported yet: the blend is larger than the \
             neighboring faces (site 387)",
        )
        .unwrap();
        assert_eq!(r.category, "fillet-overflows-neighboring-face");
    }

    #[test]
    fn an_unknown_refusal_is_generic() {
        let r = classify("feature \"Loft2\" failed there: no profile (site 9)").unwrap();
        assert_eq!(r.text, "SolidCraft refused feature \"Loft2\": no profile");
        assert_eq!(r.category, GENERIC_CATEGORY);
        assert_eq!(r.upstream, None);
    }

    #[test]
    fn a_refusal_inside_a_summary_keeps_the_text_around_it() {
        assert_eq!(
            clean("history stopped at feature \"F\" failed: oops (site 4) (2 of 5 features kept)"),
            "history stopped at SolidCraft refused feature \"F\": oops (2 of 5 features kept)"
        );
        assert_eq!(clean("not mapped yet"), "not mapped yet");
    }

    #[test]
    fn a_blend_too_wide_for_its_faces_names_the_feature_and_the_size_that_fits() {
        let r = classify(
            "feature \"Round\" failed: not supported yet: the fillet is larger than the faces \
             beside its edges allow, at the edge at (1.000, 2.000, 3.000), limited by the face \
             containing (4.000, 5.000, 6.000): a contact line leaves the face it rolls on; the \
             geometry limits the radius to 1.5 mm; a smaller size may still fail at corners",
        )
        .unwrap();
        assert_eq!(
            r.text,
            "SolidCraft refused feature \"Round\": the fillet radius is wider than a face beside \
             its edges, at the edge at (1.000, 2.000, 3.000), limited by the face containing \
             (4.000, 5.000, 6.000). The largest radius that fits is 1.5 mm; use that or less \
             (a smaller size may still fail at corners)"
        );
        assert_eq!(r.category, "fillet-overflows-neighboring-face");
    }

    #[test]
    fn a_chamfer_too_wide_keeps_the_summary_around_it() {
        assert_eq!(
            clean(
                "history stopped at feature \"Bevel\" failed: not supported yet: the chamfer is \
                 larger than the faces beside its edges allow: one blend runs inside the band \
                 another takes off a face they share; the largest distance that fits is 0.5 mm \
                 (2 of 5 features kept)"
            ),
            "history stopped at SolidCraft refused feature \"Bevel\": the chamfer distance is wider \
             than a face beside its edges. The largest distance that fits is 0.5 mm; use that or \
             less (2 of 5 features kept)"
        );
    }

    #[test]
    fn a_blend_that_does_not_sew_is_not_shown_as_a_kernel_failure() {
        let r = classify(
            "feature \"Round\" failed: SMLib fillet: operation: the blend failed (status 1001): \
             failed: a blend past its faces does not sew into the body along its creases and \
             rails: a blend past its faces does not sew into the body along its creases and \
             rails, at the edge at (1.000, 0.000, 2.000) [pick #1/2 at (1.000, 0.000, 2.000)]",
        )
        .unwrap();
        assert_eq!(
            r.text,
            "SolidCraft refused feature \"Round\": SolidCraft could not join the fillet to the \
             body; the radius is probably wider than a face beside its edges, at the edge at \
             (1.000, 0.000, 2.000). Try a smaller radius"
        );
        assert_eq!(r.category, GENERIC_CATEGORY);
    }

    #[test]
    fn a_dutchman_reason_is_not_a_refusal() {
        assert_eq!(classify("sweep with a guide rail is not mapped"), None);
        assert_eq!(classify("a sketch was left out: not resolved"), None);
    }
}
