`history-output.json` is a handwritten, synthetic public report fixture.
It covers one emitted id, several emitted ids, no output, and inspection.
It contains no data from a design file.

`batch-report.md` is the golden Markdown summary of three handwritten synthetic
saved conversion reports in `batch_report.rs`: full history, partial history, and
an unsupported design. No CAD file or private design data is used. The test uses
absolute temporary paths and synthetic timings; the summary makes paths relative
and omits timings, and the test removes only the build identity line. This covers
the summary writer shared by `convert-all --batch-report` and `batch-report`.

`sync-events.golden.json` records the normalized JSON events for three synthetic
designs made from `generated_unit_cube.f3d` (whose origin is recorded in
`crates/dutchman-core/tests/fixtures/README.md`). The test changes one source and
edits its output to exercise the replacement refusal, keeps one source unchanged,
and moves one source away. Only temporary root paths, path separators, and elapsed
milliseconds are normalized; all event fields are compared.
