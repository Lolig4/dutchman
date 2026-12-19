//! Keep the command-line exit table in sync with the binary's status definitions.

use std::collections::BTreeSet;

#[test]
fn command_line_documents_every_exit_code() {
    let _integration_test = crate::parallel_test();
    let source = include_str!("../../src/exit_codes.rs");
    let defined: BTreeSet<u8> = source
        .lines()
        .filter(|line| line.starts_with("pub(crate) const "))
        .map(|line| {
            line.split_once(" = ")
                .unwrap()
                .1
                .trim_end_matches(';')
                .parse()
                .unwrap()
        })
        .collect();
    assert!(!defined.is_empty(), "No exit-code definitions found");
    let docs = include_str!("../../../../docs/command-line.md");
    let table = docs
        .split_once("| Exit | Meaning |")
        .unwrap()
        .1
        .trim_start()
        .lines()
        .skip(1)
        .take_while(|line| line.starts_with('|'));
    let mut documented = BTreeSet::new();
    for row in table {
        let mut cells = row.split('|').skip(1);
        let code: u8 = cells.next().unwrap().trim().parse().unwrap();
        let description = cells.next().unwrap().trim();
        assert!(!description.is_empty(), "Exit {code} needs a description");
        assert!(documented.insert(code), "Exit {code} is listed twice");
    }
    assert!(
        defined.contains(&3),
        "Keep the partial-conversion exit code"
    );
    assert_eq!(
        documented, defined,
        "Update docs/command-line.md exit table"
    );
}
