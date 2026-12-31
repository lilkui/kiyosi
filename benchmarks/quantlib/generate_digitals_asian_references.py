#!/usr/bin/env python3
"""Evaluate independent high-precision digital and continuous Asian formulas."""

from decimal import Decimal, localcontext
from pathlib import Path

from generate_european_references import (
    bsm_inputs,
    normal_cdf,
    validate_positive,
    write_decimal_references,
)

HERE = Path(__file__).resolve().parent


def price(case, precision):
    """Evaluate BSM binary or continuous-average moments without either library."""
    inputs = case["inputs"]
    with localcontext() as context:
        context.prec = precision
        s, k, r, q, sigma, t, sign = bsm_inputs(inputs)
        discount = (-r * t).exp()
        variance = sigma * sigma
        if case["family"] == "digital_bsm":
            if inputs.get("payout") not in ("cash", "asset"):
                raise ValueError("payout must be cash or asset")
            width = sigma * t.sqrt()
            d2 = ((s / k).ln() + (r - q - variance / 2) * t) / width
            if inputs["payout"] == "cash":
                cash = Decimal(str(inputs["cash"]))
                validate_positive("cash", cash)
                return +(cash * discount * normal_cdf(sign * d2))
            return +(s * (-q * t).exp() * normal_cdf(sign * (d2 + width)))
        if case["family"] not in ("geometric_asian_bsm", "arithmetic_asian_bsm"):
            raise ValueError("unsupported digital or Asian reference family")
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
    write_decimal_references(
        HERE,
        "digitals_asian.json",
        price,
        uncertainty=1e-12,
        method="Independent Decimal BSM binary/continuous geometric formula or arithmetic two-moment lognormal fit",
        source="benchmarks/quantlib/generate_digitals_asian_references.py",
        uncertainty_policy="1e-12 absolute allowance exceeds precision refinement and double rounding; budget 1e-9",
    )


if __name__ == "__main__":
    main()
