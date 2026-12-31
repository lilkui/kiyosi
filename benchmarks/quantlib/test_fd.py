"""Native finite-difference and Greeks contract checks."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import ClassVar

from run import (
    DEFAULT_QUANTLIB_EXECUTABLE,
    ROOT,
    batch_accuracy,
    build_rust,
    load_entries,
    native,
    prebuilt_rust_executable,
)


class FiniteDifferenceTests(unittest.TestCase):
    backend = "kiyosi"
    profile: ClassVar[dict] = {"scheme": "rannacher", "upper": 400}

    @classmethod
    def setUpClass(cls):
        cls.executable, _ = build_rust(timeout=600)

    def invoke(self, **changes):
        arguments = {
            "family": "fd_bsm",
            "iterations": 1,
            "product": "vanilla",
            "exercise": "european",
            "option": "call",
            "valuation": "2025-01-01",
            "expiry": "2026-01-01",
            "spot": 100,
            "strike": 100,
            "rate": 0.05,
            "dividend": 0.02,
            "volatility": 0.2,
            "space": 800,
            "time": 400,
            **self.profile,
        }
        arguments.update(changes)
        return subprocess.run(
            [
                str(self.executable),
                *(f"{key}={value}" for key, value in arguments.items()),
            ],
            text=True,
            capture_output=True,
            check=False,
            timeout=120,
        )

    def test_european_and_american_exercise(self):
        european = self.invoke(option="put")
        self.assertEqual(european.returncode, 0, european.stderr)
        american = self.invoke(option="put", exercise="american")
        self.assertEqual(american.returncode, 0, american.stderr)
        self.assertAlmostEqual(
            json.loads(european.stdout)["price"], 6.330080627549918, delta=0.003
        )
        self.assertAlmostEqual(
            json.loads(american.stdout)["price"], 6.660684545893456, delta=0.003
        )

    def test_automatic_domain(self):
        key = "upper" if self.backend == "kiyosi" else "domain"
        result = self.invoke(**{key: "automatic"})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertAlmostEqual(
            json.loads(result.stdout)["price"], 9.227005508154036, delta=0.0001
        )

    def test_native_greek_bundles_against_independent_references(self):
        cases = load_entries(ROOT / "benchmarks/quantlib/cases/greeks.json")
        references = load_entries(ROOT / "benchmarks/quantlib/references/greeks.json")
        for case_id, expected in (
            (
                "european-bsm-otm-put-greeks",
                ("delta", "gamma", "theta", "vega", "rho", "dividend_rho"),
            ),
            ("fd-bsm-european-call-greeks", ("delta", "gamma", "theta")),
            ("fd-bsm-american-put-greeks", ("delta", "gamma", "theta")),
        ):
            with self.subTest(case=case_id):
                case = cases[case_id]
                quote = native(self.executable, case, self.backend, 2)
                self.assertCountEqual(quote["greeks"], expected)
                check = batch_accuracy(
                    quote, case, references[case_id], case["error_budget"]
                )
                self.assertTrue(check["passed"], check)

    def test_invalid_domain_is_rejected(self):
        key = "upper" if self.backend == "kiyosi" else "domain"
        for value, rust_error in (
            ("auto", "invalid float literal"),
            ("True", "invalid float literal"),
            ("-1", "asset_upper_boundary must be finite and positive"),
            ("NaN", "asset_upper_boundary must be finite and positive"),
            ("inf", "asset_upper_boundary must be finite and positive"),
        ):
            with self.subTest(value=value):
                result = self.invoke(**{key: value})
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn(
                    rust_error
                    if self.backend == "kiyosi"
                    else "FD domain must be automatic",
                    result.stderr,
                )

    def test_binary_products_reject_vanilla_payout(self):
        cases = load_entries(ROOT / "benchmarks/quantlib/cases/fd_bsm.json")
        for case in cases.values():
            if case["inputs"].get("payout") == "asset":
                with (
                    self.subTest(case=case["id"]),
                    self.assertRaisesRegex(RuntimeError, "invalid payout"),
                ):
                    case["inputs"]["payout"] = "vanilla"
                    native(self.executable, case, self.backend, 1)

    def test_all_product_profiles_against_independent_references(self):
        cases = load_entries(ROOT / "benchmarks/quantlib/cases/fd_bsm.json")
        references = load_entries(ROOT / "benchmarks/quantlib/references/fd_bsm.json")
        for case in cases.values():
            with self.subTest(case=case["id"]):
                params = {
                    "family": case["family"],
                    "iterations": 1,
                    **case["inputs"],
                    **case["profiles"][self.backend],
                }
                result = subprocess.run(
                    [
                        str(self.executable),
                        *(f"{key}={value}" for key, value in params.items()),
                    ],
                    text=True,
                    capture_output=True,
                    check=False,
                    timeout=120,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                reference = references[case["id"]]
                self.assertLessEqual(
                    abs(json.loads(result.stdout)["price"] - reference["value"])
                    + reference["uncertainty"],
                    case["error_budget"],
                )
                if case["inputs"]["product"] == "touch":
                    params["settlement"] = (
                        "at_expiry" if params["settlement"] == "at_hit" else "at_hit"
                    )
                    rejected = subprocess.run(
                        [
                            str(self.executable),
                            *(f"{key}={value}" for key, value in params.items()),
                        ],
                        text=True,
                        capture_output=True,
                        check=False,
                        timeout=120,
                    )
                    self.assertEqual(rejected.returncode, 1, rejected.stderr)
                    self.assertIn("FD subset", rejected.stderr)
                if "barrier" in params:
                    params["spot"] = params["barrier"]
                    rejected = subprocess.run(
                        [
                            str(self.executable),
                            *(f"{key}={value}" for key, value in params.items()),
                        ],
                        text=True,
                        capture_output=True,
                        check=False,
                        timeout=120,
                    )
                    self.assertEqual(rejected.returncode, 1, rejected.stderr)
                    self.assertIn("untouched", rejected.stderr)


@unittest.skipUnless(
    os.environ.get("KIYOSI_QUANTLIB_LIVE"), "requires installed QuantLib 1.44"
)
class QuantLibFiniteDifferenceTests(FiniteDifferenceTests):
    backend = "quantlib"
    profile: ClassVar[dict] = {
        "scheme": "crank_nicolson",
        "damping": 2,
        "domain": "automatic",
    }

    @classmethod
    def setUpClass(cls):
        cls.executable = DEFAULT_QUANTLIB_EXECUTABLE
        cls.rust_executable = prebuilt_rust_executable()

    def test_custom_greek_grid_requiring_repricing_has_no_ratio(self):
        case_id = "fd-bsm-european-call-greeks"
        case = load_entries(ROOT / "benchmarks/quantlib/cases/greeks.json")[case_id]
        case["profiles"]["kiyosi"]["time"] = 6000
        with tempfile.TemporaryDirectory() as directory:
            manifest = Path(directory) / "cases.json"
            manifest.write_text(json.dumps({"schema_version": 1, "cases": [case]}))
            report = Path(directory) / "report.json"
            result = subprocess.run(
                [
                    sys.executable,
                    str(ROOT / "benchmarks/quantlib/run.py"),
                    "--no-build",
                    "--rust-executable",
                    str(self.rust_executable),
                    "--quantlib-executable",
                    str(self.executable),
                    "--cases",
                    str(manifest),
                    "--case",
                    case_id,
                    "--report",
                    str(report),
                ],
                capture_output=True,
                text=True,
                check=False,
                timeout=120,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            row = json.loads(report.read_text())["cases"][0]
            self.assertEqual(row["status"], "failed")
            self.assertIn("require a single grid rollback", row["error"])
            self.assertIsNone(row["ratio"])
            self.assertEqual(row["backends"], {})

    def test_failed_reference_suppresses_timing_and_ratio(self):
        with tempfile.TemporaryDirectory() as directory:
            document = json.loads(
                (ROOT / "benchmarks/quantlib/references/fd_bsm.json").read_text()
            )
            document["cases"][0]["value"] += 1
            path = Path(directory) / "references.json"
            path.write_text(json.dumps(document))
            report = Path(directory) / "report.json"
            result = subprocess.run(
                [
                    sys.executable,
                    str(ROOT / "benchmarks/quantlib/run.py"),
                    "--no-build",
                    "--rust-executable",
                    str(self.rust_executable),
                    "--case",
                    document["cases"][0]["id"],
                    "--references",
                    str(path),
                    "--quantlib-executable",
                    str(self.executable),
                    "--report",
                    str(report),
                ],
                text=True,
                capture_output=True,
                check=False,
                timeout=600,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            case = json.loads(report.read_text())["cases"][0]
            self.assertEqual(case["status"], "accuracy_failed")
            self.assertIsNone(case["ratio"])
            self.assertCountEqual(case["backends"], ("kiyosi", "quantlib"))
            for backend in case["backends"].values():
                self.assertFalse(backend["accuracy"]["passed"])
                self.assertNotIn("timing", backend)


if __name__ == "__main__":
    unittest.main()
