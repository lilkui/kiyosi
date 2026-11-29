"""Rust FD defaults, representation boundaries, history and solver contracts."""

import math
from datetime import datetime
from datetime import time as clock_time

import pytest
from kiyosi import (
    InvalidInputError,
)
from kiyosi.instruments import (
    KnockInObservation,
    SnowballObservation,
)
from kiyosi.pricing import FiniteDifferenceAutocallableEngine as FD
from kiyosi.pricing import (
    implied_coupon,
    implied_volatility,
    numerical_greeks,
)
from support.assertions import assert_rejection
from test_phoenix import contract as phoenix
from test_snowball import END, market
from test_snowball import contract as snowball


def test_daily_knock_in_market_greeks_match_price_bumps():
    note = snowball(
        knock_in_level=95,
        knock_in_observation=KnockInObservation.every_trading_day(clock_time(0)),
        autocall_observations=SnowballObservation.from_columns(
            [datetime(2025, 2, 3), datetime(2025, 3, 3), END],
            [110, 108, 105],
            knock_out_coupon_rates=[0.08] * 3,
        ),
    )
    context = market(volatility=0.2)
    engine = FD(asset_step_count=800, time_step_count=1200, asset_upper_boundary=400)
    measures = ("rho", "dividend_rho", "vega")
    shared = engine.price_with_greeks(note, context, measures)
    bumped = engine.price_with_greeks(
        note, context, measures, rate_shift=0.0002, volatility_shift=0.0002
    )
    assert shared.price == engine.price(note, context)
    for measure in measures:
        assert getattr(shared, measure) == pytest.approx(
            getattr(bumped, measure), rel=0, abs=0.0002
        )


def test_engine_defaults_and_representation_errors(subtests):
    engine = FD()
    assert ((engine.asset_step_count, engine.time_step_count)) == ((800, 400))
    assert engine.scheme == "rannacher"
    assert engine.asset_upper_boundary is None
    for field in ("asset_step_count", "time_step_count"):
        for value, error in (
            (True, TypeError),
            (2.5, TypeError),
            (2**40, OverflowError),
        ):
            with subtests.test(field=field, value=value), pytest.raises(error):
                FD(**{field: value})
    for fields in ({"scheme": 1}, {"asset_upper_boundary": True}, {"unknown": 1}):
        with pytest.raises(TypeError):
            FD(**fields)
    assert_rejection(ValueError, FD, scheme="unknown")
    for fields in (
        {"time_step_count": 0},
        {"asset_step_count": 2},
        {"asset_upper_boundary": math.nan},
    ):
        assert_rejection(InvalidInputError, lambda fields=fields: FD(**fields))
    with pytest.raises(AttributeError):
        engine.time_step_count = 1
    with pytest.raises(TypeError):
        engine.price(object(), market())
    note = phoenix()
    for operation in (
        lambda: numerical_greeks(
            engine,
            note,
            market(),
            "delta",
            spot_shift=True,
        ),
        lambda: implied_volatility(
            engine,
            note,
            market(),
            True,
            lower_bound=0.0,
            upper_bound=4.0,
        ),
        lambda: implied_volatility(
            engine,
            note,
            market(),
            1,
            max_iterations=2.5,
            lower_bound=0.0,
            upper_bound=4.0,
        ),
        lambda: implied_coupon(engine, note, market(), True),
        lambda: implied_coupon(engine, note, market(), 1, max_iterations=True),
        lambda: implied_coupon(
            engine,
            note,
            market(),
            1,
            quote_convention="shift_maturity_coupon",
        ),
    ):
        with pytest.raises(TypeError):
            operation()
    with pytest.raises(OverflowError):
        implied_coupon(engine, note, market(), 1, max_iterations=2**40)
