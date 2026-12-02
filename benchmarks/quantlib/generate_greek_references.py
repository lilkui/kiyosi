"""Generate price and Greek references outside the measured adapters."""

import datetime
import json
import os
import shlex
import tempfile
from decimal import Decimal, localcontext
from itertools import pairwise
from pathlib import Path

from generate_european_references import PI, normal_cdf
from run import (
    command,
    finite_float,
    load_entries,
    load_reference_cases,
    reject_constant,
    validate_reference_inputs,
    write_reference_report,
)

HERE = Path(__file__).resolve().parent


def european_greeks(inputs, precision):
    """Differentiate the flat BSM closed form using independent Decimal arithmetic."""
    with localcontext() as context:
        context.prec = precision
        s, k, r, q, sigma = (
            Decimal(str(inputs[name]))
            for name in ("spot", "strike", "rate", "dividend", "volatility")
        )
        days = (
            datetime.date.fromisoformat(inputs["expiry"])
            - datetime.date.fromisoformat(inputs["valuation"])
        ).days
        t = Decimal(days) / 365
        root = t.sqrt()
        width = sigma * root
        d1 = ((s / k).ln() + (r - q + sigma * sigma / 2) * t) / width
        d2 = d1 - width
        sign = {"call": 1, "put": -1}[inputs["option"]]
        dq, dr = (-q * t).exp(), (-r * t).exp()
        density = (-(d1 * d1) / 2).exp() / (2 * PI).sqrt()
        delta = sign * dq * normal_cdf(sign * d1)
        rho = sign * k * t * dr * normal_cdf(sign * d2)
        dividend_rho = -s * t * delta
        return {
            "delta": delta,
            "gamma": dq * density / (s * width),
            "theta": -s * dq * density * sigma / (2 * root)
            - (r * rho + q * dividend_rho) / t,
            "vega": s * dq * density * root,
            "rho": rho,
            "dividend_rho": dividend_rho,
        }


def european_reference(inputs, requested):
    """Check precision escalation and conversion for each signed Greek."""
    coarse, fine = (european_greeks(inputs, digits) for digits in (50, 80))
    uncertainty = 1e-13
    values = {}
    differences = {}
    with localcontext() as context:
        context.prec = 100
        for name in requested:
            value = float(fine[name])
            difference = abs(fine[name] - coarse[name])
            if difference + abs(Decimal.from_float(value) - fine[name]) > Decimal(
                str(uncertainty)
            ):
                raise ValueError(f"{name} precision refinement exceeds uncertainty")
            values[name] = {"value": value, "uncertainty": uncertainty}
            differences[name] = str(difference)
    return values, {
        "method": "Independent BSM closed-form derivatives with Decimal Gaussian integration",
        "precision_digits": [50, 80],
        "decimal_values": {name: str(fine[name]) for name in requested},
        "precision_differences": differences,
    }


def american_reference(inputs, price_reference, requested):
    """Extrapolate exercise-boundary stencils and check separate FD refinements."""
    config = shlex.split(os.environ.get("QUANTLIB_CONFIG", "quantlib-config"))
    if command([*config, "--version"]) != "1.44":
        raise ValueError(
            "QuantLib 1.44 required for American Greek reference generation"
        )
    source = HERE / "calibration/american_greeks_reference.cpp"
    with tempfile.TemporaryDirectory() as temporary:
        executable = Path(temporary) / "american_greeks_reference"
        command(
            [
                *shlex.split(os.environ.get("CXX", "c++")),
                "-std=c++17",
                "-O3",
                "-DNDEBUG",
                *shlex.split(command([*config, "--cflags"])),
                str(source),
                *shlex.split(command([*config, "--libs"])),
                "-o",
                str(executable),
            ]
        )
        arguments = [
            f"{key}={value}"
            for key, value in inputs.items()
            if key not in ("product", "exercise")
        ]
        output = command([str(executable), *arguments], timeout=120)
    rows = [
        json.loads(line, parse_constant=reject_constant, parse_float=finite_float)
        for line in output.splitlines()
    ]
    accurate = [row for row in rows if row.get("scheme") == "accurate"]
    high = [row for row in rows if row.get("scheme") == "high_precision"]
    grids = {(row["space"], row["time"]): row for row in rows if "space" in row}
    if any([row["days"] for row in scheme] != [4, 2, 1] for scheme in (accurate, high)):
        raise ValueError("missing American exercise-boundary stencil refinements")
    if (
        abs(high[-1]["price"] - price_reference["value"])
        > price_reference["uncertainty"]
    ):
        raise ValueError(
            "American exercise-boundary and existing price references disagree"
        )
    values = {}
    comparisons = {}
    for name in requested:
        accurate_value = (4 * accurate[-1][name] - accurate[-2][name]) / 3
        coarse, value = ((4 * b[name] - a[name]) / 3 for a, b in pairwise(high))
        space = grids[3200, 3200][name]
        time = grids[1600, 6400][name]
        joint = grids[3200, 6400][name]
        fd_extrapolated = 2 * joint - space
        differences = {
            "stencil_refinement": abs(value - coarse),
            "scheme_refinement": abs(value - accurate_value),
            "fd_space_refinement": abs(joint - time),
            "fd_time_refinement": abs(joint - space),
            "fd_extrapolated_difference": abs(value - fd_extrapolated),
        }
        uncertainty = 2 * max(differences.values()) + 1e-12
        values[name] = {"value": value, "uncertainty": uncertainty}
        comparisons[name] = differences | {"fd_extrapolated": fd_extrapolated}
    return values, {
        "method": "QuantLib 1.44 QdFp exercise boundary, second-order spot and forward valuation-time stencils with Richardson extrapolation, cross-checked against independently refined QuantLib FD",
        "probe": str(source.relative_to(HERE)),
        "fd_theta": "instantaneous continuation PDE evaluated with FD price, delta and gamma",
        "uncertainty_policy": "twice the largest refinement or cross-check difference plus 1e-12",
        "probes": rows,
        "comparisons": comparisons,
    }


def main():
    """Publish only after independent price and Greek evidence passes validation."""
    destination = HERE / "references/greeks.json"
    cases, snapshots = load_reference_cases(HERE / "cases/greeks.json", destination)
    prices = {}
    for filename in ("european.json", "fd_bsm.json"):
        path = HERE / "references" / filename
        snapshots[path] = path.read_bytes()
        prices.update(
            (identifier, (reference, path))
            for identifier, reference in load_entries(
                path, contents=snapshots[path]
            ).items()
        )
    rows = []
    for identifier, case in cases.items():
        price_id = identifier.removesuffix("-greeks")
        price_reference, path = prices[price_id]
        validate_reference_inputs(case, price_reference)
        inputs = case["inputs"]
        requested = case["greek_error_budgets"]
        if inputs.get("exercise") == "american":
            greeks, evidence = american_reference(inputs, price_reference, requested)
        else:
            greeks, evidence = european_reference(inputs, requested)
        rows.append(
            {
                "id": identifier,
                "value": price_reference["value"],
                "uncertainty": price_reference["uncertainty"],
                "greeks": greeks,
                "provenance": {
                    "inputs": inputs,
                    "price_reference": {
                        "source": str(path.relative_to(HERE)),
                        "id": price_id,
                    },
                    "greek_evidence": evidence,
                },
            }
        )
    write_reference_report(destination, cases, rows, snapshots)


if __name__ == "__main__":
    main()
