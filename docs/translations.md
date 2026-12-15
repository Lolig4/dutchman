# Translating the desktop app

The desktop app's text moves into catalogs one window at a time.
The batch results keep counts in their headings and actions on separate lines. The private
batch upload review uses the English and German catalogs for its title, privacy explanation,
attachment sizes, summary headers, and readiness labels. Sizes use B, KiB, and MiB. The diagnosis window
(**Diagnose this file**), the folder check page (**Check a folder**), the problem report
review (**Send a problem report**), Onshape controls, the Electronics module's version line and
buttons in Settings, the **Export from Fusion** window's CAD Lifeboat install and open step,
the Fusion exporter's status and switch-on steps (a failed download still shows in English),
design list, progress, buttons, and the
reasons it gives when an export or design list stops, the combined update prompt, and result
rows, and the **Is there a problem? Is something missing?** panel's headings, notes, and buttons
use them so far; the rest of the app is still written in its code, including the titles and
buttons of the report panel's step cards. The
message the panel copies for the Discord DM stays English, because the team's bot reads it.
Text that comes from the converter or the report service, such as an error message, a folder
plan or the answer to a send, stays English for now.

The **Export from Fusion** window's **Stop waiting** lines, the notices it leaves when it was
closed as an export stops or ends, and the errors when an export request can't be written or the
design list the exporter wrote can't be read use the catalogs too. So do the reasons the
exporter's agent file can't be used (a jobs folder outside the `.cad-export` folder, or a file
that is a link, too large or unreadable), the note that the exporter is not running, and the
names the design list gives a hub, project, or design that has none. The system's reason inside
such an error stays English for now.

The **Dutchman update** window's headings, notes, and buttons use the catalogs too: checking for
updates, the offered release, and the download, install, and restart steps. Why a download or a
file replacement failed, the release notes, the fixed-reports notice and the output of
the update command or package manager stay English for now, as does the header's update
button.

The reasons an Electronics module update can't be offered or installed use the catalogs too,
such as a release that needs another version of Dutchman, a module that is already up to date,
a download that ended early or a modules folder that can't be created. The system's reason
inside such an error, a failed download or checksum and "no update for this platform" stay
English for now.

The errors shown when a pasted or dropped download link can't be fetched, such as a host that
can't be reached or a file over the 2 GB limit, use the catalogs too. Errors from Onshape links
stay English for now.

The Onshape window's CAD Lifeboat export lines use the catalogs too: waiting for CAD Lifeboat,
progress, the pause, and how long it lasts, done or stopped, and the reason an export stopped,
with the **Stop**, **Open**, and **Download CAD Lifeboat** buttons. The message CAD Lifeboat adds
itself and the errors when the export job can't be written stay English for now.

The completed batch summary uses English and German catalog text, with count-neutral
labels for perfect conversions, real problems, notes, and private sends. Translated batch ids
belong only in the translated catalog, not in the pending catalog.

The batch private-send review uses English and German catalog text for its consent notice,
**Send** and **Cancel** buttons, and successful-send confirmation.

The saved Onshape API pacing control and queued-batch confirmation, including the call
and pacing estimate and the confirmation buttons use English and German catalog text.
The pacing value uses a decimal comma in German and accepts comma input. Batch estimates
show whole seconds or whole minutes, with separate counts for queued links and API calls.

The **Connect Onshape** window uses the catalogs too: its title, the Keychain note, the link
field's label and hint, the API keys form with its **Test connection** and **Save** buttons,
the connected line with **Change keys** and **Disconnect**, the saved keys' host, the API
route's **Open** button, **Use bearer token file**, and **Clear token file**, and the titles of
the folder and token file dialogs. The header's **Connect Onshape** button, the errors about a
link, a company address, or keys made for another host, the reasons Onshape or the credential
store give, and the single-document API call question and limit lines stay English for now.

The run log line on result cards and in the problem report review, its **Show this run's log**
and **Copy log to…** buttons, their hover notes, the copy dialog's title, and the errors when the
log can't be copied use the catalogs too. The system's reason inside such an error and the
note about the log's version stay English for now.

The reasons an update check gives for one app or module use the catalogs too: release details
that can't be read, Electronics updates on a platform they don't support yet, and a CAD Lifeboat
release that isn't supported, has no installer for this computer or whose checksum list doesn't
name it. So does the note on a SolidCraft update offer. The update request's own errors, such as
a check that was replaced by a newer one, a server with no saved copy or a response that is too
large, stay English for now.

The **Keep it up to date** line and button under a converted file, the **About Dutchman Sync** link
beside the keep-up-to-date switch, and the sentence under Dutchman Sync's first heading use the
catalogs too.

The **Dutchman Sync** window uses the catalogs for its folder list, status words, buttons, the
add-folder page and the reasons it gives when a folder can't be added or saved. The first-screen heading, folder labels and dialogs, start-at-login control, notifications,
relative check times and Onshape status also have German translations. Program names and
errors from the system, such as one from the start-at-login setting, stay as supplied.
The Sync screenshot test includes the German first screen at 1280×800, with bounds checks
for its labels, buttons, and validation message.

