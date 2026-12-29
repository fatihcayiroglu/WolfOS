import json
from collections import Counter
from pathlib import Path
import tempfile
import unittest

import compiler_warning_audit as audit


def event(message, path="kernel/src/dma.rs", line=1, lint="dead_code", target="wolfos-kernel"):
    return {"reason": "compiler-message", "target": {"name": target},
            "message": {"level": "warning", "code": {"code": lint},
                        "message": message, "spans": [
                            {"file_name": path, "line_start": line, "is_primary": True}]}}


def successful(*events):
    return "\n".join(json.dumps(e) for e in (*events,
        {"reason": "compiler-artifact", "target": {"name": "wolfos-kernel"}},
        {"reason": "build-finished", "success": True}))


class WarningAuditTests(unittest.TestCase):
    def test_fingerprint_moves_with_symbol_not_line(self):
        root = Path("/repo")
        first = audit.read_diagnostics(successful(event("unused function", line=8)), root)
        second = audit.read_diagnostics(successful(event("unused function",
            path="/repo/kernel/src/dma.rs", line=99)), root)
        self.assertEqual(first, second)

    def test_preserves_duplicate_warnings_and_filters_dependency(self):
        one = event("unused")
        result = audit.read_diagnostics(successful(one, one,
            event("dependency warning", target="dependency")), Path("/repo"))
        self.assertEqual(result.total(), 2)

    def test_refuses_unsuccessful_missing_or_invalid_stream(self):
        for stream in ("", "not json", json.dumps({"reason": "build-finished", "success": False}),
                       json.dumps({"reason": "build-finished", "success": True})):
            with self.subTest(stream=stream), self.assertRaises(audit.AuditError):
                audit.read_diagnostics(stream, Path("/repo"))

    def test_refuses_compiler_error_even_if_build_finished_claims_success(self):
        err = event("failed")
        err["message"]["level"] = "error"
        with self.assertRaises(audit.AuditError):
            audit.read_diagnostics(successful(err), Path("/repo"))

    def test_reports_exposed_inherited_distinct_from_new_code_warning(self):
        inherited = ("dead_code", "a.rs", "unused old")
        new = ("unused_imports", "b.rs", "unused new")
        result = audit.compare(Counter(), Counter({inherited: 1, new: 1}),
            Counter({inherited: 1}), Counter({inherited: 1, new: 1}))
        self.assertEqual(result["exposed_inherited"][0]["message"], "unused old")
        self.assertEqual(result["introduced_visible"][0]["message"], "unused new")
        self.assertTrue(result["regressed"])

    def test_hidden_regression_fails_even_when_visible_unchanged(self):
        key = ("dead_code", "a.rs", "staged")
        result = audit.compare(Counter(), Counter(), Counter({key: 1}), Counter({key: 2}))
        self.assertTrue(result["regressed"])
        self.assertEqual(result["new_forced"][0]["count"], 1)
        self.assertEqual(result["head_hidden"], 2)

    def test_removal_passes_and_reports_counts(self):
        key = ("dead_code", "a.rs", "old")
        result = audit.compare(Counter({key: 2}), Counter({key: 1}),
            Counter({key: 3}), Counter({key: 1}))
        self.assertFalse(result["regressed"])
        self.assertEqual(result["removed_visible"][0]["count"], 1)
        self.assertEqual(result["removed_forced"][0]["count"], 2)
        self.assertEqual(result["head_hidden"], 0)

    def test_only_a_cfg_that_is_a_dependencys_alone_may_differ(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "main.rs").write_text('#[cfg(quiet)] fn used() {}\n#[cfg(feature = "x")] fn other() {}\n')

            def same(old, new, **other):
                context = {"rustc": "1", "rustflags": ["-C", "a", *old]}
                return audit.same_context(context, {**context, **other, "rustflags": ["-C", "a", *new]}, (root,))

            theirs = ["--cfg", 'aes_backend="soft"']
            self.assertTrue(same([], []) and same(theirs, theirs))
            self.assertTrue(same([], theirs) and same(theirs, []))
            self.assertTrue(same(["--cfg", "quiet"], ["--cfg", "quiet"]))
            for old, new in (([], ["--cfg", "quiet"]), (["--cfg", 'feature="x"'], []), ([], ["-O"]), ([], ["--cfg"]),
                             ([], ["--cfg", "a-b"]), ([], [*theirs, "-Awarnings"])):
                self.assertFalse(same(old, new), (old, new))
            self.assertFalse(same([], theirs, rustc="2"))


if __name__ == "__main__":
    unittest.main()
