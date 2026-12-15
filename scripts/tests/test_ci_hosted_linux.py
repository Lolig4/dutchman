"""A Linux job runs on our runners when one is free, unless .github/hosted-linux-jobs.txt says why not."""
from pathlib import Path
import re
import unittest

from test_ci_flyer_jobs import ROOT, WORKFLOWS, jobs

REASONS = ROOT / ".github/hosted-linux-jobs.txt"


def hosted_linux(block):
    """Whether a job can run on x86-64 Linux but never on a flyer runner."""
    runs_on = re.search(r"^    runs-on:(.*(?:\n      .*)*)", block, flags=re.M)
    if not runs_on or "flyer" in runs_on.group(1):
        return False
    where = block if "matrix." in runs_on.group(1) else runs_on.group(1)
    return bool(re.search(r"ubuntu-(latest|\d\d\.\d\d)(?!-arm)", where))


def reasons(text):
    found = {}
    for line in text.splitlines():
        if line.strip() and not line.startswith("#"):
            job, reason = line.split(":", 1)
            found[tuple(job.split())] = reason.strip()
    return found


class HostedLinuxJobs(unittest.TestCase):
    def test_every_hosted_linux_job_has_a_written_reason(self):
        listed = reasons(REASONS.read_text())
        used = set()
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for name, block in jobs(path.read_text()):
                if not hosted_linux(block):
                    continue
                key = next((k for k in ((path.name, name), (path.name, "*")) if k in listed), None)
                self.assertIsNotNone(key, f"{path.name} {name} is pinned to GitHub's Linux runners: let "
                                     "it use flyer when a slot is free, or add its reason to "
                                     ".github/hosted-linux-jobs.txt")
                used.add(key)
        self.assertEqual(set(listed) - used, set(), "these lines match no hosted Linux job")
        for key, reason in listed.items():
            self.assertGreater(len(reason), 15, key)

    def test_required_jobs_are_never_covered_by_a_whole_workflow_line(self):
        for workflow, job in reasons(REASONS.read_text()):
            if workflow in ("ci.yml", "placements.yml", "pin-corpus.yml"):
                self.assertNotEqual(job, "*", workflow)

    def test_a_pinned_linux_job_is_noticed(self):
        for runs_on in ("ubuntu-latest", "ubuntu-24.04", "${{ matrix.os }}"):
            block = f"    strategy:\n      matrix:\n        os: [ubuntu-latest, windows-latest]\n    runs-on: {runs_on}\n"
            self.assertTrue(hosted_linux(block), runs_on)
        for runs_on in ("ubuntu-24.04-arm", "windows-latest",
                        "${{ x && fromJSON('[\"self-hosted\", \"flyer\"]') || 'ubuntu-latest' }}"):
            self.assertFalse(hosted_linux(f"    runs-on: {runs_on}\n"), runs_on)


if __name__ == "__main__":
    unittest.main()
