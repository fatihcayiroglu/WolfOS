# ADR-0376: The USB desktop proofs stop at the keyboard in code of their own

## Context

`usb-desktop-terminal-smoke` and `usb-desktop-pointer-smoke` reuse the xHCI
keyboard proof (`xhci_smoke`). Once the keyboard is configured and its
interrupts are on, they hand it to the desktop (`desktop::run`, which never
returns). The typed-line proof's own tail, which types a line, turns MSI-X
off again and checks how each report arrived, followed that call inside the
same function. So rustc reported it as unreachable code, and all the
machinery only that tail uses (the boot-keyboard decoder, the input event
queue, the line editor, the shell command parser) was compiled into the
desktop flavors without ever running.

The report service had the same shape: the desktop branch returned early,
and the typed-line decoding after it was unreachable.

## Decision

Each flavor gets a function of its own where the two paths split, and code
only the typed line uses is built only for it.

1. `keyboard_by_interrupt` has two bodies. The desktop flavors' body holds
   the MSI-X session and calls `desktop::run`. The typed-line body types
   the line, takes MSI-X down and checks delivery, as before. The report
   service's `deliver` is split the same way.
2. `interrupts_off` builds the delivery evidence only for the typed-line
   proof. The register teardown it shared with the error paths of
   `interrupts_on` is now `restore_interrupts`, which every flavor builds.
   It does the same writes in the same order.
3. The typed-line evidence (`TypedLine`, `HidReports::Keyboard`,
   `HidLayout::BootKeyboard`, `MsixDelivery`), the decoder, the event queue
   and the line editor are not built for the USB desktop flavors.
   `usb_keyboard` and `input_event` are built only for the typed-line xHCI
   proof, and `graphical_line_editor` and `shell_command` no longer list the
   USB desktop flavors.
4. The keyboard service's rollover count is not built for the pointer
   flavor, which never prints it.

The checked gating tool of ADR-0374 handled the items that became dead;
the splits above were made by hand.

## Results

| | Before (main aa220e9) | After |
|---|---|---|
| Errors | 0 | 0 |
| Default build warnings | 0 | 0 |
| All warnings, 158 configurations | 897 | 803 |
| Unreachable code | 8 | 4 |

## Not done

The four fault-injection flavors (`exception-smoke`, `paging-fault-smoke`,
`bsp-ist-guard-overflow-smoke`, `bsp-stack-guard-overflow-smoke`) fault in
the middle of boot, so the rest of boot is unreachable in them. Splitting
boot at those points would leave the rest of the kernel unused in those
flavors; the way out is to fault at the end of boot instead, which changes
when each proof runs and is left for its own decision.
