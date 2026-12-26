#!/usr/bin/env python3
"""Normal desktop: Ring 3 reads the boot archive and WolfFS through one ABI."""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from qemu_desktop_session_smoke import APP_EXIT, APP_SPAWN, HELLO_TEXT, Qmp, reader_run, wait_for
from qemu_wolfdisplay_dual_head_smoke import connected_loopback

README = b"WolfOS boot files are read-only. Built-in applications: /system/apps.\n"


def keys(text):
    symbols = {" ": "spc", "/": "slash", ".": "dot", "-": "minus"}
    return tuple(symbols.get(c, c) for c in text) + ("ret",)


def run_app(proc, qmp, out, deadline, command, pid, name, code, calls=None):
    start = len(out)
    qmp.keys(*keys(command))
    wait_for(proc, out, f"WOLFOS_APP_EXIT name={name} pid={pid} ".encode(), deadline, start)
    wait_for(proc, out, b"pmm_no_leak=1\r\n", deadline, start)
    rows = out[start:].decode(errors="replace").splitlines()
    exits = [APP_EXIT.fullmatch(row) for row in rows if row.startswith("WOLFOS_APP_EXIT ")]
    spawns = [APP_SPAWN.fullmatch(row) for row in rows if row.startswith("WOLFOS_APP_SPAWN ")]
    if (len(exits) != 1 or len(spawns) != 1 or not exits[0] or not spawns[0]
            or exits[0].groups()[:3] != (name, str(pid), str(code))
            or spawns[0].groups()[:2] != (name, str(pid))
            or exits[0].group(6) != spawns[0].group(3)
            or (calls is not None and int(exits[0].group(4)) != calls)):
        raise ValueError(f"unexpected application evidence for {command}: {rows}")
    print(exits[0].group(0), flush=True)
    return rows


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
            run_app(proc, qmp, out, deadline, "run reader /system/readme.txt", 1, "reader",
                    0, reader_run(1, len(README))[3])
            run_app(proc, qmp, out, deadline, "run ls /system/apps", 2, "ls", 0, 257)
            rows = run_app(proc, qmp, out, deadline, "run note hello wolf", 3, "note", 0, 23)
            if "WOLFOS_APP_SAVED pid=3 path=data/note/note.txt bytes=11" not in rows:
                raise ValueError("WolfFS backend write not observed")
            run_app(proc, qmp, out, deadline, "run reader /data/note/note.txt", 4, "reader",
                    0, reader_run(4, 11)[3])
            run_app(proc, qmp, out, deadline, "run reader /system/missing.txt", 5, "reader", 1, 2)
            # WolfShell itself uses the same mount: load a real ELF from
            # the archive, copy the README to WolfFS, and reject removal,
            # rename and shadowing of the mounted path.
            rows = run_app(proc, qmp, out, deadline, "run /system/apps/hello.elf", 6, "hello",
                           0, len(HELLO_TEXT) + 3)
            if not any(row.startswith("WOLFOS_APP_FILE path=system/apps/hello.elf bytes=") for row in rows):
                raise ValueError("kernel did not load the boot archive ELF through WolfShell")
            for command, marker in (
                ("cp /system/readme.txt /bootcopy.txt", "cp"),
                ("rm /system/readme.txt", "rm"),
                ("mv /system/readme.txt /moved.txt", "mv"),
                ("mkdir system", "mkdir"),
                ("edit /system/readme.txt", "edit"),
            ):
                start = len(out)
                qmp.keys(*keys(command))
                wait_for(proc, out, f"WOLFOS_DESKTOP_COMMAND name={marker}\r\n".encode(), deadline, start)
            run_app(proc, qmp, out, deadline, "run reader /bootcopy.txt", 7, "reader",
                    0, reader_run(7, len(README))[3])
            run_app(proc, qmp, out, deadline, "run reader /system/readme.txt", 8, "reader",
                    0, reader_run(8, len(README))[3])
            print("PASS: offline desktop VFS through Ring 3 and WolfShell; boot ELF launch, WolfFS copy/write/read and read-only mount")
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
