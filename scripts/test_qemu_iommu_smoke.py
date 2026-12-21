import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import qemu_iommu_smoke as smoke

FAULT = (
    "WOLFOS_QEMU_IOMMU_STALE_FAULT fsts=0x2 fault_addr=0x2000 "
    "frcd=0xc0ffff0600000010 sid=0x10 reason=0x6 read_type=1"
)
DRAIN = (
    "WOLFOS_QEMU_IOMMU_FAULT_DRAIN bound=1 faults=1 other=0 overflowed=0 truncated=0 "
    "sid=0x10 addr=0x2000 reason=0x6 read=1 unit=0xfed90000 domain_named=0"
)
IOTLB_EVIDENCE_LINE = (
    "WOLFOS_QEMU_IOMMU_IOTLB_EVIDENCE domain=1 unit=0xfed90000 publish=domain revoke=domain "
    "sealed=1 caller_asserted=0 publish_drain=rw revoke_drain=rw"
)
ENDPOINT_LINE = (
    "WOLFOS_QEMU_IOMMU_ENDPOINT_RESOLVED device=0000:00:02.0 unit=0xfed90000 claim=endpoint "
    "source=dmar"
)
RETIRED_LINE = (
    "WOLFOS_QEMU_IOMMU_DOMAIN_RETIRED domain=1 unit=0xfed90000 outstanding=0 released=1 "
    "released_only_after_revoke=1 released_only_after_detach=1 table_frames_released=4"
)
DETACHED_LINE = (
    "WOLFOS_QEMU_IOMMU_DOMAIN_DETACHED domain=1 unit=0xfed90000 context_cleared=1 "
    "context_cache=device iotlb=domain sealed=1 fsts=0x2 fault_addr=0x2000 reason=0x2 "
    "context_not_present=1 fault_cleared=1 bme=0 te=0"
)
FRAMES_LINE = (
    "WOLFOS_QEMU_IOMMU_FRAMES_IDENTIFIED root=0x65000 context=0x66000 table_pages=4 "
    "source=pmm wrong_frame=refused freed=refused"
)
PROGRAM = (
    "WOLFOS_QEMU_IOMMU_PROGRAM_OK root=0x65000 context=0x66000 device=0000:00:02.0 "
    "root_status=1 invalidation_complete=1 timeout_path=bounded_zero_budget te=0 bme=0"
)

DETECT_UNIT_LINE = (
    f"{smoke.DETECT_UNIT}base=0xfed90000 version=1.0 guest_width=48 domains=256 "
    "interrupt_remapping=1 firmware_enabled=0 readonly=1 uc=1 unmapped=1"
)

IR_MSI_RESTORED_LINE = (
    "WOLFOS_QEMU_IOMMU_IR_MSI_RESTORED msi=0 bme=0 svr_saved=0x1ff svr_restored=0x1ff pic_restored=1 "
    "lapic_unmapped=1 irte_present=0"
)
IR_ENABLE_LINE = (
    f"{smoke.IR_ENABLE}base=0xfed90000 irta=0x6c007 iqa=0x6d000 entries=256 gsts=0x47000000 "
    "ecap_qi=1 ecap_ir=1 qies=1 irtps=1 ires=1 iec_global_queued=1 wait_status=1 iqh=0x20"
)

QI_STALE_LINE = (
    f"{smoke.QI_STALE_FAULT} fsts=0x2 fault_addr=0x2000 frcd=0xc0ffff0600000010 reason=0x6 "
    "read_type=1 stale_write_blocked=1 fault_cleared=1 bme=0"
)
QI_DETACHED_LINE = (
    f"{smoke.QI_DETACHED} domain=1 unit=0xfed90000 context_cache=device iotlb=domain queued=1 "
    "sealed=1 fsts=0x2 fault_addr=0x2000 reason=0x2 context_not_present=1 fault_cleared=1 bme=0"
)
IOAPIC_ROUTE_LINE = (
    "WOLFOS_QEMU_IOMMU_IOAPIC_ROUTE isa_irq=4 gsi=4 flags=0x0 ioapic_id=0 base=0xfec00000 "
    "gsi_base=0 pin=4 entries=24 sid=0xff00 source=dmar unit=0xfed90000 active_low=0 level=0 "
    "pins_masked=24 rte_saved=0x10000"
)
IOAPIC_BLOCKED_LINE = (
    "WOLFOS_QEMU_IOMMU_IOAPIC_BLOCKED reason=0x22 index=0x2a fsts=0x2 frcd_lo=0x2a000000000000 "
    "frcd_hi=0x800000220000ffff fault_sid=0xffff irr=0 delivered=0 total_delivered=1 fault_cleared=1"
)
IOAPIC_RESTORED_LINE = (
    "WOLFOS_QEMU_IOMMU_IOAPIC_RESTORED rte=0x10000 pins_masked=24 uart_ier=0 irte_present=0 "
    "svr_restored=1 pic_restored=1 lapic_unmapped=1 ioapic_unmapped=1"
)
IOAPIC_LINES = (IOAPIC_ROUTE_LINE, smoke.IOAPIC_REMAPPED, IOAPIC_BLOCKED_LINE, IOAPIC_RESTORED_LINE)
IOAPIC = "\n".join(IOAPIC_LINES)
UNDER_IR_LINES = (smoke.QI_ATTACH_LINE, smoke.TE_UNDER_IR, smoke.QI_COPY, smoke.QI_IOTLB,
                  QI_STALE_LINE, QI_DETACHED_LINE, smoke.QI_RETIRED, smoke.TE_OFF_LINE)
UNDER_IR = "\n".join(UNDER_IR_LINES)

READBACK_LINE = (
    "WOLFOS_REGISTER_READBACK edu=00:02.0 reader=bar_window decode_on_entry=1 decode_off_refused=1 matched=1 "
    "mismatch_refused=1 foreign_window_refused=1 overlong_refused=1 mmio_reads=4 command_restored=1"
)

PRESENCE_LINE = (
    "WOLFOS_FUNCTION_PRESENCE edu=00:02.0 admitted=present other_identity=changed "
    "vacant=00:03.0 vacant_result=absent"
)

