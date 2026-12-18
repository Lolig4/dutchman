"""Run and compare the public placement corpus across a cadmpeg pin move."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import urllib.request


def expected_changes(body):
    expected = set()
    active = False
    for line in body.splitlines():
        heading = re.match(r'^#{1,6}\s+(.+)$', line)
        if heading:
            active = heading[1].rstrip('#').strip().lower() == 'expected changes'
        elif active:
            bullet = re.match(r'^\s*[-*](\s+)', line)
            if bullet:
                entry = line[bullet.end():]
                # Preserve greedy prefix whitespace, including its one-character
                # fallback when the name itself consists only of whitespace.
                candidates = [entry]
                if len(bullet[1]) > 1:
                    candidates.append(bullet[1][-1:] + entry)
                for candidate in candidates:
                    if candidate.startswith('`'):
                        candidate = candidate[1:]
                    delimiter = candidate.find(':', 1)
                    if delimiter < 0:
                        continue
                    name = candidate[:delimiter]
                    if name.rstrip().endswith('`'):
                        name = name.rstrip()[:-1]
                    if name and '`' not in name and candidate[delimiter + 1:].strip():
                        expected.add(name.strip())
                        break
    return expected


def load(paths):
    rows = {}
    for path in paths:
        for line in Path(path).read_text().splitlines():
            row = json.loads(line)
            name = row['file']
            if name in rows:
                raise ValueError(f'Duplicate result: {name}')
            for key in ('rebuilt', 'total'):
                if type(row[key]) is not int or row[key] < 0:
                    raise ValueError(f'Bad {key}: {name}')
            for key in ('timed_out', 'verified'):
                if type(row[key]) is not bool:
                    raise ValueError(f'Bad {key}: {name}')
            rows[name] = row
    return rows


def compare(before, after, body):
    if not before or before.keys() != after.keys():
        raise ValueError('Corpus results are empty or file sets differ')
    allowed = expected_changes(body)
    counts = dict(better=0, worse=0, same=0)
    failures = []
    for name, old in before.items():
        new = after[name]
        worse = new['rebuilt'] < old['rebuilt'] or (new['timed_out'] and not old['timed_out'])
        counts['worse' if worse else 'better' if new['rebuilt'] > old['rebuilt'] else 'same'] += 1
        if worse and name not in allowed:
            failures.append(name)
    summary = '| Metric | Before | After |\n|---|---:|---:|\n'
    for key in ('rebuilt', 'timed_out'):
        summary += f'| {key} | {sum(r[key] for r in before.values())} | {sum(r[key] for r in after.values())} |\n'
    summary += '\n| Better | Worse | Same |\n|---:|---:|---:|\n'
    summary += f"| {counts['better']} | {counts['worse']} | {counts['same']} |\n"
    if failures:
        summary += '\nUnexpected regressions:\n' + ''.join(f'- `{n}`\n' for n in failures)
    return failures, summary


def run(args):
    manifest = json.loads(Path(args.manifest).read_text())
    with Path(args.output).open('w') as rows:
        for index, entry in enumerate(manifest):
            if index % args.shards != args.shard:
                continue
            with tempfile.TemporaryDirectory(dir=args.work) as tmp:
                source = Path(tmp) / entry['file']
                urllib.request.urlretrieve(entry['url'], source)
                if hashlib.sha256(source.read_bytes()).hexdigest() != entry['sha256']:
                    raise ValueError(f"Download checksum differs: {entry['file']}")
                report = Path(tmp) / 'report.json'
                timed_out = False
                with report.open('w') as stdout, (Path(tmp) / 'stderr').open('w') as stderr:
                    process = subprocess.Popen([str(Path(args.binary).resolve()), 'convert', str(source), '-o', str(Path(tmp) / 'out.sc'), '--json', '--quiet', '--yes'], stdout=stdout, stderr=stderr, start_new_session=True)
                    try:
                        process.wait(timeout=420)
                    except subprocess.TimeoutExpired:
                        timed_out = True
                        os.killpg(process.pid, signal.SIGKILL)
                        process.wait()
                # A refused conversion has no retained history. Malformed successful reports
                # are infrastructure failures, never silently treated as an empty model.
                data = {} if timed_out else json.loads(report.read_text())
                history = data.get('history') or {}
                row = dict(file=entry['file'], rebuilt=history.get('rebuilt', 0), total=history.get('total', 0), timed_out=timed_out, verified=data.get('verification', {}).get('status') == 'verified')
                rows.write(json.dumps(row) + '\n')
                rows.flush()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    runner = commands.add_parser('run')
    for arg in ('binary', 'manifest', 'output', 'work'):
        runner.add_argument('--' + arg, required=True)
    runner.add_argument('--shard', type=int, required=True)
    runner.add_argument('--shards', type=int, default=8)
    diff = commands.add_parser('compare')
    diff.add_argument('--before', nargs='+', required=True)
    diff.add_argument('--after', nargs='+', required=True)
    diff.add_argument('--body', required=True)
    diff.add_argument('--manifest', required=True)
    args = parser.parse_args()
    if args.command == 'run':
        run(args)
        return 0
    before, after = load(args.before), load(args.after)
    names = {entry['file'] for entry in json.loads(Path(args.manifest).read_text())}
    if before.keys() != names or after.keys() != names:
        raise ValueError('Results do not cover the corpus manifest')
    failures, summary = compare(before, after, Path(args.body).read_text())
    print(summary)
    if os.environ.get('GITHUB_STEP_SUMMARY'):
        with open(os.environ['GITHUB_STEP_SUMMARY'], 'a') as output:
            output.write(summary)
    return bool(failures)


if __name__ == '__main__':
    sys.exit(main())
