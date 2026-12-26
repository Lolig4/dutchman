#!/usr/bin/env python3
"""Checks that a conversion accounts for its assembly's joints.

    joint-counts.py report.json --written N --accounted M

Fails when fewer than N joints are written, or when written joints plus joints the report names as
left out come to fewer than M. A joint that is neither written nor named was lost silently, and
no placement check can see that: the parts stay where they are, they just aren't held.
"""
import argparse
import json
import re
import sys

# `joint 3: `, `joint "Hinge": `, or `joint "Hinge" (joint 3): ` where several have that name. A quote
# inside the name is written `\"`.
NOTE = re.compile(r'^joint (?:\d+|"(?:[^"\\]|\\.)*"(?: \(joint \d+\))?): ')
# These joints are written: the note says how.
KEPT = ("it is kept suppressed", "it is written, but ")


def read_report(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def counts(report):
    """(written, left out): joints written, and joints the report names as not written."""
    written = sum((report.get("joints") or {}).values())
    left_out = 0
    for loss in report.get("losses") or []:
        message = str(loss.get("message") or "")
        note = NOTE.match(message)
        if loss.get("subject") != "joints" or not note:
            continue
        # Only what comes after the name counts: a joint can be called anything.
        said = message[note.end():]
        if not any(wording in said for wording in KEPT):
            left_out += 1
    return written, left_out


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("report")
    ap.add_argument("--written", type=int, required=True)
    ap.add_argument("--accounted", type=int, required=True)
    args = ap.parse_args(argv)
    written, left_out = counts(read_report(args.report))
    print("joints written: %d (at least %d)" % (written, args.written))
    print("written or named in the report: %d (at least %d)" % (written + left_out, args.accounted))
    if written < args.written or written + left_out < args.accounted:
        print("FAIL: joints are missing. Find what stopped them; don't lower the numbers.")
        return 1
    print("ok: every joint is accounted for")
    return 0


if __name__ == "__main__":
    sys.exit(main())
