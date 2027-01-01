"""Single-barrier quadrature through the public Python API."""

import math
from concurrent.futures import ThreadPoolExecutor
from datetime import timedelta

import pytest
from kiyosi import (
    InvalidInputError,
    RootNotBracketedError,
    pricing,
)
from support.assertions import assert_rejection
from test_barrier_binomial import OTHER_GREEKS, START, market, option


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
    assert engine.price(contract, context) == quote
    assert context.model_parameters.volatility == 0.2
