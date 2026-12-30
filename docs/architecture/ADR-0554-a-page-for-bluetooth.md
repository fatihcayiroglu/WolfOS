# ADR-0554: A page for Bluetooth

Status: accepted.

## Context

Bluetooth keyboards and mice were paired with the `bluetooth` command alone
(ADR-0484). Who has only a mouse at hand could not do that, and WolfSettings did
not say that there is such a thing. WolfMonitor's pages of devices (ADR-0479)
could be used with keys only.

## Decision

- **WolfMonitor's last page is for Bluetooth**: it looks for keyboards and mice,
  lists those that are paired and those that were found, pairs one and forgets one.
  The passkey to type is on it, as in the status bar.
- **WolfSettings has a row** that says how many are in use and leads there.
- **A key is for the device that was seen.** The page remembers the chosen one by
  its address. If the list changed meanwhile, it is that device or none. One that
  was just paired is not forgotten by the Enter that was meant to pair it.
- **Forgetting asks once more**: a second Enter, or a second press.
- **All of it works with the mouse**: a press chooses, a press on the chosen one is
  Enter. The pages of devices do the same, and the other button goes back.
- The page is `model/src/bluetooth_page.rs`, without devices, in both languages.
  The adapter is asked through the calls that the command uses.

## Evidence

- Model tests: keys, the mouse, a list that changes before the key, names that are
  too long or empty, and no line wider than the window in either language.
- Desktop tests: from WolfSettings to the page, pairing that is refused, forgetting,
  and the page of devices with the mouse.
- `make desktop-bluetooth-smoke`: a keyboard that was forgotten is found and paired
  again from the page.

## Limits

- Keyboards and mice only, and no physical adapter was tried (ADR-0484).
- Letting a device go and resetting it (ADR-0479) still need the keys S and R.