ISOLATION_LINES = "\n".join(
    f"WOLFOS_DMA_ISOLATION bdf={bdf} claim=endpoint unit=0xfed90000 group_complete=0 members=4 "
    "unit_verified=1 translating=0 ir=0 evidence=000000 first_missing=remapping_table_valid permits=0"
    for bdf in ("00:00.0", "00:01.0", "00:02.0", "00:1f.0")
)
ISOLATION_SUMMARY = (
    "WOLFOS_DMA_ISOLATION_MAP backend=intel_vtd functions=4 named=4 catch_all=0 unclaimed=0 "
    "refused=0 group_complete=0 unit_unverified=0 translating=0 ir=0 attached=0 permits=0 dma=0"
)
READINESS_LINE = (
    "WOLFOS_DMA_READINESS functions=4 quiesced=2 bus_master=1 interrupts_unmasked=1 pending=0 "
    "unreadable=0 phantom=0 aliases_unreadable=0 groups_complete=0 groups_isolating=0 "
    "groups_refused=0 dma=0"
)
COMPLETE_SERIAL = f"""\
WOLFOS_ACPI_MCFG_REGION segment=0 buses=0-255 base=0xb0000000 mapped=0
WOLFOS_ACPI_MCFG_OK regions=1 host_bridge_window=0xb0000000 mapped=0 ecam=0
WOLFOS_ACPI_MCFG_OWNERSHIP status=clear windows=4 iommu_units=1 hpet_blocks=1 tpm=none
WOLFOS_ECAM_PROBE bdf=0000:00:00.0 id=0x29c08086 class_rev=0x06000000 legacy_id=0x29c08086 legacy_class_rev=0x06000000 match=1 ext_header=0x00000000 readonly=1 unmapped=1
{smoke.DMAR_IOAPIC_SCOPES}
{DETECT_UNIT_LINE}
{smoke.DETECT}
{ISOLATION_LINES}
{ISOLATION_SUMMARY}
{READINESS_LINE}
{ENDPOINT_LINE}
{READBACK_LINE}
{PRESENCE_LINE}
WOLFOS_QEMU_IOMMU_REGS version=0x10 cap=0x... ecap=0x... acpi_width=48
WOLFOS_BOOT_OK
WOLFOS_QEMU_IOMMU_CAPS_OK version=16 cap=... ecap=...
WOLFOS_DRIVER_POLICY_OK trusted=0 native_binding=0 dma=0
WOLFOS_QEMU_IOMMU_PCI_SAFE bus_master_enabled=0
WOLFOS_QEMU_IOMMU_PCI_QUIESCED 00:01.0
WOLFOS_QEMU_IOMMU_PCI_QUIESCED 00:1f.2
WOLFOS_QEMU_IOMMU_HARDWARE_STEPS root_context=1 invalidation=1 dma_isolation=1 recovery=1 setup_writes=3 te=0 bme=0 test_dma_fault=1 production_dma=0
{FRAMES_LINE}
{IOTLB_EVIDENCE_LINE}
{FAULT}
{DRAIN}
WOLFOS_QEMU_IOMMU_REVOKE_OK domain=1 publish_iotlb=1 revoke_iotlb=1 target_released=1 bme=0 te=0
WOLFOS_QEMU_IOMMU_AUTHORIZED_COPY_OK bytes=16 read=1 write=1 data_verified=1 bme=0 te=0
{smoke.STALE_SUMMARY}
{PROGRAM}
WOLFOS_QEMU_IOMMU_EDU_DMA_COMPLETE completed=1 polls=1 command=0x0
WOLFOS_QEMU_IOMMU_DMA_ISOLATION_OK edu=00:02.0 iova=0x1000 fsts=0x2 fault_addr=0x1000 frcd=0x... reason=0x6 bme_disabled=1 te_disabled=1 fault_cleared=1
WOLFOS_QEMU_IOMMU_TIMEOUT_RECOVERY_OK injected=zero_budget te=0 bme=0
{DETACHED_LINE}
{RETIRED_LINE}
{IR_ENABLE_LINE}
{smoke.IR_REFUSED}
{smoke.IR_MSI_REMAPPED}
{smoke.IR_MSI_BLOCKED}
{smoke.IR_MSI_SID_BLOCKED}
{IR_MSI_RESTORED_LINE}
{IOAPIC}
{UNDER_IR}
{smoke.IR_DISABLED}
{smoke.IR_NEGATIVES}
{smoke.SHUTDOWN}
"""

# The exact output a pre-stale-rejection build (PR #372 era) produced:
# every prior marker is present, but the revoked-translation hardware
# rejection evidence is absent. The gate must refuse this regression.
PR372_ERA_SERIAL = COMPLETE_SERIAL.replace(
    FAULT + "\n", "",
).replace(smoke.STALE_SUMMARY + "\n", "")


