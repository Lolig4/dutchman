# Translating the desktop app

The desktop app has English and German catalogs. German covers every `Text` key,
including update, privacy, Onshape, Fusion export, diagnosis, and reporting dialogs.
The conversion page uses the catalogs for its controls, file dialogs, headings,
buttons, and tooltips. Incomplete result cards say that the design was written, name the
missing items, and explain once when SolidCraft has not opened it, in both languages.
Detailed converter messages retain their supplied language. Product and format names remain unchanged. Numeric values
use decimal commas in German; file names, paths, URLs, and version strings do not.
Choose German with `DUTCHMAN_LANGUAGE=de` (or `de-DE`).

Messages supplied by the converter, operating system, external programs, and report
service retain their supplied language. The Discord bot message also stays English
because it is input to the bot. Translating a surrounding explanation does not
rewrite these values.

Install errors for Windows installer, Scoop, and AppImage updates, the release download and
checksum errors, the portable ZIP update errors, and the update download's progress line have
catalog entries in both languages. Like the other package-manager errors, they are still shown
in English, so the update card can shorten them by their English advice. The system's reason,
network details, HTTP codes, log paths, file names, and processor names inside them are not
translated.

Errors about a design's link record, the report attachment, handing a design to Dutchman or
another Dutchman instance, and opening a design in SolidCraft also have catalog entries in both
languages and are still shown in English. The paths, program names, and system reasons inside
them are not translated.

The update check's cache and server errors, and the CAD Lifeboat request errors for a missing
home folder or a job id that cannot be made, have catalog entries in both languages too. They
are still shown in English, and the system's reason inside them is not translated.

The desktop app's startup errors in the terminal, for a missing or unknown command-line argument,
a design or link record that cannot be found, another instance that cannot be reached, and
graphics that do not start, have catalog entries in both languages as well. They are still
printed in English, and the argument and system reason inside them are not translated.

Dutchman Sync's startup errors in the terminal, for a program or config folder that cannot be
found, a running copy that cannot be checked or listened for, and a window that cannot open, and
the two engine reasons in its cannot-watch notification, for an output folder that cannot be
created and a converter that cannot start, have catalog entries in both languages as well. They are still shown in English, and the system
reason inside them is not translated.

Its Start at login errors, for a login entry that cannot be written or removed, its `--add` and
unknown-argument usage messages, and the message for a pause or resume that cannot be saved
have catalog entries in both languages too. They are still shown in English, and the folder,
argument, and system reason inside them are not translated.

`python3 scripts/check-german-ui.py` walks the GUI Rust source for literal widget
text, including nested labels, tooltips, dialog titles, and formatted labels. The
script checks that catalog lookups have an English entry and that every English
entry has a current, nonempty German translation. Its unit tests run with the CI
script tests. Each migrated widget must reference its `Text` variant directly;
reverse lookups by English text are rejected. Variant names describe the control,
while existing catalog ids remain stable. Rust catalog tests additionally walk
every `Text` key and verify placeholder names. Historical fallback tests use a
synthetic, test-only locale with every entry pending; German UI tests exercise
the real translated catalog. Add new widget text to the catalogs rather than leaving it as
a literal. Short labels and wrapping explanations help the 1280×800 window fit.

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
2. Add the id and its English to `en.json`, and its German translation to `de.json`. German entries must not remain pending.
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

SolidCraft check estimates and running-check messages use German catalog templates at the
desktop boundary. Design names remain unchanged. The ignored `check_estimate_bilingual_screenshots`
and `running_step_bilingual_screenshots` UI tests render English and German in both themes at 1280×800.

These tests also save English-left/German-right comparisons (2560×800), with each
app window at 1280×800, and Markdown indexes in the CI screenshot artifact. They
assert that the estimate and running-check labels stay within the window.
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
run in the screenshot workflow's `--test all ui::` target; the Sync unit tests remain in place.

Memory ranges whose lower end rounds to zero say **up to 1.8 GB**
(**bis zu 1,8 GB** in German), rather than starting at 0.0 GB.
Decimal commas apply only to numeric estimates; design names and extensions stay unchanged.

The SolidCraft plugin keeps its own dialog catalogs in
`crates/dutchman-plugin/locales/en.json` and `de.json`. All option titles, help text,
and axis choices have English and German entries. The dialog uses the host's explicit
`locale` (`de`, including regional variants, or `en`); switching back to English restores
the English labels. Hosts that supply no locale keep the English manifest text.
Product names, file names, and option values stay unchanged. These fields contain no
formatted decimal numbers. Tests check both catalogs recursively for matching keys,
nonempty text, and unchanged choice values. The plugin has no screenshot test.

`fusion_exporter_screenshots` uses frozen preview states to capture the suggestion,
its other-computer variant, and the guide (including the lower manual steps) in both
themes. It runs with the existing GUI screenshots workflow and `test-support`.
