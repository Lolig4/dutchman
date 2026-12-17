# Desktop activity

Choose **Show activity** under **Activity** in the desktop app's **Settings** at any time. The view lists actions
in time order, newest last, with UTC timestamps: helper programs and their purpose,
process exits, input reads, file writes and replacements, and network hosts and purposes.
Update checks and Onshape downloads use the same recorder as conversions.

**Open activity.log** opens the saved plain text log. The desktop app and Sync keep it
in the per-user Sync settings folder. The desktop app's saved full text log includes an
Activity section. Command-line folder conversions save `activity.log` beside `dutchman.log`;
other commands use the current folder. Use `--activity-log <file>` to choose a file.

File and program paths are shortened to their file names. Requests show hosts, never
request contents, URL paths, credentials, or keys. Logs rotate at 4 MiB to
`activity.old.log`. A log write failure does not stop conversion.
