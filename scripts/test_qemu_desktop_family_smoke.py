import unittest

from qemu_desktop_family_smoke import CHILDREN, check


def log() -> list[str]:
    def end(name, pid, status):
        return f"WOLFOS_APP_EXIT name={name} pid={pid} exit={status} cpl3=1 own_cr3=1 pmm_no_leak=1"

    rows = ["WOLFOS_DESKTOP_COMMAND name=layout_us", "WOLFOS_DESKTOP_COMMAND name=install",
            "WOLFOS_APP_SPAWN name=family pid=1 frames=9", "WOLFOS_DESKTOP_COMMAND name=run"]
    for pid, (name, status) in enumerate(CHILDREN, 2):
        rows += [f"WOLFOS_APP_SPAWN name={name} pid={pid} frames=7", f"WOLFOS_APP_CHILD pid={pid} parent=1",
                 end(name, pid, status)]
    return rows + [end("family", 1, 0), "WOLFOS_DESKTOP_COMMAND name=poweroff"]


class FamilySmokeTest(unittest.TestCase):
    def test_a_whole_family_passes(self):
        self.assertIn("8 programs", check(log()))

    def test_anything_missing_or_wrong_fails(self):
        good = log()
        for i in range(len(good)):
            with self.assertRaises(ValueError, msg=good[i]):
                check(good[:i] + good[i + 1:])
        for old, new in (("parent=1", "parent=2"), ("exit=-9", "exit=0"), ("no_leak=1", "no_leak=0"),
                         ("name=spin", "name=hello"), ("name=family pid=1 exit=0", "name=family pid=1 exit=7")):
            with self.assertRaises(ValueError, msg=new):
                check([row.replace(old, new) for row in good])


if __name__ == "__main__":
    unittest.main()
