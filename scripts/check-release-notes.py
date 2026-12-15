#!/usr/bin/env python3
"""Check versioned release highlights and reuse the shared prose checks."""
import importlib.util
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]


def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / f"scripts/{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


english = load("check-american-english")
oxford = load("check-oxford-comma")
VERSION = re.compile(r"\d+\.\d+\.\d+\.md")


def check(text, fragment_names=()):
    """Return (line, actionable message) pairs for a release note."""
    errors = []
    section = None
    highlights = []
    headings = {}
    fence = None
    for number, line in enumerate(text.splitlines(), 1):
        marker = re.match(r"^\s{0,3}(`{3,}|~{3,})", line)
        if marker:
            token = marker[1]
            if fence is None:
                fence = token
            elif token[0] == fence[0] and len(token) >= len(fence):
                fence = None
            continue
        if fence:
            continue
        heading = re.match(r"^##\s+(.+?)\s*#*\s*$", line)
        if heading:
            section = heading[1]
            if section in headings:
                errors.append((number, f"keep only one {section!r} section"))
            headings[section] = number
        if section == "What's new" and re.match(r"^\s*(?:[-+*]|\d+[.)])\s+", line):
            highlights.append(number)
            if not re.match(r"^\s*(?:[-+*]|\d+[.)])\s+\*\*\S.*?\*\*(?:\s|$)", line):
                errors.append((number, "start each What's new bullet with a bold lead phrase"))
        if re.search(r"\bchangelog\.d/", line) or any(
            re.search(r"(?<![\w-])" + re.escape(name) + r"(?![\w.-])", line)
            for name in fragment_names
        ):
            errors.append((number, "describe the change instead of naming a changelog fragment"))
        for _ in english.spans(line):
            errors.append((number, "use US spelling"))
    if "What's new" not in headings:
        errors.append((1, "add a ## What's new section"))
    if len(highlights) > 7:
        errors.append((highlights[7], "keep What's new to at most 7 bullets"))
    if headings.get("Breaking changes", 0) > headings.get("What's new", len(text)):
        errors.append((headings["Breaking changes"], "put Breaking changes before What's new"))
    # Joining wrapped prose lets the shared heuristic see lists split across lines.
    tokens = list(re.finditer(r"\S+", text))
    prose = " ".join(token[0] for token in tokens)
    offsets = [token.start() + i for token in tokens for i in range(len(token[0]) + 1)]
    for hit in oxford.missing_commas(prose):
        errors.append((text.count("\n", 0, offsets[hit.start()]) + 1,
                       "add a serial comma before the final and/or"))
    return errors


def main(root=ROOT, paths=None):
    names = [p.name for p in (root / "changelog.d").glob("*.md") if p.name != "README.md"]
    failed = False
    if paths is None:
        versions = [p for p in (root / "release-notes").glob("*.md") if VERSION.fullmatch(p.name)]
        paths = [max(versions, key=lambda p: tuple(map(int, p.stem.split("."))))] if versions else []
    for path in paths:
        for line, message in check(path.read_text(encoding="utf-8"), names):
            print(f"{path.relative_to(root)}:{line}: {message}")
            failed = True
    return int(failed)


if __name__ == "__main__":
    sys.exit(main(paths=[Path(p).resolve() for p in sys.argv[1:]] or None))
