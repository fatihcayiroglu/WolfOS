import unittest

import desktop_look as look
from qemu_desktop_viewport_smoke import (
    BAR_EDGE, FRAME, GREY, INK, PERCENT, SCALE, canvas_of, check_scale, letters_on, terminal_cell, terminal_grid, validate_capture)

BG, BAR = bytes(look.NIGHT["ground"]), bytes(look.NIGHT["bar"])


def fixture(percent=150, screen=(1440, 1080), smooth=True, terminal=(40, 80), change=None, grid=(100, 20), cell=None, signs=True, tall=12, doubled=False):
    """A desktop as the guest should show it, `change` = (x, y, colour) apart,
    and a plain ground for it."""
    width, height = screen
    lw, lh = canvas_of(screen, percent)
    cw, ch = cell or terminal_cell((lw, lh))
    def at(unit): return -(-unit * percent // 100)
    rows = [bytearray(BG * width) for _ in range(height)]

    def fill(x0, y0, x1, y1, colour):
        for row in rows[at(y0):at(y1)]:
            row[at(x0) * 3:at(x1) * 3] = colour * (at(x1) - at(x0))

    fill(0, lh - look.TASKBAR_H, lw, lh, BAR)
    for row in rows[at(lh - look.TASKBAR_H):max(at(lh - look.TASKBAR_H + 1), at(lh - look.TASKBAR_H) + 1)]:
        row[:] = BAR_EDGE * width
    fill(0, 0, lw, 32, BAR)
    for row in rows[min(at(31), at(32) - 1):at(32)]:
        row[:] = BAR_EDGE * width
    ground = b"".join(rows)
    # Text on the status bar, and the signs at its end.
    fill(10, 8, 20, 14, GREY)
    if signs:
        fill(lw - 40, 10, lw - 12, 18, GREY)
    tx, ty = terminal
    gw, gh = look.inside(grid, (cw, ch))
    fill(tx - 1, ty - look.TITLE_H, tx + gw + 1, ty + gh + 6, FRAME)
    fill(tx, ty, tx + gw, ty + gh, INK)
    # Strokes; smooth ones have edges in many shades.
    tx, ty = tx + look.PAPER[0], ty + look.PAPER[1]
    fill(tx + 2, ty + 1, tx + 4, ty + 1 + tall * ch // 16, GREY)
    if smooth:
        for n in range(10):
            x = (at(tx + 6) + (2 * n if doubled else n)) // (2 if doubled else 1) * (2 if doubled else 1)
            for more in range(2 if doubled else 1):
                rows[at(ty + 1)][(x + more) * 3:(x + more) * 3 + 3] = bytes((0x30 + 8 * n,) * 3)
    if change:
        x, y, colour = change
        rows[y][x * 3:x * 3 + 3] = colour
    return (width, height, b"".join(rows)), screen, percent, terminal, ground


class DesktopViewportTests(unittest.TestCase):
    def test_the_desktop_at_any_scale(self):
        validate_capture(*fixture())
        validate_capture(*fixture(100, (640, 480), terminal=(20, 80), grid=(97, 20)))
        validate_capture(*fixture(75, (640, 480), terminal=(33, 80)))
        validate_capture(*fixture(400, (3600, 2400)))

    def test_a_large_canvas_has_larger_text(self):
        self.assertEqual([letters_on(size) for size in ((1599, 900), (1600, 899), (1600, 900), (1280, 720))], [100, 100, 150, 100])
        self.assertEqual([terminal_cell(size) for size in ((640, 480), (1280, 720), (1600, 900))], [(6, 12), (8, 16), (12, 24)])
        for percent, screen in ((75, (1920, 1080)), (100, (1920, 1080)), (200, (3840, 2160))):
            validate_capture(*fixture(percent, screen, terminal=(33, 80)))
            with self.assertRaisesRegex(ValueError, "whole cells|as large as its cells"):
                validate_capture(*fixture(percent, screen, terminal=(33, 80), cell=(8, 16), grid=(100, 20)))
        with self.assertRaisesRegex(ValueError, "at the screen's resolution"):
            validate_capture(*fixture(100, (1920, 1080), smooth=False))

    def test_the_grid_is_read_from_the_frame(self):
        self.assertEqual(terminal_grid((8, 16), lambda cols, rows: cols == 85 or rows == 23), (696, 380))
        for edge in (lambda cols, rows: False, lambda cols, rows: cols == 85, lambda cols, rows: cols in (80, 85) or rows == 9):
            with self.assertRaisesRegex(ValueError, "whole cells"):
                terminal_grid((8, 16), edge)

    def test_every_part_is_checked(self):
        # At 150%: the terminal from pixel 60, 120; its frame from 59, 75 to
        # 1286, 627; its shadow from 26; the taskbar from 1020; the status bar
        # to 48.
        for change, message in (
            ((0, 300, BAR), "background is incorrect in row 300"),
            ((24, 1019, BAR), "background is incorrect in row 1019"),
            ((1439, 1020, BG), "taskbar does not reach"), ((500, 1079, BG), "taskbar does not reach"),
            ((400, 75, BG), "top edge"), ((400, 626, BG), "bottom edge"), ((59, 400, BG), "sides"), ((1285, 300, BG), "sides"),
            ((1286, 300, FRAME), "too wide"), ((1220, 617, GREY), "not drawn"),
            ((2, 20, BG), "status bar does not reach"), ((1439, 20, BG), "status bar does not reach"),
            ((1430, 47, BAR), "status bar does not end"), ((0, 48, BAR), "status bar does not end"),
        ):
            with self.subTest(change), self.assertRaisesRegex(ValueError, message):
                validate_capture(*fixture(change=change))

    def test_the_status_bar_ends_with_its_signs_and_nothing_else(self):
        with self.assertRaisesRegex(ValueError, "has no signs"):
            validate_capture(*fixture(signs=False))
        with self.assertRaisesRegex(ValueError, "not empty beside its text in row 12"):
            validate_capture(*fixture(100, (1280, 800), change=(900, 12, GREY)))
        with self.assertRaisesRegex(ValueError, "does not reach both screen edges in row 12"):
            validate_capture(*fixture(100, (1280, 800), change=(1275, 12, GREY)))

    def test_the_real_ground_is_drawn_once_and_whole(self):
        one = look.ground(800, 600, 100)
        self.assertEqual((len(one), one[-3:] != one[:3]), (800 * 600 * 3, True))
        bare = look.ground(800, 600, 100, bars=False)
        between = slice(800 * 3 * 32, 800 * 3 * (600 - look.TASKBAR_H))
        self.assertEqual(one[between], bare[between])
        self.assertNotEqual(one, bare)

    def test_an_enlarged_picture_is_not_native(self):
        with self.assertRaisesRegex(ValueError, "at the screen's resolution"):
            validate_capture(*fixture(200, (1920, 1440), smooth=False))
        validate_capture(*fixture(200, (1920, 1440)))
        with self.assertRaisesRegex(ValueError, "at the screen's resolution"):
            validate_capture(*fixture(200, (1920, 1440), doubled=True))
        with self.assertRaisesRegex(ValueError, "as large as its cells"):
            validate_capture(*fixture(100, (1280, 960), tall=4))

    def test_uniform_picture_is_not_a_desktop(self):
        shot, screen, percent, terminal, ground = fixture()
        with self.assertRaisesRegex(ValueError, "taskbar"):
            validate_capture((*screen, BG * (screen[0] * screen[1])), screen, percent, terminal, ground)
        with self.assertRaisesRegex(ValueError, "requested mode"):
            validate_capture(shot, (640, 480), percent, terminal, ground)
        with self.assertRaisesRegex(ValueError, "whole cells|outside"):
            validate_capture(shot, screen, percent, (90, 80), ground)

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
