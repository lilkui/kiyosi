"""Single-barrier quadrature through the public Python API."""

import math
import numbers
from concurrent.futures import ThreadPoolExecutor
from datetime import timedelta
from functools import partial

import pytest
from kiyosi import (
    InvalidInputError,
    RootNotBracketedError,
    UnsupportedOperationError,
    pricing,
)
from kiyosi.instruments import EuropeanOption
from kiyosi.pricing import numerical_greeks
from support.assertions import assert_rejection
from test_barrier_binomial import END, OTHER_GREEKS, START, market, option


def test_settings_and_representation_errors_keep_native_exceptions():
    constructor = pricing.QuadratureBarrierEngine
    engine = constructor()
    assert ((engine.asset_step_count, engine.integration_standard_deviations)) == (
        (512, 8)
    )
    assert "asset_step_count=512" in repr(engine)

    class Index:
        def __index__(self):
            return 513

    assert constructor(asset_step_count=Index()).asset_step_count == 513
    numbers.Integral.register(Index)
    assert constructor(asset_step_count=Index()).asset_step_count == 513
    with pytest.raises(AttributeError):
        engine.asset_step_count = 4
    for value in (True, 4.5, "4", None):
        with pytest.raises(TypeError):
            constructor(asset_step_count=value)
    with pytest.raises(OverflowError):
        constructor(asset_step_count=2**31)
    for value in (True, "8", None, 1j):
        with pytest.raises(TypeError):
            constructor(integration_standard_deviations=value)
    for changes in (
        {"asset_step_count": 3},
        {"integration_standard_deviations": 0},
        {"integration_standard_deviations": math.inf},
        {"integration_standard_deviations": math.nan},
    ):
        assert_rejection(InvalidInputError, constructor, **changes)
    with pytest.raises(TypeError):
        constructor(512)
    with pytest.raises(TypeError):
        constructor(unknown=8)
    for changes in (
        {"spot_shift": True},
        {"time_shift": 1.5},
        {"time_shift": True},
        {"unknown": 1},
    ):
        with pytest.raises(TypeError):
            numerical_greeks(
                engine,
                option(),
                market(),
                "delta",
                **changes,
            )
    with pytest.raises(TypeError):
        numerical_greeks(
            engine,
            option(),
            market(),
            "delta",
            time_shift=2**31,
        )
    mismatch = EuropeanOption(
        option_type="call", strike=100, effective_time=START, expiry_time=END
    )
    for operation, args in (
        (engine.price, (mismatch, market())),
        (engine.price_with_greeks, (mismatch, market(), "delta")),
        (
            partial(pricing.implied_volatility, lower_bound=0.0, upper_bound=4.0),
            (engine, mismatch, market(), 10),
        ),
    ):
        with pytest.raises(UnsupportedOperationError):
            operation(*args)


def test_scheduled_greeks_solver_and_concurrency():
    engine = pricing.QuadratureBarrierEngine(asset_step_count=256)
    contract = option(
        observation_schedule=[START + timedelta(days=91), START + timedelta(days=273)],
    )
    context = market()
    quote = engine.price(contract, context)
    result = engine.price_with_greeks(contract, context, greeks="all")
    assert result.price == quote
    for name in ("delta", "gamma", *OTHER_GREEKS):
        assert math.isfinite(getattr(result, name)), name

    def evaluate(index):
        selected = (
            engine
            if index % 2
            else pricing.QuadratureBarrierEngine(asset_step_count=256)
        )
        sigma = pricing.implied_volatility(
            selected,
            contract,
            context,
            quote,
            lower_bound=0.15,
            upper_bound=0.25,
        )
        return selected.price(contract, context), sigma

    with ThreadPoolExecutor(max_workers=4) as pool:
        for price, sigma in pool.map(evaluate, range(4)):
            assert price == quote
            assert sigma == pytest.approx(0.2, rel=0, abs=2e-7)
    for observed, controls, expected_error in (
        (-1, {}, RootNotBracketedError),
        (math.nan, {}, InvalidInputError),
        (quote, {"max_iterations": 0}, InvalidInputError),
    ):
        assert_rejection(
            expected_error,
            pricing.implied_volatility,
            engine,
            contract,
            context,
            observed,
            lower_bound=0.15,
            upper_bound=0.25,
            **controls,
        )
    with pytest.raises(TypeError):
        pricing.implied_volatility(
            engine,
            contract,
            context,
            True,
            lower_bound=0.0,
            upper_bound=4.0,
        )
    with pytest.raises(TypeError):
        pricing.implied_volatility(
            engine,
            contract,
            context,
            quote,
            max_iterations=1.5,
            lower_bound=0.0,
            upper_bound=4.0,
        )
    assert engine.price(contract, context) == quote
    assert context.model_parameters.volatility == 0.2
