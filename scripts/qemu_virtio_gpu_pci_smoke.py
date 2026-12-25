#!/usr/bin/env python3
"""Require genuine QEMU virtio-vga PCI capability proof, not a host mock.

The ordinary PCI modes are read-only. --size requires a QEMU-only, bounded,
fully restored BAR-size probe. --mmio additionally proves one volatile
read-only common-config MMIO mapping, and --device adds GPU-specific
scanout/capset reads. --preflight adds GPU feature-bank and controlq
capacity readback. --bank1 adds a QEMU-only two-write selector
transaction with exact rollback. --negotiate adds the feature handshake
and mandatory reset. All pages unmap before boot. No DMA, configured queues,
physical GPU, disk, or driver binding.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

GPU = re.compile(
    r"WOLFOS_GPU_DETECTED vendor=1af4 device=1050 bus=[0-9a-f]{2} slot=[0-9a-f]{2}"
)
MODEL = "WOLFOS_GPU_MODEL vendor=1af4 device=1050 model=virtio-gpu"
POLICY = (
    "WOLFOS_GPU_DRIVER_POLICY vendor=1af4 device=1050 "
    "family=virtio native=none cfg_write=0"
)
CAPS = re.compile(
    r"WOLFOS_VIRTIO_GPU_PCI_CAPS_OK vendor=1af4 device=1050 "
    r"common=([0-5]) notify=([0-5]) isr=([0-5]) device=([0-5]) "
    r"multiplier=([1-9][0-9]{0,9}) cap_reads=64 cfg_writes=0 dma=0 accel=0"
)
BARS = re.compile(
    r"WOLFOS_VIRTIO_GPU_BARS_OK common=(io|mem32|mem64) "
    r"notify=(io|mem32|mem64) isr=(io|mem32|mem64) "
    r"device=(io|mem32|mem64) cfg_writes=0 bar_probe_writes=0 mmio=0 dma=0"
)
SIZE = re.compile(
    r"WOLFOS_VIRTIO_GPU_BAR_SIZE_OK kind=(io|mem32|mem64) "
    r"bytes=([1-9][0-9]{0,19}) common_offset=([0-9]{1,10}) common_length=([1-9][0-9]{0,9}) "
    r"command_writes=2 bar_writes=(2|4) restored=1 decode_stopped=1 mmio=0 dma=0"
)
MMIO = re.compile(
    r"WOLFOS_VIRTIO_GPU_COMMON_MMIO_OK queues=([1-9][0-9]{0,2}) "
    r"status=([0-9]{1,3}) generation=([0-9]{1,3}) "
    r"ro=1 uc=1 pages=1 writes=0 dma=0"
)
DEVICE = re.compile(
    r"WOLFOS_VIRTIO_GPU_DEVICE_MMIO_OK scanouts=([1-9][0-9]?) "
    r"capsets=([0-9]{1,10}) events=([0-9]) "
    r"ro=1 uc=1 pages=1 writes=0 dma=0"
)
PREFLIGHT = re.compile(
    r"WOLFOS_VIRTIO_GPU_TRANSPORT_PREFLIGHT_OK feature_select=0 "
    r"features=([0-9]{1,10}) edid=([01]) queue_select=0 queue_size=([1-9][0-9]{0,4}) "
    r"queue_enabled=0 status=0 ro=1 uc=1 pages=1 writes=0 dma=0"
)
BANK1 = re.compile(
    r"WOLFOS_VIRTIO_GPU_FEATURE_BANK1_TX_OK bank0=([0-9]{1,10}) "
    r"bank1=([0-9]{1,10}) version1=1 selector_writes=2 restored=1 "
    r"status=0 queue_enabled=0 dma=0"
)
NEGOTIATION = re.compile(
    r"WOLFOS_VIRTIO_GPU_FEATURE_NEGOTIATION_OK accepted_version1=([01]) "
    r"ack=1 driver=3 features_ok=11 status_writes=5 feature_writes=1 "
    r"selector_writes=2 reset=0 queue_enabled=0 dma=0"
)
CONTROLQ = re.compile(
    r"WOLFOS_VIRTIO_GPU_CONTROLQ_RO_OK queues=([1-9][0-9]{0,4}) selected=0 "
    r"size=([1-9][0-9]{0,4}) notify_off=([0-9]{1,5}) "
    r"desc=0 driver=0 device=0 enabled=0 layout_n=([1-9][0-9]{0,4}) "
    r"desc_bytes=([1-9][0-9]{0,4}) avail_bytes=([1-9][0-9]{0,4}) "
    r"used_bytes=([1-9][0-9]{0,4}) ro=1 uc=1 pages=1 writes=0 dma=0"
)
CONTROLQ_PMM = re.compile(
    r"WOLFOS_VIRTIO_GPU_CONTROLQ_PMM_OK layout_n=([1-9][0-9]{0,2}) "
    r"frames_allocated=3 frames_released=3 disjoint=1 zeroed=1 "
    r"pmm_leak=0 no_queue=1 dma=0"
)
CONTROLQ_TX = re.compile(
    r"WOLFOS_VIRTIO_GPU_CONTROLQ_TX_OK layout_n=([1-9][0-9]{0,2}) "
    r"desc_written=1 avail_written=1 used_written=1 queue_enabled=1 "
    r"features_ok=11 driver_ok=0 notify=0 reset=0 queue_disabled=1 "
    r"frames_released=3 pmm_leak=0 qemu_only=1"
)
NOTIFY_RO = re.compile(
    r"WOLFOS_VIRTIO_GPU_NOTIFY_RO_OK queue=0 notify_off=([0-9]{1,5}) "
    r"multiplier=([1-9][0-9]{0,9}) cap_offset=([0-9]{1,10}) "
    r"cap_length=([1-9][0-9]{0,9}) physical_bounded=1 ro=1 "
    r"notify_reads=0 writes=0 dma=0"
)
DISPLAY_INFO = re.compile(
    r"WOLFOS_VIRTIO_GPU_DISPLAY_INFO_OK req=256 resp=4353 "
    r"used_idx=1 used_head=0 used_len=408 scanout0_enabled=([01]) "
    r"width=([0-9]{1,5}) height=([0-9]{1,5}) notify_writes=1 "
    r"driver_ok=15 reset=0 queue_disabled=1 frames_allocated=5 "
    r"frames_released=5 response_dma_verified=1 pmm_leak=0 qemu_only=1"
)
# Separate truthfully accounted nine-frame backing feature. Existing five-frame
# QEMU proofs keep their original strict matcher and invocation unchanged.
DISPLAY_INFO_NINE = re.compile(DISPLAY_INFO.pattern.replace(
    "frames_allocated=5", "frames_allocated=9"
).replace("frames_released=5", "frames_released=9"))

# The dual-head drawing proof (ADR-0391): 5 queue pages and two heads' 768
# backing pages each.
# Five queue pages, the first head's 1024x768 backing, the second head's
# backing for its largest mode, 1920x1080 (ADR-0396).
DUAL_HEAD_FRAMES = 5 + 768 + 2025


def display_info_pattern(frames: int) -> re.Pattern:
    """GET_DISPLAY_INFO's line for a proof that holds `frames` pages."""
    if frames == 5:
        return DISPLAY_INFO
    if frames == 9:
        return DISPLAY_INFO_NINE
    return re.compile(DISPLAY_INFO.pattern.replace("frames_allocated=5", f"frames_allocated={frames}")
                      .replace("frames_released=5", f"frames_released={frames}"))


