import unittest

from qemu_desktop_usb_sound_smoke import CODEC, GAP, HZ, check_whole, pieces, said
from qemu_wolfaudio_play_smoke import tone, trimmed
from usbredir_audio_device import mic

TONE, _ = trimmed(tone(HZ, 5000))
ORDER = ["built-in", "speaker", "built-in"]
A, B, C = 60000, 130000, 130000 + 4000


def heard(first=TONE[:A], speaker=TONE[A:B], last=TONE[C:]):
    return {"built-in": [0] * 7 + first + [0] * 90 + last + [0] * 5, "speaker": [0] * 48 + speaker}


class Sound(unittest.TestCase):
    def check(self, whole):
        return check_whole(TONE, pieces(TONE, whole, ORDER), ORDER)

    def test_a_tone_that_moved_twice_is_put_together(self):
        self.assertEqual(self.check(heard()), [0, C - B])
        # QEMU's codec lost its buffer once.
        self.assertEqual(self.check(heard(first=TONE[:40000] + TONE[40000 + CODEC:A])), [0, C - B])

    def test_what_is_missing_wrong_or_heard_twice_is_found(self):
        for change in (
            {"first": TONE[:40000] + TONE[40000 + CODEC // 2:A]},
            {"first": TONE[:20000] + TONE[20000 + CODEC:40000] + TONE[40000 + CODEC:A]},
            {"first": TONE[1000:A]},
            {"speaker": TONE[A + 1:B]},
            {"speaker": TONE[A:A + 30000] + [TONE[A + 30000] + 1] + TONE[A + 30001:B]},
            {"speaker": TONE[A:A + 30000] + TONE[A + 30000 + CODEC:B]},
            {"speaker": []},
            {"last": TONE[B + GAP + 1:]},
            {"last": TONE[C:-1]},
            {"last": TONE[B - 500:B] + TONE[C:]},
        ):
            with self.assertRaises(ValueError, msg=str({k: len(v) for k, v in change.items()})):
                self.check(heard(**change))

    def test_the_microphone_is_known_by_its_samples(self):
        frames = [(mic(70000 + i),) * 2 for i in range(1000)]
        self.assertEqual(said(frames), 70000 % 65535)
        frames[500] = frames[501]
        with self.assertRaises(ValueError):
            said(frames)


if __name__ == "__main__":
    unittest.main()
