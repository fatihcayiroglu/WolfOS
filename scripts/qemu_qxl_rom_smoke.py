#!/usr/bin/env python3
"""Strict physical QEMU QXL ROM BAR sizing proof, not a host mock.

Boots the qemu-qxl-rom flavor with QEMU's qxl-vga device. The kernel
sizes the ROM BAR (index 2) with decoder/bus-master disabled, writes
all-ones masks, restores BARs and COMMAND exactly, and only then
reports the aperture; it then transiently maps the ROM, copies it,
unmaps, and parses the mode list with the pure QXL ROM contract. No
mode setting, DMA, or native driver binding is claimed in this stage.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

GPU = re.compile(
    r"WOLFOS_GPU_DETECTED vendor=1b36 device=0100 bus=[0-9a-f]{2} slot=[0-9a-f]{2}"
)
MODEL = "WOLFOS_GPU_MODEL vendor=1b36 device=0100 model=qemu-qxl"
POLICY = (
    "WOLFOS_GPU_DRIVER_POLICY vendor=1b36 device=0100 "
    "family=qemu native=none cfg_write=0"
)
IDENTITY = re.compile(
    r"WOLFOS_GPU_IDENTITY vendor=1b36 device=0100 "
    r"subsystem_vendor=[0-9a-f]{4} subsystem_device=[0-9a-f]{4} "
    r"revision=[0-9a-f]{2} class=03 subclass=[0-9a-f]{2} prog_if=[0-9a-f]{2} "
    r"index=[0-9]+ stored=[01] cfg_write=0"
)
ROM_BAR = re.compile(
    r"WOLFOS_QXL_ROM_BAR_OK kind=mem32 bytes=([1-9][0-9]{0,19}) "
    r"command_writes=2 bar_writes=2 restored=1 decode_stopped=1 "
    r"mmio=0 dma=0"
)
ROM_MODES = re.compile(
    r"WOLFOS_QXL_ROM_MODES_OK channel=([0-9]+) modes=([1-9][0-9]*) "
    r"current_index=([0-9]+) bbox=([1-9][0-9]{0,4})x([1-9][0-9]{0,4}) "
    r"ro=1 uc=1 pages=([12]) writes=0 dma=0"
)
FORBIDDEN = (
    "WOLFOS_QXL_ROM_BAR_FAIL",
    "WOLFOS_QXL_ROM_MODES_FAIL",
    "WOLFOS_QXL_ROM_TEST_FAILED",
    "WOLFOS_PCI_TEST_FAILED",
    "WOLFOS_PANIC", "WOLFOS_EXCEPTION_GP", "WOLFOS_EXCEPTION_PF",
    "WOLFOS_EXCEPTION_DF", "WOLFOS_GPU_DRIVER_LOADED",
    "native_accel=1", "driver_loaded=1", "native_binding=1",
    "mmio=1", "dma=1",
)

def validate(output: str, exit_code: int) -> bool:
    rows = output.splitlines()
    if exit_code != 33 or rows.count("WOLFOS_BOOT_OK") != 1:
        return False
    gpu = [i for i, s in enumerate(rows) if GPU.fullmatch(s)]
    model = [i for i, s in enumerate(rows) if s.startswith("WOLFOS_GPU_MODEL ")]
    policy = [i for i, s in enumerate(rows)
              if s.startswith("WOLFOS_GPU_DRIVER_POLICY ")]
    identity = [(i, IDENTITY.fullmatch(s)) for i, s in enumerate(rows)
                if s.startswith("WOLFOS_GPU_IDENTITY ")]
    rom = [(i, ROM_BAR.fullmatch(s)) for i, s in enumerate(rows)
           if s.startswith("WOLFOS_QXL_ROM_BAR_OK ")]
    pci_ok = [i for i, s in enumerate(rows) if s == "WOLFOS_PCI_TEST_OK"]
    modes = [(i, ROM_MODES.fullmatch(s)) for i, s in enumerate(rows)
             if s.startswith("WOLFOS_QXL_ROM_MODES_OK ")]
    rom_test = [i for i, s in enumerate(rows) if s == "WOLFOS_QXL_ROM_TEST_OK"]
    fb = [i for i, s in enumerate(rows) if s.startswith("WOLFOS_FRAMEBUFFER_OK ")]
    if (len(gpu) != 1 or len(model) != 1 or rows[model[0]] != MODEL
            or len(policy) != 1 or rows[policy[0]] != POLICY
            or len(identity) != 1 or identity[0][1] is None
            or len(rom) != 1 or rom[0][1] is None
            or len(pci_ok) != 1 or len(modes) != 1 or modes[0][1] is None
            or len(rom_test) != 1 or len(fb) != 1):
        return False
    _channel, modes_txt, current_txt, max_w, max_h, pages_txt = modes[0][1].groups()
    if int(pages_txt) != int(rom[0][1].group(1)) // 4096:
        return False
    if int(modes_txt) > 160 or int(current_txt) >= int(modes_txt):
        return False
    if not (0 < int(max_w) <= 16384 and 0 < int(max_h) <= 16384):
        return False
    if any(token in output for token in FORBIDDEN):
        return False
    # QEMU registers the ROM BAR as 32-bit memory capped at QXL_ROM_SZ
    # (8192), sized to the page-aligned ROM image. Anything else is a
    # different BAR (e.g. multi-MiB VRAM) and proves nothing about QXL.
    aperture = int(rom[0][1].group(1))
    if aperture < 4096 or aperture > 8192 or aperture & (aperture - 1):
        return False
    if not (gpu[0] < model[0] < policy[0] < identity[0][0] < rom[0][0]
            < pci_ok[0] < modes[0][0] < rom_test[0] < fb[0]
            < rows.index("WOLFOS_BOOT_OK")):
        return False
    return True

def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: qemu_qxl_rom_smoke.py ISO")
        return 2
    with tempfile.TemporaryDirectory(prefix="wolfos-qemu-qxl-") as d:
        logfile = Path(d) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "1",
            "-vga", "none", "-device", "qxl-vga",
            "-cdrom", str(Path(sys.argv[1]).resolve()), "-boot", "d",
            "-serial", f"file:{logfile}", "-display", "none", "-no-reboot",
            "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            result = subprocess.run(cmd, capture_output=True,
                                    timeout=65, check=False)
        except (subprocess.TimeoutExpired, FileNotFoundError) as exc:
            print(f"FAIL: QEMU QXL ROM BAR proof: {exc}")
            print(logfile.read_text(errors="replace") if logfile.exists() else "")
            return 1
        output = logfile.read_text(errors="replace") if logfile.exists() else ""
        print(output)
        if not validate(output, result.returncode):
            print(f"FAIL: QXL ROM BAR evidence, QEMU exit={result.returncode}")
            print(result.stderr.decode(errors="replace"))
            return 1
        print("PASS: real QEMU qxl-vga ROM BAR sized with exact restore "
              "and ROM mode list enumerated from a transient mapping; "
              "no mode set or GPU acceleration claimed.")
    return 0

if __name__ == "__main__":
    sys.exit(main())
