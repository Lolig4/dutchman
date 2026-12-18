#!/usr/bin/env python3
"""Check user-facing docs paths against local pages and GitHub heading anchors.

No network is used. Source strings cover optional front ends and templates; --binary
also checks the strings embedded in a built executable, including generated help.
"""

import argparse
import re
import unicodedata
from pathlib import Path
from urllib.parse import unquote

LINK = re.compile(r"docs/[\w./-]+\.md(?:#[\w%-]+)?")
# Include normal/raw Rust strings and clap's help doc comments, but not ordinary
# implementation comments (which can refer to docs in upstream repositories).
STRINGS = re.compile(r'r(?P<hashes>\#*)".*?"(?P=hashes)|"(?:\\.|[^"\\])*"|///[^\n]*|//[^\n]*|/\*.*?\*/', re.S)


def anchors(markdown):
    result = set()
    counts = {}
    fence = None
    lines = markdown.splitlines()
    for index, line in enumerate(lines):
        marker = re.match(r"^\s{0,3}(`{3,}|~{3,})", line)
        if marker:
            token = marker.group(1)
            if fence is None:
                fence = token
            elif token[0] == fence[0] and len(token) >= len(fence):
                fence = None
            continue
        if fence:
            continue
        heading = re.match(r"^ {0,3}#{1,6}\s+(.+?)(?:\s+#+)?\s*$", line)
        text = heading.group(1) if heading else None
        if index + 1 < len(lines) and re.fullmatch(r" {0,3}(?:=+|-+)\s*", lines[index + 1]) and line.strip():
            text = line.strip()
        if text is None:
            continue
        text = re.sub(r"<[^>]*>", "", text).lower()
        slug = "".join(c for c in text if c in " -_" or unicodedata.category(c)[0] in "LNM")
        slug = slug.replace(" ", "-")
        count = counts.get(slug, 0)
        counts[slug] = count + 1
        anchor = f"{slug}-{count}" if count else slug
        while anchor in result:
            count += 1
            counts[slug] = count + 1
            anchor = f"{slug}-{count}"
        result.add(anchor)
    result.update(re.findall(r'<a\s+(?:id|name)=["\']([^"\']+)', markdown))
    return result


def links(text):
    return set(LINK.findall(text))


# A built executable also carries its dependencies' strings, which link to their own
# repositories' docs/ folders. Bare paths in Dutchman's own code are covered by the source
# scan, so from a binary only links into this repository are checked.
OWN_LINK = re.compile(r"dutchman-cad/dutchman/(?:blob|tree)/[\w.-]+/(" + LINK.pattern + ")")


def binary_links(text):
    return set(OWN_LINK.findall(text))


def source_links(root):
    for path in sorted((root / "crates").glob("*/src/**/*.rs")):
        if "tests" in path.parts or path.name in ("tests.rs",) or path.stem.endswith("_tests"):
            continue
        text = path.read_text(encoding="utf-8")
        for match in STRINGS.finditer(text):
            value = match.group()
            if value.startswith(("//", "/*")) and not value.startswith("///"):
                continue
            for link in links(value):
                yield str(path.relative_to(root)), link
    for path in sorted((root / "crates").glob("*/templates/**/*.html")):
        for link in links(path.read_text(encoding="utf-8")):
            yield str(path.relative_to(root)), link


def check(root, references):
    failures = []
    for origin, link in sorted(set(references)):
        page, _, fragment = link.partition("#")
        path = root / page
        if not path.is_file():
            failures.append(f"{origin}: {link}: page does not exist")
        elif fragment and unquote(fragment) not in anchors(path.read_text(encoding="utf-8")):
            failures.append(f"{origin}: {link}: heading does not exist")
    return failures


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--binary", type=Path, action="append", default=[])
    args = parser.parse_args()
    references = list(source_links(args.root))
    for binary in args.binary:
        references.extend((str(binary), link) for link in binary_links(binary.read_bytes().decode("utf-8", errors="replace")))
    failures = check(args.root, references)
    for failure in failures:
        print(failure)
    print(f"Checked {len(set(references))} documentation references; {len(failures)} broken.")
    return bool(failures)


if __name__ == "__main__":
    raise SystemExit(main())
