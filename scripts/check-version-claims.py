#!/usr/bin/env python3
"""Keep current SolidCraft version claims aligned with verify.rs.

Checks README.md, docs/*.md, skills/**/*.md, and changelog.d/*.md.
Matches explicit newest/default claims, including wrapped Markdown prose, rather
than feature gates, selectable older targets, or numeric examples.
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VERSION = r'(?P<version>\d+\.\d+(?:\.\d+)?)\b'
# Strip emphasis/code delimiters without changing offsets used in diagnostics.
PATTERNS = {
    'newest': [
        rf'newest(?:\s+supported)?\s+SolidCraft(?:\s+(?:is|version|release|target))*\s*[:(]?\s*{VERSION}',
        rf'newest(?:[- ]known|\s+known|\s+supported)?\s+(?:SolidCraft\s+)?(?:release|target|version|minor)(?:\s+is)?\s*[:(]?\s*{VERSION}',
        rf'{VERSION}\s+(?:is\s+the\s+newest(?:\s+supported)?\s+(?:release|target|version)|\(newest\))',
        rf'SolidCraft\s+{VERSION}\s+as\s+the\s+newest',
        rf'newest\s+known\s+minor,\s*currently\s*\[\s*(?P<major>\d+)\s*,\s*(?P<minor>\d+)\s*\]',
        rf'NEWEST_SOLIDCRAFT\s+(?:is|=)\s*{VERSION}',
    ],
    'default': [
        rf'default\s+(?:SolidCraft\s+)?(?:target|version|minor)(?:\s+(?:stays|remains|at|is|of|currently|set|to|the))*\s*[:(]?\s*(?:SolidCraft\s+)?{VERSION}',
        rf'default\s+SolidCraft\s*(?:\(currently\s+)?{VERSION}',
        rf'default\s*\(?(?:currently\s+)?{VERSION}',
        rf'SolidCraft\s+{VERSION}\s+(?:is\s+the\s+default|by\s+default)',
        rf'DEFAULT_SOLIDCRAFT\s*\(?currently\s+{VERSION}',
    ],
}


def versions(source):
    result = {}
    for kind, name in [('newest', 'NEWEST_SOLIDCRAFT'), ('default', 'DEFAULT_SOLIDCRAFT')]:
        match = re.search(rf'pub\s+const\s+{name}\s*:\s*\[u64;\s*2\]\s*=\s*\[\s*(\d+)\s*,\s*(\d+)\s*\]\s*;', source)
        if not match:
            raise ValueError(f'Cannot read {name} in verify.rs; update the version-claim checker.')
        result[kind] = '.'.join(match.groups())
    return result


def claims(text):
    # Replacing delimiters with nothing allows normal spacing around bold text;
    # keep a map back to the original for accurate line numbers.
    offsets = [i for i, char in enumerate(text) if char not in '`*']
    clean = ''.join(text[i] for i in offsets)
    for kind, patterns in PATTERNS.items():
        for pattern in patterns:
            for match in re.finditer(pattern, clean, re.I):
                group = 'version' if 'version' in match.re.groupindex else 'major'
                found = match.group('version') if group == 'version' else f"{match.group('major')}.{match.group('minor')}"
                yield kind, found, text.count('\n', 0, offsets[match.start(group)]) + 1


def doc_files(root):
    yield root / 'README.md'
    yield from sorted((root / 'docs').glob('*.md'))
    yield from sorted((root / 'skills').rglob('*.md'))
    yield from sorted((root / 'changelog.d').glob('*.md'))


def check(root):
    expected = versions((root / 'crates/dutchman-solidcraft/src/verify.rs').read_text())
    errors = []
    for path in doc_files(root):
        for kind, found, line in claims(path.read_text()):
            if found != expected[kind]:
                errors.append(f'{path.relative_to(root)}:{line}: {kind} SolidCraft claim says {found}; use {expected[kind]} from verify.rs.')
    return sorted(set(errors))


def main():
    try:
        errors = check(ROOT)
    except (OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 1
    for error in errors:
        print(error, file=sys.stderr)
    return int(bool(errors))


if __name__ == '__main__':
    sys.exit(main())
