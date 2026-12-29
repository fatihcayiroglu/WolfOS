import unittest

from qemu_desktop_fault_smoke import check


def log(*programs):
    text = ""
    for pid, (vector, status) in enumerate(programs, 1):
        if vector is not None:
            text += f"WOLFOS_APP_FAULT name=fault pid={pid} vector={vector} error=0x0 rip=0x8000401abc cpl=3\r\n"
        text += f"WOLFOS_APP_EXIT name=fault pid={pid} exit={status} cpl3=1 frames_freed=7 pmm_no_leak=1\r\n"
    return text


class Fault(unittest.TestCase):
    def test_each_program_ends_by_its_own_exception(self):
        words = ["trace", "x87", "sse", "backwards"]
        good = ((1, -1), (16, -1), (None, 2), (None, 0))
        self.assertIsNone(check(log(*good), words))
        self.assertIsNone(check(log((1, -1), (16, -1), (19, -1), (None, 0)), words))
        for bad in (
            ((13, -1), *good[1:]),  # another exception
            ((None, 2), *good[1:]),  # none
            ((1, 0), *good[1:]),  # it went on
            good[:3],  # the last never ended
            (*good[:3], (14, -1)),
        ):
            self.assertIsNotNone(check(log(*bad), words), bad)

    def test_nothing_else_is_harmed(self):
        for harm in ("WOLFOS_SMP_CORE_FAULT", "WOLFOS_APP_BAD_FRAME", "WOLFOS_EXCEPTION_UNEXPECTED"):
            self.assertIsNotNone(check(log((1, -1)) + harm, ["trace"]))


if __name__ == "__main__":
    unittest.main()
