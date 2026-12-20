# WolfOS engineering and compiler-quality policy

Follow docs/MASTER_ROADMAP_P0_P7.md and existing acceptance gates. Work on
coordinated subsystem branches based on current main; do not overwrite
another active workstream or reuse an occupied ADR identifier.

## Batch development

Implement related functional capabilities in a focused batch, with tests
written alongside the capabilities. Run the complete existing host and
QEMU P0 gates once the batch is ready, rather than after every small edit.
Keep independent commits useful for review and fault isolation. Prefer
working OS functionality to a line-count quota. Never merge a failed,
missing or stale gate, bypass a safety invariant, or disable an existing
test. Verify the resulting main CI before the next merge.

## Compiler warnings

- The target is zero unexplained warnings across supported build
  configurations, not merely a green workflow or quiet logs.
- At the batch review, compare compiler diagnostics to the same toolchain,
  target and feature configuration on main. Group repeated diagnostics
  by lint, file and symbol; repeated messages from isolated QEMU flavors
  are not independent defects. A missing comparison is unverified.
- Do not introduce new warnings or regress a clean configuration. Fix
  actual implementation bugs, ignored results, unsafe misuse and
  unintended unreachable execution before merging.
- For unused imports or code, inspect all features, targets and tests
  before removal. Prefer correct narrow cfg boundaries or real runtime
  integration. A function unused in one smoke flavor may be required
  in another. Do not delete functionality merely to reduce counts.
- Do not globally suppress warnings (e.g. crate-wide allow(dead_code),
  allow(warnings), or compiler flags that hide them). A genuinely
  intentional narrow exception needs a local rationale and evidence.
- Record inherited unresolved warnings by category and configuration,
  reduce them with subsequent work, and preserve clean configurations.
  Once the baseline is measured and cleaned, enforce warnings-as-errors
  for each verified clean configuration; do not turn existing warning
  debt into an unreviewed blanket exception.

Reuse the batch's normal compiler logs for this review, without repeating
the full emulator suite just to count warnings. Report new versus inherited
warnings, verified gates and remaining limitations honestly.
