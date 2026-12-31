#!/usr/bin/env python3
"""Start the normal ISO on QEMU machines dressed as the ones people have,
and write what each did as a row of the compatibility matrix (ADR-0600).

Each machine is QEMU with the devices, chipset, firmware and SMBIOS names of
the machine it stands for. None of this is VMware, VirtualBox or a physical
computer: their own firmware, device models and timing are not tested, and
the matrix says so in every row. What a row does prove is that the kernel
neither depends on QEMU-only devices nor fails on the others.

For each machine the desktop must come up and say where its input comes from
and why its devices are or are not used; where a keyboard is expected, the
terminal must answer `layout us` and `hw`, and `poweroff` must switch the
machine off. A machine expected to have no keyboard must say so instead.

usage: machine_matrix.py wolfos-normal.iso [--report FILE.md] [NAME...]
"""
from __future__ import annotations

import argparse
import os
import re
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass, field
from pathlib import Path

from qemu_desktop_session_smoke import Qmp
from qemu_wolfdisplay_dual_head_smoke import connected_loopback

OVMF_CODE = Path("/usr/share/OVMF/OVMF_CODE_4M.fd")
OVMF_VARS = Path("/usr/share/OVMF/OVMF_VARS_4M.fd")
VTD = ["-device", "intel-iommu,aw-bits=48,intremap=on,caching-mode=on"]
MACHINE = re.compile(
    r"^WOLFOS_MACHINE firmware=(\w+) cpu=(\S+) hypervisor=(\S+) keyboard=(\w+) pointer=(\w+) "
    r"iommu=(\w+) iommu_detail=(\S+) maker=\"([^\"]*)\" product=\"([^\"]*)\"$"
)
READY = re.compile(r"^WOLFOS_DESKTOP_READY width=(\d+) height=(\d+) .* keyboard=(\S+) pointer=(\S+) ")
BUILD = re.compile(r"^WOLFOS_BUILD commit=(\S+) clock=(\w+) disks=(\w+)$")


@dataclass
class Machine:
    name: str
    stands_for: str
    args: list[str]
    uefi: bool
    keyboard: str
    iommu: str
    maker: str = "QEMU"
    pointer: str = "ps2"
    attached: set[str] = field(default_factory=set)
    # Firmware tables added to QEMU's, by signature: their bodies.
    tables: dict[str, bytes] = field(default_factory=dict)
    iommu_detail: str | None = None
    # The devices the DMAR's reserved regions name, in order.
    reserved: tuple[str, ...] = ("00:14.0", "00:02.0")


def laptop_dmar(usb: bool = True) -> bytes:
    """The body of a DMAR shaped like an Intel laptop's (ADR-0603): one unit
    for the graphics device, one for everything else, and memory the
    firmware reserves for the USB controller and for graphics. The unit for
    everything else is the one to use (ADR-0607), and the memory reserved for
    the USB controller, which that unit translates, keeps it off before any
    register is touched; no unit is behind it anyway."""
    def endpoint(device: int, function: int) -> bytes:
        return bytes([1, 8, 0, 0, 0, 0, device, function])
    graphics_unit = struct.pack("<HHBBHQ", 0, 24, 0, 0, 0, 0xfed90000) + endpoint(2, 0)
    other_unit = struct.pack("<HHBBHQ", 0, 16, 1, 0, 0, 0xfed91000)
    usb_memory = struct.pack("<HHHHQQ", 1, 32, 0, 0, 0x3c000000, 0x3c01ffff) + endpoint(0x14, 0)
    graphics_memory = struct.pack("<HHHHQQ", 1, 32, 0, 0, 0x3d800000, 0x3fffffff) + endpoint(2, 0)
    # Host address width 39 (38 + 1), interrupt remapping, then the structures.
    return bytes([38, 1]) + bytes(10) + graphics_unit + other_unit + (usb_memory if usb else b"") + graphics_memory


