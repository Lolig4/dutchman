"""Keep scheduled workflows paused during releases, including status jobs."""
from pathlib import Path
import re
import unittest
import itertools
import json

ROOT = Path(__file__).resolve().parents[2]
GATE = "github.event_name != 'schedule' || vars.RELEASE_WINDOW != '1'"


def evaluate(expression, context):
    """Evaluate the small Actions expression subset used by job gates; fail closed."""
    expression = expression.strip()
    if expression.startswith('${{') and expression.endswith('}}'):
        expression = expression[3:-2].strip()
    pattern = r"\s*('(?:[^']*)'|&&|\|\||==|!=|[!()]|[A-Za-z_][\w.-]*)"
    tokens = []
    while expression:
        match = re.match(pattern, expression)
        if not match:
            raise AssertionError(f'unrecognized expression: {expression}')
        tokens.append(match[1])
        expression = expression[match.end():].strip()
    index = 0

    def parse(level=0):
        nonlocal index
        operators = [('||',), ('&&',), ('==', '!=')]
        if level < len(operators):
            value = parse(level + 1)
            while index < len(tokens) and tokens[index] in operators[level]:
                op = tokens[index]
                index += 1
                right = parse(level + 1)
                value = {'||': lambda: value or right, '&&': lambda: value and right,
                         '==': lambda: value == right, '!=': lambda: value != right}[op]()
            return value
        if index >= len(tokens):
            raise AssertionError('missing operand')
        token = tokens[index]
        index += 1
        if token == '!':
            return not parse(level)
        if token == '(':
            value = parse()
            if index >= len(tokens) or tokens[index] != ')':
                raise AssertionError('unbalanced parentheses')
            index += 1
            return value
        if token in ('always', 'cancelled', 'failure', 'success'):
            if tokens[index:index + 2] != ['(', ')']:
                raise AssertionError('unrecognized status call')
            index += 2
            return context.get(token, token in ('always', 'success'))
        if token.startswith("'"):
            return token[1:-1]
        if token in ('true', 'false'):
            return token == 'true'
        if re.fullmatch(r'(github|vars|needs|inputs)\.[\w.-]+', token):
            return context.get(token, '')
        raise AssertionError(f'unrecognized operand: {token}')

    value = parse()
    if index != len(tokens):
        raise AssertionError('trailing expression tokens')
    return value


def condition(block):
    match = re.search(r'^    if:\s*([^\n]*)(\n(?:(?:      [^\n]*|(?! {6})[ \t]*)\n)*)?', block, re.M)
    if not match:
        return ''
    first = match[1].strip()
    continuation = match[2] or ''
    if first in ('>', '>-', '>+', '|', '|-', '|+'):
        first = ''
    expression = ' '.join([first] + [line.strip() for line in continuation.splitlines()]).strip()
    evaluate(expression, {})
    return expression


def guarded(expression):
    if expression == GATE:
        return True
    prefix = f'({GATE}) && ('
    if not expression.startswith(prefix):
        return False
    depth = 1
    quoted = False
    for offset, char in enumerate(expression[len(prefix):], len(prefix)):
        if char == "'":
            quoted = not quoted
        if not quoted:
            depth += (char == '(') - (char == ')')
            if depth == 0:
                return offset == len(expression) - 1
    return False


def scheduled_jobs(text):
    """Read job-level fields only; step conditions must not satisfy the check.

    Workflows use block mappings with two-space job names and four-space job
    fields, as in the other workflow text tests. Fail on unfamiliar job syntax
    rather than silently omitting a workflow from coverage.
    """
    header, separator, body = text.partition("\njobs:\n")
    if not re.search(r"^  schedule:", header, re.M):
        return None
    if not separator:
        raise AssertionError("scheduled workflow has no block jobs mapping")
    parts = re.split(r"^  ([\w-]+):[ \t]*(?:#[^\n]*)?\n", body, flags=re.M)
    if len(parts) == 1:
        raise AssertionError("scheduled workflow has no readable jobs")
    if parts[0].strip() and any(not line.strip().startswith('#') for line in parts[0].splitlines() if line.strip()):
        raise AssertionError('unrecognized jobs preamble')
    for block in parts[2::2]:
        if re.search(r'^  [^ #\n]', block, re.M):
            raise AssertionError('unrecognized job header')
    return dict(zip(parts[1::2], parts[2::2]))


