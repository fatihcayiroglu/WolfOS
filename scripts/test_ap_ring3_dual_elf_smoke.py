"""Reject malformed, incomplete, aliased or incorrectly ordered dual AP proof."""
import unittest
from ap_ring3_dual_elf_smoke import validate


def log(cpus=4):
    return "\n".join([
        f"WOLFOS_SMP_APS_OK total={cpus} bsp_lapic=0 ap_acks={cpus-1}",
        "WOLFOS_BOOT_OK",
        "WOLFOS_AP_RING3_DUAL_GUEST slot=0 index=1 lapic=1 root=0x26000 data=0x24000 rsp0=0xffff800000004000 first=0x11 final=0x22 traps=2 restored=1 lease=0x20000,0x21000,0x22000,0x23000,0x24000,0x25000,0x26000",
        "WOLFOS_AP_RING3_DUAL_GUEST slot=1 index=2 lapic=2 root=0x36000 data=0x34000 rsp0=0xffff800000008000 first=0x33 final=0x44 traps=2 restored=1 lease=0x30000,0x31000,0x32000,0x33000,0x34000,0x35000,0x36000",
        f"WOLFOS_AP_RING3_DUAL_OK cpus={cpus} bsp=0 boot_root=0x10000 user_va=0x8000402000 guests=2 overlap=1 held_refused=1 distinct_roots=2 distinct_frames=14 first_traps=2 iret_returns=2 terminal_traps=2 restored=2 scrubbed=14 freed=14 pmm_no_leak=1 revoked=1 double_free_denied=1",
    ])


class DualElfProof(unittest.TestCase):
    def test_both_cpu_counts(self):
        for n in (3, 4):
            self.assertTrue(validate(log(n), 33, n))

    def test_failure_exit_or_wrong_count(self):
        for code in (0, 35):
            self.assertFalse(validate(log(), code, 4))
        self.assertFalse(validate(log(), 33, 3))
        self.assertFalse(validate(log(2), 33, 2))

    def test_missing_duplicate_malformed_or_unordered(self):
        s = log()
        lines = s.splitlines()
        for i, line in enumerate(lines):
            self.assertFalse(validate("\n".join(lines[:i] + lines[i+1:]), 33, 4))
            self.assertFalse(validate(s + "\n" + line, 33, 4))
        self.assertFalse(validate("\n".join(lines[:2] + [lines[3], lines[2], lines[4]]), 33, 4))
        self.assertFalse(validate(s + "\nWOLFOS_AP_RING3_DUAL_GUEST broken", 33, 4))

    def test_topology_and_addresses(self):
        for old, new in (
            ("index=2", "index=1"), ("index=2", "index=4"), ("lapic=2", "lapic=1"),
            ("lapic=2", "lapic=0"), ("lapic=2", "lapic=4"),
            ("root=0x36000", "root=0x26000"), ("data=0x34000", "data=0x24000"),
            ("0x32000", "0x22000"), ("0x32000", "0x10000"), ("0x32000", "0x32001"),
            ("0x32000", "0x0"), ("0x32000", "0x10000000000000"),
            ("rsp0=0xffff800000008000", "rsp0=0xffff800000004010"),
            ("rsp0=0xffff800000008000", "rsp0=0x8000"), ("boot_root=0x10000", "boot_root=0x20000"),
            ("user_va=0x8000402000", "user_va=0xffff800000402000"),
            ("user_va=0x8000402000", "user_va=0x8000403000"),
        ):
            with self.subTest(old=old, new=new):
                self.assertFalse(validate(log().replace(old, new), 33, 4))

    def test_every_required_proof(self):
        for old, new in (
            ("first=0x33", "first=0x11"), ("final=0x44", "final=0x22"),
            ("traps=2", "traps=1"), ("restored=1", "restored=0"),
            ("overlap=1", "overlap=0"), ("held_refused=1", "held_refused=0"), ("distinct_roots=2", "distinct_roots=1"),
            ("distinct_frames=14", "distinct_frames=13"), ("first_traps=2", "first_traps=1"),
            ("iret_returns=2", "iret_returns=1"), ("terminal_traps=2", "terminal_traps=1"),
            ("restored=2", "restored=1"), ("scrubbed=14", "scrubbed=13"),
            ("freed=14", "freed=13"), ("pmm_no_leak=1", "pmm_no_leak=0"),
            ("revoked=1", "revoked=0"), ("double_free_denied=1", "double_free_denied=0"),
        ):
            with self.subTest(old=old, new=new):
                self.assertFalse(validate(log().replace(old, new), 33, 4))

    def test_fails_on_error_evidence(self):
        for marker in ("WOLFOS_AP_RING3_DUAL_ERROR", "WOLFOS_AP_RING3_TEST_FAILED", "WOLFOS_EXCEPTION_PF", "WOLFOS_PANIC"):
            self.assertFalse(validate(log() + "\n" + marker, 33, 4))


if __name__ == "__main__":
    unittest.main()
