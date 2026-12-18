#!/usr/bin/env python3
import unittest

from xhci_smoke import check_evidence, qemu_command
from pathlib import Path


def log(vendor="0x000d", caps=None, protocols="usb3=1-4 usb2=5-8 legacy_support=0 bios_handoff=0",
        pagesize=4096, max_slots=8, noop=20, cmd_wraps=3, ev_wraps=1, slot=1, enable_cc=1,
        disable_cc=1, not_enabled_cc=11, ports=((5, 0, 5), (7, 0, 7)), protocol="2",
        speed="high", link_after=0, connected=2, events=25, extra="", boot=True, swap=False,
        devices=None, wait="WOLFOS_XHCI_HID_WAIT port=5 slot=1 dci=3",
        type_wait="WOLFOS_XHCI_TYPE_WAIT port=5 slot=1 dci=3 vector=0x44"):
    caps = caps or ("version=0x0100 caplength=0x40 slots=64 interrupters=16 ports=8 erst_max=1 "
                    "scratchpad=0 ac64=1 context_bytes=32 runtime=0x1000 doorbell=0x2000")
    lines = [
        "WOLFOS_SMP_OK cpus=2",
        f"WOLFOS_XHCI_BEGIN bdf=00:02.0 vendor=0x1b36 device={vendor} bar0=0xfebf0000 "
        "bus_master_was_on=1",
        f"WOLFOS_XHCI_CAPS {caps}",
        f"WOLFOS_XHCI_PROTOCOLS {protocols}",
        f"WOLFOS_XHCI_RESET was_running=1 halted=1 reset=1 cnr=0 pagesize={pagesize} "
        f"max_slots_enabled={max_slots}",
        f"WOLFOS_XHCI_COMMANDS noop={noop} command_ring_entries=8 command_wraps={cmd_wraps} "
        f"event_ring_entries=16 event_wraps={ev_wraps} enabled_slot={slot} "
        f"enable_slot_cc={enable_cc} disable_slot_cc={disable_cc} not_enabled_slot=2 "
        f"not_enabled_cc={not_enabled_cc}",
    ]
    for port, before, event in ports:
        lines.append(
            f"WOLFOS_XHCI_PORT port={port} protocol=usb{protocol} speed={speed} "
            f"enabled_before={before} reset=1 event_port={event} enabled_after=1 "
            f"link_after={link_after}"
        )
    for line in (devices if devices is not None else (device(), device(7, 2, 2, "0x00", "0x00"))):
        lines.append(line)
    lines.append(
        f"WOLFOS_XHCI_OK ports_connected={connected} events={events} stopped=1 "
        "registers_cleared=1 bus_master_left=0 frames_returned=1 unmapped=1"
    )
    if swap:
        lines[2], lines[3] = lines[3], lines[2]
    if type_wait:
        lines.insert(2, type_wait)
    if wait:
        lines.insert(2, wait)
    if extra:
        lines.append(extra)
    if boot:
        lines.append("WOLFOS_BOOT_OK")
    return "\n".join(lines) + "\n"


def configured(port=5, slot=1, entries=3, dci=3, interval=None, config=1, requests=None,
               slot_state="configured", ep_state="running"):
    interval = interval if interval is not None else (6 if port == 5 else 3)
    requests = requests if requests is not None else (3 if port == 5 else 2)
    return (f"WOLFOS_XHCI_CONFIGURED port={port} slot={slot} slot_state={slot_state} "
            f"context_entries={entries} dci={dci} ep_state={ep_state} "
            f"interval_field={interval} set_configuration={config} requests={requests}")


def keyboard(port=5, modifiers="0x00", keys="04", letters="a", press_length=8,
             release_empty=1, release_length=8):
    return (f"WOLFOS_XHCI_KEYBOARD port={port} protocol=boot idle=0 "
            f"press_modifiers={modifiers} press_keys={keys} press_letters={letters} "
            f"press_length={press_length} release_empty={release_empty} "
            f"release_length={release_length}")


