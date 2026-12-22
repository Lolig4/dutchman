#!/usr/bin/env python3
"""Decisions for the nightly build: which cadmpeg it is built on, and what to tell people.

The nightly builds Dutchman's main on cadmpeg's main. When cadmpeg's main does not resolve or
build with Dutchman's main, the nightly falls back to the cadmpeg commit Cargo.toml pins, so
testers still get a current build, and a tracking issue says so.

  nightly-cadmpeg.py decide <probe exit status> <probe log>
  nightly-cadmpeg.py pinned-rev <Cargo.toml>
  nightly-cadmpeg.py notes <main|pinned> <dutchman sha> <cadmpeg main sha> <pinned rev> <date> <error>
  nightly-cadmpeg.py issue <changes result> <build> <mode> <publish result>
  nightly-cadmpeg.py issue-body <open|close> <mode> <run url> <error> <publish result>

Each command prints its answer on stdout; `decide` and `issue` print key=value lines for
$GITHUB_OUTPUT.
"""
import re
import sys

MAX_ERROR = 300
ANSI = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")
PINNED = re.compile(r'git = "https://github\.com/[A-Za-z0-9_.-]+/cadmpeg", rev = "([0-9a-f]+)"')


def first_error(log):
    """The first line that says what went wrong, on one line and not too long."""
    log = ANSI.sub("", log)
    lines = [line.strip() for line in log.splitlines() if line.strip()]
    for line in lines:
        if re.match(r"error(\[E\d+\])?:", line):
            return line[:MAX_ERROR]
    for line in lines:
        if "error" in line.lower():
            return line[:MAX_ERROR]
    return lines[-1][:MAX_ERROR] if lines else "no output from the build check"


def decide(status, log):
    """cadmpeg main when the probe passed, else the pinned commit with the reason."""
    if status == 0:
        return {"mode": "main", "error": ""}
    return {"mode": "pinned", "error": first_error(log)}


def pinned_rev(cargo_toml):
    match = PINNED.search(cargo_toml)
    if not match:
        raise ValueError("Cargo.toml pins no cadmpeg commit")
    return match.group(1)


# Remove this with the last 0.7-blocker issue.
FEWER_STEPS = (
    "**This build rebuilds fewer shape steps than Dutchman 0.6.2** (extrudes, holes, fillets). More\n"
    "parts arrive as finished shapes without editable steps. For editable history, use 0.6.2.\n\n"
)


def notes(mode, dutchman, cadmpeg_main, pinned, date, error):
    if mode == "main":
        return (
            "Nightly, not a stable release.\n\n"
            f"{FEWER_STEPS}"
            f"- Dutchman main @ {dutchman}\n"
            f"- cadmpeg main @ {cadmpeg_main}\n"
            f"- Built {date}\n\n"
            "Dutchman's main built against cadmpeg's main, with every test and the SolidCraft round\n"
            "trip passing. Use it when an issue says a fix is merged but not yet released; otherwise\n"
            "use the latest stable release.\n"
        )
    return (
        "Nightly, not a stable release.\n\n"
        f"{FEWER_STEPS}"
        f"- Dutchman main @ {dutchman}\n"
        f"- cadmpeg @ {pinned} (the commit Dutchman's main pins)\n"
        f"- cadmpeg main @ {cadmpeg_main} (not used)\n"
        f"- Built {date}\n\n"
        "cadmpeg main doesn't build with Dutchman main yet, so this build uses the cadmpeg commit\n"
        "Dutchman's main pins. Fixes merged on cadmpeg's main since that commit are not in it.\n"
        f"First error: {error}\n\n"
        "Every test and the SolidCraft round trip passed on this build. Use it when an issue says\n"
        "a fix is merged to Dutchman but not yet released; otherwise use the latest stable release.\n"
    )


def issue(changes_result, build, mode, publish_result):
    """open: a problem to report; close: the nightly is on cadmpeg main again; none: nothing."""
    if changes_result == "failure" or changes_result == "cancelled":
        return "open"
    if build != "true":
        return "none"
    if publish_result != "success":
        return "open"
    return "close" if mode == "main" else "open"


def issue_body(action, mode, run_url, error, publish_result):
    if action == "close":
        return f"The nightly built on cadmpeg main again: {run_url}\n"
    if mode == "pinned" and publish_result == "success":
        return (
            "The nightly was built on the cadmpeg commit Dutchman pins, because cadmpeg main "
            f"doesn't build with Dutchman main yet.\n\nRun: {run_url}\nFirst error: {error}\n"
        )
    return (
        "No nightly could be published.\n\n"
        + ("cadmpeg main failed the compatibility probe; the workflow selected the pinned commit.\n\n"
           if mode == "pinned" else "")
        + f"Run: {run_url}\n"
        + (f"First error: {error}\n" if error else "See the run for the failing job.\n")
    )


def main(argv):
    if len(argv) < 2:
        print(__doc__, file=sys.stderr)
        return 2
    cmd, args = argv[1], argv[2:]
    if cmd == "decide" and len(args) == 2:
        with open(args[1], encoding="utf-8", errors="replace") as f:
            result = decide(int(args[0]), f.read())
        for key, value in result.items():
            print(f"{key}={value}")
    elif cmd == "pinned-rev" and len(args) == 1:
        with open(args[0], encoding="utf-8") as f:
            print(pinned_rev(f.read()))
    elif cmd == "notes" and len(args) == 6:
        print(notes(*args), end="")
    elif cmd == "issue" and len(args) == 4:
        print(f"action={issue(*args)}")
    elif cmd == "issue-body" and len(args) == 5:
        print(issue_body(*args), end="")
    else:
        print(__doc__, file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
