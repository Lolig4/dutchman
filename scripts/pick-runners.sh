#!/usr/bin/env bash
# Decides, at run time, whether this run's Mac and Linux jobs use our self-hosted runners or
# GitHub-hosted ones. Our runners supplement GitHub's. The Mac job goes to ours only when it is
# idle. Linux jobs may also form a short line at our flyer runners, one waiting job per runner:
# the choice is made once, before the jobs start, so a runner whose job ends early would
# otherwise stand idle while the rest of the run waits in GitHub's own queue. Any failure (no
# token, API error, bad answer) picks GitHub-hosted.
#
# Reads the jobs of this repository's queued and running workflow runs with the job's own
# GITHUB_TOKEN (needs `actions: read`), and counts the jobs that hold, or wait for, our runners:
#   mac=true    no job holds or may be about to request our Mac runner
#   flyer_free=N  places at our heavy flyer runners: FLYER_PLACES per runner (default 2: one running, one
#               waiting; 1 sends a job to GitHub unless a runner is free)
#               less the jobs that run on, or wait for, one of them. The runners are FLYER_SLOTS
#               (default 4), and never more than FLYER_ONLINE, those online now, busy or not (a
#               repo variable written every two minutes by flyer-online-sync). Unset or not a
#               number counts as none online, so an offline flyer never queues a job.
#               scripts/assign-flyer.py hands these out, one per job.
#   flyer=true  at least one place is free
#   flyer_spare=true  at least two are, so a pull request that takes one leaves one for the merge
#               queue and main
# The labels flyer and flyer-wasm name the same runners, so jobs waiting for either count.
# Writes those four lines to $GITHUB_OUTPUT (or stdout outside Actions).
#
# Env: GH_TOKEN, GITHUB_REPOSITORY, GITHUB_RUN_ID (this run's own jobs are not counted),
#      FLYER_SLOTS and FLYER_PLACES (optional), FLYER_ONLINE (online flyer runners; unset = none), COUNT_SELF=1 (a
#      pick in the middle of a run: the run's own earlier jobs count too).
set -u

out="${GITHUB_OUTPUT:-/dev/stdout}"
# pick MAC FREE WHY
pick() {
  local flyer=false spare=false
  [ "$2" -ge 1 ] && flyer=true
  [ "$2" -ge 2 ] && spare=true
  printf 'mac=%s\nflyer=%s\nflyer_spare=%s\nflyer_free=%s\n' "$1" "$flyer" "$spare" "$2" >>"$out"
  echo "picked: mac=$1 flyer_free=$2 ($3)" >&2
  exit 0
}

repo="${GITHUB_REPOSITORY:-}"
self="${GITHUB_RUN_ID:-0}"
slots="${FLYER_SLOTS:-4}"
[[ "$slots" =~ ^[0-9]+$ ]] || slots=4
places="${FLYER_PLACES:-2}"
[[ "$places" =~ ^[1-9]$ ]] || places=2
[ -n "$repo" ] && [ -n "${GH_TOKEN:-}" ] || pick false 0 "no repository or token"

runs=$(
  for status in in_progress queued; do
    gh api "repos/$repo/actions/runs?status=$status&per_page=100" --jq '
      if .total_count >= 100 then error("run list may be truncated")
      else .workflow_runs[] | [.id, .path] | @tsv end' || exit 1
  done
) || pick false 0 "cannot list runs"

mac_jobs=0
flyer_jobs=0
while IFS=$'\t' read -r run workflow; do
  [ -n "$run" ] || continue
  [ "$run" = "$self" ] && [ "${COUNT_SELF:-}" != 1 ] && continue
  counts=$(gh api "repos/$repo/actions/runs/$run/jobs?filter=latest&per_page=100" --jq '
    # A full page may hide a reservation or a later Mac matrix job. Fail safe.
    if .total_count >= 100 then error("job list may be truncated") else
    def mac_name:
      (.name // "") | test("^(macos-build( [(].*[)])?|macOS [(].*[)]|macos)$");
    [.jobs[] | select(.status == "in_progress" or .status == "queued" or .status == "waiting")
             | select((.labels // []) | index("self-hosted"))] as $ours
    | [.jobs[] | select(mac_name)] as $mac
    | "\([$ours[] | select((.labels // []) | index("macOS"))] + [$mac[] | select(.status != "completed")] | unique | length) \([$ours[] | select(.labels | (index("flyer") or index("flyer-wasm")))] | length) \([.jobs[] | select((.name == "changes" or .name == "resolve" or .name == "runners") and .status == "completed")] | length) \($mac | length)"
    end
  ') || pick false 0 "cannot read jobs of run $run"
  read -r m f picked seen <<<"$counts"
  [[ "$m" =~ ^[0-9]+$ && "$f" =~ ^[0-9]+$ && "$picked" =~ ^[0-9]+$ && "$seen" =~ ^[0-9]+$ ]] || pick false 0 "unexpected answer for run $run"
  # Job outputs are not exposed by the jobs API. A completed picker with no Mac
  # job yet is an unknown reservation: prefer GitHub until the job becomes visible.
  case "$workflow" in
    # ci.yml's test (macos-latest) always runs hosted, so only these two can hold our Mac runner.
    .github/workflows/nightly.yml|.github/workflows/first-run.yml)
      if [ "$picked" -gt 0 ] && [ "$seen" -eq 0 ]; then m=$((m + 1)); fi ;;
    "") pick false 0 "missing workflow for run $run" ;;
  esac
  mac_jobs=$((mac_jobs + m))
  flyer_jobs=$((flyer_jobs + f))
done <<<"$runs"

mac=false
[ "$mac_jobs" -eq 0 ] && mac=true
online="${FLYER_ONLINE:-}"
[[ "$online" =~ ^[0-9]+$ ]] || online=0
runners=$((10#$slots))
[ "$runners" -le "$((10#$online))" ] || runners=$((10#$online))
free=$((places * runners - flyer_jobs))
[ "$free" -ge 0 ] || free=0
pick "$mac" "$free" "Mac jobs $mac_jobs, flyer jobs $flyer_jobs, $runners flyer runners online"
