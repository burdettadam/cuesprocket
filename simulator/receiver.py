"""Serial-like endpoint backed by an independent copy of the Nano parser."""

import ctypes as c
import subprocess
from pathlib import Path
from time import monotonic, sleep


def build(directory, width):
    if width not in (1, 3, 288, 456):
        raise ValueError("unsupported test width")
    library = Path(directory) / f"rx{width}.so"
    source = Path(__file__).resolve().parents[1] / "firmware" / "virtual.cpp"
    subprocess.run(
        [
            "c++",
            "-std=c++11",
            "-O2",
            "-shared",
            "-fPIC",
            f"-DWIDTH={width}",
            source,
            "-o",
            library,
        ],
        check=True,
    )
    return load(directory, width)


def load(directory, width):
    library = Path(directory) / f"rx{width}.so"
    lib = c.CDLL(str(library.resolve()))
    ptr = c.c_void_p
    lib.create.restype = ptr
    for fn, types in (
        (lib.receive_frame, [ptr, c.c_char_p, c.c_uint, c.c_uint32]),
        (lib.tick, [ptr, c.c_uint32]),
        (lib.sample, [ptr, c.c_uint]),
        (lib.destroy, [ptr]),
    ):
        fn.argtypes = types
    lib.receive_frame.restype = lib.destroy.restype = None
    return lib


class VirtualPort:
    timeout = write_timeout = 0.08

    def __init__(self, lib, width, clock=monotonic):
        self.lib, self.width, self.clock = lib, width, clock
        self.handle = lib.create()
        self.buffer = bytearray()

    def close(self):
        if self.handle:
            self.lib.destroy(self.handle)
            self.handle = None

    def _now(self):
        if not self.handle:
            raise OSError("closed receiver")
        return int(self.clock() * 1000)

    def reset_input_buffer(self):
        self.buffer.clear()

    def write(self, data):
        now = self._now()
        self.lib.receive_frame(self.handle, bytes(data), len(data), now)
        return len(data)

    @property
    def in_waiting(self):
        now = self._now()
        sequence = self.lib.tick(self.handle, now)
        if sequence >= 0:
            self.buffer.extend(f"@2,{sequence},{self.width}\r\n".encode())
        return len(self.buffer)

    def read(self, n):
        end = monotonic() + self.timeout
        while self.in_waiting < n and monotonic() < end:
            sleep(0.001)
        result = bytes(self.buffer[:n])
        del self.buffer[:n]
        return result

    def output(self):
        self._now()
        return bytes(self.lib.sample(self.handle, i) for i in range(self.width))
