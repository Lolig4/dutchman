"""scripts/pick-runners.sh: ours while their line is short, GitHub-hosted otherwise or on any failure."""

import json
import os
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "pick-runners.sh"
WORKFLOWS = Path(__file__).resolve().parents[2] / ".github" / "workflows"

# A fake `gh api` that answers from a JSON file: {"runs": {status: [ids]}, "jobs": {id: [jobs]}}.
FAKE_GH = textwrap.dedent(
    """\
    #!/usr/bin/env python3
    import json, os, re, subprocess, sys
    data = json.load(open(os.environ["FAKE_GH_DATA"]))
    if data.get("fail"):
        sys.exit(1)
    path = sys.argv[2]
    jq = sys.argv[sys.argv.index("--jq") + 1]
    m = re.search(r"runs/(\\d+)/jobs", path)
    if m:
        jobs = data["jobs"].get(m.group(1), [])
        doc = {"jobs": jobs, "total_count": data.get("job_count", len(jobs))}
    else:
        status = re.search(r"status=(\\w+)", path).group(1)
        runs = data["runs"].get(status, [])
        doc = {"total_count": data.get("run_count", len(runs)), "workflow_runs": [
            {"id": i, "path": data.get("workflow", ".github/workflows/ci.yml")} for i in runs]}
    out = subprocess.run(["jq", "-r", jq], input=json.dumps(doc), capture_output=True, text=True, timeout=10)
    sys.stdout.write(out.stdout)
    sys.exit(out.returncode)
    """
)


def job(status, *labels, name=""):
    return {"status": status, "labels": list(labels), "name": name}


