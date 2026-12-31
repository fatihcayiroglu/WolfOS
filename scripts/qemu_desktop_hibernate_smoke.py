#!/usr/bin/env python3
"""QEMU acceptance for the desktop's hibernation (ADR-0509).

WolfOS is installed from the CD onto a blank NVMe disk and from then on starts
from that disk alone. `hibernate` ends QEMU, and the next start is another
QEMU process that shares nothing with it but the disk's image:

1. a USB keyboard, the NVMe disk, an 82574L and an HDA controller behind VT-d,
   and again behind AMD-Vi: a program goes on, a page is fetched into a file, a
   tone is heard sample for sample and the volume is sound, after each of two
   hibernations; the start after that is one like any other;
2. desktops of 1, 2, 4, 8 and 16 processors with a program on each: every
   processor is back and every program goes on;
3. a state with one damaged byte, on a machine with other memory, or whose
   files were changed meanwhile, is not used but erased, and WolfOS starts as
   always;
4. a laptop whose lid was told to do so hibernates when it is closed, and any
   laptop when its battery is empty, before it is switched off;
5. WolfOS started from the CD, or without a disk, does not hibernate and goes on;
6. with a passphrase (ADR-0524) and no word about unprotected states, the state
   comes back for who types it and for nobody else, a person may start without
   it, and a desktop that was locked or slept takes nothing but the passphrase;
7. with a part of the key in a TPM (ADR-0525; swtpm, by its registers' and by
   its buffer's interface) the same, but with that TPM only, which also stops
   who tries many passphrases; the recovery key (ADR-0528), read from the
   screen, opens it all the same.

This proves nothing about physical machines, where WolfOS refuses to sleep.
"""
import argparse
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import desktop_look as look
from e1000e_desktop_smoke import ONLINE, PAGE, Host, command, page
from protected_desktop_smoke import AMD_UNIT_DEVICE, ATTACHED, FORBIDDEN, NETWORK, TONE, UNIT_DEVICE, USB, sound
from qemu_desktop_sleep_smoke import AWAKE, DESKTOP, WOKEN, Sleeper, check_cores
from qemu_desktop_sensors_smoke import SHUT, TABLE, WALL
from qemu_wolfaudio_play_smoke import mono, sounds, tone, trimmed

DISK_BYTES = 256 << 20
MAGIC = b"WolfOS sleeps 1\0"
BLOCK = 512
SLEEPING = re.compile(r"^WOLFOS_SLEEPING state=disk pci=(\d+) processors_stopped=(\d+) vector=0x[0-9a-f]+ trampoline_bytes=\d+$")
STORED = re.compile(r"^WOLFOS_HIBERNATED frames=(\d+) stored=(\d+) passphrase=([01])$")
LEAP = re.compile(r"^WOLFOS_LEAP frames=(\d+) tables=\d+ code=\d+$")
VOID = re.compile(r"^WOLFOS_HIBERNATION_VOID reason=(\w+)$")
BAD = FORBIDDEN + ("WOLFOS_SLEEP_FAILED", "WOLFOS_SLEEP_REFUSED", "WOLFOS_HIBERNATION_ERROR", "WOLFOS_TPM_ERROR", "WOLFOS_VAULT_ERROR", "WOLFOS_USB_TROUBLE",
                   "WOLFOS_DEVICE_LEFT_OUT")


def rows(output):
    return [line.rstrip("\r") for line in output.splitlines()]


def only(lines, pattern):
    found = [(at, match) for at, line in enumerate(lines) if (match := pattern.match(line))]
    return found[0] if len(found) == 1 else None


def check_common(output):
    for marker in BAD:
        if marker in output:
            return f"forbidden marker {marker}"
    for line in rows(output):
        if line.startswith("WOLFOS_APP_EXIT ") and not line.endswith("pmm_no_leak=1"):
            return f"a program leaked frames: {line}"
    return None


def check_gone(output, cpus):
    """How many frames the machine put on its disk, or what is wrong with how
    it went."""
    lines = rows(output)
    sleeping, stored = only(lines, SLEEPING), only(lines, STORED)
    if problem := check_common(output):
        return problem
    if not sleeping or not stored or stored[0] < sleeping[0]:
        return "the memory was not put on the disk"
    if int(sleeping[1][2]) != cpus - 1:
        return f"{sleeping[1][2]} processors were stopped, want {cpus - 1}"
    frames, kept = int(stored[1][1]), int(stored[1][2])
    if not 0 < kept < frames:
        return f"{kept} of {frames} frames were stored"
    return frames


