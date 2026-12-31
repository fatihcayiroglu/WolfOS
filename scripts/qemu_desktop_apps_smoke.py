#!/usr/bin/env python3
"""Linux programs come as packages and as an AppImage, and run (ADR-0570, ADR-0571, ADR-0577).

On an empty volume WolfLinux installs a small Linux from Ubuntu's own packages, once the
person has said so: what is on the disk then is, byte for byte, what Debian's own tool
unpacks on this host, and that tool can read what was written down. bash, coreutils, mawk
and jq of it run a script; Neovim's AppImage, as its authors published it, unpacks itself
and runs. Lua and what it needs come from Fedora's packages and run on Ubuntu's C library,
with the libraries found by the list that WolfLinux makes. A package of our own is refused without what it needs, installed, upgraded with
a setting that the person changed, and removed. This proves nothing about physical
devices."""
from __future__ import annotations

from pathlib import Path
import hashlib
import os
import struct
import subprocess
import sys
import tempfile
import time

from protected_desktop_smoke import UNIT_DEVICE, Desktop, nvme
from qemu_desktop_mac_smoke import PROCESSOR
from qemu_desktop_open_smoke import ended, spawned
from qemu_desktop_questions_smoke import key
from wolffs_image import Volume

LINUX = "data/linux"
STATUS = "var/lib/dpkg/status"
LINK = ".@link"
SCRIPT = r"""set -e
cd "$HOME"
wolf-poem > poem
echo lines=3 > /etc/wolf-poem.conf
for word in kurt ay deniz; do echo "$word ${#word}"; done | sort | mawk '{ all += $2; print $1 } END { print all }' > sorted
echo '{"kurt":{"yavru":[1,2,3]}}' | jq -c '.kurt.yavru | map(. * 14)' > jq
readlink -f /lib64/ld-linux-x86-64.so.2 > links
ls /usr/share/wolf-poem > listed
sha256sum /usr/bin/jq > sum
"""
# Of Fedora's: a program that is linked with libraries in /usr/lib64.
RPM_SCRIPT = """local file = io.open("/home/lua", "w")
file:write(_VERSION, " ", ("kurt"):upper(), " ", 6 * 7, " ", math.floor(math.exp(2)), "\\n")
file:close()
"""
WANT = {
    "lua": "Lua 5.4 KURT 42 7\n",
    "poem": "AY 1\n", "sorted": "ay\ndeniz\nkurt\n11\n", "jq": "[14,28,42]\n", "listed": "poem1\nşiir\n", "from menu": "AY 2\nKAR\nORMAN\n",
    "links": "/usr/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2\n",
}
LUA = "vim.fn.writefile({ vim.fn.string(6 * 7), tostring(vim.version()), vim.fn.toupper('kurt') }, '/home/nvim')\n"


def unpacked(debs: Path, to: Path) -> dict[str, bytes]:
    """What Debian's own tool makes of the packages: every file, and links as they are kept."""
    for name in ("bin", "sbin", "lib", "lib64"):
        (to / "usr" / name).mkdir(parents=True)
        (to / name).symlink_to(f"usr/{name}")
    for package in sorted(debs.glob("*.deb")):
        tar = subprocess.run(["dpkg-deb", "--fsys-tarfile", str(package)], check=True, capture_output=True).stdout
        subprocess.run(["tar", "-x", "--no-same-owner", "--keep-directory-symlink", "-C", str(to)], input=tar, check=True)
    found = {}
    for path in to.rglob("*"):
        name = str(path.relative_to(to))
        if path.is_symlink():
            found[name + LINK] = os.readlink(path).encode()
        elif path.is_file():
            # The person who made the archive may keep others from reading a file.
            path.chmod(0o644)
            found[name] = path.read_bytes()
    return found