The **These files already exist** window, shown before a conversion that would replace files in
the output folder, uses the catalogs for its heading, note, and buttons. The reason given for each
file, such as "not made by Dutchman", stays English for now. The late-collision prompt has its own catalog wording in English and German: a design appeared while converting, with singular and plural wording counting the listed files: Replace or Keep both choices, and Continue (Weiter) to resume. The before-conversion question keeps Start.

The **From SolidCraft** dialog, shown when SolidCraft sends a design to Dutchman, uses the
catalogs for its title, status, the line with the save and conversion dates, and its buttons.
The dates themselves, the Onshape status, and errors from the sync engine or the system, such as
a failed update, stay English for now.

The reasons the update check gives when it can't finish, times out or can't save its state, and
the reasons a CAD Lifeboat update can't be installed, use the catalogs too. They are written in
the app's language when they happen, so a reason kept from an earlier start shows in the language
it was made in. The system's reason inside such an error and the errors when a download fails or
doesn't match its checksum stay English for now.

The **Dutchman update** window's install button (**Update with Homebrew**, **Update with
Scoop**, **Install (closes Dutchman)** or **Update now**) and the reasons an update through
Homebrew or Scoop, the Windows installer's hand-off, or a restart can't start or finish use the
catalogs too, such as Homebrew or Scoop not being found, unreadable package metadata, an update
that timed out or a package manager that exited with an error. They are written in the app's
language when they happen. The package manager's output, the system's reason inside such an
error and the errors from the Windows installer, Scoop helper, and AppImage steps themselves stay
English for now.

## The files

All catalogs are in `crates/dutchman-gui/locales/`:

- `en.json` is the source: each string's stable id and its English.
- `<tag>.json` holds one language's translations. Each entry keeps the English it was made
  from, so a later change to the English is caught:

  ```json
  {
    "diagnose.close": { "source": "Close", "text": "…" }
  }
  ```

- `<tag>.pending.json` lists the ids still waiting for a translation, with their current
  English.

Every English id is in exactly one of a language's two files. The app shows English for a
pending id and for a translation whose `source` no longer matches the English, so a reworded
string never shows an out-of-date translation.

## Adding or changing an English string

1. Add the id to `texts!` in `crates/dutchman-gui/src/i18n.rs` and draw it with
   `i18n::text(locale, Text::…)`.
2. Add the id and its English to `en.json`, and to every `<tag>.pending.json`.
3. Give each place its own id, even where the English is the same today: a heading and a
   dialog title that both read "Check a folder" may need different words in another
   language.
4. When you reword an existing string, change it in `en.json` and in each pending file that
   lists it. A language that had translated it now fails the tests until the entry moves back
   to its pending file or is translated again.

## Placeholders

A string with values in it names each one in braces, such as
`"Checked {done} of {total} designs"`. List the names after the id in `texts!`
(`DoctorProgress => "doctor.progress" [done, total],`) and fill them in with
`i18n::format(locale, Text::…, &[("done", …), ("total", …)])`. Values are text: format
numbers in the code before passing them.

A translation keeps every placeholder of its English, spelled the same, and may put them in
any order. Placeholders are filled in once: a value that contains braces is shown as it is.

## Translating

Move an id from `<tag>.pending.json` to `<tag>.json`, with the English as `source` and your
translation as `text`. Translations come from people who speak the language; please don't
submit machine translation unreviewed.

## Checks

`cargo test -p dutchman-gui --locked` checks that every id in the code has English and that the
English catalog has no other ids, that each language covers every id once, that no translation
was made from older English, that every string has exactly the placeholders the code fills in,
that each translation keeps its English's placeholders, and that no text is empty.

The circuit board model-folder controls and source messages accept an explicit
`DUTCHMAN_LANGUAGE=de` (or `de-DE`) override; `LANG` does not select these messages.
Other windows retain their current language handling. The screenshot test sets
this override in an isolated child process.

The drop zone’s “Circuit boards: {programs}” line and its list conjunction use the catalogs.
Program names come from the Electronics module and are not translated.

The Sync explanation, conversion offer, and About link have German catalog entries.
`sync_explanation_screenshots` and `sync_conversion_offer_screenshots` render these views
in English and German, in day and night themes at 1280×800. These ignored UI tests run in
the GUI screenshots workflow with `test-support` enabled.

The CI integration test `sync_window_german_screenshots` renders the Sync first screen
at 1280×800 in English and German, in Day and Night themes, and checks every accessible
label stays inside the window. Its `sync-window-german-first-screen-{en,de}-{Day,Night}.png`
images and `sync-window-german-first-screen-en-de-{Day,Night}.png` comparisons use a distinct
prefix from the Sync explanation screenshots. `sync-window-german-validation-de-{Day,Night}.png`
shows the German message after Start is pressed without choosing a folder. These renders
run in the screenshot workflow's `--test ui` target; the Sync unit tests remain in place.

The SolidCraft plugin keeps its own dialog catalogs in
`crates/dutchman-plugin/locales/en.json` and `de.json`. All option titles, help text,
and axis choices have English and German entries. The dialog uses the host's explicit
`locale` (`de`, including regional variants, or `en`); switching back to English restores
the English labels. Hosts that supply no locale keep the English manifest text.
Product names, file names, and option values stay unchanged. These fields contain no
formatted decimal numbers. Tests check both catalogs recursively for matching keys,
nonempty text, and unchanged choice values. The plugin has no screenshot test.
