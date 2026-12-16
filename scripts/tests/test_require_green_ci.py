"""Release publication requires the ci-result job of full CI on the exact release commit."""
import importlib.util
import json
from pathlib import Path
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("green_ci", ROOT / "scripts/require-green-ci.py")
ci = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ci)


class ReleaseCiTests(unittest.TestCase):
    def setUp(self):
        # A finite clock makes unexpected polling fail immediately, even if sleep is mocked.
        clock = patch.object(ci.time, "monotonic", side_effect=range(0, 300, 10))
        clock.start()
        self.addCleanup(clock.stop)
        sleep = patch.object(ci.time, "sleep")
        sleep.start()
        self.addCleanup(sleep.stop)

    def make_run(self, **values):
        return {"id": 10, "head_sha": "abc", "head_branch": "v1.0.0", "event": "push",
                "status": "completed", "conclusion": "success", "html_url": "https://example/run", **values}

    def make_job(self, name="ci-result", status="completed", conclusion="success", **values):
        return {"id": 1, "name": name, "status": status, "conclusion": conclusion, **values}

    def fake_gh(self, run, jobs):
        runs = run if isinstance(run, list) else [run] if run else []
        def check_output(cmd):
            if "/jobs?" in cmd[2]:
                run_id = int(cmd[2].split("/runs/")[1].split("/")[0])
                run_jobs = jobs[run_id] if isinstance(jobs, dict) else jobs
                return json.dumps([{"jobs": run_jobs}]).encode()
            self.assertIn("workflows/ci.yml/runs?head_sha=abc&", cmd[2])
            self.assertNotIn("event=", cmd[2])
            return json.dumps([{"workflow_runs": runs}]).encode()
        return patch.object(ci.subprocess, "check_output", side_effect=check_output)

    def test_pull_request_run_on_the_same_commit_does_not_count(self):
        run = self.make_run(id=2, event="pull_request", head_branch="feature")
        with self.fake_gh(run, [self.make_job()]), patch.object(ci.time, "sleep"):
            with self.assertRaises(SystemExit):
                ci.wait("owner/repo", "abc", "v1.0.0", timeout=20)

    def test_ci_result_success_passes_while_docker_still_runs(self):
        run = self.make_run(status="in_progress", conclusion=None)
        jobs = [self.make_job(), self.make_job("docker", "in_progress", None, id=2)]
        with self.fake_gh(run, jobs), patch.object(ci.time, "sleep") as sleep:
            ci.wait("owner/repo", "abc", "v1.0.0")
            sleep.assert_not_called()

    def test_ci_result_not_success_is_refused(self):
        for conclusion in ("failure", "cancelled", "skipped", "timed_out"):
            jobs = [self.make_job(conclusion=conclusion), self.make_job("docker", conclusion="success", id=2)]
            with self.subTest(conclusion=conclusion), self.fake_gh(self.make_run(), jobs):
                with self.assertRaises(SystemExit):
                    ci.wait("owner/repo", "abc", "v1.0.0")

    def test_completed_run_without_ci_result_is_refused(self):
        with self.fake_gh(self.make_run(), [self.make_job("docker", id=2)]):
            with self.assertRaises(SystemExit):
                ci.wait("owner/repo", "abc", "v1.0.0")

    def test_no_run_is_refused(self):
        with self.fake_gh(None, []), patch.object(ci.time, "sleep"):
            with self.assertRaises(SystemExit):
                ci.wait("owner/repo", "abc", "v1.0.0", timeout=20)

    LEGS = ("test (windows-latest)", "test (macos-latest)", "test (ubuntu-24.04-arm)")

    def release(self, main=(), jobs=None, ahead=("new",), timeout=21600):
        """Ask for `abc`, which the merge queue passed, with these CI runs on main. Returns the error, or None."""
        group = self.make_run(id=1, event="merge_group", head_branch="gh-readonly-queue/main/group", created_at="T")
        main = [self.make_run(head_branch="main", **run) for run in main]
        jobs = {1: [self.make_job()], **(jobs or {})}

        def check_output(cmd):
            path = cmd[2]
            if "/jobs?" in path:
                return json.dumps([{"jobs": jobs.get(int(path.split("/runs/")[1].split("/")[0]), [])}]).encode()
            if "/compare/abc..." in path:
                head = path.split("...")[1].split("?")[0]
                return json.dumps({"status": "ahead" if head in ahead else "diverged"}).encode()
            if "head_sha=abc" in path:
                return json.dumps([{"workflow_runs": [group] + [run for run in main if run["head_sha"] == "abc"]}]).encode()
            self.assertIn("runs?branch=main&created=", path)
            return json.dumps([{"workflow_runs": main}]).encode()
        with patch.object(ci.subprocess, "check_output", side_effect=check_output), \
                patch.object(ci.time, "sleep", side_effect=TimeoutError):
            try:
                ci.wait("owner/repo", "abc", "v1.0.0", timeout=timeout)
            except (SystemExit, TimeoutError) as error:
                return error

    def legs(self, **results):
        return [self.make_job(name, conclusion=results.get(name.split("(")[1].split("-")[0], "success"), id=n)
                for n, name in enumerate(self.LEGS)]

    REPLACED = {"id": 2, "head_sha": "abc", "status": "completed", "conclusion": "cancelled"}

    def test_a_commit_whose_main_run_was_replaced_passes_on_a_newer_commits_platform_tests(self):
        self.assertIsNone(self.release([self.REPLACED, {"id": 3, "head_sha": "new"}], {3: self.legs()}))

    def test_the_queue_alone_is_not_enough(self):
        error = self.release([self.REPLACED])
        self.assertIsInstance(error, SystemExit)
        for system in ("ARM", "Windows", "macOS"):
            self.assertIn(system, str(error))

    def test_each_platform_must_be_green_somewhere(self):
        for system, name in (("windows", "Windows"), ("macos", "macOS"), ("ubuntu", "ARM")):
            for result, says in (("failure", f"{name} tests failed at new"), ("timed_out", f"{name} tests failed at new"),
                                 ("cancelled", f"no {name} test result"), ("skipped", f"no {name} test result")):
                error = self.release([self.REPLACED, {"id": 3, "head_sha": "new"}], {3: self.legs(**{system: result})})
                self.assertIsInstance(error, SystemExit, (system, result))
                self.assertIn(says, str(error))

    def test_red_on_the_commit_blocks_although_a_newer_commit_is_green(self):
        own = {"id": 2, "head_sha": "abc", "conclusion": "failure"}
        for system in ("windows", "macos", "ubuntu"):
            red = [self.make_job(conclusion="failure"), *self.legs(**{system: "failure"})]
            error = self.release([own, {"id": 3, "head_sha": "new"}], {2: red, 3: self.legs()})
            self.assertIsInstance(error, SystemExit, system)
            self.assertIn("tests failed at abc", str(error))

    def test_after_a_replaced_run_the_first_result_decides(self):
        runs = [self.REPLACED, {"id": 3, "head_sha": "new"}, {"id": 4, "head_sha": "newer"}]
        red = {3: self.legs(windows="failure"), 4: self.legs()}
        error = self.release(runs, red, ahead=("new", "newer"))
        self.assertIsInstance(error, SystemExit)
        self.assertIn("Windows tests failed at new", str(error))
        self.assertIsNone(self.release(runs, {3: self.legs(), 4: self.legs(windows="failure")}, ahead=("new", "newer")))

    def test_the_list_order_does_not_matter(self):
        runs = [{"id": 4, "head_sha": "newer"}, {"id": 3, "head_sha": "new"}, self.REPLACED]
        self.assertIsInstance(self.release(runs, {3: self.legs(macos="failure"), 4: self.legs()}, ahead=("new", "newer")), SystemExit)

    def test_a_cancelled_or_skipped_platform_asks_the_next_run(self):
        runs = [self.REPLACED, {"id": 3, "head_sha": "new"}, {"id": 4, "head_sha": "newer"}]
        for result in ("cancelled", "skipped"):
            jobs = {3: self.legs(macos=result), 4: self.legs()}
            self.assertIsNone(self.release(runs, jobs, ahead=("new", "newer")), result)

    def test_the_second_arm_try_counts(self):
        again = "test (ubuntu-24.04-arm, again)"
        new = {"id": 3, "head_sha": "new"}
        self.assertIsNone(self.release([new], {3: [*self.legs(ubuntu="failure"), self.make_job(again, id=9)]}))
        self.assertIsInstance(self.release([new], {3: [*self.legs(ubuntu="failure"),
                                                       self.make_job(again, conclusion="skipped", id=9)]}), SystemExit)
        # While the run goes on, the second try may still come.
        going = {**new, "status": "in_progress", "conclusion": None}
        self.assertIsInstance(self.release([going], {3: self.legs(ubuntu="failure")}), TimeoutError)

    def test_a_commit_that_does_not_contain_the_release_does_not_count(self):
        runs = [self.REPLACED, {"id": 3, "head_sha": "older"}]
        self.assertIsInstance(self.release(runs, {3: self.legs()}), SystemExit)

    def test_waits_while_the_deciding_run_is_unfinished(self):
        going = {"id": 3, "head_sha": "new", "status": "in_progress", "conclusion": None}
        self.assertIsInstance(self.release([self.REPLACED, going], {3: self.legs(macos=None)}), TimeoutError)
        self.assertIsNone(self.release([self.REPLACED, going], {3: self.legs()}))
        # A newer green does not overtake it.
        runs = [self.REPLACED, going, {"id": 4, "head_sha": "newer"}]
        self.assertIsInstance(self.release(runs, {3: self.legs(macos=None), 4: self.legs()}, ahead=("new", "newer")), TimeoutError)

    def rounds(self, count, runs, fail=lambda path, number: False):
        """Wait `count` rounds on `runs`; returns the paths read in each round."""
        reads = [[]]

        def check_output(cmd):
            path = cmd[2]
            reads[-1].append(path)
            if fail(path, len(reads)):
                raise ci.subprocess.CalledProcessError(1, cmd)
            if "/jobs?" in path:
                return json.dumps([{"jobs": [self.make_job()] if "/runs/1/" in path else
                                    self.legs(macos=None if "/runs/9/" in path else "cancelled")}]).encode()
            if "/compare/" in path:
                return json.dumps({"status": "ahead"}).encode()
            group = self.make_run(id=1, event="merge_group", created_at="T")
            return json.dumps([{"workflow_runs": [group] if "head_sha=abc" in path else runs}]).encode()

        def sleep(_):
            if len(reads) == count:
                raise TimeoutError
            reads.append([])
        with patch.object(ci.subprocess, "check_output", side_effect=check_output), patch.object(ci.time, "sleep", side_effect=sleep):
            with self.assertRaises((TimeoutError, ci.subprocess.CalledProcessError)) as caught:
                ci.wait("owner/repo", "abc", "v1.0.0")
        return reads, caught.exception

    def test_what_cannot_change_is_read_once(self):
        done = [self.make_run(id=n, head_branch="main", head_sha=f"s{n}") for n in range(2, 9)]
        going = self.make_run(id=9, head_branch="main", head_sha="s9", status="in_progress", conclusion=None)
        reads, _ = self.rounds(3, [*done, going])
        self.assertEqual(len([path for path in reads[0] if "/compare/" in path]), 8)
        for later in reads[1:]:
            self.assertEqual([path for path in later if "/compare/" in path], [])
            self.assertEqual([path.split("/runs/")[1].split("/")[0] for path in later if "/jobs?" in path], ["9"])
            self.assertLessEqual(len(later), 3)

    def test_a_rerun_is_read_again(self):
        reader = ci.Reader("owner/repo", "abc")
        with patch.object(ci, "run_jobs", side_effect=[["first"], ["second"]]) as read:
            run = self.make_run(run_attempt=1)
            self.assertEqual([reader.jobs(run), reader.jobs(run), reader.jobs({**run, "run_attempt": 2})],
                             [["first"], ["first"], ["second"]])
            self.assertEqual(read.call_count, 2)

    def test_a_failed_read_is_tried_again_but_not_forever(self):
        going = self.make_run(id=9, head_branch="main", head_sha="s9", status="in_progress", conclusion=None)
        reads, error = self.rounds(4, [going], lambda path, number: number in (1, 2))
        self.assertIsInstance(error, TimeoutError)
        reads, error = self.rounds(40, [going], lambda path, number: True)
        self.assertIsInstance(error, ci.subprocess.CalledProcessError)
        self.assertEqual(len(reads), 10)

    def test_all_failed_lists_every_run(self):
        runs = [self.make_run(id=1, html_url="https://example/1"),
                self.make_run(id=2, event="merge_group", html_url="https://example/2")]
        jobs = {1: [self.make_job(conclusion="failure")],
                2: [self.make_job(conclusion="cancelled")]}
        with self.fake_gh(runs, jobs):
            with self.assertRaises(SystemExit) as error:
                ci.wait("owner/repo", "abc", "v1.0.0")
        for detail in ("push run 1", "merge_group run 2", "https://example/1",
                       "https://example/2", "failure", "cancelled"):
            self.assertIn(detail, str(error.exception))

    def test_wrong_commit_success_does_not_count(self):
        runs = [self.make_run(id=1, head_sha="old"), self.make_run(id=2)]
        jobs = {1: [self.make_job()], 2: [self.make_job(conclusion="failure")]}
        with self.fake_gh(runs, jobs):
            with self.assertRaises(SystemExit):
                ci.wait("owner/repo", "abc", "v1.0.0")

    def test_running_ci_result_waits(self):
        run = self.make_run(status="in_progress", conclusion=None)
        states = [[self.make_job(status="in_progress", conclusion=None)], [self.make_job()]]
        def check_output(cmd):
            if "/jobs?" in cmd[2]:
                return json.dumps([{"jobs": [self.make_job(conclusion="failure")]
                                   if "/runs/9/" in cmd[2] else states.pop(0)}]).encode()
            return json.dumps([{"workflow_runs": [self.make_run(id=9), run]}]).encode()
        with patch.object(ci.subprocess, "check_output", side_effect=check_output), patch.object(ci.time, "sleep") as sleep:
            ci.wait("owner/repo", "abc", "v1.0.0")
            sleep.assert_called_once_with(60)
