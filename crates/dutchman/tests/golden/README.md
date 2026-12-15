# Contents JSON golden

`contents.json` is the compact JSON emitted by the contents serializer for a design
built in code in `json::compact_loss_tests::contents_json_matches_golden`. It uses
cadmpeg's public synthetic unit cube and a synthetic parameter and mapping verdict;
it contains no native or third-party design file. The target version and input path
are fixed so host paths and installed releases do not affect the snapshot.

The test compares text to protect field order as well as JSON shape and values.
Refresh it intentionally by setting `DUTCHMAN_UPDATE_GOLDEN=1` when running
`cargo test -p dutchman --lib contents_json_matches_golden` through the supported
test runner. Review the snapshot diff before accepting it.
