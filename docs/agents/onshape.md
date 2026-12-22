# Working an Onshape issue with an AI agent

For the Onshape sub-issues of [#891](https://github.com/dutchman-cad/dutchman/issues/891)
(#892-#899). Read [AGENTS.md](../../AGENTS.md) first: it has the build, the checks, and the
pull-request rules. This page adds what is specific to Onshape.

## Where the work splits

Open a pull request when you're ready; for a bigger change, a short comment on the issue first
helps avoid duplicate work (it isn't a reservation).

Onshape is a web application, so Dutchman works from a `.onshape-bundle`: a ZIP of the Onshape
REST responses for one Part Studio at one pinned microversion ([docs/onshape.md](../onshape.md)).
`dutchman onshape fetch` writes it with the user's own API keys (`crates/dutchman/src/onshape/`);
conversion is offline.

Part Studio history now routes through cadmpeg's
`cadmpeg-codec-onshape` ([cadmpeg#1572](https://github.com/cadmpeg/cadmpeg/pull/1572)), with the
format in cadmpeg's `docs/formats/onshape.md`. The in-tree reader is a fallback for codec refusals. Do not add new reading to it: put
it in cadmpeg, and keep the Dutchman pull request a draft until Dutchman's cadmpeg pin includes
it (the `rev` of the `cadmpeg-*` crates in the workspace `Cargo.toml`). Fetch work (#896) and
docs work (#897) are Dutchman's.

## Steps

1. **Read the issue.** Its **Known**, **Unknown**, and **How to verify** sections are the brief.
2. **See what is read.** Convert a fixture with `--json` and read the `history.features` rows:
   each has a `kind`, a `status`, and a `reason`. `cadmpeg dump` and `cadmpeg check` show the
   CADIR and its losses on the cadmpeg side.
3. **Find the mapping.** Feature history mapping is in `crates/dutchman-solidcraft/src/history/`,
   one file per operation. Onshape features arrive as the same CADIR operations every format uses.
4. **Respect the SolidCraft versions.** Run `scripts/solidcraft-window.sh --print`.
   `python3 scripts/check-version-gates.py --base origin/main` checks the gates.
5. **Test with synthetic bundles.** The public fixtures are in
   `crates/dutchman-core/tests/fixtures/onshape-*.onshape-bundle`, built by the Python scripts
   beside them. Never commit a bundle fetched from a real document unless its owner published it
   under CC0.
6. **Spend few API calls.** Onshape counts API calls per year (2,500 on Free and Standard). Test
   fetch code against the mock HTTP client in `crates/dutchman/tests/all/onshape.rs`; fetch from Onshape
   only for a final check, and put the number of calls spent in the pull request.
7. **Open the pull request.** Docs for the change (`docs/onshape.md`), a `changelog.d/` fragment,
   "Part of #891" and "Closes #N" in the description.

## Paste into your agent

```text
Work on <URL>
Read AGENTS.md and docs/agents/onshape.md, then follow the issue brief.
```

Writer-only tests that need a sketch-only input should construct a synthetic typed
design sketch with no geometry or source STEP. Removing records from the old
`native/onshape/features` arena does not remove features from a decoded design.
Keep reader and fetch coverage in bundle-based tests; keep no-import, no-STEP-blob,
and replay checks in the shared writer tests when porting their inputs.

Feature-list mocks for loss-free fetch/read tests must state `rollbackIndex`
explicitly. A single active sketch has its rollback bar after entry 1; an omitted
position tests the decoder’s missing-position report instead.

Shared writer tests for conic rendering and selected sketch regions use typed
design entities and boundary picks over the public synthetic plate STEP. Keep
the original STEP and evaluator checks; the bundle conversion tests retain the
Onshape reader coverage.

Shared parameter-writer fixtures bind sketch dimensions and feature extents by
parameter identity. Dependent source expressions use reference tokens, preserving
units and resolved lengths. A fallback fixture keeps the same typed parameters
while leaving the sketch attachment unresolved; assert that no sketch maps.

Inch writer fixtures retain millimeter cached lengths while their display units
are inches, and symmetric spans state whether the amount is total. An explicitly
unread input-edge selection keeps its blend kind and dimensions for a named writer
refusal; native provenance and final-state selections still need their own proof.

Source-STEP verification tests assert that the synthetic plate’s original export
bytes reach `Model::source_step` unchanged before running the writer’s mismatch
cases. These writer fixtures do not replace bundle-decoder integration coverage.

Unsupported-operation bundle tests inspect decoded design history and the writer
refusal rather than expecting an empty design arena. Retain the source diagnostic,
all option combinations, absence of the unsupported editable feature, and the
imported final geometry checks.

Retained source-STEP tests use typed model assets to check the decoder/writer
boundary: preserve root-export bytes exactly, ignore referenced exports, and
refuse to choose between multiple root exports. These checks do not establish
that a sketch attachment was decoded or projected correctly.

When a placement or refusal fixture includes an unsupported synthetic feature,
give it a valid REST feature envelope (type tag, ID, name, suppression state and
parameters) and an explicit list rollback position. Unsupported construction
should be the test condition, independently of missing record metadata.

Regression inputs used by public conversion must exercise the same automatic
codec-first route. Calling `read_onshape_in_tree` is not evidence that users reach
fallback for that input: dispatch selects it only for `UnsupportedDialect` or
`NotImplemented`. Keep a public-route test unless that eligible refusal has been
established. A successful partial decode, malformed input, or resource refusal does
not select fallback. On failure, retain the `onshape/in-tree-reader` report marker
(or its absence) with the decoder error to identify the selected route.

Typed region boundaries carry entity or fragment identity, without a `reversed`
field. Whole-boundary projection recovers traversal from connected geometry and
hole membership; direction flags belong only to the projected model view.

Synthetic snapshot responses must include the tables emitted by `snapshot.fs`:
`entityIds`, `entities`, `featureCreations`, `variables`, and `sketchPlanes`, along with
`schemaVersion`. Empty tables are explicit; missing tables test snapshot refusal.
Keep these mocks on public offline conversion, including incomplete-plane cases.

A full-range explicit boundary uses a singleton fragment (`index: 0, count: 1`),
not an `interval` field in a design boundary. The projection computes numeric
intervals from the carrier. Intersected carriers still require complete cut counts.
Historical rail fixtures distinguish native selection identities without inventing
which feature generated an edge. Attached bend fixtures supply complete relief
and transition records when testing the pinned schema.

Synthetic design-history scopes must name a real model product definition. The
shared core recipe adds an embedded definition for its synthetic scope without
assigning the cube's unrelated geometry to that definition. Keep neutral
validation enabled in parameter and hole regressions; a minted scope ID alone
is not a product record.

Typed history fixture builders must use the direct CADIR reader after editing
`design` records. The legacy-edit test adapter is for edits to projected model
rows; a stale cube projection can otherwise replace the newly built history.
Keep source bundle conversions on their public reader route.

Fallback parameter retention is an explicit capability: a typed parameter can
state `dutchman:retain_without_sketches` as a literal Boolean source setting.
Ownerless parameters alone do not opt in; generic native fallback archives keep
their previous output. Synthetic Onshape fallback fixtures state this capability.

The STEP decoder can report `step/topology.pcurve-global-fidelity-unproved` even
when feature history maps. This is a missing global fidelity witness, not proof
that a particular feature failed. Keep cadmpeg's reported severity: retaining
`Model::source_step` does not establish that witness, and the STEP writer passes
`Model::fidelity` to its encoding plan rather than manufacturing a proof. In a
STEP-backed synthetic test about unrelated history behavior, allow only this
exact code alongside the expected diagnostics; keep checking every other loss.
A test specifically proving pcurve fidelity must still require the witness.

Shared writer loft fixtures can state a direct region reference or wrap it as a
profile (optionally planar). Preserve the reference tag while translating both
forms: selected regions must not become whole-sketch picks. Native sweep refusal
tests assert the typed selection diagnostic, retaining the blocked-feature checks.

Established-reader replay fixtures call `read_onshape_in_tree` explicitly: a successful
codec read may retain native variable operations or omit historical hole topology.
Public-route admission tests remain separate. Typed thin-wall writer fixtures translate
edited model rows into a complete design timeline and discard the native history cache
before changing the typed output; a lone extrusion row is not a complete sketch history.
