import tempfile
import unittest
from pathlib import Path
import struct
import wave

from qemu_wolfaudio_smoke import sample, validate_pcm, validate_pcm_raw, validate_trace, validate_duplicate

SUCCESS = """WOLFOS_AUDIO_PCI vendor=0x8086 device=0x293e bar=0xfebf0000 bus_master=0
WOLFOS_AUDIO_CONTROLLER version=1.0 inputs=4 outputs=4 codecs=0x0001 dma=0
WOLFOS_AUDIO_CODEC address=0 vendor=0x1af40011 revision=0x00100101 groups=1 widgets=2
WOLFOS_AUDIO_ROUTE codec=0 direction=playback group=1 converter=2 pin=3 rate=48000 bits=16 channels=2 started=0
WOLFOS_AUDIO_PLAYBACK_OK rate=48000 bits=16 channels=2 ring_bytes=8192 positions=181 mixed_streams=2 gains_q8=192,96 master_q8=224 frames_returned=3 bus_master=0 isolated=1
WOLFOS_AUDIO_OK present=1 codecs=1 bus_master=0 dma=0
WOLFOS_PMM_AUDIT_OK total_frames=100
WOLFOS_BOOT_OK
"""


class AudioProofTests(unittest.TestCase):
    def test_exact_trace_and_refusals(self):
        validate_trace(SUCCESS, 33, "playback")
        for bad in (SUCCESS.replace("started=0", "started=1"),
                    SUCCESS.replace("frames_returned=3", "frames_returned=2"),
                    SUCCESS.replace("bus_master=0", "bus_master=1"),
                    SUCCESS.replace("positions=181", "positions=1"),
                    SUCCESS.replace("master_q8=224", "master_q8=256"),
                    SUCCESS.replace("0x293e", "0x2668"),
                    SUCCESS.replace("WOLFOS_BOOT_OK", ""),
                    SUCCESS.replace("WOLFOS_AUDIO_PLAYBACK_OK", "WOLFOS_AUDIO_WRONG"),
                    SUCCESS + "WOLFOS_AUDIO_OK present=1 codecs=1 bus_master=0 dma=0\n"):
            with self.assertRaises(ValueError):
                validate_trace(bad, 33, "playback")
        with self.assertRaises(ValueError):
            validate_trace(SUCCESS, 0, "playback")

    def test_absence_and_duplicate(self):
        validate_trace("WOLFOS_AUDIO_OK present=0 codecs=0 bus_master=0 dma=0\nWOLFOS_PMM_AUDIT_OK x\nWOLFOS_BOOT_OK\n", 33, "absent")
        rejected = "WOLFOS_AUDIO_ERROR reason=ambiguous_controller\nWOLFOS_AUDIO_TEST_FAILED\n"
        validate_duplicate(rejected)
        for bad in (rejected + "WOLFOS_BOOT_OK\n", rejected.replace("ambiguous_controller", "timeout"), ""):
            with self.assertRaises(ValueError):
                validate_duplicate(bad)

    def test_raw_mixed_pcm_alignment_and_corruption(self):
        exact = b"".join(struct.pack("<hh", *sample(i)) for i in range(4096))
        self.assertEqual(validate_pcm_raw(exact), 4096)
        for bad in (exact[:-1], exact[:4096], b"\0" * len(exact),
                    exact[:4096] + b"\x99" + exact[4097:], b"\0" * (1024 * 1024 + 4)):
            with self.assertRaises(ValueError):
                validate_pcm_raw(bad)

    def test_wav_exact_pattern_and_damage(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "capture.wav"
            def write(frames, rate=48000):
                with wave.open(str(path), "wb") as w:
                    w.setparams((2, 2, rate, 0, "NONE", ""))
                    w.writeframes(b"".join(struct.pack("<hh", *pair) for pair in frames))
            exact = [sample(i) for i in range(8192)]
            write([(0,0)] * 10 + exact + [(0,0)] * 10)
            self.assertEqual(validate_pcm(path), len(exact))
            for bad in ([(0,0)] * 8192, exact[:1000],
                        [(r,l) for l,r in exact], exact[:5000] + [(1,2)] + exact[5001:],
                        exact[:5000] + [(0,0)] * 500 + exact[5500:]):
                write(bad)
                with self.assertRaises(ValueError):
                    validate_pcm(path)
            write(exact, 44100)
            with self.assertRaises(ValueError):
                validate_pcm(path)


if __name__ == "__main__":
    unittest.main()
