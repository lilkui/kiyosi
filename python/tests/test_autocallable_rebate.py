"""Terminal rebates, native boundaries, and quote workflows for autocallables."""

import inspect
import math
from datetime import time
from functools import partial

import pytest
from kiyosi import InvalidInputError, instruments
from kiyosi.instruments import (
    BinarySnowballOption,
    TernarySnowballOption,
)
from kiyosi.pricing import (
    QuadratureAutocallableEngine,
    implied_coupon,
)
from test_phoenix import contract as phoenix
from test_snowball import END, START, contract, market
from test_snowball_variants import make_fixed

FACTORIES = (
    contract,
    phoenix,
    partial(make_fixed, BinarySnowballOption),
    partial(make_fixed, TernarySnowballOption),
)


@pytest.mark.parametrize("factory", FACTORIES)
def test_rebate_validation_defaults_and_immutable_replacement(factory, subtests):
    note = factory()
    for field in ("rebate_rate", "annual_rebate_rate"):
        assert getattr(note, field) == 0
        assert inspect.signature(type(note)).parameters[field].default == 0
        for value in (True, False, None, "0.02"):
            with subtests.test(field=field, value=value):
                with pytest.raises(TypeError):
                    factory(**{field: value})
                with pytest.raises(TypeError):
                    note.replace(**{field: value})
        for value in (-0.01, math.nan, math.inf, -math.inf):
            with subtests.test(field=field, value=value):
                with pytest.raises(InvalidInputError):
                    factory(**{field: value})
                with pytest.raises(InvalidInputError):
                    note.replace(**{field: value})
        edited = note.replace(**{field: 2})
        assert getattr(edited, field) == 2
        assert edited.replace(**{field: Ellipsis}) == edited
        assert edited.replace(**{field: 0}) == note
        assert factory(**{field: 2}) == edited
        assert getattr(note, field) == 0


@pytest.mark.parametrize(
    "factory,extra",
    [
        (
            instruments.SnowballOption.standard,
            {
                "coupon_rate": 0.08,
                "knock_in_level": 80,
                "knock_in_observation_clock_time": time(),
            },
        ),
        (
            instruments.SnowballOption.european,
            {"coupon_rate": 0.08, "knock_in_level": 80},
        ),
        (
            instruments.PhoenixOption.fixed_coupon,
            {"coupon_per_period": 0.01, "expiry_knock_in_level": 80},
        ),
        (
            instruments.PhoenixOption.dynamic_coupon,
            {"coupon_per_period": 0.01, "coupon_barrier_level": 90},
        ),
        (
            instruments.PhoenixOption.standard,
            {
                "knock_in_level": 80,
                "coupon_per_period": 0.01,
                "coupon_barrier_level": 90,
                "knock_in_observation_clock_time": time(),
            },
        ),
    ],
)
def test_presets_preserve_rebates_and_discoverable_defaults(factory, extra):
    fields = dict(
        initial_spot=100,
        knock_out_level=110,
        effective_time=START,
        expiry_time=END,
        autocall_times=[END],
        **extra,
    )
    note = factory(**fields, rebate_rate=0.02, annual_rebate_rate=0.06)
    assert note.rebate_rate == 0.02
    assert note.annual_rebate_rate == 0.06
    assert note.replace(rebate_rate=0, annual_rebate_rate=0) == factory(**fields)
    signature = inspect.signature(factory)
    assert signature.parameters["rebate_rate"].default == 0
    assert signature.parameters["annual_rebate_rate"].default == 0
    for field in ("rebate_rate", "annual_rebate_rate"):
        with pytest.raises(TypeError):
            factory(**fields, **{field: True})
        with pytest.raises(InvalidInputError):
            factory(**fields, **{field: -0.01})


def test_coupon_solvers_preserve_rebate_rates():
    engine = QuadratureAutocallableEngine()
    context = market()
    snow = contract(rebate_rate=0.02, annual_rebate_rate=0.06)
    convention = "shift_maturity_coupon"
    target = engine.price(snow.with_coupon(0.12, quote_convention=convention), context)
    quote = implied_coupon(engine, snow, context, target, quote_convention=convention)
    applied = snow.with_coupon(**quote)
    assert applied.rebate_rate == 0.02
    assert applied.annual_rebate_rate == 0.06
    assert quote["first_observation_coupon"] == pytest.approx(0.12, abs=1e-8)
    bird = phoenix(rebate_rate=0.02, annual_rebate_rate=0.06)
    target = engine.price(bird.with_coupon(coupon_per_period=0.03), context)
    quote = implied_coupon(engine, bird, context, target)
    applied = bird.with_coupon(**quote)
    assert applied.rebate_rate == 0.02
    assert applied.annual_rebate_rate == 0.06
    assert quote["coupon_per_period"] == pytest.approx(0.03, abs=1e-8)