MACHINES = [
    Machine("q35-bios", "QEMU q35, SeaBIOS", ["-M", "q35", "-vga", "std"], False, "ps2", "none_in_virtual_machine"),
    Machine("q35-uefi", "QEMU q35, OVMF", ["-M", "q35", "-vga", "std"], True, "ps2", "none_in_virtual_machine"),
    Machine(
        "vmware-bios", "VMware Workstation's devices (i440BX, SVGA II, e1000, EHCI), BIOS",
        ["-M", "pc", "-vga", "vmware", "-nic", "user,model=e1000", "-device", "usb-ehci",
         "-smbios", "type=1,manufacturer=VMware,, Inc.,product=VMware Virtual Platform"],
        False, "ps2", "none_in_virtual_machine", maker="VMware, Inc.",
    ),
    Machine(
        "vmware-uefi", "VMware Workstation's devices, EFI firmware",
        ["-M", "pc", "-vga", "vmware", "-nic", "user,model=e1000", "-device", "usb-ehci",
         "-smbios", "type=1,manufacturer=VMware,, Inc.,product=VMware7,,1"],
        True, "ps2", "none_in_virtual_machine", maker="VMware, Inc.",
    ),
    Machine(
        "virtualbox-bios", "VirtualBox's devices (PIIX3, VBE display, e1000, OHCI), BIOS",
        ["-M", "pc", "-vga", "std", "-nic", "user,model=e1000", "-device", "pci-ohci",
         "-smbios", "type=1,manufacturer=innotek GmbH,product=VirtualBox"],
        False, "ps2", "none_in_virtual_machine", maker="innotek GmbH",
    ),
    Machine(
        "virtualbox-uefi", "VirtualBox's devices, EFI firmware",
        ["-M", "pc", "-vga", "std", "-nic", "user,model=e1000", "-device", "pci-ohci",
         "-smbios", "type=1,manufacturer=innotek GmbH,product=VirtualBox"],
        True, "ps2", "none_in_virtual_machine", maker="innotek GmbH",
    ),
    Machine(
        "virtualbox-default-bios", "VirtualBox's defaults: PIIX3 without an HPET, VMSVGA, e1000, 2 CPUs, BIOS",
        ["-M", "pc,hpet=off", "-vga", "vmware", "-smp", "2", "-nic", "user,model=e1000", "-device", "pci-ohci",
         "-smbios", "type=1,manufacturer=innotek GmbH,product=VirtualBox"],
        False, "ps2", "none_in_virtual_machine", maker="innotek GmbH",
    ),
    Machine(
        "virtualbox-default-uefi", "VirtualBox's defaults: PIIX3 without an HPET, VMSVGA, e1000, 2 CPUs, EFI",
        ["-M", "pc,hpet=off", "-vga", "vmware", "-smp", "2", "-nic", "user,model=e1000", "-device", "pci-ohci",
         "-smbios", "type=1,manufacturer=innotek GmbH,product=VirtualBox"],
        True, "ps2", "none_in_virtual_machine", maker="innotek GmbH",
    ),
    Machine(
        "pc-no-ps2-uefi", "A newer PC: UEFI, no 8042, USB keyboard and mouse, no IOMMU",
        ["-M", "q35,i8042=off", "-vga", "std", "-smp", "4", "-device", "qemu-xhci", "-device", "usb-kbd",
         "-device", "usb-tablet"],
        True, "none", "none_in_virtual_machine", pointer="none",
    ),
    Machine(
        "pc-vtd-usb-uefi", "A newer PC with VT-d: UEFI, no 8042, USB keyboard and mouse",
        ["-M", "q35,i8042=off", "-vga", "std", "-smp", "4", *VTD, "-device", "qemu-xhci", "-device", "usb-kbd",
         "-device", "usb-mouse"],
        True, "usb", "usable", pointer="usb", attached={"xhci"},
    ),
    Machine(
        "pc-laptop-dmar-uefi", "An Intel laptop's DMAR: two VT-d units, memory reserved for USB and graphics",
        ["-M", "q35", "-vga", "std", "-smp", "4"],
        True, "ps2", "not_supported", tables={"DMAR": laptop_dmar()}, iommu_detail="firmware_reserves_dma_memory",
    ),
    Machine(
        "pc-laptop-dmar-gpu-memory-uefi",
        "The same DMAR with memory reserved for graphics only: the unit is chosen, read, and found not answering",
        ["-M", "q35", "-vga", "std", "-smp", "4"],
        True, "ps2", "not_supported", tables={"DMAR": laptop_dmar(usb=False)}, iommu_detail="unit_not_answering",
        reserved=("00:02.0",),
    ),
]


# A machine without a PS/2 mouse says so, which the desktop smokes forbid;
# these are what no machine here may say.
FAILURES = (b"WOLFOS_PANIC", b"WOLFOS_DESKTOP_UNAVAILABLE", b"WOLFOS_DESKTOP_ERROR", b"WOLFOS_DESKTOP_INPUT_LOST")


