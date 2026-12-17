# Keep a converted design up to date

When the CAD file you converted changes, the converted `.sc` should follow it without you
copying anything by hand. SolidCraft keeps placements and joints when a design it has placed
with **Insert Design** is replaced by a new version of the same design, as long as the
component, body, and feature names and ids stay the same. Dutchman gives the same names and ids
every time it converts the same source, so a refresh keeps everything attached.

There are three routes: the command line, the desktop app, and Dutchman Sync.

## How it works

Every conversion writes a [link record](command-line.md#link-records), `part.link.json`, beside
the design `part.sc`. It names the source file, its SHA-256, size, and modified time, the options
used, and the design's own digest. Keeping up to date reads that record, checks whether the
source still has the recorded bytes, and converts again only when it does not.

1. Convert as usual: `dutchman bracket.f3d out/bracket.sc` writes `out/bracket.sc` and
   `out/bracket.link.json`.
2. In SolidCraft, place `out/bracket.sc` with **Insert Design**.
3. When `bracket.f3d` changes, Dutchman converts it again and replaces `out/bracket.sc`.
4. In SolidCraft, **Update Links** picks up the new `bracket.sc`.

## The command line (works today)

Bring a folder of converted designs up to date once:

```sh
dutchman sync out/
```

It searches `out/` and its subfolders for link records and prints one line per design:

| Line | Meaning |
| --- | --- |
| `unchanged out/bracket.sc` | The source still has the recorded bytes. Nothing was converted. |
| `updated out/bracket.sc` | The source changed. The design and its record were replaced. |
| `failed out/bracket.sc  <reason>` | The conversion failed. The previous design and record are kept. |
| `source missing out/bracket.sc  <message>` | The source file is not there (deleted or moved). The message gives the path Sync looked in. Nothing was changed. |

A deleted or moved source never removes the last converted design or its record, and the other
designs in the folder are still checked and updated on the same run. Put the source back where the
message says, or convert it again from its new place, and Sync resumes.

The source is found from the record: its path is relative to the record's folder, or absolute.
Size and modified time are a quick first check; when they differ the file is read and its
SHA-256 compared, so a file that was only saved again with the same contents is `unchanged`.
A design is converted again with the options recorded in its record (output format, preset,
what to keep, part positions, SolidCraft version, and the project and search folders). The new
design is written to a temporary file in the same folder and renamed over the old one, so a
reader never sees half a design. The exit status is 1 when a design failed.

Keep a folder up to date as you work:

```sh
dutchman sync out/ --watch
```

This keeps running, like [`dutchman watch`](command-line.md#watch-a-folder). Every `--interval`
seconds (default 5) it looks at each record's source; a source that was saved is converted again
once its size and modified time have stayed the same for `--settle` seconds (default 10), so a
save in progress is not converted half written. Files with future modification times (for
example, from a network folder with a different clock) settle after the same observation
period. Stop it with Ctrl+C.

Unreadable link records are reported as failures in Sync too, using the record path when
the design cannot be identified. Convert the source again to replace an unreadable record.

For scripts, `--json` prints one `dutchman.sync-event/1` object per line, as
`dutchman watch --json` does:

```json
{"schema":"dutchman.sync-event/1","event":"updated","path":"bracket.sc","elapsed_ms":8120,"message":"","report":{"ok":true}}
```

`event` is `unchanged`, `updated`, `failed`, or `source_missing`; `path` is the design relative to
the folder given; `report` is the conversion's `dutchman.convert/1` report for `updated` and
`failed`. With `--watch`, `unchanged` is written once for each design when the watch starts, then
only changes.

The checks in SolidCraft run as in a normal conversion; pass `--no-verify` to skip them.

If the source changes and the destination design was also edited, Sync names the design
and says neither copy was overwritten. To keep the destination, convert the source to a
different output path. To use the source instead, back up the destination, then convert the
source again to that destination path with `--replace`. Sync keeps its existing refusal to
replace an edited design automatically.

## Boards built from more than one file

A tscircuit `.tsx` board is built from more than the file you chose: the module reports the
other files it read (local imports, `package.json`, `tsconfig.json`, lock files, or in
follow-build mode the saved `circuit.json`) as `source_inputs`. Dutchman records them in the link
record, as `source.inputs`: paths relative to the project root (the nearest folder above the
board with a `package.json`) with their SHA-256, and how many folders above the board that root
is, so the record still works when the source and output folders move together. The root is found from the chosen file itself, so it is the same
wherever the output folder is, including a folder below the board such as `out/`.

A design with recorded inputs counts as **changed** when the file you chose, or any recorded
input, has other bytes. An input that is gone counts as changed too, never as unchanged. The app
and Sync name the file: **Input file changed** or **Input file missing**, with the path on hover;
`dutchman sync --watch` and Sync convert again the same way, after the usual settle period (an
edit to an input starts it too). Converting again records the new list. Records without inputs,
which is every other format, are checked by the chosen file alone.

The check is bounded. At most 2,000 input files and 256 MiB of them are recorded and read; a
project over either limit records the first files that fit and the record says `incomplete`, so
edits to the rest are not noticed. The limits apply when reading a record too, so an edited
record cannot make Sync read more.

## The Dutchman app (works today)

Choose an output folder that holds converted designs and the app lists, under **Changed since
last convert**, each design whose source is not what it was:

| Word | Meaning |
| --- | --- |
| Source changed | The source file has other bytes than when the design was converted. |
| Source missing | The source file is not where the link record says. |
| Input file changed / missing | Another file a tscircuit board was built from has other bytes, or is gone. |

Each line gives the design, the program its source comes from, and the word. When every source
matches, the list says so. The app looks only when the output folder changes, when a run ends,
and when you press **Refresh**; it never watches in the background. It reads each changed
source's bytes to be sure, so a file that was only saved again with the same contents is not
listed.

**Re-convert changed** converts each design that has a changed source again, one after another,
with the options its link record holds, and replaces the `.sc` in place. Each has a card in the
Results, with its progress. A design that fails keeps its previous `.sc` and record, and its
card says why; it stays in the list so it can be tried again. A design with a missing source is
left alone.

When Dutchman Sync is installed beside the app (including the sibling macOS app bundle)
or found on PATH, the app shows a **Keep this folder up to date** switch for each output folder, which
turns Dutchman Sync on and off for it. Turning it on launches the installed helper if needed; an existing helper receives the launch through its single-instance routing. Turning it off only saves the folder setting. The choice is saved in `dutchman/sync-state.json` in your
configuration folder (`%APPDATA%` on Windows, `~/Library/Application Support` on macOS,
`$XDG_CONFIG_HOME` or `~/.config` on Linux), schema `dutchman.sync-state/1`, which the app and
Sync share:

```json
{"schema": "dutchman.sync-state/1",
 "folders": [{"output": "/home/ada/out", "source": "/home/ada/cad", "auto_update": true,
              "enabled": true, "last_checked": "2026-11-22T10:00:00Z"}]}
```

After a single file converts to a design and Dutchman Sync is installed, the file's card also says
"Will you keep editing this file? Dutchman Sync converts it again whenever it changes." with a
**Keep it up to date** button. It opens Dutchman Sync with the file's folder as the source folder
and the folder the design was written to as the output folder. The pair is already turned on, and
the Sync window opens to show it. It is not shown after a failure, for several files, or when the two
folders are inside each other. The **About Dutchman Sync** link beside the **Keep this folder up
to date** switch opens this page.

Without an installed helper the switch and the button are hidden. The app rereads the shared state while
open, including on focus, and reflects helper Quit within a second. This refresh reads only
the settings file; source scanning still happens on demand.
The shared state also preserves `paused` and `start_at_login` (both default to false).

## Dutchman Sync

Dutchman Sync is a small background program that runs the same checks and conversions as
`dutchman sync --watch`, without a terminal. It is installed with Dutchman and has its own
launcher entry and icon: **Dutchman Sync** in the Start menu on Windows, `Dutchman Sync.app` in
Applications on macOS (it comes on the same disk image), and **Dutchman Sync** in the app list on
Linux (the Arch package and the `dutchman-sync` program in the archives; from the AppImage, run
`Dutchman.AppImage --run dutchman-sync`, or use the **Dutchman Sync** action of its launcher).

The first time you start it, one small window opens: **Choose a folder of CAD files to keep
converted**. Under the heading it says what Sync is for: it watches a folder, converts a CAD file
again when it changes, and SolidCraft's Update Links picks up the new design with your placements
and joints kept. Choose the source folder (where your CAD files are) and the output folder (where
the SolidCraft designs go) and click **Start**. Sync converts the files that have no design yet,
then keeps every design up to date. After that Sync lives in the system tray (the menu bar on
macOS) and the picker closes. A notification says “Dutchman Sync is keeping <folder> up to date”. Open the status window from the tray or launcher.

The tray menu has:

| Item | What it does |
| --- | --- |
| **Pause** / **Resume** | Stops checking and converting, or starts again. If the choice can't be saved (another program holds Sync's settings file for more than about a second), the menu goes back to the state Sync is in. |
| **Add folder** | Opens the window to choose another pair of folders. |
| **Open Dutchman** | Opens the Dutchman app. |
| **Quit Dutchman Sync** | Stops Sync and turns every folder off, so the app's switch shows off. |

Clicking the icon (on Windows and Linux) opens the window. On a Linux desktop that shows no tray
icons (GNOME without an AppIndicator extension), Sync still runs; start it again to open its window.

The resizable Sync window groups designs into folder cards with aligned Design, Program, Status
and Action columns. Status badges include text as well as color. Updating percentages reflect
conversion stage events, rather than elapsed time. Empty folders show a message. Like the main
app, controls currently use English; there is no separate Sync language setting.

- **Notifications.** A desktop notification appears when a design is updated, when an update
  fails (the previous design is kept), and, for a folder with auto-update off, when a source
  changed.
- **Auto-update off.** For a folder whose `auto_update` is off, Sync only detects a changed
  source and tells you; use Update or Update all changed to convert manually.
- **Start at login.** The window has a **Start Dutchman Sync when I log in** checkbox, off by
  default. Turning it on adds a value to the per-user Run key (Windows), a LaunchAgent in
  `~/Library/LaunchAgents` (macOS), or a file in `~/.config/autostart` (Linux); turning it off
  removes it. A copy started at login opens no window.
- **Start with folders.** `dutchman-sync --add SOURCE OUTPUT` adds that source folder and output
  folder, turned on, and opens the window. The app's **Keep it up to date** button runs it. Both
  must be separate folders that exist (the output folder is created); otherwise Sync says why
  on its error output and opens its window to choose by hand.
- **One copy.** Starting Dutchman Sync again, from the launcher or the command line, opens the
  running copy's window and exits; it never starts a second copy.

The app, the tray, and the launcher agree through one file, `dutchman/sync-state.json` in the
per-user config folder (`%APPDATA%` on Windows, `~/Library/Application Support` on macOS,
`$XDG_CONFIG_HOME` or `~/.config` on Linux), schema `dutchman.sync-state/1`:

```json
{
  "schema": "dutchman.sync-state/1",
  "folders": [
    {"output": "/home/me/designs", "source": "/home/me/cad", "auto_update": true,
     "enabled": true, "last_checked": "2026-11-22T09:30:00Z"}
  ],
  "paused": false,
  "start_at_login": false
}
```

A missing or unreadable file reads as no folders. Sync reads the file about once a second, so a
folder turned on or off elsewhere takes effect at once. The status window lists every design
and offers **Update** and **Update all changed**.

Folders are matched by the folder they name, not by how the path is spelled. A path that goes
through a symbolic link, such as `/tmp/demo/Converted` on a Mac where `/tmp` points to
`/private/tmp`, is the same folder as the resolved path the folder dialog returns, so the app's
switch and Sync always agree. Sync keeps each path as it was chosen, so a state file written
earlier with another spelling still matches and keeps its settings.

## The SolidCraft plugin (once SolidCraft linked imports exist)

When SolidCraft can link an imported design to its source file
([tangency-labs/solidcraft#20799](https://github.com/tangency-labs/solidcraft/issues/20799)),
the same record will let a plugin inside SolidCraft refresh the design itself. A plugin has
limits (memory, fuel, no network), which is why the command line route stays.

Source paths in link records are relative when source and output share a parent beyond the
filesystem root. Otherwise they are absolute, including sources on a different Windows drive.
Moving such a pair of folders does not retarget an absolute source path.

## Sync status window

Open Dutchman Sync again, or click its tray icon, to see the watched folders.
Each folder offers Auto-update, Pause/Resume, and Last checked. Turn Auto-update off
when you want to review source changes before clicking Update or Update all changed.
On startup, Auto-update off leaves all sources alone. With Auto-update on, the startup
pass converts only sources whose planned output does not exist; existing designs are
left to the normal change checks.
Rows show the design name, source file type, and a colored status with text:
Up to date, Source changed, Updating, Update failed, or Source missing.
Why? opens the conversion report, or the output folder when no report was produced.
Add folder opens the existing folder picker. Controls use English. Percentages reflect
conversion stage events.

To check one open SolidCraft design or revisit its conversion options, use
[Send to App](send-to-app.md).

## Onshape sources

In 0.5.0, Sync keeps local files up to date. Onshape snapshots show
“Onshape source: refresh it by fetching again”. Choose **Fetch again** in the
status window or the app’s changed list to use the existing Onshape fetch flow:
it estimates calls first and asks for approval above the threshold. Each check
uses calls against your yearly allowance, so Sync never checks or fetches Onshape
automatically, including at startup and with Auto-update on.

Fetches save their source link beside the bundle and in subsequent link records.
For older snapshots without a saved link, Fetch again opens the Onshape panel;
paste the original link there. Keep the source-link file with its bundle until conversion.
Automatic refresh follows once Dutchman’s Onshape app sign-in is public.
