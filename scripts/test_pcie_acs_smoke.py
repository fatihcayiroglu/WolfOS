import unittest

import pcie_acs_smoke as smoke

WITH = ("WOLFOS_PCIE_PORT bdf=00:10.0 buses=1-1 role=RootPort acs_cap=0x005f"
        " acs_ctrl=0x0000 missing=0x001d readonly=1")
WITHOUT = "WOLFOS_PCIE_PORT bdf=00:11.0 buses=2-2 role=RootPort acs=NoAcs readonly=1"
GOOD = "\n".join(["WOLFOS_BOOT_START", WITH, WITHOUT, smoke.SUMMARY, ""])
PATH_WITH = "WOLFOS_PCIE_PATH bdf=01:00.0 result=refused reason=AcsControlsMissing missing=0x001d dma=0"
PATH_WITHOUT = "WOLFOS_PCIE_PATH bdf=02:00.0 result=refused reason=NoAcs dma=0"
WITH_PATHS = GOOD + "\n".join([PATH_WITH, PATH_WITHOUT, smoke.PATHS, ""])


class PortReportTests(unittest.TestCase):
    def test_the_qemu_report_passes(self):
        self.assertTrue(smoke.validate_ports(GOOD))

    def test_any_mismatch_fails(self):
        for output in (
            GOOD.replace(WITH + "\n", ""),
            GOOD.replace(WITHOUT + "\n", ""),
            GOOD + WITH + "\n",
            GOOD.replace(smoke.SUMMARY, smoke.SUMMARY.replace("acs_written=0", "acs_written=1")),
            GOOD.replace(smoke.SUMMARY, smoke.SUMMARY.replace("bridges=2", "bridges=3")),
            GOOD + smoke.SUMMARY + "\n",
            GOOD + "WOLFOS_PCIE_PORTS bridges=2 reported=1 acs_written=0\n",
            GOOD + "WOLFOS_PCIE_PORT_ERROR mapping_rollback\n",
            GOOD.replace(WITH, WITH.replace("acs_ctrl=0x0000", "acs_ctrl=0x001d")),
            GOOD.replace(WITH, WITH.replace("missing=0x001d", "missing=0x0000")),
            GOOD.replace(WITH, WITH.replace("acs_cap=0x005f", "acs_cap=0x0055")),
            GOOD.replace(WITH, WITH.replace("role=RootPort", "role=DownstreamPort")),
            GOOD.replace(WITH, WITH.replace("buses=1-1", "buses=0-0")),
            GOOD.replace(WITH, WITH.replace("buses=1-1", "buses=2-2")),
            GOOD.replace(WITHOUT, WITHOUT.replace("buses=2-2", "buses=3-2")),
            GOOD.replace(WITH, WITH.replace("readonly=1", "readonly=0")),
            GOOD.replace(WITHOUT, WITHOUT.replace("acs=NoAcs", "acs=NotPcie")),
            GOOD.replace(WITH, WITH.replace(" acs_cap=0x005f acs_ctrl=0x0000 missing=0x001d", " ecam_refused=CacheableAlias")),
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_ports(output))


class PathReportTests(unittest.TestCase):
    def test_the_qemu_path_report_passes(self):
        self.assertTrue(smoke.validate_paths(WITH_PATHS))

    def test_any_path_mismatch_fails(self):
        for output in (
            GOOD,
            WITH_PATHS.replace(PATH_WITH + "\n", ""),
            WITH_PATHS.replace(PATH_WITHOUT + "\n", ""),
            WITH_PATHS + PATH_WITH + "\n",
            WITH_PATHS.replace(smoke.PATHS + "\n", ""),
            WITH_PATHS + smoke.PATHS + "\n",
            WITH_PATHS.replace(smoke.PATHS, smoke.PATHS.replace("isolating=0", "isolating=1")),
            WITH_PATHS.replace(smoke.PATHS, smoke.PATHS.replace("dma=0", "dma=1")),
            WITH_PATHS.replace(smoke.PATHS, smoke.PATHS.replace("windows_complete=1", "windows_complete=0")),
            WITH_PATHS.replace(PATH_WITH, PATH_WITH.replace("result=refused reason=AcsControlsMissing missing=0x001d", "result=isolating")),
            WITH_PATHS.replace(PATH_WITH, PATH_WITH.replace("missing=0x001d", "missing=0x0005")),
            WITH_PATHS.replace(PATH_WITHOUT, PATH_WITHOUT.replace("reason=NoAcs", "reason=PortUnreachable")),
            # The refusals swapped between the two ports' buses.
            WITH_PATHS.replace("bdf=01:00.0", "bdf=XX").replace("bdf=02:00.0", "bdf=01:00.0").replace("bdf=XX", "bdf=02:00.0"),
            WITH_PATHS + "WOLFOS_PCIE_PATH_ERROR mapping_rollback\n",
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_paths(output))


if __name__ == "__main__":
    unittest.main()