def check_back(output, frames, programs, devices=()):
    """What is wrong with how the machine came back, if anything."""
    lines = rows(output)
    if problem := check_common(output):
        return problem
    found = [only(lines, pattern) for pattern in (LEAP, AWAKE, WOKEN, DESKTOP)]
    if None in found:
        return f"leap, awake, woken, desktop: {[bool(one) for one in found]}"
    places = [place for place, _ in found]
    if places != sorted(places) or "WOLFOS_HIBERNATION_VOID" in output:
        return "evidence out of order"
    leap, awake, _, desktop = (match for _, match in found)
    if int(leap[1]) != frames:
        return f"{leap[1]} frames came back, want {frames}"
    if awake[1] != awake[2] or awake[1] == "0":
        return f"PCI functions: {awake[0]}"
    if desktop.groups() != (str(programs), "1"):
        return f"{desktop[0]}, want {programs} programs"
    if any(line.startswith("WOLFOS_DESKTOP_READY ") for line in lines):
        return "a new desktop was started"
    # The kernel that read the state let go of all it had before it jumped.
    before = [line.split()[1][5:] for line in lines[:places[0]] if line.startswith("WOLFOS_DEVICE_CLOSED ")]
    attached = [match[1] for line in lines[places[2]:places[3]] if (match := ATTACHED.match(line))]
    if devices and (before != list(reversed(devices)) or attached != list(devices)):
        return f"let go of {before}, attached {attached}, want {list(devices)}"
    return None


def check_void(output, reason):
    """What is wrong with a start that found a state it cannot use."""
    lines = rows(output)
    if problem := check_common(output):
        return problem
    void, ready = only(lines, VOID), [at for at, line in enumerate(lines) if line.startswith("WOLFOS_DESKTOP_READY ")]
    if not void or void[1][1] != reason:
        return f"void: {void and void[1][0]}, want {reason}"
    if len(ready) != 1 or "WOLFOS_LEAP" in output:
        return "the desktop did not start as always"
    return None


def require(problem):
    if problem:
        raise ValueError(problem)


def headers(image):
    """Where states begin on the disk."""
    data, found, at = image.read_bytes(), [], -1
    while (at := data.find(MAGIC, at + 1)) >= 0:
        # The kernel's own copies hold the word too, but not a block of it.
        if at % BLOCK == 0:
            found.append(at)
    return found


class Back(Sleeper):
    """The machine that comes back: its desktop is there already."""
    READY = ("WOLFOS_DESKTOP_AWAKE ", "\r\n")


def disk(image, first):
    """`first`: the firmware is to start from it, whatever else there is."""
    return ["-drive", f"file={image},format=raw,if=none,id=disk",
            "-device", "nvme,serial=WOLFDESK,drive=disk" + ",bootindex=1" * first]


class Machine:
    """One machine and its disk, over any number of starts."""

    def __init__(self, root, image, devices=UNIT_DEVICE, environment=None):
        self.root, self.image, self.environment = root, image, environment
        self.devices = devices

    def run(self, name, body, back=False, iso=None, extra=()):
        # QEMU takes the last count and size it is given.
        kind = Back if back else Sleeper
        desktop = kind(iso, self.root, [*self.devices, *disk(self.image, iso is None), *extra], self.environment)
        desktop.deadline = time.monotonic() + 240
        try:
            body(desktop)
        except Exception:
            print(desktop.text()[-9000:], file=sys.stderr)
            raise
        finally:
            desktop.stop()
        print(f"--- {name} ---\n{desktop.text()}", flush=True)
        return desktop.text()


def leave(desktop, command="hibernate", last="WOLFOS_HIBERNATED "):
    start = desktop.enter(command, f"WOLFOS_DESKTOP_COMMAND name={command}\r\n")
    if last:
        desktop.wait(last, start)
    desktop.proc.wait(60)
    desktop.hear(0.1)


