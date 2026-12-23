#!/usr/bin/env python3
"""Hand out the free places at our heavy 'flyer' runners to this run's jobs, one place per job.

Reads the run's facts from the environment and prints `flyer_jobs=[...]` for $GITHUB_OUTPUT: the
jobs that go to flyer. A job that gets no place runs on a GitHub-hosted runner. The placement
checks start only when their build is done, so they are handed out then (STAGE=placements, asked
by placements.yml), from a fresh count, and not at the start of the run. Merge groups and pushes
to main may take every free place; a pull request or a run started by hand leaves one free for
them. Pull requests from forks and bots never get a place: they run code nobody has reviewed on
machines we share.
"""
import json
import os


def wanted(env):
    """The jobs this run will start, most useful on flyer first. Mirrors the `if:` of each job."""
    event = env.get("EVENT", "")
    on = lambda key: env.get(key) == "true"
    full, code, pr = on("FULL"), on("CODE"), event == "pull_request"
    # The slow checks run everywhere but on a pull request that leaves them to the merge queue.
    slow = not pr or on("QUEUE_CHECKS")
    jobs = [
        # PLATFORM includes the Windows label and changed-line selection, even for packaging.
        ("test", code or (slow and event in ("pull_request", "merge_group") and on("PLATFORM"))),
        ("clippy", code),
        ("plugin-host", slow and code and (full or on("PLUGIN"))),
        ("plugin-size", slow and on("PLUGIN_SIZE")),
        ("msrv", slow and ((full and code) or on("LOCKFILE"))),
        ("solidcraft-roundtrip newest", slow and code),
        ("solidcraft-roundtrip 0.18.2", slow and code),
        ("wasm", full and code),
        ("docs", not code),
        ("fmt", code),
        ("gui-shots", event == "workflow_dispatch" or (pr and on("GUI"))),
    ]
    if env.get("STAGE") == "placements":
        return ["placements railcore", "placements robot-arm", "placements-voron"]
    # One place decides the whole comparison: its jobs share binaries, so they run on one kind of
    # machine.
    if env.get("STAGE") == "pin-corpus":
        return ["pin-corpus"]
    # On main, what the merge queue already passed on this commit is not repeated.
    again = json.loads(env.get("QUEUE_PASSED") or "[]")
    return [name for name, runs in jobs if runs and name.split(" ")[0] not in again]


def slots(env):
    """How many slots this run may take."""
    try:
        free = max(0, int(env.get("FREE", "")))
    except ValueError:
        return 0
    if env.get("FLYER") == "off":
        return 0
    event = env.get("EVENT", "")
    if event == "merge_group" or (event == "push" and env.get("REF") == "refs/heads/main"):
        return free
    if event == "workflow_dispatch":
        return max(0, free - 1)
    if event == "pull_request" and env.get("OWN_BRANCH") == "true" and env.get("AUTHOR_TYPE") == "User":
        return max(0, free - 1)
    return 0


def assign(env):
    return wanted(env)[:slots(env)]


if __name__ == "__main__":
    print("flyer_jobs=" + json.dumps(assign(os.environ)))
