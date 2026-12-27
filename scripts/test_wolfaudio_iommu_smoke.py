"""Host validator rejects false positives even when the guest says boot OK."""
import unittest
import struct

from wolfaudio_iommu_smoke import (
    PLAYED, RESUMED, mixed_programs, mixed_sample, service_sample, tone, validate, validate_api_pcm)

DRIVER = ("WOLFOS_AUDIO_IOMMU_DRIVER_OK rate=48000 bits=16 channels=2 source=pattern "
          "positions=13 validated_frames=6144 output_positions=90 mixed_streams=2 gains_q8=192,96 master_q8=224 controller_was_enabled=1 mapped=15 "
          "read_only=8 write_only=7 read_write=0 faults_during_io=0")
API = ("WOLFOS_AUDIO_API_OK source=pattern playback_frames=4096 capture_frames=4096 gain=50 "
       "duplex=1 guard_stop=1 backpressure=1 copy_fault=1 revoked_running=1 peer_running=1 purged=1 fresh_handle=1 muted_window=1")
STREAM = ("WOLFOS_AUDIO_STREAM_OK source=pattern programs=3 volumes=100,100,50 played=48000 resumed=4096 "
          "laps=7 underruns=0 recorded=47000 slow_reader_drops=9 revoked_one=1 recorded_after_revoke=1 dry=1 "
          "stall_restarts=2 purged=1")
DISCOVERY = [
    "WOLFOS_AUDIO_CODEC address=0 vendor=0x1af40021 revision=0x00100101 groups=1 widgets=4",
    "WOLFOS_AUDIO_ROUTE codec=0 direction=capture group=1 converter=4 pin=5 rate=48000 bits=16 channels=2 started=0",
]
END = ["WOLFOS_PMM_AUDIT_OK total_frames=124064", "WOLFOS_BOOT_OK"]
VTD = "\n".join([
    "WOLFOS_AUDIO_IOMMU_BEGIN bdf=00:02.0 unit=0xfed90000 version=0x10 cap=0xd2008c222f0686 ecap=0xf00f4a mgaw=48 scope=device domain=1 iova_base=0x4000000000 other_bus_masters_stopped=1 fault_records=1",
    *DISCOVERY, API, STREAM, DRIVER,
    "WOLFOS_AUDIO_IOMMU_OK bdf=00:02.0 sid=0x0010 canary=0x75000 bypass_fault=1 bypass_reason=5 bypass_status=0x0 bypass_overflow=0 canary_intact=1 read_after_fault=1 revoked_iova=0x4000002000 revoke_fault=1 revoke_status=0x0 revoke_overflow=0 revoked_frame_intact=1 faults_after_shutdown=0 mappings_revoked=15 te=0 bus_master_left=0 frames_returned=1 tables_returned=1 unmapped=1",
    "WOLFOS_AUDIO_IOMMU_ISOLATION bdf=00:02.0 before=000000 live=110111 live_permits=0 live_missing=interrupt_remapping_enabled gate=111111 gate_permits=1 gate_missing=none remapping_through_io=1 iotlb_queued=15 iotlb_register=15 iec_queued=1 remapping_off=1 iqa_latched=1 after=100000 after_permits=0",
    *END,
]) + "\n"
AMDVI = "\n".join([
    "WOLFOS_QEMU_AMDVI_SHUTDOWN_VERIFIED base=0xfed80000 tokens_revoked=1 live_frames=0",
    "WOLFOS_QEMU_AMDVI_MMIO_OK ivrs_scope=1 volatile=1 uc_nx=1 mapping_rollback=1 commands=1 invalidation=1 completion=1 authorized_dma=1 revoked_dma_denied=1 event_log_clean=1 control_restore=1 iommu_enabled=0 command_buffer_enabled=0 event_log_enabled=0 bus_master=0",
    "WOLFOS_AUDIO_AMDVI_BEGIN bdf=00:03.0 unit=0xfed80000 efr=0x29d3 control=0x0 status=0x0 idle=1 iova_base=0x4000000000 other_bus_masters_stopped=0",
    "WOLFOS_QEMU_AMDVI_DEFAULT_DENY covered=256 blocked=255 installed=1 untranslated=0",
    "WOLFOS_QEMU_AMDVI_INTERRUPT_DEFAULT_BLOCK table=0x7f000 len_field=9 entries=512 zeroed=1 covered=256 blocking=255 own=0 untranslated=1 hda_on_blocking=1 before_enable=1",
    "WOLFOS_AUDIO_AMDVI_UNIT base=0xfed80000 device_table=0x76000 root=0x78000 domain=1 reclaimed=1 enabled=1",
    *["WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_publish domain=1 sealed=1 recorded=1"] * 15,
    *DISCOVERY, API, STREAM,
    *["WOLFOS_QEMU_AMDVI_DOMAIN_INVALIDATED request=driver_revoke domain=1 sealed=1 recorded=1"] * 15,
    DRIVER,
    "WOLFOS_AUDIO_AMDVI_OK bdf=00:03.0 unit=0xfed80000 domain=1 canary=0x80000 bypass_status=0x0 bypass_events=0 canary_intact=1 read_after_bypass=1 revoked_iova=0x4000002000 revoke_status=0x0 revoke_events=0 revoked_frame_intact=1 sealed_publishes=15 sealed_revocations=15 detached=1 id_released=1 unit_shutdown_verified=1 bus_master_left=0 frames_returned=1 unmapped=1",
    *END,
]) + "\n"


