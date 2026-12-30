"""What the sound smoke of WolfBridge accepts."""
import struct
import unittest

from qemu_wolfaudio_play_smoke import scaled, trimmed
from windows_sound_smoke import beep, check, check_recorded, tone, towards_zero, twice
from wolfaudio_iommu_smoke import sample


def heard():
    both = lambda values: [(v, v) for v in trimmed(values)[0]]
    right = [scaled(v, 0x8000 / 0xffff * 100) for v in tone(700, 24000)]
    quieter = [[towards_zero(v * part, 0xffff) for v in tone(500, 9600)] for part in (32845, 3285)]
    half = [towards_zero(v * 0x8000, 0xffff) for v in tone(600, 28800)]
    return [both(twice(tone(440, 4800, 24000) * 3 + tone(550, 2400, 24000))), list(zip(tone(300, 24000), right))[1:],
            both(tone(500, 9600)), both(beep(1000, 4800)), both(tone(400, 96000))[:20000],
            list(zip(quieter[0], quieter[1])), both(twice(tone(500, 9600))), both(tone(440, 115200)), both(half), *(both(tone(hertz, 12000)) for hertz in (660, 770, 880))]


class SoundSmoke(unittest.TestCase):
    def test_what_should_be_heard(self):
        check(heard())

    def test_one_wrong_sample(self):
        for sound in range(12):
            wrong = heard()
            left, right = wrong[sound][5000 % len(wrong[sound])]
            wrong[sound][5000 % len(wrong[sound])] = (left + 1, right + 1)
            with self.assertRaises(ValueError):
                check(wrong)

    def test_a_sound_missing_or_not_cut_off(self):
        with self.assertRaises(ValueError):
            check(heard()[:11])
        whole = heard()
        whole[4] = [(v, v) for v in trimmed(tone(400, 96000))[0]]
        with self.assertRaises(ValueError):
            check(whole)

    def test_the_recording(self):
        frames = [struct.pack("<hh", *sample(n + 7)) for n in range(4000)]
        check_recorded(b"".join(frames))
        for wrong in (frames[1:], [*frames[:9], *frames[10:], frames[0]], [bytes(4)] * 4000):
            with self.assertRaises(ValueError):
                check_recorded(b"".join(wrong))


if __name__ == "__main__":
    unittest.main()
