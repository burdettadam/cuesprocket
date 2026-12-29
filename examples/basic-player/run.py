"""Run a synthetic scene. Use --live STRIP POWER only with initialized wire v2 boards."""
import argparse
from hashlib import sha256
from time import sleep
from contextlib import ExitStack
from cuesprocket_scenes import BinaryPlayer, InteractiveScene, Track, acknowledgement, play


class Silent:
    def start(self): pass
    def check(self): pass
    def stop(self): pass


class Preview:
    timeout = write_timeout = .08

    def reset_input_buffer(self):
        self.reply = b''

    def write(self, frame):
        self.reply = acknowledgement(frame)
        return len(frame)

    def read(self, size):
        data, self.reply = self.reply[:size], self.reply[size:]
        return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--live', nargs=2, metavar=('STRIP', 'POWER'))
    args = parser.parse_args()
    # Low intensity, with wireless power deliberately disabled.
    data = b''.join(bytes([0, i, i])*152 + bytes(1) for i in range(15))
    track = Track(data, 1000, sha256(data).hexdigest())
    node = dict(track='fade', open_ms=0, on={}, next=None)
    scene = InteractiveScene('preview', dict(v=1, start='a', nodes={'a': node}), {'fade': track})
    with ExitStack() as stack:
        if args.live:
            from serial import Serial
            if args.live[0] == args.live[1]:
                parser.error('choose distinct ports')
            ports = [stack.enter_context(Serial(path, 115200, timeout=.08, write_timeout=.08))
                     for path in args.live]
            sleep(2.5)
        else:
            ports = Preview(), Preview()
        player = BinaryPlayer(scene, *ports)
        receipt = play(player, Silent())
        assert receipt['node'] is None
        print(player.health())


if __name__ == '__main__':
    main()
