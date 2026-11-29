"""Double-barrier CPU Monte Carlo through the installed public Python API."""

import pytest
from kiyosi import (
    pricing,
)
from test_double_barrier import contract, market, reference


@pytest.mark.parametrize("direction", ("call", "put"))
@pytest.mark.parametrize("kind", ("knock_in", "knock_out"))
def test_continuous_prices_and_shared_sample_greeks_match_quantlib(direction, kind):
    engine = pricing.MonteCarloBarrierEngine(
        path_count=32768, seed=42, sampling="sobol"
    )
    option = contract(option_type=direction, barrier_type=kind)
    actual = engine.price_with_greeks(option, market(), greeks="all")
    assert actual.price == pytest.approx(reference(direction, kind), rel=0, abs=0.01)
    expected = pricing.AnalyticDoubleBarrierEngine().price_with_greeks(
        option, market(), ("delta", "gamma")
    )
    assert actual.delta == pytest.approx(expected.delta, rel=0, abs=0.003)
    assert actual.gamma == pytest.approx(expected.gamma, rel=0, abs=0.003)
    assert actual.price == engine.price(option, market())
    assert actual.vega is None
