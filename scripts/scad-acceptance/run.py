#!/usr/bin/env python3
"""OpenSCAD recipe acceptance; run with python3 -I (stdlib only)."""
import argparse
import csv
import json
import math
import os
from pathlib import Path
import shlex
import shutil
import struct
import subprocess


def load_expectations(folder):
    """The only adapter for the fixture lead's schema."""
    data = json.loads((folder / 'expected.json').read_text())
    if data.get('schema') != 1:
        raise ValueError(f"expected.json: unsupported schema {data.get('schema')!r}; need 1")
    if data.get('units') != {'length': 'mm', 'volume': 'mm3', 'angle': 'deg'}:
        raise ValueError('expected.json: need mm, mm3, deg units')
    return data['files']


def command(args, accepted=(0,)):
    result = subprocess.run(args, capture_output=True, text=True, timeout=180)
    if result.returncode not in accepted:
        raise ValueError(f"{args[0]}: {(result.stderr or result.stdout).strip()[:700]}")
    return result.stdout


def number(value):
    value = float(value)
    if not math.isfinite(value):
        raise ValueError('measurement must be finite')
    return value


def close(got, want, tol=1e-6):
    return abs(number(got) - number(want)) <= tol * abs(number(want))


def measure(data):
    bodies = data['bodies']
    if not bodies:
        raise ValueError('SolidCraft evaluated no bodies')
    errors = [t['error'] for t in data.get('timeline', []) if t.get('error')]
    if errors:
        raise ValueError(f'SolidCraft rebuild: {errors}')
    return (sum(number(b['volume_mm3']) for b in bodies),
            {side: [op(number(b['bbox'][side][i]) for b in bodies) for i in range(3)]
             for side, op in [('min', min), ('max', max)]})


def exact_tolerance(expected):
    """1e-6 relative, unless the expectation is only a rounded number (volume_precision, in
    mm3): then half its last digit, relative to the volume."""
    precision = expected.get('volume_precision')
    if precision is None and expected.get('volume_source') == 'expect.json':
        # The recipe's own number, rounded to 0.01 mm3 (until expected.json carries exact
        # values for every file).
        precision = 0.01
    if precision:
        return max(1e-6, number(precision) / 2 / abs(number(expected['volume_mm3'])))
    return 1e-6


def check_geometry(volume, bbox, expected, tolerance=None):
    if tolerance is None:
        tolerance = exact_tolerance(expected)
    if not close(volume, expected['volume_mm3'], tolerance):
        raise ValueError(f"volume {volume:g}; expected {expected['volume_mm3']:g}")
    for side in ('min', 'max'):
        if len(expected['bbox_mm'][side]) != 3:
            raise ValueError('bbox must have three coordinates')
        for got, want in zip(bbox[side], expected['bbox_mm'][side]):
            bbox_tolerance = tolerance * max(1, abs(want))
            if expected.get('volume_source') == 'expect.json' and 'volume_precision' not in expected:
                bbox_tolerance = max(bbox_tolerance, 0.0005)  # recipe bbox rounded to 0.001 mm
            if abs(number(got) - number(want)) > bbox_tolerance:
                raise ValueError(f'bbox {bbox}; expected {expected["bbox_mm"]}')


def mesh(path):
    data = path.read_bytes()
    triangles = []
    if len(data) >= 84 and 84 + 50 * struct.unpack_from('<I', data, 80)[0] == len(data):
        for offset in range(84, len(data), 50):
            vals = struct.unpack_from('<9f', data, offset + 12)
            triangles.append([vals[i:i+3] for i in (0, 3, 6)])
    else:
        vertices = [tuple(map(float, line.split()[1:])) for line in data.decode('ascii').splitlines()
                    if line.strip().startswith('vertex ')]
        if len(vertices) % 3:
            raise ValueError('STL has an incomplete triangle')
        triangles = [vertices[i:i+3] for i in range(0, len(vertices), 3)]
    if not triangles or any(len(v) != 3 for t in triangles for v in t):
        raise ValueError('STL contains no usable triangles')
    terms = []
    for a, b, c in triangles:
        terms.append((a[0]*(b[1]*c[2]-b[2]*c[1]) + a[1]*(b[2]*c[0]-b[0]*c[2])
                      + a[2]*(b[0]*c[1]-b[1]*c[0])) / 6)
    bbox = {s: [op(number(v[i]) for t in triangles for v in t) for i in range(3)]
            for s, op in [('min', min), ('max', max)]}
    return abs(math.fsum(terms)), bbox


