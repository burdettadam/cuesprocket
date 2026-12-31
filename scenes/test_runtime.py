import json
import tempfile
import unittest
from hashlib import sha256
from pathlib import Path
from unittest.mock import patch

import cuesprocket_scenes as scenes


class Runtime(unittest.TestCase):
    def test_mapping(self):
        with tempfile.TemporaryDirectory() as temp:
            a, b = Path(temp) / 'a.json', Path(temp) / 'b.json'
            data = bytes(scenes.DEFAULT_FORMAT.stride)
            a.with_name('one.rgb').write_bytes(data)
            item = dict(slot=1, id='one', duration_ms=1, sha256=sha256(data).hexdigest())
            for path in (a, b):
                path.write_text(json.dumps([item]))
            tracks = scenes.load_playlists([a, b])
            self.assertEqual(list(tracks), [1])
            tracks[1][0].close()
            for change in (dict(id='../one'), dict(sha256='bad'), dict(slot=True)):
                b.write_text(json.dumps([dict(item, **change)]))
                with self.assertRaises(ValueError):
                    scenes.load_playlists([a, b])

    def test_serial_faults(self):
        with patch('os.write', side_effect=[1, BlockingIOError(), 2]), patch.object(scenes, 'select'):
            scenes.write_serial(1, b'abc')
        with self.assertRaises(TimeoutError):
            scenes.write_serial(1, b'x', 0)
        with patch('os.write', return_value=0), self.assertRaises(OSError):
            scenes.write_serial(1, b'x')

    def test_calibration(self):
        self.assertEqual(scenes.calibration_offset([(0, 25), (100, 126), (200, 999)]), 26)

    def test_receiver_timeout(self):
        link = scenes.FrameLink(False)
        link.barrier(0)
        for t in (1, 2, 3):
            link.service_track(t, None, 0, -1, None, None, link.expire)
        self.assertTrue(link.abandoned)
