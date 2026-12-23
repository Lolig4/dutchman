#!/usr/bin/env python3
"""Tell a pull request which job failed when its merge queue run fails.

Writes one comment per failed run: each failed job with a link and its first error line. The pull
request's number comes from the queue's branch name, gh-readonly-queue/main/pr-<number>-<base sha>.

Logs, job names, and branch names are untrusted text. They reach `gh` as arguments or as JSON on
standard input, never through a shell, and are shown only as code.

Env: GH_TOKEN (actions: read, pull-requests: write), GITHUB_REPOSITORY, RUN_ID, HEAD_BRANCH.
"""
import json
import os
import re
import subprocess
import sys

BRANCH = re.compile(r"gh-readonly-queue/main/pr-(\d+)-[0-9a-f]+")
RED = ("failure", "timed_out", "cancelled", "startup_failure")
# ci-result only repeats what the other jobs said.
GATE = "ci-result"
MAX_JOBS = 10
MAX_LINE = 200
ERROR = re.compile(r"##\[error\]|^error(\[\w+\])?:|^\s*(FAIL|TIMEOUT|SIG\w+) \[|\bpanicked at\b|^(FAIL|ERROR): ")
EXIT_CODE = re.compile(r"##\[error\]\s*Process completed with exit code")


def pull_number(branch):
    match = BRANCH.fullmatch(branch)
    return int(match[1]) if match else None


def plain(text):
    """One line that cannot leave a code span or block: no backticks and no control characters."""
    text = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", text)
    text = "".join(char if char.isprintable() else " " for char in text.replace("`", ""))
    return text.strip()[:MAX_LINE].rstrip()


def first_error(log):
    """A job log's first error line, or "" when it has none."""
    fallback, command = "", False
    for line in log.split("\n"):
        line = re.sub(r"^\ufeff?\d{4}-\d\d-\d\dT[\d:.]+Z ", "", line)
        # The runner prints each step's own script first; an `echo "::error"` there is no error.
        if line.startswith("##[group]Run "):
            command = True
        elif line.startswith("##[endgroup]"):
            command = False
        if command:
            continue
        line = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", line)
        if ERROR.search(line):
            text = plain(line.replace("##[error]", ""))
            if text and not EXIT_CODE.search(line):
                return text
            fallback = fallback or text
    return fallback


def marker(run_id):
    return f"<!-- dutchman-queue-run: {run_id} -->"


def failed_jobs(jobs):
    red = [job for job in jobs if job["conclusion"] in RED]
    return [job for job in red if job["name"] != GATE] or red


def comment(repo, run_id, jobs, errors):
    """`errors` maps a job's id to its first error line."""
    url = f"https://github.com/{repo}/actions/runs/{run_id}"
    lines = [marker(run_id), f"The [merge queue's run]({url}) for this pull request failed."]
    for job in jobs[:MAX_JOBS]:
        ending = "" if job["conclusion"] == "failure" else ", stopped before it finished (often its time limit)"
        lines += ["", f"`{plain(job['name'])}`{ending}: [open the job]({url}/job/{int(job['id'])})"]
        if errors.get(job["id"]):
            lines += ["", "```text", errors[job["id"]], "```"]
    if len(jobs) > MAX_JOBS:
        lines += ["", f"{len(jobs) - MAX_JOBS} more jobs failed."]
    lines += ["", "If the queue removed this pull request, push a fix and add it to the queue again. "
              "The `ci-full` label runs the queue's slow checks on the pull request."]
    return "\n".join(lines) + "\n"


def gh(*args, payload=None):
    return subprocess.run(["gh", "api", *args], input=payload, check=True, stdout=subprocess.PIPE).stdout


def pages(path, call):
    return json.loads(call(path, "--paginate", "--slurp"))


def report(repo, run_id, branch, call=gh):
    number = pull_number(branch)
    if number is None:
        print(f"::warning::no pull request number in the queue branch {plain(branch)}")
        return
    comments = f"repos/{repo}/issues/{number}/comments"
    if any(marker(run_id) in (old["body"] or "") for page in pages(f"{comments}?per_page=100", call) for old in page):
        print(f"#{number} already has a comment about run {run_id}")
        return
    jobs = failed_jobs([job for page in pages(f"repos/{repo}/actions/runs/{run_id}/jobs?per_page=100&filter=latest", call)
                        for job in page["jobs"]])
    errors = {}
    for job in jobs[:MAX_JOBS]:
        try:
            log = call(f"repos/{repo}/actions/jobs/{int(job['id'])}/logs")
            errors[job["id"]] = first_error(log.decode("utf-8", errors="replace"))
        except subprocess.CalledProcessError as error:
            # A job that never got a runner has no log. The link still helps.
            print(f"::warning::could not read the log of job {int(job['id'])}: {error}")
    body = comment(repo, run_id, jobs, errors)
    call(comments, "--method", "POST", "--input", "-", payload=json.dumps({"body": body}).encode())
    print(f"Commented on #{number} about run {run_id}")


if __name__ == "__main__":
    report(os.environ["GITHUB_REPOSITORY"], int(os.environ["RUN_ID"]), os.environ["HEAD_BRANCH"])
    sys.exit(0)
