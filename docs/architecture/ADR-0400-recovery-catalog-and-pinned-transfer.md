# ADR-0400: Metadata catalog, generation comparison and pinned recovery

## Decision

In WolfRecovery, use `catalog` or `previous catalog` to stream the selected
generation's file metadata in one mount without reading payloads or writing
to the disk. The catalog includes exact root-relative paths in ASCII hex,
sizes and committed CRC32 values. It does not list empty directories.
A begin/frame/end sequence contains one view and generation, an entry count,
total bytes and a CRC32 of the metadata sequence. An aborted or incomplete
catalog is untrusted.

Canonical CRC input is the one-byte view (0=current, 1=previous), little
endian u64 generation, and for each entry in directory order: little endian
u16 path length, the exact ASCII path bytes, little endian u64 file size,
little endian u32 file CRC. IEEE CRC32 of these bytes is the reported catalog
CRC. The bounded 128-entry format matches WolfFS's maximum entry capacity.
No claim of cryptographic authenticity, a persistent snapshot, or readable
contents follows from metadata.

## Host workflow

Save each catalog response in its own serial capture:

    python3 scripts/wolf_recovery_catalog.py list current.log
    python3 scripts/wolf_recovery_catalog.py compare previous.log current.log
    python3 scripts/wolf_recovery_catalog.py plan previous.log "archive.bin"
    python3 scripts/wolf_recovery_catalog.py plan previous.log "archive.bin" --part 1
    python3 scripts/wolf_recovery_catalog.py verify previous.log "archive.bin" part0.log part1.log
    python3 scripts/wolf_recovery_catalog.py recover previous.log "archive.bin" part0.log part1.log --output restored.bin

Plan returns one bounded command at a time rather than allocating a list
proportional to file size. Compare reports added, removed, changed and
unchanged paths by committed size/CRC; unchanged does not prove data
integrity. Caller must supply catalogs from the intended volume: no stable
volume identity is present in this protocol.

Nonempty files use the existing path-bearing part frames, including files
smaller than 64 KiB. Capture replay must match the selected catalog view,
generation, path, size and CRC before publication. Existing resume rules
apply to interrupted parts. The user explicitly selects the host output;
no catalog path is interpreted as a host directory or filename. A complete
file is staged and exclusively published without replacing an existing file.

Empty files use one complete ordinary export, validated against the
catalog generation and empty contents. Ordinary exports have no path
field; the receiver explicitly says it proved empty bytes, not path
identity. A caller must execute the exact empty-file command.

## Verification

Host tests cover both 512/4096-byte devices, metadata-only catalog reads,
empty files and generation selection, strict parser refusal of truncation,
duplicate entries, overflow, altered metadata, path collisions, mismatched
file identity, and exclusive publication. The P0 NVMe console fixture
requires both catalog frames, exact CRCs, 41 commands and expected 709
data reads with zero writes. Actual QEMU and Rust results must come from
P0; Python evidence checks alone do not prove guest execution.

## Build boundary

The kernel's Recovery console and data adapter are included in the
NVMe boot-volume runtime that actually invokes them
(`nvme-boot-volume-smoke`); standalone host-test binaries still include
the same complete implementations. No catalog command is removed and
no lint suppression is added. Normal builds do not yet invoke that
Recovery runtime, so it is not claimed to be a default-boot feature.
The compiler-warning audit includes the active recovery configuration
in addition to the existing DMA/PCIe configurations.

The path-bearing empty part and pre-read pinned command protocol in
[ADR-0401](ADR-0401-recovery-pinned-commands.md) supersede the earlier
empty-export exception and host-only pin check.
