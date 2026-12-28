import struct
import unittest

from qemu_desktop_speech_smoke import BUSY_PERMILLE, FRAME, SPEECH, find, heard_first, held, said, trimmed


def pcm(values):
    return b"".join(struct.pack("<hh", v, v) for v in values)


WORDS = pcm([(at * 7919) % 1000 + 1 if at % 900 < 800 else 0 for at in range(5000)])


class Speech(unittest.TestCase):
    def test_words_are_found_only_whole(self):
        self.assertEqual(find(pcm([0] * 9) + WORDS + pcm([0]), WORDS), 9 * FRAME)
        self.assertEqual(find(pcm([0] * 9) + WORDS[:8000] + WORDS[8004:], WORDS), -1)
        self.assertEqual(find(b"\0\0" + WORDS + b"\0\0", WORDS), -1, "sides are not swapped")
        self.assertEqual(trimmed(pcm([0, 0, 5, 0, 6, 0])), pcm([5, 0, 6]))
        with self.assertRaisesRegex(ValueError, "nothing to hear"):
            trimmed(pcm([0, 0]))

    def test_a_pause_is_found_and_nothing_may_be_lost_around_it(self):
        for at in (700, 850, 3000):
            both = pcm([0] * 5) + WORDS[:at * FRAME] + pcm([0] * 700) + WORDS[at * FRAME:]
            frames, gap = held(both, WORDS)
            self.assertGreaterEqual(frames, at)
            self.assertEqual(gap, 700)
        with self.assertRaisesRegex(ValueError, "go on where"):
            held(WORDS[:4000] + pcm([0] * 700) + WORDS[4004:], WORDS)
        with self.assertRaisesRegex(ValueError, "not held"):
            held(WORDS, WORDS)
        with self.assertRaisesRegex(ValueError, "did not begin"):
            held(pcm([0] * 9), WORDS)

    def test_hushed_means_nothing_more(self):
        self.assertEqual(heard_first(pcm([0] * 3) + WORDS[:3000 * FRAME] + pcm([0] * 900), WORDS), 3000)
        with self.assertRaisesRegex(ValueError, "something else"):
            heard_first(WORDS[:3000 * FRAME] + pcm([0] * 900 + [1]), WORDS)

    def test_the_log_line(self):
        def line(**changed):
            all = {"ms": 1500, "wait": 10, "took": 1460, "busy": 40, "cut": 0} | changed
            return SPEECH.match("WOLFOS_DESKTOP_SPEECH ms={ms} wait_ms={wait} took_ms={took} busy_permille={busy} cut={cut}\r\n".format(**all))
        self.assertEqual(said(line())["ms"], 1500)
        self.assertEqual(said(line(took=900, cut=1))["cut"], 1)
        with self.assertRaisesRegex(ValueError, "processor"):
            said(line(busy=BUSY_PERMILLE + 1))


if __name__ == "__main__":
    unittest.main()
