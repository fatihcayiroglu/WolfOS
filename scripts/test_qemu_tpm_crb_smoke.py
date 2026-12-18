import unittest

import qemu_tpm_crb_smoke as smoke

COMMAND = ("WOLFOS_TPM_CRB_COMMAND cc=0x17b rc=0x0 requested=8 bytes=8 nonzero=1"
           " startup=not_needed idle=1 released=1")
COUNTER = ("WOLFOS_TPM_NV_COUNTER index=0x01010057 defined=created before=none first=1 second=2"
           " older_refused=1 current_admitted=1 transport=crb released=1")
SECOND_COUNTER = ("WOLFOS_TPM_NV_COUNTER index=0x01010057 defined=existing before=2 first=3 second=4"
                  " older_refused=1 current_admitted=1 transport=crb released=1")
GOOD = "\n".join(["WOLFOS: Rust kernel entered", smoke.OWNERSHIP, smoke.TPM2, smoke.LAYOUT,
                  COMMAND, COUNTER, ""])
SECOND = GOOD.replace(COUNTER, SECOND_COUNTER)


class TpmCrbTests(unittest.TestCase):
    def test_the_qemu_crb_proof_passes(self):
        self.assertEqual(smoke.counter_values(GOOD, 33), ("created", None, 1, 2))
        self.assertTrue(smoke.validate(GOOD.replace("startup=not_needed", "startup=sent"), 33))
        self.assertTrue(smoke.validate(SECOND, 33))

    def test_any_mismatch_fails(self):
        for output, code in (
            (GOOD, 1),
            (GOOD, 0),
            (GOOD.replace(smoke.TPM2 + "\n", ""), 33),
            (GOOD + smoke.TPM2 + "\n", 33),
            (GOOD.replace(smoke.OWNERSHIP + "\n", ""), 33),
            (GOOD.replace("tpm=crb_control", "tpm=fifo"), 33),
            (GOOD.replace("tpm=crb_control", "tpm=unlisted"), 33),
            (GOOD.replace("interface=crb address", "interface=fifo address"), 33),
            (GOOD.replace(smoke.LAYOUT + "\n", ""), 33),
            (GOOD + smoke.LAYOUT + "\n", 33),
            (GOOD.replace("base=0xfed40000", "base=0xfed41000"), 33),
            (GOOD.replace("cmd=0x80", "cmd=0x100"), 33),
            (GOOD.replace("rsp_size=0xf80", "rsp_size=0x80"), 33),
            (GOOD.replace("shared=1", "shared=0"), 33),
            (GOOD.replace("interface=crb_active", "interface=fifo"), 33),
            (GOOD.replace(COMMAND + "\n", ""), 33),
            (GOOD.replace("bytes=8", "bytes=7"), 33),
            (GOOD.replace("nonzero=1", "nonzero=0"), 33),
            (GOOD.replace("idle=1", "idle=0"), 33),
            (GOOD.replace("COMMAND cc=0x17b rc=0x0 requested=8 bytes=8 nonzero=1 startup=not_needed idle=1 released=1",
                          "COMMAND cc=0x17b rc=0x0 requested=8 bytes=8 nonzero=1 startup=not_needed idle=1 released=0"), 33),
            (GOOD.replace(COUNTER + "\n", ""), 33),
            (GOOD.replace("transport=crb", "transport=tis"), 33),
            (GOOD.replace("older_refused=1", "older_refused=0"), 33),
            (GOOD.replace("current_admitted=1", "current_admitted=0"), 33),
            (GOOD.replace("second=2", "second=3"), 33),
            (SECOND.replace("first=3", "first=4"), 33),
            (GOOD.replace(smoke.LAYOUT + "\n" + COMMAND, COMMAND + "\n" + smoke.LAYOUT), 33),
            (GOOD.replace(COMMAND + "\n" + COUNTER, COUNTER + "\n" + COMMAND), 33),
            (GOOD.replace(smoke.TPM2 + "\n" + smoke.LAYOUT, smoke.LAYOUT + "\n" + smoke.TPM2), 33),
            (GOOD + "WOLFOS_TPM_CRB_FAIL reason=command error=CrbFatal\n", 33),
            (GOOD + "WOLFOS_PANIC boom\n", 33),
        ):
            with self.subTest(output=output, code=code):
                self.assertFalse(smoke.validate(output, code))

    def test_the_counter_must_persist_across_boots(self):
        first = smoke.counter_values(GOOD, 33)
        second = smoke.counter_values(SECOND, 33)
        self.assertTrue(smoke.validate_two_boots(first, second))
        self.assertFalse(smoke.validate_two_boots(first, first))
        self.assertFalse(smoke.validate_two_boots(second, second))
        self.assertFalse(smoke.validate_two_boots(first, None))
        fresh_again = smoke.counter_values(GOOD.replace("first=1 second=2", "first=3 second=4")
                                           .replace("before=none", "before=2"), 33)
        self.assertFalse(smoke.validate_two_boots(first, fresh_again))


if __name__ == "__main__":
    unittest.main()
