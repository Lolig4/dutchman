#!/usr/bin/env python3
"""Cancel queued and running merge-queue runs whose merge group no longer exists.

GitHub names a merge group's branch gh-readonly-queue/<base>/pr-<number>-<base sha>. When the queue
is reordered it deletes those branches and builds new groups on a new base, but the old groups' runs
stay queued and hold their place in line for hosted runners. ci.yml's concurrency group cannot catch
them: every rebuilt group has a new ref, and a group that left the build window has no successor.

The runs are listed before the branches. A group's branch exists before its run starts, so a listed
run whose branch is missing afterwards belongs to a deleted group. If either list cannot be read in
full, nothing is cancelled.

Env: GH_TOKEN (actions: write, contents: read), GITHUB_REPOSITORY, GITHUB_RUN_ID. --dry-run only prints.
"""
import json
import os
import sys
import urllib.request

PREFIX = "gh-readonly-queue/"
ACTIVE = ("queued", "in_progress", "pending", "waiting")
PER_PAGE = 100
MAX_PAGES = 10


def dead_runs(runs, branches, own_run):
    """The active merge-queue runs, this one excepted, whose branch is not in `branches`."""
    live = set(branches)
    return [
        run
        for run in runs
        if run["event"] == "merge_group"
        and run["status"] in ACTIVE
        and str(run["id"]) != str(own_run)
        and (run.get("head_branch") or "").startswith(PREFIX)
        and run["head_branch"] not in live
    ]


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


def pages(path, pick):
    """Every item of a paged list; raises when there are more than MAX_PAGES, never a partial list."""
    items = []
    for page in range(1, MAX_PAGES + 1):
        batch = pick(request("GET", f"{path}{'&' if '?' in path else '?'}per_page={PER_PAGE}&page={page}"))
        items += batch
        if len(batch) < PER_PAGE:
            return items
    raise ValueError(f"more than {MAX_PAGES * PER_PAGE} items in {path}")


def main(argv):
    try:
        runs = []
        for status in ACTIVE:
            runs += pages(f"actions/runs?event=merge_group&status={status}", lambda a: a["workflow_runs"])
        refs = pages(f"git/matching-refs/heads/{PREFIX}", lambda a: a)
        branches = [ref["ref"].removeprefix("refs/heads/") for ref in refs]
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"::warning::could not list merge groups, nothing cancelled: {error}")
        return 0
    for run in {run["id"]: run for run in dead_runs(runs, branches, os.environ.get("GITHUB_RUN_ID", ""))}.values():
        print(f"{run['id']} {run['status']} {run['head_branch']}: its merge group is gone")
        if "--dry-run" in argv:
            continue
        try:
            request("POST", f"actions/runs/{run['id']}/cancel")
        except OSError as error:  # already finished, or refused: the next merge group tries again
            print(f"::warning::could not cancel run {run['id']}: {error}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
