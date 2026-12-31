"""Local qualification with generated signals. Only probe opens hardware."""
import argparse
import json
import platform
import shutil
import statistics
import subprocess
import sys
import time
import wave
from contextlib import ExitStack
from pathlib import Path

from beacon import plan, tracks
from cuesprocket_scenes import BinaryPlayer, InteractiveScene, STRIDE


def generate(folder):
    folder.mkdir(exist_ok=False)
    # Each flash is one row. A short click starts on the same boundary.
    stamps = list(range(1000, 9001, 1000))
    light = bytearray(STRIDE * 150)
    sound = bytearray([128]) * 480000
    for ms in stamps:
        offset = ms * 15 // 1000 * STRIDE
        light[offset:offset+3] = bytes([64, 64, 64])
        light[offset+STRIDE-1] = 32
        sound[ms*48:ms*48+96] = bytes([144, 112]) * 48
    (folder / 'pulses.rgb').write_bytes(light)
    with wave.open(str(folder / 'clicks.wav'), 'wb') as f:
        f.setparams((1, 1, 48000, 0, 'NONE', 'not compressed'))
        f.writeframes(sound)
    return {'expected_ms': stamps, 'seconds': 10, 'fps': 15}


def calibration(data):
    rows = data['observed_ms']
    if not 3 <= len(rows) <= 10000 or not {'strip', 'audio'} <= set(rows[0]):
        raise ValueError('supply at least three paired strip and audio observations')
    for i, row in enumerate(rows):
        if row.keys() != rows[0].keys() or any(
            type(t) not in (float, int) or not 0 <= t < 86400000
            or (i and t <= rows[i-1][k]) for k, t in row.items()
        ):
            raise ValueError('expected matching increasing timestamps in milliseconds')
    result = {}
    for key in sorted(rows[0]):
        delta = [row[key] - row['strip'] for row in rows]
        center = statistics.median(delta)
        result[key] = {'lag_ms': center, 'mad_ms': statistics.median(abs(d-center) for d in delta)}
    return result


def probe(paths):
    import serial
    if Path(paths[0]).samefile(paths[1]):
        raise ValueError('two distinct serial devices required')
    with ExitStack() as stack:
        ports = [stack.enter_context(serial.Serial(p, 115200, timeout=.08,
                 write_timeout=.08, exclusive=True)) for p in paths]
        time.sleep(2.5)
        player = BinaryPlayer(InteractiveScene('probe', plan, tracks), *ports)
        begin = time.monotonic_ns()
        player.stop()
        return {'blackout_confirmed': True, 'elapsed_ms': (time.monotonic_ns()-begin)/1e6}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='cmd', required=True)
    commands.add_parser('doctor')
    commands.add_parser('signals').add_argument('folder', type=Path)
    commands.add_parser('calibrate', help='JSON observed_ms rows with strip, audio and optional power timestamps').add_argument('file', type=Path)
    commands.add_parser('probe', help='send blackout only to two idle devices').add_argument('--live', nargs=2, required=True, metavar=('STRIP','POWER'))
    for name in ('soak', 'benchmark'):
        cmd = commands.add_parser(name)
        cmd.add_argument('--seconds', type=int, default=60)
        cmd.add_argument('--stations', type=int, default=1)
    args = parser.parse_args()
    if args.cmd == 'doctor':
        result = {'platform': platform.system(), 'python': platform.python_version(),
                  'tools': {k: bool(shutil.which(k)) for k in ('c++', 'cargo', 'elixir', 'arduino-cli')}}
    elif args.cmd == 'probe':
        result = probe(args.live)
    elif args.cmd == 'signals':
        result = generate(args.folder)
    elif args.cmd == 'calibrate':
        result = calibration(json.loads(args.file.read_text()))
    else:
        flags = ['--real'] if args.cmd == 'benchmark' else []
        subprocess.run([sys.executable, str(Path(__file__).with_name('endurance.py')),
                        '--seconds', str(args.seconds), '--stations', str(args.stations), *flags], check=True)
        return
    print(json.dumps(result, sort_keys=True))


if __name__ == '__main__':
    main()
