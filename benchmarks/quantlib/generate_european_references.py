#!/usr/bin/env python3
"""Regenerate independent Decimal BSM references outside benchmark timing."""

import datetime
import math
from decimal import Decimal, getcontext, localcontext
from fractions import Fraction
from pathlib import Path

from run import load_reference_cases, write_reference_report

HERE = Path(__file__).resolve().parent
PI = Decimal(
    "3.1415926535897932384626433832795028841971693993751058209749445923078164062862089986280348253421170679"
)


def normal_cdf(x, *, absolute_tolerance=None):
    """Use the Gaussian power series centrally and Laplace's continued fraction in the tails."""
    if abs(x) >= 8:
        denominator = abs(x)
        for n in range(2 * getcontext().prec, 0, -1):
            denominator = abs(x) + n / denominator
        tail = (-x * x / 2).exp() / ((2 * PI).sqrt() * denominator)
        return tail if x < 0 else 1 - tail
    term = x
    total = term
    n = 0
    while True:
        n += 1
        term *= -x * x / (2 * n)
        addition = term / (2 * n + 1)
        updated = total + addition
        if absolute_tolerance is None:
            converged = updated == total
        else:
            converged = abs(addition) < absolute_tolerance
        if converged:
            return Decimal("0.5") + updated / (2 * PI).sqrt()
        if absolute_tolerance is not None and n == 1999:
            raise ArithmeticError("normal series failed to converge")
        total = updated


def option_sign(option):
    if option not in ("call", "put"):
        raise ValueError("option must be call or put")
    return 1 if option == "call" else -1


def validate_finite(field, value):
    if not isinstance(value, Decimal) or not value.is_finite():
        raise ValueError(f"{field} must be finite")


def validate_positive(field, value):
    validate_finite(field, value)
    if value <= 0:
        raise ValueError(f"{field} must be positive")


def validate_bsm_inputs(spot, strike, rate, dividend, volatility, days):
    validate_positive("spot", spot)
    validate_positive("strike", strike)
    validate_positive("volatility", volatility)
    validate_finite("rate", rate)
    validate_finite("dividend", dividend)
    if days <= 0:
        raise ValueError("BSM reference requires positive time to expiry")


def bsm_inputs(inputs):
    """Read flat BSM inputs at the caller's Decimal precision."""
    s, k, r, q, sigma = (
        Decimal(str(inputs[name]))
        for name in ("spot", "strike", "rate", "dividend", "volatility")
    )
    days = (
        datetime.date.fromisoformat(inputs["expiry"])
        - datetime.date.fromisoformat(inputs["valuation"])
    ).days
    validate_bsm_inputs(s, k, r, q, sigma, days)
    return s, k, r, q, sigma, Decimal(days) / 365, option_sign(inputs["option"])


def price(inputs, precision):
    """Evaluate the closed form independently of either pricing library."""
    with localcontext() as context:
        context.prec = precision
        s, k, r, q, sigma, t, direction = bsm_inputs(inputs)
        width = sigma * t.sqrt()
        d1 = ((s / k).ln() + (r - q + sigma * sigma / 2) * t) / width
        d2 = d1 - width
        return +(
            direction
            * (
                s * (-q * t).exp() * normal_cdf(direction * d1)
                - k * (-r * t).exp() * normal_cdf(direction * d2)
            )
        )


def validated_price(
    identifier, coarse, fine, uncertainty, *, refinement="precision disagreement"
):
    """Return a float reference within the refinement and rounding budget."""
    if not fine.is_finite() or fine < 0 or not math.isfinite(value := float(fine)):
        raise ValueError(f"{identifier}: invalid reference price {fine}")
    budget = Fraction(str(uncertainty))
    exact = Fraction(fine)
    difference = abs(exact - Fraction(coarse)) if coarse.is_finite() else None
    if difference is None or difference > budget:
        raise ValueError(f"{identifier}: {refinement} exceeds reference uncertainty")
    if difference + abs(Fraction(value) - exact) > budget:
        raise ValueError(
            f"{identifier}: float conversion and {refinement} exceed reference uncertainty"
        )
    return value


def write_decimal_references(
    root, filename, evaluate, *, uncertainty, method, source, uncertainty_policy
):
    """Validate prices at two precisions before publishing the complete report."""
    manifest = root / "cases" / filename
    destination = root / "references" / filename
    cases, snapshots = load_reference_cases(manifest, destination)
    digits = [50, 80]
    references = []
    for case in cases.values():
        coarse, fine = (evaluate(case, precision) for precision in digits)
        references.append(
            {
                "id": case["id"],
                "value": validated_price(case["id"], coarse, fine, uncertainty),
                "uncertainty": uncertainty,
                "provenance": {
                    "family": case["family"],
                    "inputs": case["inputs"],
                    "method": method,
                    "source": source,
                    "version": 1,
                    "evidence": {
                        "precision_digits": digits,
                        "decimal_value": str(fine),
                        "precision_difference": str(abs(fine - coarse)),
                        "uncertainty_policy": uncertainty_policy,
                    },
                },
            }
        )
    write_reference_report(destination, cases, references, snapshots)


def main():
    write_decimal_references(
        HERE,
        "european.json",
        lambda case, precision: price(case["inputs"], precision),
        uncertainty=1e-13,
        method="BSM closed form with independent Python Decimal Gaussian power series and continued-fraction tails",
        source="benchmarks/quantlib/generate_european_references.py",
        uncertainty_policy="1e-13 conservative absolute allowance for double conversion; budget 1e-9",
    )


if __name__ == "__main__":
    main()
