"""Single-barrier CPU Monte Carlo through the installed public Python API."""

from datetime import timedelta

import pytest
from kiyosi import (
    InvalidInputError,
    pricing,
)
from kiyosi.pricing import numerical_greeks
from support.assertions import assert_rejection
from test_barrier_binomial import OTHER_GREEKS, market, option


@pytest.mark.parametrize(
    "sampling,kind,direction",
    (
        ("pseudo_random", "up_and_out", "call"),
        ("sobol", "up_and_in", "put"),
        ("pseudo_random", "down_and_in", "put"),
        ("sobol", "down_and_out", "call"),
    ),
)
def test_continuous_prices_and_native_greeks_match_analytic(
    subtests, sampling, kind, direction
):
    engine = pricing.MonteCarloBarrierEngine(
        path_count=131072, seed=42, sampling=sampling
    )
    contract = option(kind, direction, rebate=2)
    actual = engine.price_with_greeks(contract, market(), greeks="all")
    expected = pricing.AnalyticBarrierEngine().price_with_greeks(
        contract, market(), ("delta", "gamma")
    )
    for name, budget in (
        ("price", 0.12),
        ("delta", 0.04),
        ("gamma", 0.012),
    ):
        with subtests.test(
            sampling=sampling, kind=kind, direction=direction, name=name
        ):
            assert getattr(actual, name) == pytest.approx(
                getattr(expected, name), rel=0, abs=budget
            )
    assert actual.price == engine.price(contract, market())
    for name in OTHER_GREEKS:
        assert getattr(actual, name) is None


def test_defaults_and_strict_representations():
    factory = pricing.MonteCarloBarrierEngine
    engine, vanilla = factory(), pricing.MonteCarloVanillaEngine()
    for name in (
        "path_count",
        "seed",
        "max_active_workers",
        "sampling",
        "antithetic",
    ):
        assert getattr(engine, name) == getattr(vanilla, name)
        with pytest.raises(AttributeError):
            setattr(engine, name, getattr(engine, name))
    assert "MonteCarloBarrierEngine" in pricing.__all__
    for name in ("path_count", "seed", "max_active_workers"):
        for value in (
            True,
            False,
            1.5,
            2.0,
            "3",
            None if name != "seed" else object(),
        ):
            with pytest.raises(TypeError):
                factory(**{name: value})
        with pytest.raises(OverflowError):
            factory(**{name: 1 << 100})
    for fields in (
        {"antithetic": 1},
        {"unknown": 1},
        {"sampling": True},
    ):
        with pytest.raises(TypeError):
            factory(**fields)
    assert_rejection(ValueError, factory, sampling="unknown")
    for fields in (
        {"path_count": 0},
        {"path_count": 10000001},
        {"max_active_workers": -1},
        {"path_count": 3, "sampling": "sobol"},
    ):
        assert_rejection(InvalidInputError, factory, **fields)
    for seed in (-1, 2**64):
        with pytest.raises(OverflowError):
            factory(seed=seed)
    for seed in (0, 2**64 - 1):
        assert factory(seed=seed).seed == seed
    seeded = factory(path_count=32, seed=42)
    expected = seeded.price_with_greeks(option(), market(), "delta")
    controlled = numerical_greeks(
        seeded,
        option(),
        market(),
        "delta",
        volatility_shift=0.001,
        rate_shift=0.001,
        time_shift=timedelta(days=2),
    )
    assert controlled.price == expected.price
    h = (100 + 0.01) - 100
    assert controlled.delta == pytest.approx(
        (
            seeded.price(option(), market(spot=100 + h))
            - seeded.price(option(), market(spot=100 - h))
        )
        / (2 * h),
        rel=0,
        abs=1e-10,
    )
