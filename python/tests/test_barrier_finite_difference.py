"""Single-barrier FD public contracts, analytics and independent references."""

import importlib
import math
from datetime import timedelta
from functools import partial

import pytest
import QuantLib as ql
from kiyosi import (
    InvalidInputError,
    pricing,
)
from kiyosi.instruments import EuropeanOption
from kiyosi.pricing import numerical_greeks
from support.assertions import assert_rejection
from test_barrier_binomial import END, KINDS, START, market, option


def test_continuous_prices_and_greeks_against_live_quantlib(subtests):

    oracle = importlib.import_module("quantlib_reference.barrier")
    oracle.g.require_version()
    engine = pricing.FiniteDifferenceBarrierEngine(
        asset_step_count=1600, time_step_count=800
    )
    for kind in KINDS:
        for direction in ("call", "put"):
            for timing in (
                ("at_hit", "at_expiry") if kind.endswith("out") else ("at_expiry",)
            ):
                for rate, dividend in ((0.03, 0.01), (-0.02, 0.01)):
                    contract = option(kind, direction, rebate=7, rebate_timing=timing)
                    inputs = {
                        "BarrierType": kind,
                        "settlement": timing,
                        "monitoring": "continuous",
                        "valuation": START.date().isoformat(),
                        "effective_time": START.date().isoformat(),
                        "expiry_time": END.date().isoformat(),
                        "option": direction,
                        "strike": 100,
                        "spot": 100,
                        "barrier": contract.barrier_level,
                        "rebate": 7,
                        "rate": rate,
                        "dividend": dividend,
                        "volatility": 0.2,
                    }

                    def value(spot, inputs=inputs):
                        return oracle.price(
                            tuple(sorted((inputs | {"spot": spot}).items()))
                        )

                    with ql.SavedSettings():
                        center, high, low = value(100), value(100.01), value(99.99)
                    expected = {
                        "price": center,
                        "delta": (high - low) / 0.02,
                        "gamma": (high - 2 * center + low) / 0.01**2,
                    }
                    result = engine.price_with_greeks(
                        contract,
                        market(rate=rate, dividend=dividend),
                        ("delta", "gamma"),
                    )
                    for name, budget in (
                        ("price", 0.003),
                        ("delta", 0.0003),
                        ("gamma", 0.0001),
                    ):
                        with subtests.test(
                            kind=kind,
                            direction=direction,
                            timing=timing,
                            rate=rate,
                            measure=name,
                        ):
                            assert getattr(result, name) == pytest.approx(
                                expected[name], rel=0, abs=budget
                            )


@pytest.mark.parametrize("kind", KINDS)
@pytest.mark.parametrize("direction", ("call", "put"))
def test_early_ending_schedules_match_independent_bivariate_normal_payoffs(
    subtests, kind, direction
):
    engine = pricing.FiniteDifferenceBarrierEngine(
        asset_step_count=1600, time_step_count=800
    )
    observation = START + timedelta(days=91)
    time, horizon = 91 / 365, 360 / 365
    sigma, rate, dividend = 0.2, 0.03, 0.01
    normal = ql.CumulativeNormalDistribution()
    hit_sign = 1 if kind.startswith("up") else -1
    level = 120 if hit_sign == 1 else 80
    a = (math.log(level / 100) - (rate - dividend - sigma**2 / 2) * time) / (
        sigma * math.sqrt(time)
    )
    payoff_sign = 1 if direction == "call" else -1
    b = -(rate - dividend - sigma**2 / 2) * math.sqrt(horizon) / sigma
    joint = ql.BivariateCumulativeNormalDistributionWe04DP(
        hit_sign * payoff_sign * math.sqrt(time / horizon)
    )
    hit_payoff = payoff_sign * (
        100
        * math.exp(-dividend * horizon)
        * joint(
            -hit_sign * (a - sigma * math.sqrt(time)),
            -payoff_sign * (b - sigma * math.sqrt(horizon)),
        )
        - 100 * math.exp(-rate * horizon) * joint(-hit_sign * a, -payoff_sign * b)
    )
    vanilla = payoff_sign * (
        100
        * math.exp(-dividend * horizon)
        * normal(-payoff_sign * (b - sigma * math.sqrt(horizon)))
        - 100 * math.exp(-rate * horizon) * normal(-payoff_sign * b)
    )
    hit_probability = normal(-hit_sign * a)
    for timing in ("at_expiry",) if kind.endswith("in") else ("at_hit", "at_expiry"):
        if kind.endswith("in"):
            expected = hit_payoff + 3 * math.exp(-rate * horizon) * (
                1 - hit_probability
            )
        else:
            expected = (
                vanilla
                - hit_payoff
                + 3
                * math.exp(-rate * (time if timing == "at_hit" else horizon))
                * hit_probability
            )
        contract = option(
            kind,
            direction,
            rebate=3,
            rebate_timing=timing,
            observation_schedule=[observation],
        )
        with subtests.test(kind=kind, direction=direction, timing=timing):
            assert engine.price(contract, market()) == pytest.approx(
                expected, rel=0, abs=0.003
            )


