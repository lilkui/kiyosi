"""Checks for the reviewed case inventory, native batches and latency reports."""

import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import run


class SuiteTests(unittest.TestCase):
    def test_reviewed_cases_and_references_match(self):
        cases, references = run.suite()
        required = (run.HERE / "required_cases.txt").read_text().splitlines()
        self.assertCountEqual(cases, required)
        self.assertCountEqual(references, required)

    def test_duplicate_and_missing_ids_and_mismatched_references_fail(self):
        with (
            tempfile.TemporaryDirectory() as temp,
            patch.object(run, "HERE", Path(temp)),
        ):
            cases = run.HERE / "cases"
            references = run.HERE / "references"
            cases.mkdir()
            references.mkdir()
            required = run.HERE / "required_cases.txt"
            required.write_text("call\n")
            row = {"id": "call", "family": "european_bsm", "inputs": {"strike": 100}}
            document = json.dumps({"cases": [row]})
            (cases / "a.json").write_text(document)
            duplicate = cases / "b.json"
            duplicate.write_text(document)
            with self.assertRaisesRegex(ValueError, "duplicate"):
                run.suite()
            duplicate.unlink()
            with self.assertRaisesRegex(ValueError, "references"):
                run.suite()
            for change in ({"family": "digital_bsm"}, {"inputs": {"strike": 99}}):
                ref = {"id": "call", "provenance": {**row, **change}}
                (references / "a.json").write_text(json.dumps({"cases": [ref]}))
                with self.assertRaisesRegex(ValueError, "family or inputs"):
                    run.suite()
            required.write_text("call\nput\n")
            with self.assertRaisesRegex(ValueError, "cases do not match"):
                run.suite()


class NativeRustTests(unittest.TestCase):
    def test_single_worker_requests_match_independent_references(self):
        executable, _ = run.build_rust()
        cases, references = run.suite()
        for key, case in cases.items():
            if case["profiles"]["kiyosi"].get("workers", 1) != 1:
                continue
            with self.subTest(case=key):
                batch = run.native(executable, case, "kiyosi", 1, warmup=True)
                data = {"max_errors": {}}
                run.check_batch(data, batch, case, references[key])
                self.assertEqual(
                    data["max_errors"].keys(),
                    {"price", *case.get("greek_error_budgets", {})},
                )