def wait_for(proc: subprocess.Popen, output: bytearray, marker: bytes, deadline: float, start: int = 0) -> None:
    while output.find(marker, start) < 0:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError(f"missing {marker!r}; tail={bytes(output[-1500:])!r}")
        if select.select([proc.stdout], [], [], min(remaining, 0.2))[0]:
            chunk = os.read(proc.stdout.fileno(), 4096)
            if not chunk:
                raise RuntimeError(f"QEMU serial EOF before {marker!r}")
            output.extend(chunk)
        elif proc.poll() is not None:
            raise RuntimeError(f"QEMU exited {proc.returncode} before {marker!r}")
        for failure in FAILURES:
            if failure in output:
                raise RuntimeError(f"{failure.decode()} on serial")


def keys(text: str) -> tuple[str, ...]:
    return tuple({" ": "spc"}.get(c, c) for c in text) + ("ret",)


def run(iso: Path, machine: Machine, work: Path) -> dict:
    firmware = []
    if machine.uefi:
        variables = work / "vars.fd"
        shutil.copyfile(OVMF_VARS, variables)
        firmware = ["-drive", f"if=pflash,format=raw,readonly=on,file={OVMF_CODE}",
                    "-drive", f"if=pflash,format=raw,file={variables}"]
    for signature, body in machine.tables.items():
        data = work / f"{signature}.bin"
        data.write_bytes(body)
        firmware += ["-acpitable", f"sig={signature},rev=1,oem_id=WOLFTS,data={data}"]
    host, guest = connected_loopback()
    command = ["qemu-system-x86_64", "-m", "1024M", *machine.args, *firmware,
               "-cdrom", str(iso), "-boot", "d", "-display", "none", "-serial", "stdio",
               "-monitor", "none", "-no-reboot",
               "-chardev", f"socket,id=wolfqmp,fd={guest.fileno()}", "-mon", "chardev=wolfqmp,mode=control"]
    if "-nic" not in machine.args:
        command += ["-nic", "none"]
    out = bytearray()
    proc = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, pass_fds=(guest.fileno(),))
    guest.close()
    row = {"machine": machine.name, "stands_for": machine.stands_for, "desktop": False,
           "terminal": False, "poweroff": False}
    try:
        deadline = time.monotonic() + 240
        qmp = Qmp(host, deadline)
        # The machine's line comes just before READY.
        wait_for(proc, out, b"WOLFOS_DESKTOP_READY ", deadline)
        wait_for(proc, out, b"\n", deadline, out.find(b"WOLFOS_DESKTOP_READY "))
        row["desktop"] = True
        if machine.keyboard != "none":
            start = len(out)
            qmp.keys(*keys("layout us"))
            wait_for(proc, out, b"WOLFOS_DESKTOP_COMMAND name=layout_us\r\n", deadline, start)
            qmp.keys(*keys("hw"))
            wait_for(proc, out, b"WOLFOS_DESKTOP_COMMAND name=hw\r\n", deadline, start)
            row["terminal"] = True
            qmp.keys(*keys("poweroff"))
            wait_for(proc, out, b"WOLFOS_ACPI_POWEROFF ", deadline, start)
            proc.wait(timeout=max(1, deadline - time.monotonic()))
            row["poweroff"] = proc.returncode == 0
        else:
            time.sleep(2)
    finally:
        if proc.poll() is None:
            proc.kill()
        proc.communicate()
        host.close()
    lines = [line.rstrip("\r") for line in out.decode(errors="replace").splitlines()]
    facts = [m for m in map(MACHINE.match, lines) if m]
    ready = [m for m in map(READY.match, lines) if m]
    build = [m for m in map(BUILD.match, lines) if m]
    if len(facts) != 1 or len(ready) != 1 or len(build) != 1:
        raise ValueError(f"{machine.name}: {len(facts)} machine lines, {len(ready)} ready lines, {len(build)} build lines")
    # A machine without an HPET runs without the network (ADR-0605).
    clock = "none" if any("hpet=off" in arg for arg in machine.args) else "hpet"
    if build[0][2] != clock:
        raise ValueError(f"{machine.name}: clock {build[0][2]}, wanted {clock}")
    firmware, cpu, hypervisor, keyboard, pointer, iommu, detail, maker, product = facts[0].groups()
    row.update(firmware=firmware, cpu=cpu, hypervisor=hypervisor, keyboard=keyboard, pointer=pointer,
               iommu=iommu, iommu_detail=detail, maker=maker, product=product,
               display=f"{ready[0][1]}x{ready[0][2]}",
               attached=sorted(set(re.findall(r"(?m)^WOLFOS_DEVICE_ATTACHED name=(\w+) ", "\n".join(lines)))))
    wanted = {"firmware": "uefi" if machine.uefi else "bios", "keyboard": machine.keyboard,
              "pointer": machine.pointer, "iommu": machine.iommu, "maker": machine.maker}
    if machine.iommu_detail:
        wanted["iommu_detail"] = machine.iommu_detail
    wrong = {key: (row[key], value) for key, value in wanted.items() if row[key] != value}
    if wrong:
        raise ValueError(f"{machine.name}: {wrong}")
    if machine.iommu != "usable" and (row["attached"] or "WOLFOS_DEVICES_NOT_USED reason=" not in "\n".join(lines)):
        raise ValueError(f"{machine.name}: a controller was used without a usable unit")
    # A unit that is not used is decided on before anything is written (ADR-0607).
    if machine.iommu != "usable" and any(line.startswith("WOLFOS_DEVICES_QUIET ") for line in lines):
        raise ValueError(f"{machine.name}: bus masters were stopped for a unit that is not used")
    if "DMAR" in machine.tables:
        reserved = [line for line in lines if line.startswith("WOLFOS_ACPI_DMAR_RESERVED ")]
        if [line.split(" first=")[1].split()[0] for line in reserved] != list(machine.reserved):
            raise ValueError(f"{machine.name}: the reserved regions were not told of: {reserved}")
    if not machine.attached <= set(row["attached"]):
        raise ValueError(f"{machine.name}: attached {row['attached']}, wanted {sorted(machine.attached)}")
    if machine.keyboard == "none":
        if "WOLFOS_DESKTOP_KEYBOARD_UNAVAILABLE reason=no_8042_and_no_usb_host" not in lines:
            raise ValueError(f"{machine.name}: no keyboard, but the desktop did not say so")
    elif not (row["terminal"] and row["poweroff"]):
        raise ValueError(f"{machine.name}: terminal {row['terminal']}, poweroff {row['poweroff']}")
    if any("WOLFOS_PANIC" in line or "WOLFOS_DESKTOP_UNAVAILABLE" in line for line in lines):
        raise ValueError(f"{machine.name}: the desktop failed")
    return row


