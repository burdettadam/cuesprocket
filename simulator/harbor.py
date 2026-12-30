"""Harbor Lights. Each firework's timestamp is a 15 Hz scene row."""

from base64 import b64encode
from hashlib import sha256
from math import exp, sin
from cuesprocket_scenes import InteractiveScene, Track, packet

# Row, horizontal launch position in percent, color, impact strength.
BURSTS = [
    (0, 48, "61f6ee", 76),
    (19, 23, "ffb454", 60),
    (31, 76, "ff875f", 60),
    (48, 55, "a29aff", 92),
    (63, 30, "6bdaff", 62),
    (72, 67, "62ffd4", 59),
    (89, 49, "ffc55b", 100),
    (110, 18, "f292ff", 68),
    (120, 40, "aa8cff", 54),
    (130, 64, "73eaff", 62),
    (140, 83, "4fffc4", 72),
    (158, 50, "ff9359", 97),
    (177, 27, "73f9ff", 72),
    (189, 72, "ff86c2", 72),
    (202, 40, "ffa566", 78),
    (212, 60, "66eaff", 78),
    (222, 50, "ffe098", 100),
]
FPS = 15
COUNT = 16 * FPS


def frame(i):
    fade = min(1, (COUNT - 1 - i) / 12)
    pixels = [[3, 12 + 8 * sin(j / 9 - i / 4), 29] for j in range(152)]
    power = 0
    for start, position, color, strength in BURSTS:
        age = i - start
        if not 0 <= age < 25:
            continue
        rgb = bytes.fromhex(color)
        energy = strength / 100
        power = max(power, energy * exp(-age / 5))
        for j, pixel in enumerate(pixels):
            distance = abs(j - 1.52 * position)
            distance = min(distance, 152 - distance)
            ring = exp(-(((distance - age * 5) / 7) ** 2) - age / 15)
            glow = exp(-distance / 34 - age / 5)
            for k in range(3):
                pixel[k] += energy * rgb[k] * (1.6 * ring + glow)
    return bytes(min(255, round(x * fade)) for p in pixels for x in p) + bytes(
        [round(245 * fade * power)]
    )


def harbor():
    data = b"".join(frame(i) for i in range(COUNT))
    track = Track(data, 16000, sha256(data).hexdigest())
    node = dict(track="lights", open_ms=0, on={}, next=None)
    scene = InteractiveScene(
        "harbor", dict(v=1, start="pier", nodes={"pier": node}), {"lights": track}
    )
    frames = []
    for i in range(COUNT + 1):
        receipt, row = scene.step((i * 10**9 + FPS - 1) // FPS)
        assert (receipt["node"] is None) == (i == COUNT)
        frames.append(
            [
                b64encode(packet(row, tx, seq=i, cancel=i == COUNT)).decode()
                for tx in (False, True)
            ]
        )
    return dict(fps=FPS, bursts=BURSTS, frames=frames)
