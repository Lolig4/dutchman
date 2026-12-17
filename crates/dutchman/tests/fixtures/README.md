`history-output.json` is a handwritten, synthetic public report fixture.
It covers one emitted id, several emitted ids, no output, and inspection.
It contains no data from a design file.

`sync-events.golden.json` records the normalized JSON events for three synthetic
designs made from `generated_unit_cube.f3d` (whose origin is recorded in
`crates/dutchman-core/tests/fixtures/README.md`). The test changes one source and
edits its output to exercise the replacement refusal, keeps one source unchanged,
and moves one source away. Only temporary root paths, path separators, and elapsed
milliseconds are normalized; all event fields are compared.
