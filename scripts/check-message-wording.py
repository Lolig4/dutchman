#!/usr/bin/env python3
"""Check blame-free messages in Rust literals and docs/*.md.

Identifiers (including JSON keys and report codes) are not prose. Other exceptions,
including quoted output from other programs, need a path, exact fragment, and reason
(tab separated) in message-wording-allowlist.txt. Run with --list to audit all hits.
This is a conservative prose check, not a Rust type or natural-language analyzer.
"""
import importlib.util
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("english", ROOT / "scripts/check-american-english.py")
english = importlib.util.module_from_spec(spec)
spec.loader.exec_module(english)
WORDS = re.compile(r"\b(?:corrupt(?:ed|ion)?|invalid|broken|bad)\b", re.I)
IDENTIFIER = re.compile(r"[\w./:-]+\Z")


def production_literals(source):
    """Skip cfg(test) items, even when production items follow the test module."""
    literals = list(english.string_literals(source))
    # Mask strings and comments before counting item braces or finding attributes.
    masked = list(source)
    for _, a, b in literals:
        masked[a - 1:b + 1] = [' ' if c != '\n' else c for c in source[a - 1:b + 1]]
    code = ''.join(masked)
    code = re.sub(r'/\*.*?\*/|//[^\n]*', lambda m: re.sub(r'[^\n]', ' ', m[0]), code, flags=re.S)
    excluded = []
    for match in re.finditer(r'#\[\s*(?:cfg\s*\(\s*test\s*\)|test)\s*\]', code):
        start = match.start()
        brace = code.find('{', match.end())
        semi = code.find(';', match.end())
        if semi >= 0 and (brace < 0 or semi < brace):
            excluded.append((start, semi + 1))
        elif brace >= 0:
            depth = 1
            end = brace + 1
            while end < len(code) and depth:
                depth += (code[end] == '{') - (code[end] == '}')
                end += 1
            excluded.append((start, end))
    for line, a, b in literals:
        if not any(start <= a < end for start, end in excluded):
            yield line, a, b


def spans(text):
    if IDENTIFIER.fullmatch(text.strip()):
        return
    for match in WORDS.finditer(text):
        # Embedded identifiers such as invalid-input are stable interface tokens.
        if (match.start() and text[match.start() - 1] in '_-/') or (
            match.end() < len(text) and text[match.end()] in '_-/'):
            continue
        yield match.start(), match.end(), match[0].lower()


def hits(root=ROOT):
    found = []
    for path in sorted((root / 'crates').glob('*/src/**/*.rs')):
        if 'tests' in path.parts or path.name in ('tests.rs', 'test.rs'):
            continue
        source = path.read_text(encoding='utf-8')
        for line, a, b in production_literals(source):
            text = source[a:b]
            found.extend((path.relative_to(root).as_posix(), line + text.count('\n', 0, s), w, text, s, e)
                         for s, e, w in spans(text))
    for path in sorted((root / 'docs').glob('*.md')):
        source = path.read_text(encoding='utf-8')
        # Scan the whole document so wrapped descriptions cannot escape the check.
        found.extend((path.relative_to(root).as_posix(), 1 + source.count('\n', 0, s), w, source, s, e)
                     for s, e, w in spans(source))
    return found


def allowed(path=None):
    path = path or ROOT / 'scripts/message-wording-allowlist.txt'
    result = {}
    for number, line in enumerate(path.read_text(encoding='utf-8').splitlines(), 1):
        if not line.strip() or line.startswith('#'):
            continue
        parts = line.split('\t', 2)
        if len(parts) != 3 or not all(part.strip() for part in parts):
            raise ValueError(f'{path}:{number}: expected path, fragment, and reason separated by tabs')
        name, fragment, _ = parts
        result.setdefault(name, []).append(fragment)
    return result


def main():
    found = hits()
    bad = english.violations(found, allowed()) if '--list' not in sys.argv else found
    for path, line, word, text, a, b in bad:
        start = text.rfind('\n', 0, a) + 1
        end = text.find('\n', b)
        print(f'{path}:{line}: reconsider "{word}": {text[start:end if end >= 0 else len(text)].strip()}')
    return int(bool(bad) and '--list' not in sys.argv)


if __name__ == '__main__':
    sys.exit(main())