FORBIDDEN = (
    "WOLFOS_VIRTIO_GPU_PCI_CAPS_FAIL",
    "WOLFOS_VIRTIO_GPU_BARS_FAIL", "bar_probe_writes=1", "mmio=1",
    "WOLFOS_VIRTIO_GPU_BAR_SIZE_FAIL",
    "WOLFOS_VIRTIO_GPU_BAR_SIZE_TEST_FAILED",
    "WOLFOS_VIRTIO_GPU_COMMON_MMIO_FAIL",
    "WOLFOS_VIRTIO_GPU_COMMON_MMIO_TEST_FAILED",
    "WOLFOS_VIRTIO_GPU_DEVICE_MMIO_FAIL",
    "WOLFOS_VIRTIO_GPU_DEVICE_MMIO_TEST_FAILED",
    "WOLFOS_VIRTIO_GPU_TRANSPORT_PREFLIGHT_FAIL",
    "WOLFOS_VIRTIO_GPU_TRANSPORT_PREFLIGHT_TEST_FAILED",
    "WOLFOS_VIRTIO_GPU_FEATURE_BANK1_TX_FAIL",
    "WOLFOS_VIRTIO_GPU_FEATURE_BANK1_TX_TEST_FAILED",
    "WOLFOS_VIRTIO_GPU_FEATURE_NEGOTIATION_FAIL",
    "WOLFOS_VIRTIO_GPU_FEATURE_NEGOTIATION_TEST_FAILED",
    "WOLFOS_VIRTIO_GPU_CONTROLQ_RO_FAIL",
    "WOLFOS_VIRTIO_GPU_CONTROLQ_RO_TEST_FAILED",
    "WOLFOS_VIRTIO_GPU_CONTROLQ_PMM_FAIL",
    "WOLFOS_VIRTIO_GPU_CONTROLQ_PMM_TEST_FAILED",
    "WOLFOS_VIRTIO_GPU_CONTROLQ_TX_FAIL",
    "WOLFOS_VIRTIO_GPU_CONTROLQ_TX_TEST_FAILED",
    "WOLFOS_VIRTIO_GPU_NOTIFY_RO_FAIL",
    "WOLFOS_VIRTIO_GPU_NOTIFY_RO_TEST_FAILED",
    "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_FAIL",
    "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_TEST_FAILED",
    "WOLFOS_VIRTIO_GPU_PCI_TEST_FAILED",
    "WOLFOS_GPU_DRIVER_LOADED", "WOLFOS_PANIC",
    "WOLFOS_EXCEPTION_GP", "WOLFOS_EXCEPTION_PF", "WOLFOS_EXCEPTION_DF",
    "cfg_writes=1", "dma=1", "accel=1", "native_accel=1",
    "driver_loaded=1", "WOLFOS_PCI_TEST_FAILED",
)