def of_fedora(rpms: Path) -> tuple[dict[str, bytes], list[str]]:
    """The files of those packages, read once more by other means, and the packages' names."""
    found, names = {}, []
    for package in sorted(rpms.glob("*.rpm")):
        names.append(package.name.rsplit("-", 2)[0])
        data = package.read_bytes()
        at = 96
        for _ in range(2):
            at = (at + 7) // 8 * 8
            count, size = struct.unpack(">II", data[at + 8:at + 16])
            at += 16 + 16 * count + size
        cpio = subprocess.run(["zstd", "-dc"], input=data[at:], check=True, capture_output=True).stdout
        at, twins = 0, {}
        while (head := [int(cpio[at + 6 + 8 * n:at + 14 + 8 * n], 16) for n in range(13)]) and (name := cpio[at + 110:at + 109 + head[11]].decode()) != "TRAILER!!!":
            begin = (at + 110 + head[11] + 3) // 4 * 4
            at = (begin + head[6] + 3) // 4 * 4
            name = name.removeprefix("./")
            if head[1] >> 12 == 0o12:
                found[name + LINK] = cpio[begin:begin + head[6]]
            elif head[1] >> 12 == 0o10:
                # Of a file with several names, the last one has the bytes.
                twins.setdefault(head[0], []).append(name)
                found |= dict.fromkeys(twins[head[0]], cpio[begin:begin + head[6]])
    return found, names


def use(desktop) -> None:
    def typed(line: str, status: int, seconds: int = 60, window: bool = False) -> None:
        end = time.monotonic() + seconds
        desktop.deadline = end
        at = len(desktop.output)
        desktop.enter(line, "WOLFOS_APP_SPAWN ")
        pid = spawned(desktop, at, "linux")
        if window:
            # Its window says what it is and asks; until it hears yes it changes nothing.
            quiet(4)
            if b"data/linux/" in desktop.output[at:]:
                raise ValueError(f"{line}: something was written before the person said so")
            # Enter is for the button there is: yes, and at the end to close it.
            while f"WOLFOS_APP_EXIT name=linux pid={pid} ".encode() not in desktop.output[at:]:
                if time.monotonic() > end:
                    raise TimeoutError(f"{line}: its window stays")
                key(desktop, "ret")
                quiet(2)
        desktop.deadline = end
        ended(desktop, at, "linux", pid, status)

    def quiet(seconds: int) -> None:
        """Read what is said meanwhile, so that nothing waits to be read."""
        desktop.deadline = time.monotonic() + seconds
        try:
            desktop.wait("nothing says this", len(desktop.output))
        except TimeoutError:
            pass

    desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
    # Without what it needs it is not installed.
    typed("run programs/poem1.deb", 1, window=True)
    typed("run linux /programs/rpms", 1, window=True)
    typed("run linux /programs/debs", 0, 400, window=True)
    typed("run linux /programs/rpms", 0, 120, window=True)
    typed("run linux lua /wolfos/programs/script.lua", 0)
    typed("run programs/poem1.deb", 0, window=True)
    typed("run linux bash /wolfos/programs/script.sh", 0, 120)
    typed("run programs/poem2.deb", 0, window=True)
    # The desktop's menu has it by the name it gives itself (ADR-0572).
    desktop.deadline = time.monotonic() + 60
    at = len(desktop.output)
    key(desktop, "meta_l")
    time.sleep(1)
    for letter in "poem":
        key(desktop, letter)
    time.sleep(1)
    key(desktop, "ret")
    ended(desktop, at, "linux", spawned(desktop, at, "linux"), 0)
    typed("run programs/nvim.appimage --clean -l /wolfos/nvim.lua", 0, 400)
    typed("run linux --remove coreutils", 1)
    typed("run linux --remove lua-libs", 1)
    typed("run linux --remove hello", 0)
    typed("run linux --remove wolf-poem jq", 0)
    text = desktop.text()
    for bad in ("WOLFOS_APP_FAULT", "WOLFOS_APP_BAD_FRAME", "WOLFOS_EXCEPTION_UNEXPECTED", "WOLFOS_APP_LEAKED", "WOLFOS_DESKTOP_ERROR"):
        if bad in text:
            raise ValueError(f"{bad} was reported")


