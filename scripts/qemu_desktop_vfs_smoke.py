#!/usr/bin/env python3
"""Normal desktop: Ring 3 reads the boot archive and WolfFS through one ABI."""
import argparse
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

import desktop_look as look
from qemu_desktop_session_smoke import (
    APP_EXIT, APP_SPAWN, BELOW_STATUS, CELL, FRAME_OFFSET, HELLO_TEXT, Qmp, button, reader_run, rel,
    ready, seeded_size, wait_for,
)
from qemu_wolfdisplay_dual_head_smoke import connected_loopback

README = b"WolfOS boot files are read-only. Built-in applications: /system/apps.\n"

PROGRAM_SOURCE = Path(__file__).resolve().parent.parent / "kernel" / "src" / "user_app.rs"
FILES_SOURCE = PROGRAM_SOURCE.with_name("wolf_files.rs")
APPS_PATH = "/system/apps"
LIST_BYTES = 1024  # The wide buffer, which the SDKs give (ADR-0564).


def builtin_programs(source):
    """Read the declared boot archive manifest, not the observed guest output."""
    declarations = re.findall(
        r'^pub static PROGRAMS: \[\(&str, &str\); (\d+)\] = \[\n(.*?)^\];',
        source, re.MULTILINE | re.DOTALL,
    )
    if len(declarations) != 1:
        raise ValueError("expected exactly one built-in archive manifest")
    count, body = declarations[0]
    names = []
    for line in body.splitlines():
        entry = re.fullmatch(r'\s*\("([A-Za-z0-9_-]{1,28})", "(?:[^"\\]|\\.)*"\),\s*', line)
        if not entry:
            raise ValueError(f"invalid built-in archive manifest entry: {line!r}")
        names.append(entry.group(1))
    if not names or len(names) != int(count) or len(set(names)) != len(names):
        raise ValueError("missing, duplicate or inconsistent built-in archive entries")
    return names


def apps_ls_calls(programs):
    """Exact ls syscall count: MEM_MAP for the start-up code's stack
    (ADR-0438), PUTC per byte, whole-entry LIST pages, EXIT."""
    filenames = [name + ".elf" for name in sorted(programs)]
    # The VFS fills complete newline-delimited entries up to LIST_BYTES;
    # wolf_each_entry asks again with the count already consumed, including
    # one final zero-length result. The mount lists only regular files.
    pages, used = 0, 0
    for name in filenames:
        need = len(name.encode("ascii")) + 1
        if used + need > LIST_BYTES:
            pages += 1
            used = 0
        used += need
    pages += bool(used)
    printed = (APPS_PATH + ":\n"
               + "".join("  " + name + "\n" for name in filenames)
               + f"0 folders, {len(filenames)} files\n")
    return len(printed.encode("ascii")) + pages + 1 + 1 + 1  # MEM_MAP, empty LIST, EXIT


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


def browser_mount(proc, qmp, out, deadline):
    # Explicitly space repeated keyboard taps. The GUI repaints after
    # each action, and QEMU's send-key holds a key for a bounded interval.
    def tap(*names):
        for name in names:
            qmp.keys(name)
            time.sleep(0.14)

    start = len(out)
    tap("meta_l")
    wait_for(proc, out, b"WOLFOS_DESKTOP_LAUNCHER state=open\r\n", deadline, start)
    tap("down", "down", "down", "ret")
    wait_for(proc, out, b"WOLFOS_DESKTOP_WINDOW app=7 state=open\r\n", deadline, start)
    # Filter the root by mount name rather than assuming a fixed number
    # of user directories; the archive itself has three fixed entries:
    # apps, packages (ADR-0417) and readme.txt.
    tap("f3", *keys("system"), "ret", "esc", "down", "down", "ret")
    expected = f"WOLFOS_DESKTOP_ARCHIVE_OPENED path=system/readme.txt bytes={len(README)} read_only=1\r\n"
    wait_for(proc, out, expected.encode(), deadline, start)
    # Close the viewer, attempt all mutating actions, then copy out.
    # Any write before the intended paste fails the evidence check.
    start = len(out)
    tap("backspace", "delete", "x", "f2", "e", "n", "f", "c", "backspace", "v")
    wait_for(proc, out, b"WOLFOS_DESKTOP_FILES_CHANGED files=", deadline, start)
    wait_for(proc, out, b"generation_advanced=1\r\n", deadline, start)
    tap("f3", *keys("readme.txt"), "ret")
    expected = f"WOLFOS_DESKTOP_FILE_OPENED path=readme.txt bytes={len(README)} crc=ok\r\n"
    wait_for(proc, out, expected.encode(), deadline, start)
    changed = [row for row in out[start:].decode(errors="replace").splitlines()
               if row.startswith("WOLFOS_DESKTOP_FILES_CHANGED ")]
    if len(changed) != 1 or b"WOLFOS_DESKTOP_WINDOW app=8 state=open" in out[start:]:
        raise ValueError(f"unexpected mutating browser actions: {changed}")
    print("PASS: graphical WolfFiles boot archive read, mutation refusal, and CRC-checked copy to WolfFS", flush=True)


