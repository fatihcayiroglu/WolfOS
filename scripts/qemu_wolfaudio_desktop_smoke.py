#!/usr/bin/env python3
"""Prove the real desktop's WolfAudio ABI and explicit PID consent.
No emulated audio hardware is presented. The positive PCM backend path
is model-tested separately; the desktop must not fake hardware.
"""
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

from qemu_desktop_session_smoke import Qmp, button, ready, rel, taskbar_point, wait_for


def command(qmp: Qmp, line: str) -> None:
    names = {" ": "spc", "&": "shift-7", ".": "dot", "/": "slash", ":": "shift-semicolon"}
    qmp.keys(*(names.get(c, c) for c in line), "ret")


def run(iso: Path, connected: bool = False) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-audio-desktop-") as tmp:
        socket = Path(tmp) / "qmp.sock"
        args = ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
                "-vga", "std", "-nic", "none", "-cdrom", str(iso.resolve()),
                "-boot", "d", "-serial", "stdio", "-monitor", "none", "-display", "none",
                "-no-reboot", "-action", "panic=shutdown"]
        host = guest = None
        if connected:
            from qemu_wolfdisplay_dual_head_smoke import connected_loopback
            host, guest = connected_loopback()
            args += ["-chardev", f"socket,id=wolfqmp,fd={guest.fileno()}", "-mon", "chardev=wolfqmp,mode=control"]
        else:
            args += ["-qmp", f"unix:{socket},server=on,wait=off"]
        try:
            proc = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE, bufsize=0, pass_fds=(guest.fileno(),) if guest else ())
        finally:
            if guest:
                guest.close()
        deadline = time.monotonic() + 180
        output = bytearray()
        try:
            qmp = Qmp(host if host else socket, deadline)
            def wait(marker: str, start: int = 0) -> None:
                wait_for(proc, output, marker.encode(), deadline, start=start)

            def enter(line: str, marker: str) -> None:
                start = len(output)
                command(qmp, line)
                wait(marker, start)

            def start_app(line: str) -> int:
                start = len(output)
                enter(line, "WOLFOS_APP_SPAWN name=audiocheck pid=")
                wait(" frames=", start)
                match = re.search(rb"WOLFOS_APP_SPAWN name=audiocheck pid=(\d+) frames=", output[start:])
                if not match:
                    raise ValueError("missing newly spawned audio program PID")
                return int(match[1])

            def check_exit(pid: int, status: int = 0) -> None:
                wait(f"WOLFOS_APP_EXIT name=audiocheck pid={pid} exit={status} cpl3=1 own_cr3=1 preemptive=1 ")
                # Look for this exact exit's leak proof, not an earlier one.
                marker = f"WOLFOS_APP_EXIT name=audiocheck pid={pid} exit={status} ".encode()
                off = output.index(marker)
                wait("pmm_no_leak=1\r\n", off)

            wait("WOLFOS_DESKTOP_READY ")
            wait("focus=terminal\r\n")
            r = ready(output.decode(errors="replace"))
            enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            first = start_app("run audiocheck check 100")
            check_exit(first)
            print("PASS: Ring 3 reports no audio hardware and default-deny microphone")

            x, y = taskbar_point(r, 2)
            qmp.send(*rel(x - r.centre[0], y - r.centre[1]))
            qmp.send(button(True))
            qmp.send(button(False))
            wait("WOLFOS_DESKTOP_WINDOW app=4 state=open\r\n")
            qmp.keys("down", "down", "left")
            wait("WOLFOS_DESKTOP_AUDIO volume=95 muted=0\r\n")
            qmp.keys("down", "right")
            wait("WOLFOS_DESKTOP_AUDIO volume=95 muted=1\r\n")
            wait("WOLFOS_DESKTOP_SETTINGS_SAVED file=settings.conf layout=us speed=1\r\n")
            # Focus WolfTerminal without changing pointer speed or layout.
            x2, y2 = taskbar_point(r, 0)
            qmp.send(*rel(x2-x, y2-y))
            qmp.send(button(True))
            qmp.send(button(False))
            wait("WOLFOS_DESKTOP_FOCUS window=2\r\n")
            second = start_app("run audiocheck consent 351 &")
            wait(f"WOLFOS_APP_SAVED pid={second} path=data/audiocheck/ready bytes=2")
            enter(f"mic allow {second}", f"WOLFOS_AUDIO_MIC pid={second} allowed=1\r\n")
            wait(f"WOLFOS_APP_SAVED pid={second} path=data/audiocheck/granted bytes=2")
            enter(f"mic deny {second}", f"WOLFOS_AUDIO_MIC pid={second} allowed=0\r\n")
            check_exit(second)
            print("PASS: saved desktop controls reached CPL3; grant and revoke changed capture authorization, not hardware availability")
            enter(f"mic allow {second}", f"WOLFOS_AUDIO_MIC_REFUSED pid={second} reason=not_live\r\n")

            enter("install audiocheck", "WOLFOS_DESKTOP_COMMAND name=install\r\n")
            third = start_app("run apps/audiocheck.elf consent 351 &")
            wait(f"WOLFOS_APP_SAVED pid={third} path=data/audiocheck/ready bytes=2")
            enter(f"mic allow {third}", f"WOLFOS_AUDIO_MIC_REFUSED pid={third} reason=unverified\r\n")
            enter(f"kill {third}", "WOLFOS_DESKTOP_COMMAND name=kill\r\n")
            wait(f"WOLFOS_APP_EXIT name=audiocheck pid={third} ")
            fourth = start_app("run audiocheck check 351")
            check_exit(fourth)
            print("PASS: copied ELF cannot receive microphone consent; old and replacement PIDs do not inherit grants")
            enter("poweroff", "WOLFOS_DESKTOP_COMMAND name=poweroff")
            proc.wait(timeout=20)
            if proc.returncode:
                raise ValueError(f"QEMU exited {proc.returncode}")
        except Exception:
            print(output.decode(errors="replace")[-10000:], file=sys.stderr)
            raise
        finally:
            if host:
                host.close()
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=10)
            if proc.stderr:
                errors = proc.stderr.read()
                if errors:
                    print(errors.decode(errors="replace"), file=sys.stderr)


if __name__ == "__main__":
    if len(sys.argv) not in (2, 3) or not Path(sys.argv[1]).is_file() or (len(sys.argv) == 3 and sys.argv[2] != "--connected-qmp"):
        sys.exit("usage: qemu_wolfaudio_desktop_smoke.py NORMAL_ISO [--connected-qmp]")
    run(Path(sys.argv[1]), len(sys.argv) == 3)
