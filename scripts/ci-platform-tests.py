#!/usr/bin/env python3
"""Decide whether a pull request also runs the Windows tests."""
import argparse
import difflib
from pathlib import PurePosixPath
import re
import subprocess
import tomllib

PLATFORM = re.compile(
    r'\bcfg(?:_attr)?\s*\([^;]*(?:target_os|target_family|windows|unix)\b'
    r'|\b(?:std|tokio|async_std)\s*::\s*(?:(?:fs|path|process)\b|\{[^}]*\b(?:fs|path|process)\b)'
    r'|\b(?:Command|Path|PathBuf|File|OpenOptions)\s*::'
    r'|\.(?:join|canonicalize|read_dir|metadata|symlink_metadata|spawn|current_dir|file_name|extension|parent|to_str|to_string_lossy)\s*\('
    r'|\b(?:fs|path|process|rustix|winapi|windows_sys)\s*::')
MODULES = re.compile(r'^crates/dutchman/src/(?:onshape(?:/|\.rs$)|share_|report_send(?:/|\.rs$)|platform(?:/|\.rs$))')


def changed_lines(before, after):
    matcher = difflib.SequenceMatcher(None, before.splitlines(), after.splitlines(), autojunk=False)
    return [line for tag, a, b, c, d in matcher.get_opcodes() if tag != 'equal'
            for line in matcher.a[a:b] + matcher.b[c:d]]


def windows_required(path, before, after):
    name = PurePosixPath(path)
    changed = '\n'.join(changed_lines(before, after))
    if not changed:
        return False
    if path.startswith(('assets/windows/', 'packaging/windows/')) or name.suffix in ('.wxs', '.wxi', '.wixproj'):
        return True
    if name.name == 'Cargo.toml':
        try:
            old, new = (tomllib.loads(text).get('target', {}) for text in (before, after))
            return old != new
        except tomllib.TOMLDecodeError:
            return True
    if name.name == 'Cargo.lock':
        try:
            def packages(text):
                return {p['name']: p for p in tomllib.loads(text).get('package', [])
                        if re.search(r'windows|winapi|win32|wasi|rustix|libc|linux|macos|darwin', p['name'])}
            return packages(before) != packages(after)
        except (tomllib.TOMLDecodeError, KeyError):
            return True
    if name.suffix != '.rs':
        return False
    if MODULES.match(path):
        return True
    # Test-only edits do not select Windows. Native platform changes within a test
    # still receive coverage when their changed lines match the same rule.
    if PLATFORM.search(changed):
        return True
    # A changed value inside a multiline cfg is also a platform change.
    for source in (before, after):
        for match in re.finditer(r'#\[cfg(?:_attr)?\([\s\S]*?\)\]', source):
            if PLATFORM.search(match.group()) and any(line.strip() and line in match.group() for line in changed.splitlines()):
                return True
    return False


def required(files):
    """files maps each changed path to its before/after text, including deletions."""
    return any(windows_required(path, before, after) for path, (before, after) in files.items())


def select(base, head="HEAD", labels=()):
    if subprocess.run(['git', 'cat-file', '-e', f'{base}^{{commit}}'], capture_output=True).returncode:
        return True
    try:
        paths = subprocess.check_output(['git', 'diff', '--no-renames', '--name-only', '-z', base, head]).split(b'\0')
    except subprocess.CalledProcessError:
        return True
    files = {}
    for raw in filter(None, paths):
        path = raw.decode('utf-8', errors='surrogateescape')
        texts = []
        for revision in (base, head):
            result = subprocess.run(['git', 'show', f'{revision}:{path}'], capture_output=True)
            if result.returncode and result.stderr and not any(
                    message in result.stderr for message in (b'does not exist', b'exists on disk, but not in')):
                return True
            if result.returncode == 0:
                try:
                    text = result.stdout.decode('utf-8')
                except UnicodeDecodeError:
                    return True
            else:
                text = ''
            texts.append(text)
        files[path] = texts
    return required(files) or "windows" in labels


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', required=True)
    parser.add_argument('--windows-label', action='store_true')
    args = parser.parse_args()
    platform = select(args.base, labels=('windows',) if args.windows_label else ())
    print(f'platform={str(platform).lower()}')
