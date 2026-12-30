#!/usr/bin/env python3
"""A network that is plugged into USB on a normal boot (ADR-0548): the ISO
everybody starts, with an xHCI controller behind VT-d.

1. QEMU's `usb-net` (CDC ECM), on a machine with no other network. It is plugged
   in while the desktop runs, `fetch` gets a page over it, pulled out there is no
   network, and back again the page comes again.
2. An adapter that speaks NCM in its second configuration
   (`usbredir_network_device.py`), with frames in batches and broken blocks. Its
   own cable is pulled and put back.
3. A telephone that shares its connection by RNDIS, with late and strange answers
   and a question of its own.
4. The telephone beside a built-in 82574L: it goes first while it is there, and
   the built-in one goes on after it.

What the host served decides. This proves nothing about physical adapters or
telephones."""
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

from e1000e_desktop_smoke import PAGE, Host, page
from protected_desktop_smoke import UNIT_DEVICE, Desktop, require
from qemu_desktop_usb_smoke import CONTROLLER
from usbredir_network_device import ADDRESS, Adapter, Phone

OFFLINE, ONLINE = "WOLFOS_NET_LINK up=0\r\n", "WOLFOS_NET_LINK up=1\r\n"
BAD = ("WOLFOS_USB_TROUBLE", "WOLFOS_USB_REFUSED", "WOLFOS_USB_CONTROLLER_FAILED", "WOLFOS_NET_DEVICE_FAILED", "WOLFOS_DESKTOP_ERROR",
       "WOLFOS_DEVICE_LEFT_OUT", "WOLFOS_DEVICE_FAULT", "WOLFOS_PANIC")


def check(output: str, plugged: int, protocols: list[str]) -> str | None:
    """What the kernel says of it all, or what is wrong with that."""
    # QEMU's machine has such a controller always.
    output = output.replace("WOLFOS_DEVICE_LEFT_OUT name=ahci reason=no_sata_disk", "")
    for bad in BAD:
        if bad in output:
            return next(line for line in output.splitlines() if bad in line)
    found = [line.split("protocol=")[1].split()[0] for line in output.splitlines() if line.startswith("WOLFOS_USB_NETWORK ")]
    if found != protocols:
        return f"networks {found}, not {protocols}"
    if f"WOLFOS_USB_OK plugged={plugged} " not in output:
        return f"not {plugged} devices plugged in"
    if "WOLFOS_NET_DESKTOP_OK " not in output:
        return "the network did not end well"
    return None


def after(desktop: Desktop, start: int, *markers: str) -> int:
    for marker in markers:
        desktop.wait(marker, start)
        start = desktop.output.index(marker.encode(), start)
    return start


def no_network(desktop: Desktop, port: int) -> None:
    pid = desktop.start(f"fetch 10.0.2.2:{port}/a/page")
    marker = f"WOLFOS_APP_EXIT name=fetch pid={pid} exit="
    desktop.wait(marker)
    at = desktop.output.index(marker.encode()) + len(marker)
    desktop.wait("\r\n", at)
    if desktop.output[at:at + 2] == b"0 ":
        raise ValueError("a page came over no network")


def ecm(iso: Path, root: Path, port: int) -> None:
    adapter = {"driver": "usb-net", "bus": "usb.0", "netdev": "n0", "id": "net", "mac": "52:54:00:aa:bb:cc"}
    desktop = Desktop(iso, root, [*UNIT_DEVICE, *CONTROLLER, "-netdev", "user,id=n0,ipv6=off"])
    try:
        desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
        no_network(desktop, port)
        for turn in range(2):
            start = len(desktop.output)
            desktop.qmp.execute("device_add", **adapter)
            after(desktop, start, "WOLFOS_USB_NETWORK protocol=ecm ", ONLINE)
            # The same adapter keeps the address it was given.
            desktop.wait("WOLFOS_NET_ONLINE address=10.0.2.15 ")
            desktop.fetch(port)
            start = len(desktop.output)
            desktop.qmp.execute("device_del", id="net")
            after(desktop, start, "WOLFOS_USB_UNPLUGGED ")
            after(desktop, start, OFFLINE)
            no_network(desktop, port)
            # QEMU lets the network behind it go with it.
            if not turn:
                desktop.qmp.execute("netdev_del", id="n0")
                desktop.qmp.execute("netdev_add", type="user", id="n0", ipv6=False)
        require(check(desktop.halt(), 2, ["ecm"] * 2))
    finally:
        desktop.stop()
    print("PASS: an adapter plugged in brought the network, twice, and took it with it", flush=True)


