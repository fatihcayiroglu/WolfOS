"""Reject fake accelerated display-driver claims and mismatched PCI identities."""
import unittest
from display_driver_evidence import validate_display_evidence

GOOD = "WOLFOS_GPU_DETECTED vendor=1234 device=1111 bus=00 slot=01\nWOLFOS_GPU_MODEL vendor=1234 device=1111 model=qemu-standard-vga\nWOLFOS_GPU_DRIVER_POLICY vendor=1234 device=1111 family=qemu native=none cfg_write=0\nWOLFOS_PCI_OK devices=5 displays=1 networks=1 storage=1\nWOLFOS_PCI_TEST_OK\nWOLFOS_DISPLAY_BOOT_POLICY backend=limine-framebuffer native_accel=0 driver_loaded=0\nWOLFOS_FRAMEBUFFER_OK 1024x768\n"

class DisplayDriverEvidenceTests(unittest.TestCase):
    def test_verified_read_only_qemu_fallback(self):
        self.assertTrue(validate_display_evidence(GOOD))

    def test_no_gpu_detect(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("WOLFOS_GPU_DETECTED", "NOT_GPU_DETECTED")))

    def test_no_policy(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("WOLFOS_GPU_DRIVER_POLICY", "NOT_GPU_DRIVER_POLICY")))

    def test_requires_exact_model_identity(self):
        self.assertFalse(validate_display_evidence(
            GOOD.replace("model=qemu-standard-vga", "model=virtio-gpu")
        ))
        self.assertFalse(validate_display_evidence(
            GOOD.replace("model=qemu-standard-vga", "model=unknown")
        ))

    def test_requires_model_row_between_pci_identity_and_driver_policy(self):
        self.assertFalse(validate_display_evidence(
            GOOD.replace("WOLFOS_GPU_MODEL", "WOLFOS_GPU_UNKNOWN")
        ))

    def test_wrong_vendor(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("vendor=1234 device=1111 family=qemu", "vendor=8086 device=1111 family=qemu")))

    def test_wrong_device(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("device=1111 family=qemu", "device=2222 family=qemu")))

    def test_driver_claim(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("native=none", "native=loaded")))

    def test_config_write(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("cfg_write=0", "cfg_write=1")))

    def test_backend_claim(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("backend=limine-framebuffer", "backend=nvidia-native")))

    def test_acceleration_claim(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("native_accel=0", "native_accel=1")))

    def test_loaded_claim(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("driver_loaded=0", "driver_loaded=1")))

    def test_no_pci_summary(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("WOLFOS_PCI_OK", "WOLFOS_PCI_FAIL")))

    def test_no_framebuffer(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("WOLFOS_FRAMEBUFFER_OK", "WOLFOS_FRAMEBUFFER_FAIL")))

    def test_wrong_classification(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("family=qemu", "family=unsupported")))

    def test_valid_but_wrong_vendor_family(self):
        for family in ("nvidia", "amd", "intel", "virtio", "other"):
            with self.subTest(family=family):
                self.assertFalse(validate_display_evidence(GOOD.replace("family=qemu", "family=" + family)))

    def test_vendor_family_mapping(self):
        for vendor, device, family, model in (
            ("10de", "2222", "nvidia", "unknown"),
            ("1002", "2222", "amd", "unknown"),
            ("8086", "2222", "intel", "unknown"),
            ("1b36", "0100", "qemu", "qemu-qxl"),
            ("1af4", "1050", "virtio", "virtio-gpu"),
            ("9999", "2222", "other", "unknown"),
        ):
            with self.subTest(vendor=vendor, device=device):
                evidence = (GOOD.replace("vendor=1234", "vendor=" + vendor)
                            .replace("device=1111", "device=" + device)
                            .replace("family=qemu", "family=" + family)
                            .replace("model=qemu-standard-vga", "model=" + model))
                self.assertTrue(validate_display_evidence(evidence))

    def test_invalid_vendor_identity(self):
        for vendor in ("0000", "ffff"):
            with self.subTest(vendor=vendor):
                evidence = GOOD.replace("vendor=1234", "vendor=" + vendor).replace("family=qemu", "family=other")
                self.assertFalse(validate_display_evidence(evidence))

    def test_upper_hex(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("vendor=1234", "vendor=ABCD")))

    def test_extra_field(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("cfg_write=0", "cfg_write=0 trusted=true")))

    def test_bad_cfg_field(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("native=none cfg_write=0", "cfg_write=0 native=none")))

    def test_wrong_backend_caps(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("native_accel=0 driver_loaded=0", "native_accel=0 driver_loaded=0 signed=1")))

    def test_device_missing(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("device=1111 family", "device=ffff family")))

    def test_gpu_extra(self):
        self.assertFalse(validate_display_evidence(GOOD.replace("family=qemu native=none", "family=qemu gpu=real native=none")))

    def test_duplicate_policy(self):
        self.assertFalse(validate_display_evidence(GOOD.replace(
            "WOLFOS_PCI_OK",
            next(row for row in GOOD.splitlines()
                 if row.startswith("WOLFOS_GPU_DRIVER_POLICY ")) + "\nWOLFOS_PCI_OK",
        )))

    def test_duplicate_boot(self):
        boot = next(row for row in GOOD.splitlines()
                    if row.startswith("WOLFOS_DISPLAY_BOOT_POLICY "))
        self.assertFalse(validate_display_evidence(GOOD + boot + "\n"))

    def test_duplicate_model(self):
        model = next(row for row in GOOD.splitlines()
                     if row.startswith("WOLFOS_GPU_MODEL "))
        self.assertFalse(validate_display_evidence(GOOD + model + "\n"))

    def test_duplicate_pci_summary(self):
        self.assertFalse(validate_display_evidence(GOOD + GOOD.splitlines()[2] + "\n"))

    def test_wrong_order(self):
        lines = GOOD.splitlines()
        boot = next(i for i, row in enumerate(lines)
                    if row.startswith("WOLFOS_DISPLAY_BOOT_POLICY "))
        lines[boot], lines[boot + 1] = lines[boot + 1], lines[boot]
        self.assertFalse(validate_display_evidence("\n".join(lines)))

    def test_declared_loaded_driver(self):
        self.assertFalse(validate_display_evidence(GOOD + "WOLFOS_GPU_DRIVER_LOADED\n"))

    def test_two_valid_distinct_displays(self):
        lines = GOOD.splitlines()
        lines.insert(3, "WOLFOS_GPU_DETECTED vendor=10de device=2222 bus=00 slot=02")
        lines.insert(4, "WOLFOS_GPU_MODEL vendor=10de device=2222 model=unknown")
        lines.insert(5, "WOLFOS_GPU_DRIVER_POLICY vendor=10de device=2222 family=nvidia native=none cfg_write=0")
        self.assertTrue(validate_display_evidence("\n".join(lines) + "\n"))

    def test_second_display_identity_mismatch(self):
        lines = GOOD.splitlines()
        lines.insert(3, "WOLFOS_GPU_DETECTED vendor=10de device=2222 bus=00 slot=02")
        lines.insert(4, "WOLFOS_GPU_MODEL vendor=10de device=2222 model=unknown")
        lines.insert(5, "WOLFOS_GPU_DRIVER_POLICY vendor=1002 device=2222 family=amd native=none cfg_write=0")
        self.assertFalse(validate_display_evidence("\n".join(lines) + "\n"))

    def test_policy_before_detection(self):
        lines = GOOD.splitlines()
        detection = next(i for i, row in enumerate(lines)
                         if row.startswith("WOLFOS_GPU_DETECTED "))
        policy = next(i for i, row in enumerate(lines)
                      if row.startswith("WOLFOS_GPU_DRIVER_POLICY "))
        lines[detection], lines[policy] = lines[policy], lines[detection]
        self.assertFalse(validate_display_evidence("\n".join(lines) + "\n"))

if __name__ == "__main__":
    unittest.main()
