#!/usr/bin/env python3
"""Check local documentation links and GitHub heading anchors without network access."""

import argparse
import html
import re
import sys
import unicodedata
from pathlib import Path
from urllib.parse import unquote, urlsplit


def visible(text):
    """Hide comments and code, preserving offsets for diagnostics."""
    def blank(match):
        return re.sub(r'[^\n]', ' ', match.group())

    text = re.sub(r'<!--.*?-->', blank, text, flags=re.S)
    lines = text.splitlines(keepends=True)
    fence = None
    for i, line in enumerate(lines):
        match = re.match(r'^ {0,3}(`{3,}|~{3,})', line)
        if fence:
            lines[i] = re.sub(r'[^\n]', ' ', line)
            if match and match[1][0] == fence[0] and len(match[1]) >= len(fence) and not line[match.end():].strip():
                fence = None
        elif match:
            fence = match[1]
            lines[i] = re.sub(r'[^\n]', ' ', line)
    return ''.join(lines)


def slug(text):
    text = re.sub(r'!?\[([^\]]*)\]\([^)]*\)', r'\1', text)
    text = html.unescape(re.sub(r'<[^>]*>', '', text)).lower()
    text = text.replace('`', '').replace('*', '').replace('_', '\x00')
    text = ''.join(c for c in text if c in ' -\x00' or unicodedata.category(c)[0] in 'LN' or unicodedata.category(c) == 'Mn')
    return text.replace('\x00', '_').replace(' ', '-')


def anchors(text):
    lines = visible(text).splitlines()
    used = set()
    explicit = set(re.findall(r'<[^>]+\b(?:id|name)=["\']([^"\']+)["\']', visible(text)))
    for i, line in enumerate(lines):
        match = re.match(r'^ {0,3}#{1,6}\s+(.*?)\s*#*\s*$', line)
        title = match[1] if match else None
        if title is None and i + 1 < len(lines) and line.strip() and re.fullmatch(r' {0,3}(?:=+|-+)\s*', lines[i + 1]):
            title = line.strip()
        if title is not None:
            base = slug(title)
            name, n = base, 0
            while name in used:
                n += 1
                name = f'{base}-{n}'
            used.add(name)
    return used | explicit


# Destinations may contain balanced parentheses or be enclosed in angle brackets.
DEST = r'(<[^>\n]*>|(?:\\.|[^\s()\\]|\((?:\\.|[^()])*\))+)'
LABEL = r'\[((?:\\.|[^\[\]\\]|\[[^\]]*\])*)\]'


def links(text):
    text = visible(text)
    text = re.sub(r'(`+).*?\1', lambda m: ' ' * len(m[0]), text)
    definitions = {}
    for m in re.finditer(r'^ {0,3}\[([^\]]+)\]:\s*' + DEST, text, re.M):
        definitions[' '.join(m[1].lower().split())] = m[2].strip('<>')
    for m in re.finditer(LABEL + r'\(\s*' + DEST + r'(?:\s+["\'][^\n]*?["\'])?\s*\)', text):
        yield m[2].strip('<>'), text.count('\n', 0, m.start()) + 1
    for m in re.finditer(LABEL + r'(?:\[([^\]]*)\])?(?![(:])', text):
        key = ' '.join((m[2] or m[1]).lower().split())
        if key in definitions:
            yield definitions[key], text.count('\n', 0, m.start()) + 1
    for m in re.finditer(r'<(?:a|img)\b[^>]*?\b(?:href|src)=["\']([^"\']+)["\']', text, re.I):
        yield html.unescape(m[1]), text.count('\n', 0, m.start()) + 1


def doc_files(root):
    return [root / name for name in ('README.md', 'CONTRIBUTING.md')] + sorted((root / 'docs').rglob('*.md')) + sorted((root / 'release-notes').glob('*.md'))


def check(root):
    errors = []
    cache = {}
    files = doc_files(root)
    for source in files:
        try:
            text = source.read_text(encoding='utf-8')
            for url, line in links(text):
                parts = urlsplit(url)
                if parts.scheme or parts.netloc:
                    continue
                path = unquote(re.sub(r'\\([!"#$%&\'()*+,\-./:;<=>?@\[\]^_`{|}~])', r'\1', parts.path))
                target = (root / path.lstrip('/')) if path.startswith('/') else source.parent / path
                if not path:
                    target = source
                problem = None
                if not target.exists():
                    problem = 'file does not exist'
                elif parts.fragment and target.suffix.lower() == '.md':
                    if target not in cache:
                        cache[target] = anchors(target.read_text(encoding='utf-8'))
                    if unquote(parts.fragment) not in cache[target]:
                        problem = 'heading does not exist'
                if problem:
                    errors.append(f'{source.relative_to(root)}:{line}: {url}: {problem}')
        except (OSError, UnicodeError, ValueError) as error:
            errors.append(f'{source.relative_to(root)}: {error}')
    return files, errors


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, default=Path(__file__).resolve().parent.parent)
    args = parser.parse_args(argv)
    files, errors = check(args.root)
    for error in errors:
        print(error)
    print(f'Checked local links in {len(files)} documents: {len(errors)} broken.')
    return bool(errors)


if __name__ == '__main__':
    sys.exit(main())
