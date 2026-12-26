import unittest

from qemu_desktop_viewport_smoke import BAR, BG, validate_capture


def fixture():
    lw, lh = 640, 480
    w, h = 960, 720
    x = [(i*w+lw-1)//lw for i in range(lw+1)]
    y = [(i*h+lh-1)//lh for i in range(lh+1)]
    rows = []
    for sy in range(lh):
        row = bytearray((BAR if sy >= lh-20 else BG)*lw)
        if 20 <= sy < 420:
            row[20*3:620*3] = bytes(600*3)
            if sy == 20:
                row[20*3:21*3] = bytes((0xaa,0xaa,0xaa))
        expanded = b"".join(row[i*3:i*3+3]*(x[i+1]-x[i]) for i in range(lw))
        rows.append(expanded*(y[sy+1]-y[sy]))
    return (w,h,b"".join(rows)), (w,h), (lw,lh), (20,20)


class DesktopViewportTests(unittest.TestCase):
    def test_fractional_full_capture_and_a_corrupt_pixel(self):
        shot, physical, logical, terminal = fixture()
        validate_capture(shot, physical, logical, terminal)
        data = bytearray(shot[2])
        data[3] ^= 1
        with self.assertRaisesRegex(ValueError, "physical row"):
            validate_capture((shot[0],shot[1],bytes(data)),physical,logical,terminal)

    def test_uniform_picture_is_not_a_desktop(self):
        shot, physical, logical, terminal = fixture()
        with self.assertRaisesRegex(ValueError, "taskbar"):
            validate_capture((shot[0],shot[1], BG*(shot[0]*shot[1])),physical,logical,terminal)
        with self.assertRaisesRegex(ValueError, "requested mode"):
            validate_capture(shot,(640,480),logical,terminal)


if __name__ == "__main__":
    unittest.main()
