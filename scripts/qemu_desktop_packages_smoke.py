#!/usr/bin/env python3
"""Normal desktop, no network: WolfPkg from the terminal (ADR-0417).

Types `pkg` commands into WolfTerminal and checks the kernel's log:
the system's unsigned packages are refused without --unverified, install
with no permissions when asked, cannot be installed twice, run from
/apps, and are removed again. A program the user copied to /apps with
`install` is never replaced by a package of the same name. QEMU only.
"""
import argparse
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

from qemu_desktop_session_smoke import HELLO_TEXT, Qmp, wait_for
from qemu_desktop_vfs_smoke import keys, run_app
from qemu_wolfdisplay_dual_head_smoke import connected_loopback

PKG = re.compile(
    r"WOLFOS_PKG op=(install|remove) name=([a-z0-9-]+) version=(\d+\.\d+\.\d+) "
    r"publisher=(verified|unverified) granted=0x([0-9a-f]+) previous=0x([0-9a-f]+)"
)
REFUSED = re.compile(r"WOLFOS_PKG_REFUSED reason=([a-z_]+)")


def pkg(proc, qmp, out, deadline, command, name="pkg"):
    """Type one command; the kernel's package lines it printed."""
    start = len(out)
    qmp.keys(*keys(command))
    wait_for(proc, out, f"WOLFOS_DESKTOP_COMMAND name={name}\r\n".encode(), deadline, start)
    rows = out[start:].decode(errors="replace").splitlines()
    return ([m for m in map(PKG.fullmatch, rows) if m], [m[1] for m in map(REFUSED.fullmatch, rows) if m], rows)


def expect(result, done=(), refused=(), what=""):
    found, why, rows = result
    got = [m.groups() for m in found]
    if got != list(done) or why != list(refused):
        raise ValueError(f"{what}: packages {got}, refusals {why}; rows {rows}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path)
    args = parser.parse_args()
    host, guest = connected_loopback()
    out = bytearray()
    proc = None
    try:
        with tempfile.TemporaryFile() as errors:
            proc = subprocess.Popen(
                ["qemu-system-x86_64", "-M", "q35", "-m", "512M", "-smp", "2",
                 "-vga", "std", "-cdrom", str(args.iso.resolve()), "-boot", "d",
                 "-nic", "none", "-serial", "stdio", "-monitor", "none",
                 "-display", "none", "-no-reboot",
                 "-chardev", f"socket,id=wolfqmp,fd={guest.fileno()}",
                 "-mon", "chardev=wolfqmp,mode=control"],
                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=errors,
                pass_fds=(guest.fileno(),),
            )
            guest.close()
            deadline = time.monotonic() + 240
            qmp = Qmp(host, deadline)
            wait_for(proc, out, b"focus=terminal\r\n", deadline)
            qmp.keys(*keys("layout us"))
            wait_for(proc, out, b"WOLFOS_DESKTOP_COMMAND name=layout_us\r\n", deadline)
            hello = "/system/packages/hello.wpkg"
            expect(pkg(proc, qmp, out, deadline, "pkg list"), what="empty list")
            expect(pkg(proc, qmp, out, deadline, f"pkg info {hello}"), what="info")
            expect(pkg(proc, qmp, out, deadline, f"pkg install {hello}"), refused=["unverified"], what="no consent")
            run = pkg(proc, qmp, out, deadline, "run /apps/hello.elf", "run")
            if any(row.startswith("WOLFOS_APP_SPAWN ") for row in run[2]):
                raise ValueError("a refused package's program ran")
            expect(pkg(proc, qmp, out, deadline, f"pkg install {hello} --unverified"),
                   done=[("install", "hello", "1.0.0", "unverified", "0", "0")], what="install")
            expect(pkg(proc, qmp, out, deadline, f"pkg install {hello} --unverified"),
                   refused=["not_newer"], what="second install")
            rows = run_app(proc, qmp, out, deadline, "run /apps/hello.elf", 1, "hello", 0, len(HELLO_TEXT) + 3)
            if not any(row.startswith("WOLFOS_APP_FILE path=apps/hello.elf bytes=") for row in rows):
                raise ValueError("the installed program was not loaded from /apps")
            expect(pkg(proc, qmp, out, deadline, "pkg list"), what="list")
            expect(pkg(proc, qmp, out, deadline, "pkg remove hello"),
                   done=[("remove", "hello", "1.0.0", "unverified", "0", "10000")], what="remove")
            run = pkg(proc, qmp, out, deadline, "run /apps/hello.elf", "run")
            if any(row.startswith("WOLFOS_APP_SPAWN ") for row in run[2]):
                raise ValueError("a removed package's program still ran")
            expect(pkg(proc, qmp, out, deadline, "pkg remove hello"), refused=["not_installed"], what="second remove")
            # The user's own copy in /apps is left alone.
            pkg(proc, qmp, out, deadline, "install hello", "install")
            expect(pkg(proc, qmp, out, deadline, f"pkg install {hello} --unverified"),
                   refused=["occupied"], what="user copy")
            rows = run_app(proc, qmp, out, deadline, "run /apps/hello.elf", 2, "hello", 0, len(HELLO_TEXT) + 3)
            expect(pkg(proc, qmp, out, deadline, "pkg install /system/packages/plot.wpkg --unverified"),
                   done=[("install", "plot", "1.2.0", "unverified", "0", "0")], what="plot")
            expect(pkg(proc, qmp, out, deadline, "pkg remove plot"),
                   done=[("remove", "plot", "1.2.0", "unverified", "0", "10200")], what="remove plot")
            if b"WOLFOS_DESKTOP_ERROR" in out:
                raise ValueError("desktop reported an error")
            print("PASS: WolfPkg on the offline desktop: unverified packages need consent and get no "
                  "permissions; install, duplicate refusal, run from /apps, remove; user copy kept")
            return 0
    except (OSError, ValueError, RuntimeError, TimeoutError) as error:
        print(f"FAIL: {error}\n{out[-3000:].decode(errors='replace')}", file=sys.stderr)
        return 1
    finally:
        guest.close()
        host.close()
        if proc is not None:
            proc.kill()
            proc.wait()


if __name__ == "__main__":
    sys.exit(main())
