# Changelog

All notable changes to Dutchman are listed here. Versions follow [Semantic Versioning]; until
1.0, a minor version may change the command line, the Rust API or the JSON reports (a JSON
report's schema name changes when a field changes incompatibly).

Unreleased changes live in [changelog.d/](changelog.d/).

[Semantic Versioning]: https://semver.org/spec/v2.0.0.html

## 0.6.3 (2026-12-22)

### Known issues

- Circuit boards: KiCad 9 and 10 files; open older boards in KiCad 9 and save.
- Fusion, also in 0.6.2: files saved with Fusion's newest version (2707) come over without their body names and colors, and the report doesn't say so yet. The shapes are right. A fix is on its way.
- Onshape, also in 0.6.2: when a variable was changed after a sketch was last edited, Dutchman can use the sketch's old size. With SolidCraft installed, no such design is reported as matching, but a partial history can keep its first step in the old size. Without SolidCraft, wrong sizes are written and marked as not checked.

### History

- Rebuild rectangles from SolidWorks files that store the corners in another order than the outline runs. They came out as two triangles. When the sketch's own horizontal and vertical lines don't settle the order, the history stops there, the part keeps its exact geometry, and the report says why.
- Some Onshape extrudes landed in the wrong place: a start offset was ignored when the Part
  Studio also held a step Dutchman can't read. Such an extrude now keeps its original shape,
  and the report says why.
- The same now goes for other Onshape options that were ignored: a chosen extrude direction, a
  second or non-blind revolve end, asymmetric, width-controlled, or smooth-corner fillets, and
  chamfers measured from the original corner.
- A partial history now stops with a reason when the rebuilt body lies entirely outside the
  original shape, even if a later feature that builds material could not be read. Before, an
  extrude that ran the wrong way could stay in the file as rebuilt.
- Features kept before a hole that could not be rebuilt are now compared with the original shape.
- When a history stops early, say how many rebuilt features couldn't be confirmed against the original, instead of saying that they match it. They could be in the wrong place. The JSON report counts them in `history.unchecked` and marks each with `body_unchecked`.

## 0.6.2 (2026-12-18)

### Known issues

- Circuit boards: KiCad 9 and 10 files; open older boards in KiCad 9 and save.

### History

- Keep a part's rebuilt feature history when only some geometry is missing, instead of replacing the whole design with its same-name STEP export, which has no history. The result is still reported as partial, with what is missing named.

### Desktop app

- Tell you when a dropped file or folder is not a supported design, naming it, and leave it out of the list; the other dropped files are still added.
- Show the Discord link in the invitation to help as "(https://discord.gg/...)" without spaces inside the parentheses, in English and German.
- Say what to do next in the empty results area, and in the Fusion export window when a search matches no designs.
- Copy the selected file's complete text report from the report heading's context menu, with the same text as the command line's `--log` report.
- Translate plain-language result notes, report actions, and help cards into German.
- Translate input source headings, completion counts, checker hints, and the footer into German.
- Translate the loss note, history summary, help intro, result status word, format lines, restored-imports note, invitation to help, and header in the German result row.

### Command line and install

- Use `-q` as well as `--quiet` to hide progress, including on shorthand conversions.
- Keep command-line help within 100 columns while showing complete option descriptions.
- Link directly to the SolidCraft setup heading from the web server's configuration error.
- When Onshape cannot find a document, the error no longer says why it is missing: it lists the three possible causes (a wrong link, a deleted document, or a document not shared with the signed-in account). A 403 says that the account has no access. In the app, the message names the connected Onshape account, and the card for a refused link no longer offers a STEP match or a problem report for a file that was never fetched.
- A large or slow Onshape download no longer stops after two minutes while data is still arriving, and a download that fails says why and how much had arrived.
- Explain the allowed range when a numeric resource option is too small, too large, or not a number. Keep existing defaults and documented zero values.
- Convert for SolidCraft 0.67, keeping the default target at 0.60.
- Find the newest SolidCraft Flatpak CLI on Linux, with bounded installation probes.
- Identify the Flatpak app in doctor and the desktop, and explain how to grant access when its sandbox cannot reach a file.

## 0.6.1 (2026-12-17)

### Known issues

- Circuit boards: KiCad 9 and 10 files; open older boards in KiCad 9 and save.
- Some Fusion assemblies whose parts are linked inside the archive report "N parts couldn't be
  placed".
- The Inventor export add-in is an early test and installs on Windows only.
- If the in-app update stalls, download Dutchman from the site instead:
  <https://dutchmancad.xyz/download>.

### Formats

- Restore English option labels when switching the SolidCraft plugin dialog from German to English.
- Keep resolved Fusion Base Mesh Features in the editable timeline so later independent features can replay.
- docs/fusion.md describes mesh history and the fallback for mesh operands or unavailable geometry.
- Explain when an Alibre part looks incomplete and ask you to save it again before converting.
- Explain when a CATPart file looks incomplete and suggest saving it again in CATIA.
- Check Fusion archive and tool-library ZIP directory limits before allocating member
  tables, and explain how to proceed when a count or size exceeds the limit.
- Say that a Fusion .f3d cut off before any design part could be read looks incomplete, and to export it again, in place of a general container error.
- Refuse oversized ZIP directories before allocating member tables when reading design
  marks, drawing inventories, bundle manifests, project copies, and downloaded programs.
- Name omitted FreeCAD sketch references, spreadsheet layout, expression bindings, and assembly workbench behavior in import reports.
- Name unreadable FreeCAD ZIP containers and missing Document.xml files, and explain how to save a fresh copy.
- Explain that an unreadable Inventor part looks incomplete and ask you to save it again, while keeping the original decoder diagnostic.
- Name missing derived Part Studios and unreadable bundle responses, and explain how to download the bundle again with CAD Lifeboat while keeping available parts.
- Name missing ZIP structure or manifests in incomplete Onshape bundles and explain how to
  download the bundle again.
- Explain Onshape fetch conflicts with steps to retry or use a version link, and include the HTTP status in access errors.
- Explain that an OpenSCAD script cut off inside a brace, string, or module call may be incomplete, name the line, and suggest saving the complete script.
- Suggest saving the original Rhino file again when its header or contents cannot be read.
- Keep Solid Edge construction surfaces hidden instead of converting them as part of the visible shape.
- Explain that unreadable SolidWorks parts look incomplete and ask you to save them again in SolidWorks.
- Explain that unreadable Solid Edge parts look incomplete and ask you to save them again, while keeping the decoder details.
- Many more Solid Edge parts and assemblies convert, including files that Dutchman refused before.
- When a STEP file has no solids or surfaces to read, say how to export usable geometry.
- Ask for a new STEP export when an incomplete exchange retains support geometry but no usable topology.
- Explain that incomplete STEP files need to be exported again, keeping the reader’s explanation and any line number.

### History

- Converting the same design twice gives the same result, however fast the computer is.
- When checking a design reaches its time or memory limit, the converted design is still written; the report lists the features that were not checked.
- FreeCAD fillets and chamfers convert as editable features again. Since 0.5.0 they kept only their shape.
- Preserve supported Fusion thin-wall extrusions as editable features.
- Sketches the source CAD program hides stay hidden in the converted design.
- When a history stops at a feature SolidCraft cannot rebuild yet, the sketches of the features the imported shape holds go into one timeline folder after the import, hidden, instead of looking like failed features.
- A Fusion loft through open curves now stops with its own reason instead of a SolidCraft refusal about the sketch.
- Fusion designs that hold only sketches and reference images convert as sketches instead of being refused for having no bodies.
- Convert typed thin extrusions whose span agrees with the model history in a different form (one-sided, symmetric, or equal two-sided), and list every disagreeing field when one is refused.
- Build a thin-wall extrusion from its typed record alone: its curves, start amount, end up to a face and join no longer have to agree with the model-history row. Parts the typed record states that are not supported yet are still named in the report.
- Thin extrudes that cannot be kept editable now name the field that disagrees between the typed operation and model history.
- Convert Fusion thin extrusions whose decoder-side native options differ between the typed record and its history projection.
- Keep decoded thin-wall thickness and inside/outside side when the typed extrusion
  and model history name the same whole sketch or its curves.
- Accept an explicit UNEF standard on cosmetic thread features, keeping the designation, class and resolved length while checking metric pitch or TPI.
- See docs/history.md for supported Unified thread annotations and target versions.

### Assemblies

- Place Fusion components linked inside an archive using their resolved occurrence transforms when the original link record has no pose.

### Desktop app

- Show timestamped process, file, and network activity in the desktop Activity view and saved full log.
- Save activity for conversions, update checks, and Onshape downloads, and let command-line users choose a file with `--activity-log`.
- Shorten private file paths to file names in activity logs.
- Name the translated setting for skipping SolidCraft checks and keep running progress below full.
- Show estimate ranges and explain that unestimated checks run afterward with elapsed time.
- Translate Remove, Clear, Save to, and the empty results pane into German.
- Settings can install the Fusion and Inventor export add-ins: Dutchman downloads the add-in, checks it, and installs it, so a Mac needs no terminal. `dutchman addin` does the same from the command line.
- Clarify conversion estimates and translate memory and duration phrases into German.
- Add bilingual screenshots of an active SolidCraft check with elapsed time.

  See docs/guide.md for conversion and check estimates.
- Preserve design names when translating check estimates into German.
- Show memory ranges starting at zero as “up to” the upper estimate.
- Explain whether conversion estimates include SolidCraft checking, and keep showing
  elapsed checking progress while SolidCraft works.
- docs/desktop.md describes conversion estimates and elapsed checking progress.
- Explain how to recover when a design sent from SolidCraft cannot be read, and ask users to update Dutchman for unsupported container formats.
- Translate German conversion controls, file dialogs, tooltips, update messages, and reporting dialogs.
- Use explicit translation keys for German controls and check that widget keys have production call sites.
- Keep German Settings update buttons aligned across rows.
- Open `.onshape-bundle` downloads directly in SolidCraft 0.55 and newer; provide a separate package for 0.52–0.54 that keeps the `.onshapebundle` name.
- Estimate Onshape conversion size from expanded bundle contents before reading geometry.
  Docs: docs/plugin.md, docs/solidcraft-plugin.md.

### Command line and install

- Keep command-line activity recording off unless requested, and document how to choose its log file.
- Explain how to recover when a link record's SolidCraft version cannot be read.
- Describe previously undocumented command arguments and options, and use consistent sentence punctuation in help.
- Explain Onshape JSON config errors with the file, line, key, and expected value, and warn about ignored unknown keys without rejecting the settings.
- Report renamed batch outputs when input folders, project ZIPs, or case-only file names would share a destination; keep each design under a separate name, including with `--replace`.
- Include SolidCraft checking in duration estimates when available, and say when its
  duration cannot be estimated. Checking progress names SolidCraft and the skip option.
- docs/command-line.md explains conversion estimates and checking progress.
- Recheck unreadable or older saved doctor checks, and keep completed checks for unchanged designs when another file changes.
- Explain when an input file is empty or may be incomplete, with advice to re-export or re-copy it.
- Document exit statuses for an internal error and a closed output pipe.
- Keep conversions with unplaced parts in corpus, acceptance, and round-trip checks, and report the missing placements.
- Recognize exit code 3 in placement workflows and document how scripts retain the output and report unplaced parts.
- Explain that FreeCAD documents need a build with FreeCAD support and link to the release downloads when support is left out.
- Explain how to retry an input over the 1 GiB cap: split the design into smaller files in the source CAD program. Keep reporting the file size and cap before reading the file.
- Explain formats not supported yet in plain-text `inspect` errors and point to the supported formats.
- Stop an MCP conversion when the client cancels it, leave no partial design at the final output name, and keep serving requests.
- MCP tool errors say what happened and what to do next, without system error numbers or internal type names.
- Set `DUTCHMAN_MCP_ROOT` to restrict supplied file and folder paths to an existing folder, with clear refusals for parent traversal, outside absolute paths, and escaping symbolic links.
- Refuse diagnostic memory limits that round to zero or overflow, and name the option to adjust.
- Retry interrupted Onshape downloads within the call limit, and report the number of calls made when the limit is reached.
- Explain how to replace a wrong or expired Onshape bearer token without displaying it.
- Replacing a design is now atomic: a failed conversion keeps the old design.
- Say in the documentation that a conversion with unplaced parts returns exit code 3.
- Report observed usage, budget ceilings, and options to raise preflight's byte, time, and feature count budgets.
- Add `--byte-limit`, `--time-limit`, and `--feature-limit` to preflight and retain decoder resource diagnostics.
- Convert for SolidCraft 0.66, keeping the default target at 0.60.
- Show SolidCraft check progress with one elapsed time and a concise skip hint; after a timeout, show only the limit and retained-history outcome.
- docs/command-line.md describes checking progress and timeout messages.
- Show the installed SolidCraft version, supported range, and recovery steps when checking designs with an older or newer CLI.
- Show in the SolidCraft version window which copy of SolidCraft is in use and where it was found.
- Sync names an edited destination design, confirms neither copy was overwritten, and
  explains how to choose which copy to keep.
- Explain how to restore read access when Sync cannot read a source, and detect lost read permission even when its size and modification time are unchanged.
- Cap explicit assembly worker requests at available CPU cores, in addition to part and memory limits, including very large requests from the command line or MCP.
- Accept uppercase time units and fractional MCP seconds, and show accepted examples when a time limit is refused.
- `dutchman watch` exits with code 0 when you stop it, even if an earlier file failed. A conversion the stop interrupted is tried again after a restart. `--once` still exits with code 1 when a file fails.
- Show a still-working page for long browser conversions and let refreshing return to the same job.
- Explain when another program uses the web server's port and suggest choosing another with `--port`.
- Explain the web upload limit and show how to convert large files locally when an upload is too large.

### Reports

- Name missing SolidWorks part references, show where they were searched for, and explain how to supply the parts beside the assembly or in a project ZIP while available parts still convert.
- Start investigation summaries with the failure and next step, keep technical diagnostics private, and limit summaries to 16 KiB.
- When SolidCraft can't render a design's library picture, the report now gives SolidCraft's reason, such as too little free memory.
- Count every missing placement in the assembly summary, and name each missing linked design once, with its number of copies.
- Report a result with missing faces or bodies as partial (exit code 3), and say how many are missing and from which part. This also holds for a solid that opens as an open surface, or that SolidCraft can't measure a volume for. Some files that we reported as converted before are now reported as partial. An assembly without one of its part files now says in the result line which part is missing.
- Convert the rest of a design when one solid fails the model checks, or when the voids in one solid of a SolidWorks part can't be written. The report names the solid that is left out, and the result is partial.
- Use the singular in the import report when a count is 1.
- Import reports show missing bodies before parameter losses and group technical file-reader notes, with the full list under Details.
- Use singular and plural words in conversion reports instead of parenthesized endings, including notes received from older readers.
- Update quoted report messages in docs/ and the German diagnostic occurrence label.
- Document conversion report fields with their JSON types, meanings, and presence conditions, and check the field inventory against a synthetic serialized report.
- Reproduction kits include a README identifying the anonymous report as the only file safe
  to share and reminding you to keep the local key, original design, and whole kit private.
- Name the requesting line in missing OpenSCAD library messages when it is unambiguous, including the source filename for nested includes.
- The report now says when a closed STEP shell has edges that are not each shared by two faces, a sign of a gap in the solid. What gets converted does not change.

### Docs

- Add side-by-side English and German CI screenshots for SolidCraft check estimates and elapsed progress.
- Document the comparison images in docs/translations.md.
- Keep the documented default and newest SolidCraft versions consistent with the converter.
- Remove outdated version claims from pending release notes and conversion guides.
- List the built-in commands and describe missing conversion, diagnostic, reporting, and Onshape options in the command-line reference.
- Check the reference against the CLI definitions so added commands, missing flags, and removed flags do not go unnoticed.
- Explain how to export a design from inside Fusion with the preview add-in, for when you want
  more of its features to stay editable.
- Explain how to export a design from inside Inventor with the preview add-in, for when you want more of its features to stay editable.
- The JSON reference now lists every field of a part with missing geometry, such as missing faces and bodies, and whether SolidCraft opened the result.
- Document missing loss codes for OpenSCAD conversion, editable history, and CAM tool libraries in the JSON reference.
- List every MCP tool and accepted parameter in the server guide and conversion skill, including diagnostic aliases and board options.
- Check both inventories against the registered server tools to catch missing and obsolete entries.
- Add an opt-in live Onshape fetch and conversion check for release testing; normal CI makes no live requests.
- Clarify Onshape tab links, offline bundles, API key setup, call budgets, and the
  losses that affect editable history and assembly geometry.
- Check release highlights for length, bold lead phrases, section order, US spelling, and serial commas before publishing.
- Describe saved desktop settings, what they control, and their defaults in the user guide.
- Record that every public SolidWorks part in cadmpeg's corpus imports as closed solids that
  match its own STEP copy in volume and bounding box.

## 0.6.0 (2026-12-15)

### Formats

- Convert STEP restatements over SolidCraft’s 512 MB import limit as separate whole-body imports, including parts of assemblies.
- Refuse a single body that is over the limit on its own, with its name, its STEP size, and advice to simplify it.
- Document large restatements in docs/guide.md.
- Converted files are now written for SolidCraft 0.60 by default and need SolidCraft 0.60 or newer to open.
- For an older SolidCraft, select its version with `--solidcraft 0.52` (for a 0.52 installation), or use **Match installed SolidCraft** in the desktop app’s **Target SolidCraft** selector. Targets down to 0.18.2 remain available.
- docs/: Updated target selection and older-installation guidance for the 0.60 default.
- Large designs use less memory.
- Use neutral PRODUCT ids in embedded STEP while preserving product names.
- Label partial-history imports "Rest of the design"; update the previous label expectations on purpose. Source metadata and parameter names stay unchanged.
- docs/guide.md and docs/json.md describe the labels and retained metadata.
- The SolidCraft plugin now converts Solid Edge parts, sheet-metal parts, and assemblies it already offered to open; its file list matches the formats it converts.
- Explain opening files directly in SolidCraft, including read-only opens and the Dutchman options form.
- Refuse SolidWorks solid regions with multiple shells when the STEP fallback cannot preserve their solid/void relationship; suggest exporting STEP from the source application.
- SolidWorks parts whose solids contain closed internal voids convert through the STEP fallback with the voids kept. If a void's shell can't be closed, the part is refused with a message that says so.
- SolidWorks parts with an unused parameter set to an unbounded value convert again instead of failing to save; the report lists the parameter as left out.

### History

- Keep a Fusion appearance's roughness, metallic, and opacity in SolidCraft when the design states them exactly, and name any appearance field that is still left out in the report.
- Keep parts-package parts and overlays’ metallic and roughness in their SolidCraft looks alongside Fusion appearance mapping (docs/guide.md).
- Keep the color of faces that are thin rims around holes, which used to lose it because no point inside them was found.
- Include the measured source body mismatch when an inferred profile region is refused, taken from the closest candidate when none matches.
- docs/guide.md explains how to interpret candidate comparison details.
- Say when a Base Feature cannot be replayed because only its end-of-design body is stored, instead of a vaguer note.
- Fusion fillets and chamfers that state vertex setbacks, corner options other than the default, overflow options, or a second size value on a one-size radius or distance now stop the history at that feature and say so, instead of coming through with a different shape.
- Skip native Fusion Canvas operations without stopping later editable features. The report counts them as not needed.
- Carry bodies and planar sketches across from Fusion designs saved without design history, without a history refusal.
- Fusion sketches with two curves under one identity, or arcs whose sweep cannot be kept, now stop the history and say which curve; moved sketch endpoints and placement corrections are reported.
- Keep retained reference and construction dimension anchors out of sketch curve losses; genuinely dropped curves remain reported. See docs/fusion.md.
- Fusion designs whose first extrude is two-sided keep the editable history they had before 0.5.2 instead of stopping at that extrude.
- Explain when Fusion history stops because trailing body-state changes have no resolved timeline position, retaining the imported final shape.
- Holes whose small entry face merged into a larger coplanar face keep their history.
- A hole that points out of the part now removes nothing, as in the source CAD program, instead of cutting through it.
- Keep editable history for holes drilled into a flat side wall of an extrusion, or into an earlier cap after another feature.
- Close sketch gaps of up to 0.0001 mm, which could make SolidCraft refuse an extrusion of the profile.
- Refuse inferred profile regions when stored B-rep face counts disagree, even when the bounding boxes match; the refusal names the differing measure.
- Apply the design writer's numeric limits when checking sketch plane origins, including negative and non-finite coordinates.
- Skip sketch planes with excessive origins and refuse design output with non-finite or
  excessive measurements, with a named numeric-range reason instead of an unreadable design.

### Desktop app

- Fix independently expandable file summaries in the private batch upload review.
- Separate batch counts from actions and translate the review into German with readable attachment sizes.

  See docs/translations.md for catalog coverage.
- Clarify the SolidCraft target choices and select only the active choice.
- Translate the version panel into German and hide empty search headings. See docs/desktop.md.
- Clarify which SolidCraft versions can open each target and list the newest target before the default in English and German. See docs/desktop.md and docs/guide.md.
- Show the translated German batch summary and use wording that works for any file count in English and German.

  See docs/translations.md for batch labels and pending translations.
- Show the batch private-send consent notice, its buttons, and the sent confirmation in German when selected.

  See docs/translations.md for catalog coverage.
- Show completed-batch headings and the private-send entry button in German when selected.
- Add English and German screenshot comparisons for batch groups and the private review, with checks that key controls fit at 1280×800.

  See docs/desktop.md for the language override and batch review.
- Capture the top and bottom of the private batch review in English and German, scrolling to check that Send and Cancel are visible.

  See docs/desktop.md for the screenshot coverage.
- Keep the batch summary and private upload review inside the results scrollbar so Send and Cancel stay reachable above the Convert bar.
- Explain independent column scrolling in docs/desktop.md.
- Clarify private batch review in English and German with one privacy paragraph and shorter file size labels.
- Match batch action lines to one or multiple files.
- docs/desktop.md and docs/guide.md describe the privacy wording.
- Review completed batches in groups: verified full-history results with Open buttons, files with real problems, and collapsed harmless notes.
- Review problem files together and send their summaries and original attachments privately to the cloud inbox, with per-file results and size-limit guidance.

  See docs/guide.md and docs/desktop.md for batch review and private upload limits.
- Set the minimum time between Onshape API calls in the Onshape panel, under your own API keys; it applies across queued links too. German shows and accepts decimal commas.
- Before fetching queued Onshape links, the app asks once per batch, with the number of links, the approximate API calls and the time.
- Problem reports for converted designs group by their first recorded stop, so different
  causes no longer all share one group. Signatures contain only diagnostic categories.
- Expose the SolidCraft target selector’s displayed label to assistive technology.
- docs/: Clarify the target and installed-version screenshot expectations in CONTRIBUTING.md.
- After one file converts to a design, its card offers **Keep it up to date**, which opens
  Dutchman Sync with the file's folder and the output folder already added.
- Dutchman Sync's first screen now says what it is for, and the app's
  **Keep this folder up to date** switch has an **About Dutchman Sync** link beside it.
  These explanations are also available in German; see [translations](docs/translations.md).
- Dutchman Sync's launcher and Start menu description now read "Keep converted designs up to
  date when the CAD file changes".
- Show the Dutchman Sync folder setup, controls, status lines, and validation messages in German when German is selected.
- Include English/German Day and Night Sync setup comparisons and German validation screenshots in CI.
- docs/translations.md describes the translated Sync screen and its screenshot coverage.
- Add English/German screenshot comparisons for the Dutchman Sync explanation and
  post-conversion offer; see [desktop app](docs/desktop.md).
- Bound slow Windows update downloads, report elapsed download and preparation time, and limit Windows installer detection waits.
- Keep reporting Windows Installer waits in the update log, including permission prompts.
- Explain update download and preparation steps; show recovery buttons beside concise failure messages and keep instructions in standalone errors.

### Command line and install

- Add an optional combined executable for the command line, desktop app, Sync, MCP, and web server. Existing release packaging stays the same.
- Document combined and standalone source builds in docs/install.md and CONTRIBUTING.md.
- Add `version --json` for build, report schema, and input format discovery, and document the stable conversion report contract.
- Return exit code 3, not 1, for partial conversions with unplaced parts; successful conversions retain code 0.
- Clean pending atomic output files on handled cancellation, keeping incomplete designs out of the destination path.
- The SolidCraft plugin now offers its own updates in SolidCraft. Plugins from 0.5.2 and earlier need one manual reinstall first. The package for SolidCraft 0.52–0.54 is updated by hand.
- Convert for SolidCraft 0.61 through 0.65; 0.65 is the newest supported release.
- docs/: describe the supported SolidCraft target range.
- Fix watch and sync watching stopping before their first event because a shutdown handler was already installed. Preserve graceful shutdown and saved watch state.

### Reports

- Report imported geometry whose body count differs from the decoded source, or whose
  volumes cannot be measured as finite, when checking with SolidCraft.
- Keep original diagnostic notes beneath Developer details in the full text log.
- docs/guide.md explains where the full diagnostic wording appears.
- Show missing and open bodies before other conversion notes, keeping their reasons visible.
- Fold changes naming internal IDs into Developer details; see docs/guide.md for report controls.
- Keep raw kernel notes in Developer details, show flattened reasons once, and wrap help titles; translate desktop report labels into German (docs/guide.md).
- Explain the risk to curved boundaries when SolidWorks curve carriers are approximate,
  retain the reader's fit evidence, and recommend checking curved faces against the source.

### Docs

- Use the Oxford comma in English desktop text, command-line messages, reports, and documentation.
- Check English lists in CI to keep future wording consistent.
- Document CI screenshots comparing the SolidCraft 0.60 target and installation warning in English and German locale settings.
- docs/: Screenshot artifact guidance is in CONTRIBUTING.md.
- Explain how to keep SolidWorks source axes when comparing placement with a supplier STEP.

## 0.5.3 (2026-12-13)

### Formats

- Fix Onshape snapshot fetches being refused as account data when they contain feature creation IDs.

  docs/onshape.md describes the snapshot tables.

## 0.5.2 (2026-12-10)

### Known issues

- Dutchman writes for SolidCraft 0.52 by default while newer releases' evaluation performance is
  assessed. Choose another supported target with `--solidcraft-version`, for example
  `--solidcraft-version 0.60.1`.
- Some Fusion designs converted with 0.5.1 lose a few features of history in 0.5.2: when a rebuilt
  body doesn't match the source, those features are left out with the reason in the report and the
  component keeps its original shape. A fix is in progress.
- Circuit boards: KiCad 9 and 10 files; open older boards in KiCad 9 and save.
- Some Fusion assemblies whose parts are linked inside the archive report "N parts couldn't be
  placed".
- If the in-app update stalls, download Dutchman from the site instead:
  <https://dutchmancad.xyz/download>.
- On Windows 11 with Smart App Control on, Windows blocks the unsigned installer and programs with
  no **Run anyway** button; turning Smart App Control off in Windows Security lets them run, and
  on some Windows versions it cannot be turned back on without a reset
  ([how](https://github.com/dutchman-cad/dutchman/blob/main/docs/install.md#smart-app-control)).

### Formats

- FreeCAD TechDraw views outside a projection group keep their rotation on the page in
  SolidCraft drawings instead of being written level.
- Choose how board artwork layers are drawn in conversions, and keep the choices when syncing.
- List board source layers and map named layers or purposes from the command line and MCP.
- Onshape bundles whose parts don't match their documents are refused with a message instead of converting wrong geometry.
- STEP files with non-UTF-8 text keep their geometry.
- We bundle the final electronics module 0.2.0 in place of 0.2.0-rc.3. Since rc.3 it reads
  mixed plated and unplated drills, Gerber X3 component layers, and Altium plane clearances of
  slot and square pads in their hole's shape. It cuts silkscreen at drills, draws Altium overlay
  text and corners more precisely, and offers `--bodies none` for placed parts without bodies.
- We bundle electronics module 0.3.0 in place of 0.2.0. It opens plain Gerber sets by their
  file names, takes drill plating from KiCad's `-PTH`/`-NPTH` names (otherwise unplated, with a
  warning), lists and counts Gerber layers, maps layers by purpose (`purpose:CourtyardTop=...`),
  and reads Altium flex and rigid-flex boards as flat boards at one stack's thickness.
- We offer circuit board part bodies without 3D models when the installed electronics module supports it, through the app, CLI and MCP.
- `dutchman formats` describes Onshape bundles as a root Part Studio plus captured Derived studios downloaded with CAD Lifeboat, and lists recognized Gerber fabrication ZIPs among the board inputs.
- Onshape assemblies whose parts and subassemblies are used many times no longer fail to fetch with "Onshape returned an unexpected response". Each element of the document counts once toward the 1,000-element limit, and an assembly over that limit gets a message that names it.
- Onshape fetch errors identify the failed call and HTTP status or response problem, with guidance for retrying and without exposing document identifiers.
- When something other than Onshape answers a request (a VPN, or an antivirus or company proxy that scans HTTPS), the message says so and suggests turning it off or trying another network.
- Convert sketch-only Onshape Part Studios to designs with sketches, without requiring a STEP member.
- Onshape fetches no longer fail when Onshape refuses the FeatureScript snapshot; the bundle keeps rollback captures and the separate variables, sketches and configuration replies for offline conversion.
- An Onshape extrude of a whole sketch keeps its history when Onshape stores the sketch's region ids with the selection; it was flattened as an unsupported region subset.
- Write parts that hold only sketches, or only the wire bodies of their sketches, as designs of
  those sketches instead of failing, and show the same plan when inspecting them.
- Solid Edge assemblies load linked parts and subassemblies from disk, including relocated
  Windows references. Missing links keep empty occurrences with Solid Edge search advice.
- Cards show in SolidCraft’s Parts library right after conversion when picture rendering succeeds.

### History

- Leave out a Fusion Split Face whose tool is not mapped yet, with a named reason, and keep mapping the features after it instead of stopping the editable history there.
- Keep mapping after a Fusion new-body extrude that ends on a curved face of its own input body: the extrude is kept as its stored result, with a named reason, and later features continue.
- Inventor sketch angle dimensions between two lines are kept as SolidCraft angle
  dimensions driven by their parameter, instead of being reported as constraints not carried.
  A right angle, or an angle with no parameter value, is still reported.
- Inventor sketch distance dimensions measured to an axis line, whose parameter is twice the
  distance, are kept as SolidCraft distances driven by a parameter that holds half of it,
  instead of being reported as constraints not carried.
- Keep editable history for 45-degree distance-and-angle chamfers that run along a round's arc and the straight edges beside it, when the replay shows their faces meeting square.
- Fusion fillets and chamfers whose tangent chain is off round only their listed edges, instead
  of running on along tangent edges the design leaves sharp.
- A Fusion curvature-continuous (G2) fillet stops the history there and says so in the report,
  instead of coming through as a circular fillet.
- Overlapping blend groups with different tangent propagation settings retain the original
  geometry with a named reason instead of silently losing tangent continuations.
- Keep editable history for 45-degree distance-and-angle chamfers on straight edges beside a round's arc, when SolidCraft 0.46.1 or newer shows their faces, and those of the edges the chamfer runs on to, meeting square. Older targets keep the original geometry and name the release they need.
- Alibre Design parts keep their origin point, axes and principal planes, and extrusions whose
  depth is driven by a parameter, as editable history instead of stopping at the first
  feature. The parameter's name stays on the feature as a source property.
- Alibre Design parts no longer report that editable history is not supported when history
  rows were written. The note now appears only when the feature history could not be read.
- Keep the original extrude refusal when a historical curved face exceeds topology lookup limits or does not uniquely belong to its input state.
- Keep stored base features rebuilt when SolidCraft cannot measure a source body at any later checkpoint, and report the unchecked body and reason.
- A face whose edges a later feature split or renamed is now found when the history is
  replayed, so extrudes that start from it no longer stop with "face not found".
- Recover assembly extrudes from retained sketch loops only when a unique selection passes the complete source-shape comparison; keep the previous result when the selection cannot be confirmed.
- Keep Fusion through-all holes editable when their entry face is the cap of an earlier extrusion whose profile region takes its only sketch loop.
- Continue Fusion history past unused joint origins and joint origins whose consumers already carry resolved placements.
- Start a Fusion sketch on an offset construction plane at the model origin projected onto the plane, so a cut sketched there removes material where Fusion does.
- Rebuild Fusion profile regions next to a hole that touches them from inside, such as a circle tangent to a side of its square, when the target is SolidCraft 0.54 or newer.
- Equations that refer to a variable by a quoted name with spaces, as SolidWorks writes them, keep their references.
- Rebuild resolved SolidWorks sketch block instances in their host sketches, including scaled and rotated line profiles.
- Explain missing block data and placements or curves that are not supported yet.
- Explain missing sketch-block geometry, block references, and instance placements when editable history stops.
- Explain that a pattern with no decoded seeds needs cadmpeg to resolve its operands; keep the original shape.
- Rebuild the face a cosmetic thread resized to its class diameter on SolidCraft 0.54.1 and newer, whether a sketch, a revolve or an imported body made the cylinder, when replay verifies the result. Input-anchored cosmetic thread picks can use a cylinder witness when exactly one face matches.
- A cosmetic thread whose captured input cylinder differs from its class diameter is rebuilt at that diameter even when its face pick also names the final face, so a later feature can select the resized face.
- Report unproven cosmetic thread sizing when the face differs from its nominal size and neither a class diameter nor an input cylinder proves the resize.
- Rebuild two-sided extrudes with two object or through-all ends, and blind extrudes running through all against the sketch normal, keeping each side’s draft.
- A feature that picks the same sketch region twice keeps its history, and one that
  picks more regions than SolidCraft takes in one feature stops there with a reason, instead
  of writing a design SolidCraft can't open.

### Assemblies

- An assembly whose components could not be read is now refused with the reason, instead of being converted to an empty design that reported success.
- Assembly fetches now include the geometry of parts from other Onshape documents that are used at a fixed version, including configured standard content such as fasteners.
- Assemblies that reference another Onshape document without a fixed version no longer fail to fetch. The fetch report says how many parts from other documents are listed without their geometry.

### Desktop app

- A drawing Dutchman can't read yet no longer asks you to send the file: its help steps say sending it privately, and a PDF or DXF export, are optional.
- List circuit board programs on their own line in the drop zone, using the installed
  module’s readers.
- Show export guidance below Convert for Fusion files and Onshape links or bundles, in English and German.
- Link to the format guides before conversion.
- Count the designs that appear during conversion in the replace question, and say Continue
  to resume, in English and German.
- The Layers window and `dutchman layers` say how many 3D bodies a layer holds, with an
  electronics module that counts them.
- See what each layer holds in the Layers window, including drill holes.
- See the same counts in the Holds column of `dutchman layers`.
- The Layers window and `dutchman layers` say how many vias a copper layer holds, with an
  electronics module that counts them.
- In a Gerber set's Layers table, a drill file that does not say whether its holes are plated can be set to Plated holes or Unplated holes, when the electronics module lists such files.
- Show missing linked components first in the result card and command line, with the Fusion export fix and a
  "Missing:" line naming up to 10 of them.
- Include up to 200 known missing component names in JSON reports.
- Ask whether to replace a design that appears during conversion; preserve edits or files swapped in after an automatic replacement check.
- Reuse an unchanged partial native design for matching STEP recovery, and give duplicate batch output names separate numbered designs even when replacement is enabled.
- While the SolidCraft plugin imports a file, it reports which stage it is on: decoding the
  design, then "Mapping feature k of n" and "Checking feature k of n" with the real count, so a
  slow part no longer looks stuck. It shows where SolidCraft displays plugin progress.
- Sync and `dutchman sync` now notice edits to the files a tscircuit board imports when the converted design is saved in a folder below the board, such as `out/`. Before, those files were looked for in the wrong folder: a one-shot sync converted the board again every time, and a watch missed edits to them.

### Command line and install

- The download tables in the README and the release notes label the app downloads as the Dutchman Convert app, not the SolidCraft plugin, and list the plugin ZIP beside them.
- On Linux, Dutchman now finds a Flatpak install of SolidCraft (`io.tangencylabs.solidcraft`, or the older `ai.storyteller.solidcraft`) and checks histories with it, with no `SOLIDCRAFT_CLI` needed.
- The SolidCraft search list names `Flatpak` as a place.
- Show board layers in a readable table with a mapping example. Use `dutchman layers --json` for the complete module report in scripts.
- `dutchman onshape fetch --min-interval SECONDS` (MCP `onshape_fetch`: `min_interval`) spaces Onshape API calls at least that far apart, and one fetch from the next, so a batch can stay under Onshape's rate limit. The default is 0, no added wait, and a 429 still waits for `Retry-After`.
- `--write-replay` keeps the feature SolidCraft refused: its command (with the edges and sizes
  SolidCraft was given) is the last step of the replay script, with a `note` that gives the
  refusal. Running the script with `--allow-errors` shows the refusal again.
- Recognize SolidCraft 0.56 as the newest supported target.
- Keep 0.52 as the default while newer releases’ evaluation performance is assessed.
- Recognize SolidCraft 0.57 as the newest supported target.
- Keep 0.52 as the default while newer releases’ evaluation performance is assessed.
- Recognize SolidCraft 0.58 as the newest supported target.
- Recognize SolidCraft 0.59 and 0.60 as supported targets, with 0.60 the newest.
- SolidWorks macro output rebuilds sketches on the XZ and YZ origin planes too, on the part template's Top and Right planes.
- SolidWorks macro output rebuilds full-turn and symmetric revolves about a line in their sketch plane.

### Reports

- With SolidCraft 0.55 or newer, a design with a body SolidCraft can't measure is still
  checked against the source, as with 0.54, instead of being written as not verified.
- A design or assembly part whose feature history Dutchman can't rebuild at all is reported as
  `flattened` with the reason, never as having no history to check, for SolidCraft and FreeCAD
  output alike.
- An assembly that isn't fully checked names each part that wasn't, and why; the design's own
  sketches no longer stop an otherwise verified assembly from being reported as verified.

### Docs

- Clarify Electronics updates, Gerber ZIP inputs, Mac command-line installation,
  CAD Lifeboat as the no-key route for Onshape links, FreeCAD add-on installation,
  and private large-file uploads.
- The **Connect Onshape** window's labels, buttons and notes now come from translation catalogs
  too; [docs/translations.md](docs/translations.md) lists what they cover.
- The **From SolidCraft** dialog's status, dates line and buttons now come from translation
  catalogs too; [docs/translations.md](docs/translations.md) lists what they cover.
- The **Export from Fusion** window's agent file problems, its "not running" note and the names
  of untitled hubs, projects and designs now come from translation catalogs too;
  [docs/translations.md](docs/translations.md) lists what they cover.
- The **Export from Fusion** window's stop-waiting lines, closed-window notices and design list
  errors now come from translation catalogs too; [docs/translations.md](docs/translations.md)
  lists what they cover.
- The reasons an Electronics module update can't be offered or installed now come from
  translation catalogs too; [docs/translations.md](docs/translations.md) lists what they cover.
- The Onshape window's CAD Lifeboat export lines and buttons now come from translation catalogs
  too; [docs/translations.md](docs/translations.md) lists what they cover.
- The **These files already exist** window's heading, note and buttons now come from
  translation catalogs too; [docs/translations.md](docs/translations.md) lists what they cover.
- The run log line and its **Show this run's log** and **Copy log to…** buttons now come from
  translation catalogs too; [docs/translations.md](docs/translations.md) lists what they cover.
- The reasons the update check and a CAD Lifeboat update give when they can't finish now come
  from translation catalogs too; [docs/translations.md](docs/translations.md) lists what they
  cover.
- The **Dutchman update** window's install button and the reasons a Homebrew, Scoop, installer or
  restart step can't start or finish now come from translation catalogs too;
  [docs/translations.md](docs/translations.md) lists what they cover.
- The reasons an update check gives for Dutchman, Electronics or CAD Lifeboat, and the note on a
  SolidCraft update offer, now come from translation catalogs too;
  [docs/translations.md](docs/translations.md) lists what they cover.
- The **Dutchman update** window's headings, notes and buttons now come from translation
  catalogs too; [docs/translations.md](docs/translations.md) lists what they cover.

## 0.5.1 (2026-12-05)

### Known issues

- Dutchman writes for SolidCraft 0.52 by default while newer releases' evaluation performance is
  assessed. Choose another supported target with `--solidcraft-version`, for example
  `--solidcraft-version 0.55.0`.
- Circuit boards: KiCad 9 and 10 files; open older boards in KiCad 9 and save.
- Some Fusion assemblies whose parts are linked inside the archive report "N parts couldn't be
  placed".
- Some partial histories convert as a flattened shape instead, because their rebuilt body did not
  match the source. The result is the correct shape without editable history.
- If the in-app update stalls, download Dutchman from the site instead:
  <https://dutchmancad.xyz/download>.
- On Windows 11 with Smart App Control on, Windows blocks the unsigned installer and programs with
  no **Run anyway** button; turning Smart App Control off in Windows Security lets them run, and
  on some Windows versions it cannot be turned back on without a reset
  ([how](https://github.com/dutchman-cad/dutchman/blob/main/docs/install.md#smart-app-control)).

### Formats

- Use less memory when leaving out a model's hidden bodies, such as the tool bodies a Fusion design consumed.
- FreeCAD TechDraw text annotations are now written as notes on their SolidCraft drawing sheet, centered where they were on the page and sized from their text size.
- Rich text annotations, balloons, symbols, images and leaders are still left out and reported.
- Read embedded SolidWorks part and SAT models from electronics packages when the module
  advertises support, preserving placements and reporting unreadable parts.
- Name the history loss when converting Alibre geometry and explain how to export STEP when the ACIS body cannot be read.
- We bundle electronics module 0.2.0-rc.3, which reads a ZIP of Gerber fab outputs, so ZIPs
  of Gerber sets open as boards. It also fits filled KiCad silkscreen arcs, clips silkscreen at
  the board edge, uses KiCad's default 0 mm mask clearance, and wraps Altium frame text the
  way Altium does.
- We open Gerber fabrication ZIPs through an installed electronics module when it recognizes the set, while keeping other ZIPs on the project archive route.
- OpenSCAD scripts (`.scad`) convert: variables become design parameters and the solids become
  editable features with true circles, and anything SolidCraft has no feature for is named in
  the report. See [OpenSCAD](docs/openscad.md).
- A dimension, a translate, a polygon point or a loop count in an OpenSCAD script that depends
  on a variable is written as an expression over the design's parameters, so editing the
  parameter in SolidCraft rebuilds the feature. What SolidCraft cannot take as an expression keeps
  its value and is named in the report.
- Preserve optional circular overlay runs as circular edges and cylindrical extrusion faces in board packages. Unusable arc hints fall back to the original segments with a note.
- Keep the original segments with a note when arc direction disagrees with its vertices, or hole arc lists are supplied for an area without holes.
- When SolidCraft is too slow to say its version, Dutchman retries, then uses its cached version or targets the oldest release in the support window, and explains the fallback.
- Offer Solid Edge parts (`.par`), sheet-metal parts (`.psm`), and assemblies (`.asm`) in
  the SolidCraft plugin’s File > Open and accept them through its conversion pipeline.

### History

- Keep extrudes that end at a work plane or work point after earlier features editable: they become a blind distance from the extrude's start to that plane (SolidCraft 0.46 or newer).
- Extend the experimental SolidWorks rebuild macro writer with blind cut extrusions.
- Add synthetic loft settings and volume controls to help investigate Inventor loft differences without sharing source designs.
- Fusion Split Face by flat faces of the part keeps editable history on SolidCraft 0.52 or
  newer, split along the plane those faces lie on.
- A new-body Fusion extrude that ends on a curved face SolidCraft cannot take for your target now imports its stored result, so the features after it still map; joins and cuts still stop there.
- Check conical, spherical and toroidal extrude end picks against exact synthetic trims and preserve older-target refusals.
- Refuse ambiguous curved end faces shared by multiple earlier bodies instead of choosing the first body.
- Keep the original geometry and explain why when a whole-sketch profile has no resolved non-construction source curves, including sketches projected from design history.
- Keep both stated ends of design-layer revolutions, rebuilding equal sides and full turns
  while reporting precise reasons for unsupported partial or material-search limits.
- Project design-layer round and chamfer selections through their historical input topology, with explicit reasons when vertex setbacks or missing source facts prevent editable history.
- Inventor sketch circle center alignments are kept when the circle is built on the point it
  names, so sketched hole centers are no longer reported as constraints not carried.
- Fusion: a fillet whose edge was only the likeliest of several possible edges now stops the history there and says so in the report, instead of possibly rounding the wrong edge.
- Check rebuilt body positions even when replay measurements omit bounding boxes or centers, so known placement differences retain the stored geometry.
- Rebuild fillets and equal-distance chamfers whose straight input edges are split into several edges on rebuilt faces.
- Build design-layer round and chamfer history without potentially panicking JSON indexing.
- Reduce repeated SolidCraft launches when checking source checkpoints, and use measured
  inspections for verification on SolidCraft 0.53 and newer. Incomplete measurements
  retain full evaluation checks within the remaining timeout.
- Keep directed oblique holes on whole cylindrical input faces editable, preserving their
  entry position and drilling direction.
- Keep a named loss when an extrusion parallel to its terminal cylinder has no unique end.
- Keep final geometry when design-only history reads a sketch before it exists or repeats a timeline, with a reason in the conversion report.
- Prove complete straight edge partitions and measured circular arcs when historical midpoint samples differ. Ambiguous or incomplete matches keep a named history loss.
- Tolerate small split-end coordinate differences and distinguish complementary arcs without fitting circles through historical samples. Keep split sweep paths on the original proof route.
- Keep through-all cuts editable after a single unnamed extrude body on SolidCraft 0.52 and newer.
- Map face-profile extrudes starting on their own historical face without an offset, retaining replay checks and named losses for other object extents.
- Match planar face boundaries whose straight sides are split into different numbers of collinear edges.
- Keep Solid Edge design-profile regression checks aligned with separate sketch origins and unresolved plane frames.
- Rebuild extrudes ending on spherical bands bounded by resolved latitude circles.
- Rebuild Fusion fixed-plane Drafts as SolidCraft drafts instead of keeping the drafted shape as imported geometry.
- Keep supported Fusion 3D reference curves when their planar attachment has no resolved
  plane, and continue features whose inputs are independently resolved.
- Report the unresolved sketch plane even when its reference curves are preserved.
- Keep through-all cuts editable after a uniquely named generated result body on SolidCraft 0.45 or newer.
- Explain when a native loft section has no resolved boundary or point, and the original
  shape is retained.
- Explain modeled thread history stops in terms of the exact groove profile and tolerance
  allowances, without claiming that hand and class are always absent from CADIR.
- Report named losses for six unresolved extrusion, hole, fillet and thread constructions, explaining why editable replay stops while preserving the imported geometry.
- Keep source geometry with a specific reason when a hole has no resolved extent or positive bore diameter, instead of guessing a through-all hole.
- Rebuild face partitions made by one resolved, extended datum plane using surface intersection on SolidCraft 0.52 or newer, when the input faces and their body are resolved. Older targets retain the imported final shape with a named reason.
- Keep the names of a Fusion Split Body's pieces when the split body has been moved, so a later feature that picks one piece still rebuilds.
- Stop the history at a Fusion thin extrude whose wall thickness is not decoded yet, instead of rebuilding it as a solid extrude.
- Preserve through-all cuts on generated bodies for SolidCraft 0.50 and newer alongside the unnamed-body support for 0.52 and newer.
- Rebuild through-next extrudes on SolidCraft 0.52 or newer when complete stored input
  faces prove a single planar end over the whole profile and replay matches the source result;
  otherwise keep the original geometry with a named reason.
- Explain when a hole's end condition was not resolved by the source decoder, and advise keeping the imported shape.

### Assemblies

- Keep decoded Fusion mesh bodies alongside placed assembly solids, preserving their document coordinates.

### Desktop app

- Prepare German text for the SolidCraft plugin's import options and help; displaying it automatically still requires SolidCraft to supply its dialog language.
- Choosing SolidCraft's command-line tool again works right away when its first start was too slow, and the message now says it took too long instead of that it did not answer.
- Show an Add-Ins and open-dialog hint when Fusion has not taken an export or design-list job after 15 seconds.
- The drop zone lists every kind of design Dutchman converts, including Solid Edge, OpenSCAD and circuit boards, generated from the same format list as the Formats window.
- Export from Fusion no longer flashes PowerShell on Windows.
- Converting a folder and other background work no longer opens a console window per design on Windows.
- Send to App finds the records of your newest conversions even after many thousands of conversions: remembered output locations are read newest first, and those of deleted outputs are forgotten.
- Explain which Onshape tab address to copy when a document link has no element.
- Route Onshape links from **From a link** to Onshape and explain when API keys are needed.
- Accept Onshape browser addresses with query strings and fragments.
- Offer the no-API-key route (CAD Lifeboat) first in the Onshape panel, as its main button, and say that it uses no Onshape API calls; the API-key route is second.
- Say how many Onshape API calls a download uses ("This download uses about N of your Onshape API calls") before it starts, not only when it asks above 50.
- Choose Replace or Keep both for each existing output before a desktop batch starts.
- Move numbered results over the original after confirmation, or rename them after conversion.
- Keep Sync checking files whose modification times are ahead of the local clock after their usual settle period.
- Show unreadable link record failures in Sync instead of sending them only to the helper's console.

### Command line and install

- Report the actual Cargo error in nightly fallback reports, even when build logs use color.
- Say when nightly publication failed instead of claiming a pinned build was produced.
- The SolidCraft plugin on SolidCraft 0.52 now opens Fusion designs up to about 2 MB of expanded data, such as the Voron Trident rear upper brace, instead of sending them to the app; larger designs still open in the app.
- Capture Part Studio topology, created entities, variables and sketch planes in one FeatureScript request, and reuse stored sketch planes during offline conversion.
- Skip Part Studio tab discovery and fetch rollback geometry only for selections that need it, reducing API calls.
- Restore fetch progress estimates for missing rollback and STEP requests, including resumed export jobs.
- Explain the current Electronics module contract and remaining add-on infrastructure in the modules guide.
- Reject Electronics info replies that explicitly name another module or an unsupported schema, with instructions to install a compatible module.
- After a conversion that did not fully map, Onshape users are asked for a download of one of their own designs that converts badly instead of recipe test files, and a STEP export is now described as optional.
- Check shipping plugin size in the merge queue, on main and nightly; pull requests run it when plugin inputs change or the `plugin-size` label is set.
- Keep paused scheduled workflows from canceling push or manual runs during a release window.
- Warn when `RELEASE_WINDOW` contains an unrecognized value; only `1` pauses schedules.
- Recognize SolidCraft 0.54 as the newest supported target.
- Keep 0.52 as the default while newer releases’ evaluation performance is assessed.
- Recognize SolidCraft 0.55 as the newest supported target.
- Keep 0.52 as the default while newer releases’ evaluation performance is assessed.
- `DUTCHMAN_USER_DIR` keeps all of Dutchman's settings, caches, logs and modules under one folder, so scripts and tests never touch the machine's own.

### Reports

- Identify each TechDraw dimension and annotation omitted from SolidCraft drawings, with specific reasons for missing associations and unsupported manufacturing content.
- Report each decoded joint drive that cannot be kept, including when its joint cannot resolve, instead of silently losing the motion.
- History feature rows include source feature ids and selected source face ids when a face pick cannot be found.
- Identify the retained Inventor record class when a native feature stops history mapping, so reports can distinguish decoding gaps without guessing from feature names.
- Include the build identity and SolidCraft target in saved conversion logs and reports to help investigate problems.
- Tell people when they need the Dutchman app: an opened Onshape download, an import with linked or missing parts, a file the plugin does not open (a link, a zip, a circuit board), a file or result over the plugin's size, and a refused folder each end with one plain line and the download link. A "Plugin or desktop app?" table in the README and the Workshop page lists what each does.
- Report SolidCraft import warnings about missing geometry or solids imported as surfaces,
  even when the written design opens without a failed timeline feature.
- When no SolidWorks assembly parts can be read, name the part files to find instead of
  internal occurrence IDs. Repeated placements share one name in the short summary.

### Docs

- Clarify the evidence and limits of the Fusion-to-CamCraft field mapping, with a synthetic regression library covering units and conversion losses.
- The **Export from Fusion** window's exporter status and switch-on steps now come from
  translation catalogs too; [docs/translations.md](docs/translations.md) lists what they cover.
- The **Dutchman Sync** window's folder list, add-folder page and buttons now come from
  translation catalogs too; [docs/translations.md](docs/translations.md) lists what they cover.
- The guide's first conversion section links the browser demo of converted designs.
- Describe the plugin plainly in SolidCraft's Workshop: it opens Fusion, Inventor, SolidWorks and FreeCAD files and designs exported from Onshape, and the Dutchman Convert app does the converting, fetching and syncing.
- Clarify how decoded revolve axes are used and why an unresolved axis keeps the original shape.
- Increase the default capacity for our self-hosted Linux runners to six CI jobs.
- Explain why a SolidWorks pattern can report "it patterns nothing" when its seed references have not been decoded yet.

## 0.5.0 (2026-12-03)

### Known issues

- Dutchman writes for SolidCraft 0.52 by default and recommends it, because evaluating designs in
  SolidCraft 0.53 is much slower. 0.53 stays supported: choose it with `--solidcraft-version
  0.53.0`.
- Circuit boards: KiCad 9 and 10 files; open older boards in KiCad 9 and save.
- Some Fusion assemblies, for example ones whose parts are linked inside the archive, report "N
  parts couldn't be placed": reading those positions is next
  ([dutchman-cad/dutchman#858](https://github.com/dutchman-cad/dutchman/issues/858),
  [cadmpeg/cadmpeg#1880](https://github.com/cadmpeg/cadmpeg/issues/1880)).
- Some partial histories convert as a flattened shape instead, because their rebuilt body did not
  match the source. The result is the correct shape without editable history.
- If the in-app update stalls, download Dutchman from the site instead:
  <https://dutchmancad.xyz/download>.
- On Windows 11 with Smart App Control on, Windows blocks the unsigned installer and programs with
  no **Run anyway** button; turning Smart App Control off in Windows Security lets them run, and
  on some Windows versions it cannot be turned back on without a reset
  ([how](https://github.com/dutchman-cad/dutchman/blob/main/docs/install.md#smart-app-control)).

### Formats

- Convert Alibre Design `.AD_PRT` parts and `.AD_SMP` sheet-metal parts as geometry, through
  cadmpeg's new Alibre reader. Alibre assemblies (`.AD_ASM`) are not read yet.
- Choose realistic standard part bodies or bodies from the circuit board file in the app, CLI and MCP.
- Show Altium boards and projects and KiCad 9 and 10 boards in the format lists, and clarify that every download includes the electronics module.
- Choose conformal or flat solder mask for circuit boards with a supporting electronics module.
- Convert named board variants from the result card, CLI, or MCP.
- Circuit boards with a missing 3D part model convert again with newer electronics modules: Dutchman keeps the module's `partial` flag on each missing-model entry and ignores other new fields instead of refusing the board.
- Circuit board results no longer show the invitation to make test files, which named
  "Circuit board" as a program and offered recipes that cover only CAD programs.
- More Inventor parts keep editable history: features of older Inventor parts (extrusions, holes, fillets and revolves) now come through as features.
- Fusion: member-reported fixes for threaded holes with their own suppression, Base Features that own their bodies, and Toob- and Lionhead-style assemblies; Onshape documents keep horizontal and vertical sketch constraints and up-to-next extrusions.
- Fusion tool libraries (`.tools`, and `.json` exports) convert to CamCraft's `.camtools`:
  `dutchman library.tools` writes `library.camtools`, and the desktop app takes the same files. Tool
  type, geometry, holder, cutting data per material and the tool number carry across; each tool or
  field CamCraft has no place for is named in the report. See docs/camcraft-tools.md.
- A Fusion form mill that draws rows of equal teeth at one pitch converts to a CamCraft multi-form
  thread mill, a tapered mill with a sharp tip converts to a taper mill, and a dovetail cutter takes
  Fusion's shoulder as its neck. Single-tooth form mills and tapered mills with a flat or ball tip
  are still named in the report.
- A `.json` Fusion tool library converts to `.camtools` exactly like a `.tools` one: `dutchman convert library.json -o tools.camtools`, `dutchman library.json`, and in `convert-all`, which now converts the `.tools` and `.json` tool libraries in a folder to `<name>.camtools` at the mirrored path. A `.json` is a tool library when it is an object whose `data` list holds only holders and Fusion tools; it may mix both, and may be UTF-8 or UTF-16 with a byte order mark. Any other `.json` is still not converted.
- Tool names made from the type and size no longer show float noise: an inch size is a common fraction where exact (`1/16"`, `3/16"`), else at most 4 decimals; a millimeter size at most 3.
- A library of only holders says "this library holds only holders (N), no tools to convert" instead of a count of 0 tools.
- A tool the library gives no cutting data at all is reported at Info with its placeholder speed and feed, not as degraded; a tool whose presets could not be used stays degraded.
- Creo parts (`.prt`, `.prt.N`) now convert their geometry, as solids SolidCraft can import,
  where cadmpeg resolves a feature to a body; feature history is not carried yet. A part with
  no readable body fails with a message that points to a STEP export.
- Drawing files are accepted everywhere models are (`.idw`, `.slddrw`, `.f2d` and drawings inside `.f3z`, `.dft`, `.dwg`, `.dxf`), found by their contents, and every one gets a report with a `drawing` section, never a silent skip. Formats whose sheets are not decoded yet say so with the reason code `drawing.format.not_decoded`.
- FreeCAD TechDraw pages are written into the converted SolidCraft design as a drawing: sheets with their paper size, and views with direction, scale and place. Dimensions, notes, balloons, and section and detail views are named in the report as not written yet.
- Use a dimension's resolved drawing page position for DXF text, extension lines and arrows when the semantic annotation has no model-space position.
- Dutchman tells the electronics module which extra overlay kinds it can load (`--accept-overlay laminate`), so module and Dutchman releases can come in any order. A module that does not know the option is read without it, the report says so, and the board is still correct (no laminate, an opaque solder mask).
- Circuit boards can include their inner copper layers: `--copper all` (default `outer`), the `copper` option in the MCP tools, and "Inner copper layers" under Advanced in the app. Each inner layer becomes its own body named like "Inner copper (In1.Cu)", placed by its height and thickness. With an older electronics module that cannot do this, the outer layers are read and the report says so.
- A board overlay with a side other than top, bottom or inner is left out with a Degraded note, and the rest of the board converts. A board package can now carry up to 64 overlays.
- A board package can group its parts and overlays with an optional `group` text: each group becomes a folder in the design (for example "Components top" and "Layers"), and anything without a group stays at the top level.
- Board packages can carry a laminate overlay, the opaque board material at each face, which opens as a body such as "Laminate top". A board overlay of a kind Dutchman does not know is left out with a note, and the rest of the board converts.
- A mask overlay's `opacity` from the electronics module is applied to the mask body as it is given; without one the mask is opaque.
- Circuit board files (`.PcbDoc`) open through the optional electronics module, `dutchman-electronics`,
  found next to `dutchman` or on your PATH, and convert like any other file. Without the module,
  Dutchman says what to install.
- A Fusion .f3d that ends early (its zip end record is missing) now converts the parts that are whole, and the report says the export is incomplete and which re-export to make.
- A Fusion .f3d exported without its geometry part, such as a design that links to other files, now says what it holds and what is missing instead of "no geometry could be read".
- A Fusion design whose own bodies convert but whose linked components aren't in the file is now marked Incomplete on the card and in the batch line, with how many are missing and to export it as .f3z, instead of looking converted.
- The JSON report counts them in the new `missing_linked_components` field.
- A single Fusion .f3d whose components are linked from other files, and are not inside it, now says so and to export it from Fusion as .f3z (File > Export > Fusion Archive), which carries the linked components, instead of "no geometry could be read". The JSON error has `kind` `assembly` and the stage `input`.
- Convert designs whose stored history states alone fail geometric consistency, reporting each affected history step and skipping checks that need those states.
- Add a test that `--import-only` writes a part the Fusion design hides with its stored body, placed hidden, and note in docs/fusion.md how its parts and bodies compare with the default preset.
- A converted circuit board no longer carries a stored look for each piece joined into an overlay's or the plating's body, so a board that kept 650 body looks keeps one for each body it has.
- Keep stored Fusion solid bodies re-created after an earlier Remove feature.
- A Fusion design whose bodies are meshes (an imported STL, OBJ or 3MF, or a scan) now converts: each mesh body is kept as a SolidCraft mesh body, in its own component, with its placement, millimeter units, name, color and shading normals, and the report says "mesh kept as a mesh body". It was refused with "it has mesh bodies (N), which Dutchman doesn't convert yet". Meshes beside solids are written after the solids are checked, instead of being skipped. FreeCAD and SolidWorks output of meshes alone still gives the old message.
- A converted circuit board opens with each overlay (copper, pads, silkscreen, mask) and the plating as one body, not one body per area or plated hole: a board that opened as 652 bodies opens as 44, with the same volume. Its parts are no longer listed as placed by a guess, since the board says where each one goes.
- An Onshape fetch no longer stops one call short when the document needs just over 50 calls: the limit now fits the estimate you were shown, in the app, on the command line with `--yes`, and in the MCP tool.
- When a fetch does stop at its call limit, the app says how many calls were spent, how many the document needs in all, and to choose Continue fetching; the command line says the same and names the `--max-calls` value that finishes it.
- Open Onshape Enterprise links in the app, CLI and MCP with API keys created on your company domain.
- Connect company keys with `onshape login --host`, the app's company address field or `DUTCHMAN_ONSHAPE_HOST`.
- Explain unusable links and stop keys for another Onshape host before spending API calls.
- Open Onshape documents without API keys through the CAD Lifeboat app: paste a link, follow progress, stop if needed, and the saved bundle opens by itself.
- When Onshape asks CAD Lifeboat to slow down, Dutchman shows how long until it carries on by itself.
- Read the neutral Onshape bundles CAD Lifeboat writes.
- A Part Studio with several parts, each placed once at the origin, converts again. The conversion gave the design no root product and stopped with "document states no root definition"; the root product now holds every part's bodies.
- Avoid an unnecessary SolidCraft version check before rejecting oversized files.
- Open downloaded Onshape bundles (`.onshape-bundle`) in SolidCraft with the Dutchman plugin's File > Open, offline, with the same result and report as `dutchman convert`.
- Convert Solid Edge parts (`.par`), sheet-metal parts (`.psm`) and assemblies (`.asm`) as geometry through cadmpeg. The report says plainly that Solid Edge feature history and assembly component placements are not read yet, so no history or placements are written.
- Recognize SolidCraft 0.52 as the newest target while keeping the 0.18.2 opening floor and existing writer checks.
- SolidWorks parts and assemblies now stand upright by default using their Y-up convention when no recorded axis is available. Use `--keep-axes` (MCP `no_stand_up`) to retain the previous orientation.
- A STEP file that has a product but no solids, surfaces or curves now says the program that wrote it exported an empty design, and to check the design has bodies and export again, instead of "no geometry could be read". The JSON error keeps its `kind`, adds `"cause": "empty_export"`, and reports the stage `input` (the file itself), so an anonymous report does not count these files as reader failures.
- FreeCAD TechDraw projection groups become projected views of their front view in the SolidCraft
  drawing, with the page's first- or third-angle projection, so moving or rescaling the front view
  in SolidCraft carries the group with it. A view that cannot be projected is written as a view of
  its own, with the reason code `drawing.view.written_as_base`.
- tscircuit boards open through the electronics module: a `.circuit.json` (or the `circuit.json`
  that `tsci build` saves) and a `.tsx` board file convert like any other board. A plain `.json`
  is treated as a board only when the module says it is one. A `.tsx` file needs the saved build
  or the tscircuit CLI (`tsci`); without it, Dutchman shows the module's message saying to install
  it or export a `.circuit.json`. Reading a tscircuit project is allowed up to five minutes.

### History

- Keep verified histories when source B-spline faces replay as analytic surfaces, while still rejecting missing explicit analytic hole faces.
- Convert fillets and chamfers on closed circular edges of Fusion designs such as RailCore, reading the circle from the feature's own input topology.
- A Fusion fillet that lists the same edge twice at one size, once on its own and once through
  a selected face, now blends that edge once instead of failing in SolidCraft.
- A chamfer or fillet whose edges are inferred from the rebuilt body now picks each edge at its own midpoint, never between two close parallel edges, so SolidCraft no longer refuses the pick as "where 2 edges meet".
- A partly converted design keeps an earlier editable feature only when its rebuilt bodies were
  actually measured and match the original's, not when a body couldn't be measured.
- Helices rebuild in SolidCraft 0.51, which needs a coil's profile on a plane through its axis.
- Sketch constraint losses name each constraint they drop, by its position in the sketch and its
  source name when there is one (an Inventor dimension by its parameter, such as `#4 "d3"`).
- Rebuild extrudes that end at a curved (cylindrical) face, once SolidCraft 0.51.2 or newer proves the face on replay. Extrudes that start from a curved face, or whose second side ends at one, keep their original shape for now.
- Resolve planar extrude faces bounded by circular edges and analytic curved end faces on SolidCraft 0.52 or newer, retaining replay verification.
- Recover inconsistent circular start references only when one candidate matches every source body and its surfaces, and report the inferred face.
- Retain checkpoint-confirmed editable prefixes when a later mapped extent fails replay, with the stop on the failing feature.
- A history that a file states only in its CADIR v11 design layer is now read: sketches, blind, symmetric and two-sided extrudes and revolves become history features, and the history stops at the first feature of a kind not read yet, with the reason in the report (`design-history/feature-not-projected`).
- A Fusion extrude whose sketch lives in another design now keeps its result and the history continues after it.
- A face sketch whose face boundary is not flat now says how far the edges lie off one plane and that a curved face such as a cylinder wall cannot be sketched, instead of only "its face boundary is not planar".
- Fusion chord-length fillets now convert as SolidCraft chord fillets of the same width,
  instead of stopping the history at that feature, when their edges are proven.
- Rebuild a Fusion move or copy-paste that copies one body, keeping the original and naming the copy for later features.
- Reading a Fusion design made of many independent components no longer runs for hours without finishing: cadmpeg is pinned to its 0.3.1 commit plus cadmpeg#1646, which tests profile-region containment with a bounded sweep instead of comparing every pair of curve pieces.
- A Fusion coordinate system that cadmpeg keeps only as construction references no longer stops the history there; it builds no geometry, so the features after it still rebuild.
- Say why a Fusion design converts without its feature history when its timeline is in the file but cadmpeg could not decode it, instead of "the design carries no feature history".
- Fusion sketch text now maps to SolidCraft sketch text instead of blocking its sketch: the words, font, bold, baseline start, angle, height and left, center or right and top, middle or bottom alignment are kept, and SolidCraft sets the letters. Width scaling, a medium weight and top or bottom anchoring that can sit differently in SolidCraft's font box are reported as degraded notes. A text with no stored placement (one laid out along a curve) is left out of its sketch with a degraded note, and the rest of the sketch maps.
- Fillets and chamfers whose edge groups of the same size run on smoothly into each other
  now convert as one blend, instead of stopping the history at that feature.
- Keep rebuilding after a Fusion Base Feature whose own earlier body is imported, when a later feature selects that body by its final identity.
- Stop writing every part with a kept editable history twice: the hidden "Editable history (partial)" and "Editable history (unverified)" copies now keep their body-building features suppressed, so a STEP export or a measure of the design holds one body per part (RailCore 300ZL: 332 bodies became 270, as in the source). Unsuppress the history to edit it.
- Map a hole that ends at a flat face with arcs or rounded corners in its outline, proving that face by replay.
- Stop, instead of selecting the wrong body, when a feature's one input body could be a body an earlier feature made without a name.
- Inventor parameter expressions (`Width / 2 + 5 mm`, `d2 * 2`) come into SolidCraft as expressions, so editing a user parameter drives the sketch dimensions and the blind extrude distances that read it; the `d0`, `d1`, ... parameters Inventor makes are marked as model parameters.
- An Inventor sheet-metal plate attached along several edges of the base sheet, with its paired bend, now becomes one SolidCraft edge flange on all of those edges when each edge is as long as the first and on the same face of the sheet.
- Inventor sheet-metal parts now convert to an editable SolidCraft sheet-metal history: attached plates, flanges, bends, and unchanged corners map to their neutral history positions instead of stopping the history at the imported shape.
- Corners with tear or open relief treatments are proved by their bend attachment on single-edge and perimeter flanges alike, so parts with those corners keep the history past the corner instead of falling back to the imported geometry.
- Rectangular patterns that store their total extent instead of a spacing keep their derived spacing, and the faces a sheet-metal part adds back as its own thickness join the converted history as join extrudes.
- Keep an extrude that joins into one body of several from merging the other bodies its profile touches, when the Fusion design stores as many bodies after the join as before.
- Fusion designs whose history ends in a Split Body no longer stop at the Split with "body differs from the source after this feature", and the split body is no longer imported twice.
- A Fusion loft whose section is a face of the model as it was earlier (not a sketch profile) is now rebuilt as a SolidCraft loft through a sketch of that face's boundary. The replay proves the face exists first and keeps the loft editable; a section of several faces, or a face with a hole, still keeps the final shape.
- Keep partial assembly histories replayable when body names overlap, instead of leaving a cleanup step that names a missing body.
- A Fusion thread whose stored face has the thread class's diameter (Ø9.85 for an M10 thread, where the sketch is Ø10) now rebuilds: the history sets the cylinder to the stored size with an offset-face feature, then adds the cosmetic thread, instead of stopping at the thread.
- Modeled threads now report their designation and explain why their exact editable shape cannot be rebuilt; the original helical geometry is retained.
- Move a body picked from an earlier history state that holds several bodies when the source names which body it is, instead of stopping the history at the move.
- Keep body translations and rotations editable on SolidCraft 0.45 when their transform and selected bodies are resolved.
- Continue editable moves after a captured base import whose body has both final and historical identities.
- Keep older targets free of a general history-loss warning when only body moves need a newer release.
- Move faces on the one body that owns them when the feature's input state holds several bodies, instead of stopping the part's history there. Faces of two bodies, or faces with no recorded owner, still stop with a reason.
- A history that stops at a fillet or chamfer no longer keeps earlier extrudes that rebuild a different body from the source's: when only rounds, cuts or intersections follow, the rebuilt body must still reach the source's final shape, or the timeline is cut before it and the rest stays in the imported shape.
- Verify editable histories that keep disconnected lumps in one solid body, while still detecting missing geometry.
- Verification now checks combined face counts and analytic surface kinds for bodies with disconnected regions, catching missing holes even when volume and area are close.
- A Fusion extrude whose profile pick cadmpeg leaves unresolved, in a sketch whose lines cross
  the picked region for another feature, now rebuilds instead of being refused by SolidCraft. Contributed by @zorbathut.
- Unified numbered screw threads such as 2-56 UNC and #10-32 UNF are now read by their gauge size (#2 is 2.1844 mm), so they are no longer refused as a size mismatch.
- Offset Face no longer stops when the body it moves is known under two names (one body, not several).
- Keep offset faces on their intended part when bodies share local face coordinates in SolidCraft 0.45 or newer.
- Pick circularly trimmed offset faces away from their outer edges and holes.
- A design whose history converts only partway now opens in SolidCraft with its converted features in the visible timeline, then a Remove of the bodies they make, then one Import named "Rest of the design (from <first feature not converted>)" holding the source's final shape. The result is exactly the original shape, with no hidden "Editable history (partial)" component. Roll the timeline marker back before Remove to edit the body the converted features build.
- The same layout is written for each such part of an assembly, in the part's own component.
- The report says which features are editable and where the imported body starts ("Features 1-7 are editable; from Hole 1 on, the part is one imported body."), in the desktop app, the plugin and `--json` (`history.rest_imported_from`).
- When SolidCraft's CLI is not available to name the bodies the converted features make, the features stay in the hidden "Editable history (partial)" component as before.
- Rebuild a body pattern whose seed is a body made by an earlier feature, instead of stopping the history there.
- Keep earlier editable features whose source checkpoints match when a later partial-history feature produces a different body. The final shape remains imported. Based on work by @zorbathut in #1140.
- Keep original geometry when SolidCraft cannot evaluate or measure source solids, instead of showing an unverified rebuild in their place.
- Assemblies, imported parts, and sketch-only parts reuse successful SolidCraft evaluations of unchanged designs, saving repeated opening time while keeping every check and report.
- A cosmetic thread on a revolved cylinder, such as a Fusion cap screw's shank, now also sets the
  face to the thread class's stored diameter, so the revolve and the thread keep their history
  instead of the replay coming out a few percent too large and falling back to geometry.
- A SolidWorks length that the file keeps only as its rounded display text (a 6.35 mm extrude depth shown as 0.25 inch) is now written as the length it holds, not as the bare number read in millimeters, so the rebuilt part no longer fails its parameter check with "D1 differs: source 6.35, replay 0.25".
- Retain symmetric and two-sided extrude drafts on SolidCraft 0.52, preserving independent draft angles on each side.
- Keep sheet extrudes with supported sketch profiles editable as surface extrudes on SolidCraft 0.52.
- Explain empty sketch placeholders in history reports and history notes.
- Keep measured sketch dimensions when a named parameter disagrees with the solved sketch, and explain the mismatch in an informational note.
- Convert sketch-only designs without timeline rows to editable SolidCraft sketches, retaining their parameters.
- An extrude whose profile sketch the source does not hold, and whose body a later feature changes, now stops with the reason: the source stores that body only as the design ends, so neither a stored result nor a profile read from its faces can be proven. It no longer reports "native profiles are not mapped yet" alone.
- Rebuild more of a Fusion component's history when its features name a body by the feature that made it: each component now keeps its features' input and result states.
- Target SolidCraft 0.52 by default again, because evaluating a design in 0.53 is much slower. SolidCraft 0.53 stays supported: choose it with `--solidcraft-version 0.53.0`.
- A found SolidCraft 0.53 is no longer reported as newer than Dutchman knows; without an explicit target Dutchman still writes for 0.52.
- Preserve spline-bounded holes and islands when selected sketch loops have provable clearance.
- A thin ring sketched around a large circle (a 3 mm rim on a 300 mm disc) now extrudes as a ring rather than a solid disc, so the features after it rebuild too.
- When a Fusion thread's record could not be decoded, the history refusal now says so: its designation, size, faces and whether it is cosmetic or modeled are unknown.
- Cosmetic thread size conflicts explain that CADIR lengths require millimeters and point to
  decoder unit conversion when the numeric size disagrees with the designation.
- Update the native decoder to normalize proven fractional, numbered, and matching decimal inch thread sizes;
  decimal nominal sizes without proven units report an unresolved-unit loss.
- Resolve historical cosmetic thread cylinders from their own input snapshot on one earlier named body, and write the Unified form for inch threads.
- Rebuild shape-ended extrudes when the profile sweep first meets one target face, and replay confirms the source checkpoint or final body.
- Keep a named stop for stepped targets, unresolved boundaries, or a result that cannot be verified.
- Keep resolved Fusion face translations and rotations editable as Transform Face on SolidCraft 0.52, when the selected planar or whole cylindrical face is proven on replay. Older targets keep their existing refusal.
- Two-sided extrudes whose sides both lie on one side of the sketch plane now convert.
- Rebuild a two-sided extrude whose side against the sketch normal ends at a face or plane, when its other side is a distance.
- Unified screw threads convert to SolidCraft Thread features with SolidCraft releases that support them.
- An inch Unified thread (UNC, UNF) such as 1/4-20 UNC is written as a Thread feature for SolidCraft 0.50 and newer. Earlier targets keep saying that Unified threads need SolidCraft 0.50 or newer.
- Leave out a sketch whose plane or 3D curves the source does not state, such as a Fusion
  sketch on a non-planar face, instead of stopping the history there; later features that
  use its curves still rebuild.
- A partial history or assembly that SolidCraft checking left unchecked no longer tells you to run again without `--no-verify` when you did not pass it. The note now says what was and was not compared, and suggests a STEP export beside the file.
- Retain the original shape when replay loses small holes, even if volume and area still fall within verification tolerances.
- Keep editable mirror and full-turn revolve histories when SolidCraft splits edges differently but the face and geometry checks agree.

### Assemblies

- A large Fusion archive no longer copies the whole design layer into every component it cuts out: a component keeps the design records of its own features, so a 497-component archive needs a fraction of the memory it did. Components are also cut out of the decoded model directly, not written out as JSON and read back. Converted results are unchanged.
- Convert Fusion assemblies with linked components even when the root design has no geometry. For designs with no geometry of their own, keep unavailable components as empty occurrences and report their missing geometry. Existing assemblies keep their placements.
- A FreeCAD Assembly that links PartDesign Bodies of its own document now converts each linked Body once, at its link's placement, with the Body's own Pad, Pocket and Revolution history mapped and checked like a standalone Body's.
- The document's original Body is no longer placed a second time when a visible Assembly link places it; a hidden or suppressed link, or a Part container, leaves it as stored.
- A linked Body whose features cannot be told from another Body's (a Boolean or a sketch used by two Bodies) is reported with those features named and stays placed as stored; sketches and datums no feature uses are reported too.
- Keep grounded assembly parts fixed at their stored placements when the reader states grounding on CADIR v11 occurrence design states.
- Keep editable Fusion component history when a later Join consumes its output and the file retains that output in an earlier history state.
- A Fusion assembly from a bulk export now places the designs it inserts from the export folder: Dutchman reads the export's `manifest.json`, matches each insertion the file names to a listed design, reads that design's own `.f3d` and places it at the insertion's position. Give it the export folder or its zip, or the single `.f3d` in its folder. A reference that states a version places exactly that version (never the newest in its stead; a version the export moved aside is read from `Older versions/`, a deleted one is reported missing). Designs an assembly actually places are put inside it and not converted again as separate results (a design it lists but doesn't place stays a result; of assemblies that insert each other, the first stays a result and the plan says so), and a rebuilt `.f3z` beside an assembly's `.f3d` is converted instead of the `.f3d`. An insertion the file doesn't name a design for stays reported as missing.
- A Fusion `.f3d` assembly whose components are inserted from other Fusion designs the file doesn't contain now says so: one Dropped loss per missing design and a summary, "N inserted components come from other Fusion designs that this .f3d doesn't contain; convert the whole export folder (or its zip) so the inserted designs come along, or export the assembly as a Fusion Archive (.f3z) from Fusion's File > Export."
- Preserve Fusion source instance order and inserted-holder placements across CADIR identity changes.
- Include independent editable sketches in history reports with links to the features actually written.
- A Fusion archive whose designs include a component that cadmpeg does not say the bodies of no longer converts as one flat import: the other components keep their own bodies and placements, the unattributed component stays as a named empty component, and a Degraded `components` note names it.
- A component the source hides in an assembly that references its parts' own files is now placed hidden, as it already was for components inside one document.
- Find submitted Inventor OldVersions copies when no current part exists, and report their use.
- Explain the leading reasons, with counts, when no assembly placement can be converted.
- Restore missing linked-component warnings for Fusion files read with the updated reader.
- A placed-parts package overlay or part may carry optional `metallic` and `roughness` (0 to 1), written into the body's appearance beside its color as SolidCraft's PBR look. A value out of range refuses that overlay or part by name; without them nothing changes. The fields are in docs/modules.md.
- A placed-parts package overlay may carry an optional `thickness` (0 to 1 mm). With it the overlay becomes closed solids, one prism for each area with its holes, extruded from `z` up for a top overlay and down for a bottom one, instead of a zero-thickness sheet. A thickness out of range refuses that overlay by name, and an overlay that would pass the package's 250,000-face cap is drawn as a sheet with a note. The field is in docs/modules.md.
- Dutchman reads a placed-parts package from an optional module: STEP files placed by name with a 3 x 4 transform, plus flat overlays (copper, silkscreen) drawn as colored sheet faces with holes on the part they name. A missing or unreadable file, an escaping file name and a bad overlay area are reported by name and the rest converts. The package format is in docs/modules.md.
- Parts with saved positions stay in place when a joint to the design root picks them through
  a containing component.
- A SolidWorks or FreeCAD assembly given by its bare file name (`dutchman convert top.SLDASM` in its own folder) finds its part files beside it again, instead of stopping with "none of the assembly's parts could be found or read"; that message now names the first parts it looked for.
- Keep SolidWorks assemblies' root component and their parts' stored placements with the updated CAD reader.
- A component the source suppresses is now placed hidden in the converted assembly instead of shown. It stays in the design at its position, and the report names it.
- SolidWorks assembly occurrences now use their requested configuration’s bodies when membership is resolved, with separate components for different configurations.
- Unresolved configurations keep the saved geometry and name the requested state in the fallback note.

### Desktop app

- Keep the plugin dialog's Dutchman version in sync with the built release.
- Show Onshape snapshots with Fetch again; Sync keeps local files up to date without spending Onshape calls automatically.
- Close the Sync folder picker after Start and notify that the folder is being kept up to date.
- Start the installed Sync helper when turning on the app’s folder switch.
- Preserve existing designs during Sync startup and honor Auto-update before preparing new sources.
- See designs in folder tables with colored status badges and manual update controls in Dutchman Sync.
- Follow conversion stage progress in the resizable Sync window.
- The Inventor project folder choice moved into Advanced as a labeled row, and the SolidCraft version in the header has the same text color as the other header buttons.
- The window is now three numbered steps: 1. Add your designs, 2. Choose where to save them, 3. Pick how to convert them.
- Adding designs is grouped by source (From this computer, From a link, From Onshape), the link field and Add link share a row, and Clear sits under the list of added designs.
- Save to shows the output folder with its start and end when it is long, and the conversion options put each label before its control: Preset, Advanced, Output format, Existing files, Checks.
- The header's buttons (Settings, the SolidCraft version, Update, Donate, Discord) share one shape and height, with the theme choices and Report a problem on the same line.
- The header has Donate and Discord buttons beside Settings; each opens its page in your browser and can be hidden with its own checkbox in Settings.
- The main window now ends with one quiet line, "Dutchman is in active development and provided as is. Keep a copy of your designs somewhere else, just in case.", and a "More" link to a short docs section on how Dutchman treats your files.
- Keep Ask AI, Copy, and Close actions working when a temporary status message disappears.
- Show converted circuit boards with a contents summary and omit the feature-history warning and matching STEP action.
- Shorten the Circuit boards control label to Part bodies.
- Show "Review and send report" beside "File a GitHub issue" in "Is there a problem? Is something missing?", greyed out with "Available when this file finishes" until the file has finished, instead of hiding it under "More".
- Rename the "GitHub issue" link to a "File a GitHub issue ↗" button styled like "Review and send report".
- The update window and Settings > Updates list the CAD Lifeboat app, with its own version and release notes, when it is installed; Update installs its release after checking it against the published checksum.
- Review app, module and CAD Lifeboat updates together, after active work finishes.
- Check the Electronics module automatically with the same update switch as Dutchman.
- Review release summaries and update or skip each source directly in Settings.
- Add files now lists every format Dutchman opens, including KiCad and Altium boards.
- A drawing file whose sheets are not read yet is labeled "Not supported yet" in the warning color instead of "Failed", and the summary counts it as "not supported yet" rather than failed. Its card says one thing, that the drawing is recognized but reading its sheets isn't supported yet, in the design list and on the result.
- The card of such a drawing no longer offers "Add matching STEP"; its help step asks for a PDF or DXF export of the same drawing.
- The help panel of a drawing whose sheets are not read yet says "Dutchman doesn't read Inventor drawings yet. Sending it helps us build that:", naming the app from the file's format, instead of the line for a file that opens in its own app.
- A file dropped on the window while a conversion runs now joins the list (Convert it when the current one ends), and a dropped link starts after it; before, the drop was ignored.
- Find companion modules in a per-user folder that survives updates, and show the electronics module location in Settings.
- Add "Export from Fusion…" on Windows and macOS: list your Fusion designs through the Fusion exporter, pick them in a searchable hub, project, folder and design list, follow the export with a Stop button, and convert the finished folder. Failed designs are counted and can be retried, and every reason an export can fail is explained in plain words.
  It waits for Fusion while a list or an export runs and gives up with a plain message after a minute without Fusion, with Stop waiting to leave sooner.
- Installing or upgrading the Fusion exporter no longer deletes the old FusionBulkExport folder. It is kept as FusionBulkExport.previous-<version> (the two newest are kept), the same version is not reinstalled unless you choose Repair, and a development copy is left alone unless you confirm.
- Export from Fusion installs Fusion Bulk Export 0.4.1, which records each design's up axis.
- Export from Fusion: Dutchman finds the Fusion exporter add-in running in your Fusion, shows "Fusion is busy" while Fusion is occupied with a large design, and keeps waiting for it.
- When the exporter is not found on Windows or macOS, one button, "Install the Fusion exporter", downloads the pinned release, checks its SHA-256, puts it in Fusion's Add-Ins folder, and shows the steps to switch it on once in Fusion.
- If the exporter download is not available (not published yet, or the server answers with an error), the install says so in plain words and points to the project page instead of showing a raw error.
- Export from Fusion now goes through the CAD Lifeboat app: when the Fusion add-in is missing, the window offers **Install CAD Lifeboat** (it sets up the Fusion add-in), which downloads the installer from the app's latest release, checks it against the published checksums, runs it, and opens the app. When the app is installed, the window offers **Open CAD Lifeboat**.
- Dutchman no longer installs the Fusion exporter itself. An exporter you installed by hand keeps working for exports.
- On macOS, Show in folder selects the output in Finder with `open -R`.
- Keep the drop hint separated from the design buttons while preserving room above the desktop footer.
- In the window header, the app's logo now shares the title's line at every window width, instead of drifting above or below it.
- The version number now sits on the same line as the name in the app header, in a smaller muted type.
- The window now opens in the two-column layout (inputs on the left, **Results** on the right) at 1280 by 800 points, or 90% of a smaller screen. A window left at the old 760 by 680 default by an earlier version opens at the new size once; a size you choose afterwards is kept.
- On macOS, replaced files go to the Trash without asking for Finder access; an adjacent backup is kept if that fails.
- A conversion that is incomplete because linked components aren't in the file now says so, with the fix, in its report and in the message sent to support. It no longer reads "Error: unknown" or "the conversion stopped at the input stage and gave no reason".
- Check for electronics module updates in Settings and install newer compatible releases into your modules folder.
- Use the newer bundled or per-user electronics module, keep the bundled copy on a version tie, and report copies that cannot answer info.
- Converting never replaces an existing file; the new design gets a numbered name (`part (2).sc`). `--replace` and the "Replace designs already in the output folder" setting (off by default) turn the old behavior back on.
- A pasted Onshape link now names its row, fetched bundle and converted file after your design,
  such as "Bracket - Part Studio 1", instead of the link's element ID.
- While an Onshape link is fetched, the Results card counts the API calls as they are sent,
  for example "Fetching from Onshape: 12 of about 51 API calls". The estimate appears once
  the feature list is read.
- Starting Dutchman no longer reads your Onshape keys from the Keychain (or other credential store), so macOS no longer asks for permission at launch. Dutchman reads them only when you use Onshape (Connect Onshape, an Onshape link or a fetch), and then says why in the window. The "Onshape connected ✓" button comes from a flag in the app's settings, not from the keys.
- Save a Part Studio's captured STEP directly from its Onshape result card without extra API calls.
- Optionally fetch a placed assembly STEP alongside Onshape bundles, with the extra API cost shown before fetching.
- Open in SolidCraft now opens the SolidCraft release the version pill shows, not the system's default app, when you chose a `solidcraft-cli`. A command-line-only install says so instead of opening another release, and the system default is used (and named in the status line) only when nothing was chosen.
- The plugin now declares its 2 GiB memory limit and a 16 MiB stack itself, so web browsers
  enforce the same ceiling as SolidCraft's desktop app.
- The SolidCraft plugin now works without changing Max plugin fuel; very large designs open in the Dutchman app instead.
- When the SolidCraft plugin cannot convert a file, its message now carries the full failure
  report, the same `dutchman.convert/1` report the Dutchman app writes to `<name>.failed.json`,
  with its reason codes, and says how to get that file from the app. SolidCraft gives a plugin
  no clipboard or file to write, so the report travels in the message text.
- An Inventor or SolidWorks assembly is no longer refused for the size of its own file, which
  only lists parts. The plugin counts the parts it reads and refuses before reading one that
  would not fit, in one line that names the limit, what the design needs, and what the plugin
  has, and points to the Dutchman app.
- The SolidCraft plugin asks for the file first, so the options that follow are the ones for
  that file, and File > Open and drag-and-drop go straight to them. A new **Folder with the
  parts** field lets you pick the folder that holds an assembly's parts, such as a Fusion
  export folder, for that one file. SolidCraft grants read access to it only when you pick it.
- The plugin remembers your last Keep editable history, Up axis, and Include hidden bodies
  choices in SolidCraft's per-user settings and offers them as the defaults for the next file.
  A conversion that fails keeps the earlier choices.
- This plugin needs a SolidCraft release that includes plugin importer support. Older
  SolidCraft releases refuse it at install and say which capability is missing.
- An Inventor or SolidWorks assembly whose stored part paths go through a hidden folder, such as
  a synced drive's `.shortcut-targets-by-id`, opens in the SolidCraft plugin: the plugin finds
  each part beside the assembly instead of stopping on SolidCraft's refusal of hidden names.
- SolidCraft plugin: opening an Inventor or SolidWorks assembly without the input-folder grant now stops before reading anything and says which grant is missing and what it is for. The plugin guide lists the first-run settings (fuel, memory, folder) in one table.
- SolidCraft plugin: opening a Fusion design with design history no longer stops with "wasm trap: unreachable instruction". The Fusion reader started threads, which the plugin's WebAssembly build does not have; it now runs those steps one after another there and gives the same result. If the plugin ever stops on an internal error again, SolidCraft's log names the cause.
- The SolidCraft plugin reads SolidCraft's own fuel, time and memory limits instead of assuming 100 billion steps and five minutes, so on SolidCraft 0.53 only a design too big for 4 GiB is sent to the Dutchman app. It needs SolidCraft 0.52.0 or newer.
- The SolidCraft plugin installs again: Onshape bundles are registered as `.onshapebundle`, because SolidCraft refuses a hyphen in an extension. Dutchman reads `.onshapebundle` and `.onshape-bundle` alike.
- The SolidCraft plugin remembers Keep editable history, Up axis, and Include hidden bodies
  separately for Fusion, Inventor, SolidWorks, and FreeCAD files, and offers the choices for
  the format of the file you pick. A format you have not imported yet gets your latest choices.
- The **Folder with the parts** field appears only for files that can have parts: `.iam`,
  `.sldasm`, `.f3d`, and `.f3z`.
- SolidCraft plugin: on SolidCraft 0.48 the operations panel shows how far a conversion has
  got, through the parts of an assembly and the check of the rebuilt history, and Cancel stops
  it between steps. Older SolidCraft versions convert as before.
- Show job and current assembly progress beside the current feature in desktop cards and CLI output.
- Stop offering SolidCraft 0.53 to people on 0.52. While Dutchman's default SolidCraft (0.52) is older than the newest supported release, Settings > Updates shows "Up to date (0.52 is the recommended version)" for 0.52 at any patch and offers no update. An older SolidCraft is offered 0.52, and 0.53 shows as up to date.
- Open a design from SolidCraft with `from-solidcraft` to check its source, revisit conversion options or report a problem.
- Keep the SolidCraft handoff focused in a dismissible modal and show source save and conversion times.
- Group Settings into Updates and Header buttons, and show the available electronics module version before its update button.
- Settings > Updates names the app and version in its status line ("Dutchman 0.4.0 is up to date."), gives the electronics module its own sub-heading with space above it, and no longer changes size as update results appear.
- The Settings button shows a small dot when a newer electronics module is waiting. With automatic update checks on, the module is checked once per start along with the app.
- The output folder now lists the designs whose source file changed since they were converted, under "Changed since last convert", with the program each comes from and "Source changed" or "Source missing". It looks when the output folder changes, after a run, and when you press Refresh. "Re-convert changed" converts each changed source again with the options its link record holds and shows a card for it; a design that fails keeps its previous `.sc`.
- Add Dutchman Sync, a small tray (menu bar) program with its own launcher entry that keeps converted designs up to date: Pause, Add folder, Open Dutchman and Quit in its menu, a first-run window to choose a source and an output folder, desktop notifications when a design is updated or an update fails, an optional start at login, and one running copy. It shares one state file with the app.
- Pausing or resuming Dutchman Sync no longer gets lost on Windows when another program briefly holds Sync's settings file; Sync tries again, and if it still can't save, the menu shows the state Sync is really in.
- Keep Sync failure reports in Dutchman's settings folder, write them atomically, and remove them after a successful update.
- Align the Sync window's Action heading with its buttons.
- Keep the changed-design list and report actions inside the scrolling choices column above the footer, including with taller desktop fonts.
- Share Sync pause, login and folder settings between the app and helper, and refresh the app switch after helper Quit.
- Show the folder switch when Dutchman Sync is installed beside the app or on PATH, and fit report actions above the default window footer.
- Document absolute source paths across Windows drives.
- Match Sync folders by the folder they name, so the "Keep this folder up to date" switch turns on when the output folder is reached through a symbolic link.
- On Windows, Dutchman Sync's notifications now come from "Dutchman Sync" instead of "Windows PowerShell", so Windows' notification settings can be set for it, and no terminal window opens over your work.
- Keeping a tscircuit board up to date now watches every file the board is built from, not only
  the file you chose. Dutchman records the module's `source_inputs` (the entry, local imports,
  package, tsconfig and lock files, or the saved `circuit.json` in follow-build mode) in the link
  record, and Sync, `dutchman sync` and the app's changed list count the design as changed when
  any of them is edited or goes missing. The app says "Input file changed" or "Input file
  missing" and names the file. Other formats are checked as before.
- The in-app update no longer hangs behind a firewall that blocks GitHub: the release check and the Windows and AppImage downloads stop after 15 seconds for the lookup plus 15 per connection attempt, or 30 seconds without data (the check also after 20 seconds in total), says so plainly, leaves the installed version untouched and links to the manual download.
- Dutchman can be closed while an update is still downloading; before, the window refused to close and had to be killed.
- Update now only replaces an AppImage when this Dutchman is running from it. An AppImage path inherited from another app's terminal is ignored, so Dutchman offers the download instead.
- The portable Windows update only moves and deletes the files Dutchman's own package lists, parks the old ones as `.dutchman-old`, and keeps a list of them so your own `.old` files and `docs` or `skills` folders are left alone.
- Ask once, at first start, whether to send daily counts of conversion formats and outcomes. It
  is off unless you choose **Send daily conversion counts**, and Dutchman never sends files,
  file names, paths or design content. Review what would be sent, or turn it off, in Settings >
  Privacy. See [Privacy and network traffic](docs/privacy.md).

### Command line and install

- `convert-all` now schedules a batch middle-out: the largest files start first (assemblies and multi-document archives ahead of the rest), and each file starts only when its predicted memory fits the memory free now, so small files fill the gaps around big ones and big ones no longer run together out of memory. Reports, the journal and printed lines stay in input order; `--jobs` still caps how many run at once, and `--jobs 1` is unchanged.
- The electronics module is included in every download, so circuit boards convert with nothing extra to install.
- `convert-all` now finds the same-name STEP export beside each file you pass by name (for example `hole-1.SLDPRT` and `hole-1.STEP`, in any letter case), as it already did for folders. The summary counts those STEP files, and a STEP file you pass along with its native file is not converted twice.
- `convert-all --journal FILE`, and `--report-anon FILE` and `--report-key FILE` on `convert` and `convert-all`, make the folder they go in when it does not exist yet, so a journal inside a new `--out-dir` no longer stops the run before it starts.
- Every conversion that writes a design now also writes `<design>.link.json` beside it, naming the source file it was converted from, the SHA-256 of the source and of the design, and the options used, so a later run can tell that the source changed. `--no-link-record` (MCP `link_record: false`, and a checkbox in the desktop app) writes none; see "Link records" in docs/command-line.md.
- A conversion never replaces a design whose name differs from the output name only in Unicode normalization or letter case (an accented name typed one way and saved the other, `Part.sc` and `part.sc`): macOS and Windows treat those as one file, so the output takes the next free `name (2).sc` on every system, and two files in one batch with such names get different outputs.
- The Onshape fetch now says what it will cost before it spends it. It lists the document, which costs at most three calls, and estimates the calls the whole fetch needs; Onshape's Free plan allows 2,500 API calls a year. Above 50 estimated calls the command line asks y/N on a terminal and otherwise stops unless you pass `--yes` or an explicit `--max-calls N`; the MCP tool never prompts and returns the estimate with `onshape/approval` so the calling agent can ask its user. Cached replies cost no call and are not counted.
- Without `--max-calls` (or `max_calls` in the MCP tool), the limit after that go grows with the document's Part Studios, assemblies and parts, up to a ceiling of 2000 calls; `--max-calls N` is a hard ceiling nothing goes past.
- In the app, a fetch above 50 estimated calls asks "This document needs about N of your yearly Onshape API calls (2,500 on Free plans). Continue?" with Continue and Cancel. A fetch that stops at the request limit is shown as Stopped, not Failed: the Results card says how many calls were made and about how many more are needed and offers only Continue fetching, which asks the same way and carries on from the replies already fetched; the footer reads "0 converted, 1 stopped". The question appears centerd over the app window. Other fetch errors, and a crash during the fetch, end the job with a message too.
- A stopped Onshape fetch keeps every reply it received. Fetch the same link again, even after a restart or on another day, and only the missing calls are sent: a fetch that stopped one call short finishes with one call.
- The Stop button now works while an Onshape link is fetching. The fetch ends before its next call and keeps what it fetched; the Results card offers Continue fetching.
- A release candidate now calls itself `X.Y.Z-rc.N` in `dutchman --version`, the desktop app, its reports and the update check, instead of the final `X.Y.Z`, so a tester on a candidate is offered the final release. Update checks order versions by semver with pre-releases (`0.2.0-rc.1 < 0.2.0-rc.2 < 0.2.0 < 0.2.1`); final builds are never offered a candidate. Final and source builds are unchanged.
- A `latest-release` branch now points at the newest published release, so a Nix flake input or a `cargo install --git ... --branch latest-release` follows releases instead of `main`.
- Build the SolidCraft plugin package during the release, from the release tag's own commit, so every release attaches it.
- Every design Dutchman writes carries a "made by Dutchman" record (its version, the source file's name and checksum, and the options). A new conversion replaces a design made from the same file and unchanged since; any other file is kept and the new design is numbered. `--replace` replaces any file, sending it to the trash.
- SolidCraft 0.46 is the newest version Dutchman writes for; designs still open in 0.18.2 and later.
- The Docker image that checks histories bundles SolidCraft 0.46.2.
- SolidCraft 0.47 is the newest version Dutchman writes for; designs still open in 0.18.2 and later.
- The Docker image that checks histories bundles SolidCraft 0.47.0.
- SolidCraft 0.48 is the newest version Dutchman writes for; designs still open in 0.18.2 and later.
- The Docker image that checks histories bundles SolidCraft 0.48.1.
- SolidCraft 0.49 is the newest version Dutchman writes for; designs still open in 0.18.2 and later.
- The Docker image that checks histories bundles SolidCraft 0.49.0.
- SolidCraft 0.50 is the newest version Dutchman writes for; designs still open in 0.18.2 and later.
- The Docker image that checks histories bundles SolidCraft 0.50.0.
- Recognize SolidCraft 0.51 as the newest known target, without a newer-version notice for 0.51 patches.
- Keep designs opening in SolidCraft 0.18.2 and newer.
- Recognize SolidCraft 0.53 as a supported target, keeping earlier targets and existing writer checks.
- Keep evaluator command scripts working with SolidCraft 0.53’s file-extension check.
- `DUTCHMAN_SOLIDCRAFT_SEARCH=none` makes Dutchman use only `SOLIDCRAFT_CLI`, never a SolidCraft on `PATH` or one installed on the machine, so scripts behave the same everywhere.
- `dutchman sync FOLDER` converts a design again when its source file changed, using the
  options in the link record beside it, and replaces the `.sc` in place; a failed conversion
  keeps the previous design. `dutchman sync FOLDER --watch` keeps running and converts a source
  once a save has settled. Both print one line per design, or `--json` events. The link record
  now also holds the project and search folders and, in release builds, the commit.
- A design is stood up (+Y becomes +Z) by default when its source states that it is Y-up, as a Fusion export's manifest now does. Z-up designs and designs whose up axis is unknown keep their axes. `--stand-up` always rotates, `--keep-axes` (also `--no-stand-up`) never does, and the app and the plugin's `up_axis` option offer the same three choices. The report says which up axis was found, where it came from and what was done.
- Dutchman starts on a fresh Windows without installing the Visual C++ runtime first.

### Reports

- Machine-readable names use American spelling: `replay.center`, `recognized, not read yet`, `neighbors` (MCP argument and report scope), `canceled` (status and reason) and `fillet-overflows-neighboring-face`. Dutchman writes the new names and still accepts the old spelling when it reads them (MCP arguments, report scopes, Fusion exporter status files). Scripts that match the old text should match the new one.
- Choose a circuit board 3D models folder in the desktop app or with `--models-dir`.
- Show model sources and missing references reported by recent electronics modules.
- Changes a default: Part bodies now uses From file to keep the board’s models, filling only missing ones with stand-ins. Previously Standard selected Dutchman packages; restore it with Part bodies: Standard or `--board-bodies standard`.
- The counts-only report (`--report-counts --report-anon`) now counts the Inventor release each file was saved with (`inventor_2016` to `inventor_2027`, `inventor_older`, `inventor_newer`). Other formats stay `unknown`.
- `dutchman convert --json` reports `source_version` for an Inventor file: the saving application's version as `major.minor.revision`, read from the file's own numbers.
- A file that fails in a batch always says what stopped it, with its stage, kind, reason code and a one-line message in the report and `failed.json`: a converter killed by a signal (signal 9 says it was likely out of memory), a panic with its message, an exit with no report, an archive design that could not be read, and an error that came back with no text. A panic in one file no longer ends the whole batch.
- An assembly with parts that could not be placed now carries a `reason` saying so, instead of a bare failed result.
- A FreeCAD file that already had errors in FreeCAD (features that failed to recompute) now says so in the report: "This file already had errors in FreeCAD before converting: ...", kept apart from what Dutchman itself left out.
- The JSON report gains a `source_errors` field listing those features.
- Report CAM setups, toolpaths and embedded tools left out of Fusion design conversion, with decoded record counts.
- Fusion notes about an unreadable saved configuration or sketch dimensions now lead with a plain sentence: the converted design may include bodies from other configurations, or be missing some sketch dimensions you can add again in SolidCraft.
- Import notes lead with one plain sentence about what is missing or different and what to do, in the desktop app, the command line and the SolidCraft plugin's report. Notes that change nothing you see (records STEP has no place for, a placement statistic or any other count of nothing) are left out of the result card, including its **Details**, and are only in **Save the full log…**, behind `--verbose` on the command line, and in the JSON report, which also gains a `summary` sentence and `shown_by_default` on each note. **Details** in the app holds the raw code and message of the notes the card lists.
- Say "bodies", not "bodys", when a feature stops at bodies from an earlier history state.
- A converted circuit board no longer lists a note for every STEP record kept as it is, every edge tolerance STEP has no place for, or every timeline folder: they change nothing you see, so they stay out of the result card and are only in **Save the full log…**, behind `--verbose`, and in the JSON report.
- Report unresolved SolidWorks profiles accurately in inspection and contents reports.
- Report unreadable local component positions in single designs as unplaced, with partial verification and `ok: false`.
- Count decoded bodies left out because no written component occurrence contains them.

### cadmpeg

- Convert SolidWorks assemblies and group their referenced parts in projects without a duplicate document root.
- Keep independent Fusion archive members checkable during minimum-reproduction inspection.
- Refuse an assembly that places components inside a component it does not place, instead of leaving them out, and report an unresolved linked component as left out instead of failing the whole conversion.
- Keep the history of a Fusion root component that cadmpeg states without an owner, and no longer list a SolidWorks assembly as its own reference.
- Keep a suppressed insertion of a shared sub-assembly apart from one that shows the same component.
- Update the bundled cadmpeg to a newer main. Fusion designs read more of their history: Combine operand bodies, Base Feature scopes, renamed features, legacy blind Cuts, more Chamfer and Fillet edge forms, and the current position of a component placed through a legacy path.
- A body's own appearance now wins over its material's, and an appearance bound to an occurrence is reported as left out instead of failing to read.
- Restore the native profiles of two-sided Fusion hinge extrusions.
- Some Fusion assemblies lose editable history or cannot be converted with this candidate reader; keep the pin move on hold until its scope checks are resolved.
- Update the native CAD reader, including Fusion assembly ownership and thread history fixes.
- Preserve the source sketch label spacing supplied by the updated reader.
- Update the native CAD reader and restore counts of Fusion CAM records omitted from design conversion.
- Ignore encoder-generated SolidWorks Keywords summaries instead of presenting them as native feature history.
- Move the bundled cadmpeg to its upstream main branch, which adds the Alibre reader, deeper Onshape reading, more Inventor support and a wasm-safe threading shim.
- Keep the document root of a Fusion archive member inside its component, so placements stay where the file puts them.
- Read a derived Onshape studio whose reference records are refused as stored geometry with a combine, instead of as a native feature.
- Keep isolated bodies and component geometry checkable when their document root is outside the selection.
- Keep Fusion and FreeCAD assemblies as component trees when child definitions are shared.
- Keep SolidWorks project parts grouped under the assemblies that use them.
- Keep FreeCAD assembly joints when the source uses definition-owned components.
- Update the Fusion reader to the cadmpeg fork stack named dutchman-pin-2026-11-29b with restored native hinge profiles.
- Keep fixture-score reports working with a cadmpeg fork pin.
- Some Fusion assemblies lose editable history or are refused by this candidate reader.

### Docs

- Add AGENTS.md: how an AI agent builds, tests and opens a pull request for Dutchman.
- Use American English throughout the app, command line, reports and guides (color, center, behavior, recognized, canceled), and check it in CI.
- The /claim bot now refuses `/claim` on a "master" issue that tracks a whole program, and lists its open sub-issues to claim instead.
- Issue claims are paused: open a pull request whenever you're ready. The claim bot is switched off.
- Add a "Where to start" section for contributors, pointing at parent issues such as Solid Edge support, and let the problem form take a small shareable repro with its STEP export.
- Add the FreeCAD add-on to the README and a new page, docs/freecad-addon.md: what it does and how to install it from its repository with the Addon Manager.
- CONTRIBUTING lists the Onshape parent issue, and an agent guide for Onshape issues joins the
  SolidWorks and Solid Edge guides.
- CONTRIBUTING lists the parent issue for each CAD program, with a block to paste into an AI
  agent, and the README links to it.
- The install guide says how to get the electronics module for circuit boards.
- The diagnosis window's text now comes from translation catalogs; [docs/translations.md](docs/translations.md) explains how to add a string or a translation.
- The **Check a folder** page's text now comes from translation catalogs, and
  [docs/translations.md](docs/translations.md) explains strings with placeholders.
- The reasons **Export from Fusion** gives when an export or design list stops now come from
  translation catalogs too; [docs/translations.md](docs/translations.md) lists them.
- The **Export from Fusion** window's design list, progress, and buttons now come from
  translation catalogs too; [docs/translations.md](docs/translations.md) lists them.
- The errors shown when a pasted or dropped download link can't be fetched now come from
  translation catalogs too; [docs/translations.md](docs/translations.md) lists them.
- The Electronics module's version line and buttons in Settings now come from translation
  catalogs too; [docs/translations.md](docs/translations.md) lists them.
- The **Is there a problem? Is something missing?** panel's headings, notes and buttons now come
  from translation catalogs too; [docs/translations.md](docs/translations.md) lists them.
- The problem report review's text (**Send a problem report**) now comes from translation
  catalogs too; [docs/translations.md](docs/translations.md) lists it.
- The install guide's download links and commands point at the releases page again, instead of
  a page that doesn't exist.
- Claim work with `/claim`, open a rough draft within 24 hours, and get reminders before a claim lapses after five idle days; review, dependencies and maintainer claims stay protected.
- Continue lapsed work from its open pull request while crediting the original author with a `Co-authored-by:` trailer.
- Keep claims visible when GitHub cannot assign the contributor, and resolve competing pull requests and concurrent assignments.
- Track maintainer assignments as issue claims, with draft reminders and deadlines measured from assignment; quietly release claims when the claimant is unassigned.
- The Onshape guide has a "Before you fetch" section: you need Onshape API keys, which accounts can make them, the yearly API call allowance for each Onshape plan, what a fetch costs (about 11 calls for a small Part Studio), and how to cap it with `--max-calls`.
- The `latest-release` branch moves to each newer release, even when the release it held was
  tagged on a release branch: it stayed on 0.3.0 when 0.4.0 was published.
- A new Solid Edge page says what Dutchman does with Solid Edge files today: drawings (`.dft`) are recognized but not read yet, and parts, sheet-metal parts and assemblies aren't recognized until cadmpeg's Solid Edge codec lands. It links the issue for each step.
- Add a SolidWorks contributor guide (`docs/agents/solidworks.md`) and agent skill for the SolidWorks
  support issues ([#866](https://github.com/dutchman-cad/dutchman/issues/866)).
- The SolidWorks page and the formats table say what converts from SolidWorks today: feature
  history stays editable up to the first feature that doesn't map yet, and each remaining
  blocker links its issue.
- Known issue: Windows 11 Smart App Control blocks the unsigned Windows installer and programs, with no Run anyway button. The install guide says how to get past it ([Windows first run](docs/install.md#smart-app-control)).
- Add the listing file for the SolidCraft Workshop (`solidcraft-workshop.json`) and a check that its version, minimum SolidCraft version and plugin file name match the release.
- Add a cover picture to the SolidCraft Workshop listing.
- Compare saved designs containing only root bodies in release geometry checks, with
  synthetic tests that reject a body that is 55 mm too short.

## 0.3.0 (2026-11-20)

### Known issues

- Some Fusion assemblies, for example ones whose parts are linked inside the archive, now report
  "N parts couldn't be placed" instead of quietly placing them at the origin; reading those
  positions is next ([dutchman-cad/dutchman#858](https://github.com/dutchman-cad/dutchman/issues/858),
  [cadmpeg/cadmpeg#1880](https://github.com/cadmpeg/cadmpeg/issues/1880)).
- A kept feature can replay from the wrong sketch region and still be counted as kept; the final
  shape is unaffected, because it comes from the source design
  ([dutchman-cad/dutchman#489](https://github.com/dutchman-cad/dutchman/issues/489)).
- Some large Fusion `.f3d` designs reach the 900 s limit for one file while being read
  ([dutchman-cad/dutchman#604](https://github.com/dutchman-cad/dutchman/issues/604)).

### Formats

- Open Fusion, Inventor, SolidWorks and FreeCAD files straight from SolidCraft with the Dutchman plugin, keeping editable history.
- See what could not be carried over in SolidCraft's Import report, one plain line per kind of loss ("Parts of the file kept as-is", "Sketches carried over with changes").
- The plugin checks the editable history in SolidCraft itself, so a history that matches the original geometry opens as the visible model.
- A Fusion design whose only bodies are meshes without a mesh-import feature, such as a
  mesh-workspace design, now says how many mesh bodies it has and that Dutchman does not convert
  meshes yet. Convert the meshes to solids in Fusion and save a new copy.
- Siemens NX parts (`.prt`) now convert their geometry, as solids and surfaces SolidCraft
  can import; feature history is not carried yet.
- Convert offline Onshape Part Studio bundles, keeping editable sketches and supported solid features.
- Preserve the final STEP shape with named losses when a feature or selection is not supported yet.
- Refuse bundles marked inconsistent, while continuing to read older v1 bundles.
- Stand up keeps placed components, hidden bodies, and checked editable fillets intact.
- Input-folder failures stop plugin conversion before a partial design is written; requested
  part positions also apply inside external assemblies.
- Large plugin reports show dropped and degraded losses first and say explicitly when details
  are shortened.
- A Fusion design whose only bodies are meshes that could not be read now says that it holds
  only mesh bodies and that Dutchman does not convert meshes yet, instead of "no geometry could
  be read". Convert the meshes to solids in Fusion and save a new copy.

### History

- A Fusion Base Feature whose body later features change (an offset face, a fillet, a deleted
  face) now keeps its editable history: Dutchman imports the body as it stood when the Base
  Feature ended and rebuilds the later features on it.
- Keep circular rims editable as fillets and equal-setback chamfers when targeting
  SolidCraft 0.44.1 or newer, including rims rebuilt with a different seam or several edges.
- Keep the selected SolidCraft patch release when converting, so feature checks and file
  extensions follow `--solidcraft-version`.
- Require exact source circle geometry and select rims only on their original body, so
  elliptical edges and coincident rims on another body cannot receive the wrong blend.
- Keep captured Derived body booleans editable alongside selections named by earlier features and their input states.
- Fillets and chamfers on a full circle, such as the rim of a hole or a pin, keep editable
  history when targeting SolidCraft 0.44.1 or newer, including unequal chamfers when the
  source shape proves their face order.
- Preserve clockwise sketch arcs, rounded corners and slot boundaries when rebuilding
  editable history, including sketches on reversed planes.
- Keep editable contour flanges made from an open sketch chain, including their thickness,
  bend radius and supplied K-factor.
- Parameter expressions with a degree sign (118°) keep their expression.
- Keep decoded 3D sketch dimensions, joins, axis directions and endpoint tangencies when
  targeting SolidCraft 0.44 or newer, without adding relations from endpoint proximity.
- Convert selected planar loops from 3D sketches into extrudes when the source body check confirms the result.
- Keep large 3D sketch relation lookups efficient and refuse planar profile copies that exceed the constraint budget.
- Fusion Copy/Paste Bodies into another component keeps its editable history when cadmpeg reads it
  as a paste: the copies are imported where the paste stands in the timeline, under Fusion's name.
- Fusion bodies that are mirrored and then removed keep editable history: the mirror and the
  Remove step rebuild instead of falling back to the imported shape.
- A Fusion mirror of the design's only body keeps editable history, and joins its copy to that
  body when Fusion did.
- Symmetric Fusion patterns, with copies on both sides of the original, rebuild in place.
- Keep editable holes on proven planar faces with rounded corners or existing circular holes.
- A hole drilled into a face of a box primitive now converts to a SolidCraft hole instead of being refused.
- Tapped blind holes keep their thread length, and left-hand threads their hand, for
  SolidCraft 0.40 and newer; SolidCraft 0.43 and newer also keep an ISO tolerance class.
- Keep editable attached plates and their bends on L-shaped and notched sheet-metal bases
  when the actual attachment edge can be proven.
- Preserve rectangular attached plates when their sketch coordinates are far from the origin.
- An extrude whose sketch profile Fusion does not record is now kept when exactly one region of
  its sketch, rebuilt in SolidCraft, matches the original. Incomplete measurements, unproven
  region selections, a tie or no match keep it out.
- The last fillet or chamfer of a part is kept the same way when its edges cannot be found
  exactly on the rebuilt body.
- The JSON report marks such features `inferred`, never exact, with what they were measured
  against.
- Keep selected bodies for more extrude joins, cuts and intersections on SolidCraft 0.44, at the final body-building feature when the source geometry confirms them.
- Keep names for consumed boolean tools on SolidCraft 0.44 only when the source retains their producer’s unambiguous history body or a complete replay matches the source; otherwise stop editable history at the later selection.
- Keep editable features that select narrow profile regions, such as small belt tooth gaps, when their boundaries prove a unique interior point.
- Refuse narrow profile picks when merging sketch points could move a boundary past the pick.
- Keep a complete extrusion profile when another feature selects a region that unused curves, such as a notch drawn from the profile's edge, cut out of it. SolidCraft used to refuse the extrude ("unknown complete source profile").
- Keep final Onshape geometry with a specific loss when thin walls, attachment frames, next-face extents or required hole facts are unresolved.
- Refuse ambiguous regions, malformed options and stale variable bindings before they can change an editable result.
- Read complete dimensioned arithmetic and bound bundle JSON and history in one resource session.
- Convert Onshape holes whose scope names the body's creator after an earlier hole modified it, while retaining checks against contradictory selections.
- Keep Onshape feature dependencies in operand order, with named losses when producer, scope or wall-side evidence is missing.
- Preserve finite thread depth in through bores and complete midpoint relations within the selected resource budget.
- Continue converting supported records when one feature, sketch, body or bundle member cannot be read.
- Keep captured Onshape Derived Part Studios linked to local SolidCraft designs, with following body booleans editable.
- Check each referenced studio at its own pinned version; report missing Boolean choices while continuing conversion.
- Safely share identical companion designs between parallel conversions while preserving edited companions.
- Explain which custom Onshape feature stops history and why its frozen shape cannot be proved, while keeping the final shape.
- Keep Onshape ellipses, repeated trimmed regions, blends, revolve axes and holes editable, and thin walls editable when their stored controls and body selections resolve.
- Carry symmetric extrudes and variable expressions with their units; convert sketch-only and multi-part Part Studios with part names and colors.
- Prove up-to-next extents from stored input faces and region holes from closed boundaries; keep the final shape with a named loss when required data is missing.
- Keep default-plane sketches and explicit sketch-region extrudes editable when Onshape bundles use compressed REST queries.
- Keep face-attached Onshape sketches editable when their saved placement is complete, including at the start of a history.
- Keep the final shape with a named loss when a saved placement is missing, malformed or contradicts its support plane.
- Onshape sketch points coincident with the Origin, and Midpoint relations, now come across
  as SolidCraft constraints, so those sketches stay fully constrained.
- Dropped Onshape sketch constraints name their source kind and the reason.
- Keep face-attached Onshape sketches editable using placements saved by a fresh fetch.
- Explain missing placements in older bundles and keep their final shape; fetch again to capture the frames.
- Keep Onshape fillets and chamfers with tangent propagation (Onshape's default) editable: they round or cut exactly the edges Onshape did.
- Keep fillets and chamfers editable when their edges include arcs left by an earlier round.
- Onshape tapped holes convert as editable holes with their ISO metric thread label, and
  blind Onshape holes keep their drill point.
- More offsets of perforated planar faces retain editable history, including thin frames
  whose interior points were previously missed.
- When the target is SolidCraft 0.44 or newer, an extrude that starts on or ends at a flat
  face at a slant to its sketch stays editable.
- Keep Fusion Split Body editable with plane or coplanar face tools on SolidCraft 0.40 and newer.
- Bring along bodies stored earlier in the timeline so a Split can rebuild them, reusing an earlier Base Feature import when available.
- Keep later editable features when a new-body extrude, revolve, sweep or loft needs a profile or path absent from the source and retains a stored result, after mapping and measured inference fail.
- Keep existing refusal reasons for unsupported recipes and unconfirmed selections in sketches that the source contains.
- A surface revolve of open sketch curves, such as a single line, keeps its history instead of
  being written as a profile SolidCraft cannot build.
- Keep editable sweep paths selected from connected edges when each input edge matches its source geometry.
- Keep the original shape and position visible when checking cannot confirm a new topological edge history.
- Refuse closed sweep chains made from open edges until their start and
  traversal direction can be proven.
- Chamfers with two different distances, or a distance and an angle other than 45 degrees,
  keep editable history on straight edges and circular rims when the source shape proves
  which face takes the distance. Each body's cut is checked in SolidCraft.
- Designs with surface bodies are checked against the original again on SolidCraft 0.23 and
  newer, instead of being reported as unverified.
- Explain when a closed-edge chamfer cannot map because its historical curve geometry is missing.
- Keep face extrusions on imported bases editable only when their result matches the source;
  otherwise, preserve the original shape and explain the missing proof.
- Keep holes attached to their location sketches when editable history moves into a component.
- Convert through-all holes with drill points, including counterbores and countersinks, on every supported SolidCraft target.
- Keep countersunk holes ending at a proven face editable with their drill points,
  allowing later features to rebuild.
- The final check that a written design opens in SolidCraft gets its own time (at least 15 minutes) instead of what earlier checks left over, so large assemblies are checked fully. When SolidCraft still does not finish, the design is marked not verified and the report says how long it was given.
- Keep the final source shape or usable editable prefix when SolidCraft refuses to rebuild
  a feature, and name the feature and reason in the report.
- Keep self-touching surface bodies when their STEP imports can be repaired, preserving
  their faces and placement. Clearly mark any body still MISSING after available repairs.
- Keep writing designs when verification is unavailable without named failed features,
  and mark them unverified with the reason.
- Remove edited bodies that fail a measured replay check and preserve the imported final shape,
  with the failed check and measured difference in the report.
- SolidWorks extrudes and resolved revolves keep editable profiles when their source explicitly
  names an earlier resolved planar sketch feature with decoded profile curves, targeting
  SolidCraft 0.45 or newer.
- Keep supported holes at complete parallel spatial locations editable without a source location
  sketch when targeting SolidCraft 0.44.1 or newer.
- Explain when a generated blend edge lacks resolved source geometry, preserving the
  original shape until its selection can be proven.
- Cosmetic metric threads keep their nominal designation when secondary dimensions are rounded.
- Conflicting thread dimensions name both values; matching inch sizes report the remaining
  cosmetic Thread limitation.
- Report unresolved shared sketch profiles before rebuilding extra bodies or
  attempting later fillets, while preserving the final shape.
- Variable fillets report when their radius stations are not bound to a source start vertex,
  preserving the original geometry and editable prefix.

### Assemblies

- The SolidCraft plugin refuses oversized referenced parts before reading their bytes.
- A SolidWorks assembly whose part files cannot be found now says so ("none of the assembly's parts could be found or read") instead of saying its parts have no geometry SolidCraft can import.
- A Fusion assembly whose linked components are not in the file now says so: the report names them, explains how to include them (export as .f3z, or put the linked designs next to it), counts them as left out, and the design is no longer marked verified.

### Desktop app

- Choosing a `solidcraft-cli` older than the oldest SolidCraft Dutchman supports (0.18.2) now says
  so, instead of using it.
- Paste copied files, local paths, Onshape links, or direct HTTPS CAD file links into the desktop app. Online downloads ask first and show progress with the conversion results.
- Connecting Onshape now hides saved keys, shows your connected account, and puts the Part Studio link field in the main window. Pasted links continue after setup, with an output-folder picker when needed.
- While a design's history is built, the desktop app and the command line show which feature
  it is on, such as "Feature 29 of 37 · Extrude 1", and say when SolidCraft is checking a
  feature by measurement, which takes longer.
- The desktop feature progress bar fills the results card width and tracks the current
  feature count; the converting card omits the format capability line.
- Keep Onshape links and confirmed file downloads available alongside public Fusion and Google Drive share links.
- Keep fetched Onshape bundles beside converted designs, with Show bundle and Send to Dutchman actions for private sharing without keys.
- Paste a public Fusion or Google Drive file link, or drop its saved link shortcut, to
  download and convert it.
  The command line also accepts links with `dutchman convert <url>`.
- Private links and shares without public downloads explain how to download the file yourself.
- "Is there a problem? Is something missing?" is always in the window, at the bottom left: join
  our Discord server, then DM Dutchy, with a GitHub issue as the backup. Report a problem in the
  top row and Report this file… on every result card open it. Output settings fold after
  conversion; click the folder path or Change… to reopen them.
- The copied DM says what happened and leaves a line for your own words, and each step shows on
  its own card what it did. The anonymous review opens in the panel instead of another window,
  and keeps the SolidCraft version that checked the file. The secondary pills are
  Anonymous report and GitHub issue; private bundles use their own size for sending.
- Stop promptly ends the converter and its children; partial histories and large
  estimates show in the warning color.
- Keep problem reporting visible with Advanced and output choices expanded; choose a result to report that file in the shared panel.
- Show partial history, geometry-only and degraded results in the warning color.
- Keep Discord first, with a small GitHub backup link and anonymous review and file diagnosis reachable under More.
- Keep insecure share links refused with an error that omits the original link.
- Check missing-SolidCraft guidance even on machines that find its CLI on PATH.
- Designs wraps folder paths and shows complete conversion estimates. Folders and multiple
  files share one summary using peak per-file memory and total time; hover for each file’s
  estimate and the full folder path. The compact header keeps the default window’s controls
  in view.
- Align the link field and buttons, keep consistent gaps when rows wrap, and leave the drop and paste hint fully visible.
- Use matching control heights for the output folder and result actions.
- Show plain format support in each input row, without a support-level code, and leave out the folder line when an input has no parent folder.
- Narrow windows keep a report button above Convert, with one click to the full problem
  reporting steps.
- Open larger assemblies such as a 41-part robot arm in the SolidCraft plugin.
- Refuse designs too large for the plugin immediately and direct them to the Dutchman app.
- Include a theme-aware Dutchman ship icon in the SolidCraft plugin package.
- Name partial successes “Partly converted” and geometry-only results “Converted, no history”, keeping their amber color.
- Move problem reporting closer under the output folder when one result leaves room.

### Command line and install

- Add `--stand-up` and `--no-stand-up` options to rotate Y-up models (such as older Fusion 360
  designs) +90° about +X into SolidCraft's Z-up coordinate system. Source axes are preserved by
  default.
- Fetch your Onshape documents with an OAuth bearer token from a private file or environment
  variable, through the command line, MCP, or desktop app.
- Mixed credentials are refused, tokens stay out of reports and logs, and expired tokens come
  with instructions for reconnecting.
- Token files stay checked when their path changes; Windows directs you to the environment
  variable, and switching from key editing restores the desktop's document-link controls.
- Connect Onshape from the app (a Connect Onshape window with Test connection, Save and
  Disconnect, and Open from Onshape for a pasted Part Studio link) or with
  `dutchman onshape login`, `logout` and `status`. Keys are kept in the system credential
  store, or a private file Dutchman creates itself where there is none. Environment variables
  still override both for scripts, and no setup of files or permissions is needed.
- Fetch your own Onshape Part Studios and assemblies into offline bundles with feature data,
  input topology, and STEP verification geometry, using your own API keys and a local cache.
- Bound API calls and verify workspace consistency before writing; use version links for
  immutable snapshots, or refetch once when a workspace changes.
- Selecting an Onshape token file alongside API-key environment variables now reports the authentication conflict consistently on Windows and Unix.
- Refuse share links that resolve to local, private or cloud metadata addresses.
- Keep share downloads within their total time limit, including stalled DNS and TLS.
- Remove CLI download scratch files on cancellation, errors and closed output pipes.
- Designs open in SolidCraft 0.18.2 to 0.44.
- SolidCraft 0.44 is the newest known target.
- Attach `dutchman-plugin-X.Y.Z.zip` to each release: Dutchman as a SolidCraft plugin, which
  opens Fusion, Inventor, SolidWorks, and FreeCAD files in SolidCraft with editable history.
  Install it from Preferences > Plugins in SolidCraft 0.44 or newer (desktop only for now); see
  `docs/solidcraft-plugin.md`.
- On Windows, the command line no longer crashes with a stack overflow (exit 0xC0000409),
  for example when refusing an IGES file: it now runs with the same stack on every platform.
- Give the source image's Rust build 90 minutes, and its CI step 100: an uncached build can take over 30 minutes without hanging.
- Check the release image before publishing it, and let CI's Docker job report without blocking a release.
- Let a release tag skip the cold source-image build when, since the previous release tag or main, only docs, Rust sources or CI configuration changed.
- Folder conversions keep nested designs, linked companions, and desktop reports together,
  with separate output paths for same-named designs in different subfolders.
- Output names that differ only in case receive separate names to avoid overwriting designs
  on case-insensitive filesystems.
- Ask `dutchman preflight <file> --json` for a budgeted default-target history forecast before converting, including partial feature counts and the first blocking feature.
- Identify prefix evidence, planned evidence and exhausted budgets explicitly; unavailable target forecasts remain unknown.
- Inspection no longer counts history from assembly components whose geometry cannot be written.
- SolidCraft 0.45 is the newest known target; older targets down to 0.18.2 remain available.
- Designs keep their compatible format; saving them in SolidCraft 0.45 requires 0.45 or newer to reopen.

### Reports

- `dutchman contents` and the MCP `contents` tool list a file's bodies, feature timeline and
  parameters, and say for each feature whether it maps to SolidCraft, needs SolidCraft's check,
  or is not supported yet and why. Nothing is converted or written, and SolidCraft is not run.
- Assembly-owned features and parameters appear under their component paths in contents reports.
- Contents checks cover builds with and without the FreeCAD reader.
- Link each history row to the features it produced in the saved design, including split features and assembly parts.
- Add output links within the existing version 1 reports, keeping their schemas and fields unchanged.
- Stop reporting lost Onshape variable links for suppressed features and variables used only by them.
- Choose a counts-only anonymous report with fixed categories and no messages or file identifiers.
- Write the same profile from the command line and MCP, then review it before sharing.
- Avoid long pauses when reporting many attributes scoped to placed instances or evaluation states.
- The README and the history guide now state the exact tolerances Dutchman uses to check a history in SolidCraft.
- Conversion reports, from the command line, the MCP server and batch runs, carry `verification_tolerances`: the numbers the check used for that run.
- Save a whole folder's conversion results as Markdown and CSV with Batch report
  beside the desktop app's completed-run counts, `convert-all --batch-report`,
  or `batch-report` for saved results.
- See totals for all four outcomes below the Markdown heading; CSV keeps one row
  per file. The desktop status keeps the run counts and names the output folder after saving.
- Keep the desktop problem-report panel close to the output folder after a batch run.
- Dutchman reports individual source comparisons with measured evidence, unavailable-check
  reasons and replayed parameter values. Face, edge and shell counts are informational,
  so equivalent split faces do not reject editable history. Omitted or renamed parameters
  are reported as not checked.
- Large designs stop early in the SolidCraft plugin with a link to the Dutchman app.
- Plugin reports use plain result descriptions and offer Discord help before GitHub.
- The plugin description explains how to open supported CAD files with File > Open.
- Parts whose position couldn't be read are now reported as not placed, instead of counted as placed at the origin.

### cadmpeg

- Keep definition-level body and face colors with the updated CAD reader.
- Report colors and attributes that belong to one placed instance or an evaluation state instead
  of applying them to every placement.
- Keep native conversion and editable history working with cadmpeg's CADIR v11.
- Keep diagnostic checks and minimum reproductions working with v11 geometry.
- Preserve trimmed face colors and point-to-line sketch dimensions with v11 geometry.

### Docs

- The cadmpeg canary issue lists the first compiler errors; color codes in the build log left
  its error block empty.
- ARM merge queue checks use a faster linker and record link times for diagnosing slow builds.
- Linux checks skip lengthy toolchain deletion when the runner already has ample free disk.
- Merge queue checks finish without waiting for release archives and installers; tags and explicit builds still check release packaging.
- Merge queue image checks reuse the programs built for placement checks, while keeping conversion, MCP and web smoke tests.
- Pull requests get fast Linux checks; the merge queue checks all platforms and release
  packages together. Run the full matrix on a PR branch by starting CI manually.
- Dutchman website links now use https://dutchmancad.xyz/, including test-file recipes.
- Clarify that proven circular boss edges, as well as hole rims, can retain editable chamfers.
- Say which commands stop a design that is stuck: a plain `convert` of one file has no per-design
  time limit.
- Bound source Docker image builds and downloads so stalled work fails promptly.
- Let CI check newer main commits while an earlier run is still running.
- Say that a STEP exported from Fusion leaves out hidden bodies, which Dutchman keeps marked hidden.
## 0.2.10 (2026-11-16)

### Known issues

- A kept feature can replay from the wrong sketch region and still be counted as kept. The final
  shape is unaffected, because it comes from the source design
  ([dutchman-cad/dutchman#489](https://github.com/dutchman-cad/dutchman/issues/489)).
- Some large Fusion `.f3d` designs reach the 900 s limit for one file while being read
  ([dutchman-cad/dutchman#604](https://github.com/dutchman-cad/dutchman/issues/604)).

### Formats

- Fusion files retain more component placements and keep part history past assembly-only steps.
- SolidWorks reading recognizes more compact extrusion operations.
- FreeCAD faces keep their internal edges.
- Fusion files keep more part history: Combine, Sweep, path pattern, sphere, Emboss, contour
  flange, unfold and refold steps are read, and body ownership and component placements
  resolve in more designs, including bodies a design keeps without placing them.
- Fusion archives whose design metadata joins an asset identity to its version now open.
- SolidWorks extrusions that start away from the sketch plane are reported instead of being
  placed on it.
- FreeCAD output rebuilds parts that end as several bodies: each new-body feature opens its own Body, and later joins, cuts, holes and patterns go to the body the geometry says.
- FreeCAD macros: a dimension driven by a parameter now rebuilds with the parameter's value;
  FreeCAD stopped such a rebuild with "syntax error".
- A Fusion design that holds only mesh bodies (an imported STL, OBJ or 3MF) now says how many mesh bodies it has and that Dutchman does not convert meshes yet, instead of "no geometry could be read". Convert the meshes to solids in Fusion and save a new copy.
- Fusion bodies you hid stay hidden in SolidCraft 0.42 and newer, which now honors the hidden
  mark Dutchman writes for them; the conversion note says so.

### History

- A fillet or chamfer whose edge cannot be found on the rebuilt body now says why: no rebuilt
  edge passes through its midpoint (and how far the nearest one is), more than one does, or the
  one that does has other ends, another length, another kind of curve or another direction.
- Combine, body mirror and split steps whose bodies Fusion stores one reference each now keep
  their editable history instead of stopping it.
- Keep complete extrusion profiles when another feature selects subdivisions of the same sketch.
- Resolve shared circle boundaries together so unambiguous region selections keep editable history.
- Copying or moving a component in a Fusion timeline no longer stops the part's editable
  history.
- Keep converting Fusion feature history past As-built joints.
- A Fusion Hole placed on a face of the model as it was before the hole now converts to a SolidCraft hole when the source's own extrusion proves that face.
- A radial Fusion Hole on a round part (a whole cylinder, drilled along a radius toward its axis) now converts: the hole starts where the source places it on the cylinder.
- An extrude of an earlier body's face now finds that face when it has small rounded corners,
  such as the end of an aluminium extrusion profile, instead of stopping the editable history.
- An extrude of a face that re-applies to a base body known only as the design ends now stops
  the editable history with a reason that says so, instead of being placed on the wrong side.
- Constant-radius fillets and equal-setback chamfers selected on several bodies keep editable
  history, with one blend per body, so later features can continue rebuilding.
- Features recorded as changing no geometry are left out without stopping editable history.
- A fillet or chamfer after an extrude of an earlier body's face now finds its edges when that
  extrude grows away from the body, instead of stopping the editable history.
- A Fusion cut that takes a disc and the ring around it, along with the whole loop around both, now replays: the loop that is not a region of the sketch on its own is written as the ring and the disc.
- A cut or intersect that comes before any feature builds a body is now reported as not mapped, with that reason, instead of failing when SolidCraft replays the history.
- An Inventor sheet-metal corner that leaves its part unchanged (the corner of a single flange)
  no longer stops the editable history.
- Inventor sheet-metal flanges with their default height setting now keep their editable
  history as SolidCraft edge flanges, and a flange that still can't map says where its plate
  starts.
- Revolves distinguish trimmed profile regions that share the same curves.
- Unresolved sketch selections can retain editable features when the source body check confirms
  the inferred region, with a note identifying each inference.
- A Fusion extrude whose sketch has no Sketch step of its own in the timeline now finds that
  sketch and keeps its editable history.

### Assemblies

- A design whose placed components carry no geometry of their own, while the design itself
  does, now converts its bodies as one part instead of failing.

### Desktop app

- Running from the Linux AppImage, Update now downloads the release's AppImage, checks its
  SHA-256, replaces the AppImage file with it, and restarts. The old file stays if anything fails.
- The prompt to send a failed file now asks plainly for a STEP export of the exact same design, and
  the command line, web and docs say the same.

### Command line and install

- Arch Linux users get a pacman package, `dutchman-bin`, attached to each release, with a
  PKGBUILD in `packaging/arch/` for the AUR.
- The `latest-solidcraft` image bundles SolidCraft 0.43.0, the newest SolidCraft Dutchman targets.
- `--json` also works before the command (`dutchman --json convert in.f3d out.sc`), like
  `--quiet`; it used to stop with a usage error there.
- Each release has a Linux AppImage for x86_64 and ARM64, `dutchman-<version>-<arch>.AppImage`.
  It runs on any distribution, starts the desktop app, holds the command line programs, and
  carries update information, with a `.zsync` file for delta updates.
- The command-line guide has a section for scripts and PDM systems: the exact command, exit
  codes, the one JSON line on stdout, and how to tell an editable part from a geometry-only
  import.
- When the program reading Dutchman's output stops early (`dutchman … | head`), Dutchman ends
  quietly with status 141 instead of printing a panic.
- Designs open in SolidCraft 0.18.2 to 0.43.
- SolidCraft 0.43 is the newest known target.
- Dutchman Web's results are easier to read: repeated losses share one line with their count,
  a failed file's message starts with a capital and leaves the report address to its button,
  the plan line and a single part leave out counts of nothing, and the page says once when
  the server has no SolidCraft to check histories with.
- Uploads from the Dutchman Web page work in browsers again. Since 0.2.1 the page told
  browsers to send no origin with its own form, so Chrome and Firefox uploads were refused
  with "Submit uploads from this server's page or a configured public origin."

### cadmpeg

- The cadmpeg pin moves from `f9d0a14` to `9249a19` (cadmpeg 0.6.12).
- Fusion: Scale factors, Move motion, partial Holes, partial component copies, unresolved Base
  Features, and assembly constraints with unresolved operands stay in history. Chamfer sets,
  fillet blends, shell faces, extrude extents, to-face extrude targets, and Loft section regions
  resolve more often, and features that change no geometry are marked.
- Fusion: user-assigned names for bodies, sketches, and work planes are read.
- SolidWorks: the Front and Top sketch plane frames are corrected, and mesh bodies, approximate
  surfaces, and missing profile curves are reported.
- STEP: open edges, whole closed surfaces, and pole-bounded spindle torus solids are kept.
  CATIA: more endpoint stations, spline spans, and sheet trims decode.

### Docs

- Bug forms require Dutchman, SolidCraft, and source program versions.
- AI reporting instructions collect versions automatically and ask once for missing source details.
- After a report, AI helpers show four optional tiers at once (chase the problem down with a synthetic reproduction, find the cause in cadmpeg, fix it there, finish it with a Dutchman pull request), ask once how far to go, and then do every tier up to that answer.
- The Compose example for SolidCraft and Dutchman on one address uses the published SolidCraft
  web image, so it starts in under a minute with SolidCraft 0.42 instead of compiling an old
  SolidCraft for a quarter of an hour.
- The Docker and web pages start Dutchman Web from the pulled image without rebuilding it.
- Docker docs show how to add SolidCraft's checker to the published image, without building
  Dutchman, so histories are checked; building it yourself with SolidCraft works on ARM64 too.
- Each release also publishes `ghcr.io/dutchman-cad/dutchman:X.Y.Z-solidcraft` and
  `latest-solidcraft` for x86_64 and ARM64: the same image with SolidCraft's checker, so Docker
  users get checked histories with no build step. The default image stays small. The Compose
  example uses it for Dutchman Web.

## 0.2.9 (2026-11-13)

### Known issues

- In SolidCraft 0.40, a loft whose first and last sections are regions of the same sketch has no
  mass. It opens correctly in SolidCraft 0.41 and 0.30
  ([tangency-labs/solidcraft#15263](https://github.com/tangency-labs/solidcraft/issues/15263)).
- In SolidCraft 0.40 and 0.41, a STEP file with an edge across a closed spline's seam can come in
  with faces left out, so a closed solid opens without volume
  ([tangency-labs/solidcraft#16118](https://github.com/tangency-labs/solidcraft/issues/16118)).

### Formats

- SolidWorks parts saved with several configurations leave out bodies belonging only to other configurations and report the saved configuration converted.
- A design that makes no progress for 20 minutes, or runs 60 minutes in all (in an archive, from when that design starts), counts as stuck and is stopped, in the desktop app too; `DUTCHMAN_DESIGN_TIME_LIMIT` sets the minutes (0 turns it off). In a Fusion `.f3z` archive the stuck design is left out and the rest of the archive converts; the report names it. Before, one stuck design could hold a whole archive for hours with nothing else converting.

### History

- A kept partial history is now checked more tightly against where the source has each body, so a feature that rebuilds a body in the wrong place is no longer kept.
- Rebuilt histories with large body position or box differences are no longer reported as verified.
- Curved histories can verify despite small box measurement differences. Position and box checks allow the larger of 0.01 mm and 0.02% of the larger box diagonal.
- A sketch region whose holes cross each other (a nut pocket drawn over a bolt hole) is now
  found. SolidCraft refused the extrude with "unknown complete source profile", because the
  region's hole is the union of the two; the region is now named by a point inside it.
- Keep partial history unverified when any source body center rests on incomplete edge evidence, even if every body has a center entry.
- A trimmed sketch region bounded partly by a piece of a line is now found. The piece was read
  as a distance along the line instead of the fraction of it that cadmpeg gives, so the region
  never closed. Such regions are now named by a point inside them, and their unused curves are
  written as construction.
- A loft section that takes several loops of one sketch is no longer mapped: the source can fill the outer loop where the loops read as a ring, so the rebuilt loft could have a hole the original does not.
- A Fusion feature whose profile selection stays native, in a sketch with one profile loop that other curves divide into several regions, now stops the history there instead of using every region. Before, a cut through such a sketch could remove the whole part.
- A feature that takes a list of a sketch's profiles no longer keeps that sketch's unused curves
  solid. A line in no profile (one from the origin to the center of a ring, say) is now written as
  construction, as it already was for features that select regions, instead of splitting the
  profile so that SolidCraft refused the extrude ("unknown complete source profile").
- Write a spline SolidCraft cannot take directly as a chain of exact spline pieces instead of
  leaving out the sketch, including its profiles and sweep paths.
- Keep shared endpoints and smooth joins between spline pieces, and report constraints that
  cannot apply to the chain.
- A loft whose section or guide rail would use such a chain is not mapped yet, since more edges
  in a section would change the lofted surface.
- A sketch curve that bounds no region any feature uses is written as construction, even when it
  belongs to one of the sketch's closed loops. A tab no feature takes, drawn along part of the
  edge of the region an extrude takes, or a ring around a hole that region keeps, used to stay
  solid and split the region in SolidCraft, which then refused the extrude ("unknown complete
  source profile"). Features that select trimmed regions now count the curves they use instead
  of keeping every curve of the sketch solid, when the region's boundary closes.
- Regions that share part of an edge and are taken together (a tab and the plate it sits on)
  are named by a point inside each, so SolidCraft finds them where it splits the shared edge.

### Assemblies

- Carry a sketch from another component into a part placed more than once when exactly one instance puts the selected profile on the part. Ambiguous placements leave the sketch out.
- A Fusion component whose feature uses a sketch another component builds (designed in the
  context of the assembly) keeps its history past that feature, when each of the two components
  is placed once. The sketch comes into the component with its plane moved to where the other
  component puts it. Such features used to stop the component's history ("its sketch is not an
  earlier mapped sketch").

### Desktop app

- **Ask your AI about this file** now tells the assistant to start with `dutchman investigate`,
  and the installed `AGENTS.md` is one procedure: run it, explain `summary.md`, and ask once
  whether to send it.
- In a folder run, the bar under the counts names the file that has run longest, its stage and its current step, and how many other files are running.
- Progress shows one duration format ("45 s", "1 min 1 s", "2 min", "1 h 5 min"), and a check that took longer than its limit says in a full sentence what happened, for example "the check stopped, and the history is kept unverified".
- While converting, the progress card names the part or stage running now and how long it has been on it, beneath the design counts ("Checking Bracket (rebuilt history): 12 s").
- Past its usual time a step says "Still …", and past its check limit the card says what happens next, for example that the check is stopped and the history kept unverified.

### Command line and install

- Progress durations use one format ("45 s", "1 min 1 s", "2 min", "1 h 5 min") instead of repeating the total seconds, and a check that took longer than its limit says what happened to its output.
- The plain progress line and `dutchman.progress/1` records name the running part or stage, its elapsed time, its usual duration and the check limit that applies, with what happens past it. Part names stay out of the diagnostic log and anonymous reports.
- Release builds started by hand can build just the Linux x86_64 tarball and its checksum with `targets: linux-x86_64`.
- Designs open in SolidCraft 0.18.2 to 0.41.
- SolidCraft 0.41 is the newest known target and the default without an installed CLI.

### Reports

- `dutchman investigate` also converts the design with the newest nightly and the candidate
  builds in `docs/candidates.toml`, downloaded and checked against their published SHA-256,
  and the summary says what each changes, regressions first. `--no-compare` skips it.
- `dutchman investigate design.f3d` looks into a conversion that went wrong, for the AI a user
  asks for help. It reads the saved report (or converts once), narrows a failure, and writes
  one shareable `summary.md` with no names, paths, or sizes from the design. It then asks once
  whether to send that summary to the Dutchman team.

### cadmpeg

- The cadmpeg pin moves from `52ba5a1` to `f9d0a14` (cadmpeg 0.6.11).
- Inventor: more history forms decode, among them more fillet forms (no longer left native), state-2 Thicken face selectors, full-turn revolves, through-all surface extrusions over a solid body, work-plane body trims, and mirror planes from work planes.
- Fusion: face and fillet edge selections are read from the history their scope is bound to, and Cut and reordered Coil scopes decode.
- SolidWorks: closed faces without edges and ring edges are kept, more offset surfaces convert, and source bodies used by derived or mirrored geometry no longer appear as current bodies.
- Fusion: more threads, holes, healed face deletions, extrudes, fillets, shells, lofts, pipes, and patterns decode for history mapping. Sketches keep their timeline names, and historical body centers use sampled edges with incomplete evidence identified.
- Inventor: fixed-spacing rectangular body patterns and more face selections decode for history mapping. CATIA: more shared sheet boundaries and sheet trims convert.

### Docs

- CI tries the Linux ARM64 tests once more when GitHub shuts their runner down mid-job; any
  other failure still fails the required check.

## 0.2.8 (2026-11-08)

### History

- An extrude that starts or ends at a face as it was earlier in the history (a face that later
  features change) keeps its history: the face's plane is rebuilt from that earlier state.
- A fillet with several radius groups keeps its history: each group becomes its own blend, in
  the order the source applies them.
- A hole placed at several sketch points keeps its history, drilled at each point, when its
  placements are exactly the sketch's points and all drill the same way.
- An extrude whose profile region does not match the source is no longer counted as kept. When
  the design's only geometry-building feature is a blind one-sided extrude whose end face
  survives in the stored model, the area of the swept region (outer loops minus holes) must
  match that face's area to within 1 mm² or 3%. A mismatch blocks the extrude with the
  swept and source areas in its reason, records the loss code
  `history/profile-region-mismatch`, and stops the editable history there.
- A kept extrude whose region could not be checked this way carries `profile_unverified: true`
  in the JSON report's `history.features`, so counts do not claim more than was proven.
- Counterbore and countersink holes with a drill point keep both when the design targets
  SolidCraft 0.22.1 or newer; for older SolidCraft they are still refused, as before.
- A feature whose profile is several selected regions merged into one self-crossing loop now
  says so in the report, instead of blaming the sketch's other curves. Such a profile is still
  not mapped.
- An extrude that ends at the plane of a face, after earlier features, now keeps its history
  in Fusion and Inventor files: it ends at the same plane in SolidCraft. Extrudes ending at a
  work plane or point after earlier features are still left as stored geometry.
- An extrude that starts at a plane parallel to its sketch now keeps its history, as a start
  offset from the sketch.
- An extrude that selects one region between sketch lines sweeps that region: the lines that
  bound it stay solid instead of becoming construction lines, which merged the regions and
  swept the wrong area.
- A body the source file leaves unnamed (as Inventor parts do) is named "Body 1", "Body 2" and
  so on, so a later feature such as a through-all cut can still target it and the history
  continues past it.
- An extrude stored as a join before any body exists makes the first body, as it does in the
  source, instead of leaving later features with no body to work on.
- A sheet-metal attached plate and its paired bend now map to one SolidCraft edge flange when
  the plate is a rectangle spanning the whole attachment edge, square to the sheet at 90
  degrees, flush with the edge and of the sheet's thickness. Other plates report the specific
  shape that is not supported yet, and the geometry is still converted.
- A Move Face that moves planar faces along their normal is written as SolidCraft's offset-face
  feature, with each face picked by a point inside it. Rotations, translations along another
  direction, non-planar faces and unresolved selections are reported with their own reason.
- An extrude whose region is part of a circle crossed by another keeps its history: two crossing
  circles bound several regions with the same curves, so the region is now selected by a point
  inside it, taken from the stored boundary. A boundary that doesn't close stays refused.
- cadmpeg gives a Fusion Base Feature's body only as the design ends. Joins and cuts after it
  re-apply to that body without changing the shape, so they are kept but no longer counted as
  rebuilt: the report's `history.reapplied` counts them, and the result card says editing them
  may not change the shape. A Base Feature whose body any other later feature changes, such as a
  Move, is refused, naming that feature; it had replayed the body where the later features leave
  it, then applied them again.
- The SolidCraft replay that finds a blend's or a face profile's input stops at the last step it
  inspects, so a slow feature later in the history no longer slows each replay. On the public
  RailCore II 300ZLT this was one part with a 20 s extrude, replayed twice.
- Fusion cylinder and cone primitives keep their history, placed by their feature frame: a whole
  cylinder becomes a SolidCraft cylinder, and a whole cone a SolidCraft cone on SolidCraft 0.24.1
  and newer. They used to be refused as having no placement, which stopped the history of three
  public designs (a parametric pin, a T8 leadscrew and the Salad Fork's captive pins).
- A Fusion Canvas (a reference image) no longer stops a history: it builds no geometry, so it is
  counted as not needed. On the public Voron V1.8 it stopped the history of parts holding 810
  features.
- A feature whose profile is the whole of a sketch with several profiles is kept only when
  SolidCraft's check confirms it; otherwise the history stops before it. Such a cut could remove
  the whole body where Fusion keeps one.

### Assemblies

- Reference sketches in a large assembly are mapped from the sketch, feature, and parameter
  data alone, built once per conversion instead of a full copy of the model for each group of
  components, so the conversion needs less memory.
- The report and the result card name the parts whose position nothing confirms: a warning for
  parts at their design's origin because their placement could not be read, and a note for parts
  resting on a stored pose that no joint, saved view, or usable later pose confirms.

### Desktop app

- Show the notice about a run that didn't finish as one line, at the top of the Results column in a wide window, so the main screen still fits without scrolling.
- A failed file's card fits the window at its default size. **Review and send report** stays on
  the card; Discord, the DM with Dutchy, the STEP export and **Report anonymously on GitHub**
  are folded under **Help us fix it**.
- The small text in the report step boxes is left-aligned instead of justified with wide gaps.
- A converted result with any loss (history not kept or only partly kept, features flattened or
  blocked, parts left unplaced, colors dropped) now has a visible **Report this file…** button
  in its card. It opens the report section with **Review and send report**.
- **Ask your AI about this file** now copies a short paragraph naming your file, the
  converted design, its saved report, and the log of that run. The prompt also opens in a
  box under the button, with Copy and Close, and stays there until you close it or convert
  again.
- **Ask your AI about this file** copies every time you click it. "Copied" shows for about
  two seconds and then the button is back, instead of staying stuck after the first click.
  A new conversion starts with a working button.
- Failed files also offer **Ask your AI about this file**, using the saved failure report.
- Every run keeps a local diagnostic log in the diagnostics folder, with no names or contents
  from your files. The "Save a diagnostic log" checkbox is gone; **Open diagnostics folder**
  stays.
- A result card names its run log as "Run log: …" in small text, cut to fit with the whole
  path on hover, instead of a bare path that read like stray text.
- A design that carries no feature history says so once: "Geometry without history: the
  design carries no feature history." The same reason is no longer repeated on the line under it.
- The **Ask your AI about this file** prompt box shows about five lines and scrolls inside, so
  the whole result card still fits the window with it open.
- The desktop app now finds SolidCraft the way the command line does. A SolidCraft that was
  slow to answer when the app opened (a first start after installing) is no longer treated as
  missing for the whole session: opening the SolidCraft version window searches again. A
  remembered `solidcraft-cli` that no longer answers is ignored in favor of the automatic
  search, and the window lists the places that were searched when nothing is found.
- The Update button now asks GitHub for the latest release each time you press it, so it never offers an older version than the newest one. It shows "Checking for updates…", then the new version, "Dutchman is up to date", or why the check failed with a Retry button.
- Update checks read GitHub's releases feed instead of its rate-limited API.
- Release notes in the update window show their headings, bold text, code and bullet lists properly.
- On a Mac, the free memory shown for designs no longer reads about 0 GB when plenty of memory is available.
- Dismissing "The last run didn't finish." keeps it dismissed after a relaunch, until another run
  doesn't finish.
- On Windows, converting no longer opens a terminal window for each SolidCraft or FreeCAD check.
- The result card says when a partial history's rebuilt features don't match the original where
  the history stops, and that the final shape is still correct, so check the rebuilt features
  before editing them. Until now only the JSON report had it, with `history/body-mismatch`.
- The result card says how many rebuilt extrudes may use the wrong sketch region, because it couldn't
  be checked against the source. Until now only the JSON report marked them, with
  `profile_unverified`.

### Command line and install

- `convert-all` warns on stderr, before converting, when a missing positional argument looks
  like an output path, and its help says every positional argument is an input (use
  `--out-dir` for the output folder).
- `convert --report-anon FILE` writes the anonymous report of one file, with `--report-salt`
  and `--report-key`, as `convert-all` does.
- Progress lines on stderr are off when stderr is not a terminal; `--verbose` brings them back.
- `--write-replay` on `convert` and `convert-all` also writes `<design>.replay.json` beside a
  `.sc` design: the command script that rebuilds its history step by step, for
  `solidcraft-cli run`. The JSON report names the file as `replay_script`.
- `dutchman-mcp --version` prints `dutchman-mcp <version>` and `dutchman-mcp --help` prints a
  short usage note; both exit at once instead of starting the server and waiting on stdin.

### Reports

- The anonymous report now lists each blocked feature's timeline ordinal and a short variant
  (`extrude, to a plane`, `hole, counterbore, through all`, `fillet, 2 radius groups`), in
  timeline order, with no names or sizes. The JSON report's history features carry the same
  `ordinal` and `variant`.
- A face, edge or body selection Dutchman cannot map now says which form it was, such as "a
  face from an earlier history state is not supported yet" or "a native edge reference is not
  supported yet", instead of "not resolved".
- A feature SolidCraft refuses when it replays the history is now reported as
  `SolidCraft refused feature "X": ...`, without SolidCraft's internal site number, instead of
  reading like a Dutchman mapping limit. The JSON feature entry gains `source`, `category`,
  `upstream` and `reason_raw`; a fillet larger than its neighboring faces has its own category
  with a link to the SolidCraft issue. The anonymous report carries the category and link.
  The same wording is used in the history summary, the verification reason and per-part
  reasons.
- When no SolidCraft is found, the JSON report's `solidcraft.search` and the anonymous
  report's `versions.solidcraft_search` say where Dutchman looked (`SOLIDCRAFT_CLI`, `PATH`,
  Program Files and the other install folders) and what it found in each. The anonymous report
  names the places only, never a path.
- When memory runs low during the SolidCraft check, the check stops and the built design is kept,
  marked unverified with the reason, instead of losing the file.
- An estimate from a file's size no longer refuses a conversion or leaves out feature history.
  The conversion runs, watching memory, and stops with a clear message if the computer really
  gets down to 1 GB free while the conversion holds at least 1 GB.
- Standard leaves feature history out only when what the read really took leaves no room for it.
- `convert-all`, `watch`, and the MCP batch tool no longer stop a file at 8 GB by default.
- The desktop no longer stops to warn about an estimate before converting.
- A file that runs out of memory alongside others in a batch is converted again alone at the end,
  once, and the report says so.
- The desktop converts each file in its own process, so a stop or a crash ends that file, not the
  app.
- The result card and summaries count features rebuilt, out of those that need one. `history.rebuilt`
  and `history.needing` are new in the JSON report; `history.mapped` also counts features that need
  nothing, such as component inserts and joints, so it overstated editable history.
- A partial history that replays but whose bodies differ from what the source stores at the same
  point, fewer of them or one away from where the source has it, is now reported, with the loss code
  `history/body-mismatch`, rather than counted as replaying cleanly. Fusion files store this.
  In a design with components, a stored list that features of more than one component carry is
  not used, since it isn't any one component's state.
  A base feature written with its body as the design ends isn't compared, since the source's
  state after it is the body before later features changed it.
- Where a Fusion file marks a history state's body box as exact, the partial-history body check
  compares its center within 0.5 mm or 1% of the body's size, rather than half its size.

### cadmpeg

- The cadmpeg pin moves from `65d6e87` to `52ba5a1` (cadmpeg 0.6.10), now taken from cadmpeg's own repository
  rather than a fork of it.
- Fusion, since 0.2.8-rc.3: a through cut no longer reads its remaining far face as its selected
  profile (the wrong intermediate shape some through cuts had in 0.2.7 and 0.2.8-rc.3 is gone).
  Typed profile loops join the regions they bound, Delete Face and Chamfer selections with edge and
  face groups are read, Sweeps that select body faces and more Sweep and Boolean forms decode, work
  planes placed in more ways and Reverse Normal map, a pattern's body seed binds through the state
  before it, and a history state marks the bodies whose stored box is exact. Timeline
  transitions, split planes, absorbed bodies and hole-loop profiles are resolved, construction axes
  become datum axes, surface patches become filled surfaces, and compact Surface Extend forms decode.
- Inventor reads Mirror source bodies, more hole and edge selector forms, derived stored
  bodies, sketch box members and Thicken face operands; Creo transfers geometric tolerances; NX assembly placements and CATIA face colors are
  read more correctly.
- Fusion: extrude profiles are proven from their end caps and recipe operands are bound per
  counted operand, so extrudes no longer sweep the wrong sketch region where cadmpeg picked one
  by heuristic. Fillet, chamfer and face selections match their recipe faces exactly, and
  chamfer edges between faces of other features resolve.
- Fusion also reads text parameters, Design parameters in their comment form, sketch scopes
  that list deleted members, the 466-byte coil form, pipe groups, diagonal and frameless
  dimension annotations, more selection and scope forms, lofts to a sketch point, and work
  plane frames placed by their U direction. It resolves trimmed extrude regions, incomplete
  fillet groups, replaced fillet and chamfer support faces, Move Face and Offset Faces members,
  and a cylinder blend's edge by geometry. An unprofiled sketch curve that bounds a selected
  extrude region is reported at Info level, since nothing is lost.
- A cut that selects several separate regions, stored as one self-crossing loop, is split into
  those regions, and a through cut's regions are chosen from the faces it changed, so both map
  instead of being refused or sweeping the wrong area. Renamed scopes and Boolean and re-tagged
  Revolve forms are decoded, a cylinder blend reads its best-ranked edge and reports that
  inference, and more sketch, loft, body-recipe and construction-group forms are read.
- Fusion assemblies read occurrences that reference a source design, leading-flag local
  occurrences (keeping unregistered ones and preferring registered frames), version-4 and
  localized joint scopes, and joints of a standalone design bound by their relations only; a
  projected joint's assumed activation is reported, and a same-component body copy and paste
  reads as a move with one copy.
- Inventor: polygon sketches close, parameters keep their values when the unit type is
  unrecognized, bodies are named from the feature that owns them, fillet and chamfer input
  edges resolve on elliptical, spline and bounded ellipse carriers, with secondary names and
  through edge revisions, and attached plates in a rotated frame are read. Planar curve sketch
  members and construction lines with a conflicting carrier are kept native instead of misread.
- SolidWorks and NX parts read more of their node sequences (Deltas carriers and blends,
  patched points, terminated-stream nodes, attributes and NURBS lanes), and analytic and
  B-spline carriers are decoded once for both.

### Docs

- Troubleshooting explains how to replay a converted history by hand and what a `.sc` design
  holds.
- Contributing explains how to build against a local cadmpeg, how to build a fast optimized
  profile for checking one file, and that tests for bugs found on private files use generic
  dimensions and synthetic geometry.

### Formats

- Falling back to geometry alone no longer fails when a component's definition names sketches
  that the fallback removed.
- A Fusion body an active Remove feature deletes is left out of the converted design. Fusion
  keeps such a body in the file without showing it, and it used to come out as part of the
  design. An Info note on the Remove gives the count. A Remove whose bodies cadmpeg doesn't
  resolve is left as it is.

## 0.2.7 (2026-11-04)

### Assemblies

- Fewer false "color dropped" notes on Fusion assemblies: color assignments that do reach the design are no longer reported as lost, including on parts placed more than once and beside a hidden editable history copy. No visible change on the public test assemblies.
- Put face colors on the right faces where a pick landed on the wrong arc of a cylinder or inside a hole, for example on painted stepper motor bodies.
- Keep body colors when a component also contains saved wire edges or a body that cannot be written.
- Say plainly when a color's target is missing from the decoded design.
- Change the Fusion assembly default to Smart part positions, accepting current poses only when joints, bounds, and repeated inserted designs agree. Use `--part-positions first-placed` to restore the old placement choice.
- Add Part positions choices Smart, As Fusion last showed them, and As first placed to the CLI, remembered desktop Advanced settings, and MCP. Keep `--stored-placements` as a first-placed alias.
- Report the selected mode, placement rule counts, and fallback reasons in JSON and an Info note.
- Compose current poses with the containing document's insertion and retain ambiguous decoded placements with reported counts.
- Prefer decoder-bound saved-scene displayed poses in Smart and As Fusion last showed them, without current-pose guards; skip ambiguous and unbound rows and support decoders without the arena.
- Keep joints closed at displayed poses by deriving missing holder placements from agreeing children, and report derived holders and conflicts.
- Keep groups whose joints already close at their stored poses before placing other joined parts, and prefer a non-identity stored world pose when starting an unplaced joint group.
- Carry the smallest connected holder or its origin body assembly when a joint places it, leaving unrelated children of identity organizers where they belong.
- Resolve isolated child pose markers within a posed component against already closing joints, while preserving explicit holder and independently contained poses.
- Apply joint offsets and angular offsets in the second connector's frame, keeping joined parts at their stored poses when those frames already close.
- Keep slider translation offsets and use the matching distance direction for aligned connector frames.
- Recheck joint closure after all parts are placed and suppress conflicting joints that would move them again on open.
- Convert large assemblies faster with less temporary memory while keeping their geometry, history and placements.
- Reduce memory used to prepare nested placements and reference sketches.
- Keep a sub-assembly shared across its copies when Fusion shows every copy with the same arrangement inside it; Smart and As Fusion last showed them now write the same components and occurrences as As first placed in that case.
- In Smart, keep the first placement of a sub-assembly, and everything inside it, when parts below it would leave the model's extent (grown by 10%) at the position Fusion shows.
- Keep a sub-assembly whose displayed parts do not agree on where it sits at its first placement, even inside a sub-assembly that moves, and use a sub-assembly position worked out from its displayed parts only when it reproduces all of them.

### Desktop app

- Save each conversion's full local JSON report beside its design, and save failed reports as .failed.json.
- Copy a prompt from converted cards with losses to ask an assistant about the saved result, reading installed guidance first and using plain JSON and the bundled command line without extra setup or another whole-file conversion.
- Read saved results through the optional read_report MCP tool, including losses grouped by code and stage, feature outcomes, placements and verification.
- Dutchman finds `solidcraft-cli` and the SolidCraft app when they sit beside it, and the SolidCraft
  version panel can choose the `solidcraft-cli` to check with and remembers it.
- When only the SolidCraft app is found, the panel says why that is not enough and which Windows
  downloads include `solidcraft-cli`.
- Open the window at a size that shows the whole main screen at once, centerd on the screen, with no scrolling. A window size you saved is still restored.
- Show Designs and Output folder beside Results in a wide window; narrow windows keep one column.
- Scroll long results inside the Results column, and a long list of designs inside Designs, instead of scrolling the whole screen.
- Tighten the spacing of the options so more fit in view, and show the page scrollbar only when it is needed.
- Keep expanded loss notes inside their result card, including long feature ids, while wrapping ordinary text at spaces.
- Adjust presets, retained content and history checking in the memory warning, with live
  memory and time estimates matching the file row and choices remembered in the main window.
- Show when Standard leaves history out, when checking may be skipped, and when the choices
  still will not fit. Keep conversion and cancel buttons visible in narrow and short windows.
- Read archive sizes in the background and reuse them when choices change.
- Show measured estimates for reading, converting to SolidCraft and checking history, with memory and time for each and the same total in the file row.
- Use the displayed check allowance when deciding whether a history check fits in free memory.
- Count geometry checking when feature history is off and let Check in SolidCraft turn it off.
- Keep history memory and time estimates at least as high as the same conversion and check without history, including small parts.
- Add the displayed stage durations for the total time in the memory box and file row, preserving sub-minute bounds.
- Explain that estimates can be off by a few GB either way.
- Keep the title and every header control visible at narrow window widths, including when an update is available.
- The memory warning shows the same figure as the file's row: the memory converting needs. It
  showed about twice that, adding a history check that is skipped when it would not fit.
- Name the original program in the Part positions choice, such as "As Inventor last showed them", when every queued design comes from one program, and say "As last shown in the original program" otherwise.
- Report converted files with lost features, wrong placement or missing colors from a section that starts closed on the result card.
- Review the exact anonymous metadata before sending, or use the existing private-send steps to share the file.
- Preview and send converted-file summaries with `dutchman report` or the MCP reporting tools.
- Open at the default size when the saved window size is too small to use, for example after Dutchman Convert was closed while minimized, instead of restoring a window about 100 pixels wide.
- Find the right diagnostic log on each result card with Show this run's log and Copy log to…;
  batch cards share one log and retries keep the other cards linked to their original run.
- Include date, time, Dutchman version and result in automatic log names, keeping running
  names after crashes and recognizing older logs when keeping the newest ten.
- Open the right diagnostics folder on Windows and select the run's log with native paths.
- Identify the run's log in report review and copied Discord messages, explain that it has
  no design names or contents, and show an advisory notice for logs from another version.

### Command line and install

- Install Dutchman Convert on Windows without administrator rights, with a Start menu shortcut and commands on your user PATH. The portable ZIP remains available.
- Update Windows installer copies with Install (closes Dutchman), a verified installer and automatic restart. Portable ZIP copies offer Update now and Restart now; Scoop copies keep Update with Scoop.
- Uninstall Windows installer copies while keeping settings and diagnostic logs.
- Include the agent skill, Markdown documentation, and a short AGENTS.md beside installed release programs.

### Reports

- Count dropped colors by cause in anonymous reports and diagnostic logs: wire bodies or saved free edges, unmatched face picks, absent targets, unwritable bodies and other mapping gaps.
- Keep retained colors out of dropped-assignment counts and omit appearance identifiers and example messages from anonymous cause entries.
- Diagnostic logs show anonymous per-member Fusion archive preparation timings for nested scanning, layer classification and reference metadata extraction before decoding starts.
- Diagnostic logs time each step of preparing a Fusion archive: scanning it, classifying its
  documents, and opening the session.

## 0.2.6 (2026-11-02)

### Formats

- Convert SolidWorks assemblies (`.sldasm`) as placed parts and nested sub-assemblies.
  Resolve external files case-insensitively beside the assembly and through project search
  folders, protect against reference cycles, and report missing parts and unavailable
  referenced configurations while keeping the parts that can be read.

### History

- A writer that keeps an unchecked history hidden (`hide_unverified_history`) now does so for
  each part of an assembly too: the part's original geometry stays visible, and its mapped
  history goes into a hidden "Editable history (unverified)" component.
- Empty regions without shells no longer consume body appearance targets on stored base
  features. Their STEP shapes and names stay aligned, preserving later editable features.
  Other shape-count mismatches omit explicit appearance targets while keeping history.
- A cylindrical face with its own color (holes, bosses, rounded edges) now gets that color in
  the written design, placed by a point on the face. Before, only planar faces did and the
  colors of curved faces were reported as left out.
- Delete face maps to SolidCraft's delete-face feature when cadmpeg resolves the faces in the
  feature's own input topology (planar and cylindrical faces, with the heal setting). When the
  selection is still native, the history note now says so instead of "not mapped yet".
- Extrudes ending at a resolved plane parallel to their sketch now keep editable history
  before any body-building feature, including placed work-plane ends. Plane ends after
  earlier geometry name the missing input face geometry; tilted planes and vertex ends
  also name their unsupported case.
- Hide partial and unverified editable-history copies from the History bar for targets of SolidCraft 0.30 or newer; their features remain editable in the Browser.
- Extrudes of a face as it was earlier in the timeline ("extrude this face") now keep editable
  history. The face is rebuilt as a sketch of its boundary from the edge geometry the design
  keeps for it, and checked against the face SolidCraft rebuilds before the extrude, which also
  decides which side the extrude runs on. Faces whose boundary is not lines and circular arcs,
  or whose edge geometry is missing, still stop the history and say why.
- Keep history checking on by default and skip checks that do not fit in free memory, reporting the reason while keeping the original shape usable and retained history unverified. Include checking in memory estimates, bound automatic assembly workers by part complexity, and offer a desktop override for the memory guard.
- Offset datum planes resolve signed distances through earlier datum planes, resolved
  support frames or a unique planar face. Independently placed sketch consumers can
  continue when the source support is missing; other unresolved consumers remain guarded.
- Body splits can use the retained offset plane frame.
- A parameter you edit now reaches more of the geometry it sets. An extrude's distance and a
  partial revolve's angle keep the parameter that sets them instead of the value it had; a
  sketch on the end of an earlier feature sits at the height that sketch's dimensions give
  (so a socket cut follows the screw's length); a ring drawn as an outer and an inner loop
  keeps its hole (an inner diameter parameter changes it); and a sketch with a parameter
  whose last loose point or two the source left free keeps that point where it was drawn, so
  one edit cannot fling it across the profile.
- Keep point-on-curve coincidences, point-to-line and finite-endpoint dimensions, and
  parallel-line spacing, with parameter expressions driving the editable geometry.
- Convert cosmetic ISO metric thread annotations with resolved diameter, pitch, length, and
  cylindrical face geometry, including sizes without a source designation.
- Tie a sketch profile that meets the sketch origin to that origin when the source does, so
  a parameter edit no longer slides the profile across a revolve axis.
- An extrude, revolve or other feature that takes a whole sketch, or a list of its profile loops,
  now treats loops inside other selected loops as holes. A shim drawn as two concentric circles
  is written as a ring instead of a filled disc, and a sketch of nested outlines (a logo plate)
  keeps its cut-outs, so these files no longer lose their editable history at the replay check.
- Shells with historical input-face boundaries map thickness, inward or outward direction
  and a single earlier body to SolidCraft. Unresolved input selections, final-body faces,
  unsupported offset modes and corner continuations remain specific history blockers.
- Fusion 3D sketches (spatial sketches) now map to SolidCraft 3D sketches, so the history
  continues after them instead of stopping at "spatial_sketch is not mapped yet". Lines,
  exact arcs, circles, splines and points are written at their solved positions, and a
  sweep path or guide rail picked from their curves resolves to them. Constraints, links to
  model edges and vertices, surfaces and source-native geometry are reported as not carried.
- Stored-geometry features (Inventor stored bodies, Fusion base bodies, and other formats'
  directly stored geometry) import exactly the bodies they output, solids and sheets, at their
  place in the timeline; a stored-geometry feature with no output bodies is reported as holding
  none rather than guessed.
- Sketch curves that no closed profile loop uses (open segments, lines laid across a
  region) are now written as construction when every feature using the sketch selects
  whole-loop regions and none names the curve, so they no longer divide the region the
  extrude, revolve or plate selects. An Info note counts them.
- Through-all extrusion cuts stop mapping when no earlier feature names a body to cut,
  explaining the missing producer before SolidCraft replay. Neutral ordinals continue to
  control replay order even when the feature records are stored in another order.
- A writer that cannot check history against the original (the SolidCraft importer plugin,
  with no SolidCraft CLI in its sandbox) can keep the mapped history in a hidden
  "Editable history (unverified)" part, with the original geometry as the visible model.

### Assemblies

- Reduce conversion time for assemblies with many colored faces, including with the fast preset.
- Designs compress their stored geometry, so a large assembly stays well under SolidCraft's design file limit: a public 88-component assembly went from 333 MB to 10 MB.
- Joints into a Fusion component stored at the identity move the whole component only when internal joints or file poses bind the rest of what it holds to the joined part, the joints that reach into it agree on where it goes, and the file does not already place both joined parts. An outer joint that places a part inside from something placed (a part joined to the origin) keeps that part where it puts it. RailCore II 300ZL and the Voron 2.4 keep every occurrence where 0.2.5 put them; the robot arm's gripper still moves onto the arm.
- Mirrored placements retain reflected component geometry in shared mirrored definitions,
  including nested reflections. Mirrored copies keep imported geometry and report history
  and affected joints left out. Tiny placement drift is corrected; non-finite, scaled, or
  sheared placements beyond tolerance are left out with a note so the design can open.
  Mirrored geometry is written into the carriers (points, curves, surfaces, free-form
  poles) rather than as a reflecting transform, so SolidCraft keeps every mirrored body.
- A component whose instances hold different components, or the same components at different
  placements, now converts as an assembly instead of one flat import. It is written as one
  definition per layout (`<component>`, `<component> (2)`, ...), each instance at its own
  placement, and the report notes how many components were written as how many definitions.
  Instances with the same layout, within numeric noise, still share one definition, and mirrored
  placements combine with it.
- A component a joint places now carries the parts the file poses inside it. Before, an inserted
  design joined to the rest of an assembly by a part inside it was moved to that joint, but the
  parts the file poses inside it stayed at their old world positions, so they were left away from
  the rest of the design while their neighbors moved.
- A converted assembly writes each sketch under the part that owns it instead of in the
  assembly root, once per part however many times it is placed, including sketches of a
  component that holds no bodies. Sketches with no owner, such as those of the design's own
  root component, stay in the root, and the report counts them.
  Sketches a part's history builds nothing on, and sketches the source hides, start hidden.
- Reduce memory use when converting SolidWorks assemblies by releasing saved display meshes
  and sharing reads of the saved active configuration across sibling sub-assemblies.
- Convert top-level SolidWorks assemblies in folders and ZIP projects with their nested assemblies and parts, then convert unused parts.
- History is shorter on converted assemblies. A part repeated across sub-assemblies or layouts
  is one definition placed in each, and "Original geometry (imported)" is left out when a
  part's base features already hold every one of its bodies. A kept history of base features
  alone gets no hidden "Editable history (partial)" component.
- Joints to parts inside identity-placed Fusion components place the whole component,
  keeping its internal joints together. Components already held by a file pose or a joint
  stay in place, and conflicting joints remain suppressed.

### Desktop app

- Show copied-report notices in the success color and clear them on the next action.
- Offer only available report choices, use plain consent wording, and show Retry after a failed send.
- Keep the app header during folder checks, clarify the part selector, and keep the page scrollbar visible to reach every private-send option.
- A failed file's card now shows how to send the file privately: join the Discord server, then
  one button copies a one-line message and opens Dutchy's DM. A file within Discord's limit is
  dragged in, with its folder open; for a larger one, Dutchy replies with a private upload
  link. **Report this on GitHub** is now **Report anonymously on GitHub**, and the report id
  matches the diagnostic log. The web app's failed cards show the same steps.
- **Report this on GitHub** opens a short link, so GitHub no longer answers it with a 406 when you are signed in. The anonymous report is copied for you to paste into the form.
- The desktop and web apps show **Dutchman Convert** with the running version beside it in
  their top row, at every window size. A nightly shows its nightly version.

### Command line and install

- `dutchman-core` has a Cargo feature per input format (all on by default, in `formats`), so a
  build that reads only some formats, such as the SolidCraft importer plugin, links only their
  cadmpeg codecs.
- New `dutchman diagnose --narrow FILE` runs the whole narrowing by itself: it ranks the parts,
  isolates a failing part, alone and then with its neighbors, bisects its history to the first
  failing feature, and records the failure's signature (kind of feature, options, profile shape,
  and error code; never names, paths, or real dimensions). Each step has its own limits, it says
  `step 3 of 5: narrowing part 17 (feature 41 of 80)` as it goes, and running it again resumes
  after a crash or a reboot.
- New `dutchman diagnose --same-failure small.f3d` converts your small rebuild and says whether
  it fails the same way, and `--make-report` then makes one zip with a prefilled issue link.
  Nothing is sent: the zip stays on your machine until you send it.
- `dutchman convert FILE --part N --stop-at-feature K` converts a part with its history cut after
  feature K.
- New `dutchman diagnose FILE`: for a large design that takes hours, runs out of memory, or
  fails in one part, it converts the design part by part on your machine, each part under a
  time and memory limit (`--time-limit`, `--memory-limit`), and writes a ranked report that
  names parts by number only (`diagnose/report.json`, `report.txt`; `local-key.json` maps the
  numbers back to your part names and stays private). A part that hangs, crashes or runs out of
  memory costs only that part, and the report is written as it goes.
- `dutchman convert FILE --part N` (with `--with-children` for a sub-assembly) converts only
  part N, as diagnose numbers it, so a failure that took hours to reach shows in seconds. A
  number the design does not have is refused with the range it does have.
- A conversion that cannot fit in the machine's free memory now also stops once the design is
  read, instead of running for hours, naming the largest parts by number; `--no-memory-check`
  still converts anyway.
- `dutchman repro` goes straight to the failing part of a diagnose report (found in `--out`, or
  given with `--from-diagnose`), and `next-steps.md` names the part number and the kind of
  feature to rebuild.
- **`dutchman doctor <folder>`** checks a whole folder or zip on your machine, with CPU and memory
  budgets, private checkpoints so it can resume, and an anonymous report. Repeat failures are
  grouped by signature. Nothing is sent.
- **`dutchman diagnose --step`** compares a design with its matching STEP export, worst part first.
  A STEP beside the file is found by itself. The comparison limits are advisory for now.
- The desktop app can check a folder and take a matching STEP, and the MCP server adds `doctor`,
  `diagnose`, and `compare_step`.
- Convert project ZIPs and folders directly, with private bounded ZIP extraction, a
  project plan, top-level Inventor assemblies and unused parts, and STEP fallback for
  same-name native files. Report unread SolidWorks assemblies while converting their parts.
- Select a new output folder beside dropped inputs, show Inventor settings only when
  applicable, hide unknown memory, and prefer the newest automatically found SolidCraft CLI.

- Show the project inventory before conversion. Web folder uploads preserve their relative
  paths and share the bounded upload budget; results show the project plan.
- Ignore `~$` lock files in project planning for every CAD format, excluding them from
  conversion, failure and skipped-file counts.
- Bound ZIP directory metadata and declared entry counts before allocation, using the
  same preflight for project extraction and conversion estimates.
- Recognize SolidCraft 0.30 as the newest known minor and default target without an
  installed CLI. The supported window is 0.18–0.30; CI checks the newest 0.30 patch
  and the pinned 0.18.2 release. Designs keep format 23, which 0.30 and older targets open.

### Reports

- Anonymous diagnostic logs include failure stages, error categories, model check counts,
  available referenced curve kinds, and timed decoder preparation phases. Geometry check
  failures stop without repeating the decode; history recovery rechecks the model in memory.
- Group repeated stderr loss notes with a count, including appearance bindings on faces.
  Keep individual details in --verbose, --log, and JSON reports.
- Diagnosis now includes numbered rebuild recipes for Fusion, Inventor, SolidWorks and
  FreeCAD, using round starting sizes and the anonymous failure signature. Unknown feature
  kinds get a generic recipe. A versioned release list can identify exact known failures
  before further narrowing and show a workaround or next-version fix advice.
- Failed desktop cards now offer **Diagnose this file**, with step progress, checkpoint
  resume, the recipe, **Check my small file**, and local **Make the report**.
- MCP adds anonymous `diagnose`, `diagnose_narrow`, `convert_part`, `stop_at_feature`,
  `same_failure` and `make_report` tools, with a paste-in troubleshooting prompt. Reports
  stay local until the user chooses to share them.
- Keep one millimeter placement differences detectable on large bodies by capping the advisory bounds and placement allowance at 0.5 mm.
- Check assembly placements and compare bodies in the selected joint pose so intentional joint placement does not produce look-wrong findings.
- Flag toroidal faces without trim loops when they share a shell with other faces; allow whole tori in their own shells.
- Count empty leaf placements separately from placements with geometry in assembly
  summaries, desktop and web cards, JSON, and doctor. Empty leaves report Degraded
  losses with anonymous part numbers; assembly holders of children are not empty.
- Report a counted Degraded geometry loss when solid regions convert to open sheets.
- Stop counting a possible ten-second macOS version-probe timeout as normal conversion
  work, and retain fractional assembly estimates in seconds_exact.
- Explain Fusion material losses as “Materials and appearances were not carried over.”
- Preserve the largest part-worker count when combining reports from assembly members.
  Clarify that worker counts exclude threads inside SolidCraft checks.
- A failed file's card can show you what a report holds and ask your consent before sending it.
  It sends the anonymous summary when a report endpoint is configured, and says "sent" only after
  a matching receipt. If sending fails, the report stays on your machine.
- Linking a report to Discord is optional, and an update can tell you it fixes a report you sent.
- The MCP server adds `report_preview` and `report_submit` for reviewing and sending reports.
- Sent reports identify the source app from native formats instead of always reporting unknown.
- Cut, prove and shrink private reproduction bundles for model check failures, with local gzip storage and a manifest of retained records and sizes.
- Add diagnose --bundle and anonymous MCP extract_repro and verify_repro tools; offer summary or the private-send card when no proven bundle is available.
- Keep report requests below 25 MiB including multipart overhead, show bundle Send when available, and retain source-app metadata.
- Read CADIR 11 feature histories while continuing to refuse unknown newer versions.
- `dutchman repro` and the MCP `repro` tool make a local minimum-reproduction kit with
  anonymous check facts, private ordinal-to-name lookup, and rebuild instructions.
  Structured check failures are narrowed through independent archive members and CADIR
  subsets without sharing the original design.

### Docs

- The README leads with download, use, and what converts, and its formats list is a table.
  The long guide is split into pages: install, the desktop app, the command line, choosing
  what to keep, formats, feature history, and troubleshooting. Old guide links still land
  on a pointer to the new page.
- `dutchman formats --markdown` prints the formats list as a Markdown table.
- Explain macOS archive download, checksum verification, installation, and first run, and
  make quarantine removal quiet when no flag is present.
- Link the disk image’s first-opening instructions to installation and command-line help.
- Explain how to make a minimum reproduction when the original CAD file must stay private,
  with a step-by-step skill procedure, a paste-ready AI prompt and a generated synthetic
  example of 88 use-curve range findings.
- A manually dispatched workflow converts the CAD files of public, openly licensed repositories
  on GitHub's free runners and reports what converted, what failed, and which layer owns each
  failure. See [Releasing](docs/releasing.md#public-corpus-sweep).

## 0.2.5 (2026-10-30)

### Formats

- Convert FreeCAD TechDraw pages to DXF with `convert --to dxf`, one file per page,
  or select a page with `--page NAME`. Keep neutral view curves, visible and hidden
  line types, dimension labels and measurements, annotations, template frames, and
  resolved title-block text in millimeter page space. Report unsupported content
  and entity counts per page in JSON.
- Leave out Fusion bodies kept only as consumed tools or removed bodies, with their exclusive
  geometry and an Info note. Keep user-hidden component members available.

### History

- A base feature the source proves holds no bodies is reported as not needed instead of
  stopping the part's history.
- One-sided partial solid revolutions keep editable history when their selected profile
  bounds prove the sweep side about the source axis, including reversed FreeCAD revolutions.
  Unproven sides keep the original geometry and report the missing proof.
- Uniform periodic sketch B-splines keep their exact shape as editable closed control splines,
  including equal-weight rational curves. Unequal weights and unsupported interior knots name
  the weights or custom knots missing from SolidCraft's control splines.
- Profile regions with holes made of whole circles replay when unused layout lines cross them.
  The lines stay editable as construction geometry when every active consumer selects
  explicit whole-loop regions.
- A whole-region profile is written with its curves and holes in sorted order, which every supported
  SolidCraft release accepts; older releases refused a profile with ten or more holes as damaged.
- An Inventor split of a body by a work plane maps to a SolidCraft split, and later features
  that select either piece keep their history. A split by a surface is reported as not
  supported yet.

### Assemblies

- Large Fusion assemblies convert with less memory and in less time: each component is cut
  from the decoded design without first copying the whole design. A 33-placement assembly
  peaks at 10.3 GB instead of 12.8 GB and converts in under six minutes instead of ten.
- Fusion components keep the features and parameters cadmpeg identifies as theirs, even when
  features have no output-body links. Features owned by another component stay out, and the
  design's loose-body component keeps root-owned history when it exists.
- Fusion components keep the feature history that builds their bodies: the features that make
  them, their own sketches, and what those depend on. Each component's history is then mapped
  and checked like a single part's, so the report names each component's first blocker instead
  of saying no history was found.
- A joint that cannot hold its parts where the file places them, because other joints already
  place them, is written suppressed. SolidCraft solves the joints when it opens a design, so an
  active conflicting joint moved those parts away from the machine; now they stay where the
  design has them, and the joint is kept for the user to fix or turn back on.
- Keep child placements used to resolve the poses of inserted Fusion designs, and suppress
  conflicting joints so those components stay in place when SolidCraft opens the design.
- Keep body and face appearance bindings on component definitions, including imported and
  stored solids, so every placement inherits their colors and opacity. Write uniformly
  painted faces as a body color, retain mixed face looks, and report bindings left out.
- Slice component models in parallel and reuse identical empty assembly holders. Prepare
  SolidCraft assembly parts in parallel, including per-part replay checks, while
  preserving design bytes and report order. Bound workers with `--threads N` on `convert`,
  `convert-all`, and `watch`, or MCP `threads`; `0` selects automatically and `1` runs serially.
  Part count and available memory cap workers; JSON reports record requested and used counts.
  Failed worker preparations retry serially. Available memory also respects Linux cgroup
  limits and is detected on Windows.
- Parallel part preparation keeps a quarter of free memory (at least 1 GiB) back for the rest
  of the conversion, so a computer with little spare memory runs fewer workers instead of
  running out.

### Desktop app

- Choose Fast, Standard, or Full presets and leave feature history, sketches, or joints out
  under Advanced. Remember choices, restore older geometry-only settings, and keep Convert
  visible while settings and results scroll.
- Show memory and time estimates beside queued files, check memory before converting, and
  offer a lighter preset or a one-run override when a design may not fit.
- Show history Info messages on result cards, including assembly history left out by Standard.
- Move Report a problem beside the theme switch in the header. Explain memory warnings in
  two sentences using only the file name, and keep the dialog buttons in one row.
- Show under 0.1 GB and under a minute for small estimates in the app and CLI, using the
  same formatter and rounding longer times up to whole minutes.
- Release builds check for stable updates at startup and hourly using GitHub's conditional
  releases feed. A header button offers release notes and the appropriate download or package
  manager command, with persistent skip and three-day reminder choices and update settings.
- Homebrew and Scoop updates wait for the new package version. Homebrew updates in the
  background with live output and restart controls; Scoop confirms a close, update, and reopen
  hand-off so Windows can replace the executable, and reports failed updates once on restart.
  Failures retain a copyable command. The Homebrew cask is `dutchman-cad/tap/dutchman-convert`.
- Explain installed SolidCraft versions in a desktop header pill and beside the CLI target line,
  with download guidance for minors before 0.18 and history guidance from writer gates.
  The pill opens target settings and release guidance, and adapts to narrow windows.
  JSON reports include the newest known SolidCraft release and installed-version status.

### Command line and install

- Add Fast, Standard, and Full conversion presets, with history, reference-sketch, and joint
  choices. Standard budgets assembly history against available memory; Full never drops it
  for memory. FreeCAD output honors the history choice only.
- Estimate conversion memory and time before decoding. Offer a lighter preset interactively,
  or refuse an over-budget run with exit 2; `--yes` disables prompts and `--no-memory-check`
  bypasses the guard. JSON reports include estimates and effective choices. MCP accepts the
  same choices and a `dry_run` pre-read that writes nothing.
- Elapsed time during a conversion also reads in hours and minutes past a minute, such as
  `7261 s (2 h 1 min)`, on the command line and in the desktop app.
- Memory estimates for Fusion designs are calibrated on more measured conversions, including a
  large single design with 1,500 parts and runs on Windows, so the estimate no longer falls
  short of a conversion's real peak.
- Default SolidCraft output uses `.sc` for targets 0.25.1 and newer, and `.solidcraft`
  for older targets. Explicit `.sc`, `.solidcraft`, and `.solvecraft` outputs are accepted.
  Batch conversions, the desktop app, MCP, and web downloads use the same naming rule.
- Cache SolidCraft CLI versions within each process and across runs, with a three-second
  probe limit. An explicit target with verification off uses only cached versions in reports.
- Target the installed SolidCraft release, even with verification off, or the newest release
  known at build time (currently 0.27.0). Dutchman is made for releases from the last two
  weeks, currently 0.18.2–0.27.0 (the window never starts below 0.18.2, the oldest accepted
  target). Features a target cannot open keep the original geometry with a named reason.
- Counterbores and countersinks write their explicit flat tip for targets 0.22.1 and newer,
  the first SolidCraft release that applies a drill-point angle to them.
- Read available memory without launching PowerShell on Windows or vm_stat on macOS.
  Diagnostic heartbeats now record process memory and CPU time on Windows and macOS,
  as they already do on Linux, and Windows diagnostic logs include total memory.
- Decide memory refusals before decoding, and let Standard convert parts and assemblies
  without history when only the history-free estimate fits, with one Info explanation.
- Show the SolidCraft target and discovered version in conversion JSON and text reports.
- Name default diagnostic logs in UTC without a timestamp subprocess, and remove Windows
  shell probes for diagnostic OS and total-memory metadata. Document null Windows and
  macOS heartbeat resources under the workspace's unsafe-code ban.
- On Windows, Dutchman finds `solidcraft-cli` in the folder the SolidCraft installer recorded in
  the registry, so a SolidCraft installed to a folder of your choice is found and its history
  check runs. The desktop app's hint when none is found names `SOLIDCRAFT_CLI` and asks for the
  full path of `solidcraft-cli`.

### Reports

- Save anonymous diagnostic JSONL logs during conversion, including stages, resource heartbeats,
  Fusion member sizes and decode attempts, and final loss counts. CLI, MCP, and desktop settings
  support fixed diagnostic folders with ten-log retention; the app reopens unfinished logs after
  a restart. Each record is flushed immediately and synced at least every five seconds.
- Use a fixed process-memory floor when estimating conversions, so keeping history no
  longer multiplies that overhead. Refit tiny Inventor and SolidWorks floors and FreeCAD's
  content cost from Windows and macOS measurements. Keep time estimates separate from
  memory's history multiplier.
- Tighten measured RAM bands and give multipart Fusion a separate time band. JSON adds
  memory_band and nullable time_band while retaining the legacy shared band; text estimates
  show separate coverage and identify uncalibrated time estimates.
- Estimate tiny conversions in fractional seconds, with format and host startup costs
  separate from content work and Windows verification startup. JSON adds `seconds_exact`
  while keeping integer `seconds`; unsupported timing bands remain null and text remains
  “roughly”. Memory estimates and calibrated multipart Fusion timing are unchanged.
- Multipart Fusion archive time estimates account for requested part workers, with a serial
  component and the converter's CPU and memory limits. Memory estimates are unchanged.
- An assembly's JSON report lists each part's history under `history.parts`: its name, whether
  its history was written, checked, partial or flattened, the first blocker, and how many of
  its features mapped.
- Name and compare SolidCraft by minor version in the desktop app and CLI. JSON
  `solidcraft.target` and `known_newest` visibly change from `x.y.z` to `x.y` strings;
  `found` keeps the installed full version. Patch-sensitive writer gates remain intact.
- Resolve and checksum-verify the latest stable patch of the newest SolidCraft minor
  during CI roundtrips. The oldest window release stays pinned.

### cadmpeg

- The cadmpeg pin moves from `2e01486` to `7f08434` on raykholo/cadmpeg, which carries changes
  ahead of their upstream merge. Fusion components own the bodies their body containers hold,
  and operation-table poses apply the same way to every occurrence of a definition, so
  assemblies are placed closer to the design. Inventor derived parts read their stored bodies,
  positional two-section lofts are read, and rectangular patterns keep their suppressed
  instances as skipped grid positions. SolidWorks parts with unusual edge topology are refused
  rather than read wrong. Fusion extrude, fillet, split and loft selections stored as native
  links are resolved, Fusion files saved offline open, and Fusion mesh bodies that cannot be
  decoded are reported as such. Fusion extrude profiles resolve to sketch regions in more
  designs, a Base Feature that holds a stored solid becomes a typed base body (written as a
  checked SolidCraft import), components whose occurrence frames are stored separately are
  placed correctly, Fusion Generic appearances keep their transparency, large archives are read
  one design at a time, and a design inside an archive that fails to read is read once, not
  again at every place it is used. Inventor schema-15 parts are read, and SolidWorks constant-
  radius rolling-ball blends and intersection edges are read more exactly.
- A rectangular pattern that skips grid positions is not mapped yet: SolidCraft's rectangular
  pattern fills the whole grid. The report names the pattern and how many positions it skips,
  and the part keeps its exact geometry.

### Docs

- Lead the README with desktop screenshots, downloads, and a three-step conversion walkthrough;
  keep compatibility and history details in the guide.
- The README's download table links the universal Mac command-line archive for Apple silicon
  and Intel, beside the universal desktop disk image, now that a release carries it.

## 0.2.4 (2026-10-29)

### History

- FreeCAD MultiTransforms containing mirrors keep editable history as ordered mirror and
  pattern features when replay matches the original, targeting SolidCraft 0.25.1 or newer.
  Older targets keep the original geometry with `needs SolidCraft 0.25.1 or newer`
  for chained stages; single-stage mirrors and patterns remain available.
  Full-turn circular patterns omit a
  repeated seed endpoint while retaining every distinct instance.
  An unfinished replay check keeps the original geometry for these patterns.
- Whole-sketch hole placements exclude construction geometry, so reference origin points
  do not create extra holes. Explicit entity selections retain construction locations.
- Constant-radius FreeCAD additive and subtractive helices keep their sketch profiles,
  axes, pitch/height/turn laws, handedness, and reversed travel as editable coils when
  targeting SolidCraft 0.25.1 or newer. Older targets preserve the original geometry and
  report the required version. Conical helices and spirals report the missing coil option.
- Choose the target release with `--solidcraft-version x.y.z` on `convert`, `convert-all`,
  or `watch`, or `solidcraft_version` in MCP. The default is the found verification CLI's
  version, else 0.18.2; with `--no-verify`, it defaults to 0.18.2. Targets below 0.18.2 are
  refused. Counterbore and countersink holes retain flat bottoms on newer targets too.
- Skip unused FreeCAD binders and datum helpers with an Info note. Carry used datum
  placements through resolved sketches, pattern axes, and datums, and explain unresolved uses.
  Keep helper Info notes when another feature or replay check flattens the history.
- Respect hidden FreeCAD containers when filtering bodies, including children marked shown.
- Preserve supported spreadsheet formulas and qualified parameter references as live SolidCraft
  expressions. Omit text cells silently, identify unused numeric cells, and report specific
  reasons when expressions must retain their evaluated values.
- FreeCAD sketches with negative horizontal or vertical distances replay with positive
  dimension magnitudes, preserving their solved positions and signed parameter expressions.
- Keep editable features before the first blocking feature, plus resolved sketches, hidden
  beside the visible imported final shape. Reports name the blocker, count retained features,
  and distinguish partial replay from verification of the full history.
- Retain a replayable timeline for correction when its final shape differs from the source.
- Retry sketches that fail replay without constraints, retaining their solved geometry and
  reporting the lost constraints.
- Keep resolved reference sketches in parts and assemblies even when no body-building
  feature or source timeline can be retained.
- Convert stored geometry as an imported base body, keeping later mappable features.
  Report imported solids as Info, without a flattened-history warning when no recipe exists.

### Assemblies

- Convert FreeCAD assemblies that link Bodies and Parts in other `.FCStd` documents, finding
  siblings first and reporting missing parts by name. Keep grounding and supported joints.
- Place FreeCAD link-array elements once, without duplicate LinkElement occurrences.
- Fusion components and bodies the design hides open hidden in SolidCraft: a hidden occurrence,
  or one whose part holds only hidden bodies, is placed hidden instead of shown, and can be
  shown again there. A part with shown and hidden bodies is still shown whole.
- Group each top-level design's features into a named timeline folder when an assembly
  contains multiple designs, keeping feature order and leaving joints outside folders.

### Desktop app

- **Report this on GitHub** opens for signed-in GitHub users again. A long filled-in link made
  GitHub answer "406 Not Acceptable"; the link now stays under 4,000 characters, a report that
  does not fit is copied for you to paste, and a very long error message is shortened in the
  form (the anonymous report keeps all of it).

### Reports

- A design whose faces SolidCraft merges (faces that share one surface) is no longer reported
  as missing faces. The history check compares area and volume, so an open-shell warning
  there is no fault when they agree; unmeshable faces, bodies inside out, solids without
  volume, and solids that geometry-only output opens as open shells are still reported.
- Reads and conversions show their stage, designs read when available, and elapsed time, with a
  still-working heartbeat every five seconds. Desktop cards show a reading progress bar
  when the design total is known. CLI progress goes to stderr, as JSON lines with `--json`,
  and is hidden by `--quiet`; stdout keeps its final report. Fusion `.f3z` member counts
  are not available yet.

### cadmpeg

- The cadmpeg pin moves from `e06fa52` to `2e01486`. Fusion designs whose sweeps or rotational
  supports failed cadmpeg's model checks convert now. Inventor holes are drilled the way the
  hole points (they used to replay outside the part and fall back to exact geometry), browser
  work planes are read as datum planes, and a split of a solid is read and reported as not
  mapped yet. SolidWorks parts keep their stored face senses.

### Docs

- The container image (`ghcr.io/dutchman-cad/dutchman:X.Y.Z` and `:latest`) is published when a
  release is published, from that release's own archives, instead of when its tag is pushed,
  so a draft release never reaches the registry.
- Build macOS release and nightly targets in parallel, reuse their checked archives for the
  universal disk image, and share per-target Rust caches between nightly and release builds.
- Mac command-line downloads include one universal archive for Apple silicon and Intel.
  Release notes link it alongside the universal desktop disk image; per-chip archives
  remain available for Homebrew.

## 0.2.3 (2026-10-28)

### Formats

- FreeCAD parts no longer lose faces bounded by trimmed elliptical (or other trimmed) edges:
  leaving out hidden intermediate shapes kept the edge's curve but dropped the construction
  and full curve it is cut from, so the edge, its loop and its face were left out of the
  geometry.

### History

- FreeCAD fillets and chamfers can use edges of their base feature's stored shape, with
  each edge proven on SolidCraft's replay before the blend. Hidden intermediate shapes
  remain left out of the converted geometry.

### Assemblies

- A Fusion joint from a part inside one copy of a component placed more than once is left out
  when another joint already holds that copy itself to the same occurrence, as a rigid group
  holding both stores. It held the copy a second time, with another frame, so one of the two
  joints could not hold.
- A Fusion joint between a component and a part inside it, as each rigid group stores one for
  every member, moves the inner part and keeps the component where the design places it.
  Inserted designs anchoring their own rigid groups were moved to meet their parts, losing
  their placement in the assembly.
- A Fusion joint between a copy of a component placed more than once and a part inside that
  copy is the component's own joint, written through its first copy like the part. It joined
  the copy to the first copy's part, so every later copy moved onto the first.
- Joints that reach nothing placed, such as a design placed where it is stored that holds its
  parts in a rigid group, are placed from the outermost occurrence they join, which stays
  where the file puts it. They started from whichever joint came first, so a part-to-part
  joint could fix both parts where they were stored and leave the design's own joints
  unmet.
- A joint that moves a component leaves the parts inside it that other joints already placed
  where those joints put them. In a Fusion rigid group listing a design's parts before the
  component holding them, the later joint moved the parts away from the earlier ones.
- Fusion components the file places at the pose it shows them in stay there: their joints
  are checked where they are instead of moving them back to where they were inserted. A
  printer assembly's linear carriages, idler washers, and electronics now open where the
  design shows them.

### cadmpeg

- The cadmpeg pin moves from `fb1cd0a` to `e06fa52`. SolidWorks parts that 0.1.5 read and 0.2.0
  to 0.2.2 read empty, with fewer bodies, or failing cadmpeg's edge checks read again: bytes
  inside other records no longer hide or refuse a part's bodies, arcs stored past the seam keep
  their range, and solid snapshots stored with features are no longer read as sketches. Fusion
  reads rigid groups and their joints in full, with members mated aligned, and binds joint
  operands in other designs, in nested components and in merged member designs to the exact
  occurrence; places designs inserted at the top of an assembly at their current pose, not
  where they were first inserted; reads construction planes from their solved placement, typed
  local component occurrences, qualified and legacy external placement frames, edge flanges
  that meet at a corner, localized hole scopes, and through-all hole extents with drill tips;
  shares one definition for each merged external design; and reads fillet face groups, sketches
  placed on entities, parameters with detached owners, and pipe scopes. Inventor projects
  attached plates with their bends, sheet-metal corners that change nothing, mirrors about a
  work plane, single moves and rotations of bodies (which Dutchman reports as not mapped yet),
  and more revolves. NX reads change streams against their embedded schema. FreeCAD applies
  part and link placements once and counts a shell as closed when each edge is used as often
  each way. STEP output recovers edge curves a model leaves out, keeps the faces it can bound
  as surfaces when a body cannot be written whole, writes solids as advanced B-rep
  representations, and leaves a collapsed edge without a curve out of its loop. Fusion also
  places local occurrences at the root of a design, and external occurrences, at the pose the
  design shows them in, from the records that store that pose, instead of where they were
  inserted; when those records disagree, the ones that list the most owners decide. Inventor
  rectangular feature patterns with fixed spacing, in one or two directions, convert as
  SolidCraft rectangular patterns; Combine is read as a Boolean of bodies, which Dutchman
  reports as not mapped yet. SolidWorks parts that fall back to their display meshes keep them,
  and report that the meshes carry no exact geometry.

### Known issue

- A very large Fusion assembly can need more than 24 GB of memory to convert
  ([#227](https://github.com/dutchman-cad/dutchman/issues/227)); on a machine with less, the
  system stops the conversion before it writes anything.

## 0.2.2 (2026-10-26)

### Known issue

- Some SolidWorks parts that 0.1.5 read still decode empty, fail cadmpeg's edge checks, or come
  through with fewer bodies (reported as losses, not as a clean conversion); a fix is in
  progress in cadmpeg. If 0.1.5 worked better for a part, keep using it for that part for now.

### History

- Merged designs that reuse a parameter name keep their own references: an expression follows
  the parameters it depends on to their new names instead of naming another design's
  parameter of the same name. Such renames are reported as information, and only names
  SolidCraft cannot use are reported as changed.
- The SolidCraft replay check allows for the error in SolidCraft's measuring mesh, which grows
  with each body's area and size, and also compares body areas. Curved parts such as lofts and
  revolves that rebuild exactly are now verified instead of flattened.

### Assemblies

- A design's own component that holds no bodies and no other components is placed as an empty
  component, when every body of the design belongs to a component, instead of the whole design
  converting as stored geometry.
- A joint between two parts inside one copy of a component placed more than once is converted
  once, as that component's own joint, instead of being left out. A joint from such a part to
  something outside its copy holds the whole copy, with a note.
- A joint to a part inside a design inserted into a component, which Fusion names by the
  part's key alone, joins that part instead of the component that holds it.
- A component that is empty in the source is written as an empty component, so the joints to
  it are kept.

### Desktop app

- On macOS the app is shown as **Dutchman** in Launchpad, the Dock, Finder and the menu bar, so
  Launchpad no longer cuts its name short. Its file stays `Dutchman Convert.app`.

### Command line and install

- On macOS, `brew install --cask dutchman-cad/tap/dutchman-convert` installs the Dutchman
  Convert app in Applications.
- Homebrew installs pour a ready-made bottle on macOS and Linux, so they no longer need Xcode
  or current Command Line Tools.
- Dutchman Web can link converted designs directly to the SolidCraft web app with
  `--solidcraft` (`DUTCHMAN_WEB_SOLIDCRAFT`), using a same-origin path. Cards show
  **Open in SolidCraft**, and API outputs include `open`; FreeCAD macros keep only their download links.
- `dutchman-web --output-dir <dir>` also saves each converted design in a folder, such as a
  mounted network share, keeping its uploaded folders and name and numbering it rather than
  replace a file already there. Each result says where its design was saved.
- `dutchman-web --base-path /dutchman` serves every page and API route under that path, so it
  can share one address with other services behind a reverse proxy.

### Docs

- Add a Compose example for SolidCraft, Dutchman Web, and a watched NAS inbox on one origin.
- The release and nightly workflows download only Dutchman's own archives, so the container
  image's build record no longer stops the draft release.

## 0.2.1 (2026-10-25)

### Known issue

- Some SolidWorks parts that 0.1.5 read still decode empty, fail cadmpeg's edge checks, or come
  through with fewer bodies (reported as losses, not as a clean conversion); a fix is in
  progress in cadmpeg. If 0.1.5 worked better for a part, keep using it for that part for now.

### Formats

- Show cadmpeg's published headline level beside reader status in the CLI, MCP formats
  report, desktop format list, README and guide.
- A STEP file of one part goes into the SolidCraft design as it is, instead of being read by
  cadmpeg and written again as STEP: nothing is lost on the way, and the report no longer lists
  the writer's STEP losses. A STEP assembly of several parts still converts part by part into
  components.

### History

- A fillet or chamfer on edges a sheet-metal base flange generated maps the same way as one on
  an extrusion's generated edges: a sketch point's side edge runs the flange's thickness on the
  side it is drawn, and each edge is proven on SolidCraft's rebuilt body before the blend is
  written.
- A fillet or chamfer left unmapped for its edges says which case it is: a selection cadmpeg
  does not resolve to edges yet, edges only partly resolved in its input topology, or edges of
  the final body.
- A fillet or chamfer on edges an extrusion generated maps when cadmpeg names them by the
  sketch entity that made them, as it does for Inventor: a sketch point's side edge, or a sketch
  line's edge where the extrusion starts or ends. Each edge is proven on SolidCraft's rebuilt
  body before the blend is written.
- A counterbore, countersink or chamfered hole with a drill point at its bottom says why it is
  not mapped: SolidCraft holes take a drill point only on a plain drilled hole, and ignore it
  on one with an entry recess, which would leave the cone out of the geometry.
- An extrude, revolve or other sketch feature whose profile cadmpeg gives as whole sketch
  regions no longer makes a design SolidCraft refuses as damaged ("invalid analytic offset
  topology or boundary reference"). The one loop of a one-loop sketch is written as every
  profile. Otherwise each boundary is written in the order SolidCraft finds it:
  counter-clockwise, from its leftmost point. This affected Inventor parts read with cadmpeg's
  sketch-region profiles.

### Command line and install

- Each release is also published as a container image, `ghcr.io/dutchman-cad/dutchman`, for
  amd64 and arm64, tagged with its version and `latest` (nightly builds as `nightly`). It holds
  the same binaries as the Linux downloads; [docs/docker.md](docs/docker.md) covers pulling,
  converting a mounted folder, the MCP server, and updating. Linux downloads are built on
  Debian bookworm, so they run on systems with glibc 2.36 or newer.
- Run Dutchman in Docker: the `Dockerfile` builds an image with `dutchman` and `dutchman-mcp`
  for x86_64 and ARM64 Linux, optionally with SolidCraft to check histories
  ([docs/docker.md](docs/docker.md)).
- Convert from a browser with `dutchman-web`, a web server for a self-hosted Dutchman: drop
  design files or a project zip, read each file's report, and download the designs. Uploads are
  converted as `convert-all` converts them and deleted after a while; a password and upload
  limits are settings. The Docker image includes it, and `compose.yaml` runs it on port 8080
  ([docs/web.md](docs/web.md)).
- `dutchman watch <inbox> --out-dir <dir>` converts files dropped into a folder, for a
  self-hosted Dutchman on a shared or network folder. It checks the folder on an interval,
  waits until a file stops changing, converts it into the output folder with its report beside
  it, and never converts the same content twice (also after a restart). A file that fails
  gets a `.failed.json` report and is tried again only once it changes. The inbox is never
  written to. `--once` converts what is ready and exits, for cron and scripts.
- Dutchman Web shares zip limits across each upload, limits uploads being received, and
  refuses new jobs when saved data or available disk space reaches its configured limit.
  Data folders are checked for private access on Unix, and browser uploads check their origin.
  The web guide explains HTTPS setup for HTTP basic authentication.
- Linux release and nightly archives include `dutchman-web` alongside the command, MCP server
  and desktop app.

### Reports

- The geometry-only retry leaves out parameters as well as history and sketches before it checks
  the model, so a design whose parameters repeat a name (as merged Fusion multi-document
  archives can) converts as geometry; the report says parameters were left out.

### cadmpeg

- The cadmpeg pin moves from `66550bb` to `fb1cd0a`. Fusion keeps nested local component
  placements, more resolved face selections, and compact coil handedness; reads designs whose
  exact edge curves end slightly away from their vertices (as in some large multi-part
  assemblies) instead of refusing them; gives each design merged into a multi-document
  archive its own parameter scope; and assigns sketches to their components. Inventor reads
  more extrusion and hole extents, full revolves about a work axis, center-point holes,
  spotfaces and hole end targets, oriented chamfers, circular sweeps, unguided two-section
  lofts, closed sketch splines, stored-body base features, and bend-free sheet-metal plates as
  base flanges, and resolves more extrusion profiles and fillet and chamfer edge selections.
  SolidWorks corrects compact-curve edge orientation. Creo preserves plane axes and boundary
  orientation, avoids ambiguous operation states, reads circle radii from type-4 dimensions,
  and binds two-cap circular sweeps. FreeCAD reads point symmetry and improves mesh placement,
  spline domains, joint angles, Body visibility, and document restoration. STEP keeps
  unclaimed bodies, corrects replica transformations, and writes reflected conic pcurves as
  exact rational splines.

### Docs

- Each pull request adds a changelog fragment; release preparation assembles the fragments
  into one ordered entry, and CI checks fragment headings and repeated release headings.
- Tagged builds now create a draft release with short highlights, downloads, and a link to the
  full changelog.

## 0.2.0 (2026-10-25)

### Known issue

- Some SolidWorks parts that 0.1.5 read now decode empty, fail cadmpeg's edge checks, or come
  through with fewer bodies (reported as losses, not as a clean conversion); a fix is in
  progress in cadmpeg. If 0.1.5 worked better for a part, keep using it for that part for now.

### Formats

- Convert CATIA `.CATPart`, Creo View `.pvz`, Rhino `.3dm`, ACIS `.sat`/`.sab`/`.smt`/`.smb`,
  and STEP `.step`/`.stp` through the geometry path. Creo and NX parts (`.prt`, including
  numbered Creo saves) are recognized by contents and report when geometry reading is not
  supported yet. SolidWorks assemblies remain recognized without a reader.
- IGES `.igs`/`.iges` files are recognized and refused before decoding, with directions to open
  them in SolidCraft directly (File > Import). SolidCraft's own importer sews their faces into
  solids; cadmpeg does not yet. IGES refusals do not invite test files.
- The CLI, JSON reports, and desktop app show whether each format reads geometry, opens without
  geometry, is recognized without a reader, or should be opened in SolidCraft directly.
  `dutchman formats` lists that status alongside what Dutchman converts. After a refused
  conversion (except IGES) or a history that did not fully map, one invitation links to
  test-file recipes and private help with wrong conversions. `--quiet` hides it; JSON output
  contains no invitation.

### History

- Constant-radius fillets and equal-setback chamfers map from proven feature input edges on any
  prior history: their input edges are matched on the body SolidCraft rebuilds from the history
  before them (one replay per design), and are refused, saying why, without `solidcraft-cli`.
- A Fusion constant-radius fillet with a tangency weight of exactly 1 maps as a circular
  fillet, its blend being circular in section, with an Info note ("tangency weight 1.0 treated
  as a circular fillet"). Other weights are still refused.
- Sheet-metal edge flanges map supported dimensions on unchanged rectangular base sheets using
  proven input-edge midpoint picks. Other edge flanges say why they are not mapped when their
  edge is known only after bending. Hems say why their developed length or rolled, teardrop, or
  unresolved form has no SolidCraft equivalent.
- Sweeps accept single-curve whole-sketch paths and guide rails, and report specific reasons
  for unsupported corner transitions, section laws, tangent extension, and simplification.
- Lofts map in more forms: surface lofts become SolidCraft surface lofts, and ruled lofts
  through two sections map. Loft rails share the sweep path reader, so a single-curve
  whole-sketch rail maps and each unsupported rail kind gives its own reason.
- Hole history keeps chamfered entries and ISO metric thread labels on tapped holes (thread
  details SolidCraft has no field for are reported, not blocking), and names the unsupported
  hole forms, placements, and ends it refuses.
- Revolves keep more of their history: unequal sides that add up to a full turn, surface
  revolves short of a full turn, and an axis drawn in the profile's sketch (kept as that line).
  Ends at a face, vertex, or body and other face makers stop the history with a reason that
  names them.
- Patterns map named bodies, planar sketch paths, regular explicit offsets and angles, and two
  linear composite stages; unsupported pattern options receive specific refusals.
- Sketch history carries bounded conics, rational quadratic Béziers, equal-weight splines, and
  more geometric relations and dimensions; unsupported constraints retain counted, specific
  loss messages.
- Body mirror patterns and body booleans (join, cut, or intersect, optionally keeping the
  tools) map to SolidCraft. Shells and drafts, shape-replacing mirrors, and threads without a
  resolved standard and pitch say why they are not mapped.
- Flattened designs keep mapped sketches with resolved planes, hidden for reference after the
  imported geometry, and report how many were kept or left out.

### Assemblies

- A joint Dutchman does not convert is reported by the output that leaves it out. A FreeCAD
  macro (`--to freecad`, experimental) builds cylindrical, ball, distance, and other joints
  SolidCraft output leaves out, and no longer reports them as dropped.
- An assembly keeps the sketches of its own file, hidden for reference in the design itself,
  with the parameters their dimensions use; they were left out before without a note.
- A joint whose connector frames point the same way (its CADIR operands' `frame_sense:
  "aligned"`) is written as a flipped SolidCraft joint, and a part a joint places meets its
  other part z to z rather than face to face. A Fusion robot arm's gripper mounted on its wrist
  this way had been turned over into the wrist.
- When the source grounds none of the parts a set of joints ties together, Dutchman grounds the
  fixed side of that set's first joint, so SolidCraft's solver holds the set where the source
  places it, and the report names the occurrence as inferred (`Info`, `joints`).
- A Fusion design's root component is grounded where it is: the document's own, and the root of
  each design inserted into it, held by the occurrence that inserts it. Both were left free to
  move.
- Experimental FreeCAD macros rebuild assembly joints in the Assembly workbench (the fixed,
  revolute, and slider joints SolidCraft gets, through sub-assemblies, plus cylindrical, ball,
  distance, parallel, perpendicular, and angle joints between directly placed parts), with
  connector frames, limits, and grounding; if solving fails, the parts keep their stored
  placements.

### Desktop app

- When macOS blocks SolidCraft's first run, the CLI and desktop app explain how to allow it in
  Finder or System Settings and try the check again, without changing quarantine.
- The desktop app is named **Dutchman Convert**, part of Dutchman CAD: its window title and
  heading, and on macOS **Dutchman Convert.app** with a "Dutchman Convert" disk image volume.
  The commands (`dutchman`, `dutchman-gui`, `dutchman-mcp`), their subcommands, the settings
  and the download file names are unchanged. A Mac with 0.1.5 or earlier keeps
  `/Applications/Dutchman.app` until it is replaced.
- The macOS disk image opens on an installation window: Dutchman and Applications side by side
  with an arrow between them on Dutchman's own background, and the read-me below. If the window
  cannot be laid out while packaging, the image is built plain as before.
- A file that fails says what to do next: **Report this on GitHub** opens the **A file didn't
  convert** form filled in with Dutchman's version, the system, the error with its stage and
  upstream, and the file's anonymous report (copied to paste when it is too long for the link).
  The form had come back with its report and stage boxes empty.
- The line naming the SolidCraft that checks history stays on one line (the whole of it on
  hover): a long path to `solidcraft-cli` wrapped onto several lines and pushed the Convert
  button out of view at the window's default size.
- The desktop app prints `--version` and `--help` without opening a window, shows its version
  in the title, and has a **Report a problem** link to the **A file didn't convert** form. An
  unreadable-file error links to that form too.

### Command line and install

- Install with Homebrew (`brew install dutchman-cad/tap/dutchman`) or Scoop (`scoop install
  dutchman-cad/dutchman` after `scoop bucket add dutchman-cad
  https://github.com/dutchman-cad/scoop-bucket`); both follow each release.
- Convert with `dutchman part.f3d`, optionally followed by an output path. `convert` also
  accepts no output: it derives the path beside the input from `--to`. Existing derived outputs
  are kept (exit 2) unless `--force`; explicit outputs still replace by default. `--force`
  conflicts with `--no-clobber`, and a default cannot replace the input.
- Run installed Dutchman CAD tools with `dutchman <tool>`: executables named `dutchman-<tool>`
  next to the command take precedence over those on `PATH`. Help lists installed tools and
  versions. An installed Pilot takes precedence over the built-in Pilot and accepts its own
  flags. The std-only `dutchman-launcher` crate supplies a tiny `dutchman` front command for
  Pilot-only installations.
- `dutchman pilot` runs [Pilot](https://github.com/dutchman-cad/pilot) 0.1.0-beta.1: `dutchman
  pilot --help` lists its commands, and `dutchman pilot how "round all edges 3 mm"` shows
  example calls.
- Directory conversion keeps the newest numbered `.prt.N` save per part and reports older
  revisions as skipped. Numbered saves use the part's base output name and keep existing
  outputs.

### FreeCAD output (experimental)

- `dutchman convert --to freecad` (and `convert-all`, the MCP tools, and the desktop app's
  output choice) writes a FreeCAD rebuild macro (`.FCMacro`) instead of a SolidCraft design: it
  rebuilds the mapped history through FreeCAD's public scripting API and keeps the original
  geometry as embedded STEP, which it restores when the rebuild fails or differs. By default,
  Dutchman does not run FreeCAD, so these histories are unverified. Geometry whose STEP uses
  replicated trimming curves (`CURVE_REPLICA`), which crash FreeCAD 1.1's reader, is refused.
- Experimental FreeCAD macros keep a mapped history prefix and hidden reference sketches when a
  later feature cannot be rebuilt, retaining the final STEP shape.
- Write experimental native FreeCAD documents with `--to fcstd`, or check macros with `--to
  freecad --verify`, using bounded headless execution and per-part volume and bounding-box
  verification.

### cadmpeg

- The cadmpeg pin moves to `66550bb`. Fusion keeps parameters whose frames cannot be read as
  native-only instead of failing, reads more parameter expressions and every component context
  binding, places components bound through unregistered links, and reports ambiguous face
  appearances instead of failing. As-built joints carry slider limits, their limit references,
  and rest positions; rigid as-built joints and rigid groups of any size read, with each group
  member held to the first. Fillets with unit-bearing tangency weights stay native, extrude
  profiles resolve from circle-bounded and cap faces, rectangular face patterns keep both
  directions, feature patterns name the feature they repeat, and base flanges read thickness
  from their sheet-metal rule. Failed manifests say where framing stopped. Inventor 2019 and
  later parts carry history, newer assemblies place parts, and more sketches close through
  tangent-relation hints on either operand, other solver hints, and equal-length relations;
  thread annotations become cosmetic threads, and Thicken joins through selection lists.
  SolidWorks keeps native CAD state, as do Fusion, Creo, and NX. Creo 11–13 order tables read,
  and Creo View geometry becomes available. FreeCAD compounds of closed solids read as solids,
  fillets and chamfers keep edge ends on vertices, and document restoration improves. STEP/ACIS
  gains face boundary curves on their edges' ranges, more reversed ACIS curve families, fixes
  to ASM intcurve pcurves, and evaluable procedural faces (including a coil's swept face)
  written as sampled B-spline surfaces. Across formats, feature input edges carry their
  historical geometry, edges bounding selected faces keep their geometry, and joints carry
  connector frame sense on their operands.
- CADIR versions 8, 9, and 10 are read.

### Docs

- The README and guide link the Dutchman CAD Discord for questions and help.
- The issue forms' privacy box says that links to files that are already public are welcome; it
  asked for no file names at all, which kept a reporter from linking the public file that
  failed.
- A second issue form, **A file didn't convert**, reports one file: its format, the versions,
  the operating system, what was expected and what happened, and that file's anonymous report.
  Both forms list FreeCAD documents (`.FCStd`), and the conversion skill does too.

## 0.1.5 (2026-10-22)

### Inventor history, and FreeCAD in stable builds

- Dutchman builds against cadmpeg at one tested commit of its `main` branch (60b6065), the
  same for every cadmpeg crate, instead of waiting for cadmpeg releases. That brings Inventor
  extrude profiles resolved to sketch profiles and regions (trimmed curves included), with
  arcs, polygons and more sketch constraints, so Inventor part histories replay; FreeCAD
  bodies read as FreeCAD shows them; Fusion component names and joint motion; FreeCAD
  spreadsheet values; and fixes to how ASM pcurves, torus pcurves and tolerant edges are
  read. The nightly build still takes cadmpeg's latest `main`. Building from source works as
  before, with `cargo install --git`. Reports name the cadmpeg version with its commit
  (`0.6.3+60b6065`).
- FreeCAD documents (`.FCStd`) convert in stable builds: the `freecad` feature of `dutchman`
  and `dutchman-gui` is on by default. A build without it (`--no-default-features`) says it
  leaves FreeCAD files out and where the release builds are.

### Feature history

- Holes: counterbores and countersinks at a sketch's points, through all or to a
  flat-bottomed depth; holes at a directed position without a sketch, on an axis through the
  cap of the extrusion before them, at selected sketch points and centers, with a drill-point
  form, and ending at that earlier cap. Tapered holes, and counterbores or countersinks with a
  drill point, are not mapped yet.
- Extrudes that start or end at a planar face of an earlier body, one-sided extrudes with a
  taper, and start offsets against the sketch normal; two-sided revolves with equal angles.
- Sweeps carry an end scale and a fixed-binormal orientation, and sketch profiles can sweep
  into surfaces; taper, corner transitions and changing sections are not mapped yet.
- Lofts end at a point or vertex, and several sections may be profiles of one sketch.
- Coils map to SolidCraft coils: along any axis, up or down it, of round or square section,
  inside, centerd on or outside their path, turning either way. The report says why a tapered
  coil, a flat spiral or a coil of triangular section is not mapped: SolidCraft's coil has no
  such option. When cadmpeg's STEP writer leaves out a helix surface (the swept face of a
  coil or thread), the report says so in plain words (`Degraded`, `geometry`).
- Circular feature patterns over a partial turn map, with copies at both ends of the span.
- Selected sketch profiles that cross themselves map through the regions they split into;
  a native profile pick resolves when even-odd nesting gives one region with its holes.
- A solid line drawn across a sketch profile from one point of its boundary to another, such
  as the diagonals of an Inventor center-point rectangle, is written as construction when the
  sketch's profile table takes that profile whole, and the report counts them (`Info`).
- More holes map: at a directed position without a sketch, on an axis through the cap of the
  extrusion before them, at selected sketch points and centers, with a drill-point form, and
  ending at that earlier cap. A tapered hole is not mapped yet.

- The report says why a tapered coil, a flat spiral or a coil of triangular section is not
  mapped: SolidCraft's coil has no such option.

- Extrudes that start or end at a planar face of an earlier body, one-sided extrudes with a
  taper, start offsets against the sketch normal, and two-sided revolves with equal angles
  map to SolidCraft.

- Sweeps now carry end scale and fixed-binormal orientation, and sketch profiles can sweep into
  surfaces; taper, corner transitions and changing sections remain unmapped.

- Selected self-crossed straight sketch profiles map through their split regions; native sketch selections resolve when even-odd nesting identifies one region with its holes.

- Lofts map resolved point and vertex ends and retain separate profile selections for sections
  that share a sketch.

- Coils map to SolidCraft coils: along any axis, up or down it, of round or square section,
  inside, centerd on or outside their path, turning either way, by turns and pitch, turns and
  height, or height and pitch. Tapered coils, flat spirals and triangular sections are not
  mapped yet.

- Circular feature patterns over a partial turn now map with copies at both ends of the span.
- Counterbore and countersink holes at a sketch's points map to SolidCraft holes, through all
  or to a flat-bottomed depth. One with a drill point at its bottom is not mapped yet.
- Coils map to SolidCraft coils: up the Z axis, of round or square section, inside, centerd on
  or outside their path, turning either way, by turns and pitch, turns and height, or height and
  pitch. Tapered coils, flat spirals and triangular sections are not mapped yet.
- When cadmpeg's STEP writer leaves out a helix surface (the swept face of a coil or thread),
  the report says so in plain words (`Degraded`, `geometry`): the solid it bounds opens without
  it, with no volume.
- A solid line drawn across a sketch profile from one point of its boundary to another, such
  as the diagonals of an Inventor center-point rectangle, is written as construction when the
  sketch's profile table takes that profile whole: solid, it would split the profile, and
  SolidCraft found no profile to match. cadmpeg does not yet say which Inventor sketch curves
  are construction. The report says how many lines were written so (`Info`).

### FreeCAD

- A grounded joint in a FreeCAD assembly becomes a rigid joint to the design, holding its part
  where it is stored, so the assembly's other joints keep their motion.
- Leaving out a FreeCAD document's hidden bodies no longer takes their sketches with them.

### Assemblies

- An Inventor assembly that places no parts, as Inventor's own assembly templates do,
  converts as an empty design with a note ("the assembly places no parts"), verification
  `not_applicable`, instead of failing with "none of the assembly's parts could be found or
  read".

### Parameters and reports

- A design holding parameters and nothing else converts as a SolidCraft design of those
  parameters (verification `not_applicable`). A design with no bodies and no parameters fails
  up front, saying it has no geometry.
- A design none of whose features cadmpeg decodes has no history to write: it converts as
  geometry with verification `not_applicable`, not as a history flattened.

### Getting started

- A file that cannot be read as its format (cut short, damaged or misnamed) says how to
  recover: copy it again or check its extension, and report it anonymously if the original
  opens. The CLI and the MCP tools give the same advice.
- The desktop app says what to check when its window cannot start (a desktop session and
  working graphics drivers), and exits with that advice when graphics start stalls for 30
  seconds instead of waiting.
- The guide and CONTRIBUTING start problem reports from an anonymous report, explain the
  sample cube's expected warnings, and the MCP tool descriptions say exactly what
  `convert_all` writes and that a successful `inspect` does not mean a file converts.

### Parameters

- A design holding parameters and nothing else (no features, no geometry), as a Fusion
  design other designs take their parameters from, converts as a SolidCraft design of those
  parameters, with verification `not_applicable` ("the design holds 11 parameters and no
  geometry") and an `Info` line, instead of failing for want of geometry. A design with no
  bodies at all and no parameters now fails up front, saying it has no geometry, rather
  than writing an empty import SolidCraft cannot open.

### Reports

- A design none of whose features cadmpeg decodes, such as an Inventor part made of a base
  solid, has no history to write: it converts as geometry with verification `not_applicable`
  ("no feature history cadmpeg decodes: its one feature is kept in its native form") and an
  `Info` line, not as a history flattened. A native feature beside ones that map still
  flattens the history, as before.

  recover, in the CLI and the MCP tools alike.
- The desktop app says what to check when its window cannot start, and exits with that advice
  when graphics start stalls for 30 seconds.
- The guide and CONTRIBUTING start problem reports from an anonymous report and explain the
  sample cube's expected warnings; the MCP tool descriptions say exactly what `convert_all`
  writes and that a successful `inspect` does not mean a file converts.

## 0.1.4 (2026-10-22)

### Privacy

- **The anonymous report (`--report-anon`) of 0.1.3 can hold names: re-run with 0.1.4 before
  sharing one.** Two causes, both fixed. Codes of Dutchman's own losses were made from the
  loss's subject, which is a file name as often as a kind (`dutchman/<letters of a file
  name>`); a code is now `dutchman/` and one of a fixed set of words, else `dutchman/other`,
  and a cadmpeg code that is not a plain code reads `cadmpeg/other`. And paths relative to an
  Inventor project or the folders its project file names, and part names the report was never
  told of, were left in messages. Each conversion now records every name it meets (the paths
  and folders it reads from, and every name the design gives anything; `names` in the convert
  report), and the anonymous report takes each one out, with any word holding a path
  separator. A `--journal` written before this records no names, so its files are converted
  again rather than reported from it, whatever version wrote it.
- The anonymous report of a large batch is made in one pass over each message: one of about
  7,000 files had not finished after an hour and a half; 8,000 files now take seconds.

### FreeCAD

- Bodies a FreeCAD document keeps hidden, such as the shape of each step inside a PartDesign
  Body, are left out with the geometry only they use, and the report says how many (`Info`);
  history and structure are kept. It takes effect once cadmpeg marks those bodies hidden.

### Checks

- Sheet bodies (surfaces, open by design) are no longer reported as bodies inside out or
  open in SolidCraft's check: SolidCraft gives an open sheet a volume, of either sign, and
  warns that its shell is not closed. As many such findings as the design has sheets are put
  down to them, with an `Info` line saying how many surface bodies were not checked; solids
  inside out or open beyond that are still `Degraded`.

- A `solidcraft-cli` older than SolidCraft 0.18.2, the oldest that opens and checks Dutchman's
  designs, is not used: the history is written unverified, saying so and naming the version
  found, and the desktop app says it too. CI opens converted designs in SolidCraft 0.18.2 and
  0.19.0, and the nightly checks with 0.19.0. The guide says which versions are supported.

### Desktop app

- The macOS app icon is a white rounded square with the mark, as macOS icons are, and the Dock
  shows it while the app runs too: it showed the bare mark there, dark on the Dock's dark
  glass. Elsewhere the window icon stays the mark.

### Reports

- A pattern cadmpeg does not decode says so ("cadmpeg does not decode what it repeats or how
  yet", "… its layout yet", "patterns of faces are not mapped yet: cadmpeg does not resolve
  which") instead of "it patterns nothing", which now means a pattern that really repeats
  nothing.

- A design SolidCraft opens with faces missing says so plainly: "SolidCraft opens 52 of the 53
  faces converted: 1 face is missing there", in place of "SolidCraft shows 52 of its 53
  faces". The guide says what to do about it.

- An assembly says what it brought across: the JSON reports give the joints written by kind
  (`joints`), and the desktop app's card reads `41 components, 6 joints (5 revolute, 1 rigid)`,
  or `18 of 20 components placed, …` when some were left out.

### Feature history

- A profile cadmpeg keeps as a native selection maps when its sketch has one profile, which
  the selection can only be; in a sketch of several it says it is not mapped yet.

- Sheet-metal base flanges map onto SolidCraft base flanges, under a sheet rule of their
  thickness, on the sketch's side the source puts them. A flange thick on both sides of its
  sketch is not mapped yet.

- Fusion base features (bodies a timeline holds as they are, modeled directly or imported)
  map onto SolidCraft Import features at their place in the timeline, each holding its own
  bodies as STEP, so the features after them keep their history instead of the whole design
  being flattened. A base body that later features change is caught by the check against
  the original geometry.

- A component inserted, or a joint made, in a Fusion timeline is counted as not needed in the
  part's history, since the assembly carries the component and the joint, instead of
  stopping the history.

- A sketch profile with curves drawn across it, such as a rectangle with its diagonals, maps
  when the feature takes every profile of the sketch. Fusion walks such a profile along each
  inner curve both ways; Dutchman selected it by those curves and SolidCraft found no profile
  bounded by them, so the replay failed and the history was flattened. Any other such selection
  is reported as not mapped yet.

### Assemblies and components

- A joint to a component inside a design inserted into a Fusion archive takes its frame in
  that component's own space, as Fusion stores it, not in the inserted design's: the robot
  arm's gripper sat 52 mm off its wrist flange.

- A fixed joint whose parts' stored placements already meet, with its frames opposed or (as
  Fusion mates a flipped joint) aligned, holds them where they are, as revolute and slider
  joints already did, instead of turning one part over to mate the frames opposed. Fusion's
  files do not yet say which joints are flipped; a part only a flipped joint places, such as
  a design inserted into an archive, can still come out turned over.

## 0.1.3 (2026-10-21)

### Formats

- **FreeCAD** documents (`.FCStd`) convert in the nightly builds, through cadmpeg's FreeCAD
  codec: their geometry, and their components when cadmpeg says which bodies each owns.
  Stable builds say so instead, until a cadmpeg release reads FreeCAD solids right. FreeCAD
  support is the `freecad` cargo feature, which the nightly build turns on. See
  [docs/freecad.md](docs/freecad.md).

### Feature history

- Datum planes the source places (FreeCAD's PartDesign Plane) are counted as not needed:
  what is sketched on them keeps the same plane of its own.

- Nodes that only order the feature tree (folders, FreeCAD's PartDesign Body, comment and
  annotation containers) are counted as not needed instead of stopping the history.

- Simple holes drilled at a sketch's circle centers, arc centers or points map onto
  SolidCraft holes: through all, or to a depth with a flat end or a drill point. FreeCAD's
  Hole is one; counterbores, countersinks and holes placed on faces are not mapped yet.

### Desktop app

- After **Convert**, the window scrolls to the results as the run starts, and to the first
  file that failed or converted incomplete when it ends, so the first problem is on screen at
  any window size.

### Reading

- A part whose cadmpeg model fails cadmpeg's checks (a parameter name repeated in one scope,
  a parameter used before it is defined) is no longer refused. Its geometry is read again
  without the design's history, sketches and parameters, where such failures lie, and written
  as geometry, with a `Degraded` loss saying why. In an assembly, the part is placed instead of
  left out. When the geometry fails cadmpeg's checks too, the error says what each
  attempt found.

### Checks

- A history whose original geometry SolidCraft opens unsoundly (solids as empty shells,
  bodies inside out) is kept, unverified, saying so, rather than flattened onto that geometry:
  there is nothing sound to compare its replay with. A history that does not replay is still
  flattened.
- The check of geometry written without history also reads each body's volume in SolidCraft:
  a solid it gives no volume (an empty shell) or a body it reads inside out is reported as
  `Degraded: geometry`, as missing faces already were.
- Installing the SolidCraft app is enough to check histories: without `SOLIDCRAFT_CLI` or
  `solidcraft-cli` on `PATH`, Dutchman uses the CLI inside the newest installed SolidCraft app
  (macOS `SolidCraft*.app`, Windows `Program Files\SolidCraft`). The desktop app says which CLI
  it checks with. `dutchman_solidcraft::find_cli` is public.

### Releases

- macOS: each release has a disk image, `dutchman-VERSION-macos-universal.dmg`, holding
  **Dutchman.app** with its own icon, for Apple silicon and Intel, with the `dutchman` and
  `dutchman-mcp` commands inside. It is signed ad hoc, not with a Developer ID; the guide shows
  how to open it the first time. The archives stay as they were.

- The README, and each release's notes, start with a direct download for each platform, with
  its checksum, and how to tell which Mac you have.
- [Testing Dutchman on your library](docs/testing-your-library.md) is updated for this
  release: the macOS app, SolidCraft found in its app, Inventor project search, the incomplete
  count and `dutchman.log`, and when to try the nightly.
- A nightly build: Dutchman's main built against cadmpeg's main every day, when either has
  changed, and published as the `nightly` pre-release once every test and the SolidCraft round
  trip pass. It brings cadmpeg fixes that are merged but not yet released; stable releases keep
  using released cadmpeg only. See [Channels](docs/guide.md#channels-stable-and-nightly).

### Reports

- A file with more than 12 losses is summarized by component in the text reports: the design
  first, then each part with its counts and, when its history was flattened, why. `--verbose`
  prints every line. `convert --log FILE` writes the whole report, every loss in full, to a
  file, and `convert-all` writes one for the run to `dutchman.log` in its output folder (or
  `--log FILE`). The desktop app folds each part's losses under its own heading and saves the
  full log with **Save the full log…**.

### Assemblies and components

- An assembly's conversion says how complete it is, before you open it: `assembly: 18 of 20
  placements placed; 2 left out:`, then each cause with its file and count, counting through
  sub-assemblies as often as they are placed. `convert`, `convert-all` and `inspect` print it;
  the JSON reports carry it as `completeness`. The desktop app marks such a file
  **Incomplete**, shows the count and the causes on its card, and counts incomplete files in
  the run's summary. The anonymous report counts them as `incomplete`.
- Inventor assemblies find their parts as Inventor does: at the stored path, relative or with
  the saving machine's drive or root moved onto this one, else by name anywhere under the
  project folder (the nearest above holding an `.ipj`, the folder given to `convert-all`, or
  `--project DIR`), preferring the file in the stored path's folders. A project whose parts
  are in sibling folders (`../Parts`, `../SubAssembly`) converts where it lies. `--search DIR`
  adds folders searched after the project's, and files found are named as their folders list
  them. `dutchman_core::read_in` and `convert_traced` take a `PartSearch`.
- The desktop app names the part files an assembly could not find, and converts it again
  searching a folder, or a found file's folder, chosen there. Its **Inventor project folder**
  setting gives the project folder for a run.
- Revolute and slider joints become SolidCraft revolute and slider joints, revolutes with their
  limits, so the parts move as in the source; fixed joints keep their offset. Joint frames meet
  face to face, as in Fusion.
- Joined parts are placed where their joints put them, as Fusion can store a joined part where
  it was before its joints were solved.
- An Inventor assembly's part files are also searched for in the folders its Inventor project
  file (`.ipj`) names: the workspace, workgroup and library folders, and the
  imported-components folder. The project file is the nearest one in or above the project
  folder, so `--project` given a folder inside a larger project still finds the files
  elsewhere in it. The report lists the folders searched, and a part not found says how many
  were. Folders below the project folder that hold a project file of their own (Pack and Go
  copies) are no longer searched.
- A design inserted into a Fusion archive (`.f3z`) is placed as a sub-assembly, named as the
  archive names it, and a joint to a component inside it joins that design as a whole (its own
  joints are not carried yet). Such an archive converted as geometry alone before, without its
  joints.
- A revolute or slider joint whose parts already turn or slide on its axis where they are
  placed holds them there, at the angle or distance their placements give, instead of moving
  them to the value the source stores. Revolute limits that this angle lies outside are left
  out, with a loss saying so.
- A revolute joint's angle in the source is taken as the angular offset that aligns its frames,
  as a fixed joint's is, not as where it has turned to: Fusion stores no current angle, only
  the placements. Its limits hold from the aligned frames.

## 0.1.2 (2026-10-21)

### Testing on your own library

- `convert-all` converts each file in a process of its own: a file that runs past `--timeout`
  (default 900 s) or holds more than `--max-memory` (default 8192 MB) is stopped and fails
  alone, and one that crashes the converter no longer takes the batch down.
- `convert-all --journal FILE` records each file's result as it finishes, so a stopped run
  carries on where it stopped without converting files again.
- `convert-all --report-anon FILE` writes an anonymous report, safe to share: counts by format,
  every failure and loss by cause and stage, blocked features, timings and versions, with each
  file named only by a salted hash of its path. `--report-salt` keeps the ids from one run to
  the next and `--report-key` writes the private key from ids to paths. The MCP `convert_all`
  tool takes the same options.
- Every loss and failure in the JSON reports says its `stage` (`input`, `decode`, `project`,
  `map`, `write`, `solidcraft`) and, when it arose in cadmpeg or SolidCraft, its `upstream`.
  Each `convert-all` result gives its `elapsed_ms`, and the report counts skipped files by
  extension.
- Formats Dutchman does not convert yet point to Dutchman's issues rather than cadmpeg's.
- New guide, [Testing Dutchman on your library](docs/testing-your-library.md), with a
  library test report issue form; [docs/triage.md](docs/triage.md) says how reports are sorted
  and taken upstream.

### Feature history

- Lofts guided by one or two rails of sketch curves keep their rails. A loft along a centerline
  still flattens, with the reason.
- Mirrors of earlier features across a plane map onto SolidCraft mirrors.
- Sphere and torus primitives map onto SolidCraft's (a torus about the Z axis). Boxes and
  cylinder primitives still flatten, with the reason: cadmpeg does not yet say where they sit.

## 0.1.1 (2026-10-21)

### Desktop app

- `dutchman-gui`: drop design files or folders, choose an output folder and convert. Each file
  shows what was written and its losses, and opens in SolidCraft or in its folder. Day and Night
  themes, following the system's setting. It ships in the release archives.

### Feature history

- Lofts through profiles of two or more sketches map onto SolidCraft lofts, when they have no
  guide rails or centerline and are open, smooth and solid.
- Sweeps of a sketch profile along sketch curves map onto SolidCraft sweeps: along the whole
  path, square to it or held as drawn, optionally twisted or guided by one rail.

### Assemblies and components

- Fusion joints between components become SolidCraft rigid joints, written as built, so the
  parts they join stay together. Joints of other kinds are reported as Dropped.
- A component holding other components converts when it is placed more than once at one level;
  such designs were wrongly refused before.

### Checks

- When `solidcraft-cli` is found, geometry written without history is opened in SolidCraft too,
  and the report says `Degraded: geometry: …` when SolidCraft shows fewer faces than the source
  model has or warns about it.

### Command line

- `convert` first prints what it wrote where, `converted  IN -> OUT (geometry without
  history)`, as `convert-all` does for each file, now in plain words for both.
- Long loss notes are cut to their first sentence in the text reports, marked `…`; `--verbose`
  prints them whole. `--json` is unchanged.
- `convert-all` lists each converted file's losses beneath it, as `convert` does, and counts the
  files it skipped as not in a format it knows (`skipped` in `--json`).
- `inspect` says when converting a file would fail and why (`would write: nothing; …`, and
  `conversion` in `--json`), instead of predicting geometry it cannot write.
- `--no-clobber` (`overwrite: false` in the MCP tools, and a checkbox in the desktop app) keeps an
  existing `.solidcraft` file; that file's conversion fails instead. `--help` and the MCP tool
  descriptions now say that an existing file is otherwise replaced.

### MCP server

- A tool call with arguments the tool cannot take returns a failure report as structured
  content too, the same shape as a failed conversion, not only text.

### Reading and documentation

- Reads native files with cadmpeg 0.6.3.
- The release archive's README links to the docs of its own release; the getting-started guide
  has a complete install and sample download.

## 0.1.0 (2026-10-21)

The first release that converts designs. Native CAD files are read by
[cadmpeg](https://github.com/cadmpeg/cadmpeg) 0.6 and written as
[SolidCraft](https://github.com/tangency-labs/solidcraft) designs (`.solidcraft`, format
`solidcraft/23`).

### Formats

- **Fusion** archives (`.f3d`) and multi-document archives (`.f3z`, with the designs they
  reference merged in by cadmpeg).
- **Inventor** parts (`.ipt`) and assemblies (`.iam`), with their sub-assemblies. Part files
  are found at the stored path, else by name next to the assembly, ignoring case and either
  path separator.
- **SolidWorks** parts (`.sldprt`). SolidWorks assemblies are refused with a message.

### Feature history

- When every active feature maps, the design is written as editable SolidCraft history, with
  the original geometry kept beside it as a suppressed import. Otherwise it is written as the
  geometry, and the report says which feature stopped the history and why.
- Mapped:
  - planar sketches: points, lines, circles, arcs, whole ellipses, clamped uniform splines,
    with their constraints and dimensions (angles too), linked to parameters;
  - parameters, keeping their expressions where SolidCraft reads them the same way;
  - extrudes of whole sketches, profiles, profile regions or selected curves: one-sided,
    symmetric or two-sided, blind or through all, as new body, join, cut or intersect;
  - revolves that are symmetric or a full turn;
  - patterns of features, linear in one or two directions, or circular all the way round.
- A written history is replayed in `solidcraft-cli` and compared with the original geometry
  (body count and volumes). A history that differs is flattened. Without a CLI, or with
  `--no-verify`, it is written and reported unverified. `--import-only` never writes history.

### Assemblies and components

- Assemblies become SolidCraft components and occurrences: one component per part or
  sub-assembly, one occurrence per placement. Each part keeps its own feature history when it
  maps. Its parameters, and its body names, are renamed with its component's name where
  another part already uses them.
- Designs that define and place their own components (Fusion) convert as SolidCraft
  components when cadmpeg says which bodies each owns. Components inside components become
  sub-assemblies.

### Appearances

- Body colors, and planar face colors, carry across: through STEP for imports, and as
  SolidCraft looks for replayed bodies, including bodies of parts inside assemblies.

### Command line

- `dutchman convert`, `dutchman inspect` (what a conversion would carry across, writing
  nothing), `dutchman formats`, and `dutchman convert-all` (many files and folders into one
  output folder, several at a time).
- `--json` on every command prints one report with a stable schema (`docs/json.md`). Exit
  codes: 0 converted, 1 could not convert, 2 usage error.

### MCP server

- `dutchman-mcp` serves the same four commands as Model Context Protocol tools over stdio, for
  AI agents. Each tool returns the matching `--json` report. The README shows how to add it to
  a client.

### Robustness

- Hostile input comes back as an error, never a crash. Inputs over 1 GiB are refused before
  they are read, cadmpeg decodes under its resource limits, and a panic inside cadmpeg is
  caught wherever Dutchman calls it. A deterministic test runs every fixture, truncated and
  corrupted, through the whole conversion.
- Output is written only when the whole conversion succeeds.

### Known limits

- Fillets, chamfers, holes and partial one-sided revolves are not mapped yet: they wait on
  cadmpeg giving typed edge and face references and a revolve direction. Inventor and
  SolidWorks extrudes wait on cadmpeg resolving their profiles. See `docs/fusion.md`,
  `docs/inventor.md` and `docs/sldprt.md`.
- Assembly joints wait on cadmpeg's next IR version.

## 0.0.1

Name reservation on crates.io. No functionality. Later releases ship as GitHub release
archives; the crates.io crate stays this placeholder until the core API settles.