def carried(proc, qmp, out, deadline, notes, hello):
    # ADR-0491: hello.txt carried onto notes with the mouse, then that folder
    # and the file in it opened by double clicks. Maximised, WolfFiles' rows
    # are where the corner of the screen says; `notes` and `hello` are the two's.
    # The list is right of the places.
    r = ready(out.decode(errors="replace"))
    cell = look.sheet_cell(r.width, r.height)
    x, y = FRAME_OFFSET[0] + (look.FILES_SIDE + 5) * cell[0], BELOW_STATUS + FRAME_OFFSET[1] + look.PAPER[1] + cell[1] // 2
    for name in ("backspace", "esc", "home", "meta_l-up"):
        qmp.keys(name)
        time.sleep(0.3)
    # Against the corner the pointer stops, wherever it was.
    for _ in range(4):
        qmp.send(*rel(-1000, -1000))
    qmp.send(*rel(x, y + hello * cell[1]))
    start = len(out)
    qmp.send(button(True))
    for _ in range(hello - notes):
        qmp.send(*rel(0, -cell[1]))
    qmp.send(button(False))
    wait_for(proc, out, b"WOLFOS_DESKTOP_FILES_CHANGED files=", deadline, start)
    wait_for(proc, out, b"generation_advanced=1\r\n", deadline, start)

    size = seeded_size(FILES_SOURCE.read_text(), "hello.txt")

    def twice():
        for down in (True, False, True, False):
            qmp.send(button(down))

    twice()
    time.sleep(1)
    # There hello.txt comes first, before today.txt, in the third row.
    qmp.send(*rel(0, (2 - notes) * cell[1]))
    twice()
    wait_for(proc, out, f"WOLFOS_DESKTOP_FILE_OPENED path=notes/hello.txt bytes={size} crc=ok\r\n".encode(), deadline, start)
    print("PASS: the mouse carried a file into a folder and opened both", flush=True)

    # ADR-0492: both files of that folder to the trash together, and back.
    def tap(*names):
        for name in names:
            qmp.keys(name)
            time.sleep(0.2)

    def opened(path):
        size = seeded_size(FILES_SOURCE.read_text(), path.split("/", 1)[1] if path.endswith("hello.txt") else "notes/today.txt")
        wait_for(proc, out, f"WOLFOS_DESKTOP_FILE_OPENED path={path} bytes={size} crc=ok\r\n".encode(), deadline, start)

    start = len(out)
    tap("backspace", "ctrl-a", "delete", "delete")
    time.sleep(1)
    tap("t", "ret")
    opened(".trash/hello.txt")
    tap("backspace", "down", "ret")
    opened(".trash/today.txt")
    tap("backspace", "z")
    time.sleep(1)
    tap("t", "f3", *keys("today.txt"), "ret")
    opened("notes/today.txt")
    # ADR-0494: another tab at the root, and the first as it was left.
    start = len(out)
    tap("ctrl-t", "esc", "backspace", "f3", *keys("readme.txt"), "ret")
    wait_for(proc, out, f"WOLFOS_DESKTOP_FILE_OPENED path=readme.txt bytes={len(README)} crc=ok\r\n".encode(), deadline, start)
    tap("ctrl-tab", "ret")
    opened("notes/today.txt")
    tap("ctrl-tab", "ctrl-w")
    print("PASS: two tabs each opened their own folder's file", flush=True)
    tap("backspace", "esc")
    print("PASS: two marked files went to the trash together and came back", flush=True)