class PickRunners(unittest.TestCase):
    def pick(self, data, token="t", slots=None, run_id="1", online="6", count_self=False, places=None):
        with tempfile.TemporaryDirectory() as tmp:
            gh = Path(tmp) / "gh"
            gh.write_text(FAKE_GH)
            gh.chmod(0o755)
            (Path(tmp) / "data.json").write_text(json.dumps(data))
            env = {
                "PATH": f"{tmp}:{os.environ['PATH']}",
                "FAKE_GH_DATA": str(Path(tmp) / "data.json"),
                "GITHUB_REPOSITORY": "o/r",
                "GITHUB_RUN_ID": run_id,
                "GITHUB_OUTPUT": str(Path(tmp) / "out"),
            }
            if token:
                env["GH_TOKEN"] = token
            if slots is not None:
                env["FLYER_SLOTS"] = slots
            if places is not None:
                env["FLYER_PLACES"] = places
            if count_self:
                env["COUNT_SELF"] = "1"
            if online is not None:
                env["FLYER_ONLINE"] = online
            done = subprocess.run(["bash", str(SCRIPT)], env=env, capture_output=True, text=True, timeout=10)
            self.assertEqual(done.returncode, 0, done.stderr)
            lines = (Path(tmp) / "out").read_text().split()
            return dict(line.split("=", 1) for line in lines)

    def test_idle_runners_are_ours(self):
        data = {"runs": {"in_progress": [2]}, "jobs": {"2": [job("in_progress", "ubuntu-latest")]}}
        self.assertEqual(self.pick(data), {"mac": "true", "flyer": "true", "flyer_spare": "true", "flyer_free": "8"})

    def test_an_offline_flyer_is_never_picked(self):
        data = {"runs": {}, "jobs": {}}
        for online in (None, "", "0", "x", "-1"):
            picked = self.pick(data, online=online)
            self.assertEqual((picked["flyer"], picked["flyer_spare"]), ("false", "false"), online)
            self.assertEqual(picked["mac"], "true", online)

    def test_each_online_runner_has_two_places(self):
        # Two idle runners and no flyer job once sent a whole pull request to GitHub's queue.
        data = {"runs": {}, "jobs": {}}
        for online in ("1", "2", "4", "9"):
            picked = self.pick(data, online=online)
            self.assertEqual(picked["flyer"], "true", online)
            self.assertEqual(picked["flyer_free"], str(2 * min(4, int(online))))
            self.assertEqual(picked["flyer_spare"], "true", online)

    def test_a_running_or_waiting_mac_job_sends_macos_to_github(self):
        for status in ("in_progress", "queued"):
            data = {
                "runs": {status: [2]},
                "jobs": {"2": [job(status, "self-hosted", "macOS", "ARM64")]},
            }
            self.assertEqual(self.pick(data)["mac"], "false", status)

    def test_finished_jobs_do_not_count(self):
        data = {
            "runs": {"in_progress": [2]},
            "jobs": {"2": [job("completed", "self-hosted", "macOS")]},
        }
        self.assertEqual(self.pick(data)["mac"], "true")

    def test_completed_picker_reserves_mac_before_job_exists(self):
        for workflow, picker in (("nightly", "changes"), ("first-run", "resolve")):
            data = {
                "workflow": f".github/workflows/{workflow}.yml",
                "runs": {"in_progress": [2]},
                "jobs": {"2": [job("completed", name=picker)]},
            }
            self.assertEqual(self.pick(data), {"mac": "false", "flyer": "true", "flyer_spare": "true", "flyer_free": "8"})

    def test_placements_and_ci_pickers_do_not_reserve_mac(self):
        # ci.yml's test (macos-latest) always runs hosted, so ci.yml never holds our Mac runner.
        for workflow in ("placements", "ci"):
            data = {
                "workflow": f".github/workflows/{workflow}.yml",
                "runs": {"in_progress": [2]},
                "jobs": {"2": [job("completed", name="changes")]},
            }
            self.assertEqual(self.pick(data)["mac"], "true", workflow)

    def test_hosted_ci_macos_test_does_not_hold_the_mac_runner(self):
        for status in ("queued", "in_progress"):
            data = {
                "runs": {"in_progress": [2]},
                "jobs": {"2": [job("completed", name="changes"),
                               job(status, name="test (macos-latest)")]},
            }
            self.assertEqual(self.pick(data)["mac"], "true", status)

    def test_mac_job_names_count_without_labels_until_finished(self):
        for name in ("macos-build (aarch64-apple-darwin)",
                     "macos-build (x86_64-apple-darwin)", "macOS (nightly)", "macos"):
            for status in ("queued", "waiting", "pending", "in_progress", "completed"):
                data = {
                    "runs": {"in_progress": [2]},
                    "jobs": {"2": [job("completed", name="changes"), job(status, name=name)]},
                }
                self.assertEqual(self.pick(data)["mac"],
                                 "true" if status == "completed" else "false",
                                 (name, status))

    def test_full_pages_fail_safe(self):
        for field in ("run_count", "job_count"):
            data = {"runs": {"in_progress": [2]}, "jobs": {"2": []}, field: 100}
            self.assertEqual(self.pick(data), {"mac": "false", "flyer": "false", "flyer_spare": "false", "flyer_free": "0"})

    def test_a_busy_runner_still_takes_one_waiting_job(self):
        # 2026-12-15: a runner stood idle while six jobs of one run waited up to 15 min at GitHub.
        busy = [job("in_progress", "self-hosted", "flyer")] * 4
        for waiting, free in ((0, 4), (3, 1), (4, 0), (6, 0)):
            jobs = busy + [job("queued", "self-hosted", "flyer")] * waiting
            picked = self.pick({"runs": {"in_progress": [2]}, "jobs": {"2": jobs}})
            self.assertEqual((picked["flyer_free"], picked["flyer"]), (str(free), "true" if free else "false"), waiting)

    def test_runners_that_go_offline_shorten_the_line(self):
        data = {"runs": {"in_progress": [2]}, "jobs": {"2": [job("in_progress", "self-hosted", "flyer")] * 4}}
        for online, free in (("4", 4), ("3", 2), ("2", 0), ("0", 0)):
            self.assertEqual(self.pick(data, online=online)["flyer_free"], str(free), online)

    def test_each_flyer_job_takes_one_place(self):
        for label in ("flyer", "flyer-wasm"):
            for status in ("queued", "in_progress"):
                for count in range(0, 11):
                    data = {"runs": {"in_progress": [2]},
                            "jobs": {"2": [job(status, "self-hosted", label)] * count}}
                    picked = self.pick(data)
                    free = max(0, 8 - count)
                    self.assertEqual(picked["flyer_free"], str(free), (label, status, count))
                    self.assertEqual(picked["flyer"], "true" if free >= 1 else "false")
                    self.assertEqual(picked["flyer_spare"], "true" if free >= 2 else "false")

    def test_jobs_fill_the_runners_that_are_online(self):
        data = {"runs": {"in_progress": [2]},
                "jobs": {"2": [job("in_progress", "self-hosted", "flyer")] * 2}}
        for online, free in (("1", "0"), ("2", "2"), ("3", "4"), ("4", "6"), ("9", "6")):
            self.assertEqual(self.pick(data, online=online)["flyer_free"], free, online)

    def test_light_jobs_take_no_slot(self):
        light = job("in_progress", "self-hosted", "flyer-light")
        data = {"runs": {"in_progress": [2]}, "jobs": {"2": [light] * 5}}
        self.assertEqual(self.pick(data)["flyer_free"], "8")

    def test_fork_and_bot_pull_requests_never_use_flyer(self):
        # Heavy jobs: ci.yml tells assign-flyer.py whose pull request it is (test_assign_flyer.py).
        ci = (WORKFLOWS / "ci.yml").read_text()
        self.assertIn("OWN_BRANCH: ${{ github.event.pull_request.head.repo.full_name == github.repository }}", ci)
        self.assertIn("AUTHOR_TYPE: ${{ github.event.pull_request.user.type }}", ci)
        # Light jobs: every workflow spells the same rule out on the job.
        for path in WORKFLOWS.glob("*.yml"):
            for line in path.read_text().splitlines():
                if "runs-on:" in line and '"flyer-light"' in line:
                    self.assertIn("github.event.pull_request.head.repo.full_name == github.repository", line, path.name)
                    self.assertIn("github.event.pull_request.user.type != 'Bot'", line, path.name)

    def test_the_waiting_place_can_be_turned_off(self):
        data = {"runs": {}, "jobs": {}}
        self.assertEqual(self.pick(data, slots="4", places="1")["flyer_free"], "4")
        for places in ("", "0", "x", "-1", "20"):
            self.assertEqual(self.pick(data, slots="4", places=places)["flyer_free"], "8", places)

    def test_flyer_slot_override_is_respected(self):
        flyer = job("queued", "self-hosted", "flyer")
        data = {"runs": {"queued": [2]}, "jobs": {"2": [flyer] * 4}}
        self.assertEqual(self.pick(data, slots="3")["flyer"], "true")
        self.assertEqual(self.pick(data, slots="2")["flyer"], "false")
        self.assertEqual(self.pick(data, slots="0")["flyer"], "false")

    def test_empty_or_invalid_slot_setting_uses_four_slots(self):
        for slots in ("", "not-a-number"):
            self.assertEqual(self.pick({"runs": {}}, slots=slots)["flyer_free"], "8")

    def test_this_runs_own_jobs_do_not_count(self):
        data = {"runs": {"in_progress": [7]}, "jobs": {"7": [job("queued", "self-hosted", "macOS")]}}
        self.assertEqual(self.pick(data, run_id="7")["mac"], "true")

    def test_a_pick_in_the_middle_of_a_run_counts_its_own_jobs(self):
        flyer = [job("in_progress", "self-hosted", "flyer")] * 3
        data = {"runs": {"in_progress": [7]}, "jobs": {"7": flyer}}
        self.assertEqual(self.pick(data, run_id="7")["flyer_free"], "8")
        self.assertEqual(self.pick(data, run_id="7", count_self=True)["flyer_free"], "5")
        self.assertIn("COUNT_SELF: 1", (WORKFLOWS / "placements.yml").read_text())

    def test_any_failure_picks_github(self):
        self.assertEqual(self.pick({"fail": True}), {"mac": "false", "flyer": "false", "flyer_spare": "false", "flyer_free": "0"})
        self.assertEqual(self.pick({"runs": {}}, token=""), {"mac": "false", "flyer": "false", "flyer_spare": "false", "flyer_free": "0"})

    def test_every_self_hosted_mac_job_goes_through_the_pick(self):
        for path in WORKFLOWS.glob("*.yml"):
            for line in path.read_text().splitlines():
                if "runs-on:" in line and '"macOS"' in line:
                    self.assertIn("outputs.mac != 'true'", line, f"{path.name}: {line.strip()}")


if __name__ == "__main__":
    unittest.main()
