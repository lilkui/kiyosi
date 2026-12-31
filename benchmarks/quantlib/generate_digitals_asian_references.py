#!/usr/bin/env python3
"""Evaluate independent high-precision digital and continuous Asian formulas."""

import datetime
from decimal import Decimal, localcontext
from pathlib import Path

from generate_european_references import normal_cdf, validated_price
from run import load_reference_cases, write_reference_report

HERE = Path(__file__).resolve().parent


def price(case, precision):
    """Evaluate BSM binary or continuous-average moments without either library."""
    inputs = case["inputs"]
    with localcontext() as context:
        context.prec = precision
        s, k, r, q, sigma = (
            Decimal(str(inputs[name]))
            for name in ("spot", "strike", "rate", "dividend", "volatility")
        )
        t = (
            Decimal(
                (
                    datetime.date.fromisoformat(inputs["expiry"])
                    - datetime.date.fromisoformat(inputs["valuation"])
                ).days
            )
            / 365
        )
        sign = Decimal(1 if inputs["option"] == "call" else -1)
        discount = (-r * t).exp()
        variance = sigma * sigma
        if case["family"] == "digital_bsm":
            width = sigma * t.sqrt()
            d2 = ((s / k).ln() + (r - q - variance / 2) * t) / width
            if inputs["payout"] == "cash":
                return +(
                    Decimal(str(inputs["cash"])) * discount * normal_cdf(sign * d2)
                )
            return +(s * (-q * t).exp() * normal_cdf(sign * (d2 + width)))
        if inputs.get("averaging_start") != inputs["valuation"]:
            raise ValueError("Asian reference requires averaging_start equal to valuation")
        if case["family"] == "geometric_asian_bsm":
            log_variance = variance * t / 3
            forward = s * ((r - q - variance / 2) * t / 2 + log_variance / 2).exp()
        else:
            b = r - q
            carry = b * t
            growth = carry.exp() - 1
            forward = s * growth / carry if b else s
            gap = b + variance
            if gap:
                upper = 2 * b + variance
                # The integral of exp(rate * u) from 0 to t is t at rate zero.
                slow_integral = growth / b if b else t
                fast_integral = ((upper * t).exp() - 1) / upper if upper else t
                second = 2 * s * s / (gap * t * t) * (fast_integral - slow_integral)
            else:
                # Equal exponents turn the divided difference into a derivative.
                second = 2 * s * s * ((carry - 1) * carry.exp() + 1) / (carry * carry)
            log_variance = (second / (forward * forward)).ln()
        width = log_variance.sqrt()
        d1 = ((forward / k).ln() + log_variance / 2) / width
        return +(
            discount
            * sign
            * (forward * normal_cdf(sign * d1) - k * normal_cdf(sign * (d1 - width)))
        )


def main():
    """Write precision refinement and provenance outside measured benchmark work."""
    manifest = HERE / "cases/digitals_asian.json"
    destination = HERE / "references/digitals_asian.json"
    cases, snapshots = load_reference_cases(manifest, destination)
    references = []
    for case in cases.values():
        coarse, fine = price(case, 50), price(case, 80)
        uncertainty = 1e-12
        references.append(
            {
                "id": case["id"],
                "value": validated_price(case["id"], coarse, fine, uncertainty),
                "uncertainty": uncertainty,
                "provenance": {
                    "inputs": case["inputs"],
                    "method": "Independent Decimal BSM binary/continuous geometric formula or arithmetic two-moment lognormal fit",
                    "source": "benchmarks/quantlib/generate_digitals_asian_references.py",
                    "version": 1,
                    "evidence": {
                        "precision_digits": [50, 80],
                        "decimal_value": str(fine),
                        "precision_difference": str(abs(fine - coarse)),
                        "uncertainty_policy": "1e-12 absolute allowance exceeds precision refinement and double rounding; budget 1e-9",
                    },
                },
            }
        )
    write_reference_report(destination, cases, references, snapshots)


if __name__ == "__main__":
    main()