def test_selective_mixed_requests_stencils_and_failure_state():
    engine = pricing.FiniteDifferenceBarrierEngine(asset_upper_boundary=400)
    contract = option(touch_state="untouched")
    context = market()
    all_values = engine.price_with_greeks(contract, context, greeks="all")
    for greek in (
        "speed",
        "vanna",
        "zomma",
        "charm",
        "color",
    ):
        selected = engine.price_with_greeks(contract, context, greek)
        assert getattr(selected, greek) == getattr(all_values, greek)
        assert selected.delta is None
        assert selected.gamma is None
    h = 0.01
    actual = engine.price_with_greeks(contract, context, "speed")
    high = engine.price_with_greeks(
        contract,
        context.replace(spot_price=100 + h),
        "gamma",
    )
    low = engine.price_with_greeks(
        contract,
        context.replace(spot_price=100 - h),
        "gamma",
    )
    assert actual.speed == pytest.approx(
        (high.gamma - low.gamma) / (2 * h), rel=0, abs=1e-12
    )
    collapsed = numerical_greeks(
        engine,
        contract,
        context,
        ["delta", "gamma", "speed"],
        spot_shift=1e-300,
    )
    assert collapsed.delta is None
    assert collapsed.gamma is None
    assert collapsed.speed is None
    for name, value in (
        ("spot_shift", True),
        ("volatility_shift", "0.1"),
        ("rate_shift", object()),
        ("time_shift", 1.5),
    ):
        with pytest.raises(TypeError):
            numerical_greeks(
                engine,
                contract,
                context,
                "delta",
                **{name: value},
            )
    clipped = pricing.FiniteDifferenceBarrierEngine(asset_upper_boundary=110)
    quote = clipped.price(contract, context)
    assert_rejection(
        InvalidInputError,
        partial(numerical_greeks, clipped),
        contract,
        context,
        "speed",
        spot_shift=6,
    )
    assert clipped.price(contract, context) == quote
    assert engine.price(contract, context) == all_values.price


@pytest.mark.parametrize("spot", (111.94, 111.97, 112.01))
def test_scheduled_payoff_peak_retains_spline_price_and_greeks(spot):
    from kiyosi.instruments import CashOrNothingOption

    engine = pricing.FiniteDifferenceBarrierEngine(asset_upper_boundary=400)
    contract = option("up_and_out", observation_schedule=[END])
    common = {"option_type": "call", "effective_time": START, "expiry_time": END}
    lower = EuropeanOption(strike=100, **common)
    upper = EuropeanOption(strike=120, **common)
    cash = CashOrNothingOption(strike=120, payout=20, **common)
    context = market(spot=spot, rate=0.04)
    actual = engine.price_with_greeks(contract, context, ["delta", "gamma"])
    first = pricing.AnalyticEuropeanEngine().price_with_greeks(
        lower, context, ["delta", "gamma"]
    )
    second = pricing.AnalyticEuropeanEngine().price_with_greeks(
        upper, context, ["delta", "gamma"]
    )
    digital = pricing.AnalyticDigitalEngine().price_with_greeks(
        cash, context, ["delta", "gamma"]
    )
    for name, tolerance in (("price", 0.001), ("delta", 5e-5), ("gamma", 1e-5)):
        expected = getattr(first, name) - getattr(second, name) - getattr(digital, name)
        assert getattr(actual, name) == pytest.approx(expected, rel=0, abs=tolerance)
    high = engine.price(
        contract,
        context.replace(spot_price=spot + 0.01),
    )
    low = engine.price(
        contract,
        context.replace(spot_price=spot - 0.01),
    )
    assert actual.delta == pytest.approx((high - low) / 0.02, rel=0, abs=1e-7)
    assert actual.gamma == pytest.approx(
        (high - 2 * actual.price + low) / 0.01**2, rel=0, abs=1e-6
    )
