# ADR-0196 follow-up: Full absence readback for removed PCI functions

Status: proposed; #544 exact-head P0 run 49566423339 passed; combined #547 integration CI pending.

ADR-0196 describes a full all-ones ID read before and after the upstream
slot presence observation. Its implementation used the general PCI
enumeration predicate, which checks only the low 16-bit vendor ID.

For removal evidence only, require the entire ID dword to equal
0xffffffff at both observations. An ID with vendor 0xffff and a
different device field is ambiguous and returns Unprovable. A present
vendor returns FunctionAnswers. Keep the general enumeration predicate
unchanged; no new PCI register writes, resource releases or production
driver enablement are introduced.

The regression test independently checks the initial mixed dword and
a mixed dword appearing after the empty-slot observation, with a
positive all-ones control in the existing tests. No claim of physical
removal safety is made beyond these observations: topology changes,
hot-plug races and hardware presence-signal reliability remain open.

Local Rust execution was unavailable for this change. The standalone
#544 CI passed, but the combined head requires its own full host and
QEMU gates before acceptance.
