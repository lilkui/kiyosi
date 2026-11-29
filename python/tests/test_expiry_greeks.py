"""Terminal risk follows the payoff while preserving engine coverage."""

from datetime import datetime

from kiyosi import instruments as ins
from kiyosi import market, pricing


def test_terminal_kinks_and_unsupported_measures_remain_explicit():
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    context = market.PricingContext(
        model_parameters=market.BlackScholesMertonParameters(
            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
        ),
        spot_price=100,
        valuation_time=end,
    )
    option = ins.CashOrNothingOption(
        option_type="call",
        strike=100,
        payout=10,
        effective_time=start,
        expiry_time=end,
    )
    engine = pricing.AnalyticDigitalEngine()
    result = engine.price_with_greeks(option, context, ["delta", "gamma", "vega"])
    assert result.status("delta") == "undefined"
    assert result.status("gamma") == "undefined"
    assert result.require("vega") == 0
    assert result.status("rho") == "not_requested"
    result = pricing.MonteCarloDigitalEngine(path_count=32, seed=42).price_with_greeks(
        option,
        context.replace(spot_price=120),
        ["delta", "gamma", "vega"],
    )
    assert result.require("delta") == 0
    assert result.require("gamma") == 0
    assert result.status("vega") == "unsupported"
