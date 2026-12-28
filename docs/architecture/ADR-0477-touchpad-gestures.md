# ADR-0477: Touchpads and gestures

Status: accepted.

## Context

A precision touchpad is a mouse until its host asks for more. The desktop
used it as that: one finger moved, the pad's button clicked, and nothing
scrolled, tapped or swiped.

## Decision

- **Asked to tell of fingers.** The USB host looks in a HID device's report
  descriptor for a touchpad (Digitizer, Touch Pad) whose places have a tip
  switch, a contact number and X and Y with a physical size. It then writes
  Input Mode 3, and leaves surface and button reports on if they share that
  report. A pad that lacks something, has reports longer than its endpoint's
  packet, or refuses, stays the mouse that it says it is as well.
- **`touchpad` in the model** makes out what up to five fingers mean, in
  hundredths of a millimetre, so that a gesture is as long on every pad:

  | Fingers | Does |
  | --- | --- |
  | one moves | moves the pointer, farther the faster it goes |
  | one, two, three tap | left, right, middle button |
  | a tap, then one moves | drags |
  | the pad is pressed | the button by the number of fingers; another finger drags |
  | two move | scroll, the page with the fingers |
  | two apart or together | the magnifier (Left GUI with + and -) |
  | three left, right | the window before, after (Alt-Tab) |
  | three up, down | the launcher; smaller or away (Left GUI-Down) |

- **Gestures are the keys that do the same**, so there is one way to do each
  thing and nothing new to keep right in the desktop.
- **Palms.** What the pad itself is not sure of is no finger. A touch that
  begins within 300 ms of a typed key does nothing until it is lifted; Ctrl,
  Shift, Alt and GUI do not count, as they are held to point.
- **Nothing stays held** when the pad is pulled out or the controller reset.
- **Two faults found on the way.** A press joined the movement after it in the
  USB queue, so it happened where the pointer went to; it now keeps its place,
  for mice and tablets too. Alt-Shift-Tab left Shift held in the window that
  was left, whose next letters were capitals.

## Evidence

Host tests of the descriptor (five fingers, inches, no size, every byte
changed), of each gesture, and of random frames that leave nothing held.
`make desktop-touchpad-smoke` with the normal ISO behind VT-d: a full-speed
pad in software, two fingers a report, does all of the table but the pointer's
speed, the middle and the right button; it is pulled out while it is pressed; and a pad that
refuses stays a mouse.

## Limits

QEMU has no touchpad and none of its own was tried: the device is ours. Most
laptops' pads are on I²C (HID over I²C), for which WolfOS has no controller
driver yet; pads on PS/2 stay mice. Sideways scrolling, and choosing other
gestures, are not there.
