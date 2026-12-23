#!/usr/bin/env python3
"""Start a pull request's CI run again after it gets the `ci-full` label (.github/workflows/ci-full.yml).

CI itself does not listen for labels: GitHub reads the required ci-result check from the newest CI
run of a commit, so a run that another label started, with nothing to check, would block the pull
request for good. This runs the newest CI run of the current commit again instead. Its `changes` job
reads the labels as they are then, so it sees `ci-full`. ci-result waits for that run as for any other.

A run that is still going is cancelled first, because GitHub only repeats a finished one. When the
pull request gets a new commit meanwhile, nothing is repeated: that commit's own run reads the label.

Env: GH_TOKEN (actions: write, pull-requests: read), GITHUB_REPOSITORY, PULL (the number).
"""
import json
import os
import sys
import time
import urllib.error
import urllib.request

LABEL = "ci-full"
PAUSE = 10  # seconds between two looks
LOOKS_FOR_A_RUN = 6
LOOKS_FOR_THE_END = 60
RERUN_TRIES = 6


def request(method, path):
    call = urllib.request.Request(
        f"{os.environ.get('GITHUB_API_URL', 'https://api.github.com')}/repos/{os.environ['GITHUB_REPOSITORY']}/{path}",
        method=method,
        headers={
            "Authorization": f"Bearer {os.environ['GH_TOKEN']}",
            "Accept": "application/vnd.github+json",
        },
    )
    with urllib.request.urlopen(call, timeout=30) as answer:
        body = answer.read()
    return json.loads(body) if body else None


def newest_run(number, sha):
    """The newest CI run of this pull request's commit, or None."""
    found = request("GET", f"actions/workflows/ci.yml/runs?event=pull_request&head_sha={sha}&per_page=100")
    # GitHub names the pull requests of a run only when its branch is in this repository. Two pull
    # requests can share a commit, so use the names where there are any.
    runs = [run for run in found["workflow_runs"]
            if not run.get("pull_requests") or number in [pull["number"] for pull in run["pull_requests"]]]
    return max(runs, key=lambda run: run["id"], default=None)


def restart(number):
    """What was done, in one sentence. Raises RuntimeError when CI could not be started again."""
    pull = request("GET", f"pulls/{number}")
    if pull["state"] != "open" or LABEL not in [label["name"] for label in pull["labels"]]:
        return f"Nothing to do: the pull request is closed or no longer has the {LABEL} label."
    sha = pull["head"]["sha"]
    for look in range(LOOKS_FOR_A_RUN):
        if look:
            time.sleep(PAUSE)
        run = newest_run(number, sha)
        if run:
            break
    else:
        return f"{sha} has no CI run yet (a merge conflict prevents one). The next run reads the label."
    if run["conclusion"] == "action_required":
        return f"CI waits for a maintainer's approval: {run['html_url']}. It reads the label when it starts."

    if run["status"] != "completed":
        try:
            request("POST", f"actions/runs/{run['id']}/cancel")
        except urllib.error.HTTPError as error:
            if error.code != 409:  # 409: it finished meanwhile
                raise
        for _ in range(LOOKS_FOR_THE_END):
            if request("GET", f"actions/runs/{run['id']}")["status"] == "completed":
                break
            time.sleep(PAUSE)
        else:
            raise RuntimeError(f"{run['html_url']} did not stop in time")

    # Repeating an old commit's run would cancel the new commit's: they share a concurrency group.
    # The label is not looked at again, so a run cancelled above is always repeated.
    pull = request("GET", f"pulls/{number}")
    if pull["state"] != "open" or pull["head"]["sha"] != sha or newest_run(number, sha)["id"] != run["id"]:
        return "Nothing to repeat: the pull request was closed, or a newer CI run reads the label."
    for attempt in range(RERUN_TRIES):
        if attempt:
            time.sleep(PAUSE)
        try:
            request("POST", f"actions/runs/{run['id']}/rerun")
            return f"Started CI again with the slow checks: {run['html_url']}"
        except urllib.error.HTTPError as error:  # GitHub can refuse for a moment after a run ends
            refused = error
    raise RuntimeError(f"GitHub refused to run {run['html_url']} again ({refused})")


def main():
    try:
        print(restart(int(os.environ["PULL"])))
    except (OSError, RuntimeError) as error:
        print(f"::error::CI was not started again: {error}. Push a commit, or remove the {LABEL} label "
              "and add it again.")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
