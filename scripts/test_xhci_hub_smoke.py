#!/usr/bin/env python3
import unittest

from xhci_hub_smoke import check_hub

# The kernel's lines from a passing run under QEMU 8.2.2.
PASSING = "\r\n".join([
    "WOLFOS_XHCI_HUB_PORT hub_slot=1 port=1 status_before=0x0101 status_after=0x0103 speed=full route=0x1",
    "WOLFOS_XHCI_DEVICE port=5 slot=1 address=1 slot_state=addressed ep0=running speed=full max_packet0=8 usb=0x0110 class=0x09 vendor=0x0409 product=0x55aa release=0x0101 configurations=1 config=1 interfaces=1 total=25 if_class=0x09 if_subclass=0x00 if_protocol=0x00 hid=0 endpoint=0x81 type=interrupt ep_max_packet=2 interval=255 transfers=4 disabled=1",
    "WOLFOS_XHCI_HUB slot=1 root_port=5 ports=8 power_on_ms=2 dci=3 changed=0x0002 connected=1 configured=1",
    "WOLFOS_XHCI_DEVICE port=7 slot=2 address=2 slot_state=addressed ep0=running speed=high max_packet0=64 usb=0x0200 class=0x00 vendor=0x0627 product=0x0001 release=0x0000 configurations=1 config=1 interfaces=1 total=34 if_class=0x03 if_subclass=0x00 if_protocol=0x00 hid=1 endpoint=0x81 type=interrupt ep_max_packet=8 interval=4 transfers=4 disabled=1",
    "WOLFOS_XHCI_HID_IDLE port=7 idle_ms=4 length=6 report=000000000000",
    "WOLFOS_XHCI_DEVICE port=5 slot=3 address=3 slot_state=addressed ep0=running speed=full max_packet0=8 usb=0x0200 class=0x00 vendor=0x0627 product=0x0001 release=0x0000 configurations=1 config=1 interfaces=1 total=34 if_class=0x03 if_subclass=0x01 if_protocol=0x01 hid=1 endpoint=0x81 type=interrupt ep_max_packet=8 interval=10 transfers=4 disabled=1",
    "WOLFOS_XHCI_KEYBOARD port=5 protocol=boot idle=0 press_modifiers=0x00 press_keys=04 press_letters=a press_length=8 release_empty=1 release_length=8",
    "WOLFOS_XHCI_TYPED port=5 reports=13 rollovers=0 presses=7 backspaces=1 unmapped=0 ring_entries=8 ring_trbs=15 ring_wraps=2 text=help command=help",
    "WOLFOS_XHCI_ROUTED slot=3 root_port=5 route=0x1 speed=full",
    "WOLFOS_XHCI_OK ports_connected=2 events=25 stopped=1 registers_cleared=1 bus_master_left=0 frames_returned=1 unmapped=1",
]) + "\r\n"


class XhciHubTest(unittest.TestCase):
    def test_a_passing_run_is_accepted(self):
        self.assertIsNone(check_hub(PASSING))

    def test_the_hub_must_report_and_enable_the_keyboards_port(self):
        self.assertIn("status-change", check_hub(PASSING.replace("changed=0x0002", "changed=0x0000")))
        self.assertIn("not connected, enabled", check_hub(PASSING.replace("status_after=0x0103", "status_after=0x0101")))
        self.assertIn("first port", check_hub(PASSING.replace("hub_slot=1 port=1", "hub_slot=1 port=2")))
        self.assertIn("with 4 ports", check_hub(PASSING.replace("ports=8 power_on_ms", "ports=4 power_on_ms")))

    def test_the_keyboard_must_be_reached_by_its_route(self):
        self.assertIn("route string", check_hub(PASSING.replace("route=0x1 speed=full", "route=0x0 speed=full")))
        self.assertIn("forbidden", check_hub(PASSING + "WOLFOS_XHCI_ERROR reason=transaction_translator_unsupported\r\n"))

    def test_the_keyboard_proof_must_pass_behind_the_hub(self):
        self.assertIn("typed", check_hub(PASSING.replace("text=help command=help", "text=hel command=unknown")))
        self.assertIn("ROUTED", check_hub(PASSING.replace("WOLFOS_XHCI_ROUTED", "WOLFOS_XHCI_ROUTE")))


if __name__ == "__main__":
    unittest.main()
