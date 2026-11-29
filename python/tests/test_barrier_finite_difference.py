"""Single-barrier FD Greek selection and Python error contracts."""

from functools import partial

import pytest
from kiyosi import (
    InvalidInputError,
    pricing,
)
from kiyosi.pricing import numerical_greeks
from support.assertions import assert_rejection
from test_barrier_binomial import market, option


def test_selective_mixed_requests_stencils_and_failure_state():
    engine = pricing.FiniteDifferenceBarrierEngine(asset_upper_boundary=400)
    contract = option(touch_state="untouched")
    context = market()
    all_values = engine.price_with_greeks(contract, context, greeks="all")
    for greek in (
        "speed",
        "vanna",
        "zomma",
        "charm",
        "color",
    ):
        selected = engine.price_with_greeks(contract, context, greek)
        assert getattr(selected, greek) == getattr(all_values, greek)
        assert selected.delta is None
        assert selected.gamma is None
    h = 0.01
    actual = engine.price_with_greeks(contract, context, "speed")
    high = engine.price_with_greeks(
        contract,
        context.replace(spot_price=100 + h),
        "gamma",
    )
    low = engine.price_with_greeks(
        contract,
        context.replace(spot_price=100 - h),
        "gamma",
    )
    assert actual.speed == pytest.approx(
        (high.gamma - low.gamma) / (2 * h), rel=0, abs=1e-12
    )
    collapsed = numerical_greeks(
        engine,
        contract,
        context,
        ["delta", "gamma", "speed"],
        spot_shift=1e-300,
    )
    assert collapsed.delta is None
    assert collapsed.gamma is None
    assert collapsed.speed is None
    for name, value in (
        ("spot_shift", True),
        ("volatility_shift", "0.1"),
        ("rate_shift", object()),
        ("time_shift", 1.5),
    ):
        with pytest.raises(TypeError):
            numerical_greeks(
                engine,
                contract,
                context,
                "delta",
                **{name: value},
            )
    clipped = pricing.FiniteDifferenceBarrierEngine(asset_upper_boundary=110)
    quote = clipped.price(contract, context)
    assert_rejection(
        InvalidInputError,
        partial(numerical_greeks, clipped),
        contract,
        context,
        "speed",
        spot_shift=6,
    )
    assert clipped.price(contract, context) == quote
    assert engine.price(contract, context) == all_values.price
