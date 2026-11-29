"""Double-barrier CPU Monte Carlo through the installed public Python API."""

import pytest
from kiyosi import (
    pricing,
)
from test_double_barrier import contract, market, reference


def test_double_barrier_monte_carlo_dispatch_returns_native_greeks():
    engine = pricing.MonteCarloBarrierEngine(
        path_count=32768, seed=42, sampling="sobol"
    )
    option = contract(option_type="put", barrier_type="knock_out")
    actual = engine.price_with_greeks(option, market(), greeks="all")
    assert actual.price == pytest.approx(reference("put", "knock_out"), rel=0, abs=0.01)
    expected = pricing.AnalyticDoubleBarrierEngine().price_with_greeks(
        option, market(), ("delta", "gamma")
    )
    assert actual.delta == pytest.approx(expected.delta, rel=0, abs=0.003)
    assert actual.gamma == pytest.approx(expected.gamma, rel=0, abs=0.003)
    assert actual.price == engine.price(option, market())
    assert actual.status("vega") == "unsupported"
