import unittest

from driver_admission_evidence import validate_admission_evidence

POLICY = "WOLFOS_DRIVER_POLICY_OK trusted=0 native_binding=0 dma=0"
LINES = (
    "WOLFOS_DRIVER_ADMISSION bdf=00:00.0 id=8086:29c0 subsys=1af4:1100 rev=0x00 class=06.00.00 decision=refused stage=registry",
    "WOLFOS_DRIVER_ADMISSION bdf=00:01.0 id=1234:1111 subsys=1af4:1100 rev=0x02 class=03.00.00 decision=refused stage=registry",
)
SUMMARY = (
    "WOLFOS_DRIVER_ADMISSION_OK functions=2 admitted=0 refused=2 registry=2 package=0 abi=0 integrity=0 "
    "signature=0 isolation=0 resources=0 release=0 trusted_drivers=0 trusted_keys=0 command_changed=0 native_binding=0"
)
REQUIRED = ("8086:29c0", "1234:1111")


def log(*lines: str) -> str:
    return "\n".join(("WOLFOS_PCI_TEST_OK", *lines, "WOLFOS_BOOT_OK"))


GOOD = log(POLICY, *LINES, SUMMARY)


class AdmissionEvidenceTests(unittest.TestCase):
    def test_good_log(self):
        self.assertIsNone(validate_admission_evidence(GOOD, REQUIRED))

    def test_rejects_missing_or_repeated_summary_and_failures(self):
        self.assertIsNotNone(validate_admission_evidence(log(POLICY, *LINES)))
        self.assertIsNotNone(validate_admission_evidence(log(POLICY, *LINES, SUMMARY, SUMMARY)))
        for bad in ("WOLFOS_DRIVER_ADMISSION_ERROR unexpected_admission", SUMMARY.replace("_OK", "_FAILED")):
            self.assertIsNotNone(validate_admission_evidence(GOOD + "\n" + bad))

    def test_rejects_any_admission_or_later_stage(self):
        for old, new in (
            ("admitted=0", "admitted=1"),
            ("refused=2", "refused=1"),
            ("registry=2", "registry=1"),
            ("release=0", "release=1"),
            ("isolation=0", "isolation=1"),
            ("functions=2", "functions=0"),
        ):
            self.assertIsNotNone(validate_admission_evidence(log(POLICY, *LINES, SUMMARY.replace(old, new))), old)

    def test_rejects_keys_state_changes_and_binding(self):
        for old, new in (
            ("trusted_drivers=0", "trusted_drivers=1"),
            ("trusted_keys=0", "trusted_keys=1"),
            ("command_changed=0", "command_changed=1"),
            ("native_binding=0", "native_binding=1"),
        ):
            self.assertIsNotNone(validate_admission_evidence(log(POLICY, *LINES, SUMMARY.replace(old, new))), old)

    def test_rejects_malformed_or_reordered_summary(self):
        reordered = SUMMARY.replace("admitted=0 refused=2", "refused=2 admitted=0")
        self.assertIsNotNone(validate_admission_evidence(log(POLICY, *LINES, reordered)))
        self.assertIsNotNone(validate_admission_evidence(log(POLICY, *LINES, SUMMARY + " extra=0")))
        self.assertIsNotNone(validate_admission_evidence(log(POLICY, *LINES, SUMMARY.replace("abi=0", "abi=x"))))

    def test_rejects_per_function_problems(self):
        self.assertIsNotNone(validate_admission_evidence(log(POLICY, LINES[0], SUMMARY)))
        self.assertIsNotNone(validate_admission_evidence(log(POLICY, LINES[0], LINES[0], SUMMARY)))
        admitted = LINES[1].replace("decision=refused stage=registry", "decision=admitted stage=none")
        self.assertIsNotNone(validate_admission_evidence(log(POLICY, LINES[0], admitted, SUMMARY)))
        late = LINES[1].replace("stage=registry", "stage=package")
        self.assertIsNotNone(validate_admission_evidence(log(POLICY, LINES[0], late, SUMMARY)))
        self.assertIsNotNone(validate_admission_evidence(log(POLICY, LINES[0], LINES[1] + " x", SUMMARY)))

    def test_rejects_missing_expected_device_and_order(self):
        self.assertIsNotNone(validate_admission_evidence(GOOD, ("1b36:0010",)))
        self.assertIsNotNone(validate_admission_evidence(log(*LINES, SUMMARY, POLICY), REQUIRED))
        self.assertIsNotNone(validate_admission_evidence(log(*LINES, SUMMARY), REQUIRED))

    def test_caps_logged_functions_at_twenty(self):
        lines = [
            f"WOLFOS_DRIVER_ADMISSION bdf=00:{slot:02x}.0 id=8086:{slot:04x} subsys=0000:0000 rev=0x00 class=06.00.00 decision=refused stage=registry"
            for slot in range(20)
        ]
        summary = SUMMARY.replace("functions=2", "functions=25").replace("refused=2", "refused=25").replace("registry=2", "registry=25")
        self.assertIsNone(validate_admission_evidence(log(POLICY, *lines, summary)))
        self.assertIsNotNone(validate_admission_evidence(log(POLICY, *lines[:19], summary)))


if __name__ == "__main__":
    unittest.main()