def validate(output: str, exit_code: int, require_bars: bool = False,
             require_size: bool = False, require_mmio: bool = False,
             require_device: bool = False,
             require_preflight: bool = False,
             require_bank1: bool = False,
             require_negotiation: bool = False,
             require_controlq: bool = False,
             require_pmm: bool = False,
             require_queue_tx: bool = False,
             require_notify_ro: bool = False,
             require_display_info: bool = False,
             display_frames: int = 5) -> bool:
    if display_frames not in (5,9,DUAL_HEAD_FRAMES):
        return False
    require_notify_ro = require_notify_ro or require_display_info
    require_queue_tx = require_queue_tx or require_notify_ro
    require_pmm = require_pmm or require_queue_tx
    require_controlq = require_controlq or require_pmm
    require_negotiation = require_negotiation or require_controlq
    require_bank1 = require_bank1 or require_negotiation
    require_preflight = require_preflight or require_bank1
    require_device = require_device or require_preflight
    require_mmio = require_mmio or require_device
    require_size = require_size or require_mmio
    require_bars = require_bars or require_size
    rows = output.splitlines()
    if exit_code != 33 or rows.count("WOLFOS_BOOT_OK") != 1:
        return False
    if any(word in output for word in FORBIDDEN):
        return False
    gpu = [i for i, row in enumerate(rows) if GPU.fullmatch(row)]
    model = [i for i, row in enumerate(rows) if row.startswith("WOLFOS_GPU_MODEL ")]
    policy = [i for i, row in enumerate(rows) if row == POLICY]
    caps = [(i, CAPS.fullmatch(row)) for i, row in enumerate(rows)
            if row.startswith("WOLFOS_VIRTIO_GPU_PCI_CAPS_OK ")]
    bars = [(i, BARS.fullmatch(row)) for i, row in enumerate(rows)
            if row.startswith("WOLFOS_VIRTIO_GPU_BARS_OK ")]
    size = [(i, SIZE.fullmatch(row)) for i, row in enumerate(rows)
            if row.startswith("WOLFOS_VIRTIO_GPU_BAR_SIZE_OK ")]
    size_test = [i for i, row in enumerate(rows)
                 if row == "WOLFOS_VIRTIO_GPU_BAR_SIZE_TEST_OK"]
    mmio = [(i, MMIO.fullmatch(row)) for i, row in enumerate(rows)
            if row.startswith("WOLFOS_VIRTIO_GPU_COMMON_MMIO_OK ")]
    mmio_test = [i for i, row in enumerate(rows)
                 if row == "WOLFOS_VIRTIO_GPU_COMMON_MMIO_TEST_OK"]
    device = [(i, DEVICE.fullmatch(row)) for i, row in enumerate(rows)
              if row.startswith("WOLFOS_VIRTIO_GPU_DEVICE_MMIO_OK ")]
    device_test = [i for i, row in enumerate(rows)
                   if row == "WOLFOS_VIRTIO_GPU_DEVICE_MMIO_TEST_OK"]
    preflight = [(i, PREFLIGHT.fullmatch(row)) for i, row in enumerate(rows)
                 if row.startswith("WOLFOS_VIRTIO_GPU_TRANSPORT_PREFLIGHT_OK ")]
    preflight_test = [i for i, row in enumerate(rows)
                      if row == "WOLFOS_VIRTIO_GPU_TRANSPORT_PREFLIGHT_TEST_OK"]
    bank1 = [(i, BANK1.fullmatch(row)) for i, row in enumerate(rows)
             if row.startswith("WOLFOS_VIRTIO_GPU_FEATURE_BANK1_TX_OK ")]
    bank1_test = [i for i, row in enumerate(rows)
                  if row == "WOLFOS_VIRTIO_GPU_FEATURE_BANK1_TX_TEST_OK"]
    negotiation = [(i, NEGOTIATION.fullmatch(row)) for i, row in enumerate(rows)
                   if row.startswith("WOLFOS_VIRTIO_GPU_FEATURE_NEGOTIATION_OK ")]
    negotiation_test = [i for i, row in enumerate(rows)
                        if row == "WOLFOS_VIRTIO_GPU_FEATURE_NEGOTIATION_TEST_OK"]
    controlq = [(i, CONTROLQ.fullmatch(row)) for i, row in enumerate(rows)
                if row.startswith("WOLFOS_VIRTIO_GPU_CONTROLQ_RO_OK ")]
    controlq_test = [i for i, row in enumerate(rows)
                     if row == "WOLFOS_VIRTIO_GPU_CONTROLQ_RO_TEST_OK"]
    pmm = [(i, CONTROLQ_PMM.fullmatch(row)) for i, row in enumerate(rows)
           if row.startswith("WOLFOS_VIRTIO_GPU_CONTROLQ_PMM_OK ")]
    pmm_test = [i for i, row in enumerate(rows)
                if row == "WOLFOS_VIRTIO_GPU_CONTROLQ_PMM_TEST_OK"]
    queue_tx = [(i, CONTROLQ_TX.fullmatch(row)) for i, row in enumerate(rows)
                if row.startswith("WOLFOS_VIRTIO_GPU_CONTROLQ_TX_OK ")]
    queue_tx_test = [i for i, row in enumerate(rows)
                     if row == "WOLFOS_VIRTIO_GPU_CONTROLQ_TX_TEST_OK"]
    notify_ro = [(i, NOTIFY_RO.fullmatch(row)) for i, row in enumerate(rows)
                 if row.startswith("WOLFOS_VIRTIO_GPU_NOTIFY_RO_OK ")]
    notify_ro_test = [i for i, row in enumerate(rows)
                      if row == "WOLFOS_VIRTIO_GPU_NOTIFY_RO_TEST_OK"]
    display_pattern = display_info_pattern(display_frames)
    display_info = [(i, display_pattern.fullmatch(row)) for i, row in enumerate(rows)
                    if row.startswith("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_OK ")]
    display_info_test = [i for i, row in enumerate(rows)
                         if row == "WOLFOS_VIRTIO_GPU_DISPLAY_INFO_TEST_OK"]
    pci = [i for i, row in enumerate(rows) if row == "WOLFOS_PCI_TEST_OK"]
    proof = [i for i, row in enumerate(rows)
             if row == "WOLFOS_VIRTIO_GPU_PCI_TEST_OK"]
    fb = [i for i, row in enumerate(rows)
          if row.startswith("WOLFOS_FRAMEBUFFER_OK ")]
    if (len(gpu), len(model), len(policy), len(caps), len(pci), len(proof), len(fb)) != (1,1,1,1,1,1,1):
        return False
    if rows[model[0]] != MODEL:
        return False
    if caps[0][1] is None or int(caps[0][1].group(5)) > 0xffffffff:
        return False
    if require_bars and (len(bars) != 1 or bars[0][1] is None):
        return False
    if not require_bars and bars:
        return False
    if require_size and (len(size) != 1 or size[0][1] is None or len(size_test) != 1):
        return False
    if not require_size and (size or size_test):
        return False
    if require_mmio and (len(mmio) != 1 or mmio[0][1] is None or len(mmio_test) != 1):
        return False
    if not require_mmio and (mmio or mmio_test):
        return False
    if require_device and (len(device) != 1 or device[0][1] is None or len(device_test) != 1):
        return False
    if not require_device and (device or device_test):
        return False
    if require_preflight and (len(preflight) != 1 or preflight[0][1] is None
                             or len(preflight_test) != 1):
        return False
    if not require_preflight and (preflight or preflight_test):
        return False
    if require_bank1 and (len(bank1) != 1 or bank1[0][1] is None
                          or len(bank1_test) != 1):
        return False
    if not require_bank1 and (bank1 or bank1_test):
        return False
    if require_negotiation and (len(negotiation) != 1 or negotiation[0][1] is None
                                or len(negotiation_test) != 1):
        return False
    if not require_negotiation and (negotiation or negotiation_test):
        return False
    if require_controlq and (len(controlq) != 1 or controlq[0][1] is None
                             or len(controlq_test) != 1):
        return False
    if not require_controlq and (controlq or controlq_test):
        return False
    if require_pmm and (len(pmm) != 1 or pmm[0][1] is None or len(pmm_test) != 1):
        return False
    if not require_pmm and (pmm or pmm_test):
        return False
    if require_queue_tx and (len(queue_tx) != 1 or queue_tx[0][1] is None
                             or len(queue_tx_test) != 1):
        return False
    if not require_queue_tx and (queue_tx or queue_tx_test):
        return False
    if require_notify_ro and (len(notify_ro) != 1 or notify_ro[0][1] is None
                              or len(notify_ro_test) != 1):
        return False
    if not require_notify_ro and (notify_ro or notify_ro_test):
        return False
    if require_display_info and (
        len(display_info) != 1 or display_info[0][1] is None
        or len(display_info_test) != 1
    ):
        return False
    if not require_display_info and (display_info or display_info_test):
        return False
    if not (gpu[0] < model[0] < policy[0] < caps[0][0] < pci[0] < proof[0]
            < fb[0] < rows.index("WOLFOS_BOOT_OK")):
        return False
    if require_bars and not (caps[0][0] < bars[0][0] < pci[0]):
        return False
    if require_bars:
        kinds = {}
        for index, kind in zip(caps[0][1].groups()[:4], bars[0][1].groups()):
            index = int(index)
            if index in kinds and kinds[index] != kind:
                return False
            kinds[index] = kind
        for index, kind in kinds.items():
            if kind == "mem64" and (index == 5 or index + 1 in kinds):
                return False
    if require_size:
        if not (bars[0][0] < size[0][0] < pci[0] < proof[0]
                < size_test[0] < fb[0]):
            return False
        parsed = size[0][1]
        kind, bytes_txt, offset_txt, length_txt, bar_writes = parsed.groups()
        bytes_count, offset, length = int(bytes_txt), int(offset_txt), int(length_txt)
        if (kind != bars[0][1].group(1) or bytes_count > (1 << (63 if kind == "mem64" else 31))
                or offset > 0xffffffff or length < 56 or length > 0xffffffff
                or offset % 4 != 0 or offset + length > 0xffffffff):
            return False
        if (bytes_count & (bytes_count - 1)) != 0 or offset + length > bytes_count:
            return False
        if (kind == "mem64") != (bar_writes == "4"):
            return False
        if require_mmio:
            if kind == "io" or not (size_test[0] < mmio[0][0]
                                    < mmio_test[0] < fb[0]):
                return False
            queues, status, generation = map(int, mmio[0][1].groups())
            if not (1 <= queues <= 256 and 0 <= status <= 255
                    and status & ~0xcf == 0 and 0 <= generation <= 255):
                return False
            if bytes_count < 4096 or offset % 4096 + length > 4096:
                return False
            if require_device:
                if caps[0][1].group(1) != caps[0][1].group(4):
                    return False
                if not (mmio_test[0] < device[0][0] < device_test[0] < fb[0]):
                    return False
                scanouts, capsets, events = map(int, device[0][1].groups())
                if not (1 <= scanouts <= 16 and
                        0 <= capsets <= 0xffffffff and events in (0, 1)):
                    return False
                if require_preflight:
                    if not (device_test[0] < preflight[0][0]
                            < preflight_test[0] < fb[0]):
                        return False
                    feature_bits, edid_bit, queue_size = map(
                        int, preflight[0][1].groups())
                    if not (0 <= feature_bits <= 0xffffffff and
                            int(bool(feature_bits & 2)) == edid_bit and
                            1 <= queue_size <= 32768):
                        return False
                    if require_bank1:
                        if not (preflight_test[0] < bank1[0][0]
                                < bank1_test[0] < fb[0]):
                            return False
                        bank0_bits, bank1_bits = map(int, bank1[0][1].groups())
                        if not (bank0_bits == feature_bits and
                                0 <= bank1_bits <= 0xffffffff and
                                bank1_bits & 1 == 1):
                            return False
                        if require_negotiation:
                            if not (bank1_test[0] < negotiation[0][0]
                                    < negotiation_test[0] < fb[0]):
                                return False
                            if negotiation[0][1].group(1) != "1":
                                return False
                            if require_controlq:
                                if not (negotiation_test[0] < controlq[0][0]
                                        < controlq_test[0] < fb[0]):
                                    return False
                                (nqueues, advertised, notify_offset, selected,
                                 desc_bytes, avail_bytes, used_bytes) = map(
                                    int, controlq[0][1].groups())
                                chosen = min(advertised, 256)
                                if not (nqueues == queues and nqueues >= 2 and
                                        advertised == queue_size and
                                        2 <= advertised <= 32768 and
                                        advertised & (advertised-1) == 0 and
                                        0 <= notify_offset <= 65535 and
                                        selected == chosen and
                                        desc_bytes == 16*chosen and
                                        avail_bytes == 6+2*chosen and
                                        used_bytes == 6+8*chosen):
                                    return False
                                if require_pmm:
                                    if not (controlq_test[0] < pmm[0][0]
                                            < pmm_test[0] < fb[0]):
                                        return False
                                    if int(pmm[0][1].group(1)) != chosen:
                                        return False
                                    if require_queue_tx:
                                        if not (pmm_test[0] < queue_tx[0][0]
                                                < queue_tx_test[0] < fb[0]):
                                            return False
                                        if int(queue_tx[0][1].group(1)) != chosen:
                                            return False
                                        if require_notify_ro:
                                            if not (queue_tx_test[0] < notify_ro[0][0]
                                                    < notify_ro_test[0] < fb[0]):
                                                return False
                                            (notify_off, multiplier,
                                             cap_offset, cap_length) = map(
                                                int, notify_ro[0][1].groups())
                                            if not (
                                                0 <= notify_off <= 65535 and
                                                notify_off == notify_offset and
                                                2 <= multiplier <= 0xffffffff and
                                                0 <= cap_offset <= 0xffffffff and
                                                2 <= cap_length <= 0xffffffff and
                                                cap_offset+cap_length <= 0xffffffff and
                                                multiplier == int(caps[0][1].group(5)) and
                                                multiplier >= 2 and
                                                multiplier & (multiplier-1) == 0 and
                                                cap_offset % 2 == 0 and
                                                cap_length >= 2 and
                                                cap_offset+cap_length <= bytes_count and
                                                notify_off*multiplier+2 <= cap_length
                                            ):
                                                return False
                                            if require_display_info:
                                                if not (notify_ro_test[0] < display_info[0][0]
                                                        < display_info_test[0] < fb[0]):
                                                    return False
                                                enabled,width,height=map(
                                                    int,display_info[0][1].groups())
                                                if not (0 <= width <= 16384 and
                                                        0 <= height <= 16384 and
                                                        (enabled == 0 or
                                                         (width > 0 and height > 0))):
                                                    return False
    # Capability BAR indices and nonzero notification multiplier are
    # validated by the genuine kernel parser. No driver binding claimed.
    return True


