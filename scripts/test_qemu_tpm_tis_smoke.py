import unittest

import qemu_tpm_tis_smoke as smoke

IDENTITY = ("WOLFOS_TPM_TIS_IDENTITY base=0xfed40000 access=0x81 sts=0xffffffff intf_caps=0x30000697"
            " interface_id=0x00002100 did_vid=0x00011014 rid=0x01 locality_requested=0 writes=0")
COMMAND = ("WOLFOS_TPM_TIS_COMMAND cc=0x17b rc=0x0 requested=8 bytes=8 nonzero=1"
           " locality=requested startup=not_needed released=1")
GOOD = "\n".join(["WOLFOS: Rust kernel entered", smoke.OWNERSHIP, smoke.TPM2, IDENTITY, COMMAND, ""])


class TpmTisTests(unittest.TestCase):
    def test_the_qemu_identity_passes(self):
        self.assertTrue(smoke.validate(GOOD, 33))
        active = GOOD.replace("sts=0xffffffff", "sts=0x04000044")
        self.assertTrue(smoke.validate(active, 33))
        locked = GOOD.replace("interface_id=0x00002100", "interface_id=0x00082100")
        self.assertTrue(smoke.validate(locked, 33))
        started = GOOD.replace("locality=requested startup=not_needed", "locality=already_active startup=sent")
        self.assertTrue(smoke.validate(started, 33))

    def test_any_mismatch_fails(self):
        for output, code in (
            (GOOD, 1),
            (GOOD.replace(IDENTITY + "\n", ""), 33),
            (GOOD + IDENTITY + "\n", 33),
            (GOOD.replace(smoke.TPM2 + "\n", ""), 33),
            (GOOD.replace(smoke.OWNERSHIP + "\n", ""), 33),
            (GOOD.replace("tpm=fifo", "tpm=none"), 33),
            (GOOD.replace("windows=4", "windows=3"), 33),
            (GOOD.replace(smoke.TPM2 + "\n" + IDENTITY, IDENTITY + "\n" + smoke.TPM2), 33),
            (GOOD.replace("base=0xfed40000", "base=0xfed50000"), 33),
            (GOOD.replace("did_vid=0x00011014", "did_vid=0x00000000"), 33),
            (GOOD.replace("did_vid=0x00011014", "did_vid=0x10140001"), 33),
            (GOOD.replace("rid=0x01", "rid=0x00"), 33),
            (GOOD.replace("intf_caps=0x30000697", "intf_caps=0x20000697"), 33),
            (GOOD.replace("access=0x81", "access=0x01"), 33),
            (GOOD.replace("interface_id=0x00002100", "interface_id=0x0000210f"), 33),
            (GOOD.replace("interface_id=0x00002100", "interface_id=0x00000100"), 33),
            (GOOD.replace("sts=0xffffffff", "sts=0x00000044"), 33),
            (GOOD.replace("writes=0", "writes=1"), 33),
            (GOOD.replace("locality_requested=0", "locality_requested=1"), 33),
            (GOOD + "WOLFOS_TPM_TIS_FAIL reason=rollback\n", 33),
            (GOOD.replace(COMMAND + "\n", ""), 33),
            (GOOD + COMMAND + "\n", 33),
            (GOOD.replace(IDENTITY + "\n" + COMMAND, COMMAND + "\n" + IDENTITY), 33),
            (GOOD.replace("rc=0x0", "rc=0x100"), 33),
            (GOOD.replace("cc=0x17b", "cc=0x144"), 33),
            (GOOD.replace("bytes=8 ", "bytes=7 "), 33),
            (GOOD.replace("nonzero=1", "nonzero=0"), 33),
            (GOOD.replace("released=1", "released=0"), 33),
            (GOOD.replace("startup=not_needed", "startup=failed"), 33),
            (GOOD.replace("locality=requested", "locality=none"), 33),
            (GOOD.replace(COMMAND, "WOLFOS_TPM_TIS_FAIL reason=command error=Transport(NoBurst)"), 33),
        ):
            with self.subTest(output=output, code=code):
                self.assertFalse(smoke.validate(output, code))


if __name__ == "__main__":
    unittest.main()
