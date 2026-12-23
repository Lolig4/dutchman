# Contributing to Dutchman

Thank you for helping. Dutchman converts native CAD files into SolidCraft designs; reading the
native files is done by [cadmpeg](https://github.com/cadmpeg/cadmpeg). Bug reports, small
synthetic test files and pull requests are all welcome.

## Where to start

Open a pull request when you're ready. For a bigger change, a short comment on the issue first
helps avoid two people building the same thing; it isn't a reservation.

Pick a CAD program below, then an unchecked item on its parent issue, and open a pull
request. Every issue labeled [help wanted](https://github.com/dutchman-cad/dutchman/issues?q=is%3Aissue+is%3Aopen+label%3A%22help+wanted%22)
or [good first issue](https://github.com/dutchman-cad/dutchman/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22)
is open to anyone. Each issue states what is known, what is unknown, and how to verify the change
with public CC0 files and their STEP exports, so you can hand it straight to an AI agent: start it
with [AGENTS.md](AGENTS.md). Reading a native file belongs in
[cadmpeg](https://github.com/cadmpeg/cadmpeg); its issues use the same format. Issues labeled
`blocked` wait on a cadmpeg piece first; the issue says which.

### Pick a CAD program

Each program has one parent issue. Paste its block into your AI agent: it picks a sub-issue,
and works it to a pull request.

**SolidWorks** (`.sldprt`, `.sldasm`): [dutchman#866](https://github.com/dutchman-cad/dutchman/issues/866).
cadmpeg already reads the geometry and the parts of an assembly; this is about feature history,
holes, fillets, sweeps, lofts, sheet metal and mates.

```
Read https://github.com/dutchman-cad/dutchman/issues/866
Pick one unchecked sub-issue that is not labeled blocked
Clone https://github.com/dutchman-cad/dutchman
Follow AGENTS.md and docs/agents/solidworks.md
Open a pull request when the sub-issue's "How to verify" passes
```

**Solid Edge** (`.par`, `.psm`, `.asm`): [dutchman#840](https://github.com/dutchman-cad/dutchman/issues/840),
reading first in [cadmpeg#1862](https://github.com/cadmpeg/cadmpeg/issues/1862). Most items wait
on cadmpeg, so the cadmpeg side is the place to start.

```
Read https://github.com/dutchman-cad/dutchman/issues/840
Pick one unchecked sub-issue that is not labeled blocked; if all are blocked, take the
  open cadmpeg issue one of them depends on instead (its own block is at its top)
Clone https://github.com/dutchman-cad/dutchman
Follow AGENTS.md and docs/agents/solid-edge.md
Open a pull request when the issue's "How to verify" passes
```

**Onshape** (`.onshape-bundle`): [dutchman#891](https://github.com/dutchman-cad/dutchman/issues/891).
Dutchman fetches a Part Studio with your own API keys and converts it offline. Reading moves to
[cadmpeg#1572](https://github.com/cadmpeg/cadmpeg/pull/1572) first; the fetch and docs items are
open now.

```
Read https://github.com/dutchman-cad/dutchman/issues/891
Pick one unchecked sub-issue that is not labeled blocked; if all are blocked, take the
  open cadmpeg pull request or issue one of them depends on instead
Clone https://github.com/dutchman-cad/dutchman
Follow AGENTS.md and docs/agents/onshape.md
Open a pull request when the issue's "How to verify" passes
```

**Everything else** (Fusion, Inventor, FreeCAD, CATIA, NX, Creo, Rhino): no parent issue
yet. Start from a [file that didn't convert](https://github.com/dutchman-cad/dutchman/issues?q=is%3Aissue+is%3Aopen+label%3Aneeds-fixture)
or the [help wanted](https://github.com/dutchman-cad/dutchman/issues?q=is%3Aissue+is%3Aopen+label%3A%22help+wanted%22)
list, or ask in the [Discord](https://discord.gg/yTcseBEdeu) which program is next.

## Reporting a problem

Start with an anonymous report:

```sh
dutchman convert-all --out-dir converted --report-anon report-anon.json part.f3d
```

Replace `part.f3d` with your file or folder. Review `report-anon.json`, then open an issue
with the cause, counts, and versions it records. Include the three required versions
as described in [Report what you found](docs/testing-your-library.md#5-report-what-you-found).
Ordinary logs, JSON output, and journals contain file names and paths; keep them, the report key, and the salt private.

Keep the original design private. You may attach a small rebuilt reproduction if it
reproduces and you are free to share it; follow the
[minimum-reproduction guide](docs/minimum-reproduction.md). Never share the original or
local-key.json. Do not share designs from your employer or customers, or models downloaded
from libraries. See
[Testing Dutchman on your library](docs/testing-your-library.md#5-report-what-you-found).

Always report it here, on Dutchman, even when the report names cadmpeg or SolidCraft (an
`upstream` field, or a `f3d/…`, `inventor/…` or `sldprt/…` loss code). Don't file it on cadmpeg
or SolidCraft for the initial report: we work out where the fix belongs, take it upstream,
and tell you here when a Dutchman release has it. To help with a fix, choose the
[optional contribution tiers](docs/testing-your-library.md#want-to-go-further), using only
synthetic files. [docs/triage.md](docs/triage.md) says how reports are handled.

To test Dutchman on a whole library of your own without sharing a file, see
[Testing Dutchman on your library](docs/testing-your-library.md) and its issue form.

## Building and checking

CLI help uses uppercase sentence openings and final periods. Add help for every
command and argument, including positional arguments, and preserve doc comment
punctuation with clap's `verbatim_doc_comment` attribute. The recursive
`cli_help_is_complete_and_consistent` test checks Dutchman's declared command tree,
including flattened options. Clap's generated help and version entries and Pilot's
internals (maintained in its own repository) are outside this audit.

You need Rust 1.89 or newer.

```sh
cargo build --release
```

Development and test profiles disable debug information and strip linker symbols to keep
local and CI test builds small. To debug a test, override these with
`CARGO_PROFILE_TEST_DEBUG=2 CARGO_PROFILE_TEST_STRIP=none`. Each crate has one integration
test target: `cargo test -p dutchman-solidcraft --test all history::` selects the history module.
Plugin routing tests run with default features; its component and SolidCraft host modules require
`--features host-tests`. Add new integration modules under `tests/all/` and register them in its `main.rs`.
CLI and SolidCraft integration tests hold `let _integration_test = crate::parallel_test();`
for the whole test. Watcher and robustness checks use `crate::exclusive_test()` instead,
so their existing time budgets run without sibling test work. Stress tests that delegate to
other tests let those tests take their own guards. Keep these guards when adding tests.

The optional `dutchman-multicall` package combines the CLI, MCP server, desktop app,
Sync helper, and web server. Build it with
`cargo build --release -p dutchman-multicall --bin dutchman`; the output shares the
CLI binary's name, so build packages separately when collecting artifacts.
Use `cargo build --release -p dutchman` for the standalone CLI and MCP server.
The combined build needs the desktop app's platform dependencies. Its
`--no-default-features` build includes only the CLI and MCP entry points.
See [Building and packaging](docs/install.md#building-and-packaging) for dispatch names.
Keep argument parsing in the library entry points so both kinds of executable behave alike.

The offline help-link check (`python3 scripts/check-help-links.py`) checks docs paths
and heading anchors in help annotations, message strings, and web templates against
`docs/`. The CLI integration test also checks strings in the built executable. Run
this check when changing a help link or renaming a docs page or heading.

Before you open a pull request, run the checks CI runs (`.github/workflows/ci.yml`):

```sh
scripts/solidcraft-window.sh --print
python3 scripts/check-version-gates.py --base HEAD
python3 scripts/check-test-accept.py
python3 scripts/check-doc-anchors.py
python3 -m unittest discover -s scripts/tests -v
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

The offline documentation check verifies relative file links and GitHub heading anchors in
`README.md`, `CONTRIBUTING.md`, `docs/`, and `release-notes/`. Run
`python3 scripts/check-doc-anchors.py` after editing those documents.

Your pull request runs the quick checks: `changes` (which picks the rest), formatting, Linux
Clippy and x86_64 tests (or the focused docs tests), the release notes, changelog, and version
gates, screenshots when the desktop app changes, and the macOS tests when macOS code changes.
The slow checks run in the [merge queue](docs/merge-queue.md), which tests every pull request
again on top of `main` before it merges:

| Check | Runs in the queue when |
|---|---|
| `solidcraft-roundtrip`, in 0.18.2 and the newest release | any code changes |
| `test (windows-latest)` | platform code changes (see below) |
| `placements` (the small railcore and robot-arm assemblies) | conversion code or the cadmpeg pin changes |
| `pin-corpus` | the cadmpeg pin changes |
| `plugin-size` and `plugin-host` | the plugin, its packaging, or the cadmpeg pin changes |
| `msrv` (Rust 1.89) | a Cargo file changes |
| `wasm` | any code changes |

The summary of the `ci-result` job on your pull request names the ones that will run for your
change. If one fails in the queue, a comment on the pull request names the job and its first
error line, with a link.

All of these except `wasm` run on the pull request itself, under similar conditions, when its
base is a release branch (`release-*`), when it changes `.github/`, a script CI uses, `Cargo.lock`,
or any `Cargo.toml`, or when it has the `ci-full` label. Adding that label starts CI again on
the same commit, and later pushes keep running them while it stays. On a pull request from a fork, a
maintainer starts it (the `CI full` workflow). Use it when you expect trouble in one of them. Other labels start no CI run and leave the results you have.

Platform code means added or removed lines that touch platform conditions, process
spawning, or Windows-relevant path or file handling, the listed platform modules, and Windows
installer files. Test-only, Python, workflow, and docs changes do not select Windows on their own.
Cargo manifests and locks select it only for platform-specific dependency changes. Unreadable diffs
select Windows conservatively. Together with `ci-full`, the `windows` label runs the Windows tests
for any change, and the `plugin-size` label the plugin size check; alone they start nothing.

Mock servers use `accept_blocking` from
`crates/dutchman/tests/support/net.rs`; include that module by path in test targets.
The helper bounds accepting by a deadline and restores blocking reads on every platform.

The Unix web integration test `concurrent_uploads_keep_their_results_and_queue_the_third`
wraps the real web conversion worker in a bounded barrier. It verifies that the default two
conversion slots can run together, a third upload waits, and each job keeps its own result
page, report, design download, and ZIP archive. It uses the existing synthetic cube fixture
and requests different output formats to detect crossed downloads.

The full matrix runs after merge on main, nightly, on tags, and by hand: everything above for
every change, except the pin corpus, plus ARM64, macOS, Voron placements, and Docker images. A
break that only those show is caught on main right after merge instead of before.
ARM CI links test programs with LLD and records link durations in the job summary.
The required `ci-result` passes only when every check the run needs has succeeded; a skipped check
fails it unless the change doesn't need that check. (On main, `plugin-host` only reports.) A failing
main check opens or updates one main CI issue, which closes
when a newer main run is green. Reports follow the newest completed push run of this workflow;
moving main ahead while a run is still running does not discard its result. Release tags must
pass the full CI matrix on their exact commit before packaging or creating a release. To run
everything on a branch before queueing,
use `gh workflow run ci.yml --ref <branch>`; opt into release archives with `-f release-builds=true`.
Packaging paths and the former `release-build` label do not start full builds on PRs.
To run a round trip locally, put a SolidCraft release's `solidcraft-cli`
where `SOLIDCRAFT_CLI` points:

```sh
SOLIDCRAFT_CLI=/path/to/solidcraft-cli cargo test -p dutchman-solidcraft --test all
```

The desktop keyboard regression test uses `egui_kittest` to reach Add files, Convert,
Show in folder, and Settings with Tab and Enter at narrow and wide window sizes in both
themes. Run it with `cargo test -p dutchman-gui --test all ui::
keyboard_main_actions_work_with_tab_and_enter`. File selection and folder launches use
injected handlers; conversion uses the synthetic cube fixture. Keep these tests on the
real focus chain rather than assigning focus or clicking accessibility nodes.

### Refresh the formats JSON golden

`crates/dutchman/tests/fixtures/formats.golden.json` records the complete stdout of
`dutchman formats --json` in the default build. When a format is intentionally added or
changed, regenerate it by running the test, and review the full diff:

```sh
DUTCHMAN_UPDATE_GOLDEN=1 cargo test -p dutchman --test all cli::formats_json_matches_golden
```

Run the same test without `DUTCHMAN_UPDATE_GOLDEN` to check the saved output. The golden
test requires the `freecad` feature; builds without it retain the focused format checks.

### Build Dutchman against a local cadmpeg

The workspace `Cargo.toml` pins every cadmpeg crate it names directly (`cadmpeg-codec-f3d`,
`cadmpeg-core`, `cadmpeg-ir` and `cadmpeg-registry`) to one cadmpeg Git revision.
The tagged pin candidate temporarily uses the fork at
`https://github.com/raykholo/cadmpeg`; see [the release pin policy](docs/releasing.md).
To try a change in a cadmpeg checkout without pushing it, patch that source to your checkout.
The `[patch]` header must match the Git URL in `Cargo.toml`: replace the upstream URL
in the example below with the fork URL while using this candidate. Put this in
`.cargo/config.toml` in the Dutchman checkout, with cadmpeg cloned beside it (change the
paths if yours is elsewhere). Every cadmpeg crate in `Cargo.lock` needs a line, because the
registry pulls in the codecs too:

```toml
[patch."https://github.com/cadmpeg/cadmpeg"]
cadmpeg-asm = { path = "../cadmpeg/crates/cadmpeg-asm" }
cadmpeg-codec-catia = { path = "../cadmpeg/crates/cadmpeg-codec-catia" }
cadmpeg-codec-creo = { path = "../cadmpeg/crates/cadmpeg-codec-creo" }
cadmpeg-codec-f3d = { path = "../cadmpeg/crates/cadmpeg-codec-f3d" }
cadmpeg-codec-freecad = { path = "../cadmpeg/crates/cadmpeg-codec-freecad" }
cadmpeg-codec-iges = { path = "../cadmpeg/crates/cadmpeg-codec-iges" }
cadmpeg-codec-inventor = { path = "../cadmpeg/crates/cadmpeg-codec-inventor" }
cadmpeg-codec-nx = { path = "../cadmpeg/crates/cadmpeg-codec-nx" }
cadmpeg-codec-pvz = { path = "../cadmpeg/crates/cadmpeg-codec-pvz" }
cadmpeg-codec-rhino = { path = "../cadmpeg/crates/cadmpeg-codec-rhino" }
cadmpeg-codec-sat = { path = "../cadmpeg/crates/cadmpeg-codec-sat" }
cadmpeg-codec-sldprt = { path = "../cadmpeg/crates/cadmpeg-codec-sldprt" }
cadmpeg-codec-step = { path = "../cadmpeg/crates/cadmpeg-codec-step" }
cadmpeg-container = { path = "../cadmpeg/crates/cadmpeg-container" }
cadmpeg-core = { path = "../cadmpeg/crates/cadmpeg-core" }
cadmpeg-ir = { path = "../cadmpeg/crates/cadmpeg-ir" }
cadmpeg-measure = { path = "../cadmpeg/crates/cadmpeg-measure" }
cadmpeg-parasolid = { path = "../cadmpeg/crates/cadmpeg-parasolid" }
cadmpeg-protein = { path = "../cadmpeg/crates/cadmpeg-protein" }
cadmpeg-registry = { path = "../cadmpeg/crates/cadmpeg-registry" }
```

Then build as usual (`cargo build -p dutchman`). The patch changes `Cargo.lock`, which now
names the local paths. Keep both the `Cargo.lock` change and `.cargo/config.toml` out of
your commits: do not stage them, or run
`git update-index --assume-unchanged Cargo.lock .cargo/config.toml`
(undo with `--no-assume-unchanged`) and `git checkout Cargo.lock` when you are done.

To build against a commit of cadmpeg's `main` instead of a local checkout, run
`scripts/use-cadmpeg-main.sh <cadmpeg commit sha>`. It moves every pin to that commit and
updates `Cargo.lock`; do not commit what it changes either.

### Update the conversion text report golden

The conversion text report golden is in
`crates/dutchman/tests/golden/partial-conversion.report.txt`. Its synthetic report is
built in `crates/dutchman/tests/text_report.rs`; only the build identity header is
normalized. Run `cargo test -p dutchman --test all text_report::` to compare it. To update
it after an intentional report change, run the same command with
`DUTCHMAN_UPDATE_GOLDEN=1` and review the golden diff before committing.

### Check one file quickly

A `--release` build takes a long time, and a plain debug build converts a large design too
slowly to wait for. A debug build optimized enough (`opt-level = 2`, no debug information)
converts one design in reasonable time, and it builds much faster than `--release`:

```sh
cargo build -p dutchman --config profile.dev.opt-level=2 --config profile.dev.debug=0
target/debug/dutchman convert path/to/design.f3d --no-verify
```

Use `--release` for timings and for anything you report as a speed.

### GUI screenshots from CI

A pull request that changes how the desktop app looks needs screenshots, and they come from
GitHub CI, not from your machine. Add the `needs-screenshots` label to the pull request (the
GUI screenshots workflow then runs on every push while the label stays), or start it by hand
with `gh workflow run screenshots.yml --ref <branch>`; `-f filter=<test name>` renders one test.
When the run finishes, download its `screenshots-<number or ref>` artifact from the run's page
(or `gh run download <run id>`), then attach the images to the pull request yourself. The
workflow posts nothing.

`solidcraft_target_default_screenshots` captures the 0.60 target choices and installation
warning at 1280×800 in both themes and English/German locale settings. Its
`solidcraft-target.md` artifact compares the locales side by side; the SolidCraft controls
currently use English text in both locales. The target selector exposes its full displayed
label to accessibility queries. The general preview uses SolidCraft 0.60 for the current
release case; the 0.50 window capture checks the warning about losing feature history.

### Testing interrupted conversions

The debug-only `DUTCHMAN_TEST_SLOW_OUTPUT` environment variable pauses an atomic
write to that exact output path for 30 seconds with synthetic partial bytes in its
temporary file. The CLI test `interrupted_convert_removes_temporary_design` uses
this hook with the generated cube fixture to check Ctrl-C and SIGTERM cleanup,
including preservation of an existing design with `--replace`. Release builds
ignore the hook. Without the variable, writes proceed normally.

### Desktop control text

Keep English and German button labels and column headers within **43 Unicode characters**
(`str::chars().count()`, not UTF-8 bytes). The longest current
label, the German **In CAD Lifeboat öffnen (ohne API-Schlüssel)**, is exactly 43 characters.
The `button_and_column_header_strings_stay_within_length_budget` test in
`crates/dutchman-gui/src/i18n.rs` checks the control inventory in both displayed languages,
including English fallback for pending translations. Add new button and column-header IDs
and every conditional label to that inventory. Placeholder names count as written in the
catalog; user data, such as design names and formatted counts, can be longer.

Keep labels concise instead of raising the budget to make a failing test pass. A character
budget is an early warning, not a pixel-width guarantee: review English and German screenshots
when changing control text, especially labels with placeholders. The same test checks controls still written with English literals. Update
the literal inventory when changing those labels, and use catalog IDs for new controls.

### Flaky and known-failing tests

CI runs the workspace tests with cargo-nextest and retries a failed test once. A test that
passed only on the retry does not fail the run, but it is listed in the job summary under
"Flaky (passed on retry)" and in the `flaky-tests-<job>` artifact, and it must be fixed that
week. `scripts/known-failing.txt` lists tests that are red on main (one `crate::module::tests::name`
per line, with the reason in a comment); they do not eject a pull request from the merge queue,
though pull request runs still fail on them. Remove the line when the test is fixed.

### Use CI-built binaries instead of building locally

Pull requests and pushes to main build the debug profile and run the tests, which is what
checks them. The optimized programs (thin LTO, the same `dutchman`, `dutchman-mcp` and
`dutchman-gui` a release ships) come from three places:

- `main`: the nightly build, made every day from main and kept for 7 days. The script says which
  commit and day it took.
- a release candidate (`rc`, or a tag such as `v0.2.8-rc.1`): the full release build of a
  candidate tag, kept for 30 days.
- a pull request: its full build, started by hand with
  `gh workflow run release-build.yml --ref my-branch`. A full CI dispatch also builds release
  artifacts, under the CI run in Actions. Packaging changes and labels do not start builds on PRs.

To try a change without building it:

```sh
scripts/fetch-ci-binary.sh main aarch64-apple-darwin /tmp/dutchman-main           # newest nightly of main
scripts/fetch-ci-binary.sh 123 x86_64-unknown-linux-gnu /tmp/dutchman-pr-123      # pull request 123 (if it has a full build)
scripts/fetch-ci-binary.sh v0.2.8-rc.1 x86_64-pc-windows-msvc /tmp/dutchman-rc    # a release candidate (or: rc)
```

The script needs the `gh` command, signed in, and prints the path of the unpacked `dutchman`.
To fetch by hand: `gh run download <run> -n <artifact>`; a downloaded
artifact has lost its executable bit, so `chmod +x` the programs.

## Code style

Use American English in documentation, Rust strings, comments, and test function names.
Run `python3 scripts/check-american-english.py` to check spelling. Keep stable interface
names and quoted external text in `scripts/american-english-allowlist.txt`, with a reason.

Run `python3 scripts/check-safe-output.py` when changing direct file writes. Allowances in
`scripts/safe-output-allowlist.txt` must match current counts exactly: lower them when calls
are removed, or remove the entry when the count reaches zero. The check reports the exact
number to set for unused allowances.

- **Never crash.** A damaged or unexpected file must come back as an error, never a panic.
  The workspace lints deny `unwrap`, `expect`, `panic!`, `todo!`, `unimplemented!`,
  `unreachable!` and slice indexing outside tests, and forbid `unsafe`. Use `Result`, `?`,
  `get()` and checked arithmetic. Compile-time helpers follow the same rule; keep lint
  allowances scoped to `#[cfg(test)]` code. Every call into cadmpeg is guarded against panics.
- **Treat file contents as hostile.** Cap sizes and loop counts that come from a file.
- **Messages are for people.** Say what happened and what to do next, plainly, in sentence
  case. Say "not supported yet" for a gap in Dutchman or cadmpeg; don't call the user's file
  corrupt or invalid. Use "convert", not "import", for what Dutchman does.
- **JSON reports are stable.** Within a schema version (`dutchman.convert/1`), fields are only
  added. A change that would break a reader needs a new version. Update
  [docs/json.md](docs/json.md) with any field you add.
- **Tests use synthetic files only.** See [Test files](#test-files).

## Pull requests

1. Fork the repository and branch from `main`.
2. Keep each pull request to one topic, with tests for what changed.
3. Update the docs it affects: [docs/guide.md](docs/guide.md) for commands and messages,
   [docs/mcp.md](docs/mcp.md) for the MCP tools, [docs/json.md](docs/json.md) for report
   fields, the format pages, and [skills/](skills/) when a tool or message the skill
   describes changes. Desktop app text that is in the catalogs changes there; see
   [docs/translations.md](docs/translations.md).
4. Add a [changelog.d/](changelog.d/) fragment for the change; do not edit `CHANGELOG.md`. Fragment names use lowercase letters and digits separated by single hyphens or dots (such as `solidcraft-0.64.md`), and no two fragments may repeat a bullet; `python3 scripts/changelog.py check` checks both.
   Run `python3 scripts/changelog.py check` and `python3 scripts/changelog.py preview`.
5. Open the pull request against `main` and make sure CI passes.

A few things reviewers ask about most:

- **Which version a change belongs to.** Better results on formats Dutchman already accepts, a newer
  cadmpeg pin with no visible change of shape, bug fixes, wording, docs and performance go in a patch
  release (`0.x.Y`). A new way in (a new format, source or module), a new command, option, setting or
  app flow, any breaking change (CLI flags or exit codes, output file layout, the plugin manifest,
  dropping a supported SolidCraft version) or a new newest SolidCraft minor goes in a minor release
  (`0.X.0`), whose notes carry a "Breaking changes" section when there is one. The full rule is in
  [docs/releasing.md](docs/releasing.md#choosing-the-version).
- **SolidCraft versions.** Keep the 0.18.2 opens-in floor, its CI job and all existing writer checks.
  Before starting, run `scripts/solidcraft-window.sh --print`: new work targets only newest plus releases
  published in the last 14 days. Never back-port features or add gates older than that window;
  flatten new features for older targets with a named reason, keeping the file opening.
- **Keep the default output.** A new behavior that changes what an existing file converts to
  (orientation, units, placement, names) is opt-in behind a flag, and the default output stays
  the same. Change a golden file or a placement expectation only when the change means to, and
  say why in the pull request.
- **Checks compare with the source.** Blend proving, the partial-history body comparison and the
  SolidCraft replay compare the written design with the source's coordinates, so a change that
  transforms the whole output applies it only where the final file is written, after them.
- **Land what works.** If your change needs an unmerged cadmpeg change, keep it as a draft until
  cadmpeg merges it and Dutchman's pin includes it, then switch everything on in one pull
  request. No commented-out code, ignored tests, or docs announcing what the build can't do yet.
- **Big features land in small pieces on `main`.** Don't keep a feature on a long-lived branch: it
  drifts from `main` and gets harder to merge each day. Land it as a series of small pull requests
  behind a setting that is off by default and absent from the docs and the app's visible settings
  until the feature is finished. The pull request that turns it on is the one that meets the
  feature's "Done means" list, and it adds the docs and changelog fragment. A branch with unmerged
  work older than 7 days is a problem to act on: land a piece of it, or close it.
- **Measure numbers that drive decisions**, such as the memory and time estimates in
  `crates/dutchman/src/choices.rs`, and put the measurements in the pull request.
- **Changelog fragments are for users:** one to three short bullets on what they get. Detail
  belongs in the docs.

Write commit messages and pull request titles in the imperative, in sentence case, saying
what changes for the user: "Map patterns of features", "Convert SolidWorks parts".

## License

Dutchman is licensed under the [Apache License, Version 2.0](LICENSE). By contributing, you
agree that your contributions are licensed under the same terms (section 5 of the license).
There is no separate contributor agreement or sign-off.

## Clean-room rule

Proprietary formats are decoded from public information and from files their owners made
themselves, never from leaked or confidential material, decompiled programs, or someone
else's private designs. Native decoding belongs in cadmpeg, not in Dutchman: reading any part
of a native file's bytes (a zip member, a stream such as `BulkStream.dat`, a table) is
decoding, and goes there.

- Don't add code, test files or documentation that comes from another CAD program's source,
  SDK samples or help, or from material under a confidentiality agreement.
- Don't add third-party CAD files: no designs from model libraries, vendors, employers or
  customers.
- New test files are synthetic: built in code, or taken from cadmpeg's public test suite, with
  their origin written down in `crates/dutchman-core/tests/fixtures/README.md`: the merged
  cadmpeg commit and path a file was copied from, or how it was generated.
- Tests for bugs found on private files use generic dimensions and synthetic geometry: never
  copy a private design's numbers, names or shapes into a test.

## Test files

The MCP timeout regression uses a debug-only worker stall on a synthetic fixture and a real
one-minute `DUTCHMAN_DESIGN_TIME_LIMIT`. Allow a little over a minute for
`convert_timeout_names_the_limit_and_leaves_no_output`; release builds omit the stall hook
and this test.

The files in [`crates/dutchman-core/tests/fixtures/`](crates/dutchman-core/tests/fixtures/)
are synthetic inputs from cadmpeg's test suite, or generated with cadmpeg's own encoders;
none is a real design. Their README records where each came from. Expected results are kept
as golden files in `crates/dutchman-solidcraft/tests/golden/`.

## Moving the cadmpeg pin

Dutchman pins cadmpeg to one commit of its `main` (the `rev` in the workspace `Cargo.toml`).
Move it after a batch of cadmpeg merges, never for one commit alone: run the tests, the
SolidCraft round trip and the anonymous-report leak check first (docs/releasing.md).

## Adding a format

Dutchman never parses a native format itself. A new format starts in cadmpeg: once cadmpeg
publishes a codec for it, Dutchman can convert it. Open the Dutchman pull request when the
codec is merged into cadmpeg's `main` and the pin includes it, or keep it as a draft until then.

1. Turn the codec on in the `cadmpeg-registry` features in the workspace `Cargo.toml`.
2. Add the format to `Format` in `crates/dutchman-core/src/format.rs` (its id, extension,
   name, family and `codec_id`), and to `ALL`. Format ids are part of the JSON reports, so
   choose them once.
3. Add its row to `dutchman formats` in `crates/dutchman/src/formats.rs`, saying plainly what
   converts.
4. Add a synthetic fixture with its provenance, and tests: decoding in
   `crates/dutchman-core/tests/all/decode.rs`, the written design against a golden file in
   `crates/dutchman-solidcraft/tests/all/end_to_end.rs`. The hostile-input test
   (`crates/dutchman-solidcraft/tests/all/robustness.rs`) picks up every fixture in that folder
   by itself. Add the fixture to the round-trip job's list in `.github/workflows/ci.yml`.
5. Write `docs/<format>.md`: what converts, what does not yet, and which upstream gaps stand
   in the way. List the new extension in the README, [docs/guide.md](docs/guide.md),
   [docs/json.md](docs/json.md) (`input.format`) and the MCP tool descriptions.

### Offline script tests

The Python script tests use synthetic data and mocked HTTP responses. Run
`python3 -m unittest discover -s scripts/tests -v` without network access; discovery
must finish within two minutes. Subprocess checks have ten-second timeouts, and
polling tests use a finite fake clock instead of waiting for wall time.

On Linux, `sudo unshare --net -- bash scripts/test-scripts-offline.sh` runs every
test file with a 60-second limit, then discovery with a 120-second limit. CI runs
this audit and uploads per-file logs and `results.txt`, including exit codes and
elapsed seconds. Exit code 124 identifies a timeout. Logs default to
`.lane/script-tests/`. The HTTP tests mock transport, so they need no listening
sockets or external services.

### Check American English

Run `python3 scripts/check-american-english.py` to check prose and production Rust
strings under `crates/*/src`. The Rust check covers messages, report reasons, and
desktop labels, including raw strings. It skips comments, test files, test-only
items marked `#[cfg(test)]` or `#[test]`, and bare machine-readable tokens outside
message and label calls. Keep quoted text from other programs verbatim; record
those exceptions in `scripts/american-english-allowlist.txt` with a reason.

### Check message wording

Run `python3 scripts/check-message-wording.py` when changing messages or docs. It checks
Rust string literals in `crates/*/src` (excluding tests and identifiers) and `docs/*.md`.
Describe what could not be read and what the person can do next; say "not supported yet"
for a gap. Use `--list` to audit hits. Quoted output from another program and other justified
exceptions belong in `scripts/message-wording-allowlist.txt`, with a path, exact fragment,
and reason separated by tabs. Keep exceptions narrow so new messages remain checked.
