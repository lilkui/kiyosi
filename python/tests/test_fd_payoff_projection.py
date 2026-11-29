"""Shared Rust/Python accuracy scenarios for ordinary terminal payoff kinks."""

from datetime import datetime

import pytest
from kiyosi import pricing
from kiyosi.instruments import BarrierOption, EuropeanOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    LocalVolatilityParameters,
    LocalVolatilitySurface,
    PricingContext,
)

START, END = datetime(2025, 1, 1), datetime(2026, 1, 1)


def market(spot=100, sigma=0.2, local=False, skew=False):
    rates = {"risk_free_rate": 0.05, "dividend_yield": 0.02}
    model = (
        LocalVolatilityParameters(
            **rates,
            surface=LocalVolatilitySurface(
                times=[START, END],
                spots=[80, 120],
                values=[[0.3, 0.15], [0.35, 0.2]]
                if skew
                else [[sigma, sigma], [sigma, sigma]],
            ),
        )
        if local
        else BlackScholesMertonParameters(**rates, volatility=sigma)
    )
    return PricingContext(model_parameters=model, spot_price=spot, valuation_time=START)


def test_skewed_uniform_payoffs_match_independent_references(subtests):
    context = market(local=True, skew=True)
    terms = {
        "option_type": "call",
        "strike": 100,
        "effective_time": START,
        "expiry_time": END,
    }
    for option, factory, reference, uncertainty, tolerance in (
        (
            EuropeanOption(**terms),
            pricing.FiniteDifferenceVanillaEngine,
            11.001742706191068,
            1.102296046616996e-5,
            1e-4,
        ),
        (
            BarrierOption(**terms, barrier_level=80, barrier_type="down_and_out"),
            pricing.FiniteDifferenceBarrierEngine,
            10.381742384961965,
            1.3554856561543398e-6,
            0.0002,
        ),
    ):
        with subtests.test(option=type(option).__name__):
            engine = factory(
                asset_step_count=800, time_step_count=400, asset_upper_boundary=400
            )
            result = engine.price_with_greeks(option, context, ["delta", "gamma"])
            # QuantLib 1.44 refined references retain empirical discretization uncertainty.
            assert abs(result.price - reference) + uncertainty < tolerance
            assert result.price == engine.price(option, context)
            if isinstance(option, EuropeanOption):
                assert result.delta == pytest.approx(
                    0.5151635413397592, rel=0, abs=2e-5
                )
                assert result.gamma == pytest.approx(
                    0.015233318213016668, rel=0, abs=5e-6
                )
