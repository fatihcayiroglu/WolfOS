import unittest

from qemu_desktop_viewport_smoke import (
    BAR, BAR_EDGE, BG, FRAME, GREY, PERCENT, SCALE, canvas_of, check_scale, letters_on, validate_capture)


def fixture(percent=150, screen=(960, 720), smooth=True, terminal=(20, 50), change=None, large=False, signs=True):
    """A desktop as the guest should show it, `change` = (x, y, colour) apart."""
    width, height = screen
    lw, lh = canvas_of(screen, percent)
    def at(unit): return -(-unit * percent // 100)
    rows = [bytearray(BG * width) for _ in range(height)]

    def fill(x0, y0, x1, y1, colour):
        for row in rows[at(y0):at(y1)]:
            row[at(x0) * 3:at(x1) * 3] = colour * (at(x1) - at(x0))

    fill(0, lh - 20, lw, lh, BAR)
    for row in rows[at(lh - 20):max(at(lh - 19), at(lh - 20) + 1)]:
        row[:] = BAR_EDGE * width
    fill(0, 0, lw, 32, BAR)
    for row in rows[min(at(31), at(32) - 1):at(32)]:
        row[:] = BAR_EDGE * width
    # Text on the status bar.
    fill(10, 8, 20, 14, GREY)
    # The signs at its end.
    if signs:
        fill(lw - 40, 10, lw - 12, 18, GREY)
    tx, ty = terminal
    gw, gh = (900, 600) if large else (600, 400)
    fill(tx - 1, ty - 16, tx + gw + 1, ty + gh + 5, FRAME)
    fill(tx, ty, tx + gw, ty + gh, bytes(3))
    # A stroke; a smooth one has a lighter edge.
    fill(tx + 2, ty + 1, tx + 4, ty + 8, GREY)
    if smooth:
        rows[at(ty + 1)][at(tx + 4) * 3:at(tx + 4) * 3 + 3] = bytes((0x55,) * 3)
    if change:
        x, y, colour = change
        rows[y][x * 3:x * 3 + 3] = colour
    return (width, height, b"".join(rows)), screen, percent, terminal


class DesktopViewportTests(unittest.TestCase):
    def test_the_desktop_at_any_scale(self):
        validate_capture(*fixture())
        validate_capture(*fixture(100, (640, 480), smooth=False, terminal=(20, 50)))
        validate_capture(*fixture(75, (640, 480), terminal=(33, 50)))
        validate_capture(*fixture(400, (2560, 1920)))

    def test_a_large_canvas_has_larger_text(self):
        self.assertEqual([letters_on(size) for size in ((1599, 900), (1600, 899), (1600, 900), (1280, 720))], [100, 100, 150, 100])
        for percent, screen in ((75, (1920, 1080)), (100, (1920, 1080)), (200, (3840, 2160))):
            validate_capture(*fixture(percent, screen, large=True, terminal=(33, 50)))
            with self.assertRaisesRegex(ValueError, "sides|top edge"):
                validate_capture(*fixture(percent, screen, terminal=(33, 50)))
        with self.assertRaisesRegex(ValueError, "at the screen's resolution"):
            validate_capture(*fixture(100, (1920, 1080), large=True, smooth=False))

    def test_every_part_is_checked(self):
        # At 150%: the terminal from pixel 30, 75; its frame from 29, 51 to
        # 932, 683; the taskbar from 690; the status bar to 48.
        for change, message in (
            ((0, 300, BAR), "background is incorrect in row 300"),
            ((28, 689, BAR), "background is incorrect in row 689"),
            ((959, 690, BG), "taskbar does not reach"), ((500, 719, BG), "taskbar does not reach"),
            ((400, 51, BG), "top edge"), ((29, 400, BG), "sides"), ((931, 300, BG), "sides"),
            ((932, 300, FRAME), "too wide"), ((925, 674, GREY), "not drawn"),
            ((2, 20, BG), "status bar does not reach"), ((959, 20, BG), "status bar does not reach"),
            ((950, 47, BAR), "status bar does not end"), ((0, 48, BAR), "status bar does not end"),
        ):
            with self.subTest(change), self.assertRaisesRegex(ValueError, message):
                validate_capture(*fixture(change=change))

    def test_the_status_bar_ends_with_its_signs_and_nothing_else(self):
        with self.assertRaisesRegex(ValueError, "has no signs"):
            validate_capture(*fixture(signs=False))
        with self.assertRaisesRegex(ValueError, "not empty beside its text in row 12"):
            validate_capture(*fixture(100, (1280, 800), smooth=False, change=(900, 12, GREY)))
        with self.assertRaisesRegex(ValueError, "does not reach both screen edges in row 12"):
            validate_capture(*fixture(100, (1280, 800), smooth=False, change=(1272, 12, GREY)))

    def test_an_enlarged_picture_is_not_native(self):
        with self.assertRaisesRegex(ValueError, "at the screen's resolution"):
            validate_capture(*fixture(200, (1280, 960), smooth=False))
        with self.assertRaisesRegex(ValueError, "point by point"):
            validate_capture(*fixture(100, (640, 480), smooth=True))

    def test_uniform_picture_is_not_a_desktop(self):
        shot, screen, percent, terminal = fixture()
        with self.assertRaisesRegex(ValueError, "taskbar"):
            validate_capture((*screen, BG * (screen[0] * screen[1])), screen, percent, terminal)
        with self.assertRaisesRegex(ValueError, "requested mode"):
            validate_capture(shot, (640, 480), percent, terminal)
        with self.assertRaisesRegex(ValueError, "outside"):
            validate_capture(shot, screen, percent, (60, 50))

    def test_a_scale_line_must_fill_the_screen_with_the_canvas_asked_for(self):
        good = b"WOLFOS_DESKTOP_SCALE percent=200 logical=1920x1080 shown=200 terminal=659,290\r\n"
        row, = SCALE.findall(good)
        self.assertEqual(check_scale(row, 200, (3840, 2160)), (200, (659, 290)))
        for percent, screen in ((100, (3840, 2160)), (200, (1920, 1080)), (0, (3840, 2160))):
            with self.assertRaisesRegex(ValueError, "wrong canvas"):
                check_scale(row, percent, screen)
        row, = SCALE.findall(good.replace(b"shown=200", b"shown=150"))
        with self.assertRaisesRegex(ValueError, "wrong canvas"):
            check_scale(row, 200, (3840, 2160))
        row, = SCALE.findall(b"WOLFOS_DESKTOP_SCALE percent=0 logical=1280x720 shown=300 terminal=9,90\n")
        self.assertEqual(check_scale(row, 0, (3840, 2160)), (300, (9, 90)))

    def test_every_size_leaves_a_canvas_the_desktop_can_use(self):
        for screen, percent in PERCENT.items():
            width, height = canvas_of(screen, percent)
            self.assertTrue(width >= 640 and height >= 480, screen)


if __name__ == "__main__":
    unittest.main()
