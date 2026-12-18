"""Jobs that can run on the shared self-hosted 'flyer' runners must not change those runners.

The flyer runners share one user and one ~/.cargo. A job there must not install a toolchain or
extra targets or components beyond the default profile (that changed the default toolchain
for later jobs), and Swatinem/rust-cache must be
skipped there: its post step cleans ~/.cargo/bin, which removed the shared rustup.

The 'flyer-wasm' runners carry the MSRV toolchain, the wasm targets, wasm-tools and a permanent
swap file, so the jobs that need those may use them, provided every install or root step runs
only on GitHub-hosted runners and the job checks the runner's toolchain instead.
"""
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / ".github/workflows"


def jobs(text):
    """(name, block) for every job in a workflow file, split on two-space job headers."""
    body = text.split("\njobs:\n", 1)[1]
    parts = re.split(r"^  ([A-Za-z0-9_-]+):[ \t]*(?:#.*)?\n", body, flags=re.M)
    return list(zip(parts[1::2], parts[2::2]))


def steps(block):
    """Each step's text, split on '      - ' step starts."""
    return re.split(r"^      - ", block, flags=re.M)[1:]


def can_use_flyer(block):
    runs_on = re.search(r"^    runs-on:(.*)$", block, flags=re.M)
    return bool(runs_on) and "flyer" in runs_on.group(1)


GUARD = "if [ -d .git ]; then git config --local --unset-all core.sparseCheckout || true; fi"


class FlyerJobs(unittest.TestCase):
    def test_flyer_jobs_clear_a_leftover_partial_checkout_first(self):
        checked = 0
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for name, block in jobs(path.read_text()):
                if not can_use_flyer(block) or "- uses: actions/checkout" not in block:
                    continue
                checked += 1
                self.assertIn(GUARD, block.split("- uses: actions/checkout", 1)[0], f"{path.name} {name}")
        self.assertGreater(checked, 0)

    def test_the_guard_restores_files_that_checkout_leaves_missing(self):
        with tempfile.TemporaryDirectory() as tmp:
            def git(*args, check=True):
                return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com",
                                       *args], cwd=tmp, check=check, capture_output=True, text=True)

            def checkout():
                # The commands actions/checkout runs on a reused clone.
                git("sparse-checkout", "disable")
                git("config", "--local", "--unset-all", "extensions.worktreeConfig", check=False)
                git("checkout", "--force", "HEAD")

            git("init", "-q")
            for name in ("kept.txt", "missing.txt"):
                (Path(tmp) / name).write_text(name)
            git("add", "-A")
            git("commit", "-qm", "files")
            git("config", "core.sparseCheckout", "true")
            (Path(tmp) / ".git/info").mkdir(exist_ok=True)
            (Path(tmp) / ".git/info/sparse-checkout").write_text("kept.txt\n")
            git("read-tree", "-mu", "HEAD")
            checkout()
            self.assertFalse((Path(tmp) / "missing.txt").exists())
            subprocess.run(["bash", "-c", GUARD], cwd=tmp, check=True)
            checkout()
            self.assertTrue((Path(tmp) / "missing.txt").exists())

    def test_flyer_jobs_skip_rust_cache_and_toolchain_installs(self):
        checked = 0
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for name, block in jobs(path.read_text()):
                if not can_use_flyer(block):
                    continue
                checked += 1
                for step in steps(block):
                    where = f"{path.name}: {name}: {step.splitlines()[0]}"
                    if "Swatinem/rust-cache" in step:
                        self.assertIn("runner.environment == 'github-hosted'", step, where)
                    hosted_only = "runner.environment == 'github-hosted'" in step
                    if "actions/setup-python" in step:
                        # It has no build for the runners' OS and fails; they carry python3.
                        self.assertTrue(hosted_only, where)
                    if "dtolnay/rust-toolchain" in step and not hosted_only:
                        self.assertRegex(step.splitlines()[0], r"dtolnay/rust-toolchain@stable\s*$", where)
                        self.assertNotIn("targets:", step, where)
                        # rustfmt and clippy ship in the default stable profile the runners carry.
                        for line in re.findall(r"components:(.*)", step):
                            extra = {c.strip() for c in line.split(",")} - {"rustfmt", "clippy"}
                            self.assertFalse(extra, where)
                    if re.search(r"\bsudo\b|cargo install|rustup (toolchain|target|component) (install|add)", step):
                        self.assertTrue(hosted_only, where)
        self.assertGreater(checked, 0, "no job can use the flyer runners; the test found nothing to check")

    def test_jobs_that_need_toolchains_use_only_the_provisioned_runners(self):
        text = (WORKFLOWS / "ci.yml").read_text()
        found = dict(jobs(text))
        for name in ("msrv", "wasm", "plugin-size", "plugin-host"):
            self.assertIn(name, found)
            block = found[name]
            if not can_use_flyer(block):
                continue
            runs_on = re.search(r"^    runs-on:(.*)$", block, flags=re.M).group(1)
            self.assertIn('"flyer-wasm"', runs_on, name)
            self.assertIn("scripts/ci-runner-toolchain.sh", block, name)

    def test_jobs_on_our_runners_never_leave_a_sparse_checkout_behind(self):
        """Our runners reuse one clone. With cone mode off, actions/checkout turns on
        core.sparseCheckout in the clone's own config and the next job's checkout does not clear
        it, so that job gets only the sparse files. Check out a folder in cone mode instead."""
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for name, block in jobs(path.read_text()):
                if can_use_flyer(block):
                    self.assertNotIn("sparse-checkout-cone-mode: false", block, f"{path.name}: {name}")


    def test_fmt_uses_the_light_pair_without_a_heavy_place(self):
        """fmt builds nothing: flyer-light takes it whether or not assign-flyer gave it a heavy place (12-17: it fell to GitHub with flyer-light idle)."""
        block = dict(jobs((WORKFLOWS / "ci.yml").read_text()))["fmt"]
        runs_on = next(l for l in block.splitlines() if l.strip().startswith("runs-on:"))
        self.assertLess(runs_on.index("flyer-light"), runs_on.index("flyer_jobs"), runs_on)


if __name__ == "__main__":
    unittest.main()
