"""Accumulator CPU Monte Carlo through the installed Rust extension."""

import math
import sys
from datetime import datetime, timedelta

import pytest
from kiyosi import (
    InvalidInputError,
    pricing,
)
from kiyosi.pricing import MonteCarloAccumulatorEngine as MC
from kiyosi.pricing import numerical_greeks
from support.assertions import assert_rejection
from support.terminal import assert_terminal_greeks
from test_accumulator import START, contract, market, terminal_reference


def test_terminal_and_multidate_prices_match_independent_references():
    engine = MC(path_count=32768, seed=42)
    for option, context, reference in (
        (
            contract(datetime(2025, 1, 6)),
            market(valuation=datetime(2025, 1, 3, 12)),
            terminal_reference,
        ),
        (
            contract(),
            market(99, START + timedelta(days=1)),
            pricing.QuadratureAccumulatorEngine().price,
        ),
        (contract(), market(111), pricing.QuadratureAccumulatorEngine().price),
    ):
        result = engine.price_with_statistics(option, context)
        assert result.price == engine.price(option, context)
        assert result.standard_error > 0
        assert result.price == pytest.approx(
            reference(option, context),
            rel=0,
            abs=4 * result.standard_error + 0.02,
        )
        lower, upper = result.confidence_interval
        assert upper - lower == pytest.approx(
            2 * 1.959963984540054 * result.standard_error, rel=0, abs=1e-12
        )


def test_strict_settings_protocols_defaults_and_ownership(subtests):
    assert "MonteCarloAccumulatorEngine" in pricing.__all__
    engine = MC()
    assert (
        (
            engine.path_count,
            engine.seed,
            engine.max_active_workers,
            engine.sampling,
            engine.antithetic,
        )
    ) == ((131072, None, 0, "pseudo_random", False))
    for field in ("path_count", "max_active_workers", "seed"):
        for value, error in (
            (True, TypeError),
            (2.5, TypeError),
            (2**80, OverflowError),
        ):
            with subtests.test(field=field, value=value), pytest.raises(error):
                MC(**{field: value})
    with pytest.raises(OverflowError):
        MC(seed=-1)
    for fields in ({"antithetic": 1}, {"sampling": 1}, {"unknown": 1}):
        with pytest.raises(TypeError):
            MC(**fields)
    assert_rejection(ValueError, MC, sampling="invalid")
    for fields in (
        {"path_count": 0},
        {"path_count": 10000001},
        {"max_active_workers": -1},
        {"path_count": 31, "sampling": "sobol"},
    ):
        assert_rejection(InvalidInputError, lambda fields=fields: MC(**fields))
    with pytest.raises(AttributeError):
        engine.seed = 42
    note, context = contract(), market()
    for operation in (
        lambda: engine.price(object(), context),
        lambda: engine.price_with_statistics(object(), context),
        lambda: numerical_greeks(engine, note, context, "delta", spot_shift=True),
        lambda: pricing.implied_volatility(
            engine,
            object(),
            context,
            1,
            lower_bound=0.0,
            upper_bound=4.0,
        ),
        lambda: pricing.implied_volatility(
            engine,
            note,
            context,
            True,
            lower_bound=0.0,
            upper_bound=4.0,
        ),
        lambda: pricing.implied_volatility(
            engine,
            note,
            context,
            1,
            max_iterations=2.5,
            lower_bound=0.0,
            upper_bound=4.0,
        ),
    ):
        with pytest.raises(TypeError):
            operation()


