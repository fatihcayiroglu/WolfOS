# ADR-0485: Touch screens

Status: accepted.

## Context

The desktop followed fingers on a touchpad (ADR-0477). A USB touch screen,
which tells of them in the same reports, was not used at all, or as the mouse
it can also act as.

## Decision

- **The same descriptor reader** takes a touch screen (Digitizer, Touch
  Screen) as well as a pad, and writes Input Mode 2 where the device has one.
  A screen that does not say how large it is, which a pad must, is taken for
  25 cm each way: its places are exact all the same, only how far a gesture
  has to go is a guess.
- **`touchscreen` in the model.** One finger is the pointer, at the place where
  it is:

  | One finger | Does |
  | --- | --- |
  | touches and is lifted | moves the pointer there and clicks left |
  | is held for half a second | clicks right there |
  | moves more than 2 mm | drags from where it began, whatever others do |

  Two and more are a touchpad's gestures, for what is under the first finger:
  scrolling, magnifying, the window before and after, the launcher.
- **A finger clicks when it is lifted, not when it lands,** as it may still
  become a gesture, and nothing is clicked on the way into one.
- **Nothing stays held** when the screen is pulled out.

## Evidence

Host tests of each row, of fingers that join and leave in any order, and of
random touches that leave nothing held; of the descriptor with and without a
size. `make desktop-touchpad-smoke` with the normal ISO behind VT-d and a touch
screen in software: it taps the taskbar, is held there without clicking left,
drags WolfFiles by its title, once until it is pulled out, and scrolls it.

## Limits

QEMU's own touch screen is not on USB, and no physical one was tried. The
places are those of the first screen. A finger does not scroll by itself:
that takes two. Nothing on the desktop uses the right button yet but
programs. Touch screens on I²C, which most laptops and tablets have, need a
controller driver first; there is no keyboard on the screen yet.
