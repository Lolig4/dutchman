# Merge queue

GitHub's merge queue tests each pull request on top of the latest `main` (and of the queued pull
requests ahead of it) before it merges, so two green pull requests cannot break `main` together.
When a pull request passes its required checks and is enqueued, GitHub builds a temporary branch
(`gh-readonly-queue/main/...`), runs the workflows that have a `merge_group` trigger on it, and
squash-merges it only if the required checks pass.

## What runs in the queue

Merge groups run what the pull request ran: formatting, Clippy, the Linux x86_64 tests (or focused
docs tests), release notes, changelog, and version gates. They add the slow checks, each when the
joined change needs it:

- the SolidCraft round trips in 0.18.2 and the newest release, and the WebAssembly builds, for any code
- the Windows tests, when platform code changes
- the small railcore and robot-arm placements, for conversion code or the cadmpeg pin
- the pin corpus comparison, for the cadmpeg pin
- the plugin size and host checks, for the plugin, its packaging, or the pin
- the Rust 1.89 build, for Cargo files

An ordinary pull request does not run these. It does (except the WebAssembly builds) when its base
is a release branch (`release-*`), when it changes `.github/`, a script CI uses, `Cargo.lock`, or any
`Cargo.toml`, or when it has the `ci-full` label; adding the label starts CI again
(`ci-full.yml`; for a fork's pull request a maintainer runs that workflow by hand with the number),
and other labels leave CI's results as they are. The `changes` job
decides this once, with `scripts/ci-needed-jobs.py`, and passes it on as `queue_checks`. On such a
pull request the placements run for assembly code or the pin only. The queue cannot see labels, so
`windows` and `plugin-size` count only on a pull request that also has a reason to run the slow checks.

ARM64, macOS, and Voron placements run on main after merge, nightly, on tags, and by hand, along with
every check above except the pin corpus. The Docker image build
(reported only, 70 to 95 minutes) runs on a main merge only when the image's own inputs change
(`Dockerfile`, `docker/`, `crates/dutchman-web/`, `docs/docker.md`, `ci.yml`), and always in
the daily run, on tags and by hand. The daily run cancels itself when a push to main already
started a run for the same commit within the last day. ARM64 and macOS
breaks are caught on main right after merge instead of before. Main failures open or update
one CI issue, closed when current main is green. Main runs one CI run at a time: while it runs,
only the newest commit's run waits, and it covers the commits in between. It does not repeat the
jobs the queue passed on the same commit. Tag packaging and release creation wait for green CI on
the exact commit (see "Release candidates" in `releasing.md`).

`gh workflow run ci.yml --ref <branch>` runs the full matrix on a branch. Add
`-F release-builds=true` for release packaging. Candidate and stable tag pushes also run the
full matrix; release builds remain in `release-build.yml` for candidate artifact discovery.

## Ruleset

Create it once, then enable it when ready (`"enforcement": "active"` switches it on at creation;
use `"disabled"` in the file to stage it first and `gh api -X PUT` the ruleset later):

```
gh api repos/dutchman-cad/dutchman/rulesets -X POST --input ruleset.json
```

`ruleset.json`:

```json
{
  "name": "main merge queue",
  "target": "branch",
  "enforcement": "active",
  "conditions": {
    "ref_name": {
      "include": [
        "refs/heads/main"
      ],
      "exclude": []
    }
  },
  "bypass_actors": [
    {
      "actor_id": 5,
      "actor_type": "RepositoryRole",
      "bypass_mode": "always"
    }
  ],
  "rules": [
    {
      "type": "merge_queue",
      "parameters": {
        "merge_method": "SQUASH",
        "grouping_strategy": "ALLGREEN",
        "max_entries_to_build": 5,
        "min_entries_to_merge": 1,
        "max_entries_to_merge": 5,
        "min_entries_to_merge_wait_minutes": 5,
        "check_response_timeout_minutes": 180
      }
    },
    {
      "type": "required_status_checks",
      "parameters": {
        "strict_required_status_checks_policy": false,
        "required_status_checks": [
          {
            "context": "ci-result"
          }
        ]
      }
    }
  ]
}
```

- Squash merges, groups of up to 5 built in parallel, merged when all are green (`ALLGREEN`),
  after waiting 5 minutes for more pull requests to join. A group whose checks do not report
  within 180 minutes is removed.
- Repository admins bypass the rule (role id 5), so an emergency fix can merge directly.
- The one required check is `ci-result`, a job in `ci.yml` that always runs, needs every other
  required CI job (not the reported-only Docker image build), including the reusable placement checks in the queue and release builds when explicitly requested. It checks explicit
  expected results for the event and paths (`scripts/ci-needed-jobs.py`). A failed, canceled, or
  missing job is red, and so is a skipped one, unless the `changes` job said this change doesn't need
  it. On a pull request its summary names the checks that run later in the queue. Requiring the test jobs by
  name doesn't work: a docs-only change skips the test matrix, and a skipped matrix job reports
  once under its bare name (`test`), so `test (ubuntu-latest)` and the others never appear and
  the pull request waits forever. The `plugin-host` job counts before a merge; on main it only reports. Main runs the full matrix, less what the queue passed on the same commit. On tags, release builds report independently from `ci-result`. CodeQL checks
  do not run in the queue.
- The slowest job a change needs sets the time in the queue: usually the Linux tests or, for platform
  code, the Windows tests. A timeout costs a pull request its place, so time limits leave room for a
  slow run (about twice the 90th percentile for the round trips and the placements).
- When a run in the queue fails, `merge-queue-failure.yml` writes one comment on the pull request with
  each failed job, its first error line, and a link (`scripts/queue-failure-comment.py`). A run
  canceled because the queue was reordered gets no comment.
- GitHub's ARM runners are sometimes shut down mid-job (exit code 143, "The runner has received
  a shutdown signal"). The ARM tests run as their own job, `test (ubuntu-24.04-arm)`; when it
  times out or fails, `test (ubuntu-24.04-arm, again)` checks its conclusion and annotations.
  It retries a timeout without needing logs, or a failure with a runner-shutdown annotation. `ci-result` then counts the second try in place of
  the first. Any other failure is not retried and still fails `ci-result`.

## Enqueue

Once the required checks pass on the pull request:

```
gh pr merge <n> --squash --auto
```

With the ruleset active this adds the pull request to the queue. Remove it with
`gh pr merge <n> --disable-auto` or from the pull request page.

Linux test and round-trip jobs report free disk before building. Images with at least
64 GiB free skip unused toolchain deletion; smaller images keep the previous cleanup.
The audited x86_64 and ARM64 images started with 88 GiB and 107 GiB free respectively.