def test_shared_greeks_scalar_bumps_and_implied_volatility():
    note = contract(datetime(2025, 1, 6))
    context = market(valuation=datetime(2025, 1, 3, 12))
    engine = MC(path_count=4096, seed=42)
    result = numerical_greeks(engine, note, context, greeks="all", spot_shift=0.25)
    assert result.price == engine.price(note, context)
    up = engine.price(
        note,
        context.replace(spot_price=100.5),
    )
    down = engine.price(
        note,
        context.replace(spot_price=100),
    )
    assert result.delta == (up - down) / 0.5
    # Equivalent second-difference groupings can round differently.
    rounding = (
        4
        * sys.float_info.epsilon
        * (abs(up) + 2 * abs(result.price) + abs(down))
        / 0.25**2
    )
    assert result.gamma == pytest.approx(
        (up - 2 * result.price + down) / 0.25**2, rel=0, abs=rounding
    )
    for greek in (
        "speed",
        "vega",
        "vanna",
        "zomma",
        "rho",
    ):
        assert math.isfinite(result.require(greek))
    for greek in ("theta", "charm", "color"):
        assert math.isfinite(result.require(greek))
    sigma = pricing.implied_volatility(
        engine,
        note,
        context,
        result.price,
        lower_bound=0.1,
        upper_bound=0.3,
    )
    assert sigma == pytest.approx(0.2, rel=0, abs=1e-6)
    for spot in (100, 110):
        boundary = engine.price_with_greeks(
            note,
            market(spot, START + timedelta(days=1)),
            greeks="all",
        )
        for greek in (
            "delta",
            "gamma",
            "speed",
            "vanna",
            "zomma",
            "theta",
            "charm",
            "color",
        ):
            assert getattr(boundary, greek) is None
        assert boundary.vega is not None
        assert boundary.rho is not None
    expired = engine.price_with_greeks(
        note,
        market(90, note.expiry_time),
        greeks="all",
    )
    assert_terminal_greeks(expired, 5)
    assert engine.seed == 42
    assert note.accumulated_quantity == 3
    assert context.model_parameters.volatility == 0.2
    unseeded = MC(path_count=1024)
    smooth = contract(datetime(2025, 1, 6), knock_out=1e300, acceleration=1, quantity=0)
    shared = numerical_greeks(
        unseeded,
        smooth,
        context,
        ["delta", "gamma"],
        spot_shift=0.25,
    )
    assert shared.gamma == pytest.approx(0, rel=0, abs=1e-10)
    assert unseeded.seed is None


def test_rate_volatility_and_mixed_greeks_match_seeded_scalar_repricing(subtests):
    note = contract(datetime(2025, 1, 13))
    context = market(valuation=datetime(2025, 1, 3, 12))
    engine = MC(path_count=1024, seed=42, antithetic=True)
    h = 0.25
    v = (0.2 + 0.002) - 0.2
    r = (0.04 + 0.001) - 0.04

    def price(spot=100.25, volatility=0.2, rate=0.04):
        return engine.price(
            note,
            context.replace(
                spot_price=spot,
                model_parameters=context.model_parameters.replace(
                    volatility=volatility, risk_free_rate=rate
                ),
            ),
        )

    result = numerical_greeks(
        engine,
        note,
        context,
        greeks="all",
        spot_shift=h,
        volatility_shift=0.002,
        rate_shift=0.001,
    )
    high, low = price(volatility=0.2 + v), price(volatility=0.2 - v)
    high_up = price(100.5, 0.2 + v)
    high_down = price(100.0, 0.2 + v)
    low_up = price(100.5, 0.2 - v)
    low_down = price(100.0, 0.2 - v)
    expected = {
        "rho": (price(rate=0.04 + r) - price(rate=0.04 - r)) / (2 * r),
        "vega": (high - low) / (2 * v),
        "vanna": (high_up - high_down - low_up + low_down) / (4 * h * v),
        "zomma": ((high_up - 2 * high + high_down) - (low_up - 2 * low + low_down))
        / (2 * h**2 * v),
        "speed": (price(100.75) - 2 * price(100.5) + 2 * price(100) - price(99.75))
        / (2 * h**3),
    }
    for greek, value in expected.items():
        with subtests.test(greek=greek):
            assert result.require(greek) == pytest.approx(value, rel=0, abs=1e-9)
