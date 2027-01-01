"""Checks at the benchmark command and report boundaries."""

import argparse
import errno
import io
import json
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from decimal import Decimal
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import calibrate_american_monte_carlo
import calibrate_barriers
import calibrate_fd
import calibrate_heston
import calibrate_local_vol
import calibrate_monte_carlo
import calibrate_numerical
import compare_fd_accuracy
import generate_barrier_references
import generate_digitals_asian_references
import generate_european_references
import generate_fd_references
import generate_heston_references
import generate_mc_references
import run
from benchmark_test_support import write_python_adapter
from run import (
    build,
    build_evidence_path,
    build_rust,
    command,
    fingerprint,
    measure,
    prebuilt_rust_executable,
    write_report,
)

RUNNER = Path(__file__).with_name("run.py")
MC_LIBRARIES = {"kiyosi": {"skip_warmup": True}, "quantlib": {}}


class CommandTests(unittest.TestCase):
    def test_greek_gates_cover_validation_adaptation_and_timed_batches(self):
        identifier = "fd-bsm-european-call-greeks"
        case = run.load_entries(run.HERE / "cases/greeks.json")[identifier]
        reference = run.load_entries(run.HERE / "references/greeks.json")[identifier]
        reference["greeks"]["theta"]["uncertainty"] = 0.001
        executables = {backend: Path(backend) for backend in run.BACKENDS}
        info = {
            backend: {"families": [case["family"]], "skip_warmup": True}
            for backend in executables
        }
        info["kiyosi"]["fd_greeks_single_rollback"] = True
        for failing_call, expected_calls in ((0, 2), (2, 3), (4, 34), (None, 34)):
            with self.subTest(failing_call=failing_call):
                call_count = 0

                def batch(argv, *, fail_at=failing_call, **_):
                    nonlocal call_count
                    greeks = {
                        name: quote["value"]
                        for name, quote in reference["greeks"].items()
                    }
                    if call_count == fail_at:
                        greeks["theta"] += 0.0195
                    call_count += 1
                    return json.dumps(
                        {
                            "price": reference["value"],
                            "greeks": greeks,
                            "elapsed_ns": 1_000_000
                            if argv[0] == "kiyosi"
                            else 2_000_000,
                            "iterations": 1,
                            "warmup_iterations": 0 if "skip_warmup=true" in argv else 3,
                        }
                    )

                with patch.object(run, "command", side_effect=batch):
                    row = measure(
                        case,
                        reference,
                        executables,
                        SimpleNamespace(price_only=False, target_ms=1),
                        info,
                    )
                self.assertEqual(call_count, expected_calls)
                accuracy = row["backends"]["kiyosi"]["accuracy"]
                self.assertTrue(accuracy["price_passed"])
                self.assertTrue(accuracy["greeks"]["gamma"]["passed"])
                if failing_call is None:
                    self.assertEqual(row["status"], "passed")
                    self.assertEqual(row["ratio"], 2)
                    self.assertTrue(accuracy["greeks"]["theta"]["passed"])
                else:
                    self.assertEqual(row["status"], "accuracy_failed")
                    self.assertIsNone(row["ratio"])
                    theta = accuracy["greeks"]["theta"]
                    self.assertFalse(theta["passed"])
                    self.assertLess(theta["absolute_error"], 0.02)
                    self.assertGreater(
                        theta["error_including_reference_uncertainty"], 0.02
                    )
                    with patch("sys.stdout", new_callable=io.StringIO) as stdout:
                        run.table([row])
                    self.assertIn(
                        "kiyosi theta failed: error including uncertainty 0.0205 exceeds 0.02",
                        stdout.getvalue(),
                    )

    def test_price_only_summary_keeps_the_largest_error(self):
        reference = {"value": 10, "uncertainty": 0}
        worst = run.accuracy(10, reference, 0.01)
        for price, expected in [(10.009, 10.009), (10.5, 10.5), (10.02, 10.5)]:
            current = run.accuracy(price, reference, 0.01)
            worst = run.merge_accuracy(worst, current)
            self.assertEqual(worst["price"], expected)

    def test_timing_summary_keeps_worst_batch_for_each_metric(self):
        case_id = "fd-bsm-european-call-greeks"
        case = run.load_entries(run.HERE / "cases/greeks.json")[case_id]
        reference = run.load_entries(run.HERE / "references/greeks.json")[case_id]
        greeks = {name: quote["value"] for name, quote in reference["greeks"].items()}
        kiyosi_offsets = iter(
            (
                {},
                {},
                {"price": 0.004, "theta": 0.04},
                {"gamma": 0.001},
                {"theta": 0.03},
                {"delta": 0.0001},
            )
        )

        def batch(_, __, backend, iterations, **_kwargs):
            offsets = next(kiyosi_offsets, {}) if backend == "kiyosi" else {}
            return {
                "price": reference["value"] + offsets.get("price", 0),
                "greeks": {
                    name: value + offsets.get(name, 0) for name, value in greeks.items()
                },
                "elapsed_ns": 1_000_000,
                "iterations": iterations,
            }

        executables = {backend: Path(backend) for backend in run.BACKENDS}
        info = {backend: {"families": [case["family"]]} for backend in executables}
        info["kiyosi"]["fd_greeks_single_rollback"] = True
        with patch.object(run, "native", side_effect=batch):
            row = measure(
                case,
                reference,
                executables,
                SimpleNamespace(price_only=False, target_ms=1),
                info,
            )
        self.assertEqual(row["status"], "accuracy_failed")
        self.assertIsNone(row["ratio"])
        accuracy = row["backends"]["kiyosi"]["accuracy"]
        self.assertFalse(accuracy["price_passed"])
        self.assertAlmostEqual(accuracy["absolute_error"], 0.004, delta=1e-12)
        for name, budget_passed, error in (
            ("theta", False, 0.04),
            ("gamma", False, 0.001),
            ("delta", True, 0.0001),
        ):
            with self.subTest(greek=name):
                check = accuracy["greeks"][name]
                self.assertEqual(check["passed"], budget_passed)
                self.assertAlmostEqual(check["absolute_error"], error, delta=1e-12)
        with patch("sys.stdout", new_callable=io.StringIO) as stdout:
            run.table([row])
        self.assertIn("kiyosi theta failed", stdout.getvalue())
        self.assertIn("kiyosi gamma failed", stdout.getvalue())

    def test_missing_native_greek_is_reported_by_name(self):
        case_id = "fd-bsm-american-put-greeks"
        case = run.load_entries(run.HERE / "cases/greeks.json")[case_id]
        reference = run.load_entries(run.HERE / "references/greeks.json")[case_id]
        response = {
            "price": reference["value"],
            "greeks": {"delta": -0.42, "theta": -2.69},
            "elapsed_ns": 1,
            "iterations": 1,
            "warmup_iterations": 0,
        }
        executables = {backend: Path(backend) for backend in run.BACKENDS}
        info = {
            backend: {"families": [case["family"]], "skip_warmup": True}
            for backend in executables
        }
        info["kiyosi"]["fd_greeks_single_rollback"] = True
        with patch.object(run, "command", return_value=json.dumps(response)) as invoke:
            row = measure(
                case, reference, executables, SimpleNamespace(price_only=True), info
            )
        self.assertEqual(row["status"], "failed")
        self.assertIsNone(row["ratio"])
        self.assertIn("missing or invalid native gamma: kiyosi", row["error"])
        invoke.assert_called_once()

    def test_down_out_reference_converges_for_low_volatility(self):
        case = run.load_entries(run.HERE / "cases/numerical.json")[
            "crr-bsm-down-out-call"
        ]
        case["inputs"].update(strike=140, rate=0, dividend=0, volatility=0.02)
        for precision in (110, 130):
            with self.subTest(precision=precision):
                # The corresponding vanilla call is worth less than 1e-60.
                price = calibrate_numerical.analytic(case["inputs"], precision)
                self.assertGreaterEqual(price, Decimal(0))
                self.assertLess(price, Decimal("1e-60"))

    def test_down_out_reference_uses_elapsed_time_and_skips_zero_rebate(self):
        case = run.load_entries(run.HERE / "cases/numerical.json")[
            "crr-bsm-down-out-call"
        ]
        case["inputs"].update(expiry="2025-07-02", rate=-0.01, dividend=-0.03)
        # QuantLib 1.44 AnalyticBarrierEngine with Actual/365 Fixed.
        price = calibrate_numerical.analytic(case["inputs"], 110)
        self.assertAlmostEqual(float(price), 6.200589977038045, delta=1e-12)

    def test_calibration_and_runner_share_reference_budget_limits(self):
        case = {
            "id": "fd-quote",
            "family": "fd_bsm",
            "inputs": {"spot": 100},
            "error_budget": 0.003,
        }
        reference = {
            "value": 8.0,
            "uncertainty": 0.0003,
            "provenance": {"family": case["family"], "inputs": case["inputs"]},
        }
        executables = {backend: Path(backend) for backend in run.BACKENDS}
        info = {backend: {"families": ["fd_bsm"]} for backend in run.BACKENDS}
        args = SimpleNamespace(price_only=True)

        for label, changes, uncertainty, error in (
            ("inclusive limit", {}, 0.0003, None),
            ("excess uncertainty", {}, 0.0005, "reference uncertainty must be <= 10%"),
            (
                "invalid budget",
                {"error_budget": True},
                0,
                "error_budget must be finite and positive",
            ),
        ):
            with self.subTest(case=label):
                request = case | changes
                quote = reference | {"uncertainty": uncertainty}
                cases = {case["id"]: request}
                references = {case["id"]: quote}
                with patch("run.native", return_value={"price": 8.0}) as native:
                    result = run.measure(request, quote, executables, args, info)
                    if error is None:
                        run.validate_references(cases, references)
                        self.assertEqual(result["status"], "passed")
                        self.assertEqual(native.call_count, len(run.BACKENDS))
                    else:
                        with self.assertRaisesRegex(ValueError, error):
                            run.validate_references(cases, references)
                        self.assertEqual(result["status"], "failed")
                        self.assertIn(error, result["error"])
                        native.assert_not_called()

    def test_calibration_seeds_require_disjoint_32_bit_samples(self):
        case = run.load_entries(run.HERE / "cases/american_monte_carlo.json")[
            "mc-american-put"
        ]
        policy = case["mc_validation"]
        seeds, timing = policy["seeds"], policy["timing_seed"]
        reference = {"value": 6.0, "uncertainty": 0.0}
        for offset in (
            None,
            seeds[1] - seeds[0],
            timing - seeds[0],
            max(seeds) - timing,
            2**32 - max(seeds),
        ):
            with (
                self.subTest(offset=offset),
                patch.object(run, "native", return_value={"price": 6.0}) as native,
            ):
                if offset is None:
                    del policy["calibration_seed_offset"]
                else:
                    policy["calibration_seed_offset"] = offset
                    case["profiles"]["quantlib"]["calibration_seed"] = timing + offset
                with self.assertRaisesRegex(ValueError, "calibration"):
                    run.seed_ensemble(case, reference, Path("quantlib"), "quantlib")
                native.assert_not_called()

    def test_accuracy_checks_reject_invalid_reference_numbers(self):
        case = run.load_entries(run.HERE / "cases/monte_carlo.json")["mc-european-call"]
        valid_case = {**case, "id": "valid-reference"}
        executables = {"kiyosi": Path("rust")}
        reference = {
            "value": 10.0,
            "uncertainty": 0.0,
            "provenance": {"family": case["family"], "inputs": case["inputs"]},
        }
        for field, value, message in (
            ("uncertainty", -1.0, "reference uncertainty"),
            ("uncertainty", float("inf"), "reference uncertainty"),
            ("value", float("nan"), "reference value"),
        ):
            with self.subTest(field=field, value=value):
                invalid = {**reference, field: value}
                with self.assertRaisesRegex(ValueError, message):
                    run.accuracy(11.0, invalid, 0.01)
                with patch.object(run, "native") as native:
                    with self.assertRaisesRegex(ValueError, message):
                        run.seed_ensemble(
                            case, invalid, executables["kiyosi"], "kiyosi"
                        )
                    native.assert_not_called()
                with patch.object(calibrate_monte_carlo, "native") as native:
                    with self.assertRaisesRegex(ValueError, message):
                        calibrate_monte_carlo.analytic_checks(
                            {valid_case["id"]: valid_case, case["id"]: case},
                            {valid_case["id"]: reference, case["id"]: invalid},
                            executables,
                        )
                    native.assert_not_called()

    @unittest.skipUnless(
        sys.platform.startswith("linux"), "native calibration uses Linux"
    )
    def test_numerical_calibration_holds_probe_lock_through_publication(self):
        import fcntl

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            lock = root / "build/american_reference.lock"
            lock.parent.mkdir()
            (root / "build/quantlib_bench").write_bytes(b"QuantLib")
            rust = root / "build/rust"
            rust.write_bytes(b"Kiyosi")
            manifest = root / "cases/numerical.json"
            manifest.parent.mkdir()
            manifest.write_bytes(b"{}")
            flags = fcntl.LOCK_EX | fcntl.LOCK_NB

            def check_lock():
                with lock.open("a") as contender, self.assertRaises(BlockingIOError):
                    fcntl.flock(contender, flags)

            def reference(*_):
                check_lock()
                return 10, {}

            def publish(path, report, *, before_publish):
                check_lock()
                write_report(path, report, before_publish=before_publish)

            with (
                patch.object(calibrate_numerical, "HERE", root),
                patch.object(run, "load_entries", return_value={}),
                patch.object(
                    calibrate_numerical, "american_reference", side_effect=reference
                ),
                patch("run.native_libraries"),
                patch.object(calibrate_numerical, "command", return_value=""),
                patch("run.prebuilt_rust_executable", return_value=rust),
                patch.object(run, "write_report", side_effect=publish) as writer,
            ):
                calibrate_numerical.main()

            self.assertEqual(writer.call_count, 1)
            with lock.open("a") as contender:
                fcntl.flock(contender, flags)

    def test_fingerprint_hashes_executable_without_reading_it_all_at_once(self):
        with tempfile.TemporaryDirectory() as directory:
            executable = Path(directory) / "adapter"
            executable.write_bytes(b"abc")
            with patch.object(
                Path, "read_bytes", side_effect=AssertionError("whole file read")
            ):
                self.assertEqual(
                    fingerprint(executable),
                    {
                        "path": str(executable.resolve()),
                        "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                    },
                )

    def test_build_outputs_cannot_replace_inputs_or_each_other(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cases, references = root / "cases.json", root / "references.json"
            rust = root / "rust"
            header = root / "european.hpp"
            manifest = b'{"schema_version": 1, "cases": [{"id": "fixture"}]}\n'
            for path, contents in (
                (cases, manifest),
                (references, manifest),
                (rust, b"Rust adapter"),
                (header, b"// QuantLib adapter source\n"),
            ):
                path.write_bytes(contents)
            linked_cases = root / "linked-cases"
            linked_cases.hardlink_to(cases)
            adapter = root / "quantlib"
            build_evidence_path(adapter).symlink_to(references)
            for output, input_name in (
                (cases, "cases"),
                (linked_cases, "cases"),
                (references, "references"),
                (adapter, "references"),
                (rust, "rust-executable"),
                (header, "quantlib-header"),
            ):
                with (
                    self.subTest(output=output.name),
                    patch("run.HERE", root),
                    patch("run.cargo_rust_executable", return_value=rust),
                    patch("run.build_rust") as build,
                    self.assertRaises(SystemExit) as error,
                ):
                    run.main(
                        [
                            "--cases",
                            str(cases),
                            "--references",
                            str(references),
                            "--quantlib-executable",
                            str(output),
                            "--report",
                            str(root / "report.json"),
                        ]
                    )
                self.assertEqual(error.exception.code, 2, input_name)
                build.assert_not_called()
                self.assertEqual(cases.read_bytes(), manifest)
                self.assertEqual(references.read_bytes(), manifest)
                self.assertEqual(rust.read_bytes(), b"Rust adapter")
                self.assertEqual(header.read_bytes(), b"// QuantLib adapter source\n")
                self.assertFalse((root / "report.json").exists())

    def test_outputs_cannot_replace_benchmark_sources(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            here = root / "benchmarks/quantlib"
            for source in (
                here / "quantlib.cpp",
                here / "european.hpp",
                here / "rust/src/bin/quantlib_bench/main.rs",
                here / "rust/Cargo.toml",
                root / "Cargo.toml",
                root / "Cargo.lock",
                root / "crates/kiyosi/Cargo.toml",
                root / "crates/kiyosi/src/lib.rs",
                root / "crates/kiyosi/src/time/sse_holidays.rs",
            ):
                contents = b"adapter input\n"
                source.parent.mkdir(parents=True, exist_ok=True)
                source.write_bytes(contents)
                for args in (
                    ["--report", str(source)],
                    ["--report", str(source), "--no-build"],
                    ["--quantlib-executable", str(source)],
                ):
                    with (
                        self.subTest(source=source, args=args),
                        patch("run.ROOT", root),
                        patch("run.HERE", here),
                        patch("run.command") as command,
                        self.assertRaises(SystemExit) as error,
                    ):
                        run.main(args)
                    self.assertEqual(error.exception.code, 2)
                    self.assertEqual(source.read_bytes(), contents)
                    command.assert_not_called()

    def test_outputs_cannot_replace_other_tracked_files(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "python/src/kiyosi/pricing.py"
            source.parent.mkdir(parents=True)
            original = b"# Python pricing API\n"
            source.write_bytes(original)
            subprocess.run(["git", "init", "--quiet"], cwd=root, check=True)
            subprocess.run(["git", "add", "--", str(source)], cwd=root, check=True)
            alias = root / "alias"
            alias.hardlink_to(source)

            for option, output in (
                ("--report", source),
                ("--report", alias),
                ("--quantlib-executable", source),
            ):
                with (
                    self.subTest(option=option, output=output),
                    patch("run.ROOT", root),
                    patch("run.HERE", root / "benchmarks/quantlib"),
                    patch(
                        "run.command", side_effect=RuntimeError("benchmark unavailable")
                    ) as command,
                    patch("sys.stderr", new_callable=io.StringIO) as stderr,
                ):
                    with self.assertRaises(SystemExit) as error:
                        run.main([option, str(output)])
                    self.assertEqual(error.exception.code, 2)
                    self.assertIn("tracked repository file", stderr.getvalue())
                    self.assertEqual(source.read_bytes(), original)
                    command.assert_not_called()

    def test_outputs_cannot_replace_git_metadata(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "repo"
            linked = Path(directory) / "linked"
            subprocess.run(["git", "init", "--quiet", root], check=True)
            subprocess.run(
                [
                    "git",
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "commit",
                    "--quiet",
                    "--allow-empty",
                    "-m",
                    "initial",
                ],
                cwd=root,
                check=True,
            )
            subprocess.run(
                ["git", "worktree", "add", "--quiet", "--detach", linked],
                cwd=root,
                check=True,
            )
            shared_head = root / ".git/HEAD"
            linked_entry = linked / ".git"
            linked_head = (
                Path(linked_entry.read_text().removeprefix("gitdir: ").strip()) / "HEAD"
            )
            for checkout, output in (
                (root, shared_head),
                (linked, linked_entry),
                (linked, linked_head),
                (linked, shared_head),
            ):
                original = output.read_bytes()
                with (
                    self.subTest(checkout=checkout, output=output),
                    patch.object(run, "ROOT", checkout),
                    patch.object(run, "command") as command,
                    patch("sys.stderr", new_callable=io.StringIO) as stderr,
                ):
                    with self.assertRaises(SystemExit) as error:
                        run.main(["--report", str(output)])
                    self.assertEqual(error.exception.code, 2)
                    self.assertIn("overlaps Git metadata", stderr.getvalue())
                    self.assertEqual(output.read_bytes(), original)
                    command.assert_not_called()

    def test_measure_rejects_reference_with_different_recorded_inputs(self):
        case = {
            "id": "fixture",
            "family": "european_bsm",
            "inputs": {"spot": 100},
            "profiles": {"kiyosi": {}, "quantlib": {}},
            "error_budget": 0.01,
        }
        reference = {
            "value": 10,
            "uncertainty": 0,
            "provenance": {"inputs": {"spot": 105}},
        }
        executables = {"kiyosi": Path("rust"), "quantlib": Path("cpp")}
        info = {backend: {"families": ["european_bsm"]} for backend in executables}
        with patch.object(run, "native", return_value={"price": 10}) as native:
            row = measure(
                case, reference, executables, SimpleNamespace(price_only=True), info
            )
        self.assertEqual(row["status"], "failed")
        self.assertEqual(
            row["error"], "reference inputs differ from benchmark case fixture"
        )
        native.assert_not_called()

    def test_reference_inputs_distinguish_booleans_from_numbers(self):
        for expected, recorded in [(0, False), (1.0, True), (False, 0)]:
            case = {"id": "fixture", "inputs": {"rebate": expected}}
            reference = {"provenance": {"inputs": {"rebate": recorded}}}
            with (
                self.subTest(expected=expected, recorded=recorded),
                self.assertRaisesRegex(ValueError, "reference inputs differ"),
            ):
                run.validate_reference_inputs(case, reference)
        run.validate_reference_inputs(
            {"id": "fixture", "family": "single_barrier_bsm", "inputs": {"rebate": 0}},
            {"provenance": {"family": "single_barrier_bsm", "inputs": {"rebate": 0.0}}},
        )

    def test_measure_rejects_reference_without_recorded_inputs(self):
        case = {"id": "fixture", "inputs": {"spot": 100}}
        for provenance in (None, {"method": "fixture"}, {"inputs": []}):
            with (
                self.subTest(provenance=provenance),
                patch.object(run, "native") as native,
            ):
                row = measure(case, {"provenance": provenance}, {}, None, {})
                self.assertEqual(row["status"], "failed")
                self.assertEqual(
                    row["error"],
                    "reference inputs missing or invalid for benchmark case fixture",
                )
                self.assertIsNone(row["ratio"])
                native.assert_not_called()

    def test_native_launch_errors_are_reported_as_case_failures(self):
        case = {
            "id": "fixture",
            "family": "european_bsm",
            "inputs": {},
            "profiles": {"kiyosi": {}, "quantlib": {}},
            "error_budget": 0.01,
        }
        reference = {
            "value": 10,
            "uncertainty": 0,
            "provenance": {"family": case["family"], "inputs": case["inputs"]},
        }
        executables = {"kiyosi": Path("rust"), "quantlib": Path("cpp")}
        info = {backend: {"families": ["european_bsm"]} for backend in executables}

        for error, message in (
            (subprocess.TimeoutExpired("rust", 1), "timed out"),
            (OSError(errno.E2BIG, "Argument list too long"), "Argument list too long"),
        ):
            with (
                self.subTest(error=type(error).__name__),
                patch("run.subprocess.run", side_effect=error) as launch,
            ):
                row = measure(
                    case, reference, executables, SimpleNamespace(price_only=True), info
                )
                self.assertGreater(launch.call_args.kwargs["timeout"], 0)
                self.assertEqual(row["status"], "failed")
                self.assertIsNone(row["ratio"])
                self.assertIn(message, row["error"])

    def test_rust_executable_override_requires_no_build(self):
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory) / "report.json"
            result = subprocess.run(
                [
                    sys.executable,
                    str(RUNNER),
                    "--rust-executable",
                    str(Path(directory) / "custom"),
                    "--case",
                    "european-bsm-atm-call",
                    "--report",
                    str(report),
                ],
                text=True,
                capture_output=True,
                check=False,
                timeout=600,
            )
            self.assertEqual(result.returncode, 1)
            data = json.loads(report.read_text())
            self.assertEqual(data["cases"][0]["status"], "prerequisite_failed")
            self.assertEqual(data["error"], "--rust-executable requires --no-build")

    def test_build_records_evidence_per_executable(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rust = root / "custom" / "release" / "quantlib_bench"
            rust.parent.mkdir(parents=True)
            rust.write_bytes(b"rust artifact")
            cargo_output = json.dumps(
                {
                    "reason": "compiler-artifact",
                    "target": {"name": "quantlib_bench"},
                    "executable": str(rust),
                }
            )
            args = SimpleNamespace(
                quantlib_config="quantlib-config",
                cxx="c++",
                cxxflags="",
                cases=root / "cases",
                references=root / "references",
                report=root / "report.json",
            )
            for name in ("quantlib", "custom-quantlib"):
                binary = root / name
                args.quantlib_executable = binary
                source = {"revision": name, "dirty_state": ""}

                def compile_adapter(argv, *, name=name, **_):
                    if "-o" in argv:
                        Path(argv[argv.index("-o") + 1]).write_bytes(name.encode())
                        return ""
                    return {
                        "quantlib-config": "1.44" if "--version" in argv else "",
                        "cargo": cargo_output,
                        "c++": "c++",
                    }[argv[0]]

                with (
                    patch("run.HERE", root),
                    patch("run.cargo_rust_executable", return_value=rust),
                    patch("run.source_state", return_value=source),
                    patch("run.command", side_effect=compile_adapter),
                ):
                    executable, evidence = build(args, argparse.ArgumentParser())
                self.assertEqual(executable, rust)
                self.assertEqual(evidence["executables"]["kiyosi"], fingerprint(rust))
                self.assertEqual(evidence["source"], source)
            for name in ("quantlib", "custom-quantlib"):
                binary = root / name
                recorded = json.loads(build_evidence_path(binary).read_text())
                self.assertEqual(recorded["source"]["revision"], name)
                self.assertEqual(
                    recorded["executables"]["quantlib"], fingerprint(binary)
                )

    def test_failed_link_preserves_existing_quantlib_adapter_and_record(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rust = root / "target/release/quantlib_bench"
            rust.parent.mkdir(parents=True)
            rust.write_bytes(b"Rust adapter")
            binary = root / "quantlib_bench"
            binary.write_bytes(b"working adapter")
            record = build_evidence_path(binary)
            record.write_bytes(b"previous build evidence")
            args = SimpleNamespace(
                quantlib_config="quantlib-config",
                cxx="c++",
                cxxflags="",
                cases=root / "cases",
                references=root / "references",
                report=root / "report.json",
                quantlib_executable=binary,
            )

            def fail_link(argv):
                if "-o" in argv:
                    output = Path(argv[argv.index("-o") + 1])
                    output.write_bytes(b"partial executable")
                    output.unlink()
                    raise RuntimeError("linker failed")
                return (
                    "1.44"
                    if argv[0] == "quantlib-config" and "--version" in argv
                    else ""
                )

            with (
                patch("run.HERE", root),
                patch("run.cargo_rust_executable", return_value=rust),
                patch("run.build_rust", return_value=(rust, ["cargo"])),
                patch("run.source_state", return_value={}),
                patch("run.command", side_effect=fail_link),
                self.assertRaisesRegex(RuntimeError, "linker failed"),
            ):
                build(args, argparse.ArgumentParser())

            self.assertEqual(binary.read_bytes(), b"working adapter")
            self.assertEqual(record.read_bytes(), b"previous build evidence")
            self.assertEqual(set(root.iterdir()), {root / "target", binary, record})

    def test_early_failure_preserves_target_specific_cargo_executable(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory)
            actual = target / "x86_64-unknown-linux-gnu/release/quantlib_bench"
            actual.parent.mkdir(parents=True)
            actual.write_bytes(b"Rust adapter")
            alias = target / actual.name
            alias.hardlink_to(actual)
            predicted = target / "release/quantlib_bench"
            for report in (actual, alias):
                with (
                    patch("run.cargo_rust_executable", return_value=predicted),
                    patch("sys.stderr", new_callable=io.StringIO) as stderr,
                    self.assertRaises(SystemExit) as error,
                ):
                    run.main(["--report", str(report), "--target-ms", "0"])
                self.assertEqual(error.exception.code, 2)
                self.assertIn("overlaps --rust-executable", stderr.getvalue())
                self.assertEqual(report.read_bytes(), b"Rust adapter")

    def test_target_specific_cargo_build_preserves_existing_report(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            target = root / "target"
            predicted = target / "release/quantlib_bench"
            actual = target / "x86_64-unknown-linux-gnu/release/quantlib_bench"
            actual.parent.mkdir(parents=True)
            original = b'{"status": "passed"}\n'
            actual.write_bytes(original)
            args = SimpleNamespace(
                quantlib_config="quantlib-config",
                cxx="c++",
                cxxflags="",
                cases=root / "cases",
                references=root / "references",
                report=actual,
                quantlib_executable=root / "quantlib",
            )

            def compile_rust():
                actual.write_bytes(b"Rust adapter")
                return actual, ["cargo"]

            with (
                patch("run.cargo_rust_executable", return_value=predicted),
                patch("run.build_rust", side_effect=compile_rust) as cargo,
                patch("run.source_state", return_value={}),
                patch("run.command", return_value="1.44"),
                patch("sys.stderr", new_callable=io.StringIO) as stderr,
                self.assertRaises(SystemExit) as error,
            ):
                build(args, argparse.ArgumentParser())
            self.assertEqual(error.exception.code, 2)
            self.assertEqual(actual.read_bytes(), original)
            self.assertIn("overlaps --report", stderr.getvalue())
            cargo.assert_not_called()

    def test_build_rejects_contention_on_either_output_directory(self):
        import fcntl

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cargo_target = root / "target"
            adapters = root / "adapters"
            cargo_target.mkdir()
            adapters.mkdir()
            rust = cargo_target / "release" / "quantlib_bench"
            rust.parent.mkdir()
            rust.write_bytes(b"rust artifact")
            args = SimpleNamespace(
                quantlib_config="quantlib-config",
                cxx="c++",
                cxxflags="",
                cases=root / "cases",
                references=root / "references",
                report=root / "report.json",
                quantlib_executable=adapters / "quantlib_bench",
            )
            args.quantlib_executable.write_bytes(b"QuantLib artifact")
            with patch("run.cargo_rust_executable", return_value=rust):
                for shared in (cargo_target, adapters):
                    with self.subTest(shared=shared.name):
                        lock = os.open(shared, os.O_RDONLY)
                        try:
                            fcntl.flock(lock, fcntl.LOCK_EX)
                            with (
                                patch("run.command", return_value="1.44"),
                                patch(
                                    "run.build_rust", return_value=(rust, ["cargo"])
                                ) as cargo,
                                self.assertRaisesRegex(RuntimeError, "benchmark build"),
                            ):
                                build(args, argparse.ArgumentParser())
                            cargo.assert_not_called()
                            self.assertFalse(
                                build_evidence_path(args.quantlib_executable).exists()
                            )
                        finally:
                            os.close(lock)

    def test_build_report_rejects_replaced_artifact_before_pricing(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rust = root / "kiyosi"
            quantlib = root / "quantlib"
            report = root / "report.json"
            rust.write_bytes(b"rust artifact")
            quantlib.write_bytes(b"first build")
            evidence = {
                "executables": {
                    "kiyosi": fingerprint(rust),
                    "quantlib": fingerprint(quantlib),
                }
            }

            def replaced_build(*_args):
                quantlib.write_bytes(b"second build")
                return rust, evidence

            with (
                patch("run.cargo_rust_executable", return_value=rust),
                patch("run.build", side_effect=replaced_build),
                patch("run.command", return_value="fixture"),
                patch("sys.stderr", new_callable=io.StringIO),
                patch("sys.stdout", new_callable=io.StringIO),
            ):
                status = run.main(
                    [
                        "--case",
                        "european-bsm-atm-call",
                        "--quantlib-executable",
                        str(quantlib),
                        "--validate-only",
                        "--report",
                        str(report),
                    ]
                )
            self.assertEqual(status, 1)
            data = json.loads(report.read_text())
            self.assertIn("changed after the benchmark build", data["error"])
            self.assertEqual(data["cases"][0]["status"], "prerequisite_failed")
            self.assertEqual(data["cases"][0]["backends"], {})

    def test_prebuilt_adapter_uses_configured_cargo_target_directory(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "custom-target"
            with (
                patch("run.shutil.which", return_value="/tools/cargo"),
                patch(
                    "run.command",
                    return_value=json.dumps({"target_directory": str(target)}),
                ) as cargo,
            ):
                self.assertEqual(
                    prebuilt_rust_executable({}), target / "release/quantlib_bench"
                )
            self.assertEqual(cargo.call_args.args[0][:2], ["cargo", "metadata"])

    def test_missing_recorded_adapter_falls_back_to_configured_target(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            target = root / "new-target"
            old = root / "old-target/release/quantlib_bench"
            executable = target / "release/quantlib_bench"
            executable.parent.mkdir(parents=True)
            executable.touch()
            evidence = {"executables": {"kiyosi": {"path": str(old)}}}
            with (
                patch("run.shutil.which", return_value="/tools/cargo"),
                patch(
                    "run.command",
                    return_value=json.dumps({"target_directory": str(target)}),
                ),
            ):
                self.assertEqual(prebuilt_rust_executable(evidence), executable)

    def test_prebuilt_adapter_requires_both_artifact_fingerprints_to_match(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rust = root / "recorded-rust"
            quantlib = root / "custom-quantlib"
            executables = {"kiyosi": rust, "quantlib": quantlib}
            for path in executables.values():
                path.write_bytes(b"original artifact")
            evidence = {
                "executables": {
                    backend: fingerprint(path) for backend, path in executables.items()
                }
            }
            build_evidence_path(quantlib).write_text(json.dumps(evidence))
            target = root / "configured-target"
            with (
                patch("run.shutil.which", return_value="/tools/cargo"),
                patch(
                    "run.command",
                    return_value=json.dumps({"target_directory": str(target)}),
                ) as cargo,
            ):
                self.assertEqual(
                    prebuilt_rust_executable(quantlib_executable=quantlib), rust
                )
                cargo.assert_not_called()
                for backend, path in executables.items():
                    with self.subTest(backend=backend):
                        path.write_bytes(b"replacement artifact")
                        self.assertEqual(
                            prebuilt_rust_executable(quantlib_executable=quantlib),
                            target / "release/quantlib_bench",
                        )
                        path.write_bytes(b"original artifact")

    def test_missing_native_executable_writes_failed_report(self):
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory) / "report.json"
            missing = Path(directory) / "absent"
            result = subprocess.run(
                [
                    sys.executable,
                    str(RUNNER),
                    "--no-build",
                    "--rust-executable",
                    str(missing),
                    "--report",
                    str(report),
                ],
                text=True,
                capture_output=True,
                check=False,
                timeout=600,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            data = json.loads(report.read_text())
            self.assertEqual(data["status"], "failed")
            self.assertEqual(data["error"], f"missing executable: {missing.resolve()}")
            self.assertEqual(len(data["cases"]), 67)
            self.assertTrue(
                all(row["status"] == "prerequisite_failed" for row in data["cases"])
            )

    def test_missing_build_prerequisite_keeps_complete_case_inventory(self):
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory) / "report.json"
            result = subprocess.run(
                [
                    sys.executable,
                    str(RUNNER),
                    "--quantlib-config",
                    str(Path(directory) / "absent"),
                    "--report",
                    str(report),
                ],
                capture_output=True,
                text=True,
                check=False,
                timeout=600,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            data = json.loads(report.read_text())
            self.assertEqual(len(data["cases"]), 67)
            self.assertTrue(
                all(row["status"] == "prerequisite_failed" for row in data["cases"])
            )
            self.assertTrue(all(row["ratio"] is None for row in data["cases"]))
            self.assertIn("missing executable", data["error"])

    def test_report_path_must_stay_outside_manifest_inputs(self):
        for argument in ("--cases", "--references"):
            for mode in ("same-file", "new-fragment", "linked-fragment"):
                with self.subTest(argument=argument, mode=mode):
                    directory = self.enterContext(tempfile.TemporaryDirectory())
                    root = Path(directory)
                    fragments = root / "inputs"
                    fragments.mkdir()
                    manifest = root / "manifest.json"
                    original = b'{"schema_version": 1, "cases": [{"id": "fixture"}]}\n'
                    manifest.write_bytes(original)
                    if mode == "same-file":
                        source, report = manifest, manifest
                    else:
                        source = fragments
                        (fragments / "manifest.json").symlink_to(manifest)
                        report = (
                            fragments / "report.json"
                            if mode == "new-fragment"
                            else manifest
                        )
                    result = subprocess.run(
                        [
                            sys.executable,
                            str(RUNNER),
                            argument,
                            str(source),
                            "--report",
                            str(report),
                            "--no-build",
                            "--rust-executable",
                            str(root / "absent"),
                        ],
                        text=True,
                        capture_output=True,
                        check=False,
                        timeout=30,
                    )
                    self.assertEqual(manifest.read_bytes(), original)
                    if mode == "new-fragment":
                        self.assertFalse(report.exists())
                    self.assertEqual(result.returncode, 2, result.stderr)
                    self.assertIn(f"--report overlaps {argument}", result.stderr)

    def test_report_cannot_replace_native_artifacts(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rust, quantlib = root / "rust", root / "quantlib"
            rust.write_bytes(b"Rust adapter")
            quantlib.write_bytes(b"QuantLib adapter")
            record = build_evidence_path(quantlib)
            record.write_text(
                json.dumps(
                    {
                        "executables": {
                            "kiyosi": fingerprint(rust),
                            "quantlib": fingerprint(quantlib),
                        }
                    }
                )
            )
            for artifact, name in (
                (rust, "rust-executable"),
                (quantlib, "quantlib-executable"),
                (record, "build-record"),
            ):
                with self.subTest(artifact=name):
                    original = artifact.read_bytes()
                    result = subprocess.run(
                        [
                            sys.executable,
                            str(RUNNER),
                            "--no-build",
                            "--quantlib-executable",
                            str(quantlib),
                            "--report",
                            str(artifact),
                        ],
                        text=True,
                        capture_output=True,
                        check=False,
                        timeout=30,
                    )
                    self.assertEqual(result.returncode, 2, result.stderr)
                    self.assertIn(f"--report overlaps --{name}", result.stderr)
                    self.assertEqual(artifact.read_bytes(), original)


class NativeRustTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.executable, _ = build_rust(timeout=600)

    def test_fresh_native_batches_match_independent_bsm_reference(self):
        result = subprocess.run(
            [
                str(self.executable),
                "family=european_bsm",
                "iterations=100",
                "option=call",
                "valuation=2025-01-01",
                "expiry=2026-01-01",
                "spot=100",
                "strike=100",
                "rate=0.05",
                "dividend=0.02",
                "volatility=0.2",
            ],
            text=True,
            capture_output=True,
            check=True,
            timeout=120,
        )
        data = json.loads(result.stdout)
        self.assertAlmostEqual(data["price"], 9.227005508154036, places=11)
        self.assertEqual(data["iterations"], 100)
        self.assertEqual(data["warmup_iterations"], 3)
        self.assertGreater(data["elapsed_ns"], 0)

    def test_bsm_benchmarks_reject_zero_volatility(self):
        for suite in (
            "european",
            "barriers",
            "numerical",
            "monte_carlo",
            "american_monte_carlo",
            "fd_bsm",
            "digitals_asian",
            "greeks",
        ):
            cases = run.load_entries(run.HERE / f"cases/{suite}.json")
            for case in cases.values():
                with self.subTest(case=case["id"]):
                    case["inputs"]["volatility"] = 0
                    with self.assertRaisesRegex(RuntimeError, "volatility required"):
                        run.native(self.executable, case, "kiyosi", 1, warmup=False)

    def test_unknown_native_family_is_rejected(self):
        result = subprocess.run(
            [str(self.executable), "family=unknown", "iterations=1"],
            text=True,
            capture_output=True,
            check=False,
            timeout=120,
        )
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("unknown", result.stderr)

    def test_native_json_preserves_small_prices(self):
        result = command(
            [
                str(self.executable),
                "family=european_bsm",
                "iterations=1",
                "skip_warmup=true",
                "option=call",
                "valuation=2025-01-01",
                "expiry=2026-01-01",
                "spot=1e-18",
                "strike=1e-18",
                "rate=0",
                "dividend=0",
                "volatility=0.2",
            ],
            timeout=120,
        )
        expected = 7.965567455405801e-20
        data = json.loads(result)
        self.assertAlmostEqual(data["price"] / expected, 1.0, places=14)
        self.assertEqual(data["warmup_iterations"], 0)


class ReportWriteTests(unittest.TestCase):
    REFERENCE_GENERATORS = (
        (
            generate_european_references,
            "european.json",
            "european-bsm-atm-call",
            "price",
        ),
        (
            generate_digitals_asian_references,
            "digitals_asian.json",
            "digital-bsm-cash-call",
            "price",
        ),
        (
            generate_barrier_references,
            "barriers.json",
            "barrier-down-out-call-rebate",
            "reference",
        ),
        (
            generate_fd_references,
            "fd_bsm.json",
            "fd-bsm-european-call",
            "analytic",
        ),
        (
            generate_mc_references,
            "monte_carlo.json",
            "mc-european-call",
            "price",
        ),
    )

    def setUp(self):
        directory = self.enterContext(tempfile.TemporaryDirectory())
        self.path = Path(directory) / "report.json"
        self.previous = b'{"status": "previous"}\n'
        self.path.write_bytes(self.previous)
        self.report = {"status": "passed", "cases": [{"id": "test_case"}]}

    def assert_report_unchanged(self):
        self.assertEqual(self.path.read_bytes(), self.previous)
        self.assertEqual(list(self.path.parent.iterdir()), [self.path])

    def test_benchmark_preserves_a_report_published_during_the_run(self):
        args = [
            "--no-build",
            "--rust-executable",
            str(self.path.parent / "absent"),
            "--report",
            str(self.path),
        ]
        with (
            patch.object(
                run, "table", side_effect=lambda _: write_report(self.path, self.report)
            ),
            patch("sys.stderr", new_callable=io.StringIO) as errors,
        ):
            self.assertEqual(run.main(args), 1)
        self.assertEqual(json.loads(self.path.read_text()), self.report)
        self.assertIn("benchmark input changed", errors.getvalue())

    def test_benchmark_rejects_changed_cases_references_and_file_lists(self):
        for changed in ("cases.json", "refs/input.json", "refs/new.json"):
            with self.subTest(changed=changed), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                cases = root / "cases.json"
                refs = root / "refs"
                refs.mkdir()
                manifest = '{"schema_version": 1, "cases": [{"id": "fixture"}]}'
                cases.write_text(manifest)
                (refs / "input.json").write_text(manifest)
                args = [
                    "--no-build",
                    "--rust-executable",
                    str(root / "absent"),
                    "--cases",
                    str(cases),
                    "--references",
                    str(refs),
                    "--case",
                    "fixture",
                    "--report",
                    str(self.path),
                ]
                with (
                    patch.object(
                        run,
                        "table",
                        side_effect=lambda _, path=root / changed: path.write_text(
                            "{}"
                        ),
                    ),
                    patch("sys.stderr", new_callable=io.StringIO) as errors,
                ):
                    self.assertEqual(run.main(args), 1)
                self.assertIn("benchmark input changed", errors.getvalue())
                self.assert_report_unchanged()

    def test_fd_comparison_preserves_report_when_inputs_change(self):
        dump = json.dump
        for changed_file in (
            "calibration/fd_accuracy.json",
            "cases/fd_local_vol.json",
            "references/fd_local_vol.json",
            "updated",
        ):
            with self.subTest(file=changed_file), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                for directory in ("cases", "references"):
                    (root / directory).mkdir()
                    for family in ("fd_bsm", "fd_local_vol"):
                        relative = Path(directory) / f"{family}.json"
                        (root / relative).write_bytes(
                            (run.HERE / relative).read_bytes()
                        )
                report = root / "calibration/fd_accuracy.json"
                report.parent.mkdir()
                report.write_bytes(self.previous)
                baseline, updated = root / "baseline", root / "updated"
                baseline.write_bytes(b"baseline")
                updated.write_bytes(b"updated")
                changed = root / changed_file
                edited = b'{"concurrent_update": true}\n'
                measurement = {
                    "status": "passed",
                    "sample_order": [list(run.BACKENDS)],
                    "backends": {
                        name: {
                            "timing": {"median_ns": 100},
                            "accuracy": {"absolute_error": error},
                        }
                        for name, error in zip(run.BACKENDS, (0.01, 0.001))
                    },
                }

                def stage(document, stream, *, path=changed, content=edited, **kwargs):
                    dump(document, stream, **kwargs)
                    path.write_bytes(content)

                expected = (
                    "native executables changed"
                    if changed == updated
                    else "input changed"
                )
                with (
                    patch.object(compare_fd_accuracy, "HERE", root),
                    patch("os.sched_getaffinity", return_value={0}),
                    patch("os.sched_setaffinity"),
                    patch(
                        "run.command",
                        return_value=json.dumps(
                            {"library": "kiyosi", "version": "1.0", "families": []}
                        ),
                    ),
                    patch("run.measure", return_value=measurement),
                    patch("run.json.dump", side_effect=stage),
                    patch("builtins.print"),
                    self.assertRaisesRegex(RuntimeError, expected),
                ):
                    compare_fd_accuracy.main(
                        [
                            "--baseline-executable",
                            str(baseline),
                            "--updated-executable",
                            str(updated),
                        ]
                    )
                self.assertEqual(changed.read_bytes(), edited)
                self.assertEqual(
                    report.read_bytes(), edited if changed == report else self.previous
                )
                self.assertEqual(list(report.parent.iterdir()), [report])

    def write_shared_american_evidence(self, root):
        write_report(
            root / "references/numerical.json",
            {
                "schema_version": 1,
                "cases": [
                    {
                        "id": "crr-bsm-american-put",
                        "value": 7.0,
                        "uncertainty": 0.0001,
                        "provenance": {
                            "family": "crr_vanilla",
                            "inputs": calibrate_numerical.AMERICAN_PROBE_INPUTS,
                            "evidence": {
                                "quantlib_first_order_time_extrapolation": 7.0,
                                "kiyosi_source": "fixture",
                            },
                        },
                    }
                ],
            },
        )

    def test_american_reference_checks_both_time_refinements(self):
        root = self.path.parent
        quantlib = root / "quantlib-probe"
        rust = root / "rust-probe"
        quantlib.write_bytes(b"QuantLib probe")
        rust.write_bytes(b"Kiyosi probe")

        def time_prices(change):
            return [6.66 - 2 * change, 6.66 - change]

        for unconverged in ("quantlib", "kiyosi", None):
            with self.subTest(unconverged=unconverged):
                ql_prices = [6.4] * 3 + time_prices(
                    0.1 if unconverged == "quantlib" else 2e-5
                )
                rust_prices = [6.4] * 3 + time_prices(
                    0.1 if unconverged == "kiyosi" else 2e-5
                )
                rust_prices += [rust_prices[-1]] * 2
                prices_by_probe = {str(quantlib): ql_prices, str(rust): rust_prices}

                def command(argv, *, prices_by_probe=prices_by_probe):
                    if argv[-1] == "--version":
                        return "1.44"
                    prices = prices_by_probe.get(argv[0], [])
                    return "\n".join(json.dumps({"price": value}) for value in prices)

                with patch.multiple(
                    calibrate_numerical,
                    ROOT=root,
                    HERE=root,
                    command=command,
                    build_rust=lambda *_: (rust, []),
                ):
                    if unconverged is None:
                        value, evidence = calibrate_numerical.american_reference(
                            quantlib
                        )
                        self.assertAlmostEqual(value, 6.66)
                        for backend in run.BACKENDS:
                            self.assertAlmostEqual(
                                evidence[f"{backend}_last_time_delta"], 2e-5
                            )
                    else:
                        with self.assertRaisesRegex(
                            ValueError, f"{unconverged}_last_time_delta"
                        ):
                            calibrate_numerical.american_reference(quantlib)

    def test_fixed_american_reference_rejects_changed_calibration_inputs(self):
        case = {
            "id": "crr-bsm-american-put",
            "inputs": {**calibrate_numerical.AMERICAN_PROBE_INPUTS, "strike": 101},
        }
        root = self.path.parent
        write_report(
            root / "cases/numerical.json", {"schema_version": 1, "cases": [case]}
        )
        with (
            patch.object(calibrate_numerical, "HERE", root),
            patch.object(calibrate_numerical, "american_reference") as probe,
            self.assertRaisesRegex(ValueError, "reference inputs differ"),
        ):
            calibrate_numerical.calibrate(self.path)
        probe.assert_not_called()

    def test_partial_report_write_preserves_existing_report(self):
        def partial_write(_report, stream, **_kwargs):
            stream.write('{"status":')
            stream.flush()
            raise OSError("partial report write")

        with (
            patch("run.json.dump", side_effect=partial_write),
            self.assertRaisesRegex(OSError, "partial report write"),
        ):
            write_report(self.path, self.report)
        self.assert_report_unchanged()

    def test_failed_report_replace_preserves_existing_report(self):
        def fail_replace(source, destination):
            self.assertEqual(source.parent, self.path.parent)
            self.assertNotEqual(source, self.path)
            self.assertEqual(destination, self.path)
            self.assertEqual(
                json.loads(source.read_text(encoding="utf-8")), self.report
            )
            raise PermissionError("report replace denied")

        with (
            patch.object(Path, "replace", autospec=True, side_effect=fail_replace),
            self.assertRaisesRegex(PermissionError, "report replace denied"),
        ):
            write_report(self.path, self.report)
        self.assert_report_unchanged()

    def test_guarded_publication_excludes_second_writer_until_replacement(self):
        replace = Path.replace
        snapshots = {self.path: self.previous}
        competing = {"status": "competing"}

        def check_snapshot():
            run.check_file_snapshots(snapshots, "reference")

        def replace_with_competing_writer(source, destination):
            with (
                patch.object(Path, "replace", replace),
                self.assertRaisesRegex(RuntimeError, "another report publication"),
            ):
                write_report(destination, competing, before_publish=check_snapshot)
            replace(source, destination)

        with patch.object(
            Path, "replace", autospec=True, side_effect=replace_with_competing_writer
        ):
            write_report(self.path, self.report, before_publish=check_snapshot)
        with self.assertRaisesRegex(RuntimeError, "reference input changed"):
            write_report(self.path, competing, before_publish=check_snapshot)

        self.assertEqual(json.loads(self.path.read_text(encoding="utf-8")), self.report)
        self.assertEqual(list(self.path.parent.iterdir()), [self.path])

    @unittest.skipUnless(
        os.name == "posix", "creating symlinks requires POSIX permissions"
    )
    def test_report_write_updates_symlink_target(self):
        target = self.path.parent / "reports" / "current.json"
        target.parent.mkdir()
        self.path.rename(target)
        self.path.symlink_to(target.relative_to(self.path.parent))

        write_report(self.path, self.report)

        self.assertTrue(self.path.is_symlink())
        self.assertEqual(json.loads(target.read_text(encoding="utf-8")), self.report)
        self.assertEqual(list(target.parent.iterdir()), [target])

    @unittest.skipUnless(os.name == "posix", "POSIX permission bits")
    def test_replacing_report_preserves_existing_permissions(self):
        self.path.chmod(0o644)

        write_report(self.path, self.report)

        self.assertEqual(stat.S_IMODE(self.path.stat().st_mode), 0o644)
        self.assertEqual(json.loads(self.path.read_text(encoding="utf-8")), self.report)

    def test_partial_reference_write_preserves_existing_fixture(self):
        root = self.path.parent
        manifest = root / "cases/monte_carlo.json"
        case = run.load_entries(run.HERE / "cases/monte_carlo.json")["mc-european-call"]
        write_report(manifest, {"schema_version": 1, "cases": [case]})
        output = root / "references/monte_carlo.json"
        output.parent.mkdir()
        output.write_bytes(self.previous)

        def partial_write(_report, stream, **_kwargs):
            stream.write('{"schema_version":')
            stream.flush()
            raise OSError("partial reference write")

        with (
            patch.object(generate_mc_references, "HERE", root),
            patch("run.json.dump", side_effect=partial_write),
            self.assertRaisesRegex(OSError, "partial reference write"),
        ):
            generate_mc_references.main()

        self.assertEqual(output.read_bytes(), self.previous)
        self.assertEqual(list(output.parent.iterdir()), [output])

    def test_generators_preserve_references_when_price_validation_fails(self):
        root = self.path.parent
        for generator, file, case_id, price in (
            (generate_european_references, "european.json", "european-bsm-atm-call", "price"),
            (generate_fd_references, "fd_bsm.json", "fd-bsm-european-call", "vanilla_price"),
            (generate_mc_references, "monte_carlo.json", "mc-european-call", "price"),
        ):
            case = run.load_entries(run.HERE / "cases" / file)[case_id]
            write_report(root / "cases" / file, {"schema_version": 1, "cases": [case]})
            output = root / "references" / file
            output.parent.mkdir(exist_ok=True)
            output.write_bytes(self.previous)
            for fine, message in [
                (Decimal(-1), "invalid reference price"),
                (Decimal(2), "precision disagreement"),
            ]:
                with self.subTest(generator=generator.__name__, message=message):
                    with (
                        patch.object(generator, "HERE", root),
                        patch.object(generator, price, side_effect=[Decimal(1), fine]),
                        self.assertRaisesRegex(ValueError, f"{case_id}: {message}"),
                    ):
                        generator.main()
                    self.assertEqual(output.read_bytes(), self.previous)

    def test_invalid_bsm_inputs_preserve_references(self):
        root = self.path.parent
        for generator, file, case_id, _ in self.REFERENCE_GENERATORS:
            case = run.load_entries(run.HERE / "cases" / file)[case_id]
            output = root / "references" / file
            output.parent.mkdir(exist_ok=True)
            output.write_bytes(self.previous)
            for field, value in (
                ("rate", "Infinity"),
                ("dividend", "-Infinity"),
                ("volatility", -0.2),
                ("volatility", 0),
                ("spot", 0),
                ("strike", 0),
                ("expiry", case["inputs"]["valuation"]),
            ):
                with self.subTest(case=case_id, field=field, value=value):
                    invalid = case | {"inputs": case["inputs"] | {field: value}}
                    write_report(
                        root / "cases" / file, {"schema_version": 1, "cases": [invalid]}
                    )
                    with patch.object(generator, "HERE", root), self.assertRaises(ValueError):
                        generator.main()
                    self.assertEqual(output.read_bytes(), self.previous)

    def test_invalid_payoffs_and_barriers_preserve_references(self):
        root = self.path.parent
        for case_id, field, value in (
            ("digital-bsm-cash-call", "cash", 0),
            ("barrier-down-out-call-rebate", "barrier", 100),
            ("barrier-down-out-call-rebate", "rebate", -1),
            ("touch-up-in-cash-hit", "spot", 130),
            ("binary-down-out-cash-call", "payout", 0),
            ("double-touch-in-cash-expiry", "payout", -1),
            ("double-touch-in-cash-expiry", "upper", 100),
            ("double-barrier-out-call", "lower", 0),
            ("double-barrier-out-call", "strike", 120),
        ):
            with self.subTest(case=case_id, field=field):
                generator, file = generate_barrier_references, "barriers.json"
                if case_id.startswith("digital-"):
                    generator, file = generate_digitals_asian_references, "digitals_asian.json"
                case = run.load_entries(run.HERE / "cases" / file)[case_id]
                case["inputs"][field] = value
                write_report(root / "cases" / file, {"schema_version": 1, "cases": [case]})
                output = root / "references" / file
                output.parent.mkdir(exist_ok=True)
                output.write_bytes(self.previous)
                with patch.object(generator, "HERE", root), self.assertRaises(ValueError):
                    generator.main()
                self.assertEqual(output.read_bytes(), self.previous)

    def test_reference_generator_preserves_destination_when_budget_is_exceeded(self):
        root = self.path.parent
        filename = "european.json"
        case_id = "european-bsm-atm-call"
        manifest = root / "cases" / filename
        output = root / "references" / filename
        case = run.load_entries(run.HERE / "cases" / filename)[case_id]
        with patch.object(generate_european_references, "HERE", root):
            write_report(manifest, {"schema_version": 1, "cases": [case]})
            generate_european_references.main()
            previous = output.read_bytes()
            case["error_budget"] = 1e-13
            write_report(manifest, {"schema_version": 1, "cases": [case]})
            with self.assertRaisesRegex(ValueError, "uncertainty must be <= 10%"):
                generate_european_references.main()
        self.assertEqual(output.read_bytes(), previous)

    def test_reference_generators_reject_duplicate_cases_before_pricing(self):
        root = self.path.parent
        for generator, file, case_id, pricing_function in self.REFERENCE_GENERATORS:
            with self.subTest(file=file):
                case = run.load_entries(run.HERE / "cases" / file)[case_id]
                write_report(
                    root / "cases" / file,
                    {"schema_version": 1, "cases": [case, case]},
                )
                output = root / "references" / file
                output.parent.mkdir(exist_ok=True)
                output.write_bytes(self.previous)
                with (
                    patch.object(generator, "HERE", root),
                    patch.object(generator, pricing_function) as price,
                    self.assertRaisesRegex(ValueError, "duplicate case"),
                ):
                    generator.main()
                price.assert_not_called()
                self.assertEqual(output.read_bytes(), self.previous)

    def test_reference_generators_preserve_concurrent_edits(self):
        edit = b'{"schema_version": 1, "cases": []}\n'
        for generator, file, case_id, pricing_function in self.REFERENCE_GENERATORS:
            case = run.load_entries(run.HERE / "cases" / file)[case_id]
            for changed in ("manifest", "destination"):
                with (
                    self.subTest(generator=generator.__name__, changed=changed),
                    tempfile.TemporaryDirectory() as directory,
                ):
                    root = Path(directory)
                    manifest = root / "cases" / file
                    output = root / "references" / file
                    write_report(manifest, {"schema_version": 1, "cases": [case]})
                    original = manifest.read_bytes()
                    output.parent.mkdir()
                    output.write_bytes(self.previous)
                    target = manifest if changed == "manifest" else output
                    price = getattr(generator, pricing_function)

                    def edit_during_pricing(*args, target=target, price=price, **kwargs):
                        target.write_bytes(edit)
                        return price(*args, **kwargs)

                    with (
                        patch.object(generator, "HERE", root),
                        patch.object(
                            generator, pricing_function, side_effect=edit_during_pricing
                        ),
                        self.assertRaisesRegex(RuntimeError, "reference input changed"),
                    ):
                        generator.main()

                    self.assertEqual(
                        manifest.read_bytes(),
                        edit if changed == "manifest" else original,
                    )
                    self.assertEqual(
                        output.read_bytes(),
                        edit if changed == "destination" else self.previous,
                    )

    def test_fd_generator_uses_the_shared_american_value_and_uncertainty(self):
        root = self.path.parent
        file = "cases/fd_bsm.json"
        case = run.load_entries(run.HERE / file)["fd-bsm-american-put"]
        write_report(root / file, {"schema_version": 1, "cases": [case]})
        self.write_shared_american_evidence(root)
        output = root / "references/fd_bsm.json"
        with patch.object(generate_fd_references, "HERE", root):
            generate_fd_references.main()
            reference = run.load_entries(output)[case["id"]]
            self.assertEqual(run.reference_values(reference), (7.0, 0.0001))
            previous = output.read_bytes()
            source = root / calibrate_numerical.NUMERICAL_REFERENCE
            bundle = json.loads(source.read_bytes())
            bundle["cases"][0]["value"] = 8.0
            write_report(source, bundle)
            with self.assertRaisesRegex(ValueError, "differs from extrapolation"):
                generate_fd_references.main()
            self.assertEqual(output.read_bytes(), previous)

    def test_fd_generator_preserves_references_when_american_evidence_changes(self):
        root = self.path.parent
        manifest = root / "cases/fd_bsm.json"
        manifest.parent.mkdir()
        manifest.write_bytes((run.HERE / "cases/fd_bsm.json").read_bytes())
        evidence = root / calibrate_numerical.NUMERICAL_REFERENCE
        evidence.parent.mkdir()
        evidence.write_bytes(
            (run.HERE / calibrate_numerical.NUMERICAL_REFERENCE).read_bytes()
        )
        output = root / "references/fd_bsm.json"
        output.write_bytes(self.previous)
        load_evidence = generate_fd_references.load_american_reference
        edit = evidence.read_bytes() + b"\n"

        def edit_during_pricing(*args, **kwargs):
            evidence.write_bytes(edit)
            return load_evidence(*args, **kwargs)

        with (
            patch.object(generate_fd_references, "HERE", root),
            patch.object(
                generate_fd_references,
                "load_american_reference",
                side_effect=edit_during_pricing,
            ),
            self.assertRaisesRegex(RuntimeError, "reference input changed"),
        ):
            generate_fd_references.main()

        self.assertEqual(evidence.read_bytes(), edit)
        self.assertEqual(output.read_bytes(), self.previous)

    def test_failed_calibration_replace_preserves_destination(self):
        replace = Path.replace
        for script, family, output_name in (
            (calibrate_fd, "fd_bsm", "calibration/fd_bsm.json"),
            (calibrate_heston, "heston", "cases/heston.json"),
        ):
            with self.subTest(output=output_name), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                output = root / output_name
                output.parent.mkdir(exist_ok=True)
                output.write_bytes(self.previous)
                for directory in ("cases", "references"):
                    path = root / directory / f"{family}.json"
                    if path != output:
                        write_report(path, {"schema_version": 1, "cases": []})
                rust = root / "build/rust-bench"
                rust.parent.mkdir()
                for name in ("rust-bench", "quantlib_bench", "heston_reference"):
                    rust.with_name(name).write_text(name)
                previous_entries = set(root.rglob("*"))

                def fail_one_replace(source, destination, failing_path=output):
                    if destination == failing_path:
                        raise OSError("calibration replace failed")
                    return replace(source, destination)

                with (
                    patch.object(script, "HERE", root),
                    patch("run.load_entries", return_value={}),
                    patch("run.native_libraries"),
                    patch("run.prebuilt_rust_executable", return_value=rust),
                    patch.object(
                        Path, "replace", autospec=True, side_effect=fail_one_replace
                    ),
                    self.assertRaisesRegex(OSError, "calibration replace failed"),
                ):
                    script.main()

                self.assertEqual(output.read_bytes(), self.previous)
                self.assertEqual(set(root.rglob("*")), previous_entries)

    def calibration_fixture(self, root, script):
        family, case_id = {
            calibrate_fd: ("fd_bsm", "fd-bsm-european-call"),
            calibrate_local_vol: ("fd_local_vol", "fd-local-vol-asset-digital-put"),
            calibrate_monte_carlo: ("monte_carlo", "mc-european-call"),
        }[script]
        case = run.load_entries(run.HERE / f"cases/{family}.json")[case_id]
        reference = run.load_entries(run.HERE / f"references/{family}.json")[case_id]
        write_report(
            root / f"cases/{family}.json", {"schema_version": 1, "cases": [case]}
        )
        write_report(
            root / f"references/{family}.json",
            {"schema_version": 1, "cases": [reference]},
        )
        output = root / f"calibration/{family}.json"
        output.parent.mkdir()
        output.write_bytes(self.previous)
        rust = root / "build/rust-bench"
        rust.parent.mkdir()
        rust.write_text("Kiyosi adapter")
        rust.with_name("quantlib_bench").write_text("QuantLib adapter")
        return case, reference, output, rust

    def test_calibrations_preserve_concurrent_case_reference_and_report_edits(self):
        local_report = json.loads(
            (run.HERE / "calibration/fd_local_vol.json").read_text()
        )
        points = {
            point["spot"]: point["expected"] for point in local_report["surface_points"]
        }
        dump = json.dump
        sample = {
            "rmse": 0.0,
            "signed_bias": 0.0,
            "sample_stddev": 0.0,
            "max_absolute_error": 0.0,
            "passed": True,
        }
        for script in (calibrate_fd, calibrate_local_vol, calibrate_monte_carlo):
            pricing_module = (
                calibrate_monte_carlo if script is calibrate_monte_carlo else run
            )
            for directory in ("cases", "references", "calibration"):
                with (
                    self.subTest(script=script.__name__, file=directory),
                    tempfile.TemporaryDirectory() as tmp,
                ):
                    root = Path(tmp)
                    _, reference, output, rust = self.calibration_fixture(
                        root, script
                    )
                    changed = root / directory / output.name
                    edited = json.loads(changed.read_bytes())
                    edited["concurrent_update"] = True
                    edited = json.dumps(edited).encode()

                    def price(
                        _executable,
                        probe,
                        backend,
                        _iterations,
                        *,
                        value=reference["value"],
                    ):
                        if probe["id"] == "surface":
                            return {"price": points[probe["inputs"]["query_spot"]]}
                        return {
                            "price": value
                            + (probe["profiles"][backend].get("space") == 10)
                        }

                    def stage(
                        report, stream, *, path=changed, document=edited, **kwargs
                    ):
                        dump(report, stream, **kwargs)
                        path.write_bytes(document)

                    with (
                        patch.object(script, "HERE", root),
                        patch("run.prebuilt_rust_executable", return_value=rust),
                        patch.object(pricing_module, "native", side_effect=price),
                        patch("run.native_libraries", return_value=MC_LIBRARIES),
                        patch.object(
                            calibrate_monte_carlo, "seed_ensemble", return_value=sample
                        ),
                        patch("run.json.dump", side_effect=stage),
                        patch("builtins.print"),
                        self.assertRaisesRegex(RuntimeError, "input changed"),
                    ):
                        script.main()
                    self.assertEqual(changed.read_bytes(), edited)
                    if changed != output:
                        self.assertEqual(output.read_bytes(), self.previous)
                    self.assertEqual(list(output.parent.iterdir()), [output])

    def test_fd_calibration_accuracy_failures_preserve_reports(self):
        local_report = json.loads(
            (run.HERE / "calibration/fd_local_vol.json").read_text()
        )
        points = {
            point["spot"]: point["expected"] for point in local_report["surface_points"]
        }
        checks = (
            (calibrate_fd, "selected", "selected FD profile exceeds"),
            (calibrate_local_vol, "selected", "selected FD profile exceeds"),
            (calibrate_local_vol, "surface", "surface point differs"),
            (calibrate_local_vol, "refined", "refined FD quote exceeds"),
            (calibrate_local_vol, "coarse", "coarse FD profile unexpectedly meets"),
        )
        for script, failure, message in checks:
            with (
                self.subTest(script=script.__name__, check=failure),
                tempfile.TemporaryDirectory() as tmp,
            ):
                case, reference, output, rust = self.calibration_fixture(
                    Path(tmp), script
                )

                def native(
                    _executable,
                    probe,
                    backend,
                    _iterations,
                    *,
                    failure=failure,
                    case=case,
                    reference=reference,
                ):
                    if probe["id"] == "surface":
                        price = points[probe["inputs"]["query_spot"]]
                        return {"price": price + (failure == "surface")}
                    profile = probe["profiles"][backend]
                    wrong_price = (
                        profile["space"] == 10
                        and failure != "coarse"
                        or profile == case["profiles"][backend]
                        and failure == "selected"
                        or profile["space"] == 12800
                        and failure == "refined"
                    )
                    return {"price": reference["value"] + wrong_price}

                with (
                    patch.object(script, "HERE", Path(tmp)),
                    patch("run.native_libraries"),
                    patch("run.prebuilt_rust_executable", return_value=rust),
                    patch("run.native", side_effect=native),
                    self.assertRaisesRegex(RuntimeError, message),
                ):
                    script.main()
                self.assertEqual(output.read_bytes(), self.previous)

    def test_fd_calibration_preserves_reports_when_adapters_change_during_pricing_or_staging(
        self,
    ):
        local_report = json.loads(
            (run.HERE / "calibration/fd_local_vol.json").read_text()
        )
        points = {
            point["spot"]: point["expected"] for point in local_report["surface_points"]
        }
        dump = json.dump
        for script, changed, during_staging in (
            (calibrate_fd, "quantlib", False),
            (calibrate_fd, "kiyosi", True),
            (calibrate_local_vol, "kiyosi", False),
            (calibrate_local_vol, "quantlib", True),
        ):
            with (
                self.subTest(
                    script=script.__name__, backend=changed, staging=during_staging
                ),
                tempfile.TemporaryDirectory() as tmp,
            ):
                root = Path(tmp)
                case, reference, output, rust = self.calibration_fixture(
                    root, script
                )
                adapter = (
                    rust if changed == "kiyosi" else rust.with_name("quantlib_bench")
                )

                def rebuild(target=adapter):
                    replacement = target.with_name("rebuilt")
                    replacement.write_text("Rebuilt adapter")
                    replacement.replace(target)

                def native(
                    executable,
                    probe,
                    backend,
                    _iterations,
                    *,
                    adapter=adapter,
                    case=case,
                    reference=reference,
                    during_staging=during_staging,
                    rebuild=rebuild,
                ):
                    if probe["id"] == "surface":
                        return {"price": points[probe["inputs"]["query_spot"]]}
                    profile = probe["profiles"][backend]
                    if (
                        not during_staging
                        and executable == adapter
                        and profile == case["profiles"][backend]
                    ):
                        rebuild()
                    return {"price": reference["value"] + (profile["space"] == 10)}

                def stage(report, stream, *, rebuild=rebuild, **kwargs):
                    dump(report, stream, **kwargs)
                    rebuild()

                with (
                    patch.object(script, "HERE", root),
                    patch("run.native_libraries"),
                    patch("run.prebuilt_rust_executable", return_value=rust),
                    patch("run.native", side_effect=native),
                    patch(
                        "run.json.dump", side_effect=stage if during_staging else dump
                    ),
                    patch("builtins.print"),
                    self.assertRaisesRegex(RuntimeError, "native executables changed"),
                ):
                    script.main()
                self.assertEqual(adapter.read_text(), "Rebuilt adapter")
                self.assertEqual(output.read_bytes(), self.previous)
                self.assertEqual(list(output.parent.iterdir()), [output])

    def test_heston_reference_generation_preserves_references_when_cases_change(self):
        root = self.path.parent
        cases = root / "cases/heston.json"
        original = (run.HERE / "cases/heston.json").read_bytes()
        cases.parent.mkdir()
        cases.write_bytes(original)
        references = root / "references/heston.json"
        references.parent.mkdir()
        references.write_bytes(self.previous)
        probe = root / "build/heston_reference"
        edited = json.loads(original)
        for case in edited["cases"]:
            case["inputs"]["spot"] = 105

        def command(argv):
            if argv == ["quantlib-config", "--version"]:
                return "1.44"
            if argv[0] == str(probe):
                write_report(cases, edited)
                return '{"price": 9.0}'
            return ""

        with (
            patch.object(generate_heston_references, "HERE", root),
            patch.object(run, "command", side_effect=command),
            patch("builtins.print"),
            self.assertRaisesRegex(RuntimeError, "Heston reference input changed"),
        ):
            generate_heston_references.main()

        self.assertEqual(json.loads(cases.read_bytes()), edited)
        self.assertEqual(references.read_bytes(), self.previous)

    def test_heston_reference_generation_preserves_edits_to_its_destination(self):
        root = self.path.parent
        cases = root / "cases/heston.json"
        cases.parent.mkdir()
        cases.write_bytes((run.HERE / "cases/heston.json").read_bytes())
        references = root / "references/heston.json"
        references.parent.mkdir()
        references.write_bytes(self.previous)
        probe = root / "build/heston_reference"
        edited = b'{"schema_version": 1, "cases": []}\n'

        def command(argv):
            if argv == ["quantlib-config", "--version"]:
                return "1.44"
            if argv[0] == str(probe):
                references.write_bytes(edited)
                return '{"price": 9.0}'
            return ""

        with (
            patch.object(generate_heston_references, "HERE", root),
            patch.object(run, "command", side_effect=command),
            patch("builtins.print"),
            self.assertRaisesRegex(RuntimeError, "Heston reference input changed"),
        ):
            generate_heston_references.main()

        self.assertEqual(references.read_bytes(), edited)

    def test_heston_calibration_publishes_cases_and_evidence_together(self):
        root = self.path.parent
        case_id = "heston-fd-european-call"
        case = run.load_entries(run.HERE / "cases/heston.json")[case_id]
        case["profiles"]["quantlib"]["damping_steps"] = 1
        reference = run.load_entries(run.HERE / "references/heston.json")[case_id]
        cases = root / "cases/heston.json"
        write_report(cases, {"schema_version": 1, "cases": [case]})
        write_report(
            root / "references/heston.json",
            {"schema_version": 1, "cases": [reference]},
        )
        rust = root / "build/rust-bench"
        rust.parent.mkdir()
        for name in ("rust-bench", "quantlib_bench", "heston_reference"):
            rust.with_name(name).write_text(name)
        price = reference["value"]
        mesh = {
            "price": price,
            "asset_domain": [25.0, 450.0],
            "variance_domain": [0, 0.6],
        }
        previous_entries = set(root.rglob("*"))

        with (
            patch.object(calibrate_heston, "HERE", root),
            patch("run.native_libraries"),
            patch.object(run, "prebuilt_rust_executable", return_value=rust),
            patch.object(run, "native", return_value={"price": price}),
            patch.object(run, "command", return_value=json.dumps(mesh)) as probe,
            patch("builtins.print"),
        ):
            calibrate_heston.main()

        self.assertIn("damping_steps=1", probe.call_args.args[0])
        document = json.loads(cases.read_text())
        published_case = run.load_entries(cases)[case_id]
        self.assertEqual(
            published_case["domains"]["quantlib"]["asset"], mesh["asset_domain"]
        )
        self.assertEqual(
            published_case["domains"]["quantlib"]["variance"], mesh["variance_domain"]
        )
        record = next(
            row
            for row in document["calibration"]["records"]
            if row["backend"] == "quantlib" and row["variant"] == "committed"
        )
        self.assertEqual(record["id"], case_id)
        self.assertEqual(record["automatic_mesh"], mesh)
        self.assertEqual(set(root.rglob("*")), previous_entries)

    def test_heston_calibration_rejects_reference_for_different_inputs(self):
        root = self.path.parent
        cases = root / "cases/heston.json"
        reference = root / "references/heston.json"
        write_report(
            cases,
            {"schema_version": 1, "cases": [{"id": "heston", "inputs": {"spot": 100}}]},
        )
        write_report(
            reference,
            {
                "schema_version": 1,
                "cases": [{"id": "heston", "provenance": {"inputs": {"spot": 105}}}],
            },
        )
        previous = cases.read_bytes()
        with (
            patch.object(calibrate_heston, "HERE", root),
            patch.object(run, "prebuilt_rust_executable") as prepare,
            self.assertRaisesRegex(ValueError, "reference inputs differ"),
        ):
            calibrate_heston.main()
        self.assertEqual(cases.read_bytes(), previous)
        prepare.assert_not_called()

    def test_heston_calibration_preserves_cases_when_an_executable_changes(self):
        root = self.path.parent
        cases = root / "cases/heston.json"
        references = root / "references/heston.json"
        case = {
            "id": "heston",
            "family": "heston_analytic",
            "inputs": {"spot": 100},
            "profiles": {"kiyosi": {}, "quantlib": {}},
            "error_budget": 0.1,
        }
        reference = {
            "id": case["id"],
            "value": 7.0,
            "uncertainty": 0.0,
            "provenance": {"family": case["family"], "inputs": case["inputs"]},
        }
        write_report(
            cases,
            {
                "schema_version": 1,
                "cases": [case],
                "calibration": {"records": [{"prior": True}]},
            },
        )
        write_report(references, {"schema_version": 1, "cases": [reference]})
        previous_cases = cases.read_bytes()
        rust = root / "build/rust-bench"
        rust.parent.mkdir()
        for name in ("rust-bench", "quantlib_bench", "heston_reference"):
            with self.subTest(executable=name):
                for executable in ("rust-bench", "quantlib_bench", "heston_reference"):
                    rust.with_name(executable).write_text(executable)

                def price(*_, rebuilt_name=name):
                    target = rust.with_name(rebuilt_name)
                    replacement = target.with_name("rebuilt-adapter")
                    replacement.write_text("rebuilt")
                    replacement.replace(target)
                    return {"price": 7.0}

                with (
                    patch.object(calibrate_heston, "HERE", root),
                    patch("run.native_libraries"),
                    patch.object(run, "prebuilt_rust_executable", return_value=rust),
                    patch.object(run, "native", side_effect=price),
                    patch("builtins.print"),
                    self.assertRaisesRegex(RuntimeError, "native executables changed"),
                ):
                    calibrate_heston.main()

                self.assertEqual(cases.read_bytes(), previous_cases)

    def test_heston_calibration_preserves_edits_to_cases_and_references(self):
        root = self.path.parent
        cases = root / "cases/heston.json"
        references = root / "references/heston.json"
        case = {
            "id": "heston",
            "family": "heston_analytic",
            "inputs": {"spot": 100},
            "profiles": {"kiyosi": {}, "quantlib": {}},
            "error_budget": 0.1,
        }
        reference = {
            "id": case["id"],
            "value": 7.0,
            "uncertainty": 0.0,
            "provenance": {"family": case["family"], "inputs": case["inputs"]},
        }
        rust = root / "build/rust-bench"
        rust.parent.mkdir()
        for name in ("rust-bench", "quantlib_bench", "heston_reference"):
            rust.with_name(name).write_text(name)

        for changed in (cases, references):
            with self.subTest(input_file=changed.parent.name):
                write_report(cases, {"schema_version": 1, "cases": [case]})
                write_report(references, {"schema_version": 1, "cases": [reference]})
                expected = {path: path.read_bytes() for path in (cases, references)}
                edited = json.loads(expected[changed])
                edited["cases"][0].update(
                    {"error_budget": 0.2} if changed == cases else {"uncertainty": 0.01}
                )

                def price(*_, path=changed, document=edited):
                    write_report(path, document)
                    return {"price": 7.0}

                with (
                    patch.object(calibrate_heston, "HERE", root),
                    patch("run.native_libraries"),
                    patch.object(run, "prebuilt_rust_executable", return_value=rust),
                    patch.object(run, "native", side_effect=price),
                    patch("builtins.print"),
                    self.assertRaisesRegex(RuntimeError, "Heston calibration input changed"),
                ):
                    calibrate_heston.main()

                self.assertEqual(json.loads(changed.read_bytes()), edited)
                unchanged = references if changed == cases else cases
                self.assertEqual(unchanged.read_bytes(), expected[unchanged])

    def test_monte_carlo_calibration_selects_the_smallest_passing_one_step_profiles(
        self,
    ):
        root = self.path.parent
        case_id = "mc-barrier-down-out-call"
        for directory in ("cases", "references"):
            entry = run.load_entries(run.HERE / directory / "monte_carlo.json")[case_id]
            if directory == "cases":
                policy = entry["mc_validation"]
                policy.update(seeds=list(range(100, 116)), timing_seed=200)
                for profile in entry["profiles"].values():
                    profile["seed"] = policy["timing_seed"]
            write_report(
                root / directory / "monte_carlo.json",
                {"schema_version": 1, "cases": [entry]},
            )
        reference = run.load_entries(root / "references/monte_carlo.json")[case_id]
        price = reference["value"]
        output = root / "calibration/monte_carlo.json"
        rust = root / "build/rust-bench"
        quantlib = rust.with_name("quantlib_bench")
        rust.parent.mkdir()
        for binary in (rust, quantlib):
            binary.write_text(binary.name)
        evidence = {
            "executables": run.executable_fingerprints({"kiyosi": rust, "quantlib": quantlib})
        }
        write_report(build_evidence_path(quantlib), evidence)
        quotes = {}
        fail_one_step = False

        def simulate(case, _, __, backend, *, warmup):
            self.assertIs(warmup, backend == "quantlib")
            profile = case["profiles"][backend]
            passed = (
                profile["path_count"] > 65536
                if backend == "kiyosi"
                else not fail_one_step or profile["step_count"] > 1
            )
            return {
                "rmse": 0.0,
                "signed_bias": 0.0,
                "sample_stddev": 0.0,
                "max_absolute_error": 0.0,
                "passed": passed,
            }

        def native(_, case, backend, _iterations):
            if case["family"] == "mc_barrier_bsm" and backend == "quantlib":
                profile = case["profiles"][backend]
                paths, steps = profile["path_count"], profile["step_count"]
                if paths == 65536:
                    return {"price": price + 1.0}
                if paths == 131072:
                    key = paths, steps
                    quotes[key] = quotes.get(key, 0) + 1
                    return {"price": price + 0.001 * (quotes[key] % 2)}
            return {"price": price}

        with (
            patch.object(calibrate_monte_carlo, "HERE", root),
            patch("run.native_libraries", return_value=MC_LIBRARIES),
            patch.object(calibrate_monte_carlo, "native", side_effect=native),
            patch.object(calibrate_monte_carlo, "seed_ensemble", side_effect=simulate),
            patch("builtins.print"),
        ):
            calibrate_monte_carlo.main()
            previous = output.read_bytes()
            report = json.loads(previous)
            self.assertEqual(report["build_evidence"], evidence)
            self.assertEqual(report["libraries"], MC_LIBRARIES)
            self.assertEqual(report["mc_validation"], {case_id: policy})
            selected = report["selected_profiles"][case_id]
            self.assertEqual(selected["kiyosi"]["path_count"], 131072)
            self.assertEqual(selected["quantlib"]["path_count"], 262144)
            self.assertEqual(selected["quantlib"]["step_count"], 1)

            fail_one_step = True
            with self.assertRaisesRegex(RuntimeError, "no passing Monte Carlo profile"):
                calibrate_monte_carlo.main()
            self.assertEqual(output.read_bytes(), previous)

    def test_monte_carlo_calibration_preserves_report_when_an_adapter_changes(self):
        root = self.path.parent
        case_id = "mc-european-call"
        for directory in ("cases", "references"):
            entry = run.load_entries(run.HERE / directory / "monte_carlo.json")[case_id]
            write_report(
                root / directory / "monte_carlo.json",
                {"schema_version": 1, "cases": [entry]},
            )
        output = root / "calibration/monte_carlo.json"
        output.parent.mkdir()
        output.write_bytes(self.previous)
        rust = root / "build/rust-bench"
        quantlib = rust.with_name("quantlib_bench")
        rust.parent.mkdir()
        price = run.load_entries(root / "references/monte_carlo.json")[case_id]["value"]
        sample = {
            "rmse": 0.0,
            "signed_bias": 0.0,
            "sample_stddev": 0.0,
            "max_absolute_error": 0.0,
            "passed": True,
        }
        for backend, target in (("kiyosi", rust), ("quantlib", quantlib)):
            with self.subTest(backend=backend):
                for binary in (rust, quantlib):
                    binary.write_text(binary.name)
                evidence = {
                    "executables": run.executable_fingerprints(
                        {"kiyosi": rust, "quantlib": quantlib}
                    )
                }
                write_report(build_evidence_path(quantlib), evidence)

                def simulate(*_, warmup, binary=target):
                    binary.write_text("rebuilt adapter")
                    return sample

                with (
                    patch.object(calibrate_monte_carlo, "HERE", root),
                    patch("run.native_libraries", return_value=MC_LIBRARIES),
                    patch.object(
                        calibrate_monte_carlo, "native", return_value={"price": price}
                    ),
                    patch.object(
                        calibrate_monte_carlo, "seed_ensemble", side_effect=simulate
                    ),
                    patch("builtins.print"),
                    self.assertRaisesRegex(RuntimeError, "native executables changed"),
                ):
                    calibrate_monte_carlo.main()

                self.assertEqual(target.read_text(), "rebuilt adapter")
                self.assertEqual(output.read_bytes(), self.previous)
                self.assertEqual(list(output.parent.iterdir()), [output])

    def test_barrier_calibration_rejects_changes_before_publishing(self):
        root = self.path.parent
        case_id = "double-barrier-out-call"
        case_path = root / "cases/barriers.json"
        reference_path = root / "references/barriers.json"
        for path in (case_path, reference_path):
            entry = run.load_entries(run.HERE / path.relative_to(root))[case_id]
            write_report(path, {"schema_version": 1, "cases": [entry]})
        price = run.load_entries(reference_path)[case_id]["value"]
        rust = root / "rust-bench"
        quantlib = root / "build/quantlib_bench"
        quantlib.parent.mkdir()
        kiyosi = {
            "library": "kiyosi",
            "version": "fixture",
            "families": ["double_barrier_bsm"],
        }
        ql = {**kiyosi, "library": "QuantLib", "version": "1.44"}
        write_python_adapter(rust, f"print({json.dumps(kiyosi)!r})")
        output = root / "calibration/barriers.json"
        output.parent.mkdir()
        output.write_bytes(self.previous)
        dump = json.dump

        with (
            patch.object(calibrate_barriers, "HERE", root),
            patch("run.prebuilt_rust_executable", return_value=rust),
            patch.object(calibrate_barriers, "native", return_value={"price": price}),
        ):
            for metadata, message in (
                (kiyosi, "wrong native library for quantlib"),
                (ql | {"version": "1.43"}, "1.44 headers required"),
                ({}, "invalid native registry"),
            ):
                write_python_adapter(quantlib, f"print({json.dumps(metadata)!r})")
                with (
                    self.subTest(metadata=metadata),
                    self.assertRaisesRegex(ValueError, message),
                ):
                    calibrate_barriers.main()
                self.assertEqual(output.read_bytes(), self.previous)
            write_python_adapter(quantlib, f"print({json.dumps(ql)!r})")
            calibrate_barriers.main()
            row = json.loads(output.read_bytes())["cases"][0]
            self.assertEqual(row["id"], case_id)
            self.assertEqual(
                [trial["profile"]["series"] for trial in row["backends"]["quantlib"]],
                [3, 5, 10, 20],
            )
            output.write_bytes(self.previous)
            case = run.load_entries(case_path)[case_id]
            case["profiles"]["quantlib"]["series"] = 1
            write_report(case_path, {"schema_version": 1, "cases": [case]})

            def inaccurate_selected_series(_, probe, backend, iterations):
                count = probe["profiles"][backend].get("series")
                return {"price": price + 1 if count == 1 else price}

            with (
                patch.object(calibrate_barriers, "native", inaccurate_selected_series),
                self.assertRaisesRegex(RuntimeError, "quantlib: accuracy failed"),
            ):
                calibrate_barriers.main()
            self.assertEqual(output.read_bytes(), self.previous)
            for target, message in (
                (rust, "native executables changed"),
                (quantlib, "native executables changed"),
                (case_path, "barrier calibration input changed"),
                (reference_path, "barrier calibration input changed"),
                (output, "barrier calibration input changed"),
            ):
                with self.subTest(path=target.relative_to(root)):
                    edited = target.read_bytes() + b"\n"

                    def edit_while_staging(
                        report, stream, *, target=target, edited=edited, **kwargs
                    ):
                        dump(report, stream, **kwargs)
                        replacement = target.with_name("replacement")
                        replacement.write_bytes(edited)
                        replacement.chmod(stat.S_IMODE(target.stat().st_mode))
                        replacement.replace(target)

                    with (
                        patch("run.json.dump", side_effect=edit_while_staging),
                        self.assertRaisesRegex(RuntimeError, message),
                    ):
                        calibrate_barriers.main()
                    self.assertEqual(target.read_bytes(), edited)
                    self.assertEqual(
                        output.read_bytes(),
                        edited if target == output else self.previous,
                    )
                    self.assertEqual(list(output.parent.iterdir()), [output])

    def test_american_calibration_rejects_extra_cases_before_replacing_references(self):
        root = self.path.parent
        manifest = root / "cases/american_monte_carlo.json"
        output = root / "references/american_monte_carlo.json"
        rows = [{"id": "mc-american-put"}, {"id": "mc-american-put-8-workers"}]
        extra = {"id": "mc-american-put-4-workers"}
        for path in (manifest, output):
            with self.subTest(extra=path.parent.name):
                for target in (manifest, output):
                    cases = [*rows, extra] if target == path else rows
                    write_report(target, {"schema_version": 1, "cases": cases})
                previous = output.read_bytes()
                with (
                    patch.object(calibrate_american_monte_carlo, "HERE", root),
                    self.assertRaisesRegex(ValueError, "case IDs"),
                ):
                    calibrate_american_monte_carlo.main()
                self.assertEqual(output.read_bytes(), previous)

    def test_american_calibration_preserves_outputs_when_an_adapter_changes(self):
        root = self.path.parent
        case = {
            "id": "mc-american-put",
            "family": "mc_american_bsm",
            "inputs": {
                key: value
                for key, value in calibrate_numerical.AMERICAN_PROBE_INPUTS.items()
                if key != "exercise"
            },
            "profiles": {"kiyosi": {}, "quantlib": {}},
            "error_budget": 0.1,
            "mc_validation": {},
        }
        reference = {
            "id": case["id"],
            "value": 7.0,
            "uncertainty": 0.0,
            "provenance": {"method": "independent finite differences"},
        }
        write_report(
            root / "cases/american_monte_carlo.json",
            {
                "schema_version": 1,
                "cases": [case, {**case, "id": "mc-american-put-8-workers"}],
            },
        )
        references = root / "references/american_monte_carlo.json"
        write_report(
            references,
            {
                "schema_version": 1,
                "cases": [reference],
                "calibration": {"experiments": []},
            },
        )
        self.write_shared_american_evidence(root)
        previous_references = references.read_bytes()
        quantlib = root / "build/quantlib_bench"
        quantlib.parent.mkdir()
        quantlib.write_bytes(b"QuantLib adapter")
        rust = quantlib.with_name("rust-bench")
        rust.write_bytes(b"Rust adapter")
        executables = {"kiyosi": rust, "quantlib": quantlib}
        write_report(
            build_evidence_path(quantlib),
            {"executables": run.executable_fingerprints(executables)},
        )

        def sample(_case, _reference, executable, backend, *, warmup):
            self.assertIs(warmup, backend == "quantlib")
            if backend == "quantlib":
                executable.write_bytes(b"rebuilt QuantLib adapter")
            return {
                "samples": [{"price": 7.0}, {"price": 7.0}],
                "rmse": 0.0,
                "signed_bias": 0.0,
                "sample_stddev": 0.0,
                "max_absolute_error": 0.0,
                "passed": True,
            }

        with (
            patch.object(calibrate_american_monte_carlo, "HERE", root),
            patch.multiple(
                calibrate_monte_carlo,
                seed_ensemble=sample,
                native=lambda *_: {"price": 7.0},
            ),
            patch("run.native_libraries", return_value=MC_LIBRARIES),
            patch("builtins.print"),
            self.assertRaisesRegex(RuntimeError, "native executables changed"),
        ):
            calibrate_american_monte_carlo.main()

        self.assertEqual(references.read_bytes(), previous_references)

    def test_american_calibration_preserves_edits_and_checks_gates(self):
        root = self.path.parent
        reference = {
            "id": "mc-american-put",
            "value": 7.0,
            "uncertainty": 0.0,
            "provenance": {"method": "independent finite differences"},
        }
        case = {
            "id": reference["id"],
            "family": "mc_american_bsm",
            "inputs": {
                key: value
                for key, value in calibrate_numerical.AMERICAN_PROBE_INPUTS.items()
                if key != "exercise"
            },
            "profiles": {
                backend: {"path_count": 32768, "step_count": 50}
                for backend in run.BACKENDS
            },
            "error_budget": 0.1,
            "mc_validation": {"max_rmse": 0.08},
        }
        cases = root / "cases/american_monte_carlo.json"
        references = root / "references/american_monte_carlo.json"
        previous = {
            "schema_version": 1,
            "cases": [reference],
            "calibration": {"experiments": []},
        }
        parallel = {
            **case,
            "id": "mc-american-put-8-workers",
            "error_budget": 0.05,
            "mc_validation": {"max_rmse": 0.04},
            "profiles": {
                **case["profiles"],
                "kiyosi": {**case["profiles"]["kiyosi"], "workers": 8},
            },
        }
        write_report(
            cases,
            {
                "schema_version": 1,
                "cases": [case, parallel],
            },
        )
        write_report(references, previous)
        self.write_shared_american_evidence(root)
        previous_references = references.read_bytes()
        (root / "rust").touch()
        (root / "build").mkdir()
        (root / "build/quantlib_bench").touch()
        expected_files = set(root.rglob("*.json"))

        def is_selected(experiment, backend, scenario):
            return (
                experiment["id"] == scenario["id"]
                and experiment["profiles"][backend] == scenario["profiles"][backend]
            )

        replace = Path.replace
        dump = json.dump
        inputs = {
            "cases edited": cases,
            "output edited": references,
            "numerical reference edited": root
            / calibrate_numerical.NUMERICAL_REFERENCE,
        }
        gates = {
            "ensemble": (case, "ensemble"),
            "timing seed": (case, "timing seed"),
            "parallel ensemble": (parallel, "ensemble"),
            "parallel timing seed": (parallel, "timing seed"),
        }
        for failed_gate in (*gates, "publication", *inputs, None):
            with self.subTest(gate=failed_gate):
                edited_path = inputs.get(failed_gate)
                original = edited_path.read_bytes() if edited_path else None
                edited = original + b"\n" if original is not None else None

                def stage(
                    document, stream, *, path=edited_path, contents=edited, **kwargs
                ):
                    if path is not None:
                        path.write_bytes(contents)
                    dump(document, stream, **kwargs)

                def publish(temporary, destination, gate=failed_gate):
                    if gate == "publication" and destination == references:
                        raise PermissionError("publication failed")
                    return replace(temporary, destination)

                def ensemble(
                    experiment,
                    _reference,
                    _executable,
                    backend,
                    *,
                    warmup,
                    gate=failed_gate,
                ):
                    self.assertIs(warmup, backend == "quantlib")
                    result = {
                        "samples": [{"price": 7.0}] * 2,
                        "rmse": 0.0,
                        "signed_bias": 0.0,
                        "sample_stddev": 0.0,
                        "max_absolute_error": 0.0,
                        "passed": True,
                    }
                    scenario, check = gates.get(gate, (None, None))
                    if check == "ensemble" and is_selected(
                        experiment, backend, scenario
                    ):
                        result.update(rmse=1.0, max_absolute_error=1.0, passed=False)
                    return result

                def price(
                    _executable, experiment, backend, _iterations, gate=failed_gate
                ):
                    scenario, check = gates.get(gate, (None, None))
                    failed = check == "timing seed" and is_selected(
                        experiment, backend, scenario
                    )
                    if not failed:
                        return {"price": 7.0}
                    return {"price": 7.04995 if scenario is parallel else 7.09995}

                with (
                    patch.object(calibrate_american_monte_carlo, "HERE", root),
                    patch.multiple(
                        calibrate_monte_carlo,
                        seed_ensemble=ensemble,
                        native=price,
                    ),
                    patch("run.prebuilt_rust_executable", return_value=root / "rust"),
                    patch("run.native_libraries", return_value=MC_LIBRARIES),
                    patch.object(Path, "replace", autospec=True, side_effect=publish),
                    patch("run.json.dump", side_effect=stage),
                    patch("builtins.print"),
                ):
                    if failed_gate is None:
                        calibrate_american_monte_carlo.main()
                    elif failed_gate == "publication":
                        with self.assertRaisesRegex(
                            PermissionError, "publication failed"
                        ):
                            calibrate_american_monte_carlo.main()
                    elif edited_path is not None:
                        with self.assertRaisesRegex(
                            RuntimeError,
                            "American Monte Carlo calibration input changed",
                        ):
                            calibrate_american_monte_carlo.main()
                    else:
                        scenario, check = gates[failed_gate]
                        with self.assertRaisesRegex(
                            RuntimeError, f"{scenario['id']}/.*{check}"
                        ):
                            calibrate_american_monte_carlo.main()
                if failed_gate is None:
                    bundle = json.loads(references.read_text())
                    document = bundle["calibration"]
                    for scenario in (case, parallel):
                        key = scenario["id"]
                        self.assertEqual(document["error_budget"][key], scenario["error_budget"])
                        self.assertEqual(document["mc_validation"][key], scenario["mc_validation"])
                        self.assertEqual(document["selected_profiles"][key], scenario["profiles"])
                    self.assertEqual(len(document["experiments"]), 11)
                    parallel_trials = {
                        row["backend"]: row
                        for row in document["experiments"]
                        if row["case_id"] == parallel["id"]
                    }
                    self.assertEqual(
                        parallel_trials.keys(), parallel["profiles"].keys()
                    )
                    for backend, trial in parallel_trials.items():
                        self.assertEqual(trial["profile"], parallel["profiles"][backend])
                        self.assertNotIn("repeatable", trial)
                        self.assertTrue(trial["seed_ensemble"]["passed"])
                        self.assertTrue(trial["timing_seed_accuracy"]["passed"])
                    self.assertEqual(
                        document["experiments"][0]["seed_ensemble"]["samples"],
                        [{"price": 7.0}] * 2,
                    )
                    refreshed = run.load_entries(references)[case["id"]]
                    for reference in bundle["cases"]:
                        self.assertEqual(run.reference_values(reference), (7.0, 0.0001))
                        self.assertEqual(
                            reference["provenance"]["inputs"], case["inputs"]
                        )
                    self.assertEqual(
                        refreshed["provenance"]["lsm_refinement"],
                        {"source": "references/american_monte_carlo.json#calibration"},
                    )
                elif edited_path is not None:
                    self.assertEqual(edited_path.read_bytes(), edited)
                    edited_path.write_bytes(original)
                if failed_gate is not None:
                    self.assertEqual(references.read_bytes(), previous_references)
                self.assertEqual(set(root.rglob("*.json")), expected_files)

    def numerical_calibration_fixture(self, root, case_id="crr-bsm-american-put"):
        case = {
            "id": case_id,
            "family": "crr_vanilla",
            "inputs": calibrate_numerical.AMERICAN_PROBE_INPUTS,
            "profiles": {backend: {"step_count": 512} for backend in run.BACKENDS},
            "error_budget": 0.01,
        }
        manifest = root / "cases/numerical.json"
        write_report(manifest, {"schema_version": 1, "cases": [case]})
        output = root / calibrate_numerical.NUMERICAL_REFERENCE
        output.parent.mkdir()
        output.write_bytes(self.previous)
        rust = root / "build/rust"
        rust.parent.mkdir()
        rust.write_bytes(b"Kiyosi")
        quantlib = rust.with_name("quantlib_bench")
        quantlib.write_bytes(b"QuantLib")
        return case, manifest, output, rust, quantlib

    def test_numerical_calibration_publishes_prices_and_evidence_together(self):
        root = self.path.parent
        case, manifest, output, rust, _ = self.numerical_calibration_fixture(root)
        expected_files = {self.path, manifest, output}
        evidence = {"quantlib_first_order_time_extrapolation": 10.0}
        replace = Path.replace

        def fail_publication(temporary, destination):
            if destination == output:
                raise PermissionError("publication failed")
            return replace(temporary, destination)

        with (
            patch.object(calibrate_numerical, "HERE", root),
            patch.object(
                calibrate_numerical, "american_reference", return_value=(10.0, evidence)
            ),
            patch("run.native_libraries"),
            patch.object(calibrate_numerical, "command", return_value=""),
            patch("run.prebuilt_rust_executable", return_value=rust),
            patch.object(calibrate_numerical, "native", return_value={"price": 10.0}),
            patch("builtins.print"),
        ):
            with (
                patch.object(
                    Path, "replace", autospec=True, side_effect=fail_publication
                ),
                self.assertRaisesRegex(PermissionError, "publication failed"),
            ):
                calibrate_numerical.main()
            self.assertEqual(output.read_bytes(), self.previous)
            self.assertEqual(set(root.rglob("*.json")), expected_files)
            calibrate_numerical.main()

        self.assertEqual(set(root.rglob("*.json")), expected_files)
        reference = run.load_entries(output)[case["id"]]
        self.assertEqual(reference["value"], 10.0)
        self.assertEqual(reference["provenance"]["inputs"], case["inputs"])
        self.assertEqual(reference["provenance"]["evidence"], evidence)
        (calibration,) = json.loads(output.read_text())["calibration"]["cases"]
        self.assertEqual(calibration["id"], case["id"])
        self.assertEqual(calibration["reference"], reference["value"])

    def test_failed_numerical_calibration_preserves_existing_bundle(self):
        root = self.path.parent
        _, _, output, rust, _ = self.numerical_calibration_fixture(root, "fixture")

        with (
            patch.object(calibrate_numerical, "HERE", root),
            patch.object(
                calibrate_numerical, "american_reference", return_value=(10, {})
            ),
            patch("run.native_libraries"),
            patch.object(calibrate_numerical, "command", return_value=""),
            patch("run.prebuilt_rust_executable", return_value=rust),
            patch.object(calibrate_numerical, "native", return_value={"price": 11}),
            self.assertRaisesRegex(RuntimeError, "fixture/kiyosi.*budget"),
        ):
            calibrate_numerical.main()

        self.assertEqual(output.read_bytes(), self.previous)

    def test_numerical_calibration_rejects_rounding_outside_uncertainty(self):
        root = self.path.parent
        case, manifest, output, rust, _ = self.numerical_calibration_fixture(root)
        case["id"] = "scaled-european-call"
        case["inputs"] = {
            **case["inputs"],
            "option": "call",
            "exercise": "european",
            "spot": 100_000,
            "strike": 100_000,
        }
        write_report(manifest, {"schema_version": 1, "cases": [case]})

        with (
            patch("run.native_libraries"),
            patch("run.prebuilt_rust_executable", return_value=rust),
            patch.multiple(
                calibrate_numerical,
                HERE=root,
                american_reference=lambda _: (10.0, {}),
                command=lambda *_: "",
            ),
            patch.object(
                calibrate_numerical, "native", return_value={"price": 9227.005508154047}
            ),
            patch("builtins.print"),
            self.assertRaisesRegex(ValueError, "scaled-european-call: float conversion"),
        ):
            calibrate_numerical.main()

        self.assertEqual(output.read_bytes(), self.previous)

    def test_numerical_calibration_preserves_concurrent_edits_and_rejects_rebuilds(
        self,
    ):
        dump = json.dump
        for changed in ("manifest", "output", "kiyosi", "quantlib"):
            with self.subTest(changed=changed), tempfile.TemporaryDirectory() as folder:
                root = Path(folder)
                _, manifest, output, rust, quantlib = (
                    self.numerical_calibration_fixture(root)
                )
                target = {
                    "manifest": manifest,
                    "output": output,
                    "kiyosi": rust,
                    "quantlib": quantlib,
                }[changed]
                edited = b"concurrent edit or rebuild"

                def stage(report, stream, *, target=target, edited=edited, **kwargs):
                    dump(report, stream, **kwargs)
                    replacement = target.with_name("replacement")
                    replacement.write_bytes(edited)
                    replacement.replace(target)

                message = (
                    "numerical calibration input changed"
                    if target in (manifest, output)
                    else "native executables changed"
                )
                with (
                    patch("run.native_libraries"),
                    patch("run.prebuilt_rust_executable", return_value=rust),
                    patch.multiple(
                        calibrate_numerical,
                        HERE=root,
                        american_reference=lambda _: (10.0, {}),
                        command=lambda *_: "",
                        native=lambda *_: {"price": 10.0},
                    ),
                    patch("run.json.dump", side_effect=stage),
                    patch("builtins.print"),
                    self.assertRaisesRegex(RuntimeError, message),
                ):
                    calibrate_numerical.main()
                self.assertEqual(target.read_bytes(), edited)
                self.assertEqual(
                    output.read_bytes(), edited if target == output else self.previous
                )
                self.assertEqual(list(output.parent.iterdir()), [output])


class ReportTests(unittest.TestCase):
    def run_fixture(
        self,
        reference=10,
        extra=(),
        version="1.44",
        complete=False,
        batch=None,
        patch=None,
        families=None,
        runtime_name=None,
        build_source=None,
        relative_executables=False,
        rust_from_build=False,
        rebuild_rust=False,
        replace_during_run=False,
        calibration_price=10,
        duplicate_quantlib=False,
    ):
        prefix = "benchmark fixture " if relative_executables else "kiyosi-benchmark-"
        with tempfile.TemporaryDirectory(prefix=prefix) as directory:
            root = Path(directory)
            native = root / "native"
            families = ["european_bsm"] if families is None else families
            rebuild = (
                f" if count == 1:\n  path=Path({str(native)!r})\n"
                "  path.write_text(path.read_text()+'\\n# Rebuilt during the run\\n')\n"
                if replace_during_run
                else ""
            )
            adapter = (
                "import json,sys\n"
                "if sys.argv[1:] == ['--info']:\n"
                f" print(json.dumps({{'library':library,'version':{version!r},'families':{families!r}}}))\n"
                "else:\n"
                " p=dict(x.split('=',1) for x in sys.argv[1:])\n"
                " n=int(p['iterations'])\n"
                " from pathlib import Path\n"
                f" state=Path({str(native.with_suffix('.count'))!r})\n"
                " count=int(state.read_text())+1 if state.exists() else 1\n"
                " state.write_text(str(count))\n"
                f"{rebuild}"
                " latency=max(1,(count-3)//2)*100000000\n"
                f" price={calibration_price!r} if count == 3 else 10\n"
                f" print(json.dumps({batch!r} if {batch is not None!r} else {{'price':price,'elapsed_ns':n*latency,'iterations':n,'warmup_iterations':3}}))\n"
            )
            write_python_adapter(native, "library='QuantLib'\n" + adapter)
            rust = native if duplicate_quantlib else root / "kiyosi"
            if rust_from_build:
                rust = root / "x86_64-unknown-linux-gnu/release/quantlib_bench"
                rust.parent.mkdir(parents=True)
            if rust != native:
                write_python_adapter(rust, "library='kiyosi'\n" + adapter)
            case = {
                "id": "fixture",
                "family": "european_bsm",
                "engine": "AnalyticEuropeanEngine",
                "model": "bsm",
                "inputs": {
                    "option": "call",
                    "valuation": "2025-01-01",
                    "expiry": "2026-01-01",
                    "spot": 100, "strike": 100, "volatility": 0.2, "rate": 0, "dividend": 0,
                },
                "profiles": {"kiyosi": {}, "quantlib": {}},
                "error_budget": 0.01,
            }
            case.update(patch or {})
            cases = root / "cases.json"
            cases.write_text(json.dumps({"schema_version": 1, "cases": [case]}))
            refs = root / "refs.json"
            refs.write_text(
                json.dumps(
                    {
                        "schema_version": 1,
                        "cases": [
                            {
                                "id": "fixture",
                                "value": reference,
                                "uncertainty": 0.0001,
                                "provenance": {
                                    "family": case["family"],
                                    "inputs": case["inputs"],
                                    "method": "fixture",
                                },
                            }
                        ],
                    }
                )
            )
            environment = None
            if runtime_name:
                import os

                library = root / runtime_name
                library.touch()
                loader = root / "ldd"
                write_python_adapter(
                    loader, f"print('libQuantLib.so.1 => {library} (0x1)')\n"
                )
                environment = {
                    **os.environ,
                    "PATH": str(root) + os.pathsep + os.environ["PATH"],
                }
            report = root / "report.json"
            runner = [str(RUNNER)]
            if build_source is not None:
                build_evidence_path(native).write_text(
                    json.dumps(
                        {
                            "source": build_source,
                            "executables": {
                                "kiyosi": fingerprint(rust),
                                "quantlib": fingerprint(native),
                            },
                        }
                    )
                )
                if rebuild_rust:
                    rust.write_text(rust.read_text() + "\n# Rebuilt adapter\n")
                runner = [
                    "-c",
                    (
                        "import run, sys\n"
                        "run.source_state = lambda: {'revision': 'checkout-revision', 'dirty_state': ''}\n"
                        "raise SystemExit(run.main())"
                    ),
                ]
            result = subprocess.run(
                [
                    sys.executable,
                    *runner,
                    "--no-build",
                    *(
                        []
                        if rust_from_build and not rebuild_rust
                        else [
                            "--rust-executable",
                            f"./{rust.name}" if relative_executables else str(rust),
                        ]
                    ),
                    "--quantlib-executable",
                    native.name if relative_executables else str(native),
                    "--cases",
                    str(cases),
                    "--references",
                    str(refs),
                    "--report",
                    str(report),
                    *([] if complete else ["--case", "fixture"]),
                    *extra,
                ],
                text=True,
                capture_output=True,
                check=False,
                env=environment,
                cwd=root if relative_executables else RUNNER.parent,
                timeout=600,
            )
            self.assertTrue(report.exists(), result.stderr)
            return result, json.loads(report.read_text())

    def test_relative_executables_use_the_callers_directory(self):
        result, report = self.run_fixture(
            extra=("--validate-only",), relative_executables=True
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(report["cases"][0]["status"], "passed")

    def test_no_build_retains_the_binary_build_revision(self):
        build_source = {"revision": "build-revision", "dirty_state": " M Cargo.toml"}
        result, report = self.run_fixture(
            extra=("--validate-only",), build_source=build_source
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(report["source"]["revision"], "checkout-revision")
        self.assertEqual(report["build"]["source"], build_source)

    def test_no_build_uses_the_recorded_target_specific_artifact(self):
        source = {"revision": "build-revision", "dirty_state": ""}
        result, report = self.run_fixture(
            extra=("--validate-only",), build_source=source, rust_from_build=True
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(report["cases"][0]["status"], "passed")
        self.assertEqual(report["build"]["source"], source)

    def test_no_build_allows_an_explicit_replaced_adapter_without_build_evidence(self):
        result, report = self.run_fixture(
            extra=("--validate-only",),
            build_source={"revision": "build-revision", "dirty_state": ""},
            rust_from_build=True,
            rebuild_rust=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(report["cases"][0]["status"], "passed")
        self.assertEqual(
            report["build"],
            "unavailable: supplied executables differ from recorded build artifacts",
        )

    def test_executable_replaced_mid_run_invalidates_timing_report(self):
        result, report = self.run_fixture(
            build_source={"revision": "build-revision", "dirty_state": ""},
            replace_during_run=True,
        )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(report["status"], "failed")
        self.assertIn("native executables changed", report["error"])
        self.assertEqual(report["build"], f"unavailable: {report['error']}")
        row = report["cases"][0]
        self.assertEqual(row["status"], "failed")
        self.assertIsNone(row["ratio"])
        self.assertEqual(set(row["backends"]), {"kiyosi", "quantlib"})
        for backend in row["backends"].values():
            self.assertNotIn("timing", backend)

    def test_default_rejects_incomplete_manifest_with_explicit_required_rows(self):
        result, report = self.run_fixture(complete=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertEqual(report["coverage"]["required_cells"], 54)
        self.assertEqual(report["coverage"]["covered_cells"], 1)
        missing = [c for c in report["cases"] if c["status"] == "missing_coverage"]
        self.assertEqual(len(missing), 53)
        self.assertTrue(all(c["ratio"] is None for c in missing))
        self.assertEqual(report["cases"][0]["status"], "passed")

    def test_malformed_native_numbers_never_produce_ratio(self):
        for key, value in (
            ("price", True),
            ("elapsed_ns", True),
            ("iterations", True),
            ("iterations", 1.5),
            ("warmup_iterations", 3.5),
            ("price", None),
        ):
            with self.subTest(key=key, value=value):
                batch = {
                    "price": 10,
                    "elapsed_ns": 100000000,
                    "iterations": 1,
                    "warmup_iterations": 3,
                    key: value,
                }
                result, report = self.run_fixture(batch=batch)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIsNone(report["cases"][0]["ratio"])
                self.assertIn("native result", report["cases"][0]["error"])

    def test_bool_reference_is_rejected(self):
        result, report = self.run_fixture(reference=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("reference", report["cases"][0]["error"])

    def test_bool_error_budget_is_rejected(self):
        result, report = self.run_fixture(patch={"error_budget": True})
        self.assertEqual(result.returncode, 1, result.stderr)
        row = report["cases"][0]
        self.assertEqual(row["status"], "failed")
        self.assertIn("error_budget must be finite and positive", row["error"])
        self.assertIsNone(row["ratio"])

    def test_missing_native_family_retains_unsupported_row(self):
        result, report = self.run_fixture(families=[])
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertEqual(report["cases"][0]["status"], "unsupported")
        self.assertIn("kiyosi/european_bsm", report["cases"][0]["error"])

    def test_report_uses_all_fifteen_native_samples(self):
        result, report = self.run_fixture()
        self.assertEqual(result.returncode, 0, result.stderr)
        case = report["cases"][0]
        self.assertEqual(case["ratio"], 1)
        order = ["kiyosi", "quantlib"]
        self.assertEqual(
            case["sample_order"],
            [order if i % 2 == 0 else order[::-1] for i in range(15)],
        )
        self.assertCountEqual(case["backends"], order)
        for backend in order:
            with self.subTest(backend=backend):
                timing = case["backends"][backend]["timing"]
                self.assertEqual(
                    [
                        sample["elapsed_ns"] // sample["iterations"]
                        for sample in timing["samples"]
                    ],
                    [100_000_000 * i for i in range(1, 16)],
                )
                self.assertEqual(timing["median_ns"], 800_000_000)
                self.assertEqual(timing["iqr_ns"], 700_000_000)

    def test_calibration_price_failure_suppresses_timing_ratio(self):
        result, report = self.run_fixture(calibration_price=20)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertEqual(report["status"], "failed")
        case = report["cases"][0]
        self.assertEqual(case["status"], "accuracy_failed")
        self.assertIsNone(case["ratio"])
        backend = case["backends"]["kiyosi"]
        self.assertEqual(backend["warmup"]["price"], 10)
        self.assertEqual(backend["accuracy"]["price"], 20)
        self.assertEqual(backend["timing"]["adaptation"][0]["price"], 20)
        self.assertEqual(backend["timing"]["samples"], [])

    def test_quantlib_cannot_fill_the_kiyosi_role(self):
        result, report = self.run_fixture(
            duplicate_quantlib=True, extra=("--validate-only",)
        )
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("wrong native library for kiyosi", report["error"])
        self.assertEqual(report["cases"][0]["status"], "prerequisite_failed")
        self.assertEqual(report["cases"][0]["backends"], {})

    def test_incompatible_native_version_fails(self):
        result, report = self.run_fixture(version="1.43")
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("1.44", report["error"])
        self.assertEqual(report["cases"][0]["status"], "prerequisite_failed")
        self.assertIsNone(report["cases"][0]["ratio"])

    def test_identifiable_runtime_library_mismatch_fails_all_requests(self):
        for version in ("1.43", "2.0"):
            with self.subTest(version=version):
                result, report = self.run_fixture(
                    runtime_name=f"libQuantLib.so.{version}.0"
                )
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn("runtime filename", report["error"])
                self.assertEqual(report["cases"][0]["status"], "prerequisite_failed")
                self.assertEqual(
                    report["runtime_library"]["resolved"][0]["filename_version"],
                    version,
                )
                self.assertIn("unavailable", report["runtime_library"]["version_api"])

    def test_accuracy_failure_suppresses_ratio_and_fails(self):
        result, report = self.run_fixture(reference=11)
        self.assertEqual(result.returncode, 1, result.stderr)
        row = report["cases"][0]
        self.assertIsNone(row["ratio"])
        self.assertEqual(row["status"], "accuracy_failed")
        self.assertCountEqual(row["backends"], ("kiyosi", "quantlib"))
        for backend in row["backends"].values():
            self.assertEqual(backend["accuracy"]["absolute_error"], 1)
            self.assertNotIn("timing", backend)

    def test_overflowing_price_error_still_writes_accuracy_report(self):
        result, report = self.run_fixture(
            reference=-1e308,
            extra=("--validate-only",),
            patch={"error_budget": 1e308},
            batch={
                "price": 1e308,
                "elapsed_ns": 1,
                "iterations": 1,
                "warmup_iterations": 3,
            },
        )
        self.assertEqual(result.returncode, 1, result.stderr)
        row = report["cases"][0]
        self.assertEqual(row["status"], "accuracy_failed")
        self.assertIsNone(row["ratio"])
        self.assertCountEqual(row["backends"], ("kiyosi", "quantlib"))
        for backend in row["backends"].values():
            accuracy = backend["accuracy"]
            self.assertFalse(accuracy["passed"])
            self.assertIsNone(accuracy["absolute_error"])
            self.assertIsNone(accuracy["error_including_reference_uncertainty"])
            self.assertIn("overflowed", accuracy["error"])

    def test_unknown_requested_case_fails_explicitly(self):
        result, report = self.run_fixture(extra=("--case", "absent"))
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertEqual(report["cases"][-1]["id"], "absent")
        self.assertEqual(report["cases"][-1]["status"], "unsupported")
        self.assertEqual(report["cases"][0]["status"], "passed")


if __name__ == "__main__":
    unittest.main()