def msix(port=5, entry=0, table_size=16, vector="0x44", dest=0, reports=14, waits=None,
         exact=None, interrupts=None, eoi=None, spurious=0, ip_on_wake=0, pending_after=0,
         lapic_idle=1, imod=0, restored=1):
    waits, exact, interrupts = (reports if value is None else value
                                for value in (waits, exact, interrupts))
    eoi = interrupts if eoi is None else eoi
    return (f"WOLFOS_XHCI_MSIX port={port} entry={entry} table_size={table_size} "
            f"vector={vector} dest={dest} reports={reports} waits={waits} exact={exact} "
            f"interrupts={interrupts} eoi={eoi} spurious={spurious} ip_on_wake={ip_on_wake} "
            f"pending_after={pending_after} lapic_idle={lapic_idle} imod={imod} "
            f"restored={restored}")


def typed(port=5, reports=14, rollovers=0, presses=7, backspaces=1, unmapped=0, entries=8,
          trbs=None, wraps=None, text="help", command="help", msix_line=None):
    """The typed line and, unless `msix_line` replaces it ("" drops it),
    its MSI-X delivery line."""
    trbs = 2 + reports if trbs is None else trbs
    wraps = (trbs - 1) // (entries - 1) if wraps is None else wraps
    line = (f"WOLFOS_XHCI_TYPED port={port} reports={reports} rollovers={rollovers} "
            f"presses={presses} backspaces={backspaces} unmapped={unmapped} "
            f"ring_entries={entries} ring_trbs={trbs} ring_wraps={wraps} text={text} "
            f"command={command}")
    delivery = msix(reports=reports) if msix_line is None else msix_line
    return line + ("\n" + delivery if delivery else "")


def idle(port=7, idle_ms=4, length=6, report="000000000000"):
    return f"WOLFOS_XHCI_HID_IDLE port={port} idle_ms={idle_ms} length={length} report={report}"


# A boot keyboard's report descriptor (QEMU's usb-kbd shape) and an
# absolute pointer's (usb-tablet shape); only their first bytes are pinned.
KEYBOARD_DESCRIPTOR = (
    "05010906a101750195080507" "19e029e715002501810295017508810195057501"
    "05081901290591029501750391019506750815002"
    "5ff050719002" "9ff8100c0"
)
TABLET_DESCRIPTOR = (
    "05010902a1010901a100050919012905150025019505750181029501750381010501"
    "0930093115002" "6ff7f35004" "6ff7f751095028102050109381581257f35004500"
    "750895018106c0c0"
)
TABLET_LAYOUT = {
    "report_id": "0", "absolute": "1", "buttons": "5", "buttons_offset": "0",
    "x_offset": "8", "x_bits": "16", "x_min": "0", "x_max": "32767", "y_offset": "24",
    "y_bits": "16", "y_max": "32767", "wheel": "relative", "wheel_offset": "40",
    "wheel_bits": "8", "idle_buttons": "0", "idle_x": "0", "idle_y": "0", "idle_wheel": "0",
}
KEYBOARD_LAYOUT = {
    "modifiers_offset": "0", "keys_offset": "16", "key_slots": "6", "key_usage_max": "0xff",
    "led_bits": "8", "input_bytes": "8",
}


def report_descriptor(port, raw, kind, layout, input_bits, output_bits, fields, collections,
                      length=None, report_ids=0):
    length = len(raw) // 2 if length is None else length
    rest = "".join(f"{k}={v} " for k, v in layout.items())
    return (f"WOLFOS_XHCI_REPORT_DESCRIPTOR port={port} length={length} fields={fields} "
            f"input_bits={input_bits} output_bits={output_bits} collections={collections} "
            f"report_ids={report_ids} kind={kind} {rest}bytes={raw}")


def kb_descriptor(port=5, raw=KEYBOARD_DESCRIPTOR, kind="boot_keyboard", input_bits=64,
                  **overrides):
    layout = dict(KEYBOARD_LAYOUT)
    length = overrides.pop("length", None)
    report_ids = overrides.pop("report_ids", 0)
    layout.update(overrides)
    return report_descriptor(port, raw, kind, layout, input_bits, 8, 3, 1, length, report_ids)


def tablet_descriptor(port=7, raw=TABLET_DESCRIPTOR, kind="pointer", input_bits=48,
                      **overrides):
    layout = dict(TABLET_LAYOUT)
    length = overrides.pop("length", None)
    report_ids = overrides.pop("report_ids", 0)
    layout.update(overrides)
    return report_descriptor(port, raw, kind, layout, input_bits, 0, 4, 2, length, report_ids)


