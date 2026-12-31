"""Compute independent barrier prices from densities and first passage.

Uses only Python's standard library. No Kiyosi or QuantLib prices enter the
reference. Image sums integrate the killed Brownian transition density
against cash, asset or vanilla terminal payoffs. First passage is the
finite-horizon Laplace transform of the inverse-Gaussian hitting density.
See the barrier and touch section in
``benchmarks/quantlib/methodology.md``.
"""

from decimal import Decimal as D
from decimal import localcontext
from functools import partial
from pathlib import Path

from generate_european_references import (
    PI,
    normal_cdf,
    option_sign,
    validate_bsm_inputs,
    validate_finite,
    validate_positive,
    validated_price,
)
from run import load_reference_cases, write_reference_report
from suite_coverage import validate_barrier_terms

HERE = Path(__file__).resolve().parent

normal = partial(normal_cdf, absolute_tolerance=D("1e-90"))


def tilted_hit_probability(distance, growth):
    """Integrate exp(growth * t) against the driftless hitting density on (0, 1]."""
    # Expand the exponential. Integration by parts gives successive time moments
    # of distance * exp(-distance² / (2t)) / sqrt(2πt³).
    square = distance * distance
    boundary = 2 * distance * (-square / 2).exp() / (2 * PI).sqrt()
    moment = total = 2 * normal(-distance)
    coefficient = D(1)
    for n in range(1, 2000):
        next_moment = (boundary - square * moment) / (2 * n - 1)
        if not 0 <= next_moment <= moment:
            raise ArithmeticError("first-passage moments lost precision")
        moment = next_moment
        coefficient *= growth / n
        updated = total + coefficient * moment
        if n > growth and updated == total:
            return total
        total = updated
    raise ArithmeticError("first-passage series failed to converge")


def reference(case, images=8, *, elapsed_days=None):
    family = case["family"]
    validate_barrier_terms(family, case["inputs"])
    p = {
        key: D(str(value)) if isinstance(value, (float, int)) else value
        for key, value in case["inputs"].items()
    }
    s, r, q, sigma = (p[k] for k in ("spot", "rate", "dividend", "volatility"))
    if elapsed_days is None:
        if p["valuation"] != "2025-01-01" or p["expiry"] != "2026-01-01":
            raise ValueError(
                f"{case['id']}: barrier reference requires the one-year fixture dates"
            )
        elapsed_days = 365
    validate_bsm_inputs(s, p.get("strike", s), r, q, sigma, elapsed_days)
    if family.startswith("double_"):
        validate_positive("lower", p["lower"])
        validate_positive("upper", p["upper"])
        if not p["lower"] < s < p["upper"]:
            raise ValueError("spot must be between barriers")
    else:
        validate_positive("barrier", p["barrier"])
        if (s >= p["barrier"] if p["direction"] == "up" else s <= p["barrier"]):
            raise ValueError("barrier must be initially untouched")
    if family == "single_barrier_bsm":
        validate_finite("rebate", p["rebate"])
        if p["rebate"] < 0:
            raise ValueError("rebate must be nonnegative")
    if family == "double_touch_bsm" or p.get("payoff") == "cash":
        validate_positive("payout", p["payout"])
    # Normalize to a unit interval using integrated rates and volatility.
    time = D(elapsed_days) / 365
    r, q, sigma = r * time, q * time, sigma * time.sqrt()
    variance = sigma * sigma
    drift = r - q - variance / 2
    discount = (-r).exp()
    x = s.ln()
    strike = p.get("strike", s).ln()

    def moment(mean, beta, lo, hi):
        shifted = mean + beta * variance
        # Reflect right-tail intervals to avoid subtracting two CDFs rounded to 1.
        if lo is not None and lo > shifted:
            mass = normal((shifted - lo) / sigma)
            if hi is not None:
                mass -= normal((shifted - hi) / sigma)
        else:
            mass = D(1) if hi is None else normal((hi - shifted) / sigma)
            if lo is not None:
                mass -= normal((lo - shifted) / sigma)
        return (beta * mean + beta * beta * variance / 2).exp() * mass

    if family.startswith("double_"):
        lower, upper = p["lower"].ln(), p["upper"].ln()
        width = upper - lower

        def reflected(beta, lo, hi):
            total = D(0)
            for n in range(-images, images + 1):
                for sign, mean in [
                    (-1, x - 2 * n * width),
                    (1, 2 * lower - x - 2 * n * width),
                ]:
                    if n == 0 and sign == -1:
                        continue  # The unrestricted density is integrated separately.
                    weight = (drift * (mean - x) / variance).exp()
                    total += sign * weight * moment(mean + drift, beta, lo, hi)
            return total
    else:
        barrier = p["barrier"].ln()
        up = p["direction"] == "up"
        lower, upper = (None, barrier) if up else (barrier, None)

        def reflected(beta, lo, hi):
            weight = (2 * drift * (barrier - x) / variance).exp()
            return weight * moment(2 * barrier - x + drift, beta, lo, hi)

        def first_passage():
            distance = abs(barrier - x)
            toward = drift if up else -drift
            discriminant = toward * toward + 2 * r * variance
            if discriminant < 0:
                tilt = (toward * distance / variance).exp()
                return tilt * tilted_hit_probability(
                    distance / sigma, -discriminant / (2 * variance)
                )
            lam = discriminant.sqrt()
            return ((toward - lam) * distance / variance).exp() * normal(
                (lam - distance) / sigma
            ) + ((toward + lam) * distance / variance).exp() * normal(
                (-lam - distance) / sigma
            )

    def integral(beta, lo, hi, *, knock_in=p["activation"] == "in"):
        # Outside the barriers every path has hit. Inside, integrate only the
        # reflected density for knock-ins to retain tails smaller than precision.
        outside = D(0)
        if lower is not None and (lo is None or lo < lower):
            if knock_in:
                outside += moment(
                    x + drift, beta, lo, lower if hi is None else min(hi, lower)
                )
            lo = lower
        if upper is not None and (hi is None or hi > upper):
            if knock_in:
                outside += moment(
                    x + drift, beta, upper if lo is None else max(lo, upper), hi
                )
            hi = upper
        if lo is not None and hi is not None and lo >= hi:
            return outside
        hit = reflected(beta, lo, hi)
        if knock_in:
            return outside + hit
        return moment(x + drift, beta, lo, hi) - hit

    def terminal():
        if family in ("touch_bsm", "double_touch_bsm"):
            beta = int(p.get("payoff") == "asset")
            return integral(beta, None, None) * (1 if beta else p["payout"])
        sign = option_sign(p["option"])
        lo, hi = (strike, None) if sign > 0 else (None, strike)
        if family in ("single_barrier_bsm", "double_barrier_bsm"):
            value = integral(1, lo, hi) - p["strike"] * integral(0, lo, hi)
            return sign * value
        beta = int(p["payoff"] == "asset")
        return integral(beta, lo, hi) * (1 if beta else p["payout"])

    if family == "touch_bsm" and p["settlement"] == "hit":
        return first_passage() * (
            p["barrier"] if p["payoff"] == "asset" else p["payout"]
        )
    value = discount * terminal()
    if family == "single_barrier_bsm" and p["rebate"] != 0:
        value += p["rebate"] * (
            discount * integral(0, None, None, knock_in=False)
            if p["activation"] == "in"
            else first_passage()
        )
    return value


