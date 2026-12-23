#!/usr/bin/env python3
"""Decide which CI jobs a change needs, and check that those jobs passed.

The slow checks (SLOW below) wait for the merge queue. A pull request runs them itself only when its
base is a release branch (nothing tests those again), when it changes CI, a script CI uses, or a Cargo
file, or when it has the `ci-full` label.

    decide --base REV   print `queue_checks=true|false` for $GITHUB_OUTPUT: whether this run includes
                        the slow checks. Each still has its own path condition.
    check               read every job's result and fail unless each job this run needs has succeeded
                        and each other job was skipped. On a pull request, also name the checks that
                        run later, in the queue.

Env: EVENT and BASE_REF; LABELS, a JSON list of label names; for `check` also RESULTS, the `needs`
context as JSON, and RELEASE_BUILDS.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
LABEL = "ci-full"
# These pick one slow check each. They count only where the slow checks run, so not in the queue,
# which has no labels.
SINGLE_LABELS = ("windows", "plugin-size")
SLOW = ("solidcraft-roundtrip", "test (windows-latest)", "placements", "pin-corpus", "plugin-size",
        "plugin-host", "msrv")
BEFORE_MERGE = ("pull_request", "merge_group")
FLAGS = ("full", "queue_checks", "code", "rust", "docker", "platform", "pin", "placements", "lockfile",
         "plugin", "plugin_size", "macos")


def named_in(text, path):
    """Whether a workflow or script refers to a file under scripts/: by file name, as a Python module,
    or by its folder."""
    parts = path.split("/")
    # A plain search for the bare name first: it is much faster than the exact pattern.
    if parts[-1].rsplit(".", 1)[0] not in text and (len(parts) == 2 or parts[1] not in text):
        return False
    file = re.escape(parts[-1])
    found = [rf"(?<![\w.-]){file}(?![\w-])"]
    if file.endswith(r"\.py"):
        found.append(rf"(?m:^\s*(?:from|import) {file[:-4]}\b)")
    if len(parts) > 2 and parts[1] != "tests":
        folder = re.escape(parts[1])
        found.append(rf"scripts/{folder}\b|[\"']{folder}[\"']")
    return bool(re.search("|".join(found), text))


def scripts_ci_uses(paths, root=ROOT):
    """The files under scripts/, `paths` included, that ci.yml or a workflow it calls names, or that
    such a script names in turn. A deleted path counts while something still names it."""
    workflows = root / ".github/workflows"
    text = (workflows / "ci.yml").read_text(encoding="utf-8")
    for called in sorted(set(re.findall(r"uses: \./\.github/workflows/([\w.-]+)", text))):
        text += (workflows / called).read_text(encoding="utf-8")
    left = {file.relative_to(root).as_posix() for file in (root / "scripts").rglob("*")
            if file.is_file() and "__pycache__" not in file.parts}
    left |= {path for path in paths if path.startswith("scripts/")}
    used = set()
    while text:
        found = {path for path in left if named_in(text, path)}
        used |= found
        left -= found
        text = ""
        for path in found:
            if path.endswith((".py", ".sh")) and (root / path).is_file():
                text += (root / path).read_text(encoding="utf-8", errors="replace") + "\n"
    return used


def reason_for_slow_checks(event, base, paths, labels, used=scripts_ci_uses):
    """Why this run includes the slow checks, or None when they wait for the merge queue."""
    if event != "pull_request":
        return f"{event} runs always include them"
    if base.startswith("release-"):
        return f"the base is the release branch {base}"
    if LABEL in labels:
        return f"the pull request has the {LABEL} label"
    for path in paths:
        if path.startswith(".github/") or path.rsplit("/", 1)[-1] in ("Cargo.toml", "Cargo.lock"):
            return f"it changes {path}"
    scripts = [path for path in paths if path.startswith("scripts/")]
    found = sorted(used(scripts) & set(scripts)) if scripts else []
    return f"it changes {found[0]}, which CI uses" if found else None


def changed_paths(base):
    """The changed paths, both names of a renamed file included; None when they cannot be read."""
    done = subprocess.run(["git", "diff", "--no-renames", "--name-only", "-z", base, "HEAD"], capture_output=True)
    if done.returncode:
        return None
    return [path.decode("utf-8", errors="surrogateescape") for path in done.stdout.split(b"\0") if path]


def needed(event, outputs, release_builds=False):
    """Every job ci-result waits for, and whether this run needs it. Mirrors the `if:` of each job.
    The ARM tests are not here: they may be tried twice (see problems)."""
    def on(key):
        return outputs.get(key) == "true"
    code, full, slow = on("code"), on("full"), on("queue_checks")
    before_merge = event in BEFORE_MERGE
    jobs = {
        "changes": True,
        "release-notes": True,
        "fmt": code,
        "clippy": code,
        "docs": not code,
        "test": code or (slow and before_merge and on("platform")),
        "wasm": code and (full or event == "merge_group"),
        "test-macos": (full and on("rust")) or (event == "pull_request" and on("macos")),
        "solidcraft-roundtrip": slow and code,
        "placements": full or (slow and before_merge and on("placements")),
        "pin-corpus": slow and before_merge and on("pin"),
        "plugin-size": slow and on("plugin_size"),
        "plugin-host": slow and code and (full or on("plugin")),
        "msrv": slow and ((full and code) or on("lockfile")),
        "release-build": event == "workflow_dispatch" and release_builds,
    }
    if event == "push":
        # Passed by the merge queue on this same commit (scripts/queue-passed.py), so not repeated on
        # main. "test" still runs its Windows leg.
        for job in set(json.loads(outputs.get("queue_passed") or "[]")) & jobs.keys() - {"test"}:
            jobs[job] = False
    return jobs


def problems(event, results, release_builds=False):
    """What keeps this run from passing, as {job: why}. `results` is the `needs` context."""
    outputs = results.get("changes", {}).get("outputs") or {}
    result = {job: value.get("result") or "missing" for job, value in results.items()}
    jobs = needed(event, outputs, release_builds)
    if event not in BEFORE_MERGE:
        # After a merge plugin-host is reported on its own and does not hold a release.
        jobs.pop("plugin-host")
    bad = {}
    for job, run in jobs.items():
        expected, actual = "success" if run else "skipped", result.get(job, "missing")
        if actual != expected:
            bad[job] = f"{actual} (expected {expected})"
    # The retry accepts only timeouts or runner shutdowns, never an ordinary test failure.
    arm = result.get("test-arm", "missing"), result.get("test-arm-again", "missing")
    native = outputs.get("full") == "true" and outputs.get("code") == "true"
    accepted = (("success", "skipped"), ("failure", "success"), ("cancelled", "success")) if native else (
        ("skipped", "skipped"),)
    if arm not in accepted:
        bad["test-arm"] = f"{arm[0]}; retry: {arm[1]}"
    unread = [flag for flag in FLAGS if outputs.get(flag) not in ("true", "false")]
    if unread:
        bad["changes"] = "missing or unexpected filter outputs: " + ", ".join(unread)
    elif event in BEFORE_MERGE:
        if outputs["full"] == "true":
            bad["changes"] = "pre-merge checks must use selective coverage"
        elif event == "merge_group" and outputs["queue_checks"] != "true":
            bad["changes"] = "the merge queue must run the slow checks"
    elif any(outputs[flag] != "true" for flag in ("full", "queue_checks", "code", "rust")) or (
            event != "push" and outputs["docker"] != "true"):
        bad["changes"] = "full matrix filters must all be true"
    return bad


def later(outputs):
    """The checks the merge queue runs for this pull request that the pull request's own run does not."""
    queue = {**outputs, "queue_checks": "true", "placements": outputs.get("placements_queue")}
    now, then = needed("pull_request", outputs), needed("merge_group", queue)
    found = [job for job in then if then[job] and not now[job] and job != "test"]
    if then["test"] and not now["test"]:
        found.append("test (ubuntu-latest)")
    if outputs.get("platform") == "true" and outputs.get("queue_checks") != "true":
        found.append("test (windows-latest)")
    return sorted(found)


