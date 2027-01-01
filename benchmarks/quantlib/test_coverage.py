"""Complete-suite coverage and diagnostics at the command/report boundary."""

import io
import json
import subprocess
import sys
import tempfile
import unittest
from decimal import Decimal, localcontext
from pathlib import Path
from unittest.mock import patch

import calibrate_local_vol
import calibrate_numerical
import generate_barrier_references
import generate_digitals_asian_references
import generate_european_references
import generate_fd_references
import generate_greek_references
import generate_heston_references
import generate_local_vol_references
from benchmark_test_support import write_python_adapter
from calibrate_fd import domain_probes
from compare_fd_accuracy import main as compare_fd_accuracy
from run import load_entries, validate_reference_inputs
from suite_coverage import GREEK_BUNDLES, REQUIRED, matches

HERE = Path(__file__).resolve().parent
FD_INFO = {
    "library": "kiyosi",
    "version": "1.0",
    "families": ["fd_bsm", "fd_local_vol"],
}


class CoverageTests(unittest.TestCase):
    def test_arithmetic_asian_references_price_singular_carry_limits(self):
        case = load_entries(HERE / "cases/digitals_asian.json")[
            "arithmetic-asian-bsm-call"
        ]
        # Independent prices integrate the double power series for the second moment
        # over the triangle of ordered averaging times.
        for label, dividend, expected in (
            ("equal rates", "0.04", "4.430875304968756759058328809189025481712435"),
            (
                "zero second exponent",
                "0.06",
                "3.937094080852245814808437494267916111021054",
            ),
            ("equal exponents", "0.08", "3.482393757409920047424661973487458535907369"),
        ):
            with self.subTest(case=label):
                scenario = case | {"inputs": case["inputs"] | {"dividend": dividend}}
                for precision in (50, 80):
                    price = generate_digitals_asian_references.price(
                        scenario, precision
                    )
                    self.assertLess(abs(price - Decimal(expected)), Decimal("1e-40"))

    def test_coverage_excludes_inputs_rejected_by_native_adapters(self):
        cases = load_entries(HERE / "cases")
        barrier = cases["double-barrier-out-call"]
        heston = cases["heston-analytic-call"]
        local = cases["fd-local-vol-european-call"]
        for case, field, value in (
            (cases["european-bsm-atm-call"], "option", "oops"),
            (cases["european-bsm-atm-call"], "expiry", "2024-12-31"),
            (cases["digital-bsm-cash-call"], "option", None),
            (cases["digital-bsm-cash-call"], "expiry", "2025-01-01"),
            (cases["digital-bsm-cash-call"], "valuation", "20250101"),
            (cases["digital-bsm-cash-call"], "cash", -1),
            (cases["binary-down-out-cash-call"], "payout", None),
            (cases["european-bsm-atm-call"], "strike", 0),
            (cases["digital-bsm-cash-call"], "strike", -1),
            (heston, "correlation", 1),
            (heston, "correlation", -1),
            (heston, "initial_variance", False),
            (cases["heston-fd-european-call"], "vol_of_vol", 0),
            (local, "strike", None),
            (local, "surface_low", local["inputs"]["surface_high"]),
            (local, "surface_start_low", 0),
            (local, "surface_end_high", float("inf")),
            (cases["digital-bsm-cash-call"], "volatility", 0),
            (cases["geometric-asian-bsm-call"], "volatility", 0),
            (cases["digital-bsm-cash-call"], "spot", False),
            (cases["barrier-down-out-call-rebate"], "expiry", "2025-01-01"),
            (cases["barrier-down-out-call-rebate"], "option", "Call"),
            (cases["crr-bsm-down-out-call"], "barrier", 100),
            (cases["fd-bsm-up-one-touch-cash-hit"], "barrier", 99),
            (cases["fd-local-vol-down-out-call"], "barrier", None),
            (cases["mc-barrier-down-out-call"], "barrier", 101),
            (barrier, "strike", barrier["inputs"]["lower"]),
            (barrier, "strike", barrier["inputs"]["upper"]),
            (barrier, "strike", None),
            (barrier, "spot", barrier["inputs"]["upper"]),
        ):
            with self.subTest(case=case["id"], field=field, value=value):
                invalid = case | {"inputs": case["inputs"] | {field: value}}
                self.assertFalse(any(matches(invalid, cell) for cell in REQUIRED))

        local["profiles"]["quantlib"]["mesher_vol"] = 0
        self.assertFalse(any(matches(local, cell) for cell in REQUIRED))

    def test_arithmetic_asian_coverage_excludes_singular_native_cases(self):
        case = load_entries(HERE / "cases/digitals_asian.json")[
            "arithmetic-asian-bsm-call"
        ]
        for changes in (
            {"dividend": 0.04},
            {"dividend": 0.0400005},
            {"dividend": 0.06},
            {"dividend": 0.08},
            {"volatility": 0},
            {"rate": None},
        ):
            with self.subTest(changes=changes):
                invalid = case | {"inputs": case["inputs"] | changes}
                self.assertFalse(any(matches(invalid, cell) for cell in REQUIRED))
        case["inputs"]["dividend"] = 0.040002
        self.assertTrue(any(matches(case, cell) for cell in REQUIRED))

    def test_asian_references_require_averaging_from_valuation(self):
        cases = load_entries(HERE / "cases/digitals_asian.json")
        for kind in ("geometric", "arithmetic"):
            case = cases[f"{kind}-asian-bsm-call"]
            case["inputs"]["averaging_start"] = "2025-12-01"
            with self.subTest(kind=kind), self.assertRaisesRegex(ValueError, "averaging_start"):
                generate_digitals_asian_references.price(case, 50)

    def test_reference_formulas_reject_unknown_option_directions(self):
        inputs = load_entries(HERE / "cases/european.json")["european-bsm-atm-call"]["inputs"]
        inputs["option"] = "Call"
        with self.assertRaisesRegex(ValueError, "option"):
            generate_european_references.price(inputs, 50)
        with self.assertRaisesRegex(ValueError, "option"):
            generate_greek_references.european_greeks(inputs, 50)
        digital = load_entries(HERE / "cases/digitals_asian.json")["digital-bsm-cash-call"]
        digital["inputs"]["option"] = "Call"
        with self.assertRaisesRegex(ValueError, "option"):
            generate_digitals_asian_references.price(digital, 50)
        barrier = load_entries(HERE / "cases/barriers.json")["barrier-down-out-call-rebate"]
        barrier["inputs"]["option"] = "Call"
        with self.assertRaisesRegex(ValueError, "option"):
            generate_barrier_references.reference(barrier)

    def test_reference_and_coverage_reject_invalid_payoffs_and_barrier_terms(self):
        digital = load_entries(HERE / "cases/digitals_asian.json")["digital-bsm-cash-call"]
        digital["inputs"]["payout"] = "casH"
        with self.assertRaisesRegex(ValueError, "payout"):
            generate_digitals_asian_references.price(digital, 50)
        barriers = load_entries(HERE / "cases/barriers.json")
        for identifier, field, value in (
            ("barrier-down-out-call-rebate", "activation", "inn"),
            ("barrier-down-out-call-rebate", "direction", "Down"),
            ("barrier-down-out-call-rebate", "barrier", 100),
            ("barrier-up-in-put-rebate", "barrier", 100),
            ("binary-down-out-cash-call", "barrier", 0),
            ("touch-up-in-cash-hit", "barrier", 90),
            ("binary-down-out-cash-call", "payoff", "stock"),
            ("touch-up-in-cash-hit", "settlement", "at_hit"),
            ("touch-up-out-cash-expiry", "settlement", "hit"),
            ("double-touch-out-cash-expiry", "payoff", "asset"),
        ):
            case = barriers[identifier]
            invalid = case | {"inputs": case["inputs"] | {field: value}}
            with self.subTest(case=identifier, field=field):
                with self.assertRaisesRegex(ValueError, field):
                    generate_barrier_references.reference(invalid)
                self.assertFalse(any(matches(invalid, cell) for cell in REQUIRED))

    def test_fd_touch_requires_native_settlement_spelling(self):
        case = load_entries(HERE / "cases/fd_bsm.json")["fd-bsm-up-one-touch-cash-hit"]
        case["inputs"]["settlement"] = "hit"
        with self.assertRaisesRegex(ValueError, "settlement"):
            generate_fd_references.analytic(case, 90)
        self.assertFalse(any(matches(case, cell) for cell in REQUIRED))

    def test_reference_formulas_reject_unsupported_inputs(self):
        barrier = next(iter(load_entries(HERE / "cases/barriers.json").values()))
        barrier["inputs"]["expiry"] = "2025-07-01"
        with self.assertRaisesRegex(ValueError, "one-year fixture dates"):
            generate_barrier_references.reference(barrier)

        inputs = load_entries(HERE / "cases/numerical.json")["crr-bsm-down-out-call"][
            "inputs"
        ]
        with self.assertRaisesRegex(ValueError, "barrier below spot and strike"):
            calibrate_numerical.analytic({**inputs, "barrier": inputs["strike"]}, 50)

    def test_barrier_reference_retains_weighted_gaussian_tails(self):
        case = load_entries(HERE / "cases/barriers.json")["touch-up-in-cash-hit"]
        case["inputs"].update(
            rate=0.1, dividend=0, volatility=0.01, barrier=110.5, payout=1
        )
        # Independent first-passage prices use math.erfc for both tails.
        down = case | {
            "inputs": case["inputs"]
            | {
                "rate": 0,
                "dividend": 0.1,
                "direction": "down",
                "barrier": 90.5,
                "settlement": "expiry",
            }
        }
        for precision in (90, 110):
            with self.subTest(precision=precision), localcontext() as context:
                context.prec = precision
                price = generate_barrier_references.reference(case)
                self.assertAlmostEqual(float(price), 0.477889770921411, delta=1e-12)
                price = generate_barrier_references.reference(down)
                self.assertAlmostEqual(float(price), 0.5290667012498451, delta=1e-12)

    def test_negative_rate_hit_prices_match_first_passage_integration(self):
        case = load_entries(HERE / "cases/barriers.json")["touch-up-in-cash-hit"]
        # Independent 60-digit quadrature of the discounted hitting-time density.
        for direction, barrier, dividend, expected in (
            ("up", 120, -0.03, 3.637732028688295),
            ("down", 80, -0.04, 2.5142105801995525),
        ):
            case["inputs"].update(
                direction=direction, barrier=barrier, rate=-0.01, dividend=dividend
            )
            for precision in (90, 110):
                with (
                    self.subTest(direction=direction, precision=precision),
                    localcontext() as context,
                ):
                    context.prec = precision
                    price = generate_barrier_references.reference(case)
                    self.assertAlmostEqual(float(price), expected, delta=1e-12)

    def test_remote_knock_in_preserves_the_tail_at_expiry(self):
        cases = load_entries(HERE / "cases/barriers.json")
        single = cases["touch-up-in-cash-expiry"]
        double = cases["double-touch-in-cash-expiry"]
        single["inputs"].update(rate=0, dividend=0, barrier=10000, payout=1e120)
        double["inputs"].update(
            rate=0, dividend=0, lower=0.01, upper=10000, payout=1e120
        )
        # At zero rates the first-passage price applies at expiry too.
        # The lower barrier is over 45 standard deviations away.
        for case in (single, double):
            for precision in (90, 110):
                with (
                    self.subTest(case=case["id"], precision=precision),
                    localcontext() as context,
                ):
                    context.prec = precision
                    value = generate_barrier_references.reference(case)
                    self.assertAlmostEqual(
                        float(value), 255.55893089933193, delta=1e-12
                    )

    def test_double_knockout_reference_with_empty_paying_range_is_zero(self):
        case = next(
            case
            for case in load_entries(HERE / "cases/barriers.json").values()
            if case["family"] == "double_barrier_bsm"
            and case["inputs"]["activation"] == "out"
        )
        for direction, strike in [("call", 200), ("put", 70)]:
            with self.subTest(direction=direction):
                case["inputs"].update(option=direction, strike=strike)
                self.assertEqual(generate_barrier_references.reference(case), 0)

    def test_barrier_generator_preserves_reference_when_image_refinement_fails(self):
        case_id = "double-touch-out-cash-expiry"
        case = load_entries(HERE / "cases/barriers.json")[case_id]
        case["inputs"].update(lower=99, upper=101)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "cases").mkdir()
            (root / "references").mkdir()
            (root / "cases/barriers.json").write_text(
                json.dumps({"schema_version": 1, "cases": [case]})
            )
            reference = root / "references/barriers.json"
            reference.write_text("previous reference")
            with (
                patch.object(generate_barrier_references, "HERE", root),
                self.assertRaisesRegex(ValueError, f"{case_id}: image refinement"),
            ):
                generate_barrier_references.main()
            self.assertEqual(reference.read_text(), "previous reference")

    def test_european_references_retain_both_gaussian_tails(self):
        price = generate_european_references.price
        inputs = load_entries(HERE / "cases/european.json")["european-bsm-atm-call"]["inputs"]
        deep_in = inputs | {"strike": 80, "volatility": 0.01}
        deep_out = inputs | {"strike": 150, "rate": 0, "dividend": 0, "volatility": 0.02}
        for precision in (50, 80):
            with self.subTest(precision=precision):
                # Discounted forward spread with negligible put value.
                self.assertAlmostEqual(
                    float(price(deep_in, precision)), 21.92151337061841, delta=1e-13
                )
                # Independent double-precision erfc evaluation of the small call.
                self.assertAlmostEqual(
                    float(price(deep_out, precision)), 1.33167098374e-92, delta=1e-101
                )

    def test_reference_uncertainty_covers_refinement_and_float_rounding(self):
        validate = generate_european_references.validated_price
        coarse = Decimal("1.0000000000000002")
        fine = Decimal("1.0000000000000001")
        self.assertEqual(validate("rounding", coarse, fine, 2e-16), 1.0)
        with self.assertRaisesRegex(ValueError, "float conversion"):
            validate("rounding", coarse, fine, 1.5e-16)

    def test_european_generator_preserves_reference_when_float_rounding_exceeds_budget(
        self,
    ):
        case_id = "european-bsm-atm-call"
        case = load_entries(HERE / "cases/european.json")[case_id]
        case["inputs"].update(spot=10**9, strike=10**9)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "cases").mkdir()
            (root / "references").mkdir()
            (root / "cases/european.json").write_text(
                json.dumps({"schema_version": 1, "cases": [case]})
            )
            reference = root / "references/european.json"
            reference.write_text("previous reference")
            with (
                patch.object(generate_european_references, "HERE", root),
                self.assertRaisesRegex(ValueError, f"{case_id}: float conversion"),
            ):
                generate_european_references.main()
            self.assertEqual(reference.read_text(), "previous reference")

    def test_bundled_references_record_matching_case_inputs(self):
        cases = load_entries(HERE / "cases")
        references = load_entries(HERE / "references")
        self.assertEqual(cases.keys(), references.keys())
        for identifier, case in cases.items():
            with self.subTest(case=identifier):
                validate_reference_inputs(case, references[identifier])

    def test_asian_reference_requires_the_same_averaging_family(self):
        identifier = "geometric-asian-bsm-call"
        cases = load_entries(HERE / "cases/digitals_asian.json")
        reference = load_entries(HERE / "references/digitals_asian.json")[identifier]
        case = cases["arithmetic-asian-bsm-call"] | {"id": identifier}
        self.assertEqual(case["inputs"], reference["provenance"]["inputs"])
        with self.assertRaisesRegex(ValueError, "reference family"):
            validate_reference_inputs(case, reference)
        reference["provenance"].pop("family")
        with self.assertRaisesRegex(ValueError, "reference family"):
            validate_reference_inputs(cases[identifier], reference)

    def test_fd_report_cannot_replace_manifests(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            original = b'{"schema_version": 1, "cases": [{"id": "fixture"}]}\n'
            for name in ("cases", "references"):
                folder = root / name
                folder.mkdir()
                manifest = folder / "fd_bsm.json"
                manifest.write_bytes(original)
                with (
                    self.subTest(input=name),
                    patch("compare_fd_accuracy.HERE", root),
                    patch("run.command") as command,
                    self.assertRaises(SystemExit) as error,
                ):
                    compare_fd_accuracy(
                        [
                            "--baseline-executable",
                            sys.executable,
                            "--updated-executable",
                            sys.executable,
                            "--report",
                            str(manifest),
                        ]
                    )
                self.assertEqual(error.exception.code, 2)
                command.assert_not_called()
                self.assertEqual(manifest.read_bytes(), original)

    def test_fd_report_cannot_replace_adapters(self):
        with tempfile.TemporaryDirectory() as directory:
            baseline = Path(directory) / "baseline"
            updated = Path(directory) / "updated"
            for path in (baseline, updated):
                path.write_bytes(b"adapter")
                with self.subTest(adapter=path.name):
                    with self.assertRaises(SystemExit) as error:
                        compare_fd_accuracy(
                            [
                                "--baseline-executable",
                                str(baseline),
                                "--updated-executable",
                                str(updated),
                                "--report",
                                str(path),
                            ]
                        )
                    self.assertEqual(error.exception.code, 2)
                    self.assertEqual(path.read_bytes(), b"adapter")

    def test_local_vol_calibration_timeout_preserves_complete_report(self):
        cases = load_entries(HERE / "cases/fd_local_vol.json")
        references = load_entries(HERE / "references/fd_local_vol.json")
        previous = (HERE / "calibration/fd_local_vol.json").read_bytes()
        points = {
            point["spot"]: point["expected"]
            for point in json.loads(previous)["surface_points"]
        }
        first = next(iter(cases))

        def native(_executable, case, backend, _iterations):
            if case["id"] == "surface":
                return {"price": points[case["inputs"]["query_spot"]]}
            if case["id"] != first:
                raise TimeoutError("second case timed out")
            price = references[first]["value"]
            if case["profiles"][backend]["space"] == 10:
                price += 1
            return {"price": price}

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            report = root / "calibration/fd_local_vol.json"
            report.parent.mkdir()
            report.write_bytes(previous)
            for role in ("cases", "references"):
                document = Path(role) / "fd_local_vol.json"
                (root / document).parent.mkdir()
                (root / document).write_bytes((HERE / document).read_bytes())
            rust = root / "kiyosi"
            rust.write_text("Kiyosi adapter")
            (root / "build").mkdir()
            (root / "build/quantlib_bench").write_text("QuantLib adapter")
            with (
                patch.object(calibrate_local_vol, "HERE", root),
                patch("run.native_libraries"),
                patch("run.prebuilt_rust_executable", return_value=rust),
                patch("run.native", side_effect=native),
                self.assertRaisesRegex(TimeoutError, "second case timed out"),
            ):
                calibrate_local_vol.main()
            self.assertEqual(report.read_bytes(), previous)

    def test_interrupted_local_vol_reference_generation_preserves_all_rows(self):
        cases = load_entries(HERE / "cases/fd_local_vol.json")
        previous = (HERE / "references/fd_local_vol.json").read_bytes()
        first = next(iter(cases))

        def native(_executable, case, _backend, _iterations, *, warmup):
            self.assertFalse(warmup)
            if case["id"] != first:
                raise KeyboardInterrupt
            return {"price": 1.0}

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixture = root / "references/fd_local_vol.json"
            fixture.parent.mkdir()
            fixture.write_bytes(previous)
            manifest = root / "cases/fd_local_vol.json"
            manifest.parent.mkdir()
            manifest.write_bytes((HERE / "cases/fd_local_vol.json").read_bytes())
            with (
                patch.object(generate_local_vol_references, "HERE", root),
                patch.object(sys, "argv", ["generate_local_vol_references.py"]),
                patch("run.command", return_value="1.44"),
                patch("run.native", side_effect=native),
                self.assertRaises(KeyboardInterrupt),
            ):
                generate_local_vol_references.main()
            self.assertEqual(fixture.read_bytes(), previous)

    def test_focused_local_vol_update_rejects_a_shortened_manifest(self):
        case = next(iter(load_entries(HERE / "cases/fd_local_vol.json").values()))
        previous = (HERE / "references/fd_local_vol.json").read_bytes()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixture = root / "references/fd_local_vol.json"
            fixture.parent.mkdir()
            fixture.write_bytes(previous)
            manifest = root / "cases/fd_local_vol.json"
            manifest.parent.mkdir()
            manifest.write_text(json.dumps({"schema_version": 1, "cases": [case]}))
            with (
                patch.object(generate_local_vol_references, "HERE", root),
                patch.object(sys, "argv", ["generate", "--case", case["id"]]),
                patch.object(generate_local_vol_references, "generate") as generate,
                patch("sys.stderr", new_callable=io.StringIO) as stderr,
                self.assertRaises(SystemExit),
            ):
                generate_local_vol_references.main()
            self.assertIn("missing from the manifest", stderr.getvalue())
            generate.assert_not_called()
            self.assertEqual(fixture.read_bytes(), previous)

    def test_concurrent_local_vol_reference_generation_preserves_both_updates(self):
        cases = dict(list(load_entries(HERE / "cases/fd_local_vol.json").items())[:2])
        first, second = cases
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixture = root / "references/fd_local_vol.json"
            manifest = root / "cases/fd_local_vol.json"
            manifest.parent.mkdir()
            manifest.write_text(
                json.dumps({"schema_version": 1, "cases": list(cases.values())})
            )
            invocation = ["generate_local_vol_references.py", "--case", first]
            with (
                patch.object(generate_local_vol_references, "HERE", root),
                patch.object(sys, "argv", invocation),
                patch("run.command", return_value="1.44") as command,
                patch("run.native") as native,
            ):

                def price(_executable, case, _backend, _iterations, *, warmup):
                    self.assertFalse(warmup)
                    if case["id"] == first and native.call_count == 1:
                        command_count = command.call_count
                        with (
                            patch.object(sys, "argv", [*invocation[:2], second]),
                            patch("sys.stderr", new_callable=io.StringIO) as stderr,
                            self.assertRaises(SystemExit) as error,
                        ):
                            generate_local_vol_references.main()
                        self.assertEqual(error.exception.code, 2)
                        self.assertIn("generation is running", stderr.getvalue())
                        self.assertEqual(command.call_count, command_count)
                    return {"price": 11 if case["id"] == first else 21}

                native.side_effect = price
                generate_local_vol_references.main()
                with patch.object(sys, "argv", [*invocation[:2], second]):
                    generate_local_vol_references.main()
            rows = load_entries(fixture)
            self.assertEqual(
                {key: row["value"] for key, row in rows.items()},
                {
                    first: 11,
                    second: 21,
                },
            )

    def test_local_vol_reference_generation_preserves_edits_during_refinement(self):
        manifest = Path("cases/fd_local_vol.json")
        references = Path("references/fd_local_vol.json")
        cases = load_entries(HERE / manifest)
        selected, other = list(cases)[:2]
        originals = {
            path: (HERE / path).read_bytes() for path in (manifest, references)
        }
        for changed in (manifest, references):
            with (
                self.subTest(changed=changed.parent.name),
                tempfile.TemporaryDirectory() as directory,
            ):
                root = Path(directory)
                for path, contents in originals.items():
                    (root / path).parent.mkdir()
                    (root / path).write_bytes(contents)
                document = json.loads(originals[changed])
                identifier = selected if changed == manifest else other
                row = next(row for row in document["cases"] if row["id"] == identifier)
                if changed == manifest:
                    row["inputs"]["spot"] = 123
                else:
                    row["uncertainty"] *= 2
                edited = json.dumps(document).encode()

                def price(*_, warmup, path=root / changed, contents=edited):
                    self.assertFalse(warmup)
                    path.write_bytes(contents)
                    return {"price": 11.0}

                with (
                    patch.object(generate_local_vol_references, "HERE", root),
                    patch.object(
                        sys,
                        "argv",
                        ["generate_local_vol_references.py", "--case", selected],
                    ),
                    patch("run.command", return_value="1.44"),
                    patch("run.native", side_effect=price),
                    patch("builtins.print"),
                    self.assertRaisesRegex(
                        RuntimeError,
                        f"reference input changed: .*{changed.parent.name}",
                    ),
                ):
                    generate_local_vol_references.main()
                for path, contents in originals.items():
                    self.assertEqual(
                        (root / path).read_bytes(),
                        edited if path == changed else contents,
                    )

    def test_heston_probe_rejects_extra_cases_before_replacing_references(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            manifest = root / "cases/heston.json"
            manifest.parent.mkdir()
            data = json.loads((HERE / "cases/heston.json").read_bytes())
            data["cases"].append(data["cases"][0] | {"id": "extra-call"})
            manifest.write_text(json.dumps(data))
            reference = root / "references/heston.json"
            reference.parent.mkdir()
            reference.write_text("previous reference")
            with (
                patch.object(generate_heston_references, "HERE", root),
                patch("run.command", return_value="1.44"),
                self.assertRaisesRegex(RuntimeError, "fixed independent reference probe"),
            ):
                generate_heston_references.main()
            self.assertEqual(reference.read_text(), "previous reference")

    def test_concurrent_heston_reference_generation_preserves_progress(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            manifest = root / "cases/heston.json"
            manifest.parent.mkdir()
            manifest.write_bytes((HERE / "cases/heston.json").read_bytes())
            progress = root / "build/heston-refinements.jsonl"
            completed = []
            attempted_overlap = False

            def command(argv):
                nonlocal attempted_overlap
                if argv == ["quantlib-config", "--version"]:
                    return "1.44"
                if Path(argv[0]).name != "heston_reference":
                    return ""
                if len(completed) == 1 and not attempted_overlap:
                    attempted_overlap = True
                    previous = progress.read_bytes()
                    with self.assertRaisesRegex(RuntimeError, "generation is running"):
                        generate_heston_references.main()
                    self.assertEqual(progress.read_bytes(), previous)
                completed.append(dict(item.split("=", 1) for item in argv[1:]))
                return json.dumps({"price": 10.0})

            with (
                patch.object(generate_heston_references, "HERE", root),
                patch("run.command", side_effect=command),
                patch("sys.stdout", new_callable=io.StringIO),
            ):
                generate_heston_references.main()
            rows = [json.loads(line) for line in progress.read_text().splitlines()]
            self.assertEqual(len(rows), 14)
            self.assertEqual(
                [
                    {key: str(value) for key, value in row["parameters"].items()}
                    for row in rows
                ],
                completed,
            )
            references = load_entries(root / "references/heston.json")
            cases = load_entries(manifest)
            self.assertEqual(
                {key: row["provenance"]["inputs"] for key, row in references.items()},
                {key: case["inputs"] for key, case in cases.items()},
            )

    def test_inaccurate_local_vol_reference_preserves_existing_report(self):
        cases = load_entries(HERE / "cases/fd_local_vol.json")
        previous = (HERE / "references/fd_local_vol.json").read_bytes()
        first = next(iter(cases))
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixture = root / "references/fd_local_vol.json"
            fixture.parent.mkdir()
            fixture.write_bytes(previous)
            manifest = root / "cases/fd_local_vol.json"
            manifest.parent.mkdir()
            manifest.write_text(
                json.dumps({"schema_version": 1, "cases": [cases[first]]})
            )
            with (
                patch.object(generate_local_vol_references, "HERE", root),
                patch.object(sys, "argv", ["generate_local_vol_references.py"]),
                patch("run.command", return_value="1.44"),
                patch(
                    "run.native", side_effect=({"price": p} for p in (1, 1, 2, 2, 2, 2))
                ),
                self.assertRaisesRegex(ValueError, f"{first}: reference uncertainty"),
            ):
                generate_local_vol_references.main()
            self.assertEqual(fixture.read_bytes(), previous)

    def test_fd_accuracy_rejects_wrong_library_before_measurement(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            baseline, updated = root / "baseline", root / "updated"
            baseline.touch()
            updated.touch()
            report = root / "comparison.json"
            for role in ("baseline", "updated"):
                info = {"baseline": FD_INFO, "updated": FD_INFO}
                info[role] = FD_INFO | {"library": "QuantLib"}
                with (
                    self.subTest(role=role),
                    patch("run.command", side_effect=map(json.dumps, info.values())),
                    patch("run.measure") as measure,
                    self.assertRaisesRegex(ValueError, f"wrong native library for {role}"),
                ):
                    compare_fd_accuracy(
                        [
                            "--baseline-executable",
                            str(baseline),
                            "--updated-executable",
                            str(updated),
                            "--report",
                            str(report),
                        ]
                    )
                measure.assert_not_called()
                self.assertFalse(report.exists())

    def test_fd_accuracy_times_each_distinct_comparison_once(self):
        measurement = {
            "status": "passed",
            "sample_order": [["quantlib", "kiyosi"]],
            "backends": {
                "kiyosi": {
                    "timing": {"median_ns": 1000},
                    "accuracy": {"absolute_error": 0.002},
                },
                "quantlib": {
                    "timing": {"median_ns": 1000},
                    "accuracy": {"absolute_error": 0.001},
                },
            },
        }
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory) / "reports" / "comparison.json"
            with (
                patch(
                    "compare_fd_accuracy.os.sched_getaffinity",
                    return_value={0},
                    create=True,
                ),
                patch("compare_fd_accuracy.os.sched_setaffinity", create=True),
                patch("run.command", return_value=json.dumps(FD_INFO)),
                patch("run.measure", return_value=measurement) as measure,
            ):
                compare_fd_accuracy(
                    [
                        "--baseline-executable",
                        sys.executable,
                        "--updated-executable",
                        sys.executable,
                        "--report",
                        str(report),
                    ]
                )
            document = json.loads(report.read_text())
        self.assertTrue(document["passed"])
        self.assertEqual(measure.call_count, 8)
        for row in document["cases"]:
            for comparison in row["comparisons"].values():
                self.assertEqual(comparison["sample_order"], [["after", "before"]])
        self.assertEqual(
            {row["id"]: set(row["comparisons"]) for row in document["cases"]},
            {
                f"{prefix}-{product}": comparisons
                for prefix in ("fd-bsm", "fd-local-vol")
                for product, comparisons in (
                    (
                        "european-call",
                        {"call_policy", "core_explicit", "core_selected"},
                    ),
                    ("down-out-call", {"core_explicit"}),
                )
            },
        )

    def test_local_vol_reference_probes_match_calibrated_grids(self):
        cases = load_entries(HERE / "cases/fd_local_vol.json")
        calibration = load_entries(HERE / "calibration/fd_local_vol.json")
        for identifier, case in cases.items():
            with self.subTest(case=identifier):
                profile = case["profiles"]["kiyosi"]
                probes = calibrate_local_vol.reference_probes(case)
                self.assertEqual(
                    {name: profile | changes for name, changes in probes.items()},
                    {
                        name: row["profile"]
                        for name, row in calibration[identifier]["backends"]["kiyosi"].items()
                        if name.startswith("reference_")
                    },
                )

    def test_fd_domain_probes_only_change_active_grids(self):
        bsm = load_entries(HERE / "cases/fd_bsm.json")
        local = load_entries(HERE / "cases/fd_local_vol.json")
        for cases, prefix in ((bsm, "fd-bsm"), (local, "fd-local-vol")):
            self.assertEqual(
                domain_probes(cases[f"{prefix}-european-call"])["explicit_boundary"],
                {"upper": 400},
            )
            self.assertEqual(
                domain_probes(cases[f"{prefix}-down-out-call"]),
                {"domain_constant_spacing": {"upper": 600, "space": 1002}},
            )
            for product in ("up-no-touch-asset-expiry", "up-one-touch-cash-hit"):
                self.assertEqual(domain_probes(cases[f"{prefix}-{product}"]), {})
        continuation = domain_probes(local["fd-local-vol-terminal-up-in-asset"])
        self.assertEqual(
            continuation["domain_constant_spacing"], {"upper": 600, "space": 800}
        )
        self.assertGreater(continuation["continuation_constant_spacing"]["space"], 800)

    def test_fd_accuracy_preserves_report_if_an_executable_changes_during_measurement(self):
        references = load_entries(HERE / "references")
        with tempfile.TemporaryDirectory() as directory:
            baseline = Path(directory) / "baseline"
            updated = Path(directory) / "updated"
            report = Path(directory) / "comparison.json"
            baseline.write_bytes(b"baseline")
            updated.write_bytes(b"before")
            previous = b'{"passed": true}\n'
            report.write_bytes(previous)

            def native(executable, case, backend, iterations, *, warmup=True):
                if executable == updated:
                    updated.write_bytes(b"after")
                price = references[case["id"]]["value"]
                if backend == "kiyosi":
                    price -= 0.00001
                return {
                    "price": price,
                    "elapsed_ns": 20_000_000,
                    "iterations": iterations,
                }

            with (
                patch(
                    "compare_fd_accuracy.os.sched_getaffinity",
                    return_value={0},
                    create=True,
                ),
                patch("compare_fd_accuracy.os.sched_setaffinity", create=True),
                patch("run.command", return_value=json.dumps(FD_INFO)),
                patch("run.native", side_effect=native),
                self.assertRaisesRegex(RuntimeError, "executables changed"),
            ):
                compare_fd_accuracy(
                    [
                        "--baseline-executable",
                        str(baseline),
                        "--updated-executable",
                        str(updated),
                        "--report",
                        str(report),
                    ]
                )
            self.assertEqual(report.read_bytes(), previous)

    def test_fd_call_policy_uses_baseline_capabilities_for_both_runs(self):
        references = load_entries(HERE / "references")

        def native(_executable, case, backend, iterations, *, warmup=True):
            price = references[case["id"]]["value"]
            if backend == "kiyosi":
                price -= 0.00001
            return {"price": price, "elapsed_ns": 20_000_000, "iterations": iterations}

        with tempfile.TemporaryDirectory() as directory:
            baseline = Path(directory) / "baseline"
            updated = Path(directory) / "updated"
            report = Path(directory) / "comparison.json"
            baseline.touch()
            updated.touch()
            with (
                patch(
                    "compare_fd_accuracy.os.sched_getaffinity",
                    return_value={0},
                    create=True,
                ),
                patch("compare_fd_accuracy.os.sched_setaffinity", create=True),
                patch(
                    "run.command",
                    side_effect=[
                        json.dumps(FD_INFO),
                        json.dumps(FD_INFO | {"families": ["fd_local_vol"]}),
                        "revision",
                        "cpu",
                    ],
                ),
                patch("run.native", side_effect=native),
                self.assertRaisesRegex(SystemExit, "FD accuracy/latency target failed"),
            ):
                compare_fd_accuracy(
                    [
                        "--baseline-executable",
                        str(baseline),
                        "--updated-executable",
                        str(updated),
                        "--report",
                        str(report),
                    ]
                )
            document = json.loads(report.read_text())
        comparisons = next(
            row["comparisons"]
            for row in document["cases"]
            if row["id"] == "fd-bsm-european-call"
        )
        self.assertTrue(comparisons["call_policy"]["accuracy_improved"])
        self.assertEqual(
            comparisons["core_explicit"]["failure"]["status"], "unsupported"
        )

    def run_suite(
        self,
        *,
        remove=(),
        patch=None,
        missing_family=None,
        missing_reference=None,
        single_rollback=True,
    ):
        cases = [
            case
            for path in sorted((HERE / "cases").glob("*.json"))
            for case in json.loads(path.read_text())["cases"]
        ]
        families = sorted({case["family"] for case in cases})
        cases = [case for case in cases if case["id"] not in remove]
        for case in cases:
            if patch:
                patch(case)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binaries = []
            for backend in ("kiyosi", "quantlib"):
                binary = root / backend
                library = "QuantLib" if backend == "quantlib" else "kiyosi"
                supported = [
                    family for family in families if (backend, family) != missing_family
                ]
                registry = {
                    "library": library,
                    "version": "1.44",
                    "families": supported,
                }
                if backend == "kiyosi" and single_rollback:
                    registry["fd_greeks_single_rollback"] = True
                write_python_adapter(
                    binary,
                    "import json,sys\n"
                    "if sys.argv[1:] == ['--info']:\n"
                    f" print(json.dumps({registry!r}))\n"
                    "else:\n"
                    # Deliberately inaccurate: this coverage test never runs ensembles/timing.
                    " family = dict(arg.split('=', 1) for arg in sys.argv[1:])['family']\n"
                    f" greeks = dict.fromkeys({GREEK_BUNDLES!r}.get(family, ()), 0)\n"
                    " print(json.dumps({'price':-10000,'elapsed_ns':1,'iterations':1,'warmup_iterations':3,'greeks':greeks}))\n",
                )
                binaries.append(binary)
            manifest = root / "cases.json"
            manifest.write_text(json.dumps({"schema_version": 1, "cases": cases}))
            references = root / "references.json"
            references.write_text(
                json.dumps(
                    {
                        "schema_version": 1,
                        "cases": [
                            {
                                "id": case["id"],
                                "value": 0,
                                "uncertainty": 0,
                                "greeks": {
                                    name: {"value": 0, "uncertainty": 0}
                                    for name in GREEK_BUNDLES.get(case["family"], ())
                                },
                                "provenance": {
                                    "family": case["family"],
                                    "inputs": case["inputs"],
                                    "method": "command fixture",
                                },
                            }
                            for case in cases
                            if case["id"] != missing_reference
                        ],
                    }
                )
            )
            report = root / "report.json"
            result = subprocess.run(
                [
                    sys.executable,
                    str(HERE / "run.py"),
                    "--no-build",
                    "--validate-only",
                    "--rust-executable",
                    str(binaries[0]),
                    "--quantlib-executable",
                    str(binaries[1]),
                    "--cases",
                    str(manifest),
                    "--references",
                    str(references),
                    "--report",
                    str(report),
                ],
                capture_output=True,
                text=True,
                check=False,
                timeout=600,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertTrue(report.exists(), result.stderr)
            return json.loads(report.read_text())

    def test_required_inventory_matches_all_committed_semantics(self):
        report = self.run_suite()
        self.assertEqual(report["coverage"]["required_cells"], 54)
        self.assertEqual(report["coverage"]["covered_cells"], 54)
        self.assertEqual(len(report["coverage"]["eligible_engines"]), 20)
        self.assertEqual(len(report["cases"]), 67)
        cells = report["coverage"]["cells"]
        self.assertEqual(len(cells), 54)
        for cell in cells:
            with self.subTest(cell=cell):
                self.assertEqual(
                    cell["native_support"], {"kiyosi": True, "quantlib": True}
                )

    def test_deleted_cell_survives_as_explicit_missing_row(self):
        report = self.run_suite(
            remove=("arithmetic-asian-bsm-call", "arithmetic-asian-bsm-put")
        )
        self.assertEqual(report["coverage"]["covered_cells"], 53)
        missing = [
            row for row in report["cases"] if row["status"] == "missing_coverage"
        ]
        self.assertEqual(len(missing), 1)
        self.assertEqual(
            missing[0]["engine"], "TurnbullWakemanArithmeticAveragePriceEngine"
        )
        self.assertIsNone(missing[0]["ratio"])

    def test_price_case_cannot_cover_missing_greeks_request(self):
        report = self.run_suite(remove=("fd-bsm-american-put-greeks",))
        cells = {cell["id"]: cell["cases"] for cell in report["coverage"]["cells"]}
        self.assertIn("fd-bsm-american-put", cells["fd_bsm/vanilla/american"])
        self.assertEqual(cells["fd_bsm_greeks/vanilla/american"], [])
        rows = {row["id"]: row for row in report["cases"]}
        self.assertEqual(
            rows["required:fd_bsm_greeks/vanilla/american"]["status"],
            "missing_coverage",
        )

    def test_price_profiles_cannot_change_contract_or_market_inputs(self):
        changes = {
            "fd-bsm-european-call": ("exercise", "american"),
            "fd-local-vol-european-call": ("exercise", None),
            "crr-bsm-european-call": ("exercise", None),
            "european-bsm-atm-call": ("spot", 110),
        }

        def move_input(case):
            if case["id"] in changes:
                key, replacement = changes[case["id"]]
                value = case["inputs"].pop(key)
                if replacement is not None:
                    case["profiles"]["kiyosi"][key] = replacement
                    case["profiles"]["quantlib"][key] = value

        report = self.run_suite(patch=move_input)
        rows = {row["id"]: row for row in report["cases"]}
        for identifier in changes:
            with self.subTest(case=identifier):
                self.assertEqual(rows[identifier]["status"], "unsupported")
                self.assertEqual(rows[identifier]["backends"], {})
        cells = {cell["id"]: cell["cases"] for cell in report["coverage"]["cells"]}
        self.assertEqual(cells["fd_bsm/vanilla/european"], [])

    def test_american_greek_exercise_in_profiles_cannot_cover_european_cell(self):
        american = "fd-bsm-american-put-greeks"
        european = "fd-bsm-european-call-greeks"

        def move_exercise(case):
            if case["id"] == american:
                exercise = case["inputs"].pop("exercise")
                for profile in case["profiles"].values():
                    profile["exercise"] = exercise

        report = self.run_suite(remove=(european,), patch=move_exercise)
        rows = {row["id"]: row for row in report["cases"]}
        self.assertEqual(report["coverage"]["covered_cells"], 52)
        self.assertEqual(
            rows["required:fd_bsm_greeks/vanilla/european"]["status"],
            "missing_coverage",
        )
        self.assertEqual(rows[american]["status"], "unsupported")
        self.assertEqual(rows[american]["backends"], {})
        self.assertIsNone(rows[american]["ratio"])

    def test_analytic_greeks_require_shared_inputs_and_empty_profiles(self):
        mismatched = "european-bsm-atm-call-greeks"
        missing_input = "european-bsm-itm-call-greeks"
        extra_setting = "european-bsm-otm-put-greeks"

        def change_arguments(case):
            if case["id"] == mismatched:
                case["inputs"].pop("option")
                case["inputs"].pop("spot")
                case["inputs"]["volatility"] = 0.01
                case["profiles"]["kiyosi"] = {"option": "call", "spot": 80}
                case["profiles"]["quantlib"] = {"option": "put", "spot": 120}
            elif case["id"] == missing_input:
                case["inputs"].pop("rate")
            elif case["id"] == extra_setting:
                case["profiles"]["kiyosi"]["time"] = 400

        report = self.run_suite(patch=change_arguments)
        rows = {row["id"]: row for row in report["cases"]}
        for case_id in (mismatched, missing_input, extra_setting):
            with self.subTest(case_id=case_id):
                self.assertEqual(rows[case_id]["status"], "unsupported")
                self.assertEqual(rows[case_id]["backends"], {})
                self.assertIsNone(rows[case_id]["ratio"])
        self.assertEqual(
            rows["required:european_bsm_greeks/vanilla/european"]["status"],
            "missing_coverage",
        )

    def test_reused_rust_adapter_requires_single_rollback_support_for_fd_greeks(self):
        report = self.run_suite(single_rollback=False)
        rows = {row["id"]: row for row in report["cases"]}
        for case_id in ("fd-bsm-european-call-greeks", "fd-bsm-american-put-greeks"):
            with self.subTest(case_id=case_id):
                row = rows[case_id]
                self.assertEqual(row["status"], "unsupported")
                self.assertIn("requires single-rollback Greeks support", row["error"])
                self.assertEqual(row["backends"], {})
                self.assertIsNone(row["ratio"])
        for cell in report["coverage"]["cells"]:
            if cell["family"] == "fd_bsm_greeks":
                self.assertEqual(
                    cell["native_support"], {"kiyosi": False, "quantlib": True}
                )
        self.assertEqual(rows["fd-bsm-european-call"]["status"], "accuracy_failed")
        self.assertEqual(
            rows["european-bsm-atm-call-greeks"]["status"], "accuracy_failed"
        )

    def test_labels_cannot_hide_wrong_model_engine_product_exercise_or_settlement(self):
        def patch(case):
            if case["id"] == "digital-bsm-cash-call":
                case["engine"] = "AnalyticEuropeanEngine"
            if case["id"] == "fd-local-vol-american-put":
                case["model"] = "bsm"
            if case["id"] == "fd-bsm-cash-digital-call":
                case["inputs"]["product"] = "vanilla"
            if case["id"] == "crr-bsm-american-put":
                case["inputs"]["exercise"] = "european"
            if case["id"] == "touch-up-in-asset-hit":
                case["inputs"]["settlement"] = "expiry"

        report = self.run_suite(patch=patch)
        self.assertEqual(report["coverage"]["covered_cells"], 49)
        self.assertEqual(
            sum(row["status"] == "missing_coverage" for row in report["cases"]), 5
        )
        self.assertEqual(
            sum(row["status"] == "unsupported" for row in report["cases"]), 3
        )

    def test_each_native_registry_is_checked_without_omitting_later_cases(self):
        for backend in ("kiyosi", "quantlib"):
            with self.subTest(backend=backend):
                report = self.run_suite(missing_family=(backend, "digital_bsm"))
                rows = {row["id"]: row for row in report["cases"]}
                self.assertEqual(rows["digital-bsm-cash-call"]["status"], "unsupported")
                self.assertIn(
                    backend + "/digital_bsm", rows["digital-bsm-cash-call"]["error"]
                )
                self.assertEqual(
                    rows["crr-bsm-down-out-call"]["status"], "accuracy_failed"
                )
                self.assertEqual(len(rows), 67)

    def test_missing_reference_keeps_row_and_later_results(self):
        report = self.run_suite(missing_reference="mc-american-put")
        self.assertEqual(report["cases"][0]["error"], "missing reference")
        self.assertEqual(report["cases"][-1]["status"], "accuracy_failed")
        self.assertEqual(len(report["cases"]), 67)


if __name__ == "__main__":
    unittest.main()
