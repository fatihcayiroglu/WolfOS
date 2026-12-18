"""Check the boot-time driver admission pass in a WolfOS serial log.

Every discovered PCI function goes through the one admission pipeline. With
the production registries empty, each one must be refused at the registry
stage, nothing may be admitted, and no COMMAND register may change.
"""
from __future__ import annotations

import re

STAGES = ("registry", "package", "abi", "integrity", "signature", "isolation", "resources", "release")
MAX_LOGGED = 20
FUNCTION_LINE = re.compile(
    r"^WOLFOS_DRIVER_ADMISSION bdf=(?P<bdf>[0-9a-f]{2}:[0-9a-f]{2}\.[0-7]) "
    r"id=(?P<id>[0-9a-f]{4}:[0-9a-f]{4}) subsys=[0-9a-f]{4}:[0-9a-f]{4} rev=0x[0-9a-f]{2} "
    r"class=(?P<class>[0-9a-f]{2}\.[0-9a-f]{2}\.[0-9a-f]{2}) decision=(?P<decision>\w+) stage=(?P<stage>\w+)$"
)
SUMMARY_KEYS = ("functions", "admitted", "refused", *STAGES, "trusted_drivers", "trusted_keys", "command_changed", "native_binding")


def _summary(line: str) -> dict[str, int] | None:
    fields = line.split()[1:]
    values: dict[str, int] = {}
    for field in fields:
        key, sep, value = field.partition("=")
        if not sep or not value.isdigit() or key in values:
            return None
        values[key] = int(value)
    return values if tuple(values) == SUMMARY_KEYS else None


def validate_admission_evidence(output: str, required_ids: tuple[str, ...] = ()) -> str | None:
    """Return None when the evidence holds, otherwise the first problem."""
    lines = [line.strip() for line in output.splitlines()]
    if any(line.startswith(("WOLFOS_DRIVER_ADMISSION_FAILED", "WOLFOS_DRIVER_ADMISSION_ERROR")) for line in lines):
        return "admission pass reported a failure"
    summaries = [index for index, line in enumerate(lines) if line.startswith("WOLFOS_DRIVER_ADMISSION_OK ")]
    if len(summaries) != 1:
        return f"expected one admission summary, found {len(summaries)}"
    end = summaries[0]
    values = _summary(lines[end])
    if values is None:
        return "malformed admission summary"
    functions = values["functions"]
    if functions < 1:
        return "no PCI function was admitted or refused"
    if values["admitted"] != 0 or values["refused"] != functions or values["registry"] != functions:
        return "every function must be refused at the registry stage"
    if any(values[stage] != 0 for stage in STAGES[1:]):
        return "a function was refused after the registry stage"
    if values["trusted_drivers"] or values["trusted_keys"]:
        return "production registries must be empty"
    if values["command_changed"] or values["native_binding"]:
        return "admission changed a COMMAND register or enabled native binding"

    try:
        policy = lines.index("WOLFOS_DRIVER_POLICY_OK trusted=0 native_binding=0 dma=0")
    except ValueError:
        return "fail-closed driver policy line missing"
    if not policy < end:
        return "admission pass ran before the driver policy line"
    matches = [FUNCTION_LINE.match(line) for line in lines[policy + 1:end] if line.startswith("WOLFOS_DRIVER_ADMISSION ")]
    if any(match is None for match in matches):
        return "malformed per-function admission line"
    if len(matches) != min(functions, MAX_LOGGED):
        return "per-function lines do not match the summary count"
    bdfs = [match["bdf"] for match in matches]
    if len(set(bdfs)) != len(bdfs):
        return "a function was admitted twice"
    if any(match["decision"] != "refused" or match["stage"] != "registry" for match in matches):
        return "a per-function line was not refused at the registry"
    seen = {match["id"] for match in matches}
    missing = [identity for identity in required_ids if identity not in seen]
    if missing:
        return f"expected functions missing from the pass: {missing}"
    return None