def table(rows: list[dict]) -> str:
    head = ("| Machine (QEMU, not the real one) | Firmware | Display | Keyboard | Pointer | IOMMU | "
            "Controllers used | Terminal | Power off |\n|---|---|---|---|---|---|---|---|---|\n")
    body = "".join(
        f"| {r['stands_for']} | {r['firmware']} | {r['display']} | {r['keyboard']} | {r['pointer']} | "
        f"{r['iommu']} ({r['iommu_detail']}) | {', '.join(r['attached']) or 'none'} | "
        f"{'yes' if r['terminal'] else 'no keyboard'} | {'yes' if r['poweroff'] else 'not tried'} |\n"
        for r in rows)
    return head + body


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("iso", type=Path)
    parser.add_argument("names", nargs="*")
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    chosen = [m for m in MACHINES if not args.names or m.name in args.names]
    if args.names and len(chosen) != len(args.names):
        print(f"unknown machine; choose from {[m.name for m in MACHINES]}")
        return 2
    if any(m.uefi for m in chosen) and not OVMF_CODE.is_file():
        print(f"FAIL: OVMF missing at {OVMF_CODE}")
        return 2
    rows = []
    for machine in chosen:
        with tempfile.TemporaryDirectory(prefix="wolfos-matrix-") as work:
            try:
                row = run(args.iso.resolve(), machine, Path(work))
            except (OSError, ValueError, RuntimeError, TimeoutError, subprocess.TimeoutExpired) as error:
                print(f"FAIL: {error}")
                return 1
        rows.append(row)
        print(f"PASS ({machine.name}, QEMU): desktop {row['display']}, keyboard {row['keyboard']}, "
              f"pointer {row['pointer']}, iommu {row['iommu']} ({row['iommu_detail']}), "
              f"controllers {', '.join(row['attached']) or 'none'}", flush=True)
    report = table(rows)
    print(report)
    if args.report:
        args.report.write_text(report)
    return 0


if __name__ == "__main__":
    sys.exit(main())