def kb_hid(report=None, cfg=None, layout=None, line=None):
    parts = [cfg or configured(), layout if layout is not None else kb_descriptor(),
             report if report is not None else keyboard(),
             line if line is not None else typed()]
    return "\n".join(part for part in parts if part)


def tablet_hid(report=None, cfg=None, layout=None):
    parts = [cfg or configured(7, 2), layout if layout is not None else tablet_descriptor(),
             report if report is not None else idle()]
    return "\n".join(part for part in parts if part)


def device(port=5, slot=1, address=1, subclass="0x01", protocol="0x01", hid=None, **fields):
    # QEMU 8.2.2's high-speed descriptors: the keyboard polls every 2^(7-1)
    # microframes, the tablet every 2^(4-1).
    values = {
        "speed": "high", "max_packet0": "64", "usb": "0x0200", "class": "0x00",
        "vendor": "0x0627", "product": "0x0001", "release": "0x0000", "configurations": "1",
        "config": "1", "interfaces": "1", "total": "34", "hid": "1", "endpoint": "0x81",
        "type": "interrupt", "ep_max_packet": "8", "interval": "7" if port == 5 else "4",
        "transfers": "4",
    }
    values.update(fields)
    v = values
    return (
        f"WOLFOS_XHCI_DEVICE port={port} slot={slot} address={address} slot_state=addressed "
        f"ep0=running speed={v['speed']} max_packet0={v['max_packet0']} usb={v['usb']} "
        f"class={v['class']} vendor={v['vendor']} product={v['product']} "
        f"release={v['release']} configurations={v['configurations']} config={v['config']} "
        f"interfaces={v['interfaces']} total={v['total']} if_class=0x03 "
        f"if_subclass={subclass} if_protocol={protocol} hid={v['hid']} "
        f"endpoint={v['endpoint']} type={v['type']} ep_max_packet={v['ep_max_packet']} "
        f"interval={v['interval']} transfers={v['transfers']} disabled=1"
    ) + hid_lines(port, slot, hid)


def hid_lines(port, slot, hid):
    """The CONFIGURED and report lines that follow a DEVICE line; `hid`
    replaces them (a string), drops them (False) or picks the port's own
    (None)."""
    if hid is False:
        return ""
    if hid is None:
        hid = kb_hid() if port == 5 else tablet_hid()
    return "\n" + hid


TABLET = device(7, 2, 2, "0x00", "0x00")


class EvidenceTests(unittest.TestCase):
    def rejected(self, output):
        self.assertIsNotNone(check_evidence(output))

    def test_good_log(self):
        self.assertIsNone(check_evidence(log()))
        self.assertIsNone(check_evidence(log().replace("was_running=1", "was_running=0")))

    def test_wrong_device_or_capabilities(self):
        self.rejected(log(vendor="0x0010"))
        self.rejected(log(caps="version=0x0100 caplength=0x40 slots=64 interrupters=16 ports=8 "
                               "erst_max=1 scratchpad=2 ac64=1 context_bytes=32 runtime=0x1000 "
                               "doorbell=0x2000"))
        self.rejected(log(protocols="usb3=5-8 usb2=1-4 legacy_support=0 bios_handoff=0"))
        self.rejected(log(protocols="usb3=1-4 usb2=none legacy_support=0 bios_handoff=0"))
        self.rejected(log(pagesize=0))
        self.rejected(log(max_slots=64))

    def test_commands_and_rings(self):
        self.rejected(log(noop=19))
        self.rejected(log(cmd_wraps=2))
        self.rejected(log(ev_wraps=0))
        self.rejected(log(events=24))
        self.rejected(log(slot=2))
        self.rejected(log(enable_cc=9))
        self.rejected(log(disable_cc=11))
        # The never-enabled slot must be refused, and refused for that reason.
        self.rejected(log(not_enabled_cc=1))
        self.rejected(log(not_enabled_cc=5))

    def test_ports(self):
        self.rejected(log(ports=((5, 0, 5),), connected=1, events=24))
        self.rejected(log(ports=((5, 0, 5), (6, 0, 6))))
        self.rejected(log(ports=((5, 1, 5), (7, 0, 7))))
        self.rejected(log(ports=((5, 0, 7), (7, 0, 5))))
        self.rejected(log(ports=((5, 0, 5), (7, 0, 0))))
        self.rejected(log(protocol="3"))
        self.rejected(log(speed="full"))
        self.rejected(log(link_after=7))
        self.rejected(log(connected=3))

    def test_forbidden_order_and_boot(self):
        self.rejected(log(extra="WOLFOS_XHCI_ERROR reason=event_timeout"))
        self.rejected(log(extra="WOLFOS_EXCEPTION_PF"))
        self.rejected(log(boot=False))
        self.rejected(log(swap=True))
        self.rejected(log() + log())
        self.rejected(log().replace(" registers_cleared=1", " registers_cleared=0"))
        self.rejected(log().replace(" frames_returned=1", " frames_returned=0"))

    def test_qemu_command_attaches_both_devices_to_the_controller(self):
        cmd = qemu_command(Path("/tmp/x.iso"), Path("/tmp/s.log"))
        joined = " ".join(cmd)
        self.assertIn("-device qemu-xhci,id=xhci", joined)
        self.assertIn("-device usb-kbd,bus=xhci.0,port=1", joined)
        self.assertIn("-device usb-tablet,bus=xhci.0,port=3", joined)
        self.assertNotIn("intel-iommu", joined)




