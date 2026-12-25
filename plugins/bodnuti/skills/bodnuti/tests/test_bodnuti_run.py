#!/usr/bin/env python3
"""Offline tests for bodnuti_run.py. They run no container and no git.

Run from the plugin directory:
    python3 -m unittest discover -s skills/bodnuti/tests
"""

import contextlib
import io
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / 'scripts'))

import bodnuti_run  # noqa: E402


class EngineTests(unittest.TestCase):
    def test_prefers_podman(self):
        with mock.patch('shutil.which', side_effect=lambda n: f'/usr/bin/{n}'):
            self.assertEqual(bodnuti_run.pick_engine(), 'podman')

    def test_falls_back_to_docker(self):
        with mock.patch('shutil.which', side_effect=lambda n: '/bin/docker' if n == 'docker' else None):
            self.assertEqual(bodnuti_run.pick_engine(), 'docker')

    def test_none_installed(self):
        with mock.patch('shutil.which', return_value=None), self.assertRaises(SystemExit):
            bodnuti_run.pick_engine()


class RangeBaseTests(unittest.TestCase):
    def test_two_dot_range(self):
        self.assertEqual(bodnuti_run.range_base('origin/master..HEAD'), 'origin/master')

    def test_single_rev(self):
        self.assertEqual(bodnuti_run.range_base('HEAD~3'), 'HEAD~3')


class CommandTests(unittest.TestCase):
    def test_podman_keeps_uid_and_relabels(self):
        cmd = bodnuti_run.container_command('podman', 'img:latest', '/w', ['--repo', '/work/repo'],
                                            {'BODNUTI_OECORE': '/work/oecore'}, 'newer')
        self.assertEqual(cmd[:4], ['podman', 'run', '--rm', '--pull=newer'])
        self.assertIn('--userns=keep-id', cmd)
        self.assertIn('/w:/work:Z', cmd)
        self.assertIn('BODNUTI_OECORE=/work/oecore', cmd)
        self.assertEqual(cmd[-4:], ['img:latest', 'check', '--repo', '/work/repo'])

    def test_docker_runs_as_user(self):
        cmd = bodnuti_run.container_command('docker', 'img:0.3.0', '/w', [])
        self.assertIn('--user', cmd)
        self.assertIn('/w:/work', cmd)
        self.assertNotIn('--userns=keep-id', cmd)
        self.assertIn('--pull=missing', cmd)
        self.assertNotIn('--network', cmd)

    def test_no_network(self):
        for engine in ('podman', 'docker'):
            cmd = bodnuti_run.container_command(engine, 'img', '/w', [], network=False)
            self.assertEqual(cmd[cmd.index('--network') + 1], 'none')
            self.assertLess(cmd.index('--network'), cmd.index('img'))


class OelintConfigTests(unittest.TestCase):
    def test_copies_only_the_config_and_json_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp, 'layer [1]')
            src.mkdir()
            for name in ('.oelint.cfg', 'constants.json', 'notes.md'):
                (src / name).write_text(name)
            dst = Path(tmp, 'cfg')
            bodnuti_run.copy_oelint_config(str(src / '.oelint.cfg'), str(dst))
            self.assertEqual(sorted(f.name for f in dst.iterdir()), ['.oelint.cfg', 'constants.json'])


class MainTests(unittest.TestCase):
    def run_main(self, *argv):
        """The container command main() would run."""
        with mock.patch.object(bodnuti_run, 'run', return_value='true\n'), \
                mock.patch.object(bodnuti_run, 'standalone_clone'), \
                mock.patch.object(bodnuti_run, 'pick_engine', return_value='docker'), \
                mock.patch('subprocess.run') as container, \
                contextlib.redirect_stderr(io.StringIO()):
            container.return_value.returncode = 0
            self.assertEqual(bodnuti_run.main(['--repo', '.', *argv]), 0)
        return container.call_args.args[0]

    def test_release_and_oelint_config(self):
        with tempfile.TemporaryDirectory() as tmp:
            cfg, patch = Path(tmp, '.oelint.cfg'), Path(tmp, '0001-x.patch')
            cfg.touch()
            patch.touch()
            cmd = self.run_main('--mbox', str(patch), '--release', 'scarthgap',
                                '--oelint-config', str(cfg), '--no-network')
        self.assertEqual(cmd[cmd.index('--release') + 1], 'scarthgap')
        self.assertIn('OELINT_CONFIG=/work/cfg/.oelint.cfg', cmd)
        self.assertIn('--network', cmd)

    def test_defaults_pass_none_of_them(self):
        cmd = self.run_main('--message-id', 'x@y')
        self.assertNotIn('--release', cmd)
        self.assertNotIn('--network', cmd)
        self.assertFalse([a for a in cmd if a.startswith('OELINT_CONFIG')])

    def test_rejects_bad_options(self):
        for argv in (['--message-id', 'x@y', '--no-network'],
                     ['--message-id', 'x@y', '--oelint-config', '/nonexistent/.oelint.cfg']):
            with self.subTest(argv), self.assertRaises(SystemExit) as e:
                self.run_main(*argv)
            self.assertEqual(e.exception.code, 2)


if __name__ == '__main__':
    unittest.main()