class RunnerTests(unittest.TestCase):
    def setUp(self):
        self.cases, self.refs = run.suite()
        self.key = "fd-bsm-american-put-greeks"
        self.tools = dict.fromkeys(run.BACKENDS)
        self.calls = []

    def quote(self, executable, case, backend, iterations, *, warmup, seed=None):
        self.calls.append((backend, iterations, warmup, seed))
        ref = self.refs[case["id"]]
        return {
            "price": ref["value"],
            "greeks": {k: v["value"] for k, v in ref.get("greeks", {}).items()},
            "elapsed_ns": iterations
            * (10_000_000 if backend == "kiyosi" else 25_000_000),
            "iterations": iterations,
            "warmup_iterations": 3 if warmup else 0,
        }

    def run_report(self, args, quote, fingerprints):
        def setup(report, no_build):
            report["build"] = {"executables": {}}
            return self.tools

        with (
            tempfile.TemporaryDirectory() as temp,
            patch.object(run, "REPORT", Path(temp) / "report.json"),
            patch.object(run, "native", quote),
            patch.object(run, "adapters", setup),
            patch.object(run, "fingerprints", return_value=fingerprints),
            contextlib.redirect_stdout(io.StringIO()),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            status = run.main(args)
            return status, json.loads(run.REPORT.read_bytes())

    def test_runtime_version_check_preserves_spaces_in_library_path(self):
        executables = {"kiyosi": {"path": "kiyosi"}, "quantlib": {}}
        path = "/opt/QuantLib 1.43/libQuantLib.so.1.43"
        with (
            patch.object(run, "build", return_value={"executables": executables}),
            patch.object(run, "fingerprints", return_value=executables),
            patch.object(
                run,
                "command",
                side_effect=[
                    '{"library":"kiyosi","fd_greeks_single_rollback":true}',
                    '{"library":"QuantLib","version":"1.44"}',
                    f"libQuantLib.so => {path} (0x1234)",
                ],
            ),
            self.assertRaisesRegex(ValueError, "QuantLib 1.44 required"),
        ):
            run.adapters({"source": {}}, no_build=False)

    def test_changed_executable_invalidates_all_timed_cases(self):
        keys = [self.key, "fd-bsm-american-put"]
        status, report = self.run_report(
            ["--case", keys[0], "--case", keys[1]], self.quote, {"kiyosi": "changed"}
        )
        self.assertEqual(status, 1)
        self.assertEqual(report["status"], "failed")
        self.assertIn("executables changed", report["error"])
        self.assertEqual([row["id"] for row in report["cases"]], keys)
        for row in report["cases"]:
            self.assertIn("median_ns", row["backends"]["quantlib"])
            self.assertEqual(row["status"], "failed")
            self.assertIsNone(row["ratio"])

    def test_timing_report_uses_paired_native_samples(self):
        def quote(*args, **kwargs):
            batch = self.quote(*args, **kwargs)
            # A single slow final sample must not move the median.
            if len(self.calls) == 5 + 2 * run.PAIRS:
                batch["elapsed_ns"] *= 10
            return batch

        status, report = self.run_report(["--case", self.key], quote, {})
        self.assertEqual(status, 0)
        (row,) = report["cases"]
        self.assertEqual(row["id"], self.key)
        self.assertEqual(row["status"], "passed")
        self.assertEqual(row["ratio"], 2.5)
        self.assertEqual(self.calls[:2], [(b, 1, False, None) for b in run.BACKENDS])
        self.assertEqual(
            self.calls[2:5],
            [
                ("kiyosi", 1, True, None),
                ("kiyosi", 3, True, None),
                ("quantlib", 1, True, None),
            ],
        )
        expected = []
        for i in range(15):
            pair = [("kiyosi", 3, True, None), ("quantlib", 1, True, None)]
            expected.extend(pair[::-1] if i % 2 else pair)
        self.assertEqual(self.calls[5:], expected)
        for backend, median in (("kiyosi", 10_000_000), ("quantlib", 25_000_000)):
            data = row["backends"][backend]
            self.assertEqual(len(data["samples"]), 15)
            self.assertEqual(data["median_ns"], median)
            self.assertEqual(data["iqr_ns"], 0)
            self.assertEqual(
                data["max_errors"], {"price": 0, "delta": 0, "gamma": 0, "theta": 0}
            )

    def test_no_ratio_on_price_or_greek_failure_at_any_stage(self):
        case, ref = self.cases[self.key], self.refs[self.key]
        for call, stage in (
            (2, "quantlib/validation"),
            (4, "kiyosi/adaptation"),
            (5 + 2 * run.PAIRS, "quantlib/samples"),
        ):
            for metric in ("price", "theta"):
                self.calls.clear()

                def quote(*args, call=call, metric=metric, **kwargs):
                    batch = self.quote(*args, **kwargs)
                    if len(self.calls) == call:
                        target = batch if metric == "price" else batch["greeks"]
                        target[metric] += 1
                    return batch

                with (
                    self.subTest(stage=stage, metric=metric),
                    patch.object(run, "native", quote),
                ):
                    row = run.measure(case, ref, self.tools, False)
                    self.assertIsNone(row["ratio"])
                    self.assertEqual(row["status"], "failed")
                    self.assertTrue(
                        row["error"].startswith(f"{stage}: {metric} error "),
                        row["error"],
                    )

    def test_american_heston_uncertainty_matches_grid_extrapolations(self):
        ref = self.refs["heston-fd-american-put"]
        evidence = ref["provenance"]["evidence"]
        coarse, fine = evidence["extrapolated_prices"]
        self.assertAlmostEqual(
            ref["uncertainty"],
            max(abs(fine - coarse), abs(fine - evidence["independent_extrapolate"])),
            delta=1e-15,
        )
        # The default-grid pricing tolerance is tighter than the timing budget.
        tolerance = 0.001 + 1e-4 * abs(ref["value"])
        self.assertLess(ref["uncertainty"], tolerance / 10)

    def test_uncertainty_counts_towards_each_budget(self):
        case, ref = self.cases[self.key], self.refs[self.key]
        for name in ("price", "delta"):
            batch = self.quote(None, case, "kiyosi", 1, warmup=False)
            target = batch if name == "price" else batch["greeks"]
            expected = ref if name == "price" else ref["greeks"][name]
            budget = (
                case["error_budget"]
                if name == "price"
                else case["greek_error_budgets"][name]
            )
            target[name] += budget * 0.95
            expected["uncertainty"] = 0
            run.check_batch({"max_errors": {}}, batch, case, ref)
            expected["uncertainty"] = budget * 0.09
            with self.assertRaisesRegex(ValueError, f"{name} error .* exceeds"):
                run.check_batch({"max_errors": {}}, batch, case, ref)

    def test_mc_timeout_preserves_completed_prices_and_identifies_failed_seed(self):
        key = "mc-american-put"
        case, ref = self.cases[key], self.refs[key]
        failed_seed = case["mc_validation"]["seeds"][2]

        def timeout(*args, **kwargs):
            if kwargs.get("seed") == failed_seed:
                raise RuntimeError("adapter timed out after 120 seconds")
            return self.quote(*args, **kwargs)

        with patch.object(run, "native", timeout):
            row = run.measure(case, ref, self.tools, False)
        self.assertIsNone(row["ratio"])
        self.assertEqual(row["status"], "failed")
        self.assertEqual(
            row["error"],
            f"kiyosi/seed_ensemble: seed {failed_seed}: adapter timed out after 120 seconds",
        )
        ensemble = row["backends"]["kiyosi"]["seed_ensemble"]
        self.assertEqual(ensemble["prices"], [ref["value"]] * 2)

    def test_mc_runs_all_seeds_in_validation_and_rejects_bias_before_timing(self):
        key = "mc-american-put"
        case, ref = self.cases[key], self.refs[key]
        seeds = case["mc_validation"]["seeds"]
        with patch.object(run, "native", self.quote):
            row = run.measure(case, ref, self.tools, True)
        self.assertEqual(row["status"], "passed")
        self.assertIsNone(row["ratio"])
        self.assertEqual(
            self.calls,
            [(b, 1, False, None) for b in run.BACKENDS]
            + [(b, 1, False, s) for b in run.BACKENDS for s in seeds],
        )

        def biased(*args, **kwargs):
            batch = self.quote(*args, **kwargs)
            if kwargs.get("seed") is not None:
                batch["price"] += (
                    case["mc_validation"]["max_abs_bias"] - ref["uncertainty"] / 2
                )
            return batch

        with patch.object(run, "native", biased):
            row = run.measure(case, ref, self.tools, False)
        self.assertEqual(row["status"], "failed")
        self.assertIsNone(row["ratio"])
        ensemble = row["backends"]["kiyosi"]["seed_ensemble"]
        self.assertTrue(row["error"].startswith("kiyosi/seed_ensemble: "))
        self.assertFalse(ensemble["passed"])
        limit = case["mc_validation"]["max_abs_bias"]
        self.assertLess(ensemble["signed_bias"], limit)
        self.assertGreater(ensemble["signed_bias"] + ref["uncertainty"], limit)
        for backend in row["backends"].values():
            self.assertFalse(backend["adaptation"])
            self.assertFalse(backend["samples"])
