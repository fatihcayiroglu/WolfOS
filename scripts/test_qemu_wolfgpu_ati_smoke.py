import unittest

from qemu_wolfgpu_ati_smoke import GPU, MODELS, OFFERED, ati, differ


def picture(width, height, wrong=()):
    return width, height, b"".join(b"\1\2\3" if (x, y) in wrong else b"\0\0\0" for y in range(height) for x in range(width))


class Ati(unittest.TestCase):
    def test_every_differing_pixel_below_the_status_bar_counts(self):
        plain = picture(9, 7)
        self.assertIsNone(differ(plain, picture(9, 7), 0))
        self.assertEqual(differ(plain, picture(9, 7, {(8, 2), (3, 5)}), 0), ((8, 2), 2))
        # The first row looked at is `skip`.
        self.assertEqual(differ(plain, picture(9, 7, {(8, 2), (0, 3)}), 3), ((0, 3), 1))
        self.assertIsNone(differ(plain, picture(9, 7, {(8, 2)}), 3))
        with self.assertRaisesRegex(ValueError, "captures of"):
            differ(plain, picture(7, 9), 0)

    def test_a_card_that_may_reach_memory_does_not_count_as_found(self):
        line = "WOLFOS_GPU screen=1 family=rv100 memory=67108864 engine=2d beside=1 bus_master=0 dma=0\n"
        self.assertEqual(GPU.search(line).groups(), ("1", "rv100", "67108864", "2d", "1"))
        self.assertIsNone(GPU.search(line.replace("bus_master=0", "bus_master=1")))
        self.assertIsNone(GPU.search(line.replace("dma=0", "dma=1")))

    def test_each_family_is_a_model_of_the_card(self):
        self.assertEqual(set(MODELS), set(OFFERED))
        self.assertIn("model=rage128p,vgamem_mb=64", ati("rage128"))


if __name__ == "__main__":
    unittest.main()
