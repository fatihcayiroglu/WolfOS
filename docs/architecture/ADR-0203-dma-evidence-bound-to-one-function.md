# ADR-0203: DMA isolation evidence is bound to the function it was measured for

Status: proposed (draft PR, awaiting human review)

## Context
The kernel has two admission paths that both end in `AuthorizationEvidence`:

- `authorize_selected_driver` / `admit_selected_driver` take a
  `DmaProofBundle`, which is collected for one PCI location and re-checked
  against the ledger, the domain lease and its generation.
- `driver_admission::admit` takes a `DmaIsolationEvidence` in the request.

`DmaIsolationEvidence` recorded six properties but not which function they
were measured for. `admit` checked only `permits_dma()`, so evidence read
for one function could be presented with a request for another function.
The existing test `two_functions_cannot_both_own_one_domain` did exactly
that and was only stopped later, at the resource stage. No production
caller exists (registries and keys are empty, `native_binding_available()`
is false), so this was latent, not exploitable today.

## Decision
- `DmaIsolationEvidence` carries the `PciLocation` it was measured for.
  `denies_all()` names none. `vtd_isolation::evidence` names the function
  in its `VtdFunctionView`; `from_validated_runtime` names the bundle's
  location.
- `permits_dma()` additionally requires a named function, so anonymous
  evidence never permits DMA.
- `permits_dma_for(location)` is the single binding rule. `admit` uses it
  for the candidate; `authorize_selected` uses it for the binding as
  defence in depth after its existing bundle checks.
- `vtd_isolation_probe::observe` takes a `PciLocation` instead of a
  bus/device/function tuple; the VT-d proofs pass the function they test.

This makes both paths apply the same rule. Which of the two admission paths
becomes the only one is left to human review; this change does not pick.

## Evidence
- `two_functions_cannot_both_own_one_domain` now presents the twin's own
  evidence, so it still proves the resource conflict it was written for.
- New: `evidence_measured_for_another_function_is_refused_before_anything_changes`
  (refused at Isolation, nothing claimed, release floor untouched) and
  `live_evidence_is_valid_only_for_the_function_it_was_read_for`.
- Mutations caught: `admit` back to `permits_dma()`; `permits_dma()`
  ignoring the subject.
- `make test` rc 0 (2859 Rust, 1145 Python, 0 failed, 0 ignored). Kernel
  builds for default and the nvme-iommu, vtd-ir, qemu-iommu, qemu-amdvi and
  nvme-driver smokes. Host tests only; emulator evidence comes from CI. No
  hardware claim. Production DMA stays denied.