def main():
    manifest = HERE / "cases/barriers.json"
    destination = HERE / "references/barriers.json"
    cases, snapshots = load_reference_cases(manifest, destination)
    rows = []
    for case in cases.values():
        identifier = case["id"]
        if case["family"] == "double_barrier_bsm":
            # Both native adapters require an interior strike, even for a zero payoff.
            inputs = case["inputs"]
            if not inputs["lower"] < inputs["strike"] < inputs["upper"]:
                raise ValueError("strike must be between barriers")
        uncertainty = 1e-12
        values = []
        for precision in (90, 110):
            with localcontext() as context:
                context.prec = precision
                values.append(reference(case))
        with localcontext() as context:
            context.prec = 110
            refined = reference(case, images=12)
        validated_price(identifier, *values, uncertainty)
        price = validated_price(
            identifier, values[1], refined, uncertainty, refinement="image refinement"
        )
        rows.append(
            {
                "id": identifier,
                "value": price,
                "uncertainty": uncertainty,
                "provenance": {
                    "inputs": case["inputs"],
                    "method": "Integrated absorbing Brownian image density; first-passage Laplace transform for at-hit payments",
                    "source": "generate_barrier_references.py; methodology.md#barriers-and-touches",
                    "evidence": {
                        "decimal_precisions": [90, 110],
                        "values": [str(v) for v in values],
                        "precision_delta": float(abs(values[1] - values[0])),
                        "image_terms_each_side": [8, 12],
                        "refined_value": str(refined),
                        "image_refinement_delta": float(abs(refined - values[1])),
                        "normal_tail_method": "Laplace continued fraction beyond 8 standard deviations",
                    },
                },
            }
        )
    write_reference_report(destination, cases, rows, snapshots)


if __name__ == "__main__":
    main()
