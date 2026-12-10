import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest

HERE = Path(__file__).parent


class GuiSnapshotTest(unittest.TestCase):
    def test_installed_gui_graph_loads_broker_using_pi_peer(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            package = root / 'dependency'
            package.mkdir()
            (package / 'package.json').write_text('{"name":"stand-gui-fixture","version":"1.0.0","type":"module","exports":"./index.js"}')
            (package / 'index.js').write_text('export const value = 42;')
            archive = root / 'dependency.tgz'
            with tarfile.open(archive, 'w:gz') as tar:
                tar.add(package, arcname='package')
            source = root / 'source'
            gui = source / 'gui-dependencies'
            gui.mkdir(parents=True)
            (source / 'package.json').write_text('{"name":"fixture","type":"module"}')
            manifest = {'name': 'gui-fixture', 'version': '1.0.0', 'dependencies': {'stand-gui-fixture': f'file:{archive}'}}
            (gui / 'package.json').write_text(json.dumps(manifest))
            subprocess.run(['npm', 'install', '--package-lock-only', '--ignore-scripts', '--no-audit', '--no-fund'], cwd=gui, check=True)
            scripts = source / 'scripts'
            scripts.mkdir()
            (scripts / 'serve-herdr-rpc-preview.ts').write_text(
                "import {value} from 'stand-gui-fixture'; import {peer} from '@earendil-works/pi-tui'; "
                "if (value !== 42 || peer !== 7) throw new Error('bad dependencies');")
            pi = root / 'pi'
            peer = pi / 'node_modules/@earendil-works/pi-tui'
            peer.mkdir(parents=True)
            (peer / 'package.json').write_text('{"name":"@earendil-works/pi-tui","type":"module","exports":"./index.js"}')
            (peer / 'index.js').write_text('export const peer = 7;')
            cli = pi / 'cli.js'
            cli.write_text('')
            output = root / 'snapshot'
            subprocess.run([sys.executable, str(HERE / 'snapshot.py'), '_install', 'ext', 'revision', str(output), str(source)], check=True)
            subprocess.run(['node', str(HERE / 'check-stereo-broker.mjs'), str(output), str(cli)], check=True)
            self.assertTrue((output / 'node_modules/stand-gui-fixture/index.js').is_file())
            self.assertFalse((output / 'gui-dependencies/node_modules').exists())


if __name__ == '__main__':
    unittest.main()
