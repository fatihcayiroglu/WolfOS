#!/usr/bin/env python3
"""Compare real kernel warnings at two exact commits, without booting QEMU.

The ordinary check measures visible warnings. A second check forces the
dead_code lint (including existing allow attributes) solely for measurement.
No source or production compiler lint settings are changed.
"""
from __future__ import annotations

import argparse
from collections import Counter
from contextlib import contextmanager
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib

TARGET = "x86_64-unknown-none"
DEFAULT_CONFIGS = ("default", "qemu-iommu-smoke", "qemu-amdvi-smoke",
                   "pcie-hotplug-smoke", "nvme-iommu-smoke", "vtd-ir-smoke",
                   "nvme-boot-volume-smoke",
                   # Measure the feature-specific graphics code as well as
                   # default; moving it behind its actual consumers must
                   # not conceal regressions in the enabled builds.
                   "qemu-virtio-gpu-display-info-smoke",
                   "qemu-virtio-gpu-edid-live-smoke",
                   "qemu-virtio-gpu-opaque-occlusion-smoke",
                   "qemu-virtio-gpu-native-rollback-smoke",
                   "qemu-qxl-rom-smoke", "qemu-stdvga-software-queue-smoke",
                   "qemu-surface-reap-pmm-smoke", "user-surface-writer-display-smoke",
                   "user-surface-fault-recovery-smoke",
                   "serial-shell", "ps2-graphics-demo", "xhci-smoke",
                   "apic-timer-smoke", "tlb-shootdown-hardware-smoke",
                   "hpet-ap-timer-smoke", "virtio-net-smoke",
                   "pmm-high-memory-smoke", "framebuffer-console-smoke",
                   "apic-preempt-smoke", "timer-smoke",
                   # Desktops with one device of their own, and none protected.
                   "ahci-desktop-smoke", "wolfaudio-desktop-smoke",
                   "bluetooth-iommu-smoke")
OVERRIDES = ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC_WRAPPER",
             "RUSTC_WORKSPACE_WRAPPER", "CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS")


class AuditError(RuntimeError):
    pass


def run(command, cwd, env=None):
    return subprocess.run(command, cwd=cwd, env=env, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)


def checked(command, cwd):
    result = run(command, cwd)
    if result.returncode:
        raise AuditError(f"{command[0]} failed: {result.stderr.strip()}")
    return result.stdout.strip()


def revision(repo, ref):
    return checked(["git", "rev-parse", "--verify", "--end-of-options",
                    ref + "^{commit}"], repo)


@contextmanager
def checkout(repo, sha, path):
    checked(["git", "worktree", "add", "--detach", str(path), sha], repo)
    try:
        if revision(path, "HEAD") != sha:
            raise AuditError("worktree commit mismatch")
        yield path
    finally:
        checked(["git", "worktree", "remove", "--force", str(path)], repo)


def build_context(root):
    config = tomllib.loads((root / ".cargo/config.toml").read_text())
    flags = config["target"][TARGET]["rustflags"]
    if not isinstance(flags, list) or not all(isinstance(f, str) for f in flags):
        raise AuditError("unsupported target rustflags configuration")
    # Do not allow the comparison to be quietly bypassed by custom flags.
    if any(f.startswith(("-A", "--allow", "--cap-lints", "--force-warn"))
           or f == "allow" for f in flags):
        raise AuditError("target rustflags already modify warning visibility")
    return {"rustc": checked(["rustc", "-vV"], root),
            "cargo": checked(["cargo", "--version"], root), "rustflags": flags,
            "target": TARGET, "profile": "release", "bin": "wolfos-kernel"}


def same_context(old, new, roots):
    """Whether the two contexts can be compared: they are the same, or one has
    a `--cfg` more whose name is nowhere in what this repository compiles, so
    that it chooses code in a dependency alone and no diagnostic of ours."""
    if {**old, "rustflags": None} != {**new, "rustflags": None}:
        return False
    plain, names = [], set()
    for context in (old, new):
        flags, rest = list(context["rustflags"]), []
        while flags:
            flag = flags.pop(0)
            if flag == "--cfg" and flags:
                names.add((flags.pop(0), context is new))
            else:
                rest.append(flag)
        plain.append(rest)
    if plain[0] != plain[1]:
        return False
    differing = {text.split("=")[0].strip() for text, side in names if (text, not side) not in names}
    if not all(re.fullmatch(r"\w+", name) for name in differing):
        return False
    sources = [path for root in roots for path in [*root.rglob("*.rs"), *root.rglob("Cargo.toml")]]
    return not any(re.search(rf"\b{name}\b", path.read_text(errors="replace"))
                   for name in differing for path in sources)


def configuration_args(root, config):
    if config == "default":
        return []
    manifest = tomllib.loads((root / "Cargo.toml").read_text())
    if config not in manifest.get("features", {}):
        raise AuditError(f"unknown kernel feature: {config}")
    return ["--features", config]