class AudioIommuTest(unittest.TestCase):
    def test_valid_both_sources_and_backends(self):
        for backend, output in (("vtd", VTD), ("amdvi", AMDVI)):
            validate(output, backend, "pattern")
            validate(output.replace("source=pattern", "source=silence"), backend, "silence")
            with self.assertRaises(ValueError):
                validate(output.replace("source=pattern", "source=silence"), backend, "pattern")

    def test_permissions_data_and_order_are_required(self):
        for backend, output in (("vtd", VTD), ("amdvi", AMDVI)):
            for old, new in (
                ("read_only=8 write_only=7 read_write=0", "read_only=0 write_only=3 read_write=1"),
                ("validated_frames=6144", "validated_frames=2048"),
                ("revoked_iova=0x4000002000", "revoked_iova=0x4000003000"),
                ("revoked_frame_intact=1", "revoked_frame_intact=0"),
                ("frames_returned=1", "frames_returned=0"),
                ("positions=13", "positions=1"),
                ("output_positions=90", "output_positions=1"),
                ("master_q8=224", "master_q8=256"),
                ("copy_fault=1", "copy_fault=0"),
                ("revoked_running=1", "revoked_running=0"),
                ("guard_stop=1", "guard_stop=0"),
                ("peer_running=1", "peer_running=0"),
                ("duplex=1", "duplex=0"),
                (API, ""),
                (STREAM, ""),
                ("laps=7", "laps=1"),
                ("underruns=0", "underruns=1"),
                ("recorded=47000", "recorded=4000"),
                ("slow_reader_drops=9", "slow_reader_drops=0"),
                ("stall_restarts=2", "stall_restarts=0"),
                ("playback_frames=4096", "playback_frames=1024"),
                ("WOLFOS_BOOT_OK", ""),
                ("WOLFOS_PMM_AUDIT_OK", "WOLFOS_PMM_AUDIT_FAILED"),
            ):
                with self.subTest(backend=backend, old=old), self.assertRaises(ValueError):
                    validate(output.replace(old, new), backend, "pattern")
            with self.assertRaises(ValueError):
                validate(output + DRIVER + "\n", backend, "pattern")
            with self.assertRaises(ValueError):
                validate(output.replace(DRIVER + "\n", "") + DRIVER + "\n", backend, "pattern")

    def test_pcm_requires_both_distinct_exact_segments(self):
        mixed = b"".join(struct.pack("<hh", *mixed_sample(i + 7)) for i in range(4096))
        api = b"".join(struct.pack("<hh", *service_sample(i)) for i in range(4096))
        padding = bytes(64)
        program = b"".join(struct.pack("<hh", *mixed_programs(i)) for i in range(PLAYED))
        resumed = b"".join(struct.pack("<hh", *tone(1, i)) for i in range(RESUMED))
        start = padding + mixed + padding + api
        self.assertEqual(validate_api_pcm(start + padding + program + padding + resumed + padding), (4096, 4096))
        for bad in (program[:-4], program[:80000] + program[80004:], program[:80000] + program[79996:],
                    program[:80000] + bytes(4) + program[80004:], program + program[:4]):
            with self.assertRaises(ValueError):
                validate_api_pcm(start + padding + bad + padding + resumed + padding)
        for tail in (b"", padding, padding + resumed[4:], resumed, padding + resumed + resumed,
                     padding + resumed + padding + program[:4]):
            with self.assertRaises(ValueError):
                validate_api_pcm(start + padding + program + tail)
        after = padding + program + padding + resumed + padding
        for bad in (mixed, api, api + mixed, mixed[:4000] + api,
                    mixed + api[:3000], mixed + api[4096:8192] + api[:4096] + api[8192:], mixed + api + api, mixed + b"\x01\x02\x03\x04" + api,
                    mixed + api + b"\x01\x02\x03\x04"):
            with self.assertRaises(ValueError):
                validate_api_pcm(bad + after)

    def test_requester_and_sealed_invalidation(self):
        for backend, output in (
            ("vtd", VTD.replace("sid=0x0010", "sid=0x0008")),
            ("vtd", VTD.replace("gate_permits=1", "gate_permits=0")),
            ("amdvi", AMDVI.replace("sealed_revocations=15", "sealed_revocations=5")),
            ("amdvi", AMDVI.replace("request=driver_publish", "request=wrong", 1)),
            ("amdvi", AMDVI.replace("hda_on_blocking=1", "ahci_on_blocking=1")),
        ):
            with self.assertRaises(ValueError):
                validate(output, backend, "pattern")


if __name__ == "__main__":
    unittest.main()
