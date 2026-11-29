from datetime import datetime

import pytest
from kiyosi import pricing
from kiyosi.instruments import (
    AssetOrNothingOption,
    CashOrNothingOption,
    EuropeanOption,
)
from kiyosi.market import BlackScholesMertonParameters, PricingContext


@pytest.mark.parametrize("steps", (8, 32))
@pytest.mark.parametrize("option_type", ("call", "put"))
def test_coarse_rannacher_time_grids_track_analytic_greeks(
    subtests, steps, option_type
):
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.04, dividend_yield=0.01, volatility=0.2
        ),
        spot_price=100.25,
        valuation_time=start,
    )
    terms = {
        "option_type": option_type,
        "strike": 100,
        "effective_time": start,
        "expiry_time": end,
    }
    for option, factory, analytic, tolerances in (
        (
            EuropeanOption(**terms),
            pricing.FiniteDifferenceVanillaEngine,
            pricing.AnalyticEuropeanEngine,
            (0.02, 0.001, 0.0005),
        ),
        (
            CashOrNothingOption(**terms, payout=10),
            pricing.FiniteDifferenceDigitalEngine,
            pricing.AnalyticDigitalEngine,
            (0.02, 0.002, 0.0002),
        ),
        (
            AssetOrNothingOption(**terms),
            pricing.FiniteDifferenceDigitalEngine,
            pricing.AnalyticDigitalEngine,
            (0.1, 0.02, 0.002),
        ),
    ):
        with subtests.test(
            steps=steps,
            option_type=option_type,
            option=type(option).__name__,
        ):
            engine = factory(
                asset_step_count=1600,
                time_step_count=steps,
                asset_upper_boundary=400,
            )
            actual = engine.price_with_greeks(option, context, ["delta", "gamma"])
            expected = analytic().price_with_greeks(option, context, ["delta", "gamma"])
            for name, tolerance in zip(
                ("price", "delta", "gamma"), tolerances, strict=True
            ):
                assert getattr(actual, name) == pytest.approx(
                    getattr(expected, name), rel=0, abs=tolerance
                )
