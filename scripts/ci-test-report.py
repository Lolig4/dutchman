#!/usr/bin/env python3
"""Decide a CI test job's result from cargo-nextest's JUnit file.

Lists tests that passed only on retry (flaky) and tests listed in scripts/known-failing.txt,
writes both to the job summary, writes flaky.txt for the flaky-tests artifact, and exits
non-zero when the job should fail. In merge_group runs a listed known failure is allowed;
in every other event it still fails.

Environment: GITHUB_EVENT_NAME, GITHUB_STEP_SUMMARY, NEXTEST_STATUS and DOC_STATUS (the exit
statuses of the nextest and doc-test commands).
"""
import argparse
import os
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# nextest keeps its reports in the checkout; CARGO_TARGET_DIR does not move them.
JUNIT = ROOT / "target/nextest/ci/junit.xml"
FAIL_TAGS = ("failure", "error")
FLAKY_TAGS = ("flakyFailure", "flakyError", "rerunFailure", "rerunError")


def read_known(path):
    if not path.is_file():
        return set()
    names = set()
    for line in path.read_text().splitlines():
        line = line.strip()
        if line and not line.startswith("#"):
            names.add(line)
    return names


def parse(junit_text):
    """Return (failed, flaky): lists of (classname, name)."""
    failed, flaky = [], []
    for case in ET.fromstring(junit_text).iter("testcase"):
        key = (case.get("classname") or "", case.get("name") or "")
        tags = {child.tag for child in case}
        if tags & set(FAIL_TAGS):
            failed.append(key)
        elif tags & set(FLAKY_TAGS):
            flaky.append(key)
    return failed, flaky


def is_known(key, known):
    classname, name = key
    return bool({name, f"{classname}::{name}", f"{classname} {name}"} & known)


def label(key):
    classname, name = key
    return f"{classname} {name}" if classname else name


def report(junit, known_path, event, nextest_status, doc_status, summary, flaky_out):
    lines = []
    if not junit.is_file():
        lines.append("### Tests did not run")
        lines.append(f"No test report at `{junit}`; the build or the test run stopped before it. See the step log.")
        write(summary, lines)
        return 1
    try:
        failed, flaky = parse(junit.read_text())
    except ET.ParseError as error:
        write(summary, ["### Tests did not run", f"The test report could not be read: {error}."])
        return 1
    known = read_known(known_path)
    allowed_known = event == "merge_group"
    known_failed = [k for k in failed if is_known(k, known)]
    unexpected = [k for k in failed if not (allowed_known and is_known(k, known))]
    code = 0

    if flaky:
        lines.append("### Flaky (passed on retry)")
        lines.append("These failed once and passed on the retry. Fix them this week.")
        lines += [f"- `{label(k)}`" for k in flaky]
        flaky_out.write_text("".join(label(k) + "\n" for k in flaky))
    if known_failed:
        lines.append("### Known failing (allowed)" if allowed_known else "### Known failing (still fails outside the merge queue)")
        lines += [f"- `{label(k)}`" for k in known_failed]
    if unexpected:
        lines.append("### Failed")
        lines += [f"- `{label(k)}`" for k in unexpected]
        code = 1
    elif nextest_status not in ("", "0") and not (allowed_known and known_failed):
        lines.append(f"### Tests failed\nnextest exited with status {nextest_status} but the report lists no failed test. See the step log.")
        code = 1
    if doc_status not in ("", "0"):
        lines.append(f"### Doc tests failed\n`cargo test --doc` exited with status {doc_status}. See the step log.")
        code = 1
    if not lines:
        lines.append("All tests passed.")
    write(summary, lines)
    return code


def write(summary, lines):
    text = "\n".join(lines) + "\n"
    # The step log too: a job that fails here must say why where people look first.
    sys.stdout.write(text)
    if summary:
        with open(summary, "a") as handle:
            handle.write(text)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--junit", type=Path, default=JUNIT)
    parser.add_argument("--known", type=Path, default=ROOT / "scripts/known-failing.txt")
    parser.add_argument("--flaky-out", type=Path, default=Path("flaky.txt"))
    args = parser.parse_args(argv)
    return report(
        args.junit, args.known, os.environ.get("GITHUB_EVENT_NAME", ""),
        os.environ.get("NEXTEST_STATUS", ""), os.environ.get("DOC_STATUS", ""),
        os.environ.get("GITHUB_STEP_SUMMARY", ""), args.flaky_out,
    )


if __name__ == "__main__":
    sys.exit(main())