def install(iso, root):
    """The image of a disk WolfOS starts from."""
    image = root / "installed.img"
    with image.open("wb") as file:
        file.truncate(DISK_BYTES)

    def body(desktop):
        desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
        desktop.enter("disk install", "WOLFOS_DESKTOP_COMMAND name=disk_install\r\n")
        desktop.wait("WOLFOS_DESKTOP_STORAGE storage=disk formatted=1\r\n")
        desktop.enter("layout us", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
        # Not before the person says that the disk may show what is open
        # (ADR-0513); the other parts are about what comes after.
        for command in ("power lid hibernate", "hibernate"):
            desktop.enter(command, f"WOLFOS_DESKTOP_COMMAND name={command.split()[0]}\r\n")
        desktop.hear(2)
        if "WOLFOS_SLEEPING" in desktop.text() or desktop.qmp.execute("query-status")["status"] != "running":
            raise ValueError("a machine hibernated without being allowed to")
        desktop.enter("power hibernate unprotected", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
        desktop.enter("power lid dark", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
        leave(desktop, "poweroff", None)

    Machine(root, image).run("installation", body, iso=iso)
    return image


def with_devices(installed, unit, name):
    with tempfile.TemporaryDirectory(prefix="wolfos-hibernate-") as folder, Host(page) as web:
        root = Path(folder)
        image = root / "disk.img"
        shutil.copyfile(installed, image)
        audio, environment, sink = sound(root)
        heard = []
        machine = Machine(root, image, [*unit, *USB, *NETWORK, *audio], environment)
        expected, _ = trimmed(tone(*TONE))

        def first(desktop):
            desktop.wait(ONLINE)
            desktop.start("spin", allow=False)
            desktop.enter("mkdir before", "WOLFOS_DESKTOP_COMMAND name=mkdir\r\n")
            leave(desktop)

        def again(last):
            def body(desktop):
                desktop.wait("WOLFOS_NET_LINK up=1")
                desktop.fetch(web.port)
                # The load of the last second is to be the program's alone.
                time.sleep(4)
                desktop.enter("smp", "WOLFOS_DESKTOP_COMMAND name=smp\r\n")
                desktop.wait("WOLFOS_SMP_REPORT ")
                desktop.hear(0.5)
                require(check_cores(rows(desktop.text()), 2))
                # It would share the other processor with what plays.
                desktop.kill("spin", 1 if not heard else 4)
                desktop.enter("run play tone {} {}".format(*TONE), "WOLFOS_APP_EXIT name=play ")
                desktop.enter("disk check", "WOLFOS_DESKTOP_COMMAND name=disk_check\r\n")
                if last:
                    desktop.halt()
                else:
                    desktop.start("spin", allow=False)
                    leave(desktop)
                heard.append([mono(one) for one in sounds(sink.read_bytes()[:sink.stat().st_size // 4 * 4])])
            return body

        frames = check_gone(machine.run(f"{name}: before", first), 2)
        for last in (False, True):
            if not isinstance(frames, int):
                raise ValueError(frames)
            if len(headers(image)) != 1:
                raise ValueError(f"states on the disk: {headers(image)}")
            output = machine.run(f"{name}: {'again' if last else 'after'}", again(last), back=True)
            require(check_back(output, frames, 1, ("xhci", "nvme", "e1000e", "hda")))
            if not last:
                frames = check_gone(output[output.index("WOLFOS_DESKTOP_AWAKE "):], 2)
        if headers(image):
            raise ValueError("the state is still on the disk")
        if heard != [[expected]] * 2:
            raise ValueError(f"heard {[[len(one) for one in part] for part in heard]} frames, want {len(expected)} twice")
        if [request for request, _ in web.received] != [b"GET /a/page HTTP/1.0\r\nHost: 10.0.2.2\r\n\r\n"] * 2:
            raise ValueError(f"the page was asked for as {web.received}")
        if PAGE[:512] not in image.read_bytes():
            raise ValueError("the page is not on the disk")

        def later(desktop):
            desktop.enter("disk check", "WOLFOS_DESKTOP_COMMAND name=disk_check\r\n")
            desktop.halt()

        output = machine.run(f"{name}: a later start", later)
        if "WOLFOS_LEAP" in output or "WOLFOS_HIBERNATION" in output:
            raise ValueError("a start after that was not one like any other")
    print(f"PASS: {name}: a program, the disk, the network, the sound and a USB keyboard went on after two hibernations",
          flush=True)


def processors(installed, cpus):
    programs = min(max(cpus - 1, 1), 5)
    with tempfile.TemporaryDirectory(prefix="wolfos-hibernate-") as folder:
        root = Path(folder)
        image = root / "disk.img"
        shutil.copyfile(installed, image)
        machine = Machine(root, image)
        extra = ["-smp", str(cpus)]

        def first(desktop):
            for _ in range(programs):
                desktop.start("spin", allow=False)
            leave(desktop)

        def after(desktop):
            time.sleep(4)
            start = desktop.enter("smp", "WOLFOS_DESKTOP_COMMAND name=smp\r\n")
            desktop.wait("WOLFOS_SMP_REPORT ", start)
            desktop.hear(0.5)
            require(check_cores(rows(desktop.output[start:].decode(errors="replace")), cpus))
            for pid in range(1, programs + 1):
                desktop.kill("spin", pid)
            desktop.halt()

        frames = check_gone(machine.run(f"{cpus} processors: before", first, extra=extra), cpus)
        if not isinstance(frames, int):
            raise ValueError(frames)
        require(check_back(machine.run(f"{cpus} processors: after", after, back=True, extra=extra), frames, programs, ("nvme",)))
    print(f"PASS: {cpus} processors and {programs} programs went on after a hibernation", flush=True)


def voided(installed):
    """States that must not be used."""
    with tempfile.TemporaryDirectory(prefix="wolfos-hibernate-") as folder:
        root = Path(folder)
        kept, image = root / "kept.img", root / "disk.img"
        shutil.copyfile(installed, image)
        machine = Machine(root, image)
        frames = check_gone(machine.run("a state", leave), 2)
        if not isinstance(frames, int) or len(headers(image)) != 1:
            raise ValueError(f"{frames}, states on the disk: {headers(image)}")
        shutil.copyfile(image, kept)
        at, = headers(image)
        state = kept.read_bytes()

        def start(name, reason, extra=(), body=lambda desktop: desktop.halt()):
            require(check_void(machine.run(name, body, extra=extra), reason))
            if headers(image):
                raise ValueError(f"{name}: the state is still on the disk")

        def damaged(place):
            shutil.copyfile(kept, image)
            with image.open("r+b") as file:
                file.seek(place)
                file.write(bytes([state[place] ^ 1]))

        # What differs from the disk before is the state; one bit of its middle.
        before = installed.read_bytes()
        blocks = [place for place in range(0, at, BLOCK) if state[place:place + BLOCK] != before[place:place + BLOCK]]
        damaged(blocks[len(blocks) // 2] + 77)
        start("a damaged state", "damaged")
        shutil.copyfile(kept, image)
        start("other memory", "other_machine_or_kernel", ["-m", "768M"])

        # A start that changed the files, then the state's header put back.
        def change(desktop):
            desktop.enter("mkdir a", "WOLFOS_DESKTOP_COMMAND name=mkdir\r\n")
            desktop.halt()

        shutil.copyfile(kept, image)
        start("another processor", "other_machine_or_kernel", ["-smp", "3"], change)
        with image.open("r+b") as file:
            file.seek(at)
            file.write(state[at:at + BLOCK])
        # Its block may be one the volume uses by now; then it is no state.
        start("files changed meanwhile", "files_changed")
        # A header that is damaged is none.
        damaged(at + 100)
        output = machine.run("a damaged header", lambda desktop: desktop.halt())
        if "WOLFOS_LEAP" in output or "WOLFOS_HIBERNATION" in output:
            raise ValueError("a damaged header was taken for a state")
    print("PASS: a damaged state, another machine's and one whose files changed were erased and not used", flush=True)


def laptop(installed):
    with tempfile.TemporaryDirectory(prefix="wolfos-hibernate-") as folder:
        root = Path(folder)
        image, table = root / "disk.img", root / "laptop.aml"
        shutil.copyfile(installed, image)
        table.write_bytes(bytes.fromhex(TABLE.read_text())[36:])
        machine = Machine(root, image, [*UNIT_DEVICE, "-device", "pc-testdev", "-acpitable",
                                        f"sig=SSDT,rev=2,oem_id=WOLFOS,oem_table_id=LAPTOP,data={table}"])

        def put(desktop, *values):
            for port, value in enumerate(values, 0xe0):
                desktop.qmp.execute("human-monitor-command", **{"command-line": f"o /b {port:#x} {value:#x}"})

        def gone(desktop):
            desktop.wait("WOLFOS_HIBERNATED ")
            desktop.proc.wait(60)
            desktop.hear(0.1)

        def close(desktop):
            put(desktop, 57, 0, 41, 23)
            desktop.enter("power lid hibernate", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
            desktop.start("spin", allow=False)
            desktop.wait("lid_open=Some(true)")
            put(desktop, 57, SHUT, 41, 23)
            gone(desktop)

        def drain(desktop):
            put(desktop, 2, 0, 41, 23)
            desktop.wait("WOLFOS_POWER_WARNING reason=battery_empty ")
            desktop.wait("WOLFOS_POWER_OFF reason=battery_empty\r\n")
            gone(desktop)

        def drain_unallowed(desktop):
            desktop.enter("layout us", "WOLFOS_DESKTOP_COMMAND name=layout_us\r\n")
            desktop.enter("power hibernate off", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
            put(desktop, 2, 0, 41, 23)
            desktop.wait("WOLFOS_POWER_OFF reason=battery_empty\r\n")
            desktop.proc.wait(60)
            desktop.hear(0.1)

        def charge(desktop):
            put(desktop, 2, WALL, 41, 23)
            time.sleep(8)
            desktop.kill("spin", 1)
            desktop.halt()

        output = machine.run("a closed lid", close)
        for name, body in (("an empty battery", drain), ("a charger", charge)):
            frames = check_gone(output[output.find("WOLFOS_DESKTOP_AWAKE "):] if "WOLFOS_LEAP" in output else output, 2)
            if not isinstance(frames, int):
                raise ValueError(f"before {name}: {frames}")
            output = machine.run(name, body, back=True)
            require(check_back(output, frames, 1, ("nvme",)))
        if "WOLFOS_POWER_" in output.replace("WOLFOS_POWER_LIGHT", "").replace("WOLFOS_POWER_CEILING", ""):
            raise ValueError("a battery being charged was taken for an empty one")
        output = machine.run("an empty battery, hibernation not allowed", drain_unallowed)
        if "WOLFOS_SLEEPING" in output or "WOLFOS_HIBERNATED" in output or headers(image):
            raise ValueError("an empty battery hibernated without being allowed to")
    print("PASS: a closed lid and an empty battery put the session on the disk, and it came back", flush=True)


def refused(iso, installed):
    def body(desktop):
        # No news where the disk says so already.
        desktop.enter("layout us", "WOLFOS_DESKTOP_COMMAND name=layout_us\r\n")
        desktop.enter("power hibernate unprotected", "WOLFOS_DESKTOP_COMMAND name=power\r\n")
        desktop.hear(1)
        desktop.enter("hibernate", "WOLFOS_DESKTOP_COMMAND name=hibernate\r\n")
        desktop.wait("WOLFOS_SLEEP_REFUSED ")
        desktop.hear(1)
        if desktop.qmp.execute("query-status")["status"] != "running":
            raise ValueError("a machine that can't hibernated")
        desktop.enter("mem", "WOLFOS_DESKTOP_COMMAND name=mem\r\n")
        desktop.halt()

    with tempfile.TemporaryDirectory(prefix="wolfos-hibernate-") as folder:
        root = Path(folder)
        image, blank = root / "disk.img", root / "blank.img"
        shutil.copyfile(installed, image)
        blank.write_bytes(bytes(8 << 20))
        for name, medium in (("started from the CD", image), ("an empty disk", blank)):
            output = Machine(root, medium).run(name, body, iso=iso)
            if "WOLFOS_SLEEP_REFUSED reason=wolfos_did_not_start_from_this_disk\r\n" not in output or "WOLFOS_SLEEPING" in output:
                raise ValueError(f"{name}: the machine did not refuse to hibernate")
            if headers(medium):
                raise ValueError(f"{name}: a state is on the disk")
    print("PASS: started from the CD, or without a disk, the machine does not hibernate and goes on", flush=True)


PHRASE, WRONG = "a grey wolf at 3", "a grey wolf at 4"


def say(desktop, phrase, purpose, result, tpm=False):
    start = len(desktop.output)
    command(desktop.qmp, phrase)
    desktop.wait(f"WOLFOS_VAULT purpose={purpose} result={result} tpm={int(tpm)}\r\n", start)


# `kernel/src/lock_screen.rs`: the room in the card for a line of the recovery
# key, its letters, and how much further down the next line is.
CARD, EM, NEXT = 416, 250, 37


def read_key(picture: bytes) -> str:
    """The recovery key on a screen: eight groups of six digits, four to a
    line, each a multiple of eleven (ADR-0528). Its letters are drawn here once
    more, from the kernel's own source, and all are to be on the screen."""
    _, size, _, pixels = picture.split(b"\n", 3)
    width, height = map(int, size.split())
    left = (width - CARD) // 2

    def dots(texts):
        """Of each text the pixels that its letters have a part in."""
        empty, *drawn = look.lines(CARD, EM, ["", *texts])
        return [[(at // 3 % CARD, at // 3 // CARD, one[at:at + 3]) for at in range(0, len(empty), 3) if one[at:at + 3] != empty[at:at + 3]]
                for one in drawn]

    def apart(some, y):
        """How many of them are others there. A little of what is behind the
        card is seen through it."""
        count = 0
        for x, down, colour in some:
            at = 3 * ((y + down) * width + left + x)
            count += any(abs(one - other) > 28 for one, other in zip(pixels[at:at + 3], colour))
        return count

    # A line of each digit alone, and the columns of each place in it.
    alone = dots([" ".join([digit * 6] * 4) for digit in "0123456789"])
    ones = sorted({x for x, *_ in alone[1]})
    begins = [x for x in ones if x - 1 not in ones]
    if len(begins) != 24:
        raise ValueError("the ones of a line touch each other")
    ends = [x for x in ones if x + 1 not in ones]
    middles = [(first + last) / 2 for first, last in zip(begins, ends)]
    half = (middles[1] - middles[0]) / 2
    places = [[[dot for dot in line if abs(dot[0] - middle) < half] for line in alone] for middle in middles]
    best = lambda place, y: min((apart(line, y), digit) for digit, line in enumerate(place))
    # Both lines are there: the one with another below it is the first.
    fit = lambda y: best(places[0], y)[0] + best(places[1], y)[0]
    top = min(range(height // 4, height - NEXT - 40), key=lambda y: fit(y) + fit(y + NEXT))
    found = []
    for y in (top, top + NEXT):
        line = "".join(str(best(place, y)[1]) for place in places)
        found += [line[at:at + 6] for at in range(0, 24, 6)]
        whole, = dots([" ".join(found[-4:])])
        if apart(whole, y):
            raise ValueError(f"{apart(whole, y)} pixels of the recovery key's line are others")
    if any(int(group) % 11 or int(group) > 0xFFFF * 11 for group in found):
        raise ValueError("the groups are not the recovery key's")
    return " ".join(found)


def recovery_key(desktop, root, phrase, tpm=False):
    """Have a recovery key made and read it from the screen, the only place
    where it is ever."""
    path = root / "key.ppm"
    for _ in range(8):
        desktop.qmp.execute("input-send-event", events=[{"type": "rel", "data": {"axis": "y", "value": 100}}])
        time.sleep(.05)
    desktop.enter("vault recovery", "WOLFOS_DESKTOP_COMMAND name=vault")
    say(desktop, phrase, "recovery", "right", tpm)
    time.sleep(1)
    desktop.qmp.execute("screendump", filename=str(path))
    time.sleep(1)
    key = read_key(path.read_bytes())
    desktop.qmp.execute("send-key", keys=[{"type": "qcode", "data": "ret"}])
    time.sleep(1)
    return key


def passphrase(installed):
    with tempfile.TemporaryDirectory(prefix="wolfos-hibernate-") as folder:
        root = Path(folder)
        image, kept, keys = root / "disk.img", root / "kept.img", []
        shutil.copyfile(installed, image)
        machine = Machine(root, image)

        def locked(desktop):
            desktop.enter("power hibernate off", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
            desktop.enter("vault set", "WOLFOS_DESKTOP_COMMAND name=vault")
            command(desktop.qmp, PHRASE)
            say(desktop, PHRASE, "set", "kept")
            desktop.enter("lock", "WOLFOS_DESKTOP_COMMAND name=lock\r\n")
            start = len(desktop.output)
            say(desktop, "poweroff", "unlock", "wrong")
            say(desktop, PHRASE, "unlock", "open")
            if b"WOLFOS_DESKTOP_COMMAND" in desktop.output[start:]:
                raise ValueError("a locked desktop took a command")
            desktop.nap()
            say(desktop, PHRASE, "unlock", "open")
            void = recovery_key(desktop, root, PHRASE)
            keys.append(recovery_key(desktop, root, PHRASE))
            desktop.enter("lock", "WOLFOS_DESKTOP_COMMAND name=lock\r\n")
            say(desktop, void, "unlock", "wrong")
            say(desktop, keys[0].replace(" ", "-"), "unlock", "open")
            desktop.start("spin", allow=False)
            leave(desktop)

        def by_key(desktop):
            desktop.wait("WOLFOS_HIBERNATION_ASKS\r\n")
            say(desktop, keys[0], "resume", "open")
            desktop.wait("WOLFOS_DESKTOP_AWAKE ")
            desktop.kill("spin", 1)
            # Whoever forgot the passphrase chooses another one with it, and
            # it is void then.
            desktop.enter("vault set", "WOLFOS_DESKTOP_COMMAND name=vault")
            say(desktop, keys[0], "replace", "next")
            command(desktop.qmp, WRONG)
            say(desktop, WRONG, "replace", "kept")
            desktop.enter("lock", "WOLFOS_DESKTOP_COMMAND name=lock\r\n")
            say(desktop, keys[0], "unlock", "wrong")
            say(desktop, WRONG, "unlock", "open")
            desktop.halt()

        def back(desktop):
            desktop.wait("WOLFOS_HIBERNATION_ASKS\r\n")
            say(desktop, WRONG, "resume", "wrong")
            say(desktop, PHRASE, "resume", "open")
            desktop.wait("WOLFOS_DESKTOP_AWAKE ")
            desktop.hear(1)
            # There it is not locked: whoever is here has said the words.
            desktop.kill("spin", 1)
            desktop.enter("disk check", "WOLFOS_DESKTOP_COMMAND name=disk_check\r\n")
            desktop.halt()

        def without(desktop):
            desktop.wait("WOLFOS_HIBERNATION_ASKS\r\n")
            for _ in range(2):
                desktop.qmp.execute("send-key", keys=[{"type": "qcode", "data": "esc"}])
                time.sleep(1)
            desktop.wait("WOLFOS_HIBERNATION_VOID ")
            # Who has not said it is still not let in.
            say(desktop, PHRASE, "unlock", "open")
            desktop.enter("vault remove", "WOLFOS_DESKTOP_COMMAND name=vault")
            say(desktop, PHRASE, "remove", "removed")
            desktop.enter("hibernate", "WOLFOS_DESKTOP_COMMAND name=hibernate\r\n")
            desktop.hear(1)
            desktop.halt()

        output = machine.run("a passphrase", locked)
        frames = check_gone(output[output.index("WOLFOS_DESKTOP_AWAKE "):], 2)
        if not isinstance(frames, int):
            raise ValueError(frames)
        if " passphrase=1\r\n" not in output or len(headers(image)) != 1:
            raise ValueError("the state is not sealed with the passphrase")
        if PHRASE.encode() in image.read_bytes():
            raise ValueError("the passphrase is on the disk")
        groups = keys[0].split()
        bits = b"".join((int(group) // 11).to_bytes(2, "little") for group in groups)
        if any(secret in image.read_bytes() for secret in (bits, keys[0].encode(), "".join(groups).encode())):
            raise ValueError("the recovery key is on the disk")
        shutil.copyfile(image, kept)
        output = machine.run("the passphrase again", back)
        # Until then it is a desktop like any other, that asks.
        said = output.index("WOLFOS_VAULT purpose=resume result=open")
        require(check_back(output[said:], frames, 1, ("nvme",)))
        if headers(image):
            raise ValueError("the state is still on the disk")
        shutil.copyfile(kept, image)
        output = machine.run("the recovery key", by_key)
        require(check_back(output[output.index("WOLFOS_VAULT purpose=resume result=open"):], frames, 1, ("nvme",)))
        shutil.copyfile(kept, image)
        output = machine.run("without it", without)
        require(check_void(output, "left_by_the_person"))
        if headers(image) or "WOLFOS_SLEEPING" in output:
            raise ValueError("a state is on the disk that nobody asked for")
    print("PASS: a session on the disk came back for the passphrase or the recovery key alone, and a locked desktop opened for them alone",
          flush=True)


class Tpm:
    """swtpm with the state in a folder of its own, for one start."""

    def __init__(self, root, device):
        self.root, self.device, self.proc = root, device, None

    def __enter__(self):
        self.state = self.root / "tpm"
        self.state.mkdir(exist_ok=True)
        return self

    def __exit__(self, *_):
        self.stop()

    def stop(self):
        if self.proc is not None:
            self.proc.terminate()
            self.proc.wait(10)
            self.proc = None

    def start(self):
        """It ends with its machine. How QEMU is told of it."""
        self.stop()
        socket = self.root / "tpm.sock"
        socket.unlink(missing_ok=True)
        self.proc = subprocess.Popen(["swtpm", "socket", "--tpm2", "--tpmstate", f"dir={self.state}", "--ctrl", f"type=unixio,path={socket}"])
        while not socket.exists():
            if self.proc.poll() is not None:
                raise RuntimeError("swtpm did not start")
            time.sleep(0.05)
        return ["-chardev", f"socket,id=tpmc,path={socket}", "-tpmdev", "emulator,id=tpm0,chardev=tpmc",
                "-device", f"{self.device},tpmdev=tpm0"]


def with_tpm(installed, device):
    with tempfile.TemporaryDirectory(prefix="wolfos-hibernate-") as folder, Tpm(Path(folder), device) as tpm:
        root = Path(folder)
        image, keys = root / "disk.img", []
        shutil.copyfile(installed, image)
        machine = Machine(root, image)

        def leaves(desktop):
            desktop.enter("power hibernate off", "WOLFOS_DESKTOP_SETTINGS_SAVED ")
            desktop.enter("vault set tpm", "WOLFOS_DESKTOP_COMMAND name=vault")
            command(desktop.qmp, PHRASE)
            say(desktop, PHRASE, "set", "kept", True)
            desktop.enter("lock", "WOLFOS_DESKTOP_COMMAND name=lock\r\n")
            say(desktop, WRONG, "unlock", "wrong", True)
            say(desktop, PHRASE, "unlock", "open", True)
            desktop.start("spin", allow=False)
            leave(desktop)

        def back(desktop):
            desktop.wait("WOLFOS_HIBERNATION_ASKS\r\n")
            say(desktop, PHRASE, "resume", "open", True)
            desktop.wait("WOLFOS_DESKTOP_AWAKE ")
            desktop.hear(1)
            desktop.kill("spin", 1)
            # Another one, with another part; the file of the first is gone.
            desktop.enter("vault set tpm", "WOLFOS_DESKTOP_COMMAND name=vault")
            say(desktop, PHRASE, "replace", "next", True)
            command(desktop.qmp, WRONG)
            say(desktop, WRONG, "replace", "kept", True)
            keys.append(recovery_key(desktop, root, WRONG, True))
            desktop.enter("ls", "WOLFOS_DESKTOP_COMMAND name=ls\r\n")
            desktop.halt()

        def refused(why, times=1):
            def body(desktop):
                for _ in range(times):
                    start = len(desktop.output)
                    command(desktop.qmp, PHRASE)
                    desktop.wait(" tpm=1\r\n" if times > 1 else "WOLFOS_VAULT_NOT_TRIED ", start)
                    # The desk's own pause after wrong ones.
                    time.sleep(6 if times > 1 else 0)
                start = len(desktop.output)
                command(desktop.qmp, WRONG)
                desktop.wait(f"WOLFOS_VAULT_NOT_TRIED reason={why}", start)
                # The paper opens it without that TPM's part.
                # What could not be tried is still there.
                desktop.qmp.execute("send-key", keys=[{"type": "qcode", "data": "esc"}])
                time.sleep(.5)
                say(desktop, keys[0], "unlock", "open", True)
            return body

        output = machine.run(f"{device}: a passphrase", leaves, extra=tpm.start())
        frames = check_gone(output, 2)
        if not isinstance(frames, int) or " passphrase=1\r\n" not in output:
            raise ValueError(frames)
        if output.count("WOLFOS_TPM_SHUTDOWN") != 1:
            raise ValueError("the TPM was not told that the machine goes off")
        output = machine.run(f"{device}: the passphrase again", back, extra=tpm.start())
        require(check_back(output[output.index("WOLFOS_VAULT purpose=resume result=open"):], frames, 1, ("nvme",)))
        # Another machine's TPM opens nothing.
        shutil.move(tpm.state, root / "own")
        tpm.state.mkdir()
        machine.run(f"{device}: another TPM", refused("this TPM does not know"), extra=tpm.start())
        tpm.stop()
        shutil.rmtree(tpm.state)
        shutil.move(root / "own", tpm.state)
        # swtpm lets three wrong ones pass; then not even the right one.
        machine.run(f"{device}: many tries", refused("the TPM takes no more tries", 2), extra=tpm.start())
    print(f"PASS: with a part of the key in a TPM ({device}) only that TPM and the passphrase opened the session, "
          "and it stopped many tries", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("iso", type=Path)
    parser.add_argument("--only", choices=("vtd", "amdvi", "cpus", "void", "laptop", "refused", "passphrase", "tpm"))
    parser.add_argument("--cpus", default="1,2,4,8,16")
    arguments = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="wolfos-hibernate-") as folder:
        try:
            installed = install(arguments.iso, Path(folder))
            tests = {
                "refused": lambda: refused(arguments.iso, installed), "void": lambda: voided(installed),
                "passphrase": lambda: passphrase(installed),
                "tpm": lambda: [with_tpm(installed, device) for device in ("tpm-crb", "tpm-tis")],
                "laptop": lambda: laptop(installed),
                "cpus": lambda: [processors(installed, int(cpus)) for cpus in arguments.cpus.split(",")],
                "vtd": lambda: with_devices(installed, UNIT_DEVICE, "behind VT-d"),
                "amdvi": lambda: with_devices(installed, AMD_UNIT_DEVICE, "behind AMD-Vi"),
            }
            for name, test in tests.items():
                if arguments.only in (None, name):
                    test()
        except (RuntimeError, TimeoutError, OSError, ValueError) as problem:
            print(f"FAIL: {problem}")
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
