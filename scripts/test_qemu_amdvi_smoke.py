import contextlib
import io
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import qemu_amdvi_smoke as smoke


class TestAmdViSmoke(unittest.TestCase):
    @patch.object(smoke.subprocess, "run")
    def test_property_help_filters_device_names_and_builds_one_argument(self, run):
        run.return_value = subprocess.CompletedProcess([], 0, stdout=(
            "amd-iommu options:\n"
            "  device-iotlb=<bool> - on/off\n"
            "amd-iommu.intremap=<OnOffAuto> - on/off/auto\n"
            "  intremap=on|off\n"
            "    pt=<bool>\n"
            "other-device.dma-remap=<bool>\n"
        ))
        props = smoke.get_qemu_amd_iommu_props()
        self.assertEqual(props, ["device-iotlb", "intremap", "pt"])
        self.assertEqual(smoke.build_amd_iommu_device_args(props), ["amd-iommu,intremap=on"])

    @patch.object(smoke.subprocess, "run", side_effect=subprocess.CalledProcessError(1, "qemu"))
    def test_failed_property_help_uses_no_optional_properties(self, run):
        self.assertEqual(smoke.build_amd_iommu_device_args(smoke.get_qemu_amd_iommu_props()),
                         ["amd-iommu"])
        self.assertTrue(run.call_args.kwargs["check"])

    def test_boot_errors_preserve_serial_and_report_qemu_stderr(self):
        for timed_out in (False, True):
            with self.subTest(timed_out=timed_out), tempfile.TemporaryDirectory() as directory:
                iso = Path(directory) / "wolfos.iso"
                iso.touch()
                serial_log = Path(directory) / "serial.log"

                def run(command, **kwargs):
                    self.assertIn(f"file:{serial_log}", command)
                    self.assertTrue(kwargs["text"])
                    serial_log.write_text("last guest marker\n")
                    if timed_out:
                        raise subprocess.TimeoutExpired(command, kwargs["timeout"],
                                                        stderr=b"qemu timeout diagnostic\n")
                    return subprocess.CompletedProcess(command, 1, stderr="qemu exit diagnostic\n")

                stdout, stderr = io.StringIO(), io.StringIO()
                with (patch.object(smoke, "get_qemu_version", return_value="test QEMU"),
                      patch.object(smoke, "get_qemu_amd_iommu_props", return_value=[]),
                      patch.object(smoke.subprocess, "run", side_effect=run),
                      contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr)):
                    self.assertEqual(smoke.main([str(iso), "--serial-log", str(serial_log)]), 1)

                self.assertEqual(serial_log.read_text(), "last guest marker\n")
                self.assertIn("last guest marker", stdout.getvalue())
                self.assertNotIn("PASS:", stdout.getvalue())
                diagnostic = "qemu timeout diagnostic" if timed_out else "qemu exit diagnostic"
                self.assertIn(diagnostic, stderr.getvalue())

    UNIT = (f"{smoke.DETECT_UNIT}base=0xfed80000 efr=0x29d3 host_levels=6 firmware_enabled=0 "
            "readonly=1 uc=1 unmapped=1")
    ENDPOINT = ("WOLFOS_QEMU_AMDVI_ENDPOINT_RESOLVED device=0000:00:03.0 unit=0xfed80000 "
                "claim=specific source=ivrs")
    MSI_REMAPPED = ("WOLFOS_QEMU_AMDVI_MSI_REMAPPED iv=1 intctl=remap table=0x7e5b000 len_field=8 "
                    "index=0x62 irte=0x610001 msi_addr=0xfee00000 msi_data=0x62 vector=0x61 "
                    "apic_id=0 delivered=1 completion_wait=1")
    MSI_RESTORED = ("WOLFOS_QEMU_AMDVI_MSI_RESTORED msi=0 bme=0 dte_interrupt_table=blocking irte=0 "
                    "audit_blocking=255 audit_own=0 audit_untranslated=1 "
                    "svr_saved=0x1ff svr_restored=0x1ff pic_restored=1 lapic_unmapped=1")
    DEFAULT_BLOCK = ("WOLFOS_QEMU_AMDVI_INTERRUPT_DEFAULT_BLOCK table=0x7e5c000 len_field=9 "
                     "entries=512 zeroed=1 covered=256 blocking=255 own=0 untranslated=1 "
                     "edu_on_blocking=1 before_enable=1")
    MSI_DEFAULT_BLOCKED = ("WOLFOS_QEMU_AMDVI_MSI_DEFAULT_BLOCKED iv=1 intctl=remap table=0x7e5c000 "
                           "len_field=9 msi_addr=0xfee00000 msi_data=0x61 irte=0x0 irr=0 delivered=0")
    IOAPIC_ROUTE = ("WOLFOS_QEMU_AMDVI_IOAPIC_ROUTE isa_irq=4 gsi=4 flags=0x0 ioapic_id=0 "
                    "base=0xfec00000 gsi_base=0 pin=4 entries=24 device_id=0xa0 active_low=0 "
                    "level=0 pins_masked=24 rte_saved=0x10000")
    IOAPIC_REMAPPED = ("WOLFOS_QEMU_AMDVI_IOAPIC_REMAPPED iv=1 intctl=remap table=0x7e5a000 "
                       "len_field=8 pin=4 index=0x4 irte=0x610001 rte=0x4 msi_data=0x4 "
                       "vector=0x61 apic_id=0 delivered=1 completion_wait=1")
    IOAPIC_RESTORED = ("WOLFOS_QEMU_AMDVI_IOAPIC_RESTORED rte=0x10000 pins_masked=24 uart_ier=0 "
                       "dte_interrupt_table=untranslated irte=0 audit_blocking=255 audit_own=0 "
                       "audit_untranslated=1 svr_restored=1 pic_restored=1 lapic_unmapped=1 "
                       "ioapic_unmapped=1")
    FAULT_DRAIN = ("WOLFOS_QEMU_AMDVI_FAULT_DRAIN bound=1 faults=0 other=0 overflowed=0 "
                   "truncated=0 head=0x0")
    # Serial order of a real run: detection and endpoint, the proof, the
    # detach and id release, then the unit's shutdown proof and frames.
    ISOLATION_ENTRY = ("WOLFOS_DMA_ISOLATION bdf=00:03.0 claim=specific unit=0xfed80000 "
                       "group_complete=0 members=6 unit_verified=1 translating=0 ir=0 "
                       "evidence=000000 first_missing=remapping_table_valid permits=0")
    ISOLATION_MAP = ("WOLFOS_DMA_ISOLATION_MAP backend=amd_vi functions=1 named=1 catch_all=0 "
                     "unclaimed=0 refused=0 group_complete=0 unit_unverified=0 translating=0 "
                     "ir=0 attached=0 permits=0 dma=0")
    READINESS = ("WOLFOS_DMA_READINESS functions=1 quiesced=0 bus_master=1 interrupts_unmasked=0 "
                 "pending=0 unreadable=0 phantom=0 aliases_unreadable=0 groups_complete=0 "
                 "groups_isolating=0 groups_refused=0 dma=0")
    COMPLETE = [smoke.IVRS_SPECIAL, smoke.IOAPIC_SOURCES,
                ENDPOINT, UNIT, smoke.DETECT, ISOLATION_ENTRY, ISOLATION_MAP, READINESS,
                "WOLFOS_ACPI_IVRS_OK sample",
                "WOLFOS_QEMU_AMDVI_REGS sample",
                smoke.DEFAULT_DENY,
                DEFAULT_BLOCK, smoke.INTERRUPT_EXEMPT,
                "WOLFOS_QEMU_AMDVI_RING sample",
                "WOLFOS_QEMU_AMDVI_AUTHORIZED_DMA_OK sample",
                smoke.DOMAIN_PUBLISHED, smoke.STALE_HAZARD, smoke.DOMAIN_REVOKED,
                smoke.DOMAIN_LEDGER, smoke.STALE_REJECT,
                FAULT_DRAIN,
                "WOLFOS_QEMU_AMDVI_EVENT_LOG sample",
                MSI_DEFAULT_BLOCKED,
                "WOLFOS_QEMU_AMDVI_SUBMIT command=invalidate_device_table completion_wait=1 tail=0x60",
                "WOLFOS_QEMU_AMDVI_SUBMIT command=invalidate_interrupt_table completion_wait=1 tail=0x80",
                MSI_REMAPPED,
                "WOLFOS_QEMU_AMDVI_SUBMIT command=invalidate_interrupt_table completion_wait=1 tail=0xa0",
                smoke.MSI_BLOCKED,
                "WOLFOS_QEMU_AMDVI_SUBMIT command=invalidate_device_table completion_wait=1 tail=0xc0",
                "WOLFOS_QEMU_AMDVI_SUBMIT command=invalidate_interrupt_table completion_wait=1 tail=0xe0",
                MSI_RESTORED,
                IOAPIC_ROUTE,
                "WOLFOS_QEMU_AMDVI_SUBMIT command=invalidate_device_table completion_wait=1 tail=0x100",
                "WOLFOS_QEMU_AMDVI_SUBMIT command=invalidate_interrupt_table completion_wait=1 tail=0x120",
                IOAPIC_REMAPPED,
                "WOLFOS_QEMU_AMDVI_SUBMIT command=invalidate_interrupt_table completion_wait=1 tail=0x140",
                smoke.IOAPIC_BLOCKED,
                "WOLFOS_QEMU_AMDVI_SUBMIT command=invalidate_device_table completion_wait=1 tail=0x160",
                "WOLFOS_QEMU_AMDVI_SUBMIT command=invalidate_interrupt_table completion_wait=1 tail=0x180",
                IOAPIC_RESTORED,
                smoke.DOMAIN_DETACHED, smoke.DOMAIN_RETIRED,
                smoke.SHUTDOWN_VERIFIED, smoke.FRAMES_RELEASED,
                "WOLFOS_QEMU_AMDVI_REVOKE_OK sample",
                smoke.SUCCESS, smoke.PCI_SAFE, smoke.FAIL_CLOSED_POLICY]

    def run_with_serial(self, lines, exit_code=None):
        with tempfile.TemporaryDirectory() as directory:
            iso = Path(directory) / "wolfos.iso"
            iso.touch()
            serial_log = Path(directory) / "serial.log"

            def run(command, **kwargs):
                serial_log.write_text("\n".join(lines) + "\n")
                return subprocess.CompletedProcess(
                    command, smoke.ISA_DEBUG_EXIT_SUCCESS if exit_code is None else exit_code,
                    stderr="")

            with (patch.object(smoke, "get_qemu_version", return_value="test QEMU"),
                  patch.object(smoke, "get_qemu_amd_iommu_props", return_value=[]),
                  patch.object(smoke.subprocess, "run", side_effect=run),
                  contextlib.redirect_stdout(io.StringIO())):
                return smoke.main([str(iso), "--serial-log", str(serial_log)])

    def test_isolation_map_refuses_translation_permits_and_foreign_units(self):
        self.assertTrue(smoke.validate_isolation_map("\n".join(self.COMPLETE)))
        for old, new in [
            ("translating=0 ir=0 evidence", "translating=1 ir=0 evidence"),
            ("unit=0xfed80000 group", "unit=0xfed90000 group"),
            ("functions=1 named=1", "functions=2 named=2"),
            ("refused=0 group", "refused=1 group"),
            ("permits=0 dma=0", "permits=1 dma=0"),
            ("claim=specific", "claim=refused"),
            ("evidence=000000", "evidence=010000"),
        ]:
            lines = [line.replace(old, new) for line in self.COMPLETE]
            self.assertFalse(smoke.validate_isolation_map("\n".join(lines)), old)

    def test_dma_readiness_measures_every_mapped_function_once_and_permits_nothing(self):
        self.assertTrue(smoke.validate_dma_readiness("\n".join(self.COMPLETE)))
        # Any device state is a measurement; only the counts must agree.
        quiet = self.READINESS.replace("quiesced=0 bus_master=1", "quiesced=1 bus_master=0")
        self.assertTrue(smoke.validate_dma_readiness(
            "\n".join(quiet if line == self.READINESS else line for line in self.COMPLETE)))
        for old, new in [
            ("functions=1 quiesced", "functions=2 quiesced"),
            ("bus_master=1 interrupts", "bus_master=2 interrupts"),
            ("unreadable=0 phantom", "unreadable=1 phantom"),
            ("phantom=0 aliases_unreadable=0", "phantom=1 aliases_unreadable=1"),
            ("groups_complete=0 groups_isolating=0", "groups_complete=1 groups_isolating=1"),
            ("groups_refused=0 dma=0", "groups_refused=0 dma=1"),
        ]:
            lines = [line.replace(old, new) if line == self.READINESS else line for line in self.COMPLETE]
            self.assertFalse(smoke.validate_dma_readiness("\n".join(lines)), old)
        before_map = [line for line in self.COMPLETE if line != self.READINESS]
        before_map.insert(before_map.index(self.ISOLATION_MAP), self.READINESS)
        for broken in [
            [line for line in self.COMPLETE if line != self.READINESS],
            self.COMPLETE + [self.READINESS],
            before_map,
            self.COMPLETE + ["WOLFOS_DMA_READINESS_ERROR inconsistent dma=0"],
            self.COMPLETE + ["WOLFOS_DMA_GROUP_READINESS segment=0 unit=0xfed80000 lead=00:03.0 members=1 "
                             "hardware=isolating reason=none dma=0"],
        ]:
            self.assertFalse(smoke.validate_dma_readiness("\n".join(broken)))

    def test_complete_revocation_proof_passes(self):
        for prefix in smoke.REQUIRED_PREFIXES:
            self.assertTrue(any(line.startswith(prefix) for line in self.COMPLETE), prefix)
        self.assertEqual(self.run_with_serial(self.COMPLETE), 0)

    def test_every_required_marker_is_needed(self):
        for missing in self.COMPLETE:
            with self.subTest(missing=missing):
                lines = [line for line in self.COMPLETE if line != missing]
                self.assertEqual(self.run_with_serial(lines), 1)

    def test_stale_reuse_after_invalidation_fails(self):
        reused = smoke.STALE_REJECT.replace("stale_write_denied=1", "stale_write_denied=0")
        lines = [reused if line == smoke.STALE_REJECT else line for line in self.COMPLETE]
        self.assertEqual(self.run_with_serial(lines), 1)

    def test_domain_ledger_needs_sealed_publish_and_revoke_in_order(self):
        def without(line):
            return [entry for entry in self.COMPLETE if entry != line]

        swapped = [*self.COMPLETE]
        publish, revoke = swapped.index(smoke.DOMAIN_PUBLISHED), swapped.index(smoke.DOMAIN_REVOKED)
        swapped[publish], swapped[revoke] = swapped[revoke], swapped[publish]
        early_revoke = without(smoke.DOMAIN_REVOKED)
        early_revoke.insert(early_revoke.index(smoke.STALE_HAZARD), smoke.DOMAIN_REVOKED)
        late_ledger = without(smoke.DOMAIN_LEDGER)
        late_ledger.insert(late_ledger.index(smoke.STALE_REJECT) + 1, smoke.DOMAIN_LEDGER)
        for lines in (
            swapped,
            early_revoke,
            late_ledger,
            [*self.COMPLETE, smoke.DOMAIN_REVOKED],
            [*self.COMPLETE, smoke.STALE_HAZARD],
            [line.replace("sealed=1", "sealed=0") if line == smoke.DOMAIN_REVOKED else line
             for line in self.COMPLETE],
            [line.replace("policy_denies_revoked=1", "policy_denies_revoked=0")
             if line == smoke.DOMAIN_LEDGER else line for line in self.COMPLETE],
            [line.replace("domain=1", "domain=2") if line == smoke.DOMAIN_PUBLISHED else line
             for line in self.COMPLETE],
        ):
            with self.subTest(lines=lines):
                self.assertEqual(self.run_with_serial(lines), 1)

    def test_domain_id_returns_only_after_a_sealed_detach_denied_a_mapped_write(self):
        def replace(line, old, new):
            return [entry.replace(old, new) if entry == line else entry for entry in self.COMPLETE]

        def without(line):
            return [entry for entry in self.COMPLETE if entry != line]

        bad = [
            without(smoke.DOMAIN_DETACHED),
            without(smoke.DOMAIN_RETIRED),
            [*self.COMPLETE[:-1], smoke.DOMAIN_RETIRED, self.COMPLETE[-1]],
            [smoke.DOMAIN_DETACHED, *self.COMPLETE],
            replace(smoke.DOMAIN_DETACHED, "dte_blocked=1", "dte_blocked=0"),
            replace(smoke.DOMAIN_DETACHED, "invalidate_devtab=1", "invalidate_devtab=0"),
            replace(smoke.DOMAIN_DETACHED, "invalidate_pages=1", "invalidate_pages=0"),
            replace(smoke.DOMAIN_DETACHED, "completion_wait=1", "completion_wait=0"),
            replace(smoke.DOMAIN_DETACHED, "sealed=1", "sealed=0"),
            replace(smoke.DOMAIN_DETACHED, "table_still_maps_observer=1",
                    "table_still_maps_observer=0"),
            replace(smoke.DOMAIN_DETACHED, "observer_write_denied=1", "observer_write_denied=0"),
            replace(smoke.DOMAIN_DETACHED, "unit=0xfed80000", "unit=0xfed81000"),
            replace(smoke.DOMAIN_DETACHED, "bus_master=0", "bus_master=1"),
            replace(smoke.DOMAIN_RETIRED, "released_only_after_detach=1",
                    "released_only_after_detach=0"),
            replace(smoke.DOMAIN_RETIRED, "reused=1", "reused=0"),
            replace(smoke.DOMAIN_RETIRED, "outstanding=0", "outstanding=1"),
        ]
        # Released before the detach.
        swapped = [*self.COMPLETE]
        detached, retired = swapped.index(smoke.DOMAIN_DETACHED), swapped.index(smoke.DOMAIN_RETIRED)
        swapped[detached], swapped[retired] = swapped[retired], swapped[detached]
        bad.append(swapped)
        # Detached before the stale rejection or the event-log check.
        early = without(smoke.DOMAIN_DETACHED)
        early.insert(early.index(smoke.STALE_REJECT), smoke.DOMAIN_DETACHED)
        bad.append(early)
        before_log = without(smoke.DOMAIN_DETACHED)
        before_log.insert(before_log.index("WOLFOS_QEMU_AMDVI_EVENT_LOG sample"),
                          smoke.DOMAIN_DETACHED)
        bad.append(before_log)
        # Released after the unit's shutdown proof.
        late = without(smoke.DOMAIN_RETIRED)
        late.insert(late.index(smoke.SHUTDOWN_VERIFIED) + 1, smoke.DOMAIN_RETIRED)
        bad.append(late)
        for lines in bad:
            with self.subTest(lines=lines):
                self.assertEqual(self.run_with_serial(lines), 1)

    def test_every_other_device_must_be_blocked_before_the_first_dma(self):
        def replace(old, new):
            return [entry.replace(old, new) if entry == smoke.DEFAULT_DENY else entry
                    for entry in self.COMPLETE]

        late = [entry for entry in self.COMPLETE if entry != smoke.DEFAULT_DENY]
        late.insert(late.index("WOLFOS_QEMU_AMDVI_AUTHORIZED_DMA_OK sample") + 1,
                    smoke.DEFAULT_DENY)
        bad = [
            late,
            [*self.COMPLETE, smoke.DEFAULT_DENY],
            replace("untranslated=0", "untranslated=1"),
            replace("installed=1", "installed=2"),
            replace("blocked=255", "blocked=254"),
            replace("covered=256", "covered=128"),
            [*self.COMPLETE, smoke.DEFAULT_DENY.replace("untranslated=0", "untranslated=3")],
        ]
        for lines in bad:
            with self.subTest(lines=lines):
                self.assertEqual(self.run_with_serial(lines), 1)

    def test_the_ioapic_must_be_tied_to_its_ivrs_source_before_the_proof(self):
        def replace(line, old, new):
            return [entry.replace(old, new) if entry == line else entry
                    for entry in self.COMPLETE]

        late = [entry for entry in self.COMPLETE if entry != smoke.IOAPIC_SOURCES]
        late.insert(late.index("WOLFOS_QEMU_AMDVI_REGS sample") + 1, smoke.IOAPIC_SOURCES)
        swapped = [*self.COMPLETE]
        swapped[0], swapped[1] = swapped[1], swapped[0]
        bad = [
            late,
            swapped,
            [*self.COMPLETE, smoke.IOAPIC_SOURCES],
            [*self.COMPLETE, smoke.IVRS_SPECIAL],
            [smoke.IVRS_SPECIAL.replace("index=0", "index=1"), *self.COMPLETE],
            [*self.COMPLETE, "WOLFOS_ACPI_IVRS_SPECIAL_ERROR unit=0xfed80000 InvalidIvrs"],
            replace(smoke.IVRS_SPECIAL, "0000:00:14.0", "0000:00:14.1"),
            replace(smoke.IVRS_SPECIAL, "variety=ioapic", "variety=hpet"),
            replace(smoke.IVRS_SPECIAL, "handle=0", "handle=1"),
            replace(smoke.IVRS_SPECIAL, "intremap=0", "intremap=1"),
            replace(smoke.IOAPIC_SOURCES, "status=complete", "status=incomplete"),
            replace(smoke.IOAPIC_SOURCES, "tied=1", "tied=0"),
            replace(smoke.IOAPIC_SOURCES, "hpets=0", "hpets=1"),
            replace(smoke.IOAPIC_SOURCES, "intremap=0", "intremap=1"),
        ]
        for lines in bad:
            with self.subTest(lines=lines):
                self.assertEqual(self.run_with_serial(lines), 1)

    def test_the_msi_must_be_remapped_then_blocked_after_invalidations(self):
        def replace(line, old, new):
            return [entry.replace(old, new) if entry == line else entry
                    for entry in self.COMPLETE]

        def without(line):
            return [entry for entry in self.COMPLETE if entry != line]

        submits = [entry for entry in self.COMPLETE if entry.startswith(smoke.SUBMIT_PREFIX)]
        swapped = [*self.COMPLETE]
        first, second = (swapped.index(self.MSI_REMAPPED), swapped.index(smoke.MSI_BLOCKED))
        swapped[first], swapped[second] = swapped[second], swapped[first]
        late = without(self.MSI_RESTORED)
        late.insert(late.index(smoke.DOMAIN_DETACHED) + 1, self.MSI_RESTORED)
        early = without(self.MSI_DEFAULT_BLOCKED)
        early.insert(early.index("WOLFOS_QEMU_AMDVI_EVENT_LOG sample"), self.MSI_DEFAULT_BLOCKED)
        bad = [
            swapped,
            late,
            early,
            [*self.COMPLETE, smoke.MSI_BLOCKED],
            # Each invalidation the stage relies on is required.
            *[without(entry) for entry in submits],
            replace(submits[0], "invalidate_device_table", "invalidate_interrupt_table"),
            replace(self.MSI_DEFAULT_BLOCKED, "delivered=0", "delivered=1"),
            replace(self.MSI_DEFAULT_BLOCKED, "irr=0", "irr=1"),
            replace(self.MSI_DEFAULT_BLOCKED, "iv=1", "iv=0"),
            # Dropped by some table other than the default blocking one.
            replace(self.MSI_DEFAULT_BLOCKED, "table=0x7e5c000", "table=0x7e5b000"),
            # The EDU's own table must not be the blocking table.
            replace(self.MSI_REMAPPED, "table=0x7e5b000", "table=0x7e5c000"),
            replace(self.MSI_REMAPPED, "delivered=1", "delivered=0"),
            replace(self.MSI_REMAPPED, "iv=1", "iv=0"),
            replace(self.MSI_REMAPPED, "msi_data=0x62", "msi_data=0x61"),
            replace(self.MSI_REMAPPED, "irte=0x610001", "irte=0x620001"),
            replace(self.MSI_REMAPPED, "table=0x7e5b000", "table=0x0"),
            replace(self.MSI_REMAPPED, "table=0x7e5b000", "table=0x7e5b080"),
            replace(smoke.MSI_BLOCKED, "delivered=0 total", "delivered=1 total"),
            replace(smoke.MSI_BLOCKED, "irr=0", "irr=1"),
            replace(smoke.MSI_BLOCKED, "irte=0x0", "irte=0x610001"),
            replace(smoke.MSI_BLOCKED, "total_delivered=1", "total_delivered=2"),
            replace(self.MSI_RESTORED, "svr_restored=0x1ff", "svr_restored=0x0"),
            replace(self.MSI_RESTORED, "dte_interrupt_table=blocking", "dte_interrupt_table=0"),
            replace(self.MSI_RESTORED, "audit_own=0", "audit_own=1"),
            replace(self.MSI_RESTORED, "audit_untranslated=1", "audit_untranslated=2"),
            replace(self.MSI_RESTORED, "bme=0", "bme=1"),
        ]
        for lines in bad:
            with self.subTest(lines=lines):
                self.assertEqual(self.run_with_serial(lines), 1)

    def test_the_ioapic_interrupt_must_be_remapped_then_blocked_and_restored(self):
        def replace(line, old, new):
            return [entry.replace(old, new) if entry == line else entry
                    for entry in self.COMPLETE]

        def without(line):
            return [entry for entry in self.COMPLETE if entry != line]

        start = self.COMPLETE.index(self.IOAPIC_ROUTE)
        end = self.COMPLETE.index(self.IOAPIC_RESTORED)
        submits = [entry for entry in self.COMPLETE[start:end]
                   if entry.startswith(smoke.SUBMIT_PREFIX)]
        self.assertEqual(len(submits), 5)
        swapped = [*self.COMPLETE]
        first, second = (swapped.index(self.IOAPIC_REMAPPED), swapped.index(smoke.IOAPIC_BLOCKED))
        swapped[first], swapped[second] = swapped[second], swapped[first]
        late = without(self.IOAPIC_RESTORED)
        late.insert(late.index(smoke.DOMAIN_DETACHED) + 1, self.IOAPIC_RESTORED)
        before_msi = without(self.IOAPIC_ROUTE)
        before_msi.insert(before_msi.index(self.MSI_RESTORED), self.IOAPIC_ROUTE)
        extra_submit = [*self.COMPLETE]
        extra_submit.insert(
            extra_submit.index(self.IOAPIC_ROUTE),
            "WOLFOS_QEMU_AMDVI_SUBMIT command=invalidate_device_table completion_wait=1 tail=0xf0")
        bad = [
            swapped,
            late,
            before_msi,
            extra_submit,
            [*self.COMPLETE, smoke.IOAPIC_BLOCKED],
            *[without(entry) for entry in (self.IOAPIC_ROUTE, self.IOAPIC_REMAPPED,
                                           smoke.IOAPIC_BLOCKED, self.IOAPIC_RESTORED)],
            # Each invalidation the stage relies on is required.
            *[without(entry) for entry in submits],
            replace(submits[0], "invalidate_device_table", "invalidate_interrupt_table"),
            # The route must be COM1's IRQ on pin 4 of the one I/O APIC, its
            # requester id the exempt 0xa0, every pin masked.
            replace(self.IOAPIC_ROUTE, "pin=4", "pin=2"),
            replace(self.IOAPIC_ROUTE, "gsi=4", "gsi=2"),
            replace(self.IOAPIC_ROUTE, "device_id=0xa0", "device_id=0xa1"),
            replace(self.IOAPIC_ROUTE, "pins_masked=24", "pins_masked=23"),
            replace(self.IOAPIC_ROUTE, "level=0", "level=1"),
            replace(self.IOAPIC_ROUTE, "rte_saved=0x10000", "rte_saved=0x4"),
            # An entry that started unmasked fails even if it is restored.
            [entry.replace("rte_saved=0x10000", "rte_saved=0x4").replace("rte=0x10000", "rte=0x4")
             for entry in self.COMPLETE],
            # Its table is neither the blocking table nor the EDU's.
            replace(self.IOAPIC_REMAPPED, "table=0x7e5a000", "table=0x7e5c000"),
            replace(self.IOAPIC_REMAPPED, "table=0x7e5a000", "table=0x7e5b000"),
            replace(self.IOAPIC_REMAPPED, "table=0x7e5a000", "table=0x7e5a080"),
            replace(self.IOAPIC_REMAPPED, "delivered=1", "delivered=0"),
            replace(self.IOAPIC_REMAPPED, "iv=1", "iv=0"),
            # The entry's vector field is the index, not the delivered vector.
            replace(self.IOAPIC_REMAPPED, "rte=0x4", "rte=0x61"),
            replace(self.IOAPIC_REMAPPED, "irte=0x610001", "irte=0x40001"),
            replace(smoke.IOAPIC_BLOCKED, "delivered=0 total", "delivered=1 total"),
            replace(smoke.IOAPIC_BLOCKED, "irr=0", "irr=1"),
            replace(smoke.IOAPIC_BLOCKED, "irte=0x0", "irte=0x610001"),
            replace(smoke.IOAPIC_BLOCKED, "total_delivered=1", "total_delivered=2"),
            # Restored to exactly the saved, masked entry and to IV=0.
            replace(self.IOAPIC_RESTORED, "rte=0x10000", "rte=0x4"),
            replace(self.IOAPIC_RESTORED, "pins_masked=24", "pins_masked=23"),
            replace(self.IOAPIC_RESTORED, "uart_ier=0", "uart_ier=2"),
            replace(self.IOAPIC_RESTORED, "dte_interrupt_table=untranslated",
                    "dte_interrupt_table=blocking"),
            replace(self.IOAPIC_RESTORED, "audit_own=0", "audit_own=1"),
            replace(self.IOAPIC_RESTORED, "audit_untranslated=1", "audit_untranslated=0"),
            replace(self.IOAPIC_RESTORED, "ioapic_unmapped=1", "ioapic_unmapped=0"),
            replace(self.IOAPIC_RESTORED, "svr_restored=1", "svr_restored=0"),
        ]
        for lines in bad:
            with self.subTest(lines=lines):
                self.assertEqual(self.run_with_serial(lines), 1)

    def test_failure_or_unexpected_event_or_bad_exit_fails(self):
        for extra in ("WOLFOS_QEMU_AMDVI_FAIL sample", "WOLFOS_QEMU_AMDVI_EVENT_OTHER raw=[]"):
            with self.subTest(extra=extra):
                self.assertEqual(self.run_with_serial([*self.COMPLETE, extra]), 1)
        self.assertEqual(self.run_with_serial(self.COMPLETE, exit_code=1), 1)

    def test_frames_released_before_shutdown_proof_fails(self):
        lines = [line for line in self.COMPLETE if line != smoke.SHUTDOWN_VERIFIED]
        lines.insert(lines.index(smoke.FRAMES_RELEASED) + 1, smoke.SHUTDOWN_VERIFIED)
        self.assertEqual(self.run_with_serial(lines), 1)

    def test_duplicate_or_foreign_shutdown_proof_fails(self):
        doubled = [*self.COMPLETE]
        doubled.insert(doubled.index(smoke.SHUTDOWN_VERIFIED), smoke.SHUTDOWN_VERIFIED)
        self.assertEqual(self.run_with_serial(doubled), 1)
        foreign = smoke.SHUTDOWN_VERIFIED.replace("0xfed80000", "0xfed81000")
        lines = [foreign if line == smoke.SHUTDOWN_VERIFIED else line for line in self.COMPLETE]
        self.assertEqual(self.run_with_serial(lines), 1)

    def test_endpoint_must_come_from_a_specific_ivrs_claim_before_the_proof(self):
        for bad in (
            self.ENDPOINT.replace("claim=specific", "claim=all"),
            self.ENDPOINT.replace("source=ivrs", "source=caller"),
            self.ENDPOINT.replace("unit=0xfed80000", "unit=0xfed81000"),
            self.ENDPOINT.replace("device=0000:00:03.0", "device=0001:00:03.0"),
            self.ENDPOINT.replace("device=0000:00:03.0", "device=0000:00:20.0"),
            self.ENDPOINT + " extra=1",
        ):
            with self.subTest(bad=bad):
                lines = [bad if line == self.ENDPOINT else line for line in self.COMPLETE]
                self.assertEqual(self.run_with_serial(lines), 1)
        self.assertEqual(self.run_with_serial([self.ENDPOINT, *self.COMPLETE]), 1)
        registers = next(line for line in self.COMPLETE if line.startswith(smoke.SMOKE_REGISTERS))
        late = [line for line in self.COMPLETE if line != self.ENDPOINT]
        late.insert(late.index(registers) + 1, self.ENDPOINT)
        self.assertEqual(self.run_with_serial(late), 1)

    def test_boot_detection_must_confirm_the_unit_before_the_proof(self):
        registers = next(line for line in self.COMPLETE if line.startswith(smoke.SMOKE_REGISTERS))
        late = [line for line in self.COMPLETE if line not in (self.UNIT, smoke.DETECT)]
        late.insert(late.index(registers) + 1, smoke.DETECT)
        late.insert(0, self.UNIT)
        firmware_on = self.UNIT.replace("firmware_enabled=0", "firmware_enabled=1")
        not_ready = smoke.DETECT.replace("ready=1 reason=ok", "ready=0 reason=unit_rejected")
        for lines in (
            late,
            [firmware_on if line == self.UNIT else line for line in self.COMPLETE],
            [not_ready if line == smoke.DETECT else line for line in self.COMPLETE],
            [*self.COMPLETE, smoke.DETECT],
            [*self.COMPLETE, "WOLFOS_IOMMU_UNIT_REJECT index=1 backend=amd_vi reason=x"],
            [*self.COMPLETE, "WOLFOS_IOMMU_DETECT_ERROR mapping_rollback"],
            [self.UNIT.replace(" unmapped=1", "") if line == self.UNIT else line
             for line in self.COMPLETE],
            [smoke.DETECT, self.UNIT, *self.COMPLETE[2:]],
            *([self.UNIT.replace(old, new) if line == self.UNIT else line for line in self.COMPLETE]
              for old, new in (("base=0xfed80000", "base=0xfed81000"),
                               ("host_levels=6", "host_levels=4"),
                               ("efr=0x29d3", "efr=0x29d3 extra=1"))),
        ):
            with self.subTest(lines=lines):
                self.assertEqual(self.run_with_serial(lines), 1)


    def test_every_device_but_the_ioapic_must_have_blocked_interrupts_before_enable(self):
        def replace(line, old, new):
            return [entry.replace(old, new) if entry == line else entry
                    for entry in self.COMPLETE]

        def without(line):
            return [entry for entry in self.COMPLETE if entry != line]

        late = without(self.DEFAULT_BLOCK)
        late.insert(late.index("WOLFOS_QEMU_AMDVI_RING sample") + 1, self.DEFAULT_BLOCK)
        exempt_first = without(smoke.INTERRUPT_EXEMPT)
        exempt_first.insert(exempt_first.index(self.DEFAULT_BLOCK), smoke.INTERRUPT_EXEMPT)
        before_deny = without(self.DEFAULT_BLOCK)
        before_deny.insert(before_deny.index(smoke.DEFAULT_DENY), self.DEFAULT_BLOCK)
        bad = [
            without(self.DEFAULT_BLOCK),
            without(smoke.INTERRUPT_EXEMPT),
            without("WOLFOS_QEMU_AMDVI_RING sample"),
            late,
            exempt_first,
            before_deny,
            [*self.COMPLETE, self.DEFAULT_BLOCK],
            [*self.COMPLETE, smoke.INTERRUPT_EXEMPT],
            replace(self.DEFAULT_BLOCK, "blocking=255", "blocking=254"),
            replace(self.DEFAULT_BLOCK, "untranslated=1", "untranslated=2"),
            replace(self.DEFAULT_BLOCK, "own=0", "own=1"),
            replace(self.DEFAULT_BLOCK, "len_field=9", "len_field=8"),
            replace(self.DEFAULT_BLOCK, "zeroed=1", "zeroed=0"),
            replace(self.DEFAULT_BLOCK, "edu_on_blocking=1", "edu_on_blocking=0"),
            replace(self.DEFAULT_BLOCK, "before_enable=1", "before_enable=0"),
            replace(self.DEFAULT_BLOCK, "table=0x7e5c000", "table=0x0"),
            replace(smoke.INTERRUPT_EXEMPT, "device_id=0xa0", "device_id=0x18"),
            replace(smoke.INTERRUPT_EXEMPT, "iv=0", "iv=1"),
        ]
        for lines in bad:
            with self.subTest(lines=lines):
                self.assertEqual(self.run_with_serial(lines), 1)


    def test_the_event_log_is_drained_once_through_the_bound_producer(self):
        self.assertTrue(smoke.validate_fault_drain("\n".join(self.COMPLETE)))
        two = self.FAULT_DRAIN.replace("faults=0", "faults=2").replace("head=0x0", "head=0x20")
        good_two = [two if line == self.FAULT_DRAIN else line for line in self.COMPLETE]
        self.assertTrue(smoke.validate_fault_drain("\n".join(good_two)))
        for bad in (
            self.FAULT_DRAIN.replace("bound=1", "bound=0"),
            self.FAULT_DRAIN.replace("other=0", "other=1"),
            self.FAULT_DRAIN.replace("overflowed=0", "overflowed=1"),
            self.FAULT_DRAIN.replace("truncated=0", "truncated=1"),
            self.FAULT_DRAIN.replace("head=0x0", "head=0x10"),
            two.replace("head=0x20", "head=0x10"),
            self.FAULT_DRAIN + " extra=1",
        ):
            with self.subTest(bad=bad):
                lines = [bad if line == self.FAULT_DRAIN else line for line in self.COMPLETE]
                self.assertFalse(smoke.validate_fault_drain("\n".join(lines)))
                self.assertEqual(self.run_with_serial(lines), 1)
        # Twice, or after the event-log line, or before the stale rejection.
        twice = list(self.COMPLETE)
        twice.insert(twice.index(self.FAULT_DRAIN), self.FAULT_DRAIN)
        late = [line for line in self.COMPLETE if line != self.FAULT_DRAIN]
        late.insert(late.index("WOLFOS_QEMU_AMDVI_EVENT_LOG sample") + 1, self.FAULT_DRAIN)
        early = [line for line in self.COMPLETE if line != self.FAULT_DRAIN]
        early.insert(early.index(smoke.STALE_REJECT), self.FAULT_DRAIN)
        for lines in (twice, late, early):
            with self.subTest(lines=lines):
                self.assertFalse(smoke.validate_fault_drain("\n".join(lines)))
                self.assertEqual(self.run_with_serial(lines), 1)


if __name__ == "__main__":
    unittest.main()
