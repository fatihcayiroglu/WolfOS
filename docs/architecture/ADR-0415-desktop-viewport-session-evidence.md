# ADR-0415: Require the viewport evidence in the full desktop session

The full desktop session's strict ordered trace must include the viewport
introduced by ADR-0407. It previously rejected a successful session at
final validation because the new event was absent from the expected
sequence. Require exactly one well-formed viewport immediately after
READY, matching the declared logical size/origin, centered unscaled
physical rectangle, framebuffer bounds and aligned sufficient pitch.
Scaled modes remain covered by the separate pixel-grid test; no existing
desktop event, screenshot, application, IRQ balance, SMP or shutdown
assertion is removed. Negative tests refuse missing, duplicated, late,
malformed or inconsistent viewport evidence.

The local QEMU 10.0.13 no-network full session hit the original 90 s
total deadline before completing on repeated attempts. A local
diagnostic with a 180 s deadline (without modifying the checked-in
timeout or input injection) completed all 21 applications, screenshots,
WolfFS actions, balanced IRQs (1020 keyboard and 213 mouse), and guest
shutdown. All 47 desktop evidence tests and the captured complete trace
passed the revised validator. The original P0 90 s gate remains
unchanged; this diagnostic is not an exact-head full P0 result.