def unguarded_jobs(text):
    jobs = scheduled_jobs(text)
    if jobs is None:
        return []
    missing = []
    for name, block in jobs.items():
        expression = condition(block)
        needs = re.search(r"^    needs:", block, re.M)
        status = re.search(r"\b(always|cancelled|failure|success)\s*\(", expression)
        # Ordinary downstream jobs skip automatically. Status functions bypass
        # that rule, so they need an explicit gate just like entry jobs.
        if needs and not status:
            continue
        if not guarded(expression):
            missing.append(name)
    return missing


class ReleaseWindowTests(unittest.TestCase):
    def test_every_scheduled_workflow_is_guarded(self):
        scheduled = []
        for path in sorted((ROOT / ".github/workflows").glob("*.y*ml")):
            with self.subTest(workflow=path.name):
                text = path.read_text()
                if scheduled_jobs(text) is not None:
                    scheduled.append(path.name)
                    self.assertEqual(unguarded_jobs(text), [])
        self.assertTrue(scheduled, "must discover scheduled workflows")

    def test_entry_jobs_and_status_jobs_require_gates(self):
        text = """on:
  schedule:
    - cron: '0 0 * * *'
jobs:
  entry:
    runs-on: ubuntu-latest
    steps:
      - if: github.event_name != 'schedule' || vars.RELEASE_WINDOW != '1'
        run: true
  child:
    needs: entry
    runs-on: ubuntu-latest
  report:
    needs: child
    if: always()
    runs-on: ubuntu-latest
"""
        self.assertEqual(unguarded_jobs(text), ["entry", "report"])
        guarded = text.replace("  entry:\n", f"  entry:\n    if: {GATE}\n")
        guarded = guarded.replace("    if: always()", f"    if: ({GATE}) && (always())")
        self.assertEqual(unguarded_jobs(guarded), [])

    def test_review_regressions(self):
        header = "on:\n  schedule:\n    - cron: daily\njobs:\n"
        for style in ('>-', '|', ''):
            with self.subTest(style=style):
                text = header + f'  report:\n    needs: entry\n    if: {style}\n      always()\n'
                self.assertEqual(unguarded_jobs(text), ['report'])
        text = header + f'  report:\n    needs: entry\n    if: ({GATE}) && (true) || always()\n'
        self.assertEqual(unguarded_jobs(text), ['report'])
        text = header + f'  entry:\n    if: {GATE}\n  rogue:  # nightly\n    runs-on: ubuntu-latest\n'
        self.assertEqual(unguarded_jobs(text), ['rogue'])
        for expression in ('unknown()', '>-oops', '(true', 'true ||'):
            with self.subTest(expression=expression), self.assertRaises(AssertionError):
                unguarded_jobs(header + f'  report:\n    needs: entry\n    if: {expression}\n')
        with self.assertRaises(AssertionError):
            scheduled_jobs(header + '  "rogue": {}\n')

    def test_behavior_matches_before_release_window(self):
        # Each job's expression without the release window; update it when a job's own rule changes.
        baseline = json.loads((Path(__file__).with_name('release_window_before.json')).read_text())
        discovered = set()
        for path in sorted((ROOT / '.github/workflows').glob('*.y*ml')):
            jobs = scheduled_jobs(path.read_text())
            if jobs is None:
                continue
            for name, block in jobs.items():
                expression = condition(block)
                if 'vars.RELEASE_WINDOW' not in expression:
                    continue
                key = f'{path.name}:{name}'
                discovered.add(key)
                old = baseline[key]
                identifiers = set(re.findall(r'\b(?:needs|inputs|github)\.[\w.-]+', expression))
                identifiers -= {'github.event_name', 'github.ref'}
                # Exercise both output booleans, every dependency result, and status outcomes.
                for value, status, event, window in itertools.product(
                        ('', 'true', 'false', 'success', 'failure', 'cancelled', 'skipped'),
                        (False, True), ('schedule', 'push', 'workflow_dispatch', 'merge_group'), ('', '1')):
                    context = dict.fromkeys(identifiers, value)
                    context.update({'github.event_name': event, 'vars.RELEASE_WINDOW': window,
                                    'github.ref': 'refs/heads/main', 'cancelled': status,
                                    'failure': status, 'success': not status})
                    with self.subTest(job=key, event=event, window=window, value=value, status=status):
                        expected = False if (event, window) == ('schedule', '1') else bool(evaluate(old, context))
                        self.assertEqual(bool(evaluate(expression, context)), expected)
        self.assertEqual(discovered, set(baseline))

    def test_main_has_one_ci_run_at_a_time(self):
        text = (ROOT / ".github/workflows/ci.yml").read_text()
        group = re.search(r'^  group: (.+)$', text, re.M)[1]
        cancel = re.search(r'^  cancel-in-progress: (.+)$', text, re.M)[1]

        def render(template, event, ref='refs/heads/main', sha='abc', run='1'):
            context = {'github.event_name': event, 'github.ref': ref, 'github.sha': sha,
                       'github.run_id': run, 'github.workflow': 'CI'}
            return re.sub(r'\$\{\{(.*?)\}\}', lambda m: str(evaluate(m[1], context)), template)

        # Pushes share a group: one runs, the newest waits, and a started run is never cancelled.
        self.assertEqual(render(group, 'push', sha='abc', run='1'), render(group, 'push', sha='def', run='2'))
        self.assertEqual(render(cancel, 'push'), 'False')
        # A run started by hand on main neither waits for them nor replaces one.
        manual = [render(group, 'workflow_dispatch', run=run) for run in ('1', '2')]
        self.assertEqual(len({*manual, render(group, 'push')}), 3)
        # The ci-full label replaces a pull request's run; any other label leaves it alone.
        def labeled(label, run):
            context = {'github.event_name': 'pull_request', 'github.ref': 'refs/pull/1/merge',
                       'github.event.action': 'labeled', 'github.event.label.name': label,
                       'github.run_id': run, 'github.workflow': 'CI'}
            return re.sub(r'\$\{\{(.*?)\}\}', lambda m: str(evaluate(m[1], context)), group)
        pushed = render(group, 'pull_request', ref='refs/pull/1/merge')
        self.assertEqual(labeled('ci-full', '7'), pushed)
        self.assertEqual(len({pushed, labeled('docs', '7'), labeled('docs', '8')}), 3)
        # Elsewhere a newer push still cancels the older run of the same ref only.
        self.assertEqual(render(cancel, 'pull_request', ref='refs/pull/1/merge'), 'True')
        self.assertNotEqual(render(group, 'pull_request', ref='refs/pull/1/merge'),
                            render(group, 'pull_request', ref='refs/pull/2/merge'))

    def test_called_placements_keep_a_group_per_main_commit(self):
        text = (ROOT / ".github/workflows/placements.yml").read_text()
        group = next(line for line in text.splitlines() if line.strip().startswith("group:"))
        self.assertIn("github.ref == 'refs/heads/main' && github.sha || github.ref", group)

    def test_every_job_of_a_main_run_has_a_time_limit(self):
        # A job without one could hold main's single run for six hours.
        for name in ("ci.yml", "placements.yml", "pin-corpus.yml"):
            body = (ROOT / ".github/workflows" / name).read_text().split("\njobs:\n", 1)[1]
            for block in re.split(r"\n(?=  [\w-]+:\n)", "\n" + body)[1:]:
                with self.subTest(workflow=name, job=block.split(":", 1)[0].strip()):
                    self.assertRegex(block, r"\n    (timeout-minutes|uses): ")

    def test_concurrency_separates_scheduled_runs(self):
        for path in (ROOT / '.github/workflows').glob('*.y*ml'):
            text = path.read_text()
            if scheduled_jobs(text) is None:
                continue
            group = re.search(r'^  group: (.+)$', text, re.M)
            self.assertIsNotNone(group, path.name)
            def render(event):
                context = {'github.event_name': event, 'github.ref': 'refs/heads/main',
                           'github.sha': 'abc', 'github.workflow': path.stem}
                return re.sub(r'\$\{\{(.*?)\}\}', lambda m: str(evaluate(m[1], context)), group[1])
            for event in ('push', 'workflow_dispatch', 'merge_group'):
                self.assertNotEqual(render('schedule'), render(event), path.name)

    def test_warning_for_unrecognized_values(self):
        text = (ROOT / '.github/workflows/ci.yml').read_text()
        step = text.split('- name: Warn about an unrecognized release window value\n', 1)[1]
        expression = re.search(r'^        if: (.+)$', step, re.M)[1]
        self.assertIn('::warning::', step.split('\n      - ', 1)[0])
        for event, value in itertools.product(('schedule', 'push', 'workflow_dispatch', 'merge_group'),
                                              ('', '1', 'true', 'yes', '0')):
            self.assertEqual(bool(evaluate(expression, {'github.event_name': event, 'vars.RELEASE_WINDOW': value})),
                             event == 'schedule' and value not in ('', '1'))

    def test_dispatch_only_workflow_needs_no_gate(self):
        self.assertIsNone(scheduled_jobs("on:\n  workflow_dispatch:\njobs:\n  run:\n"))

    def test_unrecognized_jobs_fail_closed(self):
        with self.assertRaises(AssertionError):
            scheduled_jobs("on:\n  schedule:\n    - cron: daily\njobs: {}\n")


if __name__ == "__main__":
    unittest.main()
