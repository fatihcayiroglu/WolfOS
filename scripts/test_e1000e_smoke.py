#!/usr/bin/env python3
import unittest

import e1000e_smoke as smoke
import qemu_virtio_net_link_smoke as link
import test_qemu_virtio_net_link_smoke as link_wire
import test_qemu_virtio_net_smoke as wire

# The lines QEMU 8.2.2 gave.
SESSION = """WOLFOS_ENTROPY source=rdseed fallback=rdrand self_test=8 seeded_bits=256 fallbacks=0
WOLFOS_E1000E_LINK stage=down
WOLFOS_E1000E_LINK stage=up
WOLFOS_E1000E_LINK_OK down_seen=1 up_seen=1 sent_while_down=3 answered_while_down=0 lease_confirmed=1 address=10.0.2.15 answered_after=1
WOLFOS_E1000E_DEVICE mac=52:54:00:12:34:56 speed=1000 full_duplex=1 rx_descriptors=16 tx_descriptors=8
WOLFOS_E1000E_DHCP xid=0x17280754 address=10.0.2.15 server=10.0.2.2 netmask=255.255.255.0 router=10.0.2.2 dns=10.0.2.3 lease=86400 t1=43200 t2=75600 renewed_at=43200 rebound_at=118801 extended=3 sent=5
WOLFOS_DNS_TIMED clock=hpet retry=2 timeout=2 cancelled=1 late_rejected=1
WOLFOS_E1000E_DNS id=0x8106 local_port=50834 name=wolfos.test server=10.0.2.2:47053 address=192.0.2.10 addresses=1 aliases=1 ttl=60
WOLFOS_E1000E_TCP local_port=63942 iss=0x801fb9b5 server=10.0.2.2:47012 mss=1460 sent_bytes=3000 echoed_bytes=3000 segments_sent=8 segments_taken=8 dropped=0 retransmitted=0 state=TimeWait
WOLFOS_E1000E_OK gateway=52:55:0a:00:02:02 pings=4 datagrams=24 replies=24 batch=4 rx_frames=46 tx_frames=52 answered=0 ignored=1 dropped=0 max_tx_in_flight=1
WOLFOS_E1000E_IOMMU_DRIVER_OK controller_was_enabled=0 mapped=14 read_only=2 write_only=10 read_write=2 faults_during_io=0
"""
VTD_BEGIN = """WOLFOS_E1000E_IOMMU_BEGIN bdf=00:02.0 unit=0xfed90000 version=0x10 cap=0xd2008c222f0686 ecap=0xf00f4a mgaw=48 scope=device domain=1 iova_base=0x4000000000 other_bus_masters_stopped=1 fault_records=1
"""
VTD_END = """WOLFOS_E1000E_IOMMU_OK bdf=00:02.0 sid=0x0010 canary=0x80000 bypass_fault=1 bypass_reason=5 bypass_status=0x0 bypass_overflow=0 canary_intact=1 read_after_fault=1 revoked_iova=0x400000d000 revoke_fault=1 revoke_status=0x0 revoke_overflow=0 revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked=14 te=0 bus_master_left=0 frames_returned=1 tables_returned=1 unmapped=1
WOLFOS_E1000E_IOMMU_ISOLATION bdf=00:02.0 before=000000 live=110111 live_permits=0 live_missing=interrupt_remapping_enabled gate=111111 gate_permits=1 gate_missing=none remapping_through_io=1 iotlb_queued=14 iotlb_register=14 iec_queued=1 remapping_off=1 iqa_latched=1 after=100000 after_permits=0
WOLFOS_BOOT_OK
"""
AMDVI_BEGIN = """WOLFOS_QEMU_AMDVI_DEFAULT_DENY covered=256 blocked=255 installed=1 untranslated=0
WOLFOS_QEMU_AMDVI_INTERRUPT_DEFAULT_BLOCK table=0x7b000 len_field=9 entries=512 zeroed=1 covered=256 blocking=255 own=0 untranslated=1 edu_on_blocking=1 before_enable=1
WOLFOS_QEMU_AMDVI_DOMAIN_LEDGER endpoint=ivrs domain=1 published=1 revoked=1 policy_denies_revoked=1
WOLFOS_QEMU_AMDVI_DOMAIN_DETACHED domain=1 unit=0xfed80000 dte_blocked=1 invalidate_devtab=1 invalidate_pages=1 completion_wait=1 sealed=1 table_still_maps_observer=1 observer_write_denied=1 bus_master=0
WOLFOS_QEMU_AMDVI_DOMAIN_RETIRED domain=1 outstanding=0 released=1 released_only_after_detach=1 reused=1
WOLFOS_QEMU_AMDVI_SHUTDOWN_VERIFIED base=0xfed80000 tokens_revoked=1 live_frames=0
WOLFOS_QEMU_AMDVI_MMIO_OK ivrs_scope=1 volatile=1 uc_nx=1 mapping_rollback=1 commands=1 invalidation=1 completion=1 authorized_dma=1 revoked_dma_denied=1 event_log_clean=1 control_restore=1 iommu_enabled=0 command_buffer_enabled=0 event_log_enabled=0 bus_master=0
WOLFOS_E1000E_AMDVI_BEGIN bdf=00:04.0 unit=0xfed80000 efr=0x29d3 control=0x0 status=0x0 idle=1 iova_base=0x4000000000 other_bus_masters_stopped=0
WOLFOS_QEMU_AMDVI_DEFAULT_DENY covered=256 blocked=255 installed=1 untranslated=0
WOLFOS_QEMU_AMDVI_INTERRUPT_DEFAULT_BLOCK table=0x88000 len_field=9 entries=512 zeroed=1 covered=256 blocking=255 own=0 untranslated=1 e1000e_on_blocking=1 before_enable=1
WOLFOS_E1000E_AMDVI_UNIT base=0xfed80000 device_table=0x7f000 root=0x81000 domain=1 reclaimed=1 enabled=1
"""
AMDVI_END = """WOLFOS_E1000E_AMDVI_OK bdf=00:04.0 unit=0xfed80000 domain=1 canary=0x89000 bypass_status=0x0 bypass_events=0 canary_intact=1 read_after_bypass=1 revoked_iova=0x400000d000 revoke_status=0x0 revoke_events=0 revoked_frame_intact=1 sealed_publishes=14 sealed_revocations=14 detached=1 id_released=1 unit_shutdown_verified=1 bus_master_left=0 frames_returned=1 unmapped=1
WOLFOS_BOOT_OK
"""


