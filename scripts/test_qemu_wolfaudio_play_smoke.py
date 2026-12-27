"""The host PCM checks of the desktop audio smoke reject wrong recordings."""
import struct
import unittest

from qemu_wolfaudio_play_smoke import (
    PAIR, QUIET, RECORDED, SOLO, check_pair, check_recorded, check_solo, mono, scaled, sounds, tone, trimmed)
from wolfaudio_iommu_smoke import sample


def stereo(values):
    return b"".join(struct.pack("<hh", v, v) for v in values)


def pair(start=9000, changed=20000):
    one, _ = trimmed(tone(*PAIR[0]))
    two = tone(*PAIR[1])
    out = one + [0] * (start + len(two) - len(one))
    for i, v in enumerate(two):
        out[start + i] += v if i < changed else scaled(v, QUIET)
    return out


class PlaySmokeTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.solo = trimmed(tone(*SOLO))[0]
        cls.pair = pair()

    def test_sounds_are_split_at_silence_only(self):
        raw = stereo([0] * 100 + self.solo + [0] * 960 + [5] * 10 + [0] * 959 + [6] * 3)
        found = sounds(raw)
        self.assertEqual([len(s) for s in found], [len(self.solo), 10 + 959 + 3])
        check_solo(mono(found[0]))
        with self.assertRaises(ValueError):
            sounds(raw + b"\0")
        with self.assertRaises(ValueError):
            mono([(1, 1), (1, 2)])

    def test_solo_must_be_exact(self):
        for bad in (self.solo[:-1], self.solo[:500] + self.solo[501:], self.solo[:500] + [0] + self.solo[500:],
                    self.solo[:500] + [self.solo[500] + 1] + self.solo[501:]):
            with self.assertRaises(ValueError):
                check_solo(bad)

    def test_pair_reports_overlap_and_one_volume_change(self):
        both, changed = check_pair(self.pair)
        self.assertEqual(both, len(trimmed(tone(*PAIR[0]))[0]) - 9000)
        self.assertTrue(20000 <= changed < 20100)

    def test_pair_rejects_gaps_wrong_gain_and_missing_mixing(self):
        one = trimmed(tone(*PAIR[0]))[0]
        two = tone(*PAIR[1])
        for bad in (
                one,                                          # the second program is missing
                one + [0] * 100 + two,                        # one after the other
                self.pair[:50000] + self.pair[50001:],        # a lost frame
                self.pair[:50000] + [0] * 64 + self.pair[50000:],  # a gap
                pair(changed=len(two)),                       # the volume never changed
                self.pair + [0, 7]):                          # something after the end
            with self.assertRaises(ValueError):
                check_pair(bad)

    def test_recording_is_the_fixture_from_any_phase(self):
        for phase in (0, 17, 63):
            check_recorded([sample(phase + i) for i in range(RECORDED)])
        good = [sample(i) for i in range(RECORDED)]
        for bad in (good[:680], good + good[:1], good[:300] + good[301:] + [sample(RECORDED)],
                    [(b, a) for a, b in good]):
            with self.assertRaises(ValueError):
                check_recorded(bad)


if __name__ == "__main__":
    unittest.main()
