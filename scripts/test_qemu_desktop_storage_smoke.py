import unittest

from qemu_desktop_storage_smoke import CHANGES, FILES, HELD_MS, KIB, LARGE_KIB, ON_DISK, content, damage, damaged, first, large, second

END = "WOLFOS_APP_EXIT name=disktest pid=1 exit=0 cpl3=1 own_cr3=1 pmm_no_leak=1"


def commands(*names):
    return [f"WOLFOS_DESKTOP_COMMAND name={name}" for name in names]


def files(storage, count):
    return f"WOLFOS_DESKTOP_FILES volume=wolffs storage={storage} generation=9 files={count} free_kib=100"


def log_first():
    saved = [("large", KIB * 1024)] + [(f"small-{n}", 100 + n) for n in range(1, FILES + 1)]
    return ([files("ram", 4)] + commands("layout_us", "disk_install", "layout_us", "run")
            + [f"WOLFOS_APP_SAVED pid=1 path=data/disktest/{name} bytes={size}" for name, size in saved]
            + [END] + commands("cp", "disk_check", "poweroff"))


def log_second():
    return (["WOLFOS_SYSTEM_DISK active=a previous=0 started_from=a trial=0 gave_up=0", files("disk", ON_DISK)]
            + commands("run") + [END] + commands("run")
            + [f"WOLFOS_APP_CHANGED pid=2 did={did} path=data/disktest/{path}" for did, path in CHANGES]
            + [END] + commands("disk_check", "poweroff"))


class StorageSmokeTest(unittest.TestCase):
    def test_good_logs_pass(self):
        first(log_first())
        second(log_second())

    def test_anything_missing_or_wrong_fails(self):
        for check, good in ((first, log_first()), (second, log_second())):
            for i in range(len(good)):
                with self.assertRaises(ValueError, msg=good[i]):
                    check(good[:i] + good[i + 1:])
            for old, new in (("exit=0", "exit=4"), ("no_leak=1", "no_leak=0"), ("name=disk_check", "name=disk_check_damaged")):
                with self.assertRaises(ValueError, msg=new):
                    check([row.replace(old, new) for row in good])
        with self.assertRaises(ValueError):
            first([row.replace("bytes=4194304", "bytes=32768") for row in log_first()])
        with self.assertRaises(ValueError):
            second([row.replace(f"files={ON_DISK}", "files=128") for row in log_second()])
        # A disk that is still on trial, or gave its other kernel up.
        for field in ("trial", "gave_up"):
            with self.assertRaises(ValueError, msg=field):
                second([row.replace(f"{field}=0", f"{field}=1") for row in log_second()])

    def test_the_large_file_is_saved_once_and_the_desktop_goes_on(self):
        queue = f"WOLFOS_DISK_QUEUE writes=1 held_ms={HELD_MS} held_total_ms=9"
        rows = [f"WOLFOS_APP_SAVED pid=1 path=data/disktest/large bytes={LARGE_KIB * 1024}", END, queue]
        self.assertEqual(large(rows), HELD_MS)
        for bad in (rows[1:], rows[:2], rows[:2] + [queue.replace(f"held_ms={HELD_MS}", f"held_ms={HELD_MS + 1}")]):
            with self.assertRaises(ValueError):
                large(bad)

    def test_damage_is_done_everywhere_and_has_to_be_refused(self):
        image = bytearray(b"-" * 300 + content(512, 512) + b"-" + content(512, 512))
        self.assertEqual((damage(image, content(512, 512)), damage(image, content(512, 512))), (2, 0))
        refused = [END.replace("exit=0", "exit=4"), END.replace("disktest", "reader").replace("exit=0", "exit=1")]
        damaged(refused)
        with self.assertRaises(ValueError):
            damaged([END, refused[1]])


if __name__ == "__main__":
    unittest.main()