def proof(iso: Path, apps: Path) -> None:
    with tempfile.TemporaryDirectory(prefix="wolfos-apps-") as folder:
        root = Path(folder)
        disk = root / "disk.img"
        with disk.open("wb") as image:
            image.truncate(256 << 20)
        volume = Volume(disk, root)
        volume.format()
        for name in ("data", LINUX, f"{LINUX}/home", f"{LINUX}/tmp", "programs", "programs/debs", "programs/rpms"):
            volume.mkdir(name)
        for path in sorted(apps.rglob("*")):
            if path.is_file():
                volume.put(f"programs/{path.relative_to(apps)}", path.read_bytes())
        volume.put("programs/script.sh", SCRIPT.encode())
        volume.put("programs/script.lua", RPM_SCRIPT.encode())
        volume.put("nvim.lua", LUA.encode())
        desktop = Desktop(iso, root, [*UNIT_DEVICE, *nvme(disk), "-cpu", PROCESSOR])
        try:
            use(desktop)
            desktop.halt()
        except BaseException:
            print(desktop.text()[-6000:], file=sys.stderr)
            if desktop.proc.poll() is None:
                desktop.qmp.execute("screendump", filename=str(iso.with_suffix(".apps.failed.ppm").resolve()))
            raise
        finally:
            desktop.stop()
        for name, want in WANT.items():
            if (found := volume.get(f"{LINUX}/home/{name}").decode()) != want:
                raise ValueError(f"{name} is {found!r}, not {want!r}")
        files = unpacked(apps / "debs", root / "debs")
        said = volume.get(f"{LINUX}/home/nvim").decode().split("\n")
        if said[0] != "42" or not said[1].startswith("0.10.4") or said[2] != "KURT":
            raise ValueError(f"Neovim said {said}")
        if volume.get(f"{LINUX}/home/sum").decode() != f"{hashlib.sha256(files['usr/bin/jq']).hexdigest()}  /usr/bin/jq\n":
            raise ValueError("sha256sum found another sum")
        # What was removed again, with its two libraries still there.
        gone = {name for name in files if name in ("usr/bin/jq", "usr/share/man/man1/jq.1.gz") or name.startswith("usr/share/doc/jq/")}
        fedora, names = of_fedora(apps / "rpms")
        gone |= {name for name in fedora if name not in files and ("hello" in name or name.startswith("usr/lib/.build-id/") and b"/hello" in fedora[name])}
        for name, want in (files | fedora).items():
            try:
                found = volume.get(f"{LINUX}/{name}")
            except ValueError:
                found = None
            if found != (None if name in gone else want):
                raise ValueError(f"{name} is not as it was packed" if found is not None else f"{name} is not there")
        try:
            raise AssertionError(volume.get(f"{LINUX}/var/lib/wolfos/menu/Poem Reader"))
        except ValueError:
            pass
        # The setting the person changed stays, and nothing else of that package.
        if volume.get(f"{LINUX}/etc/wolf-poem.conf") != b"lines=3\n":
            raise ValueError("the person's own setting is lost")
        # And Debian's own tool knows what is installed.
        admin = root / "admin/var/lib/dpkg"
        admin.mkdir(parents=True)
        (admin / "status").write_bytes(volume.get(f"{LINUX}/{STATUS}"))
        known = subprocess.run(["dpkg-query", f"--admindir={admin}", "-W", "-f", "${Package} ${db:Status-Abbrev}\n"], check=True, capture_output=True, text=True).stdout.split("\n")
        want = sorted(subprocess.run(["dpkg-deb", "-f", str(package), "Package"], check=True, capture_output=True, text=True).stdout.strip() for package in (apps / "debs").glob("*.deb"))
        if sorted(line.split()[0] for line in known if line) != sorted({*want, *names} - {"jq", "hello"}) or any(not line.endswith("ii ") for line in known if line):
            raise ValueError(f"dpkg knows of {known}")
    print(f"PASS: {len(want)} packages of Ubuntu and {len(names)} of Fedora are installed as they were packed and run; one is refused, upgraded and removed; Neovim's AppImage runs", flush=True)


def main() -> int:
    if len(sys.argv) != 3 or not Path(sys.argv[1]).is_file():
        print(f"usage: {sys.argv[0]} ISO APPS", file=sys.stderr)
        return 2
    try:
        proof(*map(Path, sys.argv[1:]))
    except (RuntimeError, TimeoutError, OSError, ValueError, subprocess.SubprocessError) as problem:
        print(f"FAIL: {problem!r}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
