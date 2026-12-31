#!/usr/bin/env python3
"""Regenerate offline quadrature/CRR reference and refinement evidence."""

import copy
import datetime
import json
import os
import shlex
from decimal import Decimal, localcontext

from generate_barrier_references import reference as barrier_price
from generate_digitals_asian_references import price as digital_price
from generate_european_references import price as vanilla_price
from generate_european_references import validated_price
from run import (
    HERE,
    ROOT,
    build_rust,
    check_executable_fingerprints,
    command,
    executable_fingerprints,
    load_entries,
    load_reference_cases,
    lock_reference_probe,
    native,
    native_libraries,
    prebuilt_rust_executable,
    reference_values,
    validate_reference,
    validate_reference_inputs,
    write_calibration_report,
)

NUMERICAL_REFERENCE = "references/numerical.json"
AMERICAN_REFERENCE_UNCERTAINTY = 5e-5
# Both native American reference probes price this fixed scenario.
AMERICAN_PROBE_INPUTS = {
    "spot": 100,
    "strike": 100,
    "rate": 0.05,
    "dividend": 0.02,
    "volatility": 0.2,
    "option": "put",
    "exercise": "american",
    "valuation": "2025-01-01",
    "expiry": "2026-01-01",
}


def load_american_reference(root, case, *, contents=None):
    """Read American finite-difference evidence from the reference bundle."""
    reference = load_entries(root / NUMERICAL_REFERENCE, contents=contents)[
        "crr-bsm-american-put"
    ]
    inputs = case["inputs"].copy()
    if inputs.get("product") == "vanilla":
        del inputs["product"]
    if case["family"] == "mc_american_bsm":
        inputs.setdefault("exercise", "american")
    validate_reference_inputs({**case, "inputs": inputs}, reference)
    value, uncertainty = reference_values(reference)
    evidence = reference["provenance"]["evidence"]
    if value != evidence["quantlib_first_order_time_extrapolation"]:
        raise ValueError("American reference value differs from extrapolation")
    return value, uncertainty, evidence


def analytic(inputs, precision):
    """Evaluate binary and down-out reflection formulas independently in Decimal."""
    if "payoff" in inputs:
        digital = {
            "family": "digital_bsm",
            "inputs": inputs | {"payout": inputs["payoff"]},
        }
        return digital_price(digital, precision)
    if "barrier" not in inputs:
        return vanilla_price(inputs, precision)
    numeric = {
        name: Decimal(str(inputs[name]))
        for name in ("spot", "strike", "rate", "dividend", "volatility", "barrier")
    }
    if (
        inputs["barrier_type"] != "down_out"
        or inputs["option"] != "call"
        or numeric["barrier"] >= min(numeric["spot"], numeric["strike"])
    ):
        raise ValueError(
            "reflection reference requires a down-and-out call with barrier below spot and strike"
        )
    barrier = {
        "family": "single_barrier_bsm",
        "inputs": inputs
        | numeric
        | {"direction": "down", "activation": "out", "rebate": 0},
    }
    elapsed_days = (
        datetime.date.fromisoformat(inputs["expiry"])
        - datetime.date.fromisoformat(inputs["valuation"])
    ).days
    with localcontext() as context:
        context.prec = precision
        return barrier_price(barrier, elapsed_days=elapsed_days)


