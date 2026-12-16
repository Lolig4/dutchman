"""Targeted stdlib checks, run with -I."""
import importlib.util
from pathlib import Path
import struct
import json
import tempfile
import unittest
from unittest import mock
from types import SimpleNamespace

spec = importlib.util.spec_from_file_location('acceptance', Path(__file__).with_name('run.py'))
h = importlib.util.module_from_spec(spec)
spec.loader.exec_module(h)


class HarnessTests(unittest.TestCase):
    def test_conversion_exit_three_keeps_report(self):
        result = SimpleNamespace(returncode=3, stdout='{"ok":true}', stderr='unplaced part')
        with mock.patch.object(h.subprocess, 'run', return_value=result):
            self.assertEqual(h.command(['dutchman', 'convert'], accepted=(0, 3)), result.stdout)
            with self.assertRaises(ValueError):
                h.command(['solidcraft', 'eval'])
            result.returncode = 1
            with self.assertRaises(ValueError):
                h.command(['dutchman', 'convert'], accepted=(0, 3))

    def test_samples(self):
        data = h.load_expectations(Path(__file__).with_name('samples'))
        self.assertEqual(len(data), 4)
        for expected in data.values():
            h.check_geometry(expected['volume_mm3'], expected['bbox_mm'], expected)
            self.assertIn(expected['edit']['param'], expected['params'])

    def test_schema(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            (folder/'expected.json').write_text('{"schema":2}')
            with self.assertRaisesRegex(ValueError, 'unsupported schema'):
                h.load_expectations(folder)

    def test_tetrahedron_binary_and_ascii(self):
        triangles = [((0,0,0),(0,1,0),(1,0,0)), ((0,0,0),(1,0,0),(0,0,1)),
                     ((0,0,0),(0,0,1),(0,1,0)), ((1,0,0),(0,1,0),(0,0,1))]
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)/'mesh.stl'
            path.write_bytes(b'solid'+b' ' * 75 + struct.pack('<I', 4) + b''.join(
                struct.pack('<12fH', 0,0,0, *[n for v in t for n in v], 0) for t in triangles))
            self.assertAlmostEqual(h.mesh(path)[0], 1/6)
            path.write_text('solid test\n' + '\n'.join('vertex '+' '.join(map(str,v)) for t in triangles for v in t) + '\nendsolid')
            volume, bbox = h.mesh(path)
            self.assertAlmostEqual(volume, 1/6)
            self.assertEqual(bbox['max'], [1,1,1])

    def test_parameter_edit_rebuild(self):
        expected = h.load_expectations(Path(__file__).with_name('samples'))['polygon']
        args = SimpleNamespace(reference_only=False, reference_results=[], dutchman='dutchman', solidcraft='solidcraft-cli')
        def invoke(argv, accepted=(0,)):
            if argv[0] == 'dutchman':
                Path(argv[4]).write_text('synthetic mock design')
                return json.dumps({'ok': False, 'completeness': {'unplaced': {'Panel': 2}}})
            if 'parameters.list' in argv:
                return json.dumps({'parameters': [{'name': k, 'value': v} for k,v in expected['params'].items()], 'cycles': []})
            if argv[0] == 'openscad':
                return ''
            geometry = expected['edit'] if '--param' in argv else expected
            return json.dumps({'bodies': [{'volume_mm3': geometry['volume_mm3'], 'bbox': geometry['bbox_mm']}]})
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict(h.os.environ, {'OPENSCAD': 'openscad'}), mock.patch.object(h, 'command', side_effect=invoke) as command, mock.patch.object(h, 'mesh', return_value=(240, expected['bbox_mm'])):
            cells = h.row('polygon', Path(tmp)/'polygon.scad', expected, args, Path(tmp))
            self.assertEqual(cells[-1], 'PASS')
            self.assertIn('yes: height=12', cells[5])
            self.assertTrue(any('--param' in call.args[0] for call in command.call_args_list))

    def test_reference_only_records_pass_and_failure(self):
        expected = h.load_expectations(Path(__file__).with_name('samples'))['polygon']
        args = SimpleNamespace(reference_only=True, reference_results=[])
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict(h.os.environ, {'OPENSCAD': 'openscad'}), mock.patch.object(h, 'command', return_value=''), mock.patch.object(h, 'mesh', return_value=(240, expected['bbox_mm'])):
            cells = h.row('polygon', Path(tmp)/'polygon.scad', expected, args, Path(tmp))
            self.assertTrue(args.reference_results[-1]['passed'])
            self.assertEqual(cells[2], 'import not available')
            self.assertEqual(cells[5], 'import not available')
        with tempfile.TemporaryDirectory() as tmp, mock.patch.dict(h.os.environ, {'OPENSCAD': 'openscad'}), mock.patch.object(h, 'command', return_value=''), mock.patch.object(h, 'mesh', return_value=(300, expected['bbox_mm'])):
            h.row('polygon', Path(tmp)/'polygon.scad', expected, args, Path(tmp))
            self.assertFalse(args.reference_results[-1]['passed'])
            self.assertEqual(args.reference_results[-1]['delta'], .25)

    def test_rounded_expectations_use_their_precision(self):
        self.assertEqual(h.exact_tolerance({'volume_mm3': 6000.0}), 1e-6)
        self.assertAlmostEqual(
            h.exact_tolerance({'volume_mm3': 529.41, 'volume_precision': 0.01}), 0.005 / 529.41)
        h.check_geometry(529.405086, {'min': [0, 0, 0], 'max': [1, 1, 1]},
                         {'volume_mm3': 529.41, 'volume_precision': 0.01,
                          'bbox_mm': {'min': [0, 0, 0], 'max': [1, 1, 1]}})

    def test_tolerance_and_mismatch(self):
        self.assertEqual(h.reference_tolerance({'curved':False}), h.STL_PRECISION)
        self.assertEqual(h.reference_tolerance({'curved':True,'fn':None}), .02 + h.STL_PRECISION)
        with self.assertRaises(ValueError):
            h.close(float('nan'), 1)
        with self.assertRaises(ValueError):
            h.check_geometry(2, {'min':[0]*3,'max':[1]*3}, {'volume_mm3':1,'bbox_mm':{'min':[0]*3,'max':[1]*3}})


if __name__ == '__main__':
    unittest.main()
