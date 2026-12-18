#!/usr/bin/env python3
"""Two simultaneously resident private Ring3 ELF roots on real QEMU APs."""
import re
import subprocess
import sys
import tempfile
from pathlib import Path

AP = re.compile(r"WOLFOS_SMP_APS_OK total=(\d+) bsp_lapic=(\d+) ap_acks=(\d+)")
HEX = r"(0x[0-9a-f]+)"
GUEST = re.compile(
    r"WOLFOS_AP_RING3_DUAL_GUEST slot=(\d+) index=(\d+) lapic=(\d+) "
    + rf"root={HEX} data={HEX} rsp0={HEX} first={HEX} final={HEX} traps=2 restored=1 lease="
    + ",".join([HEX] * 7)
)
PROOF = re.compile(
    r"WOLFOS_AP_RING3_DUAL_OK cpus=(\d+) bsp=(\d+) "
    + rf"boot_root={HEX} user_va={HEX} guests=2 overlap=1 held_refused=1 distinct_roots=2 "
    r"distinct_frames=14 first_traps=2 iret_returns=2 terminal_traps=2 "
    r"restored=2 scrubbed=14 freed=14 pmm_no_leak=1 revoked=1 double_free_denied=1"
)
FORBIDDEN = (
    "WOLFOS_AP_RING3_DUAL_ERROR", "WOLFOS_AP_RING3_ERROR", "WOLFOS_AP_RING3_TEST_FAILED",
    "WOLFOS_PANIC", "WOLFOS_EXCEPTION_GP", "WOLFOS_EXCEPTION_PF",
    "WOLFOS_EXCEPTION_DF", "WOLFOS_EXCEPTION_UD", "WOLFOS_SMP_TEST_FAILED",
    "WOLFOS_RING3_ERROR", "WOLFOS_USER_ELF_TEST_FAILED",
)


def validate(output: str, exit_code: int, cpus: int) -> bool:
    if cpus not in (3, 4) or exit_code != 33 or any(token in output for token in FORBIDDEN):
        return False
    lines = output.splitlines()
    if lines.count("WOLFOS_BOOT_OK") != 1:
        return False
    ap_rows = [line for line in lines if "WOLFOS_SMP_APS_OK" in line]
    guest_rows = [line for line in lines if "WOLFOS_AP_RING3_DUAL_GUEST" in line]
    proof_rows = [line for line in lines if "WOLFOS_AP_RING3_DUAL_OK" in line]
    if len(ap_rows) != 1 or len(guest_rows) != 2 or len(proof_rows) != 1:
        return False
    ap, proof = AP.fullmatch(ap_rows[0]), PROOF.fullmatch(proof_rows[0])
    guests = [GUEST.fullmatch(row) for row in guest_rows]
    if not ap or not proof or any(g is None for g in guests):
        return False
    order = [lines.index(row) for row in [ap_rows[0], "WOLFOS_BOOT_OK", *guest_rows, proof_rows[0]]]
    if order != sorted(order):
        return False
    total, bsp, acks = map(int, ap.groups())
    proof_cpus, proof_bsp = map(int, proof.groups()[:2])
    boot, user_va = (int(v, 16) for v in proof.groups()[2:])
    if (total, acks, proof_cpus, proof_bsp) != (cpus, cpus - 1, cpus, bsp) or not 0 <= bsp < cpus:
        return False
    def phys(v):
        return 0 < v < 1 << 52 and v % 4096 == 0
    if not phys(boot) or not 0 < user_va < 0x800000000000 or user_va % 4096 or user_va % (1 << 39) != 0x402000:
        return False
    indices, lapics, stacks, frames = set(), set(), [], []
    for slot, match in enumerate(guests):
        vals = match.groups()
        number, index, lapic = map(int, vals[:3])
        root, data, rsp0, first, final, *lease = (int(v, 16) for v in vals[3:])
        if number != slot or not 0 <= index < cpus or not 0 <= lapic < cpus or lapic == bsp:
            return False
        if index in indices or lapic in lapics or (first, final) != ((0x11, 0x22), (0x33, 0x44))[slot]:
            return False
        if not all(map(phys, lease)) or root != lease[6] or data != lease[4]:
            return False
        if not 0xffff800000004000 <= rsp0 <= 0xffffffffffffffff or rsp0 % 16:
            return False
        indices.add(index)
        lapics.add(lapic)
        stacks.append(rsp0)
        frames.extend(lease)
    return len(set(frames)) == 14 and boot not in frames and abs(stacks[0] - stacks[1]) >= 16 * 1024


def run(iso: Path, cpus: int) -> bool:
    with tempfile.TemporaryDirectory(prefix="wolfos-dual-ap-elf-") as tmp:
        logfile = Path(tmp) / "serial.log"
        cmd = [
            "qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", str(cpus),
            "-cdrom", str(iso.resolve()), "-boot", "d", "-serial", f"file:{logfile}",
            "-display", "none", "-no-reboot", "-device", "isa-debug-exit,iobase=0xf4,iosize=0x04",
        ]
        try:
            result = subprocess.run(cmd, capture_output=True, timeout=90, check=False)
        except (subprocess.TimeoutExpired, FileNotFoundError) as error:
            print(f"FAIL: {cpus} vCPUs: {error}")
            print(logfile.read_text(errors="replace") if logfile.exists() else "")
            return False
        output = logfile.read_text(errors="replace") if logfile.exists() else ""
        print(output)
        if not validate(output, result.returncode, cpus):
            print(f"FAIL: dual AP ELF evidence, QEMU exit={result.returncode}, cpus={cpus}")
            print(result.stderr.decode(errors="replace"))
            return False
        print(f"PASS ({cpus} vCPUs): two APs, distinct private CPL3 roots, both traps before exit, exact 14-frame reap")
        return True


def main() -> int:
    if len(sys.argv) != 2 or not Path(sys.argv[1]).is_file():
        print("Usage: ap_ring3_dual_elf_smoke.py ISO")
        return 2
    iso = Path(sys.argv[1])
    return 0 if all([run(iso, cpus) for cpus in (3, 4)]) else 1


if __name__ == "__main__":
    sys.exit(main())
