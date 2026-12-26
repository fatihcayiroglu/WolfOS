# ADR-0411: Isolated signed update and durable slot lifecycle on NVMe

Keep the production trusted-image keyring empty and DMA admission
unchanged. Add a separate QEMU-only image with a fixed public test key
and precomputed signed A/B manifests. The kernel refuses the untrusted
production-key path and an invalid test signature without reading the
update source or writing the disk. Only the explicitly test-scoped
installer stages the signed image; it flushes real NVMe media between
record invalidation, image transfer and record publication.

The host test checks the entire raw disk after each of five separate
boots: stage, corrupted-image fallback, attempt, simulated confirmation,
and stable confirmed selection. It checks the exact write and flush
counts, verifies the unchanged baseline as appropriate, and validates
anti-rollback record state. All five passed on local QEMU 10.0.13; the
previous read-only recovery test also passed, including reconstruction
of a 70,003-byte recovery archive without writes. Add this proof to
the future P0 workflow without removing the read-only gate.

This is not production deployment or execution of a new kernel image:
confirmation is simulated, real boot-health evidence and reviewed key
provisioning are not present, and production-safe DMA, physical
hardware and operational recovery remain separate validation gates.
