# ADR-0204: One canonical driver authorization path

Status: proposed (draft PR, awaiting human review)

## Context
Two code paths could assemble `AuthorizationEvidence` for a native driver:

- `authorize_selected_driver` and its sealed `admit_selected_driver`
  (`driver_security.rs`), which take typed tokens: `DeviceBinding`,
  `VerifiedDriverPackage`, `ReleaseAuthorization` with a freshness re-read,
  live ledger leases and a `DmaProofBundle` bound to ledger identity and
  domain lease generation. It returns the sealed `DriverAdmission`.
- `driver_admission::admit`, the staged pipeline the boot pass uses. It
  verified the package itself, claimed resources transactionally, advanced
  the release floor last and reported the stage that refused. It accepted
  a `DmaIsolationEvidence` value from the caller and built the
  authorization evidence itself.

The human reviewer chose to keep `authorize_selected_driver` /
`admit_selected_driver` as the only authorization (2026-12-15), and to keep
every useful feature of the staged pipeline.

## Decision
- `driver_admission::admit` stays as the staged front end, and its only
  authorization is now a call to `admit_selected_driver`. It no longer
  builds `AuthorizationEvidence` or calls `authorize_native_driver`. The
  only non-test place that builds the evidence is `authorize_selected`.
- `Admission` carries the sealed `DriverAdmission` from the gate; its
  initialization journal is opened from that admission's evidence.
- Caller-supplied `DmaIsolationEvidence` is removed from the request. DMA
  proof now comes from a `DmaProofSource`: `measures(location)` is asked
  before anything is claimed, and `collect(ledger, domain_lease)` only once
  the function holds its domain, because a bundle captures that live lease.
  Production uses `NoDmaProof`, which measures nothing.
- Registry selection uses `select_driver` (unique and eligible), the same
  rule as the gate, instead of a bare tuple match.
- The verified package is bound to the discovered function with
  `DeviceBinding::bind` before any claim.
- One helper, `bound_dma_evidence`, decides whether a bundle speaks for a
  location on a ledger now (location, ledger instance, a domain lease the
  function holds at the captured generation, complete gate tokens). The
  gate uses it, and the front end uses it before the release step so an
  unbound proof never moves the floor. It now also requires the domain
  lease to be owned by the location; in the gate this was already implied.
- Kept from the staged pipeline: package verification with keys and loader
  ABI, stage-specific `Refusal`, `AdmissionTally`, all-or-nothing claims
  released in reverse on every later refusal, the release floor advanced
  last through `authorize_release_token`, `UnprovisionedReleaseStore` and
  `admit_discovered` for the boot pass. A refusal from the gate itself
  comes after the release step, so it is reported at the Release stage
  (the error still says why) and the claims are released; the floor stays,
  as before.
- Claims are released newest first, except that the DMA domain goes first.
  The ledger keeps quiesced group peers held while their owner holds a
  domain, so a plain reverse release leaked a peer listed after the domain.
  This also fixes `Admission::withdraw`, which had the same order before.
- A candidate outside the PCI address space (device 32 or more, function 8
  or more) fails `DeviceBinding::bind` and is refused at the Resources
  stage with `InvalidResource`, before anything is claimed.

## What changed in order
Isolation used to be judged before resources were claimed. A bundle needs
the claimed domain, so the full DMA check now runs after the claims and is
rolled back on refusal. The cheap check, whether any proof exists for the
function, still runs before anything is claimed. A request that is both
unmeasured and malformed is still refused at Isolation; a measured request
whose resources conflict is refused at Resources before any proof is
collected.

## Evidence
- All 11 earlier pipeline tests are kept and pass against the new path.
  The four that passed `DmaIsolationEvidence` now pass a proof source; the
  missing-property test now leaves out each of the five bundle gate tokens.
- Six new tests: a proof for a
  neighbour's domain, from another ledger, and a stale one from an earlier
  hold; a ledger with the same claim history lending its proof; an
  ineligible or ambiguous registry; the sealed record the gate issues; a
  quiesced peer listed after the domain is given back on refusal and on
  withdraw; a function outside the PCI address space.
- Mutations caught: dropping the pre-release DMA binding check; refusing
  without releasing claims; tuple match instead of `select_driver`;
  dropping the `measures` pre-check; dropping the ledger-instance check and
  the generation check in `bound_dma_evidence`; plain reverse release.
- An independent review pass found the quiesced-peer leak, the stage of
  post-release refusals, the stage of an out-of-range location and a test
  comment that promised a case it never ran; all four are fixed here. It
  also noted that an ambiguous registry and a missing driver are tallied
  alike; `DriverError` has no separate value for ambiguity, so this is
  left as it was.
- Production behaviour is unchanged: empty registries refuse every function
  at the registry stage; trusted keys stay empty;
  `native_binding_available()` stays false; production DMA stays denied.
- Host tests only. Emulator evidence comes from CI. No hardware claim.
