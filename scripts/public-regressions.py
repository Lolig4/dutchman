#!/usr/bin/env python3
"""Finds public designs that convert worse than they did, from two sets of sweep results.

  public-regressions.py --after results.json [--before results.json] [--plan plan.json]
                        [--accepted corpus/accepted-regressions.txt] [--fail-on-lost-steps]
                        [--report FILE] [--issue FILE] [--run-url URL]

Both sets are results.json files as corpus_report.py writes them. A design regressed when it
  - gave a file before and gives none now, or an empty one (no solids and no parts);
  - wrote a file that can't be read, where the earlier one had solid and part counts;
  - needs more than 1.5 times the memory it did, and more than 2 GB;
  - takes more than twice as long as it did, and more than 60 seconds;
  - could not be tried at all (not fetched, no time left, or, with --plan, no result);
  - lost rebuilt steps, with --fail-on-lost-steps. They are listed either way.

Fewer solids or parts than before, and peak memory that is no longer measured, are listed and
never fail the run.

Prints one line per design that changed: source, file, what changed, and the error it gives now.
The last line counts every planned design once: gave a file, failed, timed out, needs memory, or
not tried.
Without --before there is nothing to compare with, and only designs that weren't tried count.

--accepted names a file of accepted changes, one `design | reason | YYYY-MM-DD` line each, where
the design is its source and path joined by "/". A line that matches no change is reported.

--report writes the same list as Markdown; --issue writes the text of the tracking issue.

Exits 0 when nothing regressed, 1 when something did, and 2 when a file can't be used or the counts don't add
up.
Standard library only.
"""
import argparse
import datetime
import json
import math
import sys

MEMORY_TIMES, MEMORY_FLOOR_KB = 1.5, 2 * 1024 * 1024
TIME_TIMES, TIME_FLOOR_S = 2, 60
MAX_ERROR = 300
# GitHub refuses an issue text over 65,536 characters.
MAX_LISTED = 80

REGRESSED, ACCEPTED, NOTE = "REGRESSED", "accepted", "note"


class BadInput(Exception):
    pass


def one_line(text, limit=MAX_ERROR):
    """Text from a file or a report, safe to print as part of one line."""
    text = " ".join("".join(c if c.isprintable() else " " for c in str(text)).split())
    return text if len(text) <= limit else text[:limit - 3] + "..."


