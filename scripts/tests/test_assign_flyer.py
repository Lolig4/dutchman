"""scripts/assign-flyer.py: one flyer slot per job, the test job first, none for forks or bots."""
from pathlib import Path
import json
import os
import re
import subprocess
import sys
import unittest

from test_ci_flyer_jobs import ROOT, WORKFLOWS, can_use_flyer, jobs

SCRIPT = ROOT / "scripts/assign-flyer.py"
OWN = {"EVENT": "pull_request", "OWN_BRANCH": "true", "AUTHOR_TYPE": "User"}
ALL = {"FULL": "true", "CODE": "true", "PLUGIN": "true", "PLUGIN_SIZE": "true", "LOCKFILE": "true",
       "PLACEMENTS": "true", "PLATFORM": "true", "GUI": "true"}


class AssignFlyer(unittest.TestCase):
    def assign(self, **env):
        done = subprocess.run([sys.executable, str(SCRIPT)], env={"PATH": os.environ["PATH"], **env},
                              capture_output=True, text=True, check=True)
        self.assertTrue(done.stdout.startswith("flyer_jobs="))
        return json.loads(done.stdout.split("=", 1)[1])

    def test_one_slot_goes_to_the_test_job(self):
        self.assertEqual(self.assign(EVENT="merge_group", CODE="true", FREE="1"), ["test"])

    def test_slots_follow_the_fixed_order(self):
        self.assertEqual(self.assign(EVENT="push", REF="refs/heads/main", FREE="5", **ALL),
                         ["test", "clippy", "plugin-host", "plugin-size", "msrv"])

    def test_jobs_that_will_not_run_take_no_slot(self):
        self.assertEqual(self.assign(CODE="true", FREE="9", **OWN), ["test", "clippy", "fmt"])
        # A pull request that leaves the slow checks to the queue holds no place for them.
        self.assertEqual(self.assign(FREE="99", **OWN, **{**ALL, "FULL": "false"}), ["test", "clippy", "fmt", "gui-shots"])
        self.assertEqual(self.assign(CODE="true", QUEUE_CHECKS="true", FREE="9", **OWN),
                         ["test", "clippy", "solidcraft-roundtrip newest", "solidcraft-roundtrip 0.18.2", "fmt"])
        self.assertEqual(self.assign(CODE="false", FREE="9", **OWN), ["docs"])

    def test_a_pull_request_leaves_one_slot_for_the_queue(self):
        self.assertEqual(self.assign(CODE="true", FREE="1", **OWN), [])
        self.assertEqual(self.assign(CODE="true", FREE="2", **OWN), ["test"])
        self.assertEqual(self.assign(EVENT="workflow_dispatch", FREE="2", **ALL), ["test"])

    def test_placements_are_handed_out_when_their_build_is_done(self):
        both = ["placements railcore", "placements robot-arm"]
        self.assertEqual(self.assign(EVENT="merge_group", FREE="9", STAGE="placements"), both + ["placements-voron"])
        self.assertEqual(self.assign(EVENT="merge_group", FREE="1", STAGE="placements"), both[:1])
        self.assertEqual(self.assign(FREE="9", STAGE="placements", OWN_BRANCH="false", EVENT="pull_request", AUTHOR_TYPE="User"), [])
        placements = dict(jobs((WORKFLOWS / "placements.yml").read_text()))["placements"]
        # A failed pick must not lose the checks: they run on GitHub's.
        self.assertIn("needs.pick.outputs.flyer_jobs || '[]'", placements)
        self.assertIn("if: ${{ !cancelled() && needs.build.result == 'success' }}", placements)

    def test_the_pin_comparison_takes_one_place_and_stays_on_one_machine_kind(self):
        self.assertEqual(self.assign(EVENT="merge_group", FREE="9", STAGE="pin-corpus"), ["pin-corpus"])
        self.assertEqual(self.assign(FREE="1", STAGE="pin-corpus", **OWN), [])
        self.assertEqual(self.assign(FREE="9", STAGE="pin-corpus", **{**OWN, "OWN_BRANCH": "false"}), [])
        found = dict(jobs((WORKFLOWS / "pin-corpus.yml").read_text()))
        # A binary built on one of our machines may not start on an older one, so both heavy jobs
        # ask for the same label.
        for name in ("build", "convert"):
            self.assertIn('["self-hosted", "flyer", "dagger"]', found[name], name)
            self.assertIn("'pin-corpus')", found[name], name)

    def test_forks_and_bots_get_nothing(self):
        for who in ({"OWN_BRANCH": "false"}, {"AUTHOR_TYPE": "Bot"}, {"AUTHOR_TYPE": ""}):
            self.assertEqual(self.assign(CODE="true", FREE="9", **{**OWN, **who}), [], who)

    def test_other_events_switched_off_or_unreadable_counts_get_nothing(self):
        self.assertEqual(self.assign(EVENT="schedule", FREE="9", **ALL), [])
        self.assertEqual(self.assign(EVENT="push", REF="refs/tags/v1", FREE="9", **ALL), [])
        self.assertEqual(self.assign(EVENT="merge_group", FLYER="off", FREE="9", **ALL), [])
        for free in ("", "x", "-1"):
            self.assertEqual(self.assign(EVENT="merge_group", FREE=free, **ALL), [])

    def test_every_flyer_job_is_handed_out_and_every_name_is_read(self):
        offered = set(self.assign(EVENT="workflow_dispatch", FREE="99", **ALL))
        later = set(self.assign(EVENT="workflow_dispatch", FREE="99", STAGE="placements"))
        self.assertFalse(offered & later)
        offered |= later
        offered |= set(self.assign(EVENT="pull_request", FREE="99", CODE="false", OWN_BRANCH="true",
                                   AUTHOR_TYPE="User"))
        read = set()
        for workflow in ("ci.yml", "placements.yml"):
            for name, block in jobs((WORKFLOWS / workflow).read_text()):
                runs_on = re.search(r"^    runs-on:(.*)$", block, flags=re.M)
                # The light jobs always take flyer-light and are never handed a flyer place.
                if not can_use_flyer(block):
                    continue
                if "flyer-light" in runs_on.group(1) and "flyer_jobs" not in runs_on.group(1):
                    continue
                self.assertRegex(runs_on.group(1), r"flyer[_-]jobs", name)
                if "format(" in runs_on.group(1):
                    self.assertIn(f"format('{name} {{0}}'", runs_on.group(1))
                    read |= {job for job in offered if job.startswith(name + " ")}
                else:
                    self.assertIn(f"'{name}')", runs_on.group(1))
                    read.add(name)
        self.assertEqual(read, offered)

    def test_the_linux_test_job_keeps_its_name_and_gets_time(self):
        test = dict(jobs((WORKFLOWS / "ci.yml").read_text()))["test"]
        self.assertNotRegex(test, r"(?m)^    name:")
        self.assertIn("\"ubuntu-latest\"", test)
        self.assertIn("contains(fromJSON(needs.changes.outputs.flyer_jobs), 'test') && 90 || 45", test)

    def test_jobs_the_queue_passed_take_no_slot_on_main(self):
        run = dict(EVENT="push", REF="refs/heads/main", FULL="true", CODE="true", FREE="99")
        again = '["clippy", "fmt", "solidcraft-roundtrip", "test"]'
        left = set(self.assign(**run)) - set(self.assign(**run, QUEUE_PASSED=again))
        self.assertEqual(left, {"test", "clippy", "fmt", "solidcraft-roundtrip newest", "solidcraft-roundtrip 0.18.2"})
        self.assertEqual(self.assign(**run), self.assign(**run, QUEUE_PASSED=""))


if __name__ == "__main__":
    unittest.main()