def summary(base, outputs, labels):
    """The pull request's job summary, in Markdown."""
    if base.startswith("release-"):
        return "The merge queue doesn't cover release branches, so the slow checks this change needs ran here.\n"
    jobs = later(outputs)
    if not jobs:
        return "The merge queue runs no further checks for this change.\n"
    lines = ["### Checks that run later, in the merge queue", ""]
    lines += [f"- `{job}`" for job in jobs]
    if outputs.get("queue_checks") != "true":
        lines += ["", f"To run the slow ones on this pull request now, add the `{LABEL}` label."]
        ignored = [f"`{label}`" for label in SINGLE_LABELS if label in labels]
        if ignored:
            lines += ["", f"{' and '.join(ignored)} count only together with `{LABEL}`."]
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("decide").add_argument("--base", required=True)
    commands.add_parser("check")
    args = parser.parse_args()
    event, base = os.environ["EVENT"], os.environ.get("BASE_REF", "")
    labels = json.loads(os.environ.get("LABELS") or "[]") or []

    if args.command == "decide":
        paths = changed_paths(args.base) if event == "pull_request" else []
        reason = "the changed files cannot be read" if paths is None else (
            reason_for_slow_checks(event, base, paths, labels))
        print("Slow checks run here: " + reason if reason else "Slow checks wait for the merge queue.",
              file=sys.stderr)
        print(f"queue_checks={str(bool(reason)).lower()}")
        return 0

    results = json.loads(os.environ["RESULTS"])
    for job, value in sorted(results.items()):
        print(f"{job}: {value['result']}")
    outputs = results.get("changes", {}).get("outputs") or {}
    if event == "pull_request" and outputs:
        with open(os.environ.get("GITHUB_STEP_SUMMARY") or os.devnull, "a", encoding="utf-8") as file:
            file.write(summary(base, outputs, labels))
    bad = problems(event, results, os.environ.get("RELEASE_BUILDS") == "true")
    if bad:
        print("::error::unexpected job results: " + "; ".join(f"{job}: {why}" for job, why in sorted(bad.items())),
              file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