def american_reference(output):
    """Cross-check independent native FD solvers over time, space and domain."""
    config = shlex.split(os.environ.get("QUANTLIB_CONFIG", "quantlib-config"))
    if command([*config, "--version"]) != "1.44":
        raise ValueError("QuantLib 1.44 required for reference generation")
    compiler = [
        *shlex.split(os.environ.get("CXX", "c++")),
        "-std=c++17",
        "-O3",
        "-DNDEBUG",
        *shlex.split(command([*config, "--cflags"])),
        str((HERE / "calibration/american_reference.cpp").relative_to(ROOT)),
        "-o",
        str(output.relative_to(ROOT)),
        *shlex.split(command([*config, "--libs"])),
    ]
    command(compiler)
    reference_binary, _ = build_rust("quantlib_bench_references")
    probes = {"quantlib": output, "kiyosi": reference_binary}
    fingerprints = executable_fingerprints(probes)
    ql = [json.loads(line) for line in command([str(output)]).splitlines()]
    rust = [json.loads(line) for line in command([str(reference_binary)]).splitlines()]
    check_executable_fingerprints(probes, fingerprints, "American reference pricing")
    ql_extrapolated = 2 * ql[-1]["price"] - ql[-2]["price"]
    rust_extrapolated = 2 * rust[4]["price"] - rust[3]["price"]
    evidence = {
        "scenario": {
            **AMERICAN_PROBE_INPUTS,
            "maturity_years": 1,
        },
        "quantlib_version": "1.44",
        "quantlib_build_command": compiler,
        "quantlib_source": "benchmarks/quantlib/calibration/american_reference.cpp",
        "kiyosi_source": "benchmarks/quantlib/rust/src/bin/quantlib_bench_references.rs",
        "quantlib_controls": "CrankNicolson; dampingSteps=2; automatic mesher domain (not publicly adjustable)",
        "kiyosi_controls": "Rannacher; concentrated log-spot grid; domain refinements preserve mean log spacing up to interval rounding",
        "quantlib_fd": ql,
        "kiyosi_fd": rust,
        "quantlib_first_order_time_extrapolation": ql_extrapolated,
        "kiyosi_first_order_time_extrapolation": rust_extrapolated,
        "independent_extrapolation_difference": abs(
            ql_extrapolated - rust_extrapolated
        ),
        "quantlib_last_time_delta": abs(ql[-1]["price"] - ql[-2]["price"]),
        "kiyosi_last_time_delta": abs(rust[4]["price"] - rust[3]["price"]),
        "quantlib_last_space_delta": abs(ql[2]["price"] - ql[1]["price"]),
        "kiyosi_last_space_delta": abs(rust[2]["price"] - rust[1]["price"]),
        "kiyosi_domain_span": max(
            abs(row["price"] - rust[4]["price"]) for row in rust[5:]
        ),
        "uncertainty_policy": "5e-5 conservative numerical uncertainty; covers independent extrapolation difference, last temporal changes, spatial changes and domain span; not a rigorous error bound",
    }
    for key, tolerance in (
        ("independent_extrapolation_difference", 1e-5),
        ("quantlib_last_time_delta", AMERICAN_REFERENCE_UNCERTAINTY),
        ("kiyosi_last_time_delta", AMERICAN_REFERENCE_UNCERTAINTY),
        ("quantlib_last_space_delta", 1e-5),
        ("kiyosi_last_space_delta", 1e-5),
        ("kiyosi_domain_span", 1e-5),
    ):
        if not evidence[key] < tolerance:
            raise ValueError(
                f"American reference {key} exceeds tolerance {tolerance}: {evidence[key]}"
            )
    return ql_extrapolated, evidence


def main():
    """Save references and actual native results; never called by normal runs."""
    executable = HERE / "build/american_reference"
    with lock_reference_probe(executable, "American"):
        calibrate(executable)