class TestIommuSmoke(unittest.TestCase):
    def run_with_serial(self, serial_text, returncode=33):
        """Run main() against a mocked QEMU that emits the given serial log."""
        with tempfile.TemporaryDirectory(prefix="wolfos-iommu-test-") as directory:
            iso = Path(directory) / "wolfos.iso"
            iso.touch()

            def fake_run(command, **kwargs):
                serial_argument = command[command.index("-serial") + 1]
                serial_log = Path(serial_argument[len("file:"):])
                serial_log.write_text(serial_text, encoding="utf-8")
                self.assertIn("intel-iommu,aw-bits=48,intremap=on,caching-mode=on", command)
                self.assertIn("edu", command)
                self.assertIn("isa-debug-exit", " ".join(command))
                return subprocess.CompletedProcess(command, returncode, stderr=b"")

            with patch.object(smoke.subprocess, "run", side_effect=fake_run):
                return smoke.main([str(iso)])

    def test_isolation_map_must_cover_every_function_and_permit_nothing(self):
        self.assertTrue(smoke.validate_isolation_map(COMPLETE_SERIAL))
        broken = [
            COMPLETE_SERIAL.replace(ISOLATION_SUMMARY, ""),
            COMPLETE_SERIAL.replace(ISOLATION_SUMMARY, ISOLATION_SUMMARY + "\n" + ISOLATION_SUMMARY),
            COMPLETE_SERIAL.replace("functions=4 named=4", "functions=5 named=5"),
            COMPLETE_SERIAL.replace("permits=0 dma=0", "permits=1 dma=0"),
            COMPLETE_SERIAL.replace("named=4 catch_all=0 unclaimed=0", "named=3 catch_all=0 unclaimed=1"),
            COMPLETE_SERIAL.replace("bdf=00:02.0 claim=endpoint", "bdf=00:03.0 claim=endpoint"),
            COMPLETE_SERIAL.replace("bdf=00:01.0 claim=endpoint", "bdf=00:00.0 claim=endpoint"),
            COMPLETE_SERIAL.replace("bdf=00:01.0 claim=endpoint unit=0xfed90000 group_complete=0 members=4 "
                                    "unit_verified=1 translating=0",
                                    "bdf=00:01.0 claim=endpoint unit=0xfed90000 group_complete=0 members=4 "
                                    "unit_verified=1 translating=1"),
            COMPLETE_SERIAL.replace("bdf=00:1f.0 claim=endpoint", "bdf=00:1f.0 claim=include_all"),
            COMPLETE_SERIAL.replace("evidence=000000 first_missing=remapping_table_valid permits=0\nWOLFOS_DMA_ISOLATION_MAP",
                                    "evidence=010000 first_missing=remapping_table_valid permits=0\nWOLFOS_DMA_ISOLATION_MAP"),
            COMPLETE_SERIAL + "WOLFOS_DMA_ISOLATION_ERROR permits_dma_at_boot\n",
            COMPLETE_SERIAL.replace(f"{smoke.DETECT}\n{ISOLATION_LINES}", f"{ISOLATION_LINES}\n{smoke.DETECT}"),
        ]
        for serial in broken:
            self.assertFalse(smoke.validate_isolation_map(serial))

    def test_dma_readiness_must_measure_each_mapped_function_once(self):
        self.assertTrue(smoke.validate_dma_readiness(COMPLETE_SERIAL))
        broken = [
            COMPLETE_SERIAL.replace(READINESS_LINE + "\n", ""),
            COMPLETE_SERIAL.replace(READINESS_LINE, READINESS_LINE + "\n" + READINESS_LINE),
            COMPLETE_SERIAL.replace(READINESS_LINE, READINESS_LINE.replace("functions=4", "functions=5")),
            COMPLETE_SERIAL.replace(READINESS_LINE, READINESS_LINE.replace("quiesced=2", "quiesced=3")),
            COMPLETE_SERIAL.replace(READINESS_LINE, READINESS_LINE.replace("phantom=0", "phantom=5")),
            COMPLETE_SERIAL.replace(READINESS_LINE, READINESS_LINE.replace(
                "groups_complete=0 groups_isolating=0", "groups_complete=1 groups_isolating=1")),
            COMPLETE_SERIAL.replace(READINESS_LINE, READINESS_LINE.replace("dma=0", "dma=1")),
            COMPLETE_SERIAL.replace(f"{ISOLATION_SUMMARY}\n{READINESS_LINE}", f"{READINESS_LINE}\n{ISOLATION_SUMMARY}"),
            COMPLETE_SERIAL + "WOLFOS_DMA_READINESS_ERROR rollback dma=0\n",
            COMPLETE_SERIAL + ("WOLFOS_DMA_GROUP_READINESS segment=0 unit=0xfed90000 lead=00:02.0 members=1 "
                               "hardware=refused reason=member_can_master dma=0\n"),
        ]
        for serial in broken:
            self.assertFalse(smoke.validate_dma_readiness(serial))

    def test_complete_proof_passes(self):
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL), 0)

    def test_stale_record_must_be_consumed_by_the_owner_bound_producer(self):
        self.assertTrue(smoke.validate_fault_drain(COMPLETE_SERIAL))
        forged = [
            COMPLETE_SERIAL.replace(DRAIN + "\n", ""),
            COMPLETE_SERIAL + DRAIN + "\n",
            COMPLETE_SERIAL.replace(DRAIN, "debug: " + DRAIN),
            COMPLETE_SERIAL.replace(DRAIN, DRAIN + " extra=1"),
            COMPLETE_SERIAL.replace(DRAIN, DRAIN.replace("sid=0x10", "sid=0x18")),
            COMPLETE_SERIAL.replace(DRAIN, DRAIN.replace("unit=0xfed90000", "unit=0xfed91000")),
            COMPLETE_SERIAL.replace(DRAIN, DRAIN.replace("faults=1", "faults=2")),
            COMPLETE_SERIAL.replace(DRAIN, DRAIN.replace("truncated=0", "truncated=1")),
            COMPLETE_SERIAL.replace(DRAIN, DRAIN.replace("bound=1", "bound=0")),
            COMPLETE_SERIAL.replace(DRAIN, DRAIN.replace("domain_named=0", "domain_named=1")),
            COMPLETE_SERIAL.replace(DRAIN, DRAIN.replace("read=1", "read=0")),
            COMPLETE_SERIAL.replace(DRAIN, DRAIN.replace("reason=0x6", "reason=0x2")),
            COMPLETE_SERIAL.replace(FAULT + "\n" + DRAIN, DRAIN + "\n" + FAULT),
            COMPLETE_SERIAL.replace(DRAIN + "\n", "").replace(
                smoke.STALE_SUMMARY, smoke.STALE_SUMMARY + "\n" + DRAIN),
        ]
        for output in forged:
            with self.subTest(output=output.splitlines()):
                self.assertFalse(smoke.validate_fault_drain(output))
                self.assertEqual(self.run_with_serial(output), 1)

    def test_pr372_output_without_stale_rejection_fails(self):
        self.assertEqual(self.run_with_serial(PR372_ERA_SERIAL), 1)

    def test_wrong_stale_fault_address_fails(self):
        # A write-side fault at the copy IOVA must not satisfy the
        # stale-translation read rejection evidence.
        forged = COMPLETE_SERIAL.replace("fault_addr=0x2000", "fault_addr=0x2040")
        self.assertEqual(self.run_with_serial(forged), 1)

    def test_missing_stale_summary_fails(self):
        forged = COMPLETE_SERIAL.replace(smoke.STALE_SUMMARY + "\n", "")
        self.assertEqual(self.run_with_serial(forged), 1)

    def test_missing_stale_detail_fails(self):
        forged = COMPLETE_SERIAL.replace(FAULT + "\n", "")
        self.assertEqual(self.run_with_serial(forged), 1)

    def test_reported_address_must_come_from_the_fault_record_line(self):
        wrong = FAULT.replace("fault_addr=0x2000", "fault_addr=0x2040")
        output = COMPLETE_SERIAL.replace(FAULT, wrong) + "diagnostic fault_addr=0x2000\n"
        self.assertFalse(smoke.validate_stale_fault(output))

    def test_raw_record_must_agree_with_the_decoded_fields(self):
        for original, replacement in (
            ("c0ffff0600000010", "c0ffff0700000010"),
            ("c0ffff0600000010", "80ffff0600000010"),
            ("c0ffff0600000010", "40ffff0600000010"),
            ("c0ffff0600000010", "c0ffff0600000018"),
            ("fsts=0x2", "fsts=0x3"),
            ("reason=0x6", "reason=0x5"),
            ("read_type=1", "read_type=0"),
        ):
            with self.subTest(replacement=replacement):
                output = COMPLETE_SERIAL.replace(FAULT, FAULT.replace(original, replacement))
                self.assertFalse(smoke.validate_stale_fault(output))

    def test_stale_fault_requester_must_match_the_programmed_endpoint(self):
        other = FAULT.replace("00000010 sid=0x10", "00000018 sid=0x18")
        self.assertFalse(smoke.validate_stale_fault(COMPLETE_SERIAL.replace(FAULT, other)))
        other_program = PROGRAM.replace("00:02.0", "00:03.0")
        self.assertFalse(smoke.validate_stale_fault(COMPLETE_SERIAL.replace(PROGRAM, other_program)))

    def test_misleading_or_duplicate_markers_fail(self):
        for output in (
            COMPLETE_SERIAL.replace(FAULT, "debug: " + FAULT),
            COMPLETE_SERIAL.replace(FAULT, FAULT + " extra=1"),
            COMPLETE_SERIAL.replace(smoke.STALE_SUMMARY, "debug: " + smoke.STALE_SUMMARY),
            COMPLETE_SERIAL + FAULT + "\n",
            COMPLETE_SERIAL + "debug: " + PROGRAM + "\n",
            COMPLETE_SERIAL + smoke.STALE_SUMMARY + "\n",
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_stale_fault(output))

    def test_fault_must_precede_cleanup_and_program_completion(self):
        output = COMPLETE_SERIAL.replace(FAULT, "").replace(PROGRAM, PROGRAM + "\n" + FAULT)
        self.assertFalse(smoke.validate_stale_fault(output))

    def test_failure_marker_overrides_otherwise_complete_serial(self):
        output = COMPLETE_SERIAL + "WOLFOS_QEMU_IOMMU_FAIL conflicting evidence\n"
        self.assertEqual(self.run_with_serial(output), 1)

    def test_boot_detection_must_confirm_the_unit_before_the_proof(self):
        self.assertTrue(smoke.validate_detection(COMPLETE_SERIAL))
        late = COMPLETE_SERIAL.replace(smoke.DETECT + "\n", "").replace(
            "WOLFOS_BOOT_OK\n", "WOLFOS_BOOT_OK\n" + smoke.DETECT + "\n")
        for output in (
            COMPLETE_SERIAL.replace(smoke.DETECT + "\n", ""),
            COMPLETE_SERIAL.replace(DETECT_UNIT_LINE + "\n", ""),
            late,
            COMPLETE_SERIAL.replace(DETECT_UNIT_LINE,
                                    DETECT_UNIT_LINE.replace("firmware_enabled=0", "firmware_enabled=1")),
            COMPLETE_SERIAL.replace(smoke.DETECT,
                                    smoke.DETECT.replace("ready=1 reason=ok", "ready=0 reason=unit_rejected")),
            COMPLETE_SERIAL + smoke.DETECT + "\n",
            COMPLETE_SERIAL.replace(DETECT_UNIT_LINE + "\n" + smoke.DETECT,
                                    smoke.DETECT + "\n" + DETECT_UNIT_LINE),
            *(COMPLETE_SERIAL.replace(DETECT_UNIT_LINE, DETECT_UNIT_LINE.replace(old, new))
              for old, new in (("base=0xfed90000", "base=0xfed91000"),
                               ("guest_width=48", "guest_width=39"),
                               ("interrupt_remapping=1", "interrupt_remapping=0"),
                               (" unmapped=1", ""))),
            COMPLETE_SERIAL + "WOLFOS_IOMMU_UNIT_REJECT index=1 backend=intel_vtd reason=x\n",
            COMPLETE_SERIAL + "WOLFOS_IOMMU_DETECT_ERROR mapping_rollback\n",
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_detection(output))
                self.assertEqual(self.run_with_serial(output), 1)

    def test_shutdown_proof_is_required_once_after_isolation(self):
        self.assertTrue(smoke.validate_shutdown(COMPLETE_SERIAL))
        isolation = next(line for line in COMPLETE_SERIAL.splitlines()
                         if line.startswith(smoke.ISOLATION))
        for output in (
            COMPLETE_SERIAL.replace(smoke.SHUTDOWN + "\n", ""),
            COMPLETE_SERIAL + smoke.SHUTDOWN + "\n",
            COMPLETE_SERIAL.replace(smoke.SHUTDOWN, smoke.SHUTDOWN.replace("root_live=0", "root_live=1")),
            COMPLETE_SERIAL.replace(smoke.SHUTDOWN, smoke.SHUTDOWN.replace("0xfed90000", "0xfed91000")),
            COMPLETE_SERIAL.replace(smoke.SHUTDOWN, "debug: " + smoke.SHUTDOWN),
            COMPLETE_SERIAL.replace(smoke.SHUTDOWN + "\n", "").replace(
                isolation, smoke.SHUTDOWN + "\n" + isolation),
            COMPLETE_SERIAL.replace(isolation, isolation.replace(" fault_cleared=1", "")),
            COMPLETE_SERIAL.replace(isolation, isolation.replace("fault_cleared=1", "fault_cleared=0")),
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_shutdown(output))
                self.assertEqual(self.run_with_serial(output), 1)

    def test_interrupt_remapping_proof_is_required_in_order(self):
        self.assertTrue(smoke.validate_interrupt_remapping(COMPLETE_SERIAL))
        lines = (IR_ENABLE_LINE, smoke.IR_REFUSED, smoke.IR_DISABLED, smoke.IR_NEGATIVES)
        outputs = [COMPLETE_SERIAL.replace(line + "\n", "") for line in lines]
        outputs += [COMPLETE_SERIAL + line + "\n" for line in lines]
        outputs += [
            COMPLETE_SERIAL.replace(IR_ENABLE_LINE, IR_ENABLE_LINE.replace("ires=1", "ires=0")),
            COMPLETE_SERIAL.replace(IR_ENABLE_LINE, IR_ENABLE_LINE.replace("gsts=0x47000000", "gsts=0x43000000")),
            COMPLETE_SERIAL.replace(IR_ENABLE_LINE, IR_ENABLE_LINE.replace("irta=0x6c007", "irta=0x6c00f")),
            COMPLETE_SERIAL.replace(IR_ENABLE_LINE, IR_ENABLE_LINE.replace("iqa=0x6d000", "iqa=0x6c000")),
            COMPLETE_SERIAL.replace(IR_ENABLE_LINE, IR_ENABLE_LINE.replace("iqh=0x20", "iqh=0x0")),
            COMPLETE_SERIAL.replace(IR_ENABLE_LINE, IR_ENABLE_LINE.replace("wait_status=1", "wait_status=0")),
            COMPLETE_SERIAL.replace(smoke.IR_DISABLED, smoke.IR_DISABLED.replace("ir_live=0", "ir_live=1")),
            COMPLETE_SERIAL.replace(smoke.IR_DISABLED, smoke.IR_DISABLED.replace("qies=0", "qies=1")),
            COMPLETE_SERIAL.replace(smoke.IR_NEGATIVES, smoke.IR_NEGATIVES.replace("DeviceMismatch", "Ok")),
            # Enable after the root shutdown proof, as before ADR-0166.
            COMPLETE_SERIAL.replace(IR_ENABLE_LINE + "\n", "").replace(
                smoke.SHUTDOWN, smoke.SHUTDOWN + "\n" + IR_ENABLE_LINE),
            # Root shutdown before IR is down.
            COMPLETE_SERIAL.replace(smoke.SHUTDOWN + "\n", "").replace(
                smoke.IR_DISABLED, smoke.SHUTDOWN + "\n" + smoke.IR_DISABLED),
            # IR enabled before the first domain was detached.
            COMPLETE_SERIAL.replace(IR_ENABLE_LINE + "\n", "").replace(
                DETACHED_LINE, IR_ENABLE_LINE + "\n" + DETACHED_LINE),
            # The translation-under-IR stage after IR went down.
            COMPLETE_SERIAL.replace(UNDER_IR + "\n", "").replace(
                smoke.IR_NEGATIVES, smoke.IR_NEGATIVES + "\n" + UNDER_IR),
            # Disable reported before the refusal.
            COMPLETE_SERIAL.replace(smoke.IR_REFUSED + "\n", "").replace(
                smoke.IR_DISABLED, smoke.IR_DISABLED + "\n" + smoke.IR_REFUSED),
        ]
        msi_lines = (smoke.IR_MSI_REMAPPED, smoke.IR_MSI_BLOCKED, smoke.IR_MSI_SID_BLOCKED,
                     IR_MSI_RESTORED_LINE)
        # Each MSI stage line is required, once, with exact fields.
        outputs += [COMPLETE_SERIAL.replace(line + "\n", "") for line in msi_lines]
        outputs += [COMPLETE_SERIAL + line + "\n" for line in msi_lines]
        outputs += [
            COMPLETE_SERIAL.replace(smoke.IR_MSI_REMAPPED, smoke.IR_MSI_REMAPPED.replace(old, new))
            for old, new in (("delivered=1", "delivered=0"), ("irr_latched=1", "irr_latched=0"),
                             ("sid=0x10", "sid=0x11"), ("msi_addr=0xfee000f8", "msi_addr=0xfee00000"),
                             ("irte_hi=0x40010", "irte_hi=0x10"), ("fsts=0x0", "fsts=0x2"),
                             ("eoi=1", "eoi=0"))
        ]
        outputs += [
            COMPLETE_SERIAL.replace(smoke.IR_MSI_BLOCKED, smoke.IR_MSI_BLOCKED.replace(old, new))
            for old, new in (("reason=0x22", "reason=0x26"), ("irr=0", "irr=1"),
                             ("delivered=0", "delivered=1"), ("fault_cleared=1", "fault_cleared=0"),
                             ("frcd_lo=0x7000000000000", "frcd_lo=0x0"))
        ]
        outputs += [
            COMPLETE_SERIAL.replace(smoke.IR_MSI_SID_BLOCKED, smoke.IR_MSI_SID_BLOCKED.replace(old, new))
            for old, new in (("reason=0x26", "reason=0x22"), ("irte_sid=0x11", "irte_sid=0x10"),
                             ("delivered=0", "delivered=1"))
        ]
        outputs += [
            COMPLETE_SERIAL.replace(IR_MSI_RESTORED_LINE, IR_MSI_RESTORED_LINE.replace(old, new))
            for old, new in (("svr_restored=0x1ff", "svr_restored=0xff"), ("msi=0", "msi=1"), ("bme=0", "bme=1"),
                             ("lapic_unmapped=1", "lapic_unmapped=0"), ("irte_present=0", "irte_present=1"))
        ]
        outputs += [
            # The MSI proof after IR was disabled, or blocked before remapped.
            COMPLETE_SERIAL.replace(smoke.IR_MSI_REMAPPED + "\n", "").replace(
                smoke.IR_DISABLED, smoke.IR_DISABLED + "\n" + smoke.IR_MSI_REMAPPED),
            COMPLETE_SERIAL.replace(smoke.IR_MSI_BLOCKED + "\n", "").replace(
                smoke.IR_MSI_REMAPPED, smoke.IR_MSI_BLOCKED + "\n" + smoke.IR_MSI_REMAPPED),
        ]
        for output in outputs:
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_interrupt_remapping(output))
                self.assertEqual(self.run_with_serial(output), 1)

    def test_ioapic_remapping_stage_is_required_in_order_with_exact_fields(self):
        self.assertTrue(smoke.validate_ioapic_remapping(COMPLETE_SERIAL))
        lines = (smoke.DMAR_IOAPIC_SCOPES,) + IOAPIC_LINES
        outputs = [COMPLETE_SERIAL.replace(line + "\n", "") for line in lines]
        outputs += [COMPLETE_SERIAL + line + "\n" for line in lines]
        edits = [
            (smoke.DMAR_IOAPIC_SCOPES, "count=1", "count=2"),
            (IOAPIC_ROUTE_LINE, "sid=0xff00", "sid=0xf8"),
            (IOAPIC_ROUTE_LINE, "source=dmar", "source=assumed"),
            (IOAPIC_ROUTE_LINE, "pins_masked=24", "pins_masked=23"),
            (IOAPIC_ROUTE_LINE, "rte_saved=0x10000", "rte_saved=0x0"),
            (IOAPIC_ROUTE_LINE, "gsi=4 ", "gsi=2 "),
            (smoke.IOAPIC_REMAPPED, "delivered=1", "delivered=0"),
            (smoke.IOAPIC_REMAPPED, "index=0x2a", "index=0x4"),
            (smoke.IOAPIC_REMAPPED, "irte_hi=0x4ff00", "irte_hi=0x4ff01"),
            (smoke.IOAPIC_REMAPPED, "rte=0x55000000000004", "rte=0x2a"),
            (smoke.IOAPIC_REMAPPED, "msi_addr=0xfee00550", "msi_addr=0xfee00000"),
            (smoke.IOAPIC_REMAPPED, "fsts=0x0", "fsts=0x2"),
            (IOAPIC_BLOCKED_LINE, "reason=0x22", "reason=0x26"),
            (IOAPIC_BLOCKED_LINE, "index=0x2a", "index=0x7"),
            (IOAPIC_BLOCKED_LINE, "frcd_lo=0x2a000000000000", "frcd_lo=0x7000000000000"),
            (IOAPIC_BLOCKED_LINE, "fault_sid=0xffff", "fault_sid=0xff00"),
            (IOAPIC_BLOCKED_LINE, "frcd_hi=0x800000220000ffff", "frcd_hi=0x80000022ffffffff"),
            (IOAPIC_BLOCKED_LINE, "delivered=0 ", "delivered=1 "),
            (IOAPIC_BLOCKED_LINE, "total_delivered=1", "total_delivered=2"),
            (IOAPIC_BLOCKED_LINE, "fault_cleared=1", "fault_cleared=0"),
            (IOAPIC_RESTORED_LINE, "rte=0x10000", "rte=0x0"),
            (IOAPIC_RESTORED_LINE, "irte_present=0", "irte_present=1"),
            (IOAPIC_RESTORED_LINE, "uart_ier=0", "uart_ier=2"),
            (IOAPIC_RESTORED_LINE, "ioapic_unmapped=1", "ioapic_unmapped=0"),
        ]
        for line, old, new in edits:
            self.assertIn(old, line)
            outputs.append(COMPLETE_SERIAL.replace(line, line.replace(old, new)))
        # An entry that was not masked before the stage, restored as it was.
        outputs.append(COMPLETE_SERIAL.replace(IOAPIC_ROUTE_LINE, IOAPIC_ROUTE_LINE.replace(
            "rte_saved=0x10000", "rte_saved=0x0")).replace(
            IOAPIC_RESTORED_LINE, IOAPIC_RESTORED_LINE.replace("rte=0x10000", "rte=0x0")))
        outputs += [
            # The stage before the EDU MSI stage, or after translation
            # under IR started, or blocked before remapped.
            COMPLETE_SERIAL.replace(IOAPIC + "\n", "").replace(
                smoke.IR_MSI_REMAPPED, IOAPIC + "\n" + smoke.IR_MSI_REMAPPED),
            COMPLETE_SERIAL.replace(IOAPIC + "\n", "").replace(
                smoke.TE_UNDER_IR, smoke.TE_UNDER_IR + "\n" + IOAPIC),
            COMPLETE_SERIAL.replace(IOAPIC_BLOCKED_LINE + "\n", "").replace(
                smoke.IOAPIC_REMAPPED, IOAPIC_BLOCKED_LINE + "\n" + smoke.IOAPIC_REMAPPED),
        ]
        # The read-only bits may differ; nothing else may.
        self.assertTrue(smoke.validate_ioapic_remapping(
            COMPLETE_SERIAL.replace(IOAPIC_RESTORED_LINE, IOAPIC_RESTORED_LINE.replace("rte=0x10000", "rte=0x15000"))))
        for output in outputs:
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_ioapic_remapping(output))
                self.assertEqual(self.run_with_serial(output), 1)

    def test_translation_under_ir_stage_is_required_in_order_with_exact_fields(self):
        self.assertTrue(smoke.validate_translation_under_ir(COMPLETE_SERIAL))
        outputs = [COMPLETE_SERIAL.replace(line + "\n", "") for line in UNDER_IR_LINES]
        outputs += [COMPLETE_SERIAL + line + "\n" for line in UNDER_IR_LINES]
        # Each adjacent pair swapped.
        for first, second in zip(UNDER_IR_LINES, UNDER_IR_LINES[1:]):
            outputs.append(COMPLETE_SERIAL.replace(first + "\n" + second, second + "\n" + first))
        changes = [
            (smoke.QI_ATTACH_LINE, "queued=1", "queued=0"),
            (smoke.QI_ATTACH_LINE, "gsts=0x47000000", "gsts=0x40000000"),
            (smoke.QI_ATTACH_LINE, "unit=0xfed90000", "unit=0xfed91000"),
            (smoke.TE_UNDER_IR, "gsts=0xc7000000", "gsts=0xc0000000"),
            (smoke.TE_UNDER_IR, "ires=1", "ires=0"),
            (smoke.QI_COPY, "data_verified=1", "data_verified=0"),
            (smoke.QI_IOTLB, "queued=1", "queued=0"),
            (smoke.QI_IOTLB, "revoke=domain", "revoke=global"),
            (smoke.QI_IOTLB, "caller_asserted=0", "caller_asserted=1"),
            (smoke.QI_IOTLB, "revoke_drain=rw", "revoke_drain=none"),
            (QI_STALE_LINE, "fault_addr=0x2000", "fault_addr=0x3000"),
            (QI_STALE_LINE, "frcd=0xc0ffff0600000010", "frcd=0xc0ffff0600000011"),
            (QI_STALE_LINE, "frcd=0xc0ffff0600000010", "frcd=0x80ffff0600000010"),
            (QI_STALE_LINE, "frcd=0xc0ffff0600000010", "frcd=0xc0ffff0500000010"),
            (QI_STALE_LINE, "fsts=0x2", "fsts=0x3"),
            (QI_STALE_LINE, "stale_write_blocked=1", "stale_write_blocked=0"),
            (QI_DETACHED_LINE, "reason=0x2", "reason=0x6"),
            (QI_DETACHED_LINE, "fsts=0x2", "fsts=0x0"),
            (QI_DETACHED_LINE, "queued=1", "queued=0"),
            (QI_DETACHED_LINE, "fault_cleared=1", "fault_cleared=0"),
            (QI_DETACHED_LINE, "context_cache=device", "context_cache=global"),
            (smoke.QI_RETIRED, "released_only_after_detach=1", "released_only_after_detach=0"),
            (smoke.QI_RETIRED, "reused=1", "reused=0"),
            (smoke.QI_RETIRED, "table_frames_released=4", "table_frames_released=3"),
            (smoke.TE_OFF_LINE, "gsts=0x47000000", "gsts=0x41000000"),
            (smoke.TE_OFF_LINE, "ires=1", "ires=0"),
            (smoke.TE_OFF_LINE, "target_released=1", "target_released=0"),
        ]
        outputs += [COMPLETE_SERIAL.replace(line, line.replace(old, new)) for line, old, new in changes]
        for output in outputs:
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_translation_under_ir(output)
                                 and smoke.validate_interrupt_remapping(output))
                self.assertEqual(self.run_with_serial(output), 1)

    def test_mcfg_must_parse_with_a_segment_zero_region(self):
        self.assertTrue(smoke.validate_mcfg(COMPLETE_SERIAL))
        region = "WOLFOS_ACPI_MCFG_REGION segment=0 buses=0-255 base=0xb0000000 mapped=0"
        summary = "WOLFOS_ACPI_MCFG_OK regions=1 host_bridge_window=0xb0000000 mapped=0 ecam=0"
        for output in (
            COMPLETE_SERIAL.replace(summary + "\n", ""),
            COMPLETE_SERIAL.replace(region + "\n", ""),
            COMPLETE_SERIAL + summary + "\n",
            COMPLETE_SERIAL.replace(summary, summary.replace("0xb0000000", "0xb0100000")),
            COMPLETE_SERIAL.replace(summary, summary.replace("mapped=0", "mapped=1")),
            COMPLETE_SERIAL.replace(region, region.replace("segment=0", "segment=1")),
            COMPLETE_SERIAL.replace(region, region.replace("buses=0-", "buses=1-")),
            COMPLETE_SERIAL.replace(summary, summary.replace("regions=1", "regions=2")),
            COMPLETE_SERIAL + "WOLFOS_ACPI_MCFG status=duplicate ecam=0\n",
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_mcfg(output))
                self.assertEqual(self.run_with_serial(output), 1)

    def test_ecam_must_be_checked_against_owned_registers_first(self):
        self.assertTrue(smoke.validate_mcfg_ownership(COMPLETE_SERIAL, 1))
        owned = "WOLFOS_ACPI_MCFG_OWNERSHIP status=clear windows=4 iommu_units=1 hpet_blocks=1 tpm=none"
        probe = next(line for line in COMPLETE_SERIAL.splitlines() if line.startswith("WOLFOS_ECAM_PROBE"))
        for output in (
            COMPLETE_SERIAL.replace(owned + "\n", ""),
            COMPLETE_SERIAL + owned + "\n",
            COMPLETE_SERIAL.replace(owned + "\n", "").replace(probe, probe + "\n" + owned),
            COMPLETE_SERIAL.replace(owned, owned.replace("windows=4", "windows=3")),
            COMPLETE_SERIAL.replace(owned, owned.replace("hpet_blocks=1", "hpet_blocks=0")),
            COMPLETE_SERIAL.replace(owned, owned.replace("hpet_blocks=1", "hpet_blocks=2")),
            COMPLETE_SERIAL.replace(owned, owned.replace(" hpet_blocks=1", "")),
            COMPLETE_SERIAL.replace(owned, owned.replace("tpm=none", "tpm=fifo")),
            COMPLETE_SERIAL.replace(owned, owned.replace("tpm=none", "tpm=unlisted")),
            COMPLETE_SERIAL.replace(owned, owned.replace(" tpm=none", "")),
            COMPLETE_SERIAL.replace(owned, owned.replace("iommu_units=1", "iommu_units=0")),
            COMPLETE_SERIAL.replace(owned, "WOLFOS_ACPI_MCFG_OWNERSHIP status=unknown reason=unrecorded_owner ecam=0"),
            COMPLETE_SERIAL.replace(owned, "WOLFOS_ACPI_MCFG_OWNERSHIP status=conflict segment=0 base=0xb0000000 window=0xb0000000+0x1000 ecam=0"),
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_mcfg_ownership(output, 1))
                self.assertEqual(self.run_with_serial(output), 1)

    def test_ecam_probe_must_agree_with_legacy_config_reads(self):
        self.assertTrue(smoke.validate_ecam_probe(COMPLETE_SERIAL))
        probe = ("WOLFOS_ECAM_PROBE bdf=0000:00:00.0 id=0x29c08086 class_rev=0x06000000"
                 " legacy_id=0x29c08086 legacy_class_rev=0x06000000 match=1"
                 " ext_header=0x00000000 readonly=1 unmapped=1")
        refused = "WOLFOS_ECAM_PROBE status=refused reason=CacheableAlias unmapped=1"
        for output in (
            COMPLETE_SERIAL.replace(probe + "\n", ""),
            COMPLETE_SERIAL + probe + "\n",
            COMPLETE_SERIAL.replace(probe, refused),
            COMPLETE_SERIAL.replace(probe, probe.replace("match=1", "match=0")),
            COMPLETE_SERIAL.replace(probe, probe.replace(" id=0x29c08086", " id=0x29c18086")),
            COMPLETE_SERIAL.replace(probe, probe.replace("class_rev=0x06000000 legacy", "class_rev=0x06000001 legacy")),
            COMPLETE_SERIAL.replace(probe, probe.replace("unmapped=1", "unmapped=0")),
            COMPLETE_SERIAL.replace(probe, probe.replace("readonly=1", "readonly=0")),
            COMPLETE_SERIAL.replace(probe, probe.replace("29c08086", "ffffffff")),
            COMPLETE_SERIAL.replace(probe, probe.replace("29c08086", "29c0ffff")),
            COMPLETE_SERIAL + "WOLFOS_ECAM_PROBE_ERROR mapping_rollback\n",
        ):
            with self.subTest(output=output):
                self.assertFalse(smoke.validate_ecam_probe(output))
                self.assertEqual(self.run_with_serial(output), 1)

    def test_invalidation_completion_must_carry_sealed_flush_evidence(self):
        # A build that completes invalidations on the caller's word prints
        # no evidence line, or one that admits caller assertion.
        self.assertEqual(self.run_with_serial(
            COMPLETE_SERIAL.replace(IOTLB_EVIDENCE_LINE + "\n", "")), 1)
        for bad in (
            IOTLB_EVIDENCE_LINE.replace("caller_asserted=0", "caller_asserted=1"),
            IOTLB_EVIDENCE_LINE.replace("revoke_drain=rw", "revoke_drain=w"),
            IOTLB_EVIDENCE_LINE.replace("publish_drain=rw", "publish_drain=none"),
            IOTLB_EVIDENCE_LINE.replace(" publish_drain=rw revoke_drain=rw", ""),
            IOTLB_EVIDENCE_LINE.replace("sealed=1", "sealed=0"),
            IOTLB_EVIDENCE_LINE.replace("publish=domain", "publish=page"),
            IOTLB_EVIDENCE_LINE.replace("revoke=domain", "revoke=none"),
            IOTLB_EVIDENCE_LINE.replace("domain=1 ", "domain=2 "),
            # ADR-0141: a flush on some other unit is not evidence.
            IOTLB_EVIDENCE_LINE.replace("unit=0xfed90000", "unit=0xfed91000"),
            IOTLB_EVIDENCE_LINE.replace("unit=0xfed90000 ", ""),
            IOTLB_EVIDENCE_LINE + " extra=1",
        ):
            with self.subTest(bad=bad):
                self.assertEqual(self.run_with_serial(
                    COMPLETE_SERIAL.replace(IOTLB_EVIDENCE_LINE, bad)), 1)
        # Duplicated, or printed after the stale fault it must precede.
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL.replace(
            IOTLB_EVIDENCE_LINE, IOTLB_EVIDENCE_LINE + "\n" + IOTLB_EVIDENCE_LINE)), 1)
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL.replace(
            IOTLB_EVIDENCE_LINE + "\n" + FAULT, FAULT + "\n" + IOTLB_EVIDENCE_LINE)), 1)

    def test_domain_id_must_be_retired_once_after_the_revocation(self):
        self.assertEqual(self.run_with_serial(
            COMPLETE_SERIAL.replace(RETIRED_LINE + "\n", "")), 1)
        for bad in (
            RETIRED_LINE.replace("outstanding=0", "outstanding=1"),
            RETIRED_LINE.replace("released=1 ", "released=0 "),
            RETIRED_LINE.replace("unit=0xfed90000", "unit=0xfed91000"),
            RETIRED_LINE.replace("released_only_after_revoke=1", "released_only_after_revoke=0"),
            RETIRED_LINE.replace(" released_only_after_detach=1", ""),
            RETIRED_LINE.replace("table_frames_released=4", "table_frames_released=3"),
            RETIRED_LINE.replace(" table_frames_released=4", ""),
            RETIRED_LINE + " extra=1",
        ):
            with self.subTest(bad=bad):
                self.assertEqual(self.run_with_serial(
                    COMPLETE_SERIAL.replace(RETIRED_LINE, bad)), 1)
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL.replace(
            RETIRED_LINE, RETIRED_LINE + "\n" + RETIRED_LINE)), 1)
        # Retired before the stale-translation proof: out of order.
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL.replace(
            RETIRED_LINE + "\n", "").replace(FAULT, RETIRED_LINE + "\n" + FAULT)), 1)

    def test_domain_id_must_be_released_only_after_its_device_was_detached(self):
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL), 0)
        self.assertEqual(self.run_with_serial(
            COMPLETE_SERIAL.replace(DETACHED_LINE + "\n", "")), 1)
        for bad in (
            DETACHED_LINE.replace("reason=0x2", "reason=0x6"),
            DETACHED_LINE.replace("context_not_present=1", "context_not_present=0"),
            DETACHED_LINE.replace("context_cache=device", "context_cache=global"),
            DETACHED_LINE.replace("iotlb=domain", "iotlb=page"),
            DETACHED_LINE.replace("sealed=1", "sealed=0"),
            DETACHED_LINE.replace("fault_addr=0x2000", "fault_addr=0x1000"),
            DETACHED_LINE.replace("fsts=0x2", "fsts=0x3"),
            DETACHED_LINE.replace("fsts=0x2", "fsts=0x0"),
            DETACHED_LINE.replace("unit=0xfed90000", "unit=0xfed91000"),
            DETACHED_LINE.replace("te=0", "te=1"),
            DETACHED_LINE + " extra=1",
        ):
            with self.subTest(bad=bad):
                self.assertEqual(self.run_with_serial(
                    COMPLETE_SERIAL.replace(DETACHED_LINE, bad)), 1)
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL.replace(
            DETACHED_LINE, DETACHED_LINE + "\n" + DETACHED_LINE)), 1)
        # Released before the detach, or detached before the isolation
        # stage that still needs the device's context entry.
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL.replace(
            DETACHED_LINE + "\n" + RETIRED_LINE, RETIRED_LINE + "\n" + DETACHED_LINE)), 1)
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL.replace(
            DETACHED_LINE + "\n", "").replace(PROGRAM, DETACHED_LINE + "\n" + PROGRAM)), 1)

    def test_dma_domain_endpoint_must_come_from_the_dmar_resolution(self):
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL), 0)
        self.assertEqual(self.run_with_serial(
            COMPLETE_SERIAL.replace(ENDPOINT_LINE + "\n", "")), 1)
        for bad in (
            ENDPOINT_LINE.replace("claim=endpoint", "claim=include_all"),
            ENDPOINT_LINE.replace("source=dmar", "source=caller"),
            ENDPOINT_LINE.replace("unit=0xfed90000", "unit=0xfed91000"),
            ENDPOINT_LINE.replace("device=0000:00:02.0", "device=0000:00:03.0"),
            ENDPOINT_LINE + " extra=1",
        ):
            with self.subTest(bad=bad):
                self.assertEqual(self.run_with_serial(
                    COMPLETE_SERIAL.replace(ENDPOINT_LINE, bad)), 1)
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL.replace(
            ENDPOINT_LINE, ENDPOINT_LINE + "\n" + ENDPOINT_LINE)), 1)
        # Resolved only after DMA or hardware programming was reported.
        for later in (IOTLB_EVIDENCE_LINE, FAULT, PROGRAM):
            with self.subTest(after=later):
                moved = COMPLETE_SERIAL.replace(ENDPOINT_LINE + "\n", "").replace(
                    later, later + "\n" + ENDPOINT_LINE)
                self.assertEqual(self.run_with_serial(moved), 1)

    def test_global_escalation_is_accepted_as_flush_evidence(self):
        line = IOTLB_EVIDENCE_LINE.replace("publish=domain revoke=domain",
                                           "publish=global revoke=global")
        self.assertEqual(self.run_with_serial(
            COMPLETE_SERIAL.replace(IOTLB_EVIDENCE_LINE, line)), 0)

    def test_table_frames_must_be_identified_once_before_programming(self):
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL.replace(FRAMES_LINE + "\n", "")), 1)
        self.assertEqual(self.run_with_serial(
            COMPLETE_SERIAL.replace(FRAMES_LINE, FRAMES_LINE + "\n" + FRAMES_LINE)), 1)
        # After the first hardware line.
        moved = COMPLETE_SERIAL.replace(FRAMES_LINE + "\n", "").replace(
            PROGRAM, PROGRAM + "\n" + FRAMES_LINE)
        self.assertEqual(self.run_with_serial(moved), 1)
        # Other frames than the ones programmed, and every changed field.
        for old, new in (("root=0x65000", "root=0x67000"), ("context=0x66000", "context=0x65000"),
                         ("table_pages=4", "table_pages=3"), ("source=pmm", "source=caller"),
                         ("wrong_frame=refused", "wrong_frame=accepted"),
                         ("freed=refused", "freed=accepted")):
            self.assertEqual(self.run_with_serial(
                COMPLETE_SERIAL.replace(FRAMES_LINE, FRAMES_LINE.replace(old, new))), 1, new)
        self.assertEqual(self.run_with_serial(
            COMPLETE_SERIAL.replace(FRAMES_LINE, FRAMES_LINE + " extra=1")), 1)

    def test_register_readback_is_required_once_before_the_unit_registers(self):
        self.assertTrue(smoke.validate_register_readback(COMPLETE_SERIAL))
        # Firmware may leave decode off; the stage turns it on itself.
        off = COMPLETE_SERIAL.replace("decode_on_entry=1", "decode_on_entry=0")
        self.assertEqual(self.run_with_serial(off), 0)
        self.assertNotEqual(self.run_with_serial(COMPLETE_SERIAL.replace(READBACK_LINE + "\n", "")), 0)
        for field in ("decode_off_refused", "matched", "mismatch_refused",
                      "foreign_window_refused", "overlong_refused", "command_restored"):
            broken = COMPLETE_SERIAL.replace(f"{field}=1", f"{field}=0")
            self.assertNotEqual(self.run_with_serial(broken), 0, field)
        for reads in ("0", "2", "6"):
            broken = COMPLETE_SERIAL.replace("mmio_reads=4", f"mmio_reads={reads}")
            self.assertNotEqual(self.run_with_serial(broken), 0, reads)
        other = COMPLETE_SERIAL.replace("edu=00:02.0 reader=", "edu=00:03.0 reader=")
        self.assertNotEqual(self.run_with_serial(other), 0)
        twice = COMPLETE_SERIAL.replace(READBACK_LINE, READBACK_LINE + "\n" + READBACK_LINE)
        self.assertNotEqual(self.run_with_serial(twice), 0)
        late = COMPLETE_SERIAL.replace(READBACK_LINE + "\n", "").replace(
            "WOLFOS_BOOT_OK", "WOLFOS_BOOT_OK\n" + READBACK_LINE)
        self.assertNotEqual(self.run_with_serial(late), 0)
        # The smoke-only reader is not the kernel's BAR window.
        smoke_reader = COMPLETE_SERIAL.replace("reader=bar_window", "reader=mapped_slot")
        self.assertNotEqual(self.run_with_serial(smoke_reader), 0)
        trailing = COMPLETE_SERIAL.replace(READBACK_LINE, READBACK_LINE + " extra=1")
        self.assertNotEqual(self.run_with_serial(trailing), 0)

    def test_function_presence_is_required_once_between_readback_and_unit_registers(self):
        self.assertTrue(smoke.validate_function_presence(COMPLETE_SERIAL))
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL), 0)
        self.assertNotEqual(self.run_with_serial(COMPLETE_SERIAL.replace(PRESENCE_LINE + "\n", "")), 0)
        for field, wrong in (("admitted=present", "admitted=changed"),
                             ("admitted=present", "admitted=absent"),
                             ("other_identity=changed", "other_identity=present"),
                             ("other_identity=changed", "other_identity=absent"),
                             ("vacant_result=absent", "vacant_result=present"),
                             ("vacant_result=absent", "vacant_result=changed"),
                             ("edu=00:02.0 admitted", "edu=00:04.0 admitted"),
                             ("vacant=00:03.0", "vacant=00:02.0")):
            broken = COMPLETE_SERIAL.replace(PRESENCE_LINE, PRESENCE_LINE.replace(field, wrong))
            self.assertNotEqual(self.run_with_serial(broken), 0, wrong)
        twice = COMPLETE_SERIAL.replace(PRESENCE_LINE, PRESENCE_LINE + "\n" + PRESENCE_LINE)
        self.assertNotEqual(self.run_with_serial(twice), 0)
        early = COMPLETE_SERIAL.replace(PRESENCE_LINE + "\n", "").replace(
            READBACK_LINE, PRESENCE_LINE + "\n" + READBACK_LINE)
        self.assertNotEqual(self.run_with_serial(early), 0)
        late = COMPLETE_SERIAL.replace(PRESENCE_LINE + "\n", "").replace(
            "WOLFOS_BOOT_OK", "WOLFOS_BOOT_OK\n" + PRESENCE_LINE)
        self.assertNotEqual(self.run_with_serial(late), 0)
        trailing = COMPLETE_SERIAL.replace(PRESENCE_LINE, PRESENCE_LINE + " extra=1")
        self.assertNotEqual(self.run_with_serial(trailing), 0)

    def test_wrong_debug_exit_code_fails(self):
        self.assertEqual(self.run_with_serial(COMPLETE_SERIAL, returncode=1), 1)

    def test_missing_iso_is_usage_error(self):
        self.assertEqual(smoke.main([]), 2)
        self.assertEqual(smoke.main([sys.argv[0], "extra"]), 2)


if __name__ == "__main__":
    unittest.main()