# OpenSCAD writes STL coordinates with about six significant digits (5 becomes 4.99998), so
# even a straight-edged reference carries about 5e-6 relative error per coordinate; a volume
# sums three of them. The reference column allows that much on top of the faceting error.
# Our own conversion (column a) is still held to 1e-6 against the exact expectation.
STL_PRECISION = 2e-5


def reference_tolerance(expected):
    if not expected['curved']:
        return STL_PRECISION
    n = expected.get('fn')
    chord = 4 * (1 - math.cos(math.pi / n)) if n and n >= 3 else .02
    return chord + STL_PRECISION


def row(file_id, source, expected, args, work):
    cells = [file_id, expected.get('recipe', '?'), '-', json.dumps({k: expected[k] for k in ('volume_mm3', 'bbox_mm')}), '-', 'n/a' if 'edit' not in expected else '-', 'FAIL']
    errors = []
    output = work / (file_id + '.sc')
    converted = False
    if output.exists():
        output.unlink()
    try:
        if args.reference_only:
            raise ValueError('import not available')
        try:
            report = json.loads(command([args.dutchman, 'convert', str(source), str(output), '--replace', '--json'], accepted=(0, 3)))
        except (OSError, ValueError) as exc:
            raise ValueError(f'import not available: {exc}') from exc
        (work / (file_id + '.report.json')).write_text(json.dumps(report, indent=2))
        if report.get('ok') is False and not (report.get('completeness') or {}).get('unplaced'):
            raise ValueError(f'import not available: {report}')
        volume, bbox = measure(json.loads(command([args.solidcraft, 'eval', str(output)])))
        cells[2] = f'{volume:g}; {bbox}; verification={report.get("verification")}; unplaced={(report.get("completeness") or {}).get("unplaced", {})}; history={report.get("history")}'
        check_geometry(volume, bbox, expected)
        converted = True
    except (OSError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired) as exc:
        cells[2] = str(exc)
        errors.append(str(exc))
    ref = {'file': file_id, 'passed': False}
    try:
        openscad = shlex.split(os.environ.get('OPENSCAD', 'openscad' if shutil.which('openscad') else 'flatpak run org.openscad.OpenSCAD'))
        stl = work / (file_id + '.stl')
        if openscad and Path(openscad[0]).name == 'flatpak':
            roots = [Path.home().resolve(), Path('/var/mnt/inland/builds')]
            for path in (source.resolve(), stl.resolve()):
                if not any(path.is_relative_to(root) for root in roots):
                    raise ValueError(f'OpenSCAD flatpak cannot access {path}; use a job work/output directory under $HOME or /var/mnt/inland/builds')
        try:
            command(openscad + ['-o', str(stl), str(source)])
        except (OSError, ValueError) as exc:
            raise ValueError(f'OpenSCAD not found or reference failed: {exc}') from exc
        volume, bbox = mesh(stl)
        delta = (volume - expected['volume_mm3']) / expected['volume_mm3']
        tolerance = reference_tolerance(expected)
        cells[4] = f'{volume:g}; {bbox}; delta={delta:+.6g}; tolerance={tolerance:g}'
        ref.update(volume_mm3=volume, bbox_mm=bbox, delta=delta, tolerance=tolerance)
        check_geometry(volume, bbox, expected, tolerance)
        ref['passed'] = True
    except (OSError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired) as exc:
        ref['error'] = str(exc)
        cells[4] += '; ' + str(exc) if cells[4] != '-' else str(exc)
        errors.append(str(exc))
    args.reference_results.append(ref)
    try:
        if converted:
            listed = json.loads(command([args.solidcraft, 'exec', '--in', str(output), 'parameters.list', '{}']))
            if listed.get('cycles'):
                raise ValueError('design parameters contain cycles')
            params = {p['name']: p for p in listed['parameters']}
            for name, value in expected['params'].items():
                if name.startswith('$'):
                    continue  # $fn and friends are settings, not design parameters (docs/openscad.md)
                if name not in params:
                    raise ValueError(f'design parameter {name!r} missing')
                if params[name].get('error'):
                    raise ValueError(f"parameter {name!r}: {params[name]['error']}")
                actual = number(params[name]['value'])
                if not close(actual, value):
                    raise ValueError(f'parameter {name!r}: {actual}; expected {value}')
            if 'edit' in expected:
                edit = expected['edit']
                volume, bbox = measure(json.loads(command([args.solidcraft, 'eval', str(output), '--param', f"{edit['param']}={edit['value']}"])))
                check_geometry(volume, bbox, edit)
                cells[5] = f"yes: {edit['param']}={edit['value']}; rebuilt volume={volume:g}; bbox={bbox}"
    except (OSError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired) as exc:
        cells[5] = str(exc)
        errors.append(str(exc))
    if 'edit' in expected and not converted:
        cells[5] = 'import not available'
        errors.append(cells[5])
    cells[6] = 'PASS' if not errors else 'FAIL: ' + '; '.join(errors)
    return cells


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder', type=Path)
    parser.add_argument('--reference-only', action='store_true', help='Run only OpenSCAD reference checks; import columns remain unavailable')
    parser.add_argument('--output', type=Path, default=Path('out/scad-acceptance'))
    parser.add_argument('--dutchman', default=os.environ.get('DUTCHMAN', 'dutchman'))
    parser.add_argument('--solidcraft', default=os.environ.get('SOLIDCRAFT_CLI', 'solidcraft-cli'))
    args = parser.parse_args()
    args.reference_results = []
    args.output.mkdir(parents=True, exist_ok=True)
    try:
        expectations = load_expectations(args.folder)
        sources = {p.relative_to(args.folder).as_posix(): p for p in args.folder.rglob('*.scad')}
        if not sources:
            raise ValueError('no .scad files found')
        rows = []
        for file_id, expected in sorted(expectations.items()):
            if Path(file_id).name != file_id or file_id in ('.', '..'):
                raise ValueError(f'file id must be a filename: {file_id!r}')
            source = sources.pop(expected['scad'], None)
            if source is None:
                rows.append([file_id, expected.get('recipe', '?'), '-', '-', '-', '-', 'FAIL: .scad file missing'])
            else:
                rows.append(row(file_id, source.resolve(), expected, args, args.output.resolve()))
        for name in sorted(sources):
            rows.append([name, '?', '-', '-', '-', '-', 'FAIL: expectation missing'])
    except (OSError, ValueError, KeyError, TypeError) as exc:
        parser.exit(1, f'Acceptance input: {exc}\n')
    header = ['file id', 'recipe', 'ours (volume, bbox)', 'expected', 'OpenSCAD ref (delta)', 'params editable', 'pass']
    passed = sum(r[-1] == 'PASS' for r in rows)
    references = args.reference_results
    reference_passed = sum(r['passed'] for r in references)
    summary = {'passed': reference_passed, 'total': len(rows), 'results': references,
               'worst_deltas': sorted((r for r in references if 'delta' in r), key=lambda r: abs(r['delta']), reverse=True)[:10]}
    (args.output / 'reference-results.json').write_text(json.dumps(summary, indent=2))
    total = f'OpenSCAD references: {reference_passed}/{len(rows)} passed. Total: {passed}/{len(rows)} passed; {len(rows)-passed} failed'
    with (args.output / 'results.tsv').open('w') as stream:
        writer = csv.writer(stream, delimiter='\t')
        writer.writerows([header] + rows)
        writer.writerow([total])
    def escape(cell):
        return str(cell).replace('|', '\\|').replace('\n', ' ').replace('\r', ' ')
    markdown = '\n'.join('| ' + ' | '.join(map(escape, r)) + ' |' for r in [header, ['---']*7] + rows) + '\n\n' + total + '\n'
    (args.output / 'results.md').write_text(markdown)
    print(markdown)
    return int((reference_passed if args.reference_only else passed) != len(rows))


if __name__ == '__main__':
    raise SystemExit(main())