def main() -> int:
    if (len(sys.argv) not in (2, 3) or
            (len(sys.argv) == 3 and sys.argv[2] not in ("--bars", "--size", "--mmio", "--device", "--preflight", "--bank1", "--negotiate", "--controlq-ro", "--controlq-pmm", "--controlq-tx", "--notify-ro", "--display-info")) or
            not Path(sys.argv[1]).is_file()):
        print("Usage: qemu_virtio_gpu_pci_smoke.py ISO [--bars|--size|--mmio|--device|--preflight|--bank1|--negotiate|--controlq-ro|--controlq-pmm|--controlq-tx|--notify-ro|--display-info]")
        return 2
    require_display_info = len(sys.argv) == 3 and sys.argv[2] == "--display-info"
    require_notify_ro = len(sys.argv) == 3 and sys.argv[2] in ("--notify-ro", "--display-info")
    require_queue_tx = len(sys.argv) == 3 and sys.argv[2] in ("--controlq-tx", "--notify-ro", "--display-info")
    require_pmm = len(sys.argv) == 3 and sys.argv[2] in ("--controlq-pmm", "--controlq-tx", "--notify-ro", "--display-info")
    require_controlq = len(sys.argv) == 3 and sys.argv[2] in ("--controlq-ro", "--controlq-pmm", "--controlq-tx", "--notify-ro", "--display-info")
    require_negotiation = len(sys.argv) == 3 and sys.argv[2] in ("--negotiate", "--controlq-ro", "--controlq-pmm", "--controlq-tx", "--notify-ro", "--display-info")
    require_bank1 = len(sys.argv) == 3 and sys.argv[2] in ("--bank1", "--negotiate", "--controlq-ro", "--controlq-pmm", "--controlq-tx", "--notify-ro", "--display-info")
    require_preflight = len(sys.argv) == 3 and sys.argv[2] in ("--preflight", "--bank1", "--negotiate", "--controlq-ro", "--controlq-pmm", "--controlq-tx", "--notify-ro", "--display-info")
    require_device = len(sys.argv) == 3 and sys.argv[2] in ("--device", "--preflight", "--bank1", "--negotiate", "--controlq-ro", "--controlq-pmm", "--controlq-tx", "--notify-ro", "--display-info")
    require_mmio = len(sys.argv) == 3 and sys.argv[2] in ("--mmio", "--device", "--preflight", "--bank1", "--negotiate", "--controlq-ro", "--controlq-pmm", "--controlq-tx", "--notify-ro", "--display-info")
    require_size = len(sys.argv) == 3 and sys.argv[2] in ("--size", "--mmio", "--device", "--preflight", "--bank1", "--negotiate", "--controlq-ro", "--controlq-pmm", "--controlq-tx", "--notify-ro", "--display-info")
    require_bars = len(sys.argv) == 3
    with tempfile.TemporaryDirectory(prefix="wolfos-virtio-gpu-pci-") as directory:
        serial_log = Path(directory) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "1",
            "-vga", "none", "-device", "virtio-vga",
            "-cdrom", str(Path(sys.argv[1]).resolve()), "-boot", "d",
            "-serial", f"file:{serial_log}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            result = subprocess.run(cmd, capture_output=True,
                                    timeout=90, check=False)
        except (FileNotFoundError, subprocess.TimeoutExpired) as exc:
            print(f"FAIL: real QEMU virtio-vga PCI discovery: {exc}")
            print(serial_log.read_text(errors="replace") if serial_log.exists() else "")
            return 1
        output = serial_log.read_text(errors="replace") if serial_log.exists() else ""
        print(output)
        if not validate(output, result.returncode,
                        require_bars=require_bars, require_size=require_size,
                        require_mmio=require_mmio,
                        require_device=require_device,
                        require_preflight=require_preflight,
                        require_bank1=require_bank1,
                        require_negotiation=require_negotiation,
                        require_controlq=require_controlq,
                        require_pmm=require_pmm,
                        require_queue_tx=require_queue_tx,
                        require_notify_ro=require_notify_ro,
                        require_display_info=require_display_info):
            print(f"FAIL: no trustworthy virtio-vga PCI capability proof; exit={result.returncode}")
            print(result.stderr.decode(errors="replace"))
            return 1
        if require_display_info:
            print("PASS: genuine QEMU VirtIO-GPU GET_DISPLAY_INFO, one "
                  "writable response DMA, exact used completion and reset.")
        elif require_notify_ro:
            print("PASS: QEMU preferred PCI notify capability bounds and "
                  "queue0 address verified; no notify MMIO reads or writes.")
        elif require_queue_tx:
            print("PASS: QEMU controlq0 MMIO physical registration, enable, "
                  "full reset, three PMM frees; DRIVER_OK/notify never issued.")
        elif require_pmm:
            print("PASS: QEMU actual PMM frames allocated, zero readback, "
                  "and all 3 freed; no GPU queue registration or DMA.")
        elif require_controlq:
            print("PASS: QEMU controlq split-ring addresses read as zero, "
                  "bounded layout checked, one RO mapping unmapped; no DMA.")
        elif require_negotiation:
            print("PASS: genuine QEMU VirtIO feature handshake accepted, "
                  "mandatory reset completed, queues untouched, no DMA.")
        elif require_bank1:
            print("PASS: genuine QEMU VirtIO feature bank1 selected and "
                  "restored exactly; VERSION_1 observed; no DMA/queues.")
        elif require_preflight:
            print("PASS: genuine QEMU VirtIO common feature bank 0 and "
                  "control queue capacity inspected without MMIO writes or DMA.")
        elif require_device:
            print("PASS: genuine QEMU VirtIO GPU scanout/capset counts from "
                  "device-config RO page; restored, no DMA/physical GPU.")
        elif require_mmio:
            print("PASS: genuine QEMU virtio-vga one-page, non-cached RO common "
                  "register reads; mapping removed; no DMA or physical device.")
        elif require_size:
            print("PASS: genuine QEMU virtio-vga BAR-size probe with decode "
                  "disabled, command/BARs restored, no MMIO/DMA or physical device.")
        else:
            print("PASS: genuine QEMU virtio-vga 1af4:1050 PCI capabilities "
                  "read-only; no DMA/MMIO, driver load or physical GPU touched.")
    return 0

if __name__ == "__main__":
    sys.exit(main())
