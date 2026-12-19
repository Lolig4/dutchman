#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
// Compile the same admission policy and options as the guest without requiring a
// component or allowing workspace feature unification to broaden the policy.
#[path = "../../src/options.rs"]
mod options;
#[path = "../../src/supported.rs"]
mod supported;

use dutchman_core::Format;
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

fn entry() -> Value {
    let manifest: Value = serde_json::from_str(include_str!("../../plugin.json")).unwrap();
    manifest["runtime"]["entries"][0].clone()
}

#[test]
fn claimed_extensions_match_supported_formats_in_both_directions() {
    let entry = entry();
    let claimed: Vec<_> = entry["extensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    let expected: BTreeSet<_> = Format::ALL
        .into_iter()
        .filter(|format| supported::supports(*format))
        .flat_map(|format| {
            // The host requires alphanumeric suffixes; core also accepts the
            // original hyphenated bundle name for other front ends.
            if format == Format::OnshapeBundle {
                // SolidCraft 0.55 and newer take the hyphenated name as well.
                vec!["onshapebundle".to_owned(), "onshape-bundle".to_owned()]
            } else {
                format
                    .extensions()
                    .iter()
                    .map(|s| s.to_ascii_lowercase())
                    .collect()
            }
        })
        .collect();
    assert_eq!(claimed.len(), expected.len(), "No duplicate claims");
    assert_eq!(claimed.iter().cloned().collect::<BTreeSet<_>>(), expected);
    for extension in claimed {
        assert_eq!(extension, extension.to_ascii_lowercase());
        // The host supplies a lowercase extension fact; core must also accept
        // the original filename, whose case is preserved.
        for spelling in [extension.clone(), extension.to_ascii_uppercase()] {
            let name = format!("Bracket.{spelling}");
            assert!(supported::supports(
                Format::from_path(Path::new(&name)).unwrap()
            ));
        }
    }
}

#[test]
fn launch_route_uses_file_first_form_and_safe_schema_defaults() {
    let entry = entry();
    assert_eq!(entry["kind"], "importer");
    assert_eq!(entry["file_first"], true);
    let properties = entry["input_schema"]["properties"].as_object().unwrap();
    let defaults: serde_json::Map<_, _> = properties
        .iter()
        .filter_map(|(key, value)| value.get("default").map(|v| (key.clone(), v.clone())))
        .collect();
    let form: options::Options = serde_json::from_value(Value::Object(defaults)).unwrap();
    let launch: options::Options = serde_json::from_value(json!({})).unwrap();
    assert_eq!(form.editable_history, launch.editable_history);
    assert_eq!(form.include_hidden_bodies, launch.include_hidden_bodies);
    assert_eq!(
        serde_json::to_value(form.up_axis).unwrap(),
        serde_json::to_value(launch.up_axis).unwrap()
    );
    assert!(form.parts_folder.is_none());
    assert!(launch.parts_folder.is_none());
    // Launch paths and read-only mode belong to the host, not importer options.
    assert!(!properties.contains_key("path"));
    assert!(!properties.contains_key("read_only"));
    assert_eq!(entry["input_schema"]["additionalProperties"], false);
    assert!(serde_json::from_value::<options::Options>(json!({"read_only": true})).is_err());
}
