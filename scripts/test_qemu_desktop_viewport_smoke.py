import unittest

from qemu_desktop_viewport_smoke import BAR, BG, SCALE, check_scale, validate_capture


def fixture(left=20, edge=BG):
    lw, lh = 640, 480
    w, h = 960, 720
    x = [(i*w+lw-1)//lw for i in range(lw+1)]
    y = [(i*h+lh-1)//lh for i in range(lh+1)]
    rows = []
    for sy in range(lh):
        row = bytearray((BAR if sy >= lh-20 else BG)*lw)
        if 20 <= sy < 420:
            row[left*3:(left+600)*3] = bytes(600*3)
            if sy == 20:
                row[left*3:(left+1)*3] = bytes((0xaa,0xaa,0xaa))
        if sy == lh-21:
            row[:3] = edge
        expanded = b"".join(row[i*3:i*3+3]*(x[i+1]-x[i]) for i in range(lw))
        rows.append(expanded*(y[sy+1]-y[sy]))
    return (w,h,b"".join(rows)), (w,h), (lw,lh), (left,20)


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

    def test_a_terminal_may_reach_an_edge_but_not_hide_a_wrong_background(self):
        validate_capture(*fixture(40))
        for left in (20, 40):
            with self.assertRaisesRegex(ValueError, "background"):
                validate_capture(*fixture(left, bytes(3)))

    def test_a_scale_line_must_fill_the_screen_with_the_canvas_asked_for(self):
        good = b"WOLFOS_DESKTOP_SCALE percent=200 logical=1920x1080 physical=0,0:3840x2160 terminal=659,290\r\n"
        row, = SCALE.findall(good)
        self.assertEqual(check_scale(row, 200, (3840, 2160)), ((1920, 1080), (659, 290)))
        for percent, screen in ((100, (3840, 2160)), (200, (1920, 1080))):
            with self.assertRaisesRegex(ValueError, "wrong canvas"):
                check_scale(row, percent, screen)
        row, = SCALE.findall(good.replace(b"0,0:3840", b"1,0:3838"))
        with self.assertRaisesRegex(ValueError, "does not fill"):
            check_scale(row, 200, (3840, 2160))


if __name__ == "__main__":
    unittest.main()
