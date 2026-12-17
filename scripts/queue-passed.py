#!/usr/bin/env python3
"""Name the jobs a push to main need not repeat, because the merge queue passed them on this commit.

Prints `queue_passed=[...]` for $GITHUB_OUTPUT, a list of job ids from ci.yml. GitHub moves main to the
very commit the queue tested, so the results carry over. The list is empty, and everything runs, for
any other event, when the queue's ci-result did not pass, and when anything cannot be read.

The jobs that save main's Rust caches run again when the Cargo files changed since the last main run
that finished, so the new cache gets saved.
"""
import json
import os
import re
import subprocess

# The queue runs the other jobs of a main run never, only for some changes, or in part (no voron
# placements), so main always runs those.
REPEATED = {"fmt", "clippy", "test", "solidcraft-roundtrip", "wasm"}
SAVES_CACHE = {"clippy", "test"}
CARGO_FILES = ["Cargo.lock", "*Cargo.toml", "rust-toolchain*", ".cargo"]


def api(path):
    return json.loads(subprocess.check_output(["gh", "api", path]))


def passed(jobs):
    """The job ids whose every leg that ran succeeded. `test (ubuntu-latest)` is a leg of `test`, and so
    by name are the macOS and ARM tests, which the queue lists as skipped."""
    legs = {}
    for job in jobs:
        if job["conclusion"] != "skipped":
            legs.setdefault(re.match(r"[\w-]*", job["name"])[0], {})[job["name"]] = job["conclusion"]
    names = {name for name, results in legs.items() if set(results.values()) == {"success"}}
    return names if "test (ubuntu-latest)" in legs.get("test", {}) else names - {"test"}


def cargo_changed(repo, sha, request):
    runs = request(f"repos/{repo}/actions/workflows/ci.yml/runs?branch=main&event=push&status=completed&per_page=50")
    done = next((run["head_sha"] for run in runs["workflow_runs"]
                 if run["conclusion"] in ("success", "failure") and run["head_sha"] != sha), None)
    if not done:
        return True
    return subprocess.run(["git", "diff", "--quiet", done, sha, "--", *CARGO_FILES], check=False).returncode != 0


def queue_passed(env, request=api, changed=cargo_changed):
    if env.get("GITHUB_EVENT_NAME") != "push" or env.get("GITHUB_REF") != "refs/heads/main":
        return []
    repo, sha = env["GITHUB_REPOSITORY"], env["GITHUB_SHA"]
    runs = request(f"repos/{repo}/actions/workflows/ci.yml/runs?event=merge_group&head_sha={sha}&per_page=20")
    for run in runs["workflow_runs"]:
        if run["head_sha"] != sha or run["event"] != "merge_group":
            continue
        names = passed(request(f"repos/{repo}/actions/runs/{run['id']}/jobs?per_page=100&filter=latest")["jobs"])
        if "ci-result" in names:
            names &= REPEATED
            return sorted(names - SAVES_CACHE if names & SAVES_CACHE and changed(repo, sha, request) else names)
    return []


if __name__ == "__main__":
    try:
        result = queue_passed(os.environ)
    except (subprocess.CalledProcessError, KeyError, ValueError, TypeError) as error:
        print(f"::warning::could not read the merge queue's results, so every job runs: {error}")
        result = []
    line = "queue_passed=" + json.dumps(result)
    print(line)
    with open(os.environ.get("GITHUB_OUTPUT", os.devnull), "a", encoding="utf-8") as output:
        output.write(line + "\n")
