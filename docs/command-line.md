# The command line

`inspect` and `convert` refuse input files larger than 1 GiB (1,073,741,824 bytes)
before reading their contents. The error names the file size and cap. Split the
design into smaller files in the source CAD program, then try again.

## Continue from a desktop result

The desktop **Ask your AI about this file** prompt reads the installed
`AGENTS.md` and conversion skill first (with GitHub URL fallbacks when absent), then the
saved plain `<stem>.report.json`. It names the full path of `dutchman` beside the running app
(`dutchman.exe` on Windows, `Contents/Helpers/dutchman` in a macOS app bundle). There is
no server to connect. Optional follow-up commands
use `--json` and a fresh scratch folder next to the converted design. `inspect INPUT --json`
reads without converting; `diagnose INPUT --out SCRATCH --time-limit 30s --json` tries
parts separately. For a specific trial use
`convert INPUT -o SCRATCH/trial.sc --part P --stop-at-feature N --json`.
`--stop-at-feature` requires `--part`; feature numbers count active timeline features,
and 0 tries stored shape only. Once diagnosis has identified a failing part,
`repro INPUT --out FRESH_SCRATCH --from-diagnose DIAGNOSIS --json` reuses that diagnosis.
Do not run a whole-file conversion again or overwrite the original, converted design,
or saved report. Nothing is sent without asking. See [desktop usage](desktop.md#ask-your-ai-about-this-file).

## Look into a conversion that went wrong: investigate

```sh
dutchman investigate design.f3d [--out FOLDER] [--report FILE] [--no-compare] [--yes | --no-send] [--json]
```

One command for the AI a user asks for help. It reads the report the desktop app saved beside
the design (`design.report.json` or `design.failed.json`), or converts the design once into
the private folder when there is none. A conversion that failed is then narrowed to its
first failing feature, as `diagnose --narrow` does. Everything goes into one private folder,
`design.f3d.investigate` beside the design unless `--out` names another.

The summary starts with what failed and what to do next in plain words. It stays under
16 KiB, keeps its sections, and leaves technical diagnostics and overflow in the private
conversion report.

The one file made to be shared is `summary.md`: versions, format, and outcome, the replays that
may be wrong (a kept feature whose profile the check did not confirm, or a profile region that
doesn't match the source), the first blocked feature of each kind with its place in the
timeline, SolidCraft's own refusals with where they are tracked, the failure, and what the
narrowing found, and what the conversion lost. It is built from the
[anonymous report](report-anon.md) data and checked in code before it is written: it holds no
file, part, or feature name, no path and no number from the design. If that check fails,
nothing is written and the error says so.

It also converts the design with newer builds and says what each changes: the newest
[nightly](install.md) and every candidate build in [`docs/candidates.toml`](candidates.toml)
made for this platform. They are downloaded from this project's GitHub releases, checked
against the SHA-256 published beside each, and kept in the cache folder (`~/.cache/dutchman/builds`,
`~/Library/Caches/dutchman/builds` or `%LOCALAPPDATA%\dutchman\builds`), so a second run
downloads nothing. No Rust toolchain is needed and nothing about the design is sent.
The summary lists, regressions first, whether each converts, how many features it rebuilds,
and each feature it rebuilds that this version doesn't, or the reverse. `--no-compare` skips
this; `--compare-time-limit` (default 30m) bounds each build's conversion.

Then it asks once: `Send this summary to the Dutchman team? [y/N]`. Yes sends `summary.md`,
and nothing else, through the anonymous report endpoint with the signature `investigate`,
and prints the receipt id. No leaves everything where it is. `--yes` and `--no-send` give the
answer in advance, for an AI the user has already answered. Without a terminal and without
either flag, nothing is sent; the result says to ask the user and run again with one of them.
That second run reuses the summary the first one made instead of converting again; `--fresh`
starts over. `--json` prints [`dutchman.investigate/1`](json.md#dutchmaninvestigate1).

## Project inputs

Files whose names start with `~$` are lock files. They are ignored in project planning
and excluded from job, failure, and skipped-file counts.

ZIP directory data and ZIP64 extensible records are limited to 16 MiB each before
the ZIP directory is allocated; entry budgets count every declared entry.

`dutchman convert project.zip` and `dutchman convert project-folder` convert a whole
project. The short forms `dutchman project.zip` and `dutchman project-folder` also work.
When `convert` receives a folder, it identifies it as a folder and suggests
`convert-all` with the same input and options. Use `--out-dir` in place of
`-o`, `--output`, or a positional output folder with `convert-all`.
The default output is a new folder beside the input, named `project (SolidCraft)`;
use `-o DIR` to choose another. `convert-all` also accepts ZIP inputs and its `--out-dir`
is optional, defaulting beside the first input. ZIP extraction uses a private temporary
folder, with a 10,000-entry and 4 GiB limit; traversal paths are refused, links are skipped,
and extracted files are cleaned up after the run.

The plan reads Inventor and SolidWorks assembly references to select assemblies no other
assembly in the project references. These convert with parts resolved inside the project,
followed by parts no assembly uses. Reference cycles remain visible for error reporting. A STEP export beside a same-name native file is used only if native
conversion fails (not when the native result kept feature history and lacks only some geometry). The batch report's `plan` describes its conversion list;
`native_failure` retains the native report when a STEP fallback was attempted.

Everything the desktop app does is also a command. `dutchman convert --help` lists every option.

## Fetch an Onshape document at a slower pace

`dutchman onshape fetch <document-url> --min-interval SECONDS` leaves at least that many seconds
(0 to 31536000, default 0) between one Onshape API call and the next, and between one fetch and the
next when several run in a row, so a batch stays under Onshape's rate limit. A 429 still waits for
`Retry-After`. A value outside 0 to 31536000, or not a number, is refused before any call.
See [Onshape](onshape.md#before-you-fetch).

## Output files

Omit the output to write beside the input, using its stem and the extension chosen by
`--to`: `.sc` (default), `.FCMacro`, or `.FCStd` for model output.
Targets before SolidCraft 0.25.1 get `.solidcraft` by default.
For `convert`, the output folder must already exist: Dutchman does not create it.
If it is missing, conversion fails with exit 1 and a message naming the folder.
Create the folder and try again.
`--to dxf` writes one `part-PageName.dxf` per TechDraw page; see
[TechDraw drawing output](freecad.md#techdraw-to-dxf). If a model default exists, Dutchman
writes the next free name (`part (2).sc`) and leaves it as it is. A default
that is the input itself is always refused. An existing file is replaced only when Dutchman made
it from the same input and nothing has changed since (the `dutchman.json` entry inside the
design); anything else is kept and the
new design is numbered, with a line saying why. `--replace` (`--force` means the same) replaces any
existing file without asking, sending it to the trash (or keeping it beside the new one as
`name.replaced-<time>.sc`); `DUTCHMAN_NO_TRASH=1` always keeps it beside. The old `--no-clobber` is
accepted and does nothing, and `--force` conflicts with it. The report names the file actually
written. When a file is kept, the note on stderr names it, says it was left untouched, and points to
`--force` to replace it or `-o PATH` to write elsewhere; the exit code is still `0`, because the design
was written. If a run is refused because the output exists, the exit code is `1`. Built-in commands win
over files with the same name; use `dutchman convert pilot` for a file named `pilot`.
Installed tools take precedence over bare files; otherwise an existing file or a recognized
CAD extension selects conversion.

## Options

| Option | What it does |
|---|---|
| `--preset fast`, `--preset standard`, `--preset full` | What to keep; Standard is the default. See [Choosing what to keep](presets.md). |
| `--no-link-record` | Do not write the [link record](#link-records) beside the design. |
| `--no-history`, `--import-only` | Leave feature history out; keep geometry and the preset's reference sketches. |
| `--no-sketches` | Leave reference sketches out; sketches needed by retained history stay. |
| `--no-joints` | Leave assembly joints out and retain the selected placements before joint solving. |
| `--part-positions MODE` | Part positions: `smart` (default), `last-shown`, or `first-placed`. |
| `--copper LAYERS` | Circuit boards: `outer` (default) reads the top and bottom copper; `all` also reads each inner copper layer, as its own overlay named like `Inner copper (In1.Cu)`. It passes `--copper all` to `dutchman-electronics read`; a module too old to know it is read for the outer layers, and the report says so. |
| `--stored-placements` | Alias of `--part-positions first-placed`: place parts where they were first placed, ignoring later moves. |
| `--stand-up`, `--keep-axes` | The up axis. By default (automatic) a design is stood up (+90° about +X, so +Y becomes SolidCraft's +Z) when its source states that it is Y-up, as a Fusion export's manifest does; a design that is Z-up, or whose up axis is unknown, keeps its axes. `--stand-up` always rotates; `--keep-axes` never rotates (`--no-stand-up` is the same option). The report's `up_axis` states what was found, where, and what was done. |
| `--no-memory-check` | Bypass the memory refusal, Standard's history budget, and automatic history-check skipping. |
| `--yes` | Never prompt to switch presets; refuse an over-budget conversion with exit 2. |
| `--solidcraft PATH` | The `solidcraft-cli` that checks a converted history. Default: `$SOLIDCRAFT_CLI`, else `solidcraft-cli` on `PATH` or beside `dutchman`, else the one inside an installed SolidCraft app (macOS `SolidCraft*.app`, newest first; Windows `Program Files\SolidCraft`, else the install folder recorded in the registry; on Linux, a Flatpak install of SolidCraft as the last resort). The same search runs in the desktop app; see [How Dutchman finds SolidCraft](desktop.md#how-dutchman-finds-solidcraft). When none is found, the report's `solidcraft.search` lists the places tried. |
| `--solidcraft-version x.y.z` | Target SolidCraft release, at least 0.18.2. Default: the found CLI's version capped at the default, even with `--no-verify`, else the default (currently 0.69). |
| `--no-verify` | Write the history without checking it in SolidCraft. Cannot be combined with `--solidcraft`. |
| `--write-replay` | For a `.sc` design, also write `<design>.replay.json` beside it (the design's name with `.replay.json` in place of `.sc`): the command script that rebuilds the history step by step. See [Replay a history by hand](troubleshooting.md#replay-a-history-by-hand). Works with `convert` and `convert-all`; a feature SolidCraft refused is kept as its last step, with a `note`; the JSON report names it as `replay_script`. |
| `--verify-timeout SECONDS` | How long each SolidCraft check may run before the history is written unverified. Default 120. |
| `--replace` | Replace any existing design at the output, without asking; the old file goes to the trash. Without it only a design Dutchman made from the same input, unchanged since, is replaced: a taken name gets the next free one (`part (2).sc`, `part (3).sc`), and the `.report.json`, `.failed.json`, and `.replay.json` beside it, the logs, and the anonymous report follow the same rule. The report states the path written. |
| `--no-clobber` | Does nothing: not replacing is the default. Kept so existing scripts work. |
| `--project DIR` | The project folder an assembly's part files are searched in when they are not at their stored paths. Default: the nearest folder above the assembly holding an `.ipj`, else two folders up. See [Finding the part files](inventor.md#finding-the-part-files). |
| `--search DIR` | Another folder to search for part files the project folder does not hold, such as a shared library. May be given more than once. |
| `-o PATH`, `--force` | Write to `PATH`; `--force` is the same as `--replace` (see [Output files](#output-files)). |
| `--to freecad`, `--to fcstd`, `--to dxf` | Write a FreeCAD macro or document, or TechDraw pages as DXF (see [FreeCAD](freecad.md)). |
| `--threads N` | Bound the assembly part workers; `1` is serial (see [Assembly workers](#assembly-workers)). |
| `--diagnostics`, `--diagnostics-default` | Write an anonymous diagnostic log while converting (see [Diagnostic logs](troubleshooting.md#diagnostic-logs-for-unfinished-runs)). |
| `--json` | One final JSON report on stdout, with progress JSON lines on stderr. |
| `--quiet`, `-q` | Hide conversion progress and the volunteer invitation. |
| `--verbose` | Print every loss, each note in full. Without it, a file with more than 12 losses is summarized by component (below), repeated notes of the same kind are grouped with a count, and long notes are cut to their first sentence. The JSON report always has them all in full. |
| `--part N`, `--with-children` | Convert only part N, as `dutchman diagnose` numbers it (with the parts inside it, for a sub-assembly). Part N alone returns exit code 0 even when other parts of the assembly are missing. See [Find what breaks in a large private file](diagnose.md). |
| `--log FILE` | Also write the whole text report, every loss in full, grouped by component, to `FILE`. |

History checks remain enabled by default. After reading, Dutchman estimates the extra
memory needed for a SolidCraft rebuild from resident memory, then rechecks free memory
before replay. If it cannot fit, the design is saved with its original shape visible and
retained history unverified. Text output and JSON report
`History check skipped: needs about N GB, M GB free`; JSON also includes
`history_check_skipped` with byte counts. The printed peak estimate includes checking
unless `--no-verify` is selected. A check that cannot fit does not by itself refuse conversion
or remove otherwise retainable history. `--no-memory-check` forces the requested check;
`--no-verify` still keeps checking off, including with that override.

## Find what breaks in a large file: diagnose

```sh
dutchman diagnose big.f3z --out findings [--time-limit 5m] [--memory-limit 16] [--json]
```

Time options (`--time-limit`, `--step-time-limit`, and `--compare-time-limit`) accept
positive seconds (`90`, `0.5`) or a number with `s`, `m`, or `h` (`30s`, `1.5m`,
`2h`). Units are case-insensitive. Surrounding spaces and spaces before the unit
are allowed; quote spaced CLI values, for example `--time-limit " 1.5 M "`.
Zero, negative values, nonfinite values, overflow, and unrecognized text are refused
with an accepted example. MCP `time_limit` accepts the same strings or positive
JSON numbers in seconds. Existing accepted values keep their meaning.

Reads the design once, converts each part on its own under a time and memory limit, and
writes `findings/diagnose/report.json` (schema [`dutchman.diagnose/1`](json.md#dutchmandiagnose1)),
`report.txt` and `local-key.json`. The first two name parts by number only and are safe to
share; the key is not. `dutchman convert big.f3z --part N` then converts one part alone, and
`dutchman repro big.f3z --out findings` goes straight to the first failing part. See
[Find what breaks in a large private file](diagnose.md).

```sh
dutchman diagnose --narrow big.f3z --out findings [--step-time-limit 2h]
dutchman diagnose --same-failure small.f3d --out findings
dutchman diagnose --make-report small.f3d --out findings
```

`--narrow` runs the rest by itself: it ranks the parts, isolates a failing part, alone and then
with its neighbors, bisects its history to the first failing feature, and records the failure's
signature, printing `step 3 of 5: narrowing part 17 (feature 41 of 80)` as it goes. Each step has
its own limits. Run it again with the same `--out` to resume after a stop.
`--same-failure` converts a small rebuilt file and compares its signature; it exits 0 only for
the same failure. `--make-report` writes one zip and a prefilled issue link for a file that
passed that check, and sends nothing. `--json` prints
[`dutchman.narrow/1`](json.md#dutchmannarrow1),
[`dutchman.same-failure/1`](json.md#dutchmansame-failure1) or
[`dutchman.made-report/1`](json.md#dutchmanmade-report1).

`dutchman convert big.f3z --part 17 --stop-at-feature 41` converts part 17 with its history cut
after feature 41 (0: no history), counting the features not suppressed, in timeline order. Its
stored shape stays whole, so SolidCraft output writes the kept features as a partial history
that stops at feature 41, and the last of them is never compared with the finished design's
shape.

## Look before you convert: inspect

`inspect` reads a file and says what converting it would carry across. It writes nothing and
does not run SolidCraft.

`design_sketch_constraints.f3d`, from the test fixtures folder ([crates/dutchman-core/tests/fixtures/](../crates/dutchman-core/tests/fixtures/)), is for inspecting only: its history is a
single sketch, with no solid or surface to convert.

```sh
dutchman inspect design_sketch_constraints.f3d
```

```text
Fusion archive (.f3d): 1 body, 1 face
would write: nothing; converting it fails: the model has no solids or surfaces SolidCraft can import
  mapped     sketch "Sketch 1"
dutchman: Degraded: f3d/feature.edge-reference-lost: 1 source parametric edge reference was marked EDGE_REFERENCE_LOST and has no independent complete selection proof.
dutchman: Degraded: f3d/sketch.relation-native: 2 sketch relations retain native operands because no unique neutral relation was resolved.
dutchman: Degraded: f3d/sketch.dimension-native: 1 sketch dimension retains native operands because no unique neutral dimension was resolved.
```

The first line counts the bodies and faces read. The second says whether the design would keep
its feature history or be written as geometry, and why, or, as here, that converting it would
fail and why. Then comes each feature of the history
with its status (`mapped`, `not_needed`, `left_out`, or `blocked`, with the reason for a
blocked one), and the loss report. `inspect --json` prints the same as a
`dutchman.inspect/1` report.

If the format is recognized but cannot be read yet, plain-text `inspect` says
“not supported yet,” names the format, and points to `dutchman formats` and
[the supported formats](formats.md). An unknown extension gets the same support
pointers. Both refusals exit with code `1`; a successful inspection exits with `0`.

## List what a file holds: contents

`contents` reads a file and lists its bodies, its feature timeline and its parameters, with
what Dutchman can map of each feature to SolidCraft. Like `inspect`, it writes nothing and
does not run SolidCraft.

```sh
dutchman contents design_sketch_constraints.f3d
```

The first line counts the bodies, features, and parameters and names the SolidCraft release
the verdicts are for (the newest Dutchman knows). Then come the bodies (kind and name, marked
hidden when the source hides them), each feature with its verdict, kind, and name (marked
suppressed when the source suppresses it), and each parameter with its value, unit,
expression and the feature it belongs to. The verdicts are:

| Verdict | Means |
|---|---|
| `mapped` | It becomes SolidCraft features as it is. |
| `needs SolidCraft check` | It maps, but converting keeps it only when SolidCraft confirms it; the reason says what is checked. |
| `not needed` | SolidCraft needs no feature for it, such as a default plane. |
| `left out` | It is suppressed in the source, or changes no geometry there. |
| `not supported yet` | Dutchman can't map it yet; the reason says why. |
| `after blocker` | An earlier feature stops the history, so this one is kept in the imported final shape. |

For an assembly, each line is marked with its part file (or, for a part held in the
assembly's own file, its component name), and a part repeated in the assembly is listed once. `contents --json` prints the same as a
[`dutchman.contents/1`](json.md#dutchmancontents1) report.

## Progress during conversion

`convert`, `convert-all`, `inspect`, and `watch` show the current stage, designs read, and
elapsed time, including the running part or stage and its own elapsed time, on stderr.
Durations use seconds below a minute, minutes and seconds below an hour, and hours and
minutes thereafter, omitting zero units: `45 s`, `1 min 1 s`, `2 min`, `1 h 5 min`, or `1 h`.
The desktop app shows the same. A terminal gets one updating line.
When stderr is redirected or piped, text mode prints no
progress, so logs and scripts see only errors and warnings; `--verbose` asks for a line at
each stage or design completion and a running-step update every five seconds there. `--quiet`
suppresses progress everywhere. With `--json` (after the command, or before it as in `dutchman --json convert …`), stderr contains `dutchman.progress/1` JSON lines; stdout
stays one final report (or the existing watch-event stream for `watch`). Elapsed time starts
with each file, including a separate assembly's part files.

The desktop app shows these updates on each converting file's card. When the design total
is known it shows a determinate bar for designs read; otherwise it keeps a spinner alongside
the stage and elapsed time. The bar measures reading designs, not the remaining conversion time.
Stage ids are `input` (opening the input and finding part files), `decode` (reading geometry and history), `project`
(checking the decoded model), `map` (building and checking the output design), and `write`
(saving the output). A model-check fallback can return to `decode` to read geometry alone.
The fallback keeps geometry and assembly structure and drops history, sketches, parameters, and what named them.
A heartbeat confirms the worker is running; it does not measure decoder activity.

A running step reads **Checking Bracket in SolidCraft: 12 s (--no-verify skips this step)**. Once it takes longer than its usual
time it reads **Still checking Bracket in SolidCraft: 1 min 1 s (--no-verify skips this step)**. This is elapsed time,
not an estimate of time left. With parallel workers the oldest current step is shown;
a check takes the place of preparation on its worker until it ends. Completed-read counts
can stay unchanged while parts are prepared or checked.

While a design's history is built, the line also names the feature it is on:
**Building history for Bracket: 3 s; Feature 29 of 37 · Extrude 1**. The count is the
feature's place in the source timeline, suppressed features included. When SolidCraft checks
a feature by measuring it against the original, the line adds **(checking by measurement,
which takes longer)**, and the desktop card says so under the feature. The whole-design check
after the history is built runs once for the design, so it shows its check, not a feature.

Available split reading, conversion, and checking estimates supply usual times for whole
stages, including a named whole-design read or preparation. A whole-file estimate is not
assigned to each assembly part or selected-part conversion. Without a matching estimate,
usual-time thresholds are 10 s for opening, checking the decoded model, and writing;
30 s for reading a design or preparing a part; and 60 s for a target-application check.
SolidCraft progress reads **Checking Bracket in SolidCraft: 12 s (--no-verify skips this step)**.
Later notices use **Still checking** and show elapsed time once, followed by a sentence
with the designs read when batch counts exist. The skip hint disappears after a timeout.
These per-step thresholds apply when the existing whole-file estimates cannot describe an
individual part or subprocess. They are notices, not deadlines.

SolidCraft's `--verify-timeout` defaults to 120 s per subprocess evaluation. Comparing a
history with the original can run two evaluations, each with its own clock. The line
distinguishes **Checking Bracket (original geometry)** and **Checking Bracket (rebuilt
history)**, so a fresh clock identifies the next evaluation. Blend proofs, retained
history and converted geometry also identify their check. Blend proofs
share that budget across their two runs; retained-prefix checking shares it across repair
attempts. Past a limit the line names the consequence, for example:
**Bracket: SolidCraft's check passed its 2 min limit and stopped; the history is kept,
unverified and hidden, beside the imported geometry.** Writers configured to hide unverified history keep it hidden beside the
visible import. A pattern that needs replay proof falls back to imported geometry, with
any retained history kept separately. A timed-out blend proof
leaves the unproven feature out of the editable history. A timed-out prefix check keeps
retained history unverified beside the visible import. A geometry check that times
out keeps the converted geometry unchecked. The final report records the actual outcome.

The limit line always ends in a full stop. The name and limit (2 min for SolidCraft,
5 min for FreeCAD by default) are followed by the applicable outcome:

| Check | Outcome text |
|---|---|
| History | the check stopped, and the history is kept unverified. |
| Hidden history | the check stopped, and the history is kept unverified and hidden beside the imported geometry. |
| Pattern proof | the check stopped, and the imported geometry is kept with any retained history. |
| Retained prefix | the check stopped, and the retained history is kept unverified while the imported geometry stays visible. |
| Blend proof | the check stopped, and the unproven feature was left out of the editable history while the imported geometry is kept. |
| Converted geometry | the check stopped, and the converted geometry is kept unchecked. |
| FreeCAD macro (5 min) | the check stopped, and the macro is kept unverified. |
| FreeCAD document (5 min) | conversion stopped, and no output document was written. |


FreeCAD's `--freecad-timeout` defaults to 300 s for its headless run. A native document
conversion stops without writing an output document; a macro-only check keeps the macro
unverified. Reading one design has a limit of its own whenever the conversion runs in a
separate worker process: `convert-all`, `convert` of a folder or `.zip`, `watch`, the web server, the MCP
server, the desktop, and `doctor`. A plain `convert` of one file runs in the `dutchman` process
itself and has no such limit; stop it with Ctrl+C. In those workers, a design that makes no progress for
20 minutes (no step finishing, no other design starting, memory not moving), or that runs 60
minutes in all (in a Fusion archive, counted from when that design starts, so a long read of
the whole archive before its first design is not cut short), counts as stuck and is stopped. `DUTCHMAN_DESIGN_TIME_LIMIT` sets the 20 in
minutes (the 60 follows at three times it; `0` turns the limit off). In a Fusion `.f3z` archive the stuck design is left
out and the archive converted again without it, so the other designs still convert; the report
names the design that was left out (at most three per archive). A stuck single-design file
fails with a message naming it. Mapping and writing have no independent wall-clock limit.
`convert-all --timeout` is a separate whole-file limit (1800 s by default): it stops that
file's worker and reports failure. The desktop has no practical whole-file timeout, also for
**Update from source** in the Send to App window, but the per-design limit above applies there too. **Stop** starts no further files and promptly terminates the isolated converter and its children. Closing the app ends its workers through their parent-exit
guard. The shared CLI supervisor separately allows a 30 s grace period when a shutdown
flag is supplied; the desktop does not supply that flag. CLI version queries stop after 3 s; a CLI that gives no version can still be used for
checks. Memory guards remain independent of these time limits.

Fusion `.f3z` archives are decoded in one call. Member decode attempts can repeat, so
progress does not infer unique design counts or a percentage from them. Optional
[diagnostic logs](troubleshooting.md#diagnostic-logs-for-unfinished-runs) record these attempts. Separate assembly part files report completions as they are read,
with an unknown total while parts are discovered. These updates do not change the final report.

## Scripts and PDM systems

A PDM or a script runs one file at a time:

```
dutchman convert in.ipt out.sc --json --quiet
```

The `convert` and `convert-all` commands check the output folder before converting. A
read-only folder or volume fails with exit code `1`; the message names the folder and asks
you to choose a writable folder or enable write access. For a new folder, the check uses
its nearest existing parent. Write access can still change after this check.

- **Exit code:** `0` when the design was written; `3` when it was written but linked parts
  are missing, parts couldn't be placed, or geometry is missing (the report says which);
  `1` when it was not written (missing or
  unreadable file, a format Dutchman cannot read, a decode refusal). Check the exit code first.
- **stdout:** exactly one JSON line, schema `dutchman.convert/1` (see
  [the JSON report](json.md)). With `--quiet`, stderr has no progress lines; without it,
  stderr carries `dutchman.progress/1` lines, which a script can ignore.
- **What came across:** `ok` is `true` when the design was written without unplaced parts,
  parts without separate files, or missing geometry, including a design written as geometry
  only. Missing linked parts alone keep `ok: true`, but return exit code `3`;
  read `missing_linked_components` and `completeness.left_out` for the omissions.
  To tell an editable part from a geometry-only import, read
  `mode` (`history`, `partial_history` or `import`) and `history.rebuilt` out of
  `history.needing`; each `history.features[]` row names a feature that did not come across
  and gives its `reason`.
- **Target:** add `--solidcraft-version x.y.z` to pin the SolidCraft release the design is
  written for, so output does not change with the SolidCraft found on the machine.

## Convert a whole folder: convert-all

Batch output names are compared without case on every platform. If two inputs would
write `A.sc` and `a.sc` in the same output folder, the second gets `a-2.sc`;
the report explains the numbered name. Inputs in different output subfolders stay separate.

`convert-all` converts every file named, and every file Dutchman knows inside the folders
named (with their subfolders; symbolic links are not followed). The designs go to
`--out-dir` when supplied, otherwise a new folder beside the first input, keeping the folder layout. A file that fails does not stop the others.

When explicitly named files share an output name, the first keeps that name and
later inputs get `-2`, `-3`, and so on before the extension. For example,
`first/part.f3d second/part.f3d` produces `part.sc` and `part-2.sc` in the output
folder. This also applies to `a.step` and `a.STEP`, and with `--replace`.
Each JSON `results` entry maps `input.path` to the actual `output.path`.
Existing files can require an additional free-name suffix.

```sh
dutchman convert-all --jobs 2 --out-dir converted project
```

```text
Fusion .f3d: reads geometry
converted  project/generated_unit_cube.f3d -> converted/generated_unit_cube.sc (geometry without history)
           Degraded: f3d/material.not-transferred: Materials and appearances were not carried over.
           Info: step/attribute.source-record-not-written: 7 source attribute records were not written to STEP
           Info: step/native.source-record-omitted: 45 source-native records were not represented in STEP
           Info: history: flattened: the design carries no feature history
Fusion .f3d: reads geometry
failed     project/sub/container_metadata_only.f3d: cannot read this design: no geometry could be read from this Fusion archive (.f3d) file
Inventor .ipt: reads geometry
converted  project/sub/synthetic_cube.ipt -> converted/sub/synthetic_cube.sc (geometry without history)
           Degraded: inventor/rse.segment-pair-untyped: Retained 1 structurally paired RSe segment without record semantics.
           Info: step/attribute.source-record-not-written: 7 source attribute records were not written to STEP
           Info: step/native.source-record-omitted: 67 source-native records were not represented in STEP
           Info: history: flattened: the design carries no feature history
2 converted, 1 failed, 1 skipped (not in a format Dutchman knows)
Want to help Dutchman read Fusion, Inventor better? If you have Fusion, Inventor, you can make a few small test files from short recipes: https://dutchmancad.xyz/fixtures/ or type /volunteer in our Discord (https://discord.gg/yTcseBEdeu).
```

Each converted file's loss report is listed beneath it, summarized by component when it has
more than 12 losses. The whole report, every loss in full, is written to `dutchman.log` in the
output folder (`--log FILE` puts it elsewhere). This log, ordinary JSON, and the journal hold
file names and paths; keep them private. For an issue, request `--report-anon FILE`, review
it, and share that report as [Troubleshooting](troubleshooting.md) shows. Files in the folders that are not in
a format Dutchman knows (`notes.txt`, say) are skipped and counted at the end. The exit code is 0
when no conversions failed, including when there is nothing to convert, and 1 when
one or more conversions failed. Skipped files do not count as failures. A memory-budget
refusal uses exit code 2. An empty folder or a folder containing only unsupported files
says "No designs were found," with a pointer to `dutchman formats` for supported
extensions. If a converter crashes or is killed before writing a complete report,
that file is recorded as failed and the batch continues. For an unexplained crash
or kill, the message suggests `--max-memory` or reporting the failure.
`--jobs N` sets how many files
convert at once (default: the machine's cores, at most 8). With more than one file at a
time the batch schedules middle-out: the largest files (assemblies and multi-document
archives first) start first, and a file starts only when its predicted peak memory fits the
memory free now, less a margin of a quarter of it (at least 1 GiB), so small files fill the
gaps around big ones. A file larger than all free memory still runs, alone. The report, the
journal and the printed lines stay in input order, and `--jobs 1` converts in input order.
It takes the same options as
`convert`, and `--json` prints one `dutchman.convert-all/1` report holding a
`dutchman.convert/1` report per file. One run converts at most 10,000 files and searches
folders at most 32 levels deep.

A written design with missing linked parts has an `incomplete` line naming the missing
parts and their count. The summary counts it as incomplete, separately from converted
and failed files, including members of archives and project ZIPs. For example, two complete
designs and one assembly missing a linked part give `2 converted, 1 incomplete, 0 failed`.
The command exits with code `3` when any file is incomplete and none failed. A failed
file keeps the usual failure exit code. Per-file JSON values stay unchanged.

Files beyond the 10,000-file cap receive failure reports. Split larger batches into
separate folders of at most 10,000 files and run each folder separately.

Folder paths are relative to each input folder: `in/ProjectA/part.f3d` writes
`out/ProjectA/part.sc`. Linked design companions are written beside that design.
Same-named files in different subfolders keep their own paths. Output names that
would collide, including names differing only in case, receive a numeric suffix.
A rerun into the same output folder never replaces a design that is there: each new design gets
the next free name (`part (2).sc`), unless `--replace` is set. A run stopped and carried on with
`--journal` still skips the files it already converted. Identical linked companions are reused;
edited companions are kept and the conversion reports the conflict.

Large batches:

- **Each file in its own process.** A file that takes longer than `--timeout SECONDS` (default
  1800) or holds more than `--max-memory MB` (default `0`, no limit) is stopped and
  reported as failed. Any file also stops if the computer really runs low on memory, and the rest carry on. A file that crashes the converter fails alone.
- **Carry on where you stopped.** `--journal FILE` records each file's result as it finishes. Its folder is made if it does not exist yet, as are those of `--report-anon` and `--report-key` (for `convert` too).
  Run the same command again and the files already recorded, unchanged since, are not
  converted again; their results come from the journal. A file counts as changed when its
  size or its modification time differs from what the journal recorded; it is converted again
  and its new result is recorded. Assemblies record the linked files they used and the
  filenames they could not find. A changed or removed linked file, a missing part appearing
  in the search folders, or changed search options converts only the affected assemblies again. Unrelated files
  do not affect reuse. If we cannot check a dependency, we convert the assembly again.
  An unchanged incomplete result is reused and still counts as incomplete, with exit `3`
  if no file failed. Unchanged project ZIP members are reused too.
  Files another version of Dutchman recorded, or an older journal format, are converted again.
- **Every positional argument is an input.** `convert-all` takes files and folders only; the
  output folder is `--out-dir DIR`. A missing argument that looks like an output path (no
  extension, or an output extension such as `.sc`) draws a warning on stderr before
  anything is converted, and is still reported as a missing input.
- **A report you can share.** `--report-anon FILE` (also accepted by `convert`, for one file,
  with `--report-salt` and `--report-key`) also writes an anonymous report: counts by
  format, every loss and failure by cause and stage, and timings, with no file names, paths or
  geometry. See [Testing Dutchman on your library](testing-your-library.md) and
  [the report's fields](report-anon.md).

Everything runs on your machine: Dutchman makes no network connections. The command line
never sends usage statistics; see [Privacy](privacy.md).

FreeCAD assemblies can link Bodies and Parts in sibling `.FCStd` documents. Dutchman
tries the assembly's folder first, then the same project and `--search` folders used for
Inventor below. Missing linked files become named losses while the available parts convert.
Link arrays place each element once; grounded parts stay fixed. See [FreeCAD](freecad.md).

For an Inventor assembly (`.iam`), Dutchman finds its part files as Inventor does: at the
paths it stores, else anywhere under the project folder, the nearest folder above it holding a
`.ipj`. Give another with `--project DIR`; `convert-all` searches each folder it is given. See
[Finding the part files](inventor.md#finding-the-part-files).

When whatever reads Dutchman's output stops early (`dutchman … | head`), Dutchman ends quietly
with status 141, as other command-line tools do, instead of printing a panic.

## Link records

Every conversion that writes a design also writes `<output stem>.link.json` beside it
(`part.sc` gets `part.link.json`). The record says which source file the design came from and
which bytes of it, so a later run can tell that the source changed, and so SolidCraft can find
the source again. [`dutchman sync`](keep-up-to-date.md) reads it to re-convert changed sources
in place.

```json
{
  "schema": "dutchman.link/1",
  "source": {"path": "../in/part.f3d", "sha256": "...", "size": 41210,
             "modified": "2026-11-22T09:15:00Z", "read_at": "2026-11-22T09:15:03Z"},
  "output": {"file": "part.sc", "sha256": "..."},
  "dutchman": {"version": "0.2.10", "commit": "..."},
  "cadmpeg": {"version": "0.3.1+f1338aa"},
  "options": {"to": "solidcraft", "preset": "standard", "history": true, "sketches": true,
              "joints": true, "part_positions": "smart", "stand_up": null,
              "solidcraft_version": "0.44.1", "part": null, "project": null, "search": []},
  "converted_at": "2026-11-22T09:15:07Z"
}
```

- `source.path` is relative to the output's folder (with `/` separators) when the two share
  a folder above the root, otherwise absolute. `sha256` and `size` describe the source as it was
  when the conversion began, so a file saved during the conversion shows as changed afterwards.
- `options` holds what changes the result, and the `project` and `search` folders an
  assembly's part files are looked for in (named like the source), so a later run converts the
  same way. `dutchman.commit` is present in builds that know the commit they were made from.
  `source.read_at` is when the source was read: a size and time are only trusted as "not
  changed" when they are older than that by a margin.
- The record is written whole or not at all. A failed conversion, a refused overwrite, and a
  conversion that wrote no file leave an existing record as it was. `dutchman watch` writes
  it with each published design and owns it like the design.
- Converting the same source with the same options again rewrites the same record, apart from
  `converted_at`. Component, body, and feature names and ids in the design are the same too.
- The record holds the source's path. Share a design without its `.link.json` if that path
  should stay private. Pass `--no-link-record` (MCP: `link_record: false`) to write none. The
  desktop app always writes one, since keeping designs up to date relies on it; the hosted web
  converter writes none.

## Keep designs up to date: sync

```sh
dutchman sync FOLDER [--json] [--no-verify] [--timeout SECONDS]
dutchman sync FOLDER --watch [--interval SECONDS] [--settle SECONDS]
```

Finds every link record under `FOLDER`, compares its source's SHA-256 with the record, and
converts again only the sources that changed, with the options the record holds. See
[Keep a converted design up to date](keep-up-to-date.md).

## Watch a folder

```sh
dutchman watch /mnt/inbox --out-dir /mnt/converted
# One scan for cron (files modified within the last 10 seconds wait for the next run):
dutchman watch /mnt/inbox --out-dir /mnt/converted --once
```

The watcher polls recursively every `--interval` seconds (default 5), keeping relative
folders in the output. It ignores hidden files and folders, `~$*`, `*.part`, `*.tmp`,
`*.crdownload`, unknown formats, and symbolic links. Like `convert-all`, it selects the
newest numbered `.prt.N` save and derives its output from the base part name. Same-stem
inputs in one scan receive numbered output names as in `convert-all`.

A file is ready after its size and modification time stay unchanged for `--settle`
seconds (default 10), counted from when the watcher first sees it: a copy can keep its
source's old modification time (Finder, `cp -p`, `rsync -t`), so that time alone does not
mean the copy has finished. With `--once`, which looks only once, a file is ready when its
modification time is at least `--settle` seconds old; future timestamps always wait. Use
`--settle 0` for files already uploaded.
Files renamed into the inbox and saves that replace an input by renaming a temporary file
are picked up on later scans. Each new content hash at an input path converts once;
renaming identical bytes over the same input does not convert them again.
The inbox is only read: mount it read-only in a container if desired. Choose a separate
output folder, with neither folder inside the other and no symbolic links in output subfolders.

Each conversion runs in the existing isolated batch worker. `--jobs` defaults to the
machine's cores, at most 8. `--timeout` defaults to 1800 seconds per file, and
`--max-memory` to 0, no limit. A file also stops if the computer really runs low on memory. The same conversion options as
`convert-all` apply, including `--to`, `--import-only`, `--no-verify`, `--solidcraft`, `--solidcraft-version`,
`--project` and `--search`.

For `parts/cube.f3d`, the default results are `parts/cube.sc` and
`parts/cube.report.json` under the output folder. Failures write `parts/cube.failed.json`
there, with the ordinary `dutchman.convert/1` error report. A failed update keeps the
previous design. Successful updates replace the design and report; obsolete report sidecars
are removed only when they still contain the watcher's bytes. Unrelated or externally
edited outputs and sidecars are skipped, as are destinations assigned to another input. A changed upload refreshes the watcher's own earlier output; an output it did not write is skipped and reported, never replaced and never numbered.

The output folder's `.dutchman-watch.json` records SHA-256 input hashes and outcomes,
plus hashes proving which outputs the watcher owns. It is saved by temporary file and
atomic rename after each result. Recorded content is never retried, including failures
and skips, across restarts and option changes. Keep this state with the outputs; choose a
fresh output folder to retry unchanged files. Run one watcher per output folder.

Each result prints one line with `converted`, `failed`, or `skipped`, a relative input path
and duration. `--json` prints one `dutchman.watch-event/1` object per line instead (see
[JSON reports](json.md)). Hash skips and ignored or unsettled files print nothing.
`--once` scans once, drains all ready work, then exits 0 if no attempted conversions failed,
or 1 otherwise. A previous failure remembered in state does not fail a new run. Ctrl-C or
SIGTERM stops scanning and starting queued work, gives running conversions up to 30 seconds
to finish (their per-file limits still apply), saves state, and exits 0 (with `--once`, 1 if a file failed). Conversions interrupted
by the shutdown grace limit are retried on restart. Inputs changed during
a conversion are skipped without recording that hash, then settled again on a later scan.

## Assembly workers

`convert`, `convert-all`, and `watch` accept `--threads N` for assembly part work.
`0` (the default) uses at most two workers; `1` runs the serial path. A positive number
requests a larger limit, clamped to the available CPU cores (one if core availability
cannot be determined), even for very large values. Non-numbers, negative values, and
integers larger than the platform’s unsigned pointer-sized integer are refused.
The actual count is further limited by the number of leaf parts and
free memory, using CADIR entity counts as well as body counts to estimate each part's
temporary peak, with a floor for mapping and a SolidCraft check process. Preparation
falls back to serial work when its retained results would use more than half of free memory.
Small imported parts use serial SolidCraft preparation to avoid worker overhead. Workers share only the memory that stays free
after a quarter of it (at least 1 GiB) is kept back for the rest of the conversion. The core precomputes component slices and
reuses an identical empty model for assembly holders, then builds the tree in its
original order. SolidCraft STEP restatement, history mapping, blend proving, and per-part
replay checks prepare independently. Parts then enter the design in source order, keeping
IDs, names, blobs, losses, and history records identical. Failed worker preparations are
retried serially at their original positions.

```sh
dutchman convert assembly.f3z assembly.sc --threads 4
dutchman convert-all project/ --out-dir converted/ --threads 1
```

`--jobs` limits simultaneous files in a batch; `--threads` limits part workers within
each file. Account for both when tuning memory use. Native decoding remains serial.
Other writers use the shared slicing stage only. The JSON report's `threads` field records the
requested limit and the number of workers used. `--no-memory-check` does not disable
the part-worker cap.

## SolidCraft versions

Dutchman is made for the current SolidCraft (any release from the last two weeks);
older versions get simplified features, or pass `--solidcraft-version x.y.z` on
`convert`, `convert-all`, or `watch` (at least 0.18.2).
The target defaults to the found CLI's version, even with `--no-verify`, else the
default minor (currently 0.69). The current window is 0.64–0.74.
Constant-radius FreeCAD helices keep editable sketch-profile coils only for targets
0.25 patch 1 or newer; older targets preserve the original geometry and report the version needed.
Onshape fillets and chamfers blend exactly the edges Onshape blended (its tangent chain resolved
from the bundle) only for targets 0.40 or newer; older targets keep the imported final shape
from that feature on and report the version needed.
SolidCraft names and status comparisons use minors; patch-sensitive writer gates use full
versions internally. CI tests the
latest published patch of the newest minor and keeps the 0.18.2 opens-in check pinned.
Designs open in their target release and newer releases.


Before starting new writer work, run `scripts/solidcraft-window.sh --print` to see the newest
stable release, the oldest release published in the last 14 days (always including newest),
and the separate 0.18.2 opens-in floor. It uses the dated GitHub release list already used by
the window tooling; `--releases saved-releases.json` reads a saved copy offline. Keep the floor,
its CI job, and existing writer checks. New features target only this window: never back-port
one or introduce a gate for an older release. Older targets flatten the new feature with a
named reason and still open. CI's `scripts/check-version-gates.py` checks version expressions
and capability uses against the pull-request base; `scripts/version-gates-allowed.txt` records
historical expressions and may only shrink. Release metadata failures fail the check rather
than falling back to the writer's older pinned `WINDOW_OLDEST` value.


SolidCraft conversion reports include the selected target and the discovered CLI version,
even with verification off. Text output includes `Target SolidCraft 0.53 (found 0.53.2)`,
or `(none found)` when no version can be read. `--solidcraft-version` overrides the target;
otherwise the found supported version is used, capped at the default (0.69), falling
back to 0.69. Successful conversions print the same installed-version notice beside the
target line, with the SolidCraft download URL for too-old releases. The CLI never checks
for Dutchman updates over the network. Failed or refused files print neither line.
No installed release means no notice. Other output
formats omit this line and the JSON `solidcraft` object.

CLI version discovery runs at most once per resolved CLI path in each Dutchman process,
including when the CLI gives no answer. The version command has a three-second limit.
Successful versions are also cached across runs in `solidcraft-versions.json` under
`$XDG_CACHE_HOME/dutchman` (or `~/.cache/dutchman`) on Linux,
`~/Library/Caches/Dutchman` on macOS, and `%LOCALAPPDATA%\Dutchman` on Windows.
The disk entry must match the CLI's resolved path, file size, and modification time;
changing the executable causes a fresh probe in the next process. Unreadable or damaged
caches are ignored, and timeouts are remembered only for the current process.
With an explicit target (`--solidcraft-version` or the desktop target selector) and
verification off, Dutchman does not run the version command. Reports reuse a matching
cached version, or leave `solidcraft.found` null when it has not been checked.

## Other Dutchman CAD tools

Install `dutchman-pilot` or `dutchman-fixtures` next to `dutchman` or on `PATH`; the copy
next to `dutchman` wins. `dutchman --help` (or `dutchman` alone) lists installed tools with
their versions. An installed Pilot receives its arguments unchanged, taking precedence over
the built-in Pilot. Without it, builds with the default `pilot` feature use the built-in
Pilot; other missing tools print their installation link and exit 1.

`dutchman printers` and `dutchman print FILE --printer ID` run [Dutchman Print](https://github.com/dutchman-cad/print),
`dutchman-print`, when it is installed.

Pilot-only installations can ship the small `dutchman-launcher` binary renamed to `dutchman`.
It runs installed tools and identifies itself as `dutchman launcher <version>` with
`--version`. Get [Dutchman Convert](https://github.com/dutchman-cad/dutchman) for `convert`,
`convert-all`, `watch`, `inspect`, `contents`, and `formats`.

## Assembly placements

`--part-positions smart|last-shown|first-placed` selects **Part positions** for `convert`,
`convert-all`, and `watch`:

- `smart` (default): use current poses only when touching joints close, geometry stays inside
  first-placement assembly bounds grown by 10%, and repeated inserted designs move together.
- `last-shown`: use current poses where available, including later moves, then first placements.
- `first-placed`: place parts where they were first placed, ignoring later moves.

Decoder-bound saved-scene displayed poses take precedence in Smart and last-shown,
without the current-pose guards. Ambiguous and unbound rows are skipped. If the decoder
omits the arena or an occurrence has no bound display pose, last-shown relies on current
poses, which may be stale. Smart keeps first
placements when a check cannot be established. Joints work from the selected placements.
`--stored-placements` is an alias of `--part-positions first-placed` and restores the old
placement choice. JSON reports record `choices.part_positions` and per-rule `part_positions`
counts; an Info note summarizes them.

## Batch report

Use `dutchman convert-all designs --out-dir converted --batch-report` to write
`dutchman-batch-report.md` and `dutchman-batch-report.csv` after the run. This
option is off by default. For results saved earlier by the desktop app or watch
mode, run `dutchman batch-report converted`; it reads per-file `.report.json`
and `.failed.json` files recursively without converting again.

Both summaries list each relative input path, output path, outcome (Full
history, Partial N of M, Geometry only, or Failed), and first reason. Counts
exclude features that need no rebuilding when the saved report provides those
counts. The output folder's most recent report for each input wins. The desktop
app offers the same export through **Batch report** under **2. Choose where to save them**.
Summaries contain names, paths, and reasons; keep them local unless you choose
to share them. See [the report contract](json.md#whole-folder-summaries).

On macOS, the replaced file goes to the Trash without asking for Finder access.
If moving it to the Trash fails, or `DUTCHMAN_NO_TRASH` is set, it stays beside
the new file as `name.replaced-<time>.sc`.

## Dutchman's own folders

Dutchman keeps settings, caches, logs, and installed modules in your user folders (for example
`~/.config/dutchman` and `~/.cache/dutchman` on Linux). Set `DUTCHMAN_USER_DIR` to an absolute
folder to keep all of them under that folder instead, as `config`, `cache`, `diagnostics`,
`modules` and `home` subfolders. Scripts and tests use it so a run never reads or changes the
machine's own Dutchman settings. Folders that belong to other programs, such as Fusion's add-ins,
are not moved.

A release value such as `--solidcraft 0.52` is a shortcut for `--solidcraft-version 0.52`; a path still selects the CLI executable.

## Calling Dutchman from another application

Run `dutchman convert <file> -o <temporary-output>.sc --json` and read the
single final JSON report on stdout; progress and diagnostics use stderr.
Use a unique output path: occupied paths are numbered unless replacement is
explicitly requested. Read the actual output path from the report.

| Exit | Meaning |
|---|---|
| 0 | Successful conversion. Ordinary loss notes can still be present; inspect `losses`. |
| 1 | Conversion failed. Read the JSON error. |
| 2 | Usage error or memory-budget refusal. |
| 3 | Partial conversion: an output was produced, but linked parts are missing, parts are unplaced, or geometry is missing. Missing linked parts alone keep the existing JSON values, including `ok: true`; read `missing_linked_components` and `completeness.left_out`. Unplaced parts and missing geometry set `verification.status` to `partial`. The message says which. |
| 101 | An unexpected internal panic stopped the command. Report the diagnostic to Dutchman. |
| 130 | Handled cancellation. |
| 141 | The program reading stdout closed the pipe early. |

`dutchman --version` prints the build version. `dutchman --version --verbose` prints that
line, then `commit` and the source commit the program was built from, or `commit unknown`.
Release and nightly builds record it; for your own build, set `DUTCHMAN_COMMIT` to
the commit (7 to 40 lowercase hex characters) when you run `cargo build`. `dutchman version --json`
returns `version` and `commit` strings (`unknown` when no commit was embedded),
`report_schemas` (an array of supported schema identifiers), and `formats`
(the format descriptors used by `formats --json`, including support status).
A recognized format may have reading or conversion gaps; consult its status.

Outputs are written to temporary files in the destination directory, synced,
and published atomically only when complete. SIGINT/SIGTERM on Unix and
Ctrl-C/Ctrl-Break on Windows remove pending temporary outputs on handled exit.
A forced kill, including Windows TerminateProcess, may leave a hidden
`.dutchman-*.tmp` file, but never a half-written destination. A cancellation
racing publication may leave a complete output. Companion outputs and reports
are published individually, so cancellation is not a multi-file rollback.

## Command inventory

This list covers the built-in commands. Pilot has its own versioned command
reference; run `dutchman pilot --help` for its options. Installed external tools
are described above. Run `dutchman help COMMAND` or add `--help` for usage.

| Command | Purpose |
|---|---|
| `dutchman version` | Print build identity, report schemas, and input formats. |
| `dutchman from-solidcraft` | Open a received design in the desktop app. |
| `dutchman batch-report` | Summarize saved reports as Markdown and CSV. |
| `dutchman preflight` | Scan and plan an input within budgets without writing a design. |
| `dutchman onshape` | Manage an Onshape connection and fetch snapshots. |
| `dutchman onshape login` | Save and test your Onshape API keys. |
| `dutchman onshape logout` | Forget saved Onshape API keys. |
| `dutchman onshape status` | Show the connection status without revealing keys. |
| `dutchman onshape fetch` | Save a private offline document snapshot. |
| `dutchman report` | Review a local problem report and optionally send its anonymous summary. |
| `dutchman doctor` | Check a folder or project ZIP locally and resume completed checks. |
| `dutchman investigate` | Investigate a conversion and prepare a shareable summary. |
| `dutchman repro` | Prepare a private reproduction kit. |
| `dutchman diagnose` | Rank parts and isolate a conversion failure. |
| `dutchman watch` | Convert settled files from an inbox. |
| `dutchman sync` | Refresh converted designs whose sources changed. |
| `dutchman addin` | Install the export add-ins that run inside Fusion and Inventor. |
| `dutchman addin status` | Show whether each export add-in is installed. |
| `dutchman addin install` | Download, check, and install an export add-in's newest release. |
| `dutchman pilot` | Run Pilot; see its own help for options. |
| `dutchman convert` | Convert one design or project. |
| `dutchman convert-all` | Convert several files or projects. |
| `dutchman formats` | List supported native formats. |
| `dutchman layers` | List board source layers and drawing roles. |
| `dutchman contents` | List bodies, features, and parameters without converting. |
| `dutchman inspect` | Preview what conversion would carry across. |
| `dutchman help` | Show help for a command. |

## Additional command options

These options supplement the examples above. Options belong to the commands
shown by their help; shared conversion options also apply to `doctor` and
`investigate`. Global options can appear before or after a command.

| Option | Meaning |
|---|---|
| `--activity-log` | Append timestamped process, file, and network activity to the specified file. Recording is off unless requested. |
| `--assembly-step` | Also capture an assembly STEP (2 to 22 more API calls, depending on how long Onshape takes). |
| `--bearer-token-file` | Read an OAuth bearer token from a private file (or set DUTCHMAN_ONSHAPE_BEARER_TOKEN). |
| `--board` | Select a named circuit board from the file. |
| `--board-bodies` | Circuit board part bodies: file (default), standard packages, or none (needs module support). |
| `--board-mask` | Solder mask shape: conformal or flat. |
| `--board-variant` | Convert a named circuit board variant. |
| `--byte-limit` | `preflight`: the most bytes it reads from the source, and per decode (default 64 MiB). |
| `--feature-limit` | `preflight`: the most features it counts before it stops (default 10,000). For `preflight`, `--time-limit` is a number of milliseconds (default 750). |
| `--folder` | Folder holding prepared.json, or a fresh folder for a summary-only report. |
| `--host` | Company Onshape host or HTTPS address (Enterprise only). |
| `--layer` | Map a board source layer to a drawing role (repeatable SOURCE=ROLE). |
| `--markdown` | Print the listing as a Markdown table, as the README and docs/formats.md show it. |
| `--max-calls` | Maximum HTTP attempts, including metadata, polling, retries, and downloads. Without it the limit grows with the document's elements and parts, up to a fixed ceiling. |
| `--memory-mb` | Total converter memory budget in MiB, shared across jobs. |
| `--models-dir` | Folder containing circuit board 3D models. |
| `--output` | Output path (an alternative to the positional output). |
| `--page` | Select one TechDraw page by object name (requires --to dxf). |
| `--public-test` | Allow this report to be used in a public test case. |
| `--report-id` | Reuse the anonymous file id from the diagnostic log or report key. |
| `--send-summary` | Send only the anonymous summary after reviewing it; also requires --yes. |
| `--signature` | Use converted-with-problem for a converted file with a wrong result. |
| `--source-format` | Source CAD format for a new summary-only report. |
| `--step` | Matching STEP for a project with one design; otherwise discovered beside each file. |
| `--verify` | Check FreeCAD macro output by running FreeCAD headlessly. |
| `-V` | Print the build version. |
| `-h` | Show help for the command. |
| `--bundle` | Used with `diagnose`: builds a private reproduction bundle to check; the bundle is not narrowed or sent. |
| `--report-counts` | With `convert` or `convert-all`, write only counts and fixed categories to the anonymous report; requires `--report-anon` and conflicts with `--report-salt` and `--report-key`. |
