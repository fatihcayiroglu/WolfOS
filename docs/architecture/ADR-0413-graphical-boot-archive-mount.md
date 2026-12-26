# ADR-0413: WolfFiles traverses the same read-only boot mount

Extend the normal desktop browser to list and traverse the boot archive
introduced by ADR-0412. Each browsing entry is either a real WolfFS
record or typed archive metadata. Archive entries carry no disk ID,
extent, block count or CRC. An extra root row reserves space for the
mount without reducing the previous 32-entry primary listing bound.
The archive's operations call the same BootFiles backend as the desktop
shell and user file ABI. A pre-existing primary system entry keeps
precedence; clipboard provenance is rechecked before paste.

The browser can navigate, list sizes, inspect properties and read small
files from the archive. Copies out use the immutable bytes and a regular
WolfFS write transaction, and all mutations into the mounted namespace
(including editor, rename, delete, cut, new file / folder and paste) are
refused. A viewer refuses files beyond its existing bounded buffer
rather than truncating them. The read-only archive has its own serial
open evidence; WolfFS reads still report the checked CRC.

20 focused WolfFiles tests passed, including three new tests for mixed
browsing/copy, collision and write refusal, and root listing capacity.
The QEMU 10.0.13 normal desktop with no network adapter passed the
keyboard-driven WolfFiles archive read, attempted destructive actions
and copy-out, with exactly one WolfFS transaction and CRC-checked read
of the copy. The stack check remained 31,960 of 32,768 bytes.
The existing full desktop gate now accounts for the additional root row;
it still checks the same original files, edits and delete transaction.
Production DMA, physical hardware, and all existing security gates are
unchanged. No full P0 or main integration is claimed here.
