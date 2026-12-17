# Merge notes

- `crates/dutchman/src/json.rs`: resolved the single conflict at the start of the test module by retaining main’s full conversion report field inventory test alongside the conversion schema documentation and changelog sync test. Main already includes the branch’s schema sync test and documentation, so neither test needed weaker assertions or changed expectations. All new serializer fields, tests, and documentation from main survive; the resolved source and JSON documentation match main.

Checks passed:

- `cargo fmt --all --check`
- `python3 scripts/check-doc-anchors.py`: 71 documents, 0 broken links.
- `python3 scripts/check-oxford-comma.py`: 0 missing commas.
- `git diff --check`
- `git grep -n '^<<<<<<<'`: no matches.

Rust tests remain for CI, as requested. No GitHub calls, commits, or pushes were made.