def desktops(proc, qmp, out, deadline):
    # ADR-0490: which of WolfTerminal (2), WolfMonitor (3) and WolfFiles (7),
    # which has the keyboard, each step must take away and bring back. The log
    # names only what changed.
    for chord, want in (
        ("meta_l-ctrl-right", {2: "away", 3: "away", 7: "away"}),
        ("meta_l-ctrl-left", {2: "open", 3: "open", 7: "open"}),
        ("meta_l-ctrl-shift-2", {2: "away", 3: "away"}),
        ("meta_l-ctrl-1", {2: "open", 3: "open", 7: "away"}),
    ):
        start = len(out)
        qmp.keys(chord)
        for app, state in want.items():
            wait_for(proc, out, f"WOLFOS_DESKTOP_WINDOW app={app} state={state}\r\n".encode(), deadline, start)
        time.sleep(0.3)
        rows = [row for row in out[start:].decode(errors="replace").splitlines() if row.startswith("WOLFOS_DESKTOP_WINDOW ")]
        if len(rows) != len(want):
            raise ValueError(f"unexpected windows after {chord}: {rows}")
    print("PASS: windows went to another desktop and came back, WolfFiles was taken along", flush=True)


def snapped(proc, qmp, out, deadline):
    # ADR-0493: WolfTerminal carried by its title bar to the left edge gets that
    # half, the keys give the lower quarter, and Down where it was. The log has
    # the corner of what is in the frame.
    r = ready(out.decode(errors="replace"))
    for _ in range(4):
        qmp.send(*rel(-1000, -1000))
    qmp.send(*rel(r.tx + 100, r.ty - FRAME_OFFSET[1] // 2))
    cols = (r.width // 2 - 2 * FRAME_OFFSET[0] - 2 * look.PAPER[0]) // CELL[0]

    def step(act, corner):
        start = len(out)
        act()
        wait_for(proc, out, f"WOLFOS_DESKTOP_MOVED window=2 x={corner[0]} y={corner[1]}\r\n".encode(), deadline, start)
        return out[start:].decode(errors="replace")

    def carry():
        qmp.send(button(True))
        qmp.send(*rel(-r.width, 200))
        qmp.send(button(False))

    log = step(carry, (FRAME_OFFSET[0], BELOW_STATUS + FRAME_OFFSET[1]))
    if not re.search(rf"^WOLFOS_DESKTOP_RESIZE window=2 cols={cols} rows=\d+ maximized=0\r$", log, re.MULTILINE):
        raise ValueError(f"WolfTerminal did not get half of the screen: {log}")
    start = len(out)
    qmp.keys("meta_l-down")
    wait_for(proc, out, f"WOLFOS_DESKTOP_RESIZE window=2 cols={cols} rows=".encode(), deadline, start)
    time.sleep(0.3)
    step(lambda: qmp.keys("meta_l-down"), (r.tx, r.ty))
    print("PASS: a window carried to the edge filled that half, then a quarter, and went back", flush=True)


def side_by_side(proc, qmp, out, deadline):
    # ADR-0495: WolfMonitor is minimised from the taskbar, and brought back from
    # among the pictures of all windows, where it comes after WolfTerminal.
    def state(want, *chords):
        start = len(out)
        for chord in chords:
            qmp.keys(chord)
            time.sleep(0.2)
        wait_for(proc, out, f"WOLFOS_DESKTOP_WINDOW app=3 state={want}\r\n".encode(), deadline, start)

    qmp.keys("meta_l-2")
    time.sleep(0.3)
    state("minimized", "meta_l-t", "right", "ret")
    qmp.keys("meta_l-tab")
    time.sleep(0.5)
    state("open", "left", "left", "left", "right", "ret")
    print("PASS: a minimised window came back from among the pictures of all", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", type=Path)
    parser.add_argument("--browser-only", action="store_true")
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
            if args.browser_only:
                browser_mount(proc, qmp, out, deadline)
                # docs, notes, system, hello.txt, from the third row on.
                carried(proc, qmp, out, deadline, 3, 5)
                desktops(proc, qmp, out, deadline)
                snapped(proc, qmp, out, deadline)
                side_by_side(proc, qmp, out, deadline)
                return 0
            run_app(proc, qmp, out, deadline, "run reader /system/readme.txt", 1, "reader",
                    0, reader_run(1, len(README))[3])
            run_app(proc, qmp, out, deadline, f"run ls {APPS_PATH}", 2, "ls", 0,
                    apps_ls_calls(builtin_programs(PROGRAM_SOURCE.read_text())))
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
            browser_mount(proc, qmp, out, time.monotonic() + 90)
            # data, docs, notes, system, bootcopy.txt, hello.txt.
            carried(proc, qmp, out, time.monotonic() + 30, 4, 7)
            desktops(proc, qmp, out, time.monotonic() + 30)
            snapped(proc, qmp, out, time.monotonic() + 30)
            side_by_side(proc, qmp, out, time.monotonic() + 30)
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