def software(iso: Path, root: Path, port: int, kind: type, built_in: bool) -> None:
    channel = root / "usb.sock"
    channel.unlink(missing_ok=True)
    with socket.socket(socket.AF_UNIX) as listener, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as wire, \
            socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as place:
        listener.bind(str(channel))
        listener.listen(1)
        wire.bind(("127.0.0.1", 0))
        place.bind(("127.0.0.1", 0))
        (host, ours), theirs = wire.getsockname(), place.getsockname()[1]
        place.close()
        device = kind(listener, wire, (host, theirs))
        device.start()
        # Its frames and QEMU's own network meet in a hub.
        network = [
            "-netdev", "user,id=far,ipv6=off", "-netdev", "hubport,id=a,hubid=0,netdev=far",
            "-netdev", f"dgram,id=wire,local.type=inet,local.host={host},local.port={theirs},remote.type=inet,remote.host={host},remote.port={ours}",
            "-netdev", "hubport,id=b,hubid=0,netdev=wire",
            "-chardev", f"socket,id=channel,path={channel}", "-device", "usb-redir,chardev=channel,bus=usb.0,port=1,id=net",
        ]
        if built_in:
            # A network of its own, that gives another address.
            network += ["-netdev", "user,id=near,ipv6=off,dhcpstart=10.0.2.77", "-device", "e1000e,netdev=near,mac=52:54:00:00:00:01,id=nic0"]
        desktop = Desktop(iso, root, [*UNIT_DEVICE, *CONTROLLER, *network])
        name = kind.__name__
        try:
            desktop.enter("layout us", "WOLFOS_DESKTOP_LAYOUT name=us\r\n")
            address = ":".join(f"{byte:02x}" for byte in ADDRESS)
            start = after(desktop, 0, f"address={address}\r\n")
            desktop.wait("WOLFOS_NET_ONLINE address=10.0.2.15 ")
            for _ in range(3):
                pid = desktop.start(f"fetch 10.0.2.2:{port}/a/page")
                desktop.wait(f"WOLFOS_APP_SAVED pid={pid} path=data/fetch/last bytes={len(PAGE)}\r\n")
                desktop.ended("fetch", pid)
            if device.failure:
                raise device.failure
            if not device.heard or not device.batches:
                raise ValueError(f"{name}: {device.heard} frames from the guest, {device.batches} batches to it")
            if built_in:
                start = len(desktop.output)
                device.unplug()
                after(desktop, start, "WOLFOS_USB_UNPLUGGED ")
                after(desktop, start, OFFLINE, "WOLFOS_NET_ONLINE address=10.0.2.77 ")
                start = len(desktop.output)
                device.plug()
                after(desktop, start, "WOLFOS_USB_NETWORK ", "WOLFOS_NET_ONLINE address=10.0.2.15 ")
            else:
                start = len(desktop.output)
                with device.lock:
                    device.plugged_in(False)
                desktop.wait(OFFLINE, start)
                no_network(desktop, port)
                start = len(desktop.output)
                with device.lock:
                    device.plugged_in(True)
                desktop.wait(ONLINE, start)
            pid = desktop.start(f"fetch 10.0.2.2:{port}/a/page")
            desktop.ended("fetch", pid)
            if kind is Phone:
                with device.lock:
                    device.ask()
                end = time.monotonic() + 10
                while not device.kept:
                    if time.monotonic() > end:
                        raise TimeoutError("the telephone's question was not answered")
                    time.sleep(0.05)
            turns = 2 if built_in else 1
            require(check(desktop.halt(), turns, ["rndis" if kind is Phone else "ncm"] * turns))
            if device.failure:
                raise device.failure
        except Exception:
            print(desktop.text()[-5000:], device.failure, file=sys.stderr)
            raise
        finally:
            desktop.stop()
        print(f"PASS: {name}{' before a built-in device' if built_in else ''}: {device.heard} frames from the guest, {device.said} to it, "
              f"{device.batches} transfers with several", flush=True)


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} ISO", file=sys.stderr)
        return 2
    iso = Path(sys.argv[1])
    try:
        with tempfile.TemporaryDirectory(prefix="wolfos-usbnet-") as tmp, Host(page) as web:
            root = Path(tmp)
            ecm(iso, root, web.port)
            software(iso, root, web.port, Adapter, False)
            software(iso, root, web.port, Phone, False)
            software(iso, root, web.port, Phone, True)
    except (OSError, ValueError, RuntimeError, TimeoutError, subprocess.SubprocessError) as error:
        print(f"FAIL: {type(error).__name__}: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