def domain(request):
    return f"WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_{request} domain=1 sealed=1 recorded=1\n" * 14


GOOD = {
    "vtd": VTD_BEGIN + SESSION + VTD_END,
    "amdvi": AMDVI_BEGIN + domain("publish") + SESSION + domain("revoke") + AMDVI_END,
}


class OutputTests(unittest.TestCase):
    def rejected(self, unit, output, code=33):
        self.assertIsNotNone(smoke.check_output(unit, output, code)[0])

    def test_the_real_logs(self):
        for unit, output in GOOD.items():
            for text in (output, output.replace("\n", "\r\n")):
                problem, counts = smoke.check_output(unit, text, 33)
                self.assertIsNone(problem)
                self.assertEqual((counts["rx"], counts["tx"]), (46, 52))
            self.rejected(unit, output, 35)
            self.rejected(unit, output, None)

    def test_a_unit_does_not_stand_in_for_the_other(self):
        self.rejected("vtd", GOOD["amdvi"])
        self.rejected("amdvi", GOOD["vtd"])

    def test_every_line_once(self):
        for unit, output in GOOD.items():
            rows = output.splitlines()
            for row in SESSION.splitlines():
                at = rows.index(row)
                self.rejected(unit, "\n".join(rows[:at] + rows[at + 1:]))
                self.rejected(unit, "\n".join(rows[:at + 1] + rows[at:]))

    def test_the_session_ran_translated(self):
        # Moved out of the span between BEGIN and DRIVER_OK.
        self.rejected("vtd", SESSION + VTD_BEGIN + VTD_END)
        self.rejected("amdvi", SESSION + AMDVI_BEGIN + domain("publish") + domain("revoke") + AMDVI_END)

    def test_wrong_evidence_is_refused(self):
        for unit, output in GOOD.items():
            for old, new in (
                ("speed=1000", "speed=100"), ("full_duplex=1", "full_duplex=0"),
                ("mac=52:54:00:12:34:56", "mac=52:54:00:12:34:57"), ("rx_descriptors=16", "rx_descriptors=24"),
                ("mapped=14", "mapped=13"), ("write_only=10", "write_only=11"), ("read_only=2 ", "read_only=1 "),
                ("faults_during_io=0", "faults_during_io=1"), ("replies=24", "replies=23"), ("tx_frames=52", "tx_frames=51"),
                ("rx_frames=46", "rx_frames=32"), ("extended=3 sent=5", "extended=2 sent=4"),
                ("answered_while_down=0", "answered_while_down=1"), ("LINK stage=up", "LINK stage=down"),
                ("state=TimeWait", "state=Closed"), ("dropped=0 max", "dropped=1 max"),
                ("canary_intact=1", "canary_intact=0"), ("revoked_frame_intact=1", "revoked_frame_intact=0"),
                ("revoked_iova=0x400000d000", "revoked_iova=0x400000c000"), ("bus_master_left=0", "bus_master_left=1"),
            ):
                self.assertIn(old, output)
                self.rejected(unit, output.replace(old, new))
            self.rejected(unit, output + "WOLFOS_E1000E_ERROR reason=x\n")


