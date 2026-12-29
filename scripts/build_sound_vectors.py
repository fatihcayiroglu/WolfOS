#!/usr/bin/env python3
"""Makes the sound files in model/src/testdata that the readers of ADR-0530
are tested with. Needs `soundfile` (libsndfile with libFLAC and LAME), which
nothing else here does: the files are kept, and this says where they are from.

    build_sound_vectors.py model/src/testdata
"""
import sys
from pathlib import Path

import numpy
import soundfile


def tune(n, right):
    """Two voices in whole numbers, as `tune` in the tests has them."""
    saw = lambda period: (n % period) * 16000 // period - 8000
    return saw(147) - saw(331) if right else saw(147) + saw(220)


def main():
    out = Path(sys.argv[1])
    n = numpy.arange(9000, dtype=numpy.int64)
    both = numpy.stack([tune(n, False), tune(n, True)], axis=1)
    soundfile.write(out / "tune-16.flac", both.astype(numpy.int16), 44100, "PCM_16")
    n = numpy.arange(5000, dtype=numpy.int64)
    fine = tune(n, False) * 256 + n % 251
    soundfile.write(out / "tune-24.flac", (fine << 8).astype(numpy.int32), 96000, "PCM_24")
    # What the tests of MP3 compare with is what another reader made of it.
    for name, rate, channels, mode, level in (("tune-stereo", 44100, 2, "CONSTANT", 0.5), ("tune-low", 22050, 1, "CONSTANT", 0.9), ("tune-varied", 48000, 2, "VARIABLE", 0.4)):
        n = numpy.arange(rate * 6 // 10)
        wave = lambda hz, turn=0.0: numpy.sin(2 * numpy.pi * hz * n / rate + turn)
        left = 0.3 * wave(440) + 0.2 * wave(1870) + 0.1 * wave(5200)
        right = 0.3 * wave(440, 1.0) + 0.2 * wave(2500)
        # Strokes, for the short blocks.
        stroke = numpy.zeros(len(n))
        for at in range(rate // 7, len(n), rate // 5):
            tail = numpy.arange(len(n) - at)
            stroke[at:] += 0.5 * numpy.exp(-tail / (rate * 0.004)) * numpy.sin(tail * 0.9)
        data = numpy.stack([left + stroke, right + stroke], axis=1)[:, :channels]
        path = out / f"{name}.mp3"
        soundfile.write(path, data.astype(numpy.float32), rate, "MPEG_LAYER_III", compression_level=level, bitrate_mode=mode)
        read, _ = soundfile.read(path, dtype="float32", always_2d=True)
        (out / f"{name}.pcm").write_bytes((read * 32767).round().clip(-32768, 32767).astype("<i2").tobytes())


if __name__ == "__main__":
    main()
