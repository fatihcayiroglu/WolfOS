# ADR-0420: WolfAudio desktop ABI, controls and volatile consent

## Decision

Reserve desktop syscalls 63–67 for status, open, write, read and close.
Version 1 is signed LE stereo PCM16, 48 kHz, at most 1024 bytes per
operation. The BSP services requests from the suspended caller using
its audited user-memory adapter. No user address enters the backend or
DMA descriptors. Status reports actual admitted device availability,
not PCI or codec discovery. Normal desktop installs NoDevice: the
separately isolated HDA proof is not a production DMA backend.

Use the bounded model service as the ownership/permission boundary.
Each direction has at most one open stream for now; handles are
monotonic, PID generation scoped, and invalidated when the device
generation changes. Failed input copy does not consume data, and
failed output copy cannot submit data. Backend contracts require
bounded nonblocking transactions, atomic writes, capture peek/consume,
teardown and purge at close, and generation advance on replacement.
The host device fixture is synthetic, not presented on production boot.

Every newly admitted desktop PID is enrolled before it can be served.
Only immutable built-in ELF launches bind to the exact, separately
selected approved bytes, not executable names or mutable package
metadata. A trusted WolfTerminal keyboard command (mic allow/deny PID)
may grant or revoke the enrolled live process. There is no app grant
syscall. Query exposes only the caller's consent. Capture checks it on
open and every read, revocation closes/purges the stream, and exit or
fault retires all grants and handles. Reusing a PID generation is
rejected. A copied built-in on WolfFS remains unverified for this policy.

WolfSettings persists master output volume (0–100, five-point steps)
and mute alongside existing layout/speed, preserving legacy files.
The mixer scales an owned copy using signed arithmetic including
-32768, with mute producing zero; the user's buffer is unchanged.
The enlarged WolfSettings terminal is opened in place off the boot
stack, retaining the existing 32 KiB per-function stack gate.
The display explicitly says no admitted device. Only volume and mute
are saved; never microphone consent.

## Acceptance and limitations

- Model tests exercise both no-device and synthetic backend paths:
  ownership, bad buffers, exact identity, consent/revoke/exit, bounded
  copy, playback scaling/mute, capture peek/consume and replacement.
- Host desktop tests exercise the actual settings UI and WolfFS loading,
  writing and restarting with the persisted bytes; C SDK tests verify
  ABI arguments and errno.
- A normal-boot QEMU smoke exercises CPL3 with no network or audio
  devices, changes the live WolfSettings via keyboard, verifies ABI
  status and the default-deny path, explicitly grants and revokes one
  verified process, and checks refusal of a copied ELF and retired PID.
  It is included in the existing desktop-session gate.
- Still pending: admitting a persistent HDA runtime backend (safe DMA,
  interrupt/lifecycle and concurrency), multiple simultaneous streams,
  resampling and mixing, USB Audio class isochronous transfer support,
  trusted non-built-in app publisher consent and physical devices.
  The new ABI does not claim real hardware sound or capture. No
  production DMA enable path, Vulkan/OpenGL/DirectX dependencies, or
  security bypass was introduced.