def presence(op=2, mac=wire.GUEST_MAC, ip=wire.GUEST_IP):
    return wire.GATEWAY_MAC + wire.GUEST_MAC + b"\x08\x06" + wire.arp(op, mac, ip, wire.GATEWAY_MAC, wire.GATEWAY_IP)


class Wire:
    """A good run, as `link.boot` returns it."""

    def __init__(self):
        self.frames = wire.exchange() + link_wire.GOOD[2:] + [presence()]
        for sequence in smoke.PROBE_PINGS:
            self.frames += [link_wire.ping(8, sequence), link_wire.ping(0, sequence)]
        self.received, self.queries, self.tcp_received = wire.RECEIVED, wire.QUERIES, [wire.tcp_payload()]
        self.direct = [item[5] for item in wire.timed_packets(wire.DNS_ID, wire.DNS_LOCAL_PORT)
                       if item[1] == wire.GUEST_IP]


# The session's counts and the link's: three pings lost, one request and one
# ping answered.
COUNTS = dict(wire.COUNTS, tx=wire.COUNTS["tx"] + 5, rx=wire.COUNTS["rx"] + 2)


class WireTests(unittest.TestCase):
    def refused(self, run, counts=COUNTS):
        self.assertIsNotNone(smoke.check_wire(run, counts))

    def test_a_good_wire(self):
        self.assertIsNone(smoke.check_wire(Wire(), COUNTS))

    def test_the_session_is_checked_as_for_virtio(self):
        self.refused(Wire(), dict(COUNTS, tx=COUNTS["tx"] + 1))
        run = Wire()
        run.received = run.received[1:]
        self.refused(run)
        run = Wire()
        run.direct = run.direct[1:]
        self.refused(run)

    def test_the_probes_are_exactly_five_answered_pings(self):
        for cut in (1, 2):
            run = Wire()
            run.frames = run.frames[:-cut]
            self.refused(run)
        run = Wire()
        run.frames.append(link_wire.ping(8, 106))
        self.refused(run)
        run = Wire()
        run.frames[-1], run.frames[-3] = run.frames[-3], run.frames[-1]
        self.refused(run)

    def test_the_guest_tells_its_address_once_before_the_probes(self):
        at = Wire().frames.index(presence())
        for others in ([], [presence()] * 2, [presence(op=1)], [presence(mac=wire.GATEWAY_MAC)], [presence(ip=wire.GATEWAY_IP)]):
            run = Wire()
            run.frames[at:at + 1] = others
            self.refused(run)
        run = Wire()
        run.frames.append(run.frames.pop(at))
        self.refused(run)

    def test_no_ping_leaves_while_the_link_is_down(self):
        run = Wire()
        run.frames.insert(-13, link_wire.ping(8, link.DOWN[0]))
        self.refused(run)


if __name__ == "__main__":
    unittest.main()
