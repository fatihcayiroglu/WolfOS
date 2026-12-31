"""Tests for the kernel stack frame budget check."""
import unittest

from kernel_stack_frames import frames, over

SAMPLE = """
ffffffff80001000 <small>:
ffffffff80001000:\tpush   %rbx
ffffffff80001001:\tsub    $0x40,%rsp
ffffffff80001005:\tret

ffffffff80002000 <unrolled>:
ffffffff80002000:\tsub    $0x1000,%rsp
ffffffff80002007:\tmovq   $0x0,(%rsp)
ffffffff8000200f:\tsub    $0x378,%rsp
ffffffff80002016:\tret

ffffffff80003000 <probed>:
ffffffff80003000:\tmov    %rsp,%r11
ffffffff80003003:\tsub    $0x11000,%r11
ffffffff8000300a:\tsub    $0x1000,%rsp
ffffffff80003011:\tmovq   $0x0,(%rsp)
ffffffff80003019:\tcmp    %r11,%rsp
ffffffff8000301c:\tjne    ffffffff8000300a <probed+0xa>
ffffffff8000301e:\tsub    $0x378,%rsp
ffffffff80003025:\tret

ffffffff80004000 <leaf>:
ffffffff80004000:\tret
"""


class StackFrameTests(unittest.TestCase):
    def test_prologues_are_added_up(self):
        sizes = frames(SAMPLE)
        self.assertEqual(sizes["small"], 0x40)
        self.assertEqual(sizes["unrolled"], 0x1000 + 0x378)
        self.assertEqual(sizes["probed"], 0x11000 + 0x378)
        self.assertEqual(sizes["leaf"], 0)

    def test_only_frames_over_the_budget_fail(self):
        sizes = frames(SAMPLE)
        self.assertEqual(over(sizes, 32 * 1024), [(0x11378, "probed")])
        self.assertEqual(over(sizes, 0x11378), [])
        self.assertEqual([name for _, name in over(sizes, 0x100)], ["probed", "unrolled"])

    def test_a_negative_number_taken_away_is_no_probe(self):
        text = "ffffffff80005000 <sums>:\nffffffff80005000:\tsub    $0xffffffffffff0000,%r11\nffffffff80005007:\tret\n"
        self.assertEqual(frames(text)["sums"], 0)

    def test_a_sub_far_into_the_body_is_not_the_prologue(self):
        body = "\n".join(f"ffffffff800050{i:02x}:\tnop" for i in range(60))
        text = "ffffffff80005000 <late>:\n" + body + "\nffffffff80005100:\tsub    $0x9000,%rsp\n"
        self.assertEqual(frames(text)["late"], 0)


if __name__ == "__main__":
    unittest.main()
