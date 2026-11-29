import math
from datetime import datetime, timedelta
from itertools import product

import pytest
from kiyosi import pricing
from kiyosi.instruments import (
    AssetOrNothingOption,
    BarrierOption,
    CashOrNothingOption,
    EuropeanOption,
)
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
)

START, END = datetime(2025, 1, 1), datetime(2026, 1, 1)
MEASURES = ("price", "delta", "gamma")


def context(spot=100.25, *, deterministic=False):
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.04,
            dividend_yield=0.04 if deterministic else 0.01,
            volatility=1e-12 if deterministic else 0.2,
        ),
        spot_price=spot,
        valuation_time=START,
    )


def option(up, barrier, *, dates=(END,), timing="at_expiry", knock_in=False):
    return BarrierOption(
        option_type="call" if up else "put",
        strike=100,
        effective_time=START,
        expiry_time=END,
        barrier_level=barrier,
        barrier_type=f"{'up' if up else 'down'}_and_{'in' if knock_in else 'out'}",
        rebate=2,
        rebate_timing=timing,
        observation_schedule=dates,
    )


@pytest.mark.parametrize("up", (False, True))
@pytest.mark.parametrize("count", (200, 400, 800))
def test_terminal_projection_converges_across_grid_placements(subtests, up, count):
    market = context()
    direction = "call" if up else "put"
    common = {
        "option_type": direction,
        "effective_time": START,
        "expiry_time": END,
    }
    vanilla = pricing.AnalyticEuropeanEngine().price_with_greeks(
        EuropeanOption(strike=100, **common), market, ["delta", "gamma"]
    )
    previous = [1.0] * 3
    engine = pricing.FiniteDifferenceBarrierEngine(
        asset_step_count=count,
        time_step_count=2000,
        asset_upper_boundary=400,
    )
    worst = [0.0] * 3
    for offset in (-0.25, 0, 0.125, 0.25, 0.5):
        barrier = (110 if up else 90) + offset
        cash = pricing.AnalyticDigitalEngine().price_with_greeks(
            CashOrNothingOption(strike=barrier, payout=1, **common),
            market,
            ["delta", "gamma"],
        )
        asset = pricing.AnalyticDigitalEngine().price_with_greeks(
            AssetOrNothingOption(strike=barrier, **common),
            market,
            ["delta", "gamma"],
        )
        contract = option(up, barrier)
        actual = engine.price_with_greeks(contract, market, ["delta", "gamma"])
        assert actual.price == engine.price(contract, market)
        for index, measure in enumerate(MEASURES):
            expected = (
                getattr(vanilla, measure)
                - (1 if up else -1)
                * (getattr(asset, measure) - 100 * getattr(cash, measure))
                + 2 * getattr(cash, measure)
            )
            worst[index] = max(worst[index], abs(getattr(actual, measure) - expected))
    refinement = 200 / count
    limits = (
        0.012 * refinement**2,
        0.00013 * refinement,
        0.00004 * refinement**2,
    )
    for index, measure in enumerate(MEASURES):
        with subtests.test(up=up, count=count, measure=measure):
            assert worst[index] < limits[index]
            assert worst[index] < previous[index]
    previous = worst


def test_projection_preserves_large_finite_rebates():
    engine = pricing.FiniteDifferenceBarrierEngine(
        asset_step_count=40,
        time_step_count=2000,
        scheme="implicit_euler",
        asset_upper_boundary=400,
    )
    market = context()

    def price(rebate):
        contract = BarrierOption(
            option_type="call",
            strike=100,
            effective_time=START,
            expiry_time=END,
            barrier_level=110,
            barrier_type="up_and_out",
            rebate=rebate,
            observation_schedule=[END],
        )
        return engine.price(contract, market)

    assert price(1e308) / 1e308 == pytest.approx(price(1) - price(0), rel=0, abs=1e-12)


def test_current_observations_use_actual_spot_before_projection(subtests):
    engine = pricing.FiniteDifferenceBarrierEngine(
        asset_step_count=200, time_step_count=2000, asset_upper_boundary=400
    )
    for up, knock_in in product((False, True), repeat=2):
        barrier = 110.125 if up else 90.125
        future = option(up, barrier, knock_in=knock_in)
        current = option(up, barrier, dates=(START, END), knock_in=knock_in)
        for spot in (
            math.nextafter(barrier, 0 if up else math.inf),
            barrier,
            math.nextafter(barrier, math.inf if up else 0),
        ):
            market = context(spot)
            touched = spot >= barrier if up else spot <= barrier
            actual = engine.price_with_greeks(current, market, ["delta", "gamma"])
            with subtests.test(up=up, knock_in=knock_in, spot=spot):
                if touched:
                    expected = (
                        pricing.AnalyticEuropeanEngine().price(
                            EuropeanOption(
                                option_type="call" if up else "put",
                                strike=100,
                                effective_time=START,
                                expiry_time=END,
                            ),
                            market,
                        )
                        if knock_in
                        else 2 * math.exp(-0.04)
                    )
                    assert actual.price == pytest.approx(expected, rel=0, abs=1e-12)
                else:
                    expected = engine.price_with_greeks(
                        future, market, ["delta", "gamma"]
                    )
                    assert actual.price == expected.price
                    assert actual.delta is None
                    assert actual.gamma is None


def test_projection_preserves_vanishing_volatility_settlement_and_rebate_timing(
    subtests,
):
    for up, hit, timing in product(
        (False, True), (False, True), ("at_hit", "at_expiry")
    ):
        market = context(120 if up == hit else 80, deterministic=True)
        contract = BarrierOption(
            option_type="put" if up else "call",
            strike=100,
            effective_time=START,
            expiry_time=END,
            barrier_level=110.125 if up else 90.125,
            barrier_type="up_and_out" if up else "down_and_out",
            rebate=2,
            rebate_timing=timing,
            observation_schedule=[START + timedelta(days=180), END],
        )
        expected = (
            2 * math.exp(-0.04 * (180 / 365 if timing == "at_hit" else 1))
            if hit
            else 20 * math.exp(-0.04)
        )
        for scheme in (
            "explicit_euler",
            "implicit_euler",
            "crank_nicolson",
            "rannacher",
        ):
            actual = pricing.FiniteDifferenceBarrierEngine(
                asset_step_count=800,
                time_step_count=2000,
                scheme=scheme,
                asset_upper_boundary=400,
            ).price_with_greeks(contract, market, ["delta", "gamma"])
            with subtests.test(up=up, hit=hit, timing=timing, scheme=scheme):
                assert actual.price == pytest.approx(expected, rel=0, abs=1e-5)
                assert actual.delta == pytest.approx(
                    (0 if hit else (-1 if up else 1) * math.exp(-0.04)),
                    rel=0,
                    abs=1e-6,
                )
                assert actual.gamma == pytest.approx(0, rel=0, abs=2e-10)