class DeviceEvidenceTests(unittest.TestCase):
    def rejected(self, devices):
        self.assertIsNotNone(check_evidence(log(devices=devices)))

    def test_both_devices_identified(self):
        self.assertIsNone(check_evidence(log(devices=(device(), TABLET))))

    def test_missing_duplicate_or_misordered_devices(self):
        self.rejected(())
        self.rejected((device(),))
        self.rejected((TABLET, device()))
        self.rejected((device(), TABLET, TABLET))
        self.rejected((device(), TABLET, "WOLFOS_XHCI_DEVICE port=9"))
        self.rejected((device(), device(7, 2, 2)))

    def test_wrong_slot_address_or_descriptor_fields(self):
        self.rejected((device(slot=2), TABLET))
        self.rejected((device(address=0), TABLET))
        self.rejected((device(), device(7, 1, 1, "0x00", "0x00")))
        for field, value in (
            ("speed", "full"), ("max_packet0", "8"), ("usb", "0x0100"), ("class", "0x09"),
            ("vendor", "0x1234"), ("product", "0x0002"), ("release", "0x0001"),
            ("configurations", "2"), ("config", "0"), ("interfaces", "2"), ("total", "33"),
            ("hid", "0"), ("endpoint", "0x01"), ("type", "bulk"), ("ep_max_packet", "64"),
            ("interval", "4"), ("interval", "10"), ("transfers", "3"),
        ):
            self.rejected((device(**{field: value}), TABLET))
        self.rejected((device(), device(7, 2, 2, "0x00", "0x00", interval="7")))

    def test_devices_must_follow_ports_and_precede_ok(self):
        output = log()
        first = output.index("WOLFOS_XHCI_DEVICE")
        moved = output[first:].split("\n", 1)
        early = output.replace(moved[0] + "\n", "", 1).replace(
            "WOLFOS_XHCI_COMMANDS", moved[0] + "\nWOLFOS_XHCI_COMMANDS", 1)
        self.assertIsNotNone(check_evidence(early))


