"""Exercise restart signaling in fresh processes with compiled virtual devices."""
import subprocess
import sys
import tempfile
from pathlib import Path
from contextlib import ExitStack
from unittest.mock import patch

from beacon import plan, tracks
from receiver import VirtualPort, build, load
from cuesprocket_scenes import BinaryPlayer, InteractiveScene, RestartRequired


def worker(folder, silent):
    now = 0
    with ExitStack() as stack:
        ports = []
        for width in (456, 1):
            port = VirtualPort(load(folder, width), width, lambda: now / 1000)
            stack.callback(port.close)
            ports.append(port)
        scene = InteractiveScene('test', plan, tracks)
        player = BinaryPlayer(scene, *ports, failure_policy='restart')
        player._send(scene.layout.blackout, True)
        if silent:
            stack.enter_context(patch.object(ports[1], 'read', return_value=b''))
        try:
            for now in range(0, 701, 10):
                player.pump(now * 1000000, bytes([120])*457 if now % 70 == 0 else None)
        except RestartRequired:
            if not silent or not player.closed or player.health()['fault'] != 'power':
                raise
            return 75
        assert not silent and all(any(p.output()) for p in ports)
        player.stop()
        assert all(not any(p.output()) for p in ports)
        return 0


if __name__ == '__main__':
    if len(sys.argv) == 3:
        sys.exit(worker(sys.argv[1], sys.argv[2] == 'silent'))
    with tempfile.TemporaryDirectory() as folder:
        for width in (456, 1):
            build(folder, width)
        for mode, expected in [('silent', 75), ('fresh', 0)]:
            result = subprocess.run([sys.executable, str(Path(__file__)), folder, mode], timeout=10)
            if result.returncode != expected:
                sys.exit('unexpected supervisor status: ' + mode)
        print('Restart requested once. Fresh pair confirmed playback and blackout.')