def calibrate(executable):
    case_path = HERE / "cases/numerical.json"
    output = HERE / NUMERICAL_REFERENCE
    cases, snapshots = load_reference_cases(case_path, output)
    for case in cases.values():
        if case["inputs"].get("exercise") == "american":
            validate_reference_inputs(
                case, {"provenance": {"inputs": AMERICAN_PROBE_INPUTS}}
            )
    american_value, american_evidence = american_reference(executable)
    references = []
    calibration = {
        "quantlib_version": "1.44",
        "source_revision": command(["git", "rev-parse", "HEAD"]),
        "source_dirty_state": command(["git", "status", "--porcelain"]),
        "utc": datetime.datetime.now(datetime.UTC).isoformat(),
        "cases": [],
    }
    binaries = {
        "kiyosi": prebuilt_rust_executable(),
        "quantlib": HERE / "build/quantlib_bench",
    }
    fingerprints = executable_fingerprints(binaries)
    native_libraries(binaries)
    for case in cases.values():
        if case["inputs"].get("exercise") == "american":
            value, uncertainty = american_value, AMERICAN_REFERENCE_UNCERTAINTY
            provenance = {
                "method": "QuantLib 1.44 FD first-order time extrapolation, independently checked against Rust FD with separate space/time/domain refinements",
                "source": "benchmarks/quantlib/calibration/american_reference.cpp",
                "evidence": american_evidence,
            }
        else:
            barrier = "barrier" in case["inputs"]
            precisions = [110, 130] if barrier else [50, 80]
            coarse, fine = (analytic(case["inputs"], digits) for digits in precisions)
            uncertainty = 1e-13
            value = validated_price(case["id"], coarse, fine, uncertainty)
            precision_difference = abs(fine - coarse)
            if precision_difference >= Decimal("1e-45"):
                raise ValueError(
                    f"{case['id']}: Decimal reference failed the precision check"
                )
            provenance = {
                "method": (
                    "Independent Decimal BSM absorbing-density reference with bounded Gaussian tails"
                    if barrier
                    else "Independent Decimal BSM closed form with Gaussian power series and continued-fraction tails"
                ),
                "source": (
                    "benchmarks/quantlib/generate_barrier_references.py"
                    if barrier
                    else "benchmarks/quantlib/calibrate_numerical.py"
                ),
                "evidence": {
                    "precision_digits": precisions,
                    "decimal_value": str(fine),
                    "precision_difference": str(precision_difference),
                },
            }
        reference = {
            "id": case["id"],
            "value": value,
            "uncertainty": uncertainty,
            "provenance": {"inputs": case["inputs"], **provenance},
        }
        budget = validate_reference(case, reference)
        references.append(reference)
        row = {
            "id": case["id"],
            "budget": budget,
            "reference": value,
            "reference_uncertainty": uncertainty,
            "backends": {},
        }
        for backend, binary in binaries.items():
            selected = native(binary, case, backend, 1)
            error = abs(selected["price"] - value)
            passed = error + uncertainty <= budget
            if not passed:
                raise RuntimeError(
                    f"{case['id']}/{backend}: error {error} plus reference uncertainty "
                    f"{uncertainty} exceeds budget {budget}"
                )
            rows = []
            if case["family"].startswith("quadrature"):
                profiles = (
                    []
                    if backend == "quantlib"
                    else [
                        case["profiles"][backend] | {key: setting}
                        for key, settings in (
                            ("asset_step_count", (256, 512, 1024, 2048)),
                            ("integration_standard_deviations", (8, 10, 12)),
                        )
                        for setting in settings
                    ]
                )
            else:
                counts = (255, 256, 511, 512, 1023, 1024, 2047, 2048, 4095, 4096)
                if case["family"] == "crr_barrier":
                    counts += (8191, 8192)
                profiles = [{"step_count": count} for count in counts]
            for profile in profiles:
                if profile == case["profiles"][backend]:
                    continue
                refined = copy.deepcopy(case)
                refined["profiles"][backend] = profile
                result = native(binary, refined, backend, 1)
                rows.append(
                    {
                        "profile": profile,
                        "price": result["price"],
                        "absolute_error": abs(result["price"] - value),
                    }
                )
            row["backends"][backend] = {
                "selected_profile": case["profiles"][backend],
                "selected_price": selected["price"],
                "absolute_error": error,
                "passed": passed,
                "refinements": rows,
            }
            if not profiles:
                row["backends"][backend]["fixed_integration"] = (
                    "5000 trapezoid intervals; native IntegralEngine exposes no controls; actual error checked independently"
                )
        calibration["cases"].append(row)
        print(
            case["id"],
            {key: entry["absolute_error"] for key, entry in row["backends"].items()},
        )

    write_calibration_report(
        output,
        {"schema_version": 1, "cases": references, "calibration": calibration},
        snapshots,
        binaries,
        fingerprints,
        operation="numerical calibration",
    )


if __name__ == "__main__":
    main()