class HidEvidenceTests(unittest.TestCase):
    def rejected(self, output):
        self.assertIsNotNone(check_evidence(output))

    def with_devices(self, keyboard_hid=None, tablet_hid=None, **kwargs):
        return log(devices=(device(hid=keyboard_hid),
                            device(7, 2, 2, "0x00", "0x00", hid=tablet_hid)), **kwargs)

    def test_good_hid_lines(self):
        self.assertIsNone(check_evidence(self.with_devices()))

    def test_the_key_wait_must_be_live_and_single(self):
        self.rejected(log(wait=""))
        self.rejected(log(wait="WOLFOS_XHCI_HID_WAIT port=7 slot=2 dci=3"))
        self.rejected(log(wait="WOLFOS_XHCI_HID_WAIT port=5 slot=1 dci=2"))
        output = log()
        wait = "WOLFOS_XHCI_HID_WAIT port=5 slot=1 dci=3\n"
        late = output.replace(wait, "", 1).replace("WOLFOS_XHCI_OK", wait + "WOLFOS_XHCI_OK")
        self.rejected(late)
        self.rejected(output.replace(wait, wait + wait, 1))

    def test_configuration_must_reach_configured_and_running(self):
        for bad in (configured(slot_state="addressed"), configured(ep_state="stopped"),
                    configured(entries=1), configured(dci=2), configured(interval=7),
                    configured(config=0), configured(requests=2), configured(slot=2)):
            self.rejected(self.with_devices(keyboard_hid=kb_hid(cfg=bad)))
        self.rejected(self.with_devices(keyboard_hid=kb_descriptor() + "\n" + keyboard()))
        self.rejected(self.with_devices(tablet_hid=tablet_hid(cfg=configured(7, 2, interval=6))))
        self.rejected(self.with_devices(tablet_hid=tablet_hid(cfg=configured(7, 2, requests=3))))

    def test_keyboard_report_must_hold_the_pressed_key_then_its_release(self):
        for bad in (keyboard(keys="05", letters="b"), keyboard(keys="04,05", letters="ab"),
                    keyboard(modifiers="0x02"), keyboard(press_length=6),
                    keyboard(release_empty=0), keyboard(release_length=0),
                    keyboard(port=7)):
            self.rejected(self.with_devices(keyboard_hid=kb_hid(bad)))
        self.rejected(self.with_devices(keyboard_hid=kb_hid("")))
        self.rejected(self.with_devices(keyboard_hid=kb_hid(line="") + "\n" + keyboard()))

    def test_tablet_idle_report(self):
        for bad in (idle(report="010000000000"), idle(length=8, report="0000000000000000"),
                    idle(idle_ms=0), idle(port=5)):
            self.rejected(self.with_devices(tablet_hid=tablet_hid(bad)))
        self.rejected(self.with_devices(tablet_hid=tablet_hid("")))

    def test_report_lines_must_follow_their_own_device(self):
        swapped = self.with_devices(keyboard_hid=kb_hid(idle()),
                                    tablet_hid=tablet_hid(keyboard()))
        self.rejected(swapped)
        early = self.with_devices(keyboard_hid=False)
        early = early.replace("WOLFOS_XHCI_COMMANDS",
                              kb_hid() + "\nWOLFOS_XHCI_COMMANDS", 1)
        self.rejected(early)

    def test_report_descriptors_must_match_the_reports(self):
        for bad in (kb_descriptor(keys_offset=8), kb_descriptor(key_slots=5),
                    kb_descriptor(input_bits=56), kb_descriptor(key_usage_max="0x10"),
                    kb_descriptor(led_bits=3), kb_descriptor(input_bytes=7),
                    kb_descriptor(modifiers_offset=8), kb_descriptor(kind="pointer"),
                    kb_descriptor(report_ids=1), kb_descriptor(length=62),
                    kb_descriptor(raw="05010902a101" + KEYBOARD_DESCRIPTOR[12:]),
                    kb_descriptor(port=7)):
            self.rejected(self.with_devices(keyboard_hid=kb_hid(layout=bad)))
        self.rejected(self.with_devices(keyboard_hid=kb_hid(layout="")))
        for bad in (tablet_descriptor(absolute=0), tablet_descriptor(x_bits=8),
                    tablet_descriptor(x_max=255), tablet_descriptor(wheel="absolute"),
                    tablet_descriptor(buttons=2), tablet_descriptor(input_bits=40),
                    tablet_descriptor(idle_x=5), tablet_descriptor(idle_wheel=-1),
                    tablet_descriptor(kind="boot_keyboard"), tablet_descriptor(report_id=1),
                    tablet_descriptor(raw="05010906a101" + TABLET_DESCRIPTOR[12:])):
            self.rejected(self.with_devices(tablet_hid=tablet_hid(layout=bad)))
        # Layout before the configuration, or after the report.
        self.rejected(self.with_devices(
            keyboard_hid=kb_descriptor() + "\n" + configured() + "\n" + keyboard()))
        self.rejected(self.with_devices(
            tablet_hid=configured(7, 2) + "\n" + idle() + "\n" + tablet_descriptor()))

    def test_tablet_layout_decodes_the_report_it_came_with(self):
        # A report that has moved, decoded the same way by the kernel and
        # by the script: buttons 1 and 3, x 0x1234, y 0x7fff, wheel -2.
        report = "0534" "12ff" "7ffe"
        moved = tablet_descriptor(idle_buttons=5, idle_x=0x1234, idle_y=0x7FFF, idle_wheel=-2)
        line = moved.splitlines()[0]
        from xhci_smoke import REPORT_DESCRIPTOR, HID_IDLE, check_report_descriptor
        idle_line = HID_IDLE.search(idle(report=report))
        layout = REPORT_DESCRIPTOR.search(line)
        self.assertIsNone(check_report_descriptor(layout, None, idle_line))
        wrong = REPORT_DESCRIPTOR.search(tablet_descriptor(idle_x=0x1235))
        self.assertIsNotNone(check_report_descriptor(wrong, None, idle_line))

    def test_typed_line_must_read_help_through_a_wrapped_ring(self):
        self.assertIsNone(check_evidence(self.with_devices(keyboard_hid=kb_hid(line=typed(reports=7)))))
        for bad in (typed(text="helxp"), typed(text="hel"), typed(command="unknown"),
                    typed(presses=6), typed(backspaces=0), typed(rollovers=1),
                    typed(unmapped=1), typed(entries=32), typed(reports=6, presses=7),
                    typed(reports=49), typed(trbs=15), typed(wraps=3), typed(reports=4,
                    presses=4, wraps=None), typed(port=7)):
            self.rejected(self.with_devices(keyboard_hid=kb_hid(line=bad)))
        self.rejected(self.with_devices(keyboard_hid=kb_hid(line="")))
        self.rejected(self.with_devices(keyboard_hid=kb_hid(line=typed() + "\n" + typed())))
        # The typed line after the tablet, or its wait line missing, early
        # or doubled.
        self.rejected(self.with_devices(keyboard_hid=kb_hid(line=""),
                                        tablet_hid=tablet_hid() + "\n" + typed()))
        self.rejected(self.with_devices(type_wait=""))
        early = "WOLFOS_XHCI_TYPE_WAIT port=5 slot=1 dci=3 vector=0x44"
        moved = self.with_devices(type_wait="").replace(
            "WOLFOS_XHCI_HID_WAIT", early + "\nWOLFOS_XHCI_HID_WAIT", 1)
        self.rejected(moved)
        output = self.with_devices()
        self.rejected(output.replace(early, early + "\n" + early, 1))
        late = self.with_devices(type_wait="").replace(
            "WOLFOS_XHCI_OK", early + "\nWOLFOS_XHCI_OK", 1)
        self.rejected(late)
        # The wait line must name the vector the reports arrive on.
        self.rejected(output.replace(early, "WOLFOS_XHCI_TYPE_WAIT port=5 slot=1 dci=3", 1))
        self.rejected(output.replace(early, early.replace("0x44", "0x42"), 1))

    def test_typed_reports_each_arrive_by_their_own_msix_message(self):
        self.assertIsNone(check_evidence(self.with_devices(
            keyboard_hid=kb_hid(line=typed(reports=9, msix_line=msix(reports=9))))))
        for bad in (msix(port=7), msix(entry=1), msix(table_size=8), msix(vector="0x42"),
                    msix(reports=13), msix(waits=13), msix(exact=13), msix(interrupts=15),
                    msix(interrupts=13), msix(eoi=13), msix(spurious=1), msix(ip_on_wake=1),
                    msix(pending_after=1), msix(lapic_idle=0), msix(imod=4000),
                    msix(restored=0), ""):
            self.rejected(self.with_devices(keyboard_hid=kb_hid(line=typed(msix_line=bad))))
        # Doubled, or printed after the tablet instead of after the line.
        self.rejected(self.with_devices(
            keyboard_hid=kb_hid(line=typed(msix_line=msix() + "\n" + msix()))))
        self.rejected(self.with_devices(keyboard_hid=kb_hid(line=typed(msix_line="")),
                                        tablet_hid=tablet_hid() + "\n" + msix()))

    def test_qemu_gets_a_monitor_only_when_asked(self):
        plain = " ".join(qemu_command(Path("/tmp/x.iso"), Path("/tmp/s.log")))
        self.assertNotIn("-monitor", plain)
        with_monitor = qemu_command(Path("/tmp/x.iso"), Path("/tmp/s.log"), Path("/tmp/m.sock"))
        self.assertIn("unix:/tmp/m.sock,server,nowait", with_monitor)


if __name__ == "__main__":
    unittest.main()
