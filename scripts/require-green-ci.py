#!/usr/bin/env python3
"""Require full CI for the exact release commit.

Either the ci-result job of a push run (main or the tag) passed on it, which is the full matrix. Or the
merge queue's ci-result passed on it, which is the Linux set, and the Windows, macOS and ARM tests each
passed. Main runs one CI run at a time, so a commit's own run can be replaced by a newer commit's while
it waits. For each system the oldest result on the commit, or on a newer main commit that contains it,
decides: green passes, red blocks, and a cancelled or skipped job passes the question to the next run.
A later green never makes up for an earlier red, since the fix may be in the later commit; rerunning a
flaky job does, because its latest attempt is read.

ci-result encodes the required set of jobs. Reported-only jobs (the Docker image build) are
neither waited for nor required, because no release step consumes them.
"""
import argparse
import json
import subprocess
import time


def ci_result_job(jobs):
    matches = [job for job in jobs if job["name"] == "ci-result"]
    return max(matches, key=lambda job: job["id"], default=None)


def run_jobs(repo, run_id):
    pages = json.loads(subprocess.check_output([
        "gh", "api", f"repos/{repo}/actions/runs/{run_id}/jobs?per_page=100&filter=latest",
        "--paginate", "--slurp",
    ]))
    return [job for page in pages for job in page["jobs"]]


PLATFORMS = {
    "Windows": {"test (windows-latest)"},
    "macOS": {"test (macos-latest)"},
    "ARM": {"test (ubuntu-24.04-arm)", "test (ubuntu-24.04-arm, again)"},
}


def get(path):
    return json.loads(subprocess.check_output(["gh", "api", path, "--paginate", "--slurp"]))


class Reader:
    """Reads GitHub for one wait. What cannot change is read once: a wait can take hours, and a repository's
    token has 1,000 calls an hour."""

    def __init__(self, repo, sha):
        self.repo, self.sha, self.finished, self.inside = repo, sha, {}, {sha: True}

    def jobs(self, run):
        key = run["id"], run.get("run_attempt", 1)  # a rerun is a new attempt
        if key in self.finished:
            return self.finished[key]
        jobs = run_jobs(self.repo, run["id"])
        if run["status"] == "completed":
            self.finished[key] = jobs
        return jobs

    def contains(self, head):
        """Whether the commit `head` has the release commit in its history."""
        if head not in self.inside:
            compared = json.loads(subprocess.check_output(
                ["gh", "api", f"repos/{self.repo}/compare/{self.sha}...{head}?per_page=1"]))
            self.inside[head] = compared["status"] == "ahead"
        return self.inside[head]


def verdict(system, run, jobs):
    """One run's answer for a system: "green", "red", "pending", or None when it has none."""
    mine = [job for job in jobs if job["name"] in PLATFORMS[system]]
    if any(job["conclusion"] == "success" for job in mine):
        return "green"
    running = run["status"] != "completed"
    # While the run goes on, ARM may still get its second try.
    if running and (system == "ARM" or not mine or any(job["conclusion"] is None for job in mine)):
        return "pending"
    if any(job["conclusion"] not in ("cancelled", "skipped") for job in mine):
        return "red"
    return None


def platforms(reader, since):
    """(what is missing, per system, as text; whether a result may still come)."""
    runs = {}
    for page in get(f"repos/{reader.repo}/actions/workflows/ci.yml/runs?branch=main&created=%3E%3D{since}&per_page=100"):
        for run in page["workflow_runs"]:
            if run["head_branch"] == "main" and run["event"] in ("push", "schedule"):
                runs[run["id"]] = run
    answers = {}
    for run in sorted(runs.values(), key=lambda run: run["id"]):
        if len(answers) == len(PLATFORMS):
            break
        if not reader.contains(run["head_sha"]):
            continue
        for system in PLATFORMS:
            answer = None if system in answers else verdict(system, run, reader.jobs(run))
            if answer:
                answers[system] = answer, run
    problems = []
    for system in PLATFORMS:
        answer, run = answers.get(system, (None, None))
        if answer == "green":
            print(f"{system} tests passed at {run['head_sha']}: {run['html_url']}")
        elif answer == "red":
            problems.append(f"{system} tests failed at {run['head_sha']}: {run['html_url']}")
        else:
            problems.append(f"no {system} test result yet on this commit or a newer main commit that contains it")
    states = [answer for answer, _ in answers.values()]
    return problems, "pending" in states and "red" not in states


def check(reader, tag):
    """(whether the release may go on, whether a result may still come, what is wrong)."""
    repo, sha = reader.repo, reader.sha
    runs = [run for page in get(f"repos/{repo}/actions/workflows/ci.yml/runs?head_sha={sha}&per_page=100")
            for run in page["workflow_runs"]
            # Full CI on main, its merge queue, or the tag; never a pull request's own run,
            # whose path filters skip jobs.
            if run["head_sha"] == sha and run["event"] in ("push", "merge_group")]
    pending, failures, queue_green = not runs, [], None
    for run in runs:
        job = ci_result_job(reader.jobs(run))
        label = f"{run['event']} run {run['id']}: {run['html_url']}"
        if job and job["status"] == "completed":
            if job["conclusion"] == "success" and run["event"] == "push":
                print(f"ci-result passed for {tag} at {sha}: {label}")
                return True, False, []
            if job["conclusion"] == "success":
                queue_green = run
                continue
            failures.append(f"{label} (ci-result: {job['conclusion']})")
        elif not job and run["status"] == "completed":
            failures.append(f"{label} (no ci-result job; run: {run['conclusion']})")
        else:
            pending = True
    if queue_green:
        problems, later = platforms(reader, queue_green["created_at"])
        if not problems:
            print(f"The merge queue's ci-result passed for {tag} at {sha}: {queue_green['html_url']}")
            return True, False, []
        pending = pending or later
        failures += ["the merge queue passed, but " + problem for problem in problems]
    return False, pending, failures


def wait(repo, sha, tag, timeout=21600):
    deadline = time.monotonic() + timeout
    reader, unread = Reader(repo, sha), 0
    while time.monotonic() < deadline:
        try:
            passed, pending, failures = check(reader, tag)
            unread = 0
        except subprocess.CalledProcessError as error:
            # One failed read must not end a release; ten in a row (ten minutes) do.
            unread += 1
            if unread == 10:
                raise
            print(f"GitHub could not be read, trying again: {error}")
            passed, pending, failures = False, True, []
        if passed:
            return
        if not pending:
            raise SystemExit(f"No passing CI for {tag} at {sha}: " + "; ".join(failures))
        time.sleep(60)
    raise SystemExit(f"No passing CI for {tag} at {sha} within {timeout}s")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("repo")
    parser.add_argument("sha")
    parser.add_argument("tag")
    args = parser.parse_args()
    wait(args.repo, args.sha, args.tag)