def read_json(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except OSError as err:
        raise BadInput(f"{path}: {err.strerror or err}")
    except (ValueError, RecursionError) as err:
        raise BadInput(f"{path} is not complete JSON ({one_line(err)}); make the results again")


def name_of(row):
    return f"{row['source']}/{row['path']}"


def by_design(rows, path):
    """{design: row} of a list of rows, each naming its source and path."""
    designs = {}
    if not isinstance(rows, list):
        raise BadInput(f"{path} holds no list of files; make it with scripts/corpus_report.py")
    for row in rows:
        if not isinstance(row, dict) or not all(isinstance(row.get(k), str) for k in ("source", "path")):
            raise BadInput(f"{path} holds a result without a source and a path; make the results again")
        if name_of(row) in designs:
            raise BadInput(f"{path} holds {one_line(name_of(row))} twice; make the results again")
        designs[name_of(row)] = row
    return designs


def read_results(path):
    data = read_json(path)
    designs = by_design(data.get("files") if isinstance(data, dict) else None, path)
    for design, row in designs.items():
        if not isinstance(row.get("status"), str):
            raise BadInput(f"{path} holds no status for {one_line(design)}; make the results again")
    return designs


def read_plan(path):
    data = read_json(path)
    chunks = data.get("chunks") if isinstance(data, dict) else None
    if not isinstance(chunks, list) or not all(isinstance(c, dict) and isinstance(c.get("files"), list)
                                               for c in chunks):
        raise BadInput(f"{path} holds no plan; make it with scripts/corpus_plan.py")
    return by_design([f for c in chunks for f in c["files"]], path)


def read_accepted(path):
    """{design: (reason, date)}"""
    accepted = {}
    try:
        with open(path, encoding="utf-8") as f:
            lines = f.read().splitlines()
    except (OSError, UnicodeDecodeError) as err:
        raise BadInput(f"{path}: {err}")
    for number, line in enumerate(lines, 1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        # From the right: a file name may hold a "|", a date can't.
        fields = [part.strip() for part in line.rsplit("|", 2)]
        try:
            design, reason, date = fields
            datetime.datetime.strptime(date, "%Y-%m-%d")
        except ValueError:
            design = reason = ""
        if not design or not reason:
            raise BadInput(f"{path}:{number}: write `design | reason | YYYY-MM-DD`")
        if design in accepted:
            raise BadInput(f"{path}:{number}: {one_line(design)} is already listed; keep one line")
        accepted[design] = (reason, date)
    return accepted


def number(row, key):
    value = row.get(key)
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        return None
    return value


def gave_file(row):
    return row["status"] == "converted"


def is_empty(row):
    """True for a written design with no solids and no parts; unknown counts are not empty."""
    return number(row, "solids") == 0 and number(row, "parts") == 0


def has_counts(row):
    return number(row, "solids") is not None or number(row, "parts") is not None


def not_tried(row):
    return bool(row.get("not_run")) or row["status"] == "skipped"


def error_of(row):
    error = row.get("error")
    message = error.get("message") if isinstance(error, dict) else None
    if message:
        return one_line(message)
    return "" if gave_file(row) else "no message"


STATUS = {"failed": "gives no file", "timeout": "gives no file: ran out of time",
          "needs_memory": "gives no file: needs more memory than the runner has"}


def outcome(row):
    if gave_file(row):
        return "gives an empty file: no solids and no parts" if is_empty(row) else "gives a file"
    return STATUS.get(row["status"], f"gives no file ({one_line(row['status'], 40)})")


def gb(kb):
    return f"{kb / 1048576:.1f} GB"


def changes(old, new):
    """([regressions], [lost steps], [fewer solids or parts], [other notes]) of a design in both
    sets."""
    if not_tried(new):
        return ["was not tried"], [], [], []
    if not_tried(old):
        return [], [], [], [f"was not tried before; now {outcome(new)}"]
    if not gave_file(new):
        return ([f"gave a file, now {outcome(new)}"] if gave_file(old) else []), [], [], []
    if not gave_file(old):
        return [], [], [], [f"gave no file, now {outcome(new)}"]
    worse, lost, fewer, notes = [], [], [], []
    if has_counts(old) and not has_counts(new):
        worse.append("wrote a file that can't be read")
    elif is_empty(new):
        if not is_empty(old):
            worse.append(f"now {outcome(new)}")
    else:
        for key in ("solids", "parts"):
            before, now = number(old, key), number(new, key)
            if before is not None and now is not None and now < before:
                fewer.append(f"{key} {before:.0f} -> {now:.0f}")
    before, now = number(old, "peak_rss_kb"), number(new, "peak_rss_kb")
    if before and not now:
        notes.append(f"peak memory was not measured, was {gb(before)}")
    elif before and now > MEMORY_TIMES * before and now > MEMORY_FLOOR_KB:
        worse.append(f"memory {gb(before)} -> {gb(now)}")
    before, now = number(old, "wall_s"), number(new, "wall_s")
    if before is not None and now is not None and now > TIME_TIMES * before and now > TIME_FLOOR_S:
        worse.append(f"time {before:.0f} s -> {now:.0f} s")
    before, now = number(old, "history_rebuilt"), number(new, "history_rebuilt") or 0
    if before and now < before:
        lost.append(f"rebuilt steps {before:.0f} -> {now:.0f}")
    return worse, lost, fewer, notes


def compare(before, after, plan=None, accepted=None, fail_on_lost_steps=False):
    """(rows, unused): rows are (kind, design row, what changed, error now), regressions first;
    unused are the accepted designs that didn't change. `before` is None on a first run."""
    accepted = accepted or {}
    rows, used = [], set()

    def add(regressions, notes, row):
        design = name_of(row)
        kind = NOTE
        if design in accepted and (regressions or notes):
            used.add(design)
        if regressions:
            kind = ACCEPTED if design in accepted else REGRESSED
        if regressions or notes:
            rows.append((kind, row, "; ".join(regressions + notes),
                         error_of(row) if "status" in row else ""))

    for design, new in after.items():
        old = (before or {}).get(design)
        if old:
            worse, lost, fewer, notes = changes(old, new)
            if fail_on_lost_steps:
                worse, lost = worse + lost, []
            # A change for the better, or one that only couldn't be measured, doesn't use up an
            # accepted line.
            if notes and not (worse or lost or fewer):
                rows.append((NOTE, new, "; ".join(notes), error_of(new)))
            else:
                add(worse, lost + fewer + notes, new)
        elif not_tried(new):
            add(["was not tried"], [], new)
        elif before is not None:
            rows.append((NOTE, new, f"new here; {outcome(new)}", error_of(new)))
    for design, planned in (plan or {}).items():
        if design not in after:
            add(["was not tried: its job left no result"], [], planned)
    for design, old in (before or {}).items():
        if design not in after and design not in (plan or {}):
            rows.append((NOTE, old, "no longer converted here", ""))
    order = {REGRESSED: 0, ACCEPTED: 1, NOTE: 2}
    rows.sort(key=lambda r: (order[r[0]], name_of(r[1])))
    return rows, sorted(set(accepted) - used)


def text_line(row, accepted):
    kind, design, what, error = row
    line = f"{kind}  {one_line(design['source'])}  {one_line(design['path'])}  {what}"
    if error:
        line += f"  now: {error}"
    if kind == ACCEPTED:
        reason, date = accepted[name_of(design)]
        line += f"  accepted {date}: {one_line(reason)}"
    return line


def unused_line(design, accepted, path):
    return (f"unused  {one_line(design)}  accepted {accepted[design][1]}, but it is no worse than "
            f"before; remove its line from {path}")


# The statuses of a design that was tried, as the last line names them.
TALLY = {"converted": "gave a file", "failed": "failed", "timeout": "timed out",
         "needs_memory": "needs memory"}
NOT_TRIED = "not tried"


def tally(after, plan=None):
    """(planned, {name: designs}): every design under the one name that says how it ended. A
    planned design without a result was not tried."""
    counts = dict.fromkeys([*TALLY.values(), NOT_TRIED], 0)
    for row in after.values():
        name = NOT_TRIED if not_tried(row) else TALLY.get(row["status"])
        if name:
            counts[name] += 1
    counts[NOT_TRIED] += len((plan or {}).keys() - after.keys())
    return len(after if plan is None else plan), counts


def summary(before, after, rows, plan=None):
    """The last line. Raises BadInput when the designs don't add up."""
    planned, counts = tally(after, plan)
    parts = " + ".join(f"{n} {name}" for name, n in counts.items())
    if planned != sum(counts.values()):
        raise BadInput(f"the counts don't add up: {planned} planned, but {parts}; make the results again")
    regressed = sum(kind == REGRESSED for kind, *_ in rows)
    if before is None:
        compared = "no earlier results to compare with"
    else:
        both = before.keys() & after.keys()
        compared = f"{sum(not not_tried(before[d]) and not not_tried(after[d]) for d in both)} compared"
    return f"{planned} planned = {parts}; {compared}, {regressed} regressed"


def fenced(lines):
    """A Markdown block that shows the lines as they are, whatever is in a file name."""
    shown = [line.replace("`", "'") for line in lines[:MAX_LISTED]]
    if len(lines) > MAX_LISTED:
        shown.append(f"... and {len(lines) - MAX_LISTED} more, in the run's results")
    return "\n".join(["```text", *shown, "```"])


def markdown(head, lines):
    return f"# Public regressions\n\n{head}.\n" + (f"\n{fenced(lines)}\n" if lines else "")


def issue_text(lines, run_url, accepted_path, compared=True):
    what = ("Public designs convert worse than in the last green check." if compared else
            "There were no earlier results to compare with, and some public designs were not tried.")
    text = (f"{what} One line per design: source, "
            f"file, what changed, and the error it gives now.\n\n{fenced(lines)}\n\n")
    if run_url:
        text += f"Run: {run_url}\n\n"
    return text + (f"Fix the cause, or accept a change on purpose with a line in `{accepted_path}`. "
                   "This issue closes when the check is green again.\n")


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--before", help="results of the last green run")
    ap.add_argument("--after", required=True, help="results of this run")
    ap.add_argument("--plan", help="this run's plan: every design in it must have a result")
    ap.add_argument("--accepted", help="file of accepted changes")
    ap.add_argument("--fail-on-lost-steps", action="store_true")
    ap.add_argument("--report", help="write the list here as Markdown")
    ap.add_argument("--issue", help="write the tracking issue's text here when something regressed")
    ap.add_argument("--run-url", default="")
    args = ap.parse_args(argv)
    try:
        after = read_results(args.after)
        before = read_results(args.before) if args.before else None
        plan = read_plan(args.plan) if args.plan else None
        accepted = read_accepted(args.accepted) if args.accepted else {}
        if not after and not plan:
            raise BadInput(f"{args.after} holds no designs, so nothing was checked")
    except BadInput as err:
        print(f"Could not compare: {one_line(err, 1000)}", file=sys.stderr)
        return 2

    rows, unused = compare(before, after, plan, accepted, args.fail_on_lost_steps)
    try:
        head = summary(before, after, rows, plan)
    except BadInput as err:
        print(f"Could not compare: {one_line(err, 1000)}", file=sys.stderr)
        return 2
    lines = [text_line(row, accepted) for row in rows]
    lines += [unused_line(design, accepted, args.accepted) for design in unused]
    for line in lines:
        print(line)
    print(head)
    regressed = [line for line, row in zip(lines, rows) if row[0] == REGRESSED]
    if args.report:
        with open(args.report, "w", encoding="utf-8") as f:
            f.write(markdown(head, lines))
    if args.issue and regressed:
        with open(args.issue, "w", encoding="utf-8") as f:
            f.write(issue_text(regressed, args.run_url, args.accepted or "the accepted changes file",
                               before is not None))
    return 1 if regressed else 0


if __name__ == "__main__":
    sys.exit(main())