def read_diagnostics(stdout, root):
    """Return a multiset keyed by lint, primary source path and message.
    Line movements deliberately do not change the warning fingerprint.
    """
    warnings = Counter()
    finished = artifact = False
    errors = []
    for line in stdout.splitlines():
        if not line.strip():
            continue
        try:
            event = json.loads(line)
        except json.JSONDecodeError as exc:
            raise AuditError("non-JSON Cargo diagnostic stream") from exc
        reason = event.get("reason")
        target = event.get("target", {}).get("name")
        if reason == "build-finished":
            finished = event.get("success") is True
        elif reason == "compiler-artifact" and target == "wolfos-kernel":
            artifact = True
        elif reason == "compiler-message":
            message = event.get("message", {})
            if message.get("level") == "error":
                errors.append(message.get("rendered") or message.get("message", "error"))
            if target != "wolfos-kernel" or message.get("level") != "warning":
                continue
            code = (message.get("code") or {}).get("code") or "uncoded"
            spans = [s for s in message.get("spans", []) if s.get("is_primary")]
            paths = []
            for span in spans:
                path = Path(span["file_name"])
                if path.is_absolute():
                    try:
                        path = path.relative_to(root)
                    except ValueError:
                        pass
                paths.append(path.as_posix())
            file_key = "|".join(sorted(set(paths))) or "<no-primary-span>"
            warnings[(code, file_key, message.get("message", ""))] += 1
    if errors or not finished or not artifact:
        raise AuditError("kernel check incomplete or failed:\n" + "\n".join(errors))
    return warnings


def check(root, target_dir, context, config, forced):
    env = os.environ.copy()
    flags = list(context["rustflags"])
    if forced:
        flags.extend(["--force-warn", "dead_code"])
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    env["CARGO_TARGET_DIR"] = str(target_dir)
    command = ["cargo", "check", "--locked", "--release", "--target", TARGET,
               "--bin", "wolfos-kernel", "--message-format=json"] + configuration_args(root, config)
    result = run(command, root, env)
    try:
        diagnostics = read_diagnostics(result.stdout, root)
    except AuditError as exc:
        raise AuditError(f"{config} forced={forced}: {exc}\n{result.stderr}") from exc
    if result.returncode:
        raise AuditError(f"{config} forced={forced}: Cargo failed: {result.stderr}")
    return diagnostics


def rows(counter):
    return [{"lint": key[0], "file": key[1], "message": key[2], "count": n}
            for key, n in sorted(counter.items())]


def compare(base_visible, head_visible, base_forced, head_forced):
    # The force-warn run may emit messages with different attribution;
    # using a multiset preserves repeated diagnostics for a single symbol.
    new_visible = head_visible - base_visible
    new_total = head_forced - base_forced
    hidden_base = base_forced - base_visible
    hidden_head = head_forced - head_visible
    exposed_inherited = new_visible & hidden_base
    introduced_visible = new_visible - exposed_inherited
    return {
        "base_visible": base_visible.total(), "head_visible": head_visible.total(),
        "base_forced": base_forced.total(), "head_forced": head_forced.total(),
        "base_hidden": hidden_base.total(), "head_hidden": hidden_head.total(),
        "new_visible": rows(new_visible), "exposed_inherited": rows(exposed_inherited),
        "introduced_visible": rows(introduced_visible), "new_forced": rows(new_total),
        "removed_visible": rows(base_visible - head_visible),
        "removed_forced": rows(base_forced - head_forced),
        "base_diagnostics": rows(base_visible), "head_diagnostics": rows(head_visible),
        "base_forced_diagnostics": rows(base_forced), "head_forced_diagnostics": rows(head_forced),
        "regressed": bool(new_visible or new_total),
    }


def audit(repo, base, head, configurations, report):
    for name in OVERRIDES:
        if os.environ.get(name):
            raise AuditError(f"unset {name} for a comparable warning baseline")
    with tempfile.TemporaryDirectory(prefix="wolfos-warning-audit-") as tmp:
        temp = Path(tmp)
        with checkout(repo, base, temp / "base") as old, checkout(repo, head, temp / "head") as new:
            context, head_context = build_context(old), build_context(new)
            if not same_context(context, head_context, (old, new)):
                raise AuditError("base/head compiler, target or flags differ")
            report["context"], report["head_rustflags"] = context, head_context["rustflags"]
            for config in configurations:
                results = []
                for root, source, flags in ((old, "base", context), (new, "head", head_context)):
                    for forced in (False, True):
                        target_dir = temp / ("target-" + source + ("-forced" if forced else "-visible"))
                        results.append(check(root, target_dir, flags, config, forced))
                bv, bf, hv, hf = results
                item = compare(bv, hv, bf, hf)
                report["configurations"][config] = item
                print(f"{config}: visible {item['base_visible']} -> {item['head_visible']}; "
                      f"forced {item['base_forced']} -> {item['head_forced']}; "
                      f"hidden {item['base_hidden']} -> {item['head_hidden']}; "
                      f"regression={int(item['regressed'])}", flush=True)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True, help="base commit or ref")
    parser.add_argument("--head", default="HEAD", help="head commit or ref (not working tree)")
    parser.add_argument("--configuration", action="append",
                        help="default or one Cargo feature; repeat to select more")
    parser.add_argument("--report", type=Path, default=Path("out/compiler-warning-audit.json"))
    args = parser.parse_args(argv)
    output = args.report.resolve()
    report = {"status": "incomplete", "configurations": {}, "scope": "cargo-check kernel"}
    try:
        repo = Path(checked(["git", "rev-parse", "--show-toplevel"], Path.cwd()))
        base, head = revision(repo, args.base), revision(repo, args.head)
        report.update(base=base, head=head)
        configs = tuple(dict.fromkeys(args.configuration or DEFAULT_CONFIGS))
        audit(repo, base, head, configs, report)
        report["status"] = ("regressed" if any(v["regressed"] for v in
                                             report["configurations"].values()) else "clean_delta")
    except (AuditError, OSError, ValueError, KeyError) as exc:
        report["error"] = str(exc)
        print(f"INCOMPLETE: {exc}", file=sys.stderr)
    finally:
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(json.dumps(report, indent=2) + "\n")
    return 0 if report["status"] == "clean_delta" else 1


if __name__ == "__main__":
    raise SystemExit(main())
