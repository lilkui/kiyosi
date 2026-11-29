"""Single-barrier CRR contracts, event handling and independent references."""

import math
import numbers
from datetime import datetime, timedelta

import pytest
from kiyosi import (
    InvalidInputError,
    RootNotBracketedError,
    pricing,
)
from kiyosi.instruments import BarrierOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
    TradingCalendar,
)
from support.assertions import assert_rejection

START = datetime(2025, 1, 1)

END = START + timedelta(days=360)

KINDS = ("up_and_in", "up_and_out", "down_and_in", "down_and_out")

OTHER_GREEKS = (
    "speed",
    "theta",
    "charm",
    "color",
    "vega",
    "volga",
    "vanna",
    "zomma",
    "rho",
    "dividend_rho",
)


def market(spot=100, valuation=START, rate=0.03, volatility=0.2, dividend=0.01):
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=rate, dividend_yield=dividend, volatility=volatility
        ),
        spot_price=spot,
        valuation_time=valuation,
    )


def option(kind="down_and_out", direction="call", **changes):
    terms = {
        "option_type": direction,
        "strike": 100,
        "effective_time": START,
        "expiry_time": END,
        "barrier_level": 120 if kind.startswith("up") else 80,
        "barrier_type": kind,
        "calendar": TradingCalendar.all_days(),
    }
    terms.update(changes)
    return BarrierOption(**terms)


def test_defaults_strict_settings_and_owned_values():
    factory = pricing.CoxRossRubinsteinBarrierEngine
    assert factory().step_count == 256
    assert repr(factory()) == "CoxRossRubinsteinBarrierEngine(step_count=256)"

    class Index:
        def __index__(self):
            return 17

    numbers.Integral.register(Index)
    assert factory(step_count=Index()).step_count == 17
    for steps in (1, 1_000_000):
        engine = factory(step_count=steps)
        assert engine.step_count == steps
        with pytest.raises(AttributeError):
            engine.step_count = 2
    for value in (0, -1, 1_000_001):
        assert_rejection(InvalidInputError, factory, step_count=value)
    for value in (True, False, 1.0, 1.5, "1", None):
        with pytest.raises(TypeError):
            factory(step_count=value)
    for value in (2**31, -(2**31) - 1):
        with pytest.raises(OverflowError):
            factory(step_count=value)
    with pytest.raises(TypeError):
        factory(unknown=1)
    with pytest.raises(TypeError):
        factory(17)


def test_only_requested_node_greeks_are_returned():
    for steps in (1, 2, 256):
        engine = pricing.CoxRossRubinsteinBarrierEngine(step_count=steps)
        contract, context = option(), market()
        result = engine.price_with_greeks(contract, context, greeks="all")
        assert result.delta is not None
        assert (result.gamma is not None) == (steps >= 2)
        for name in OTHER_GREEKS:
            assert getattr(result, name) is None
        for name in ("delta", "gamma", *OTHER_GREEKS):
            selected = engine.price_with_greeks(
                contract,
                context,
                name,
            )
            assert getattr(selected, name) == getattr(result, name)
            assert selected.price == result.price
            if name in OTHER_GREEKS:
                assert selected.status(name) == "unsupported"


def test_solver_tree_domain_and_failures_preserve_inputs():
    engine = pricing.CoxRossRubinsteinBarrierEngine()
    contract, context = option(barrier_level=60), market()
    quote = engine.price(contract, context)
    solved = pricing.implied_volatility(
        engine,
        contract,
        context,
        quote,
        lower_bound=1e-8,
        upper_bound=0.5,
    )
    assert engine.price(
        contract,
        market(volatility=solved),
    ) == pytest.approx(quote, rel=0, abs=2e-7)
    for price, controls, expected_error in (
        (
            quote,
            {"upper_bound": 0.0002},
            RootNotBracketedError,
        ),
        (-1, {"upper_bound": 0.5}, RootNotBracketedError),
        (math.nan, {}, InvalidInputError),
        (quote, {"max_iterations": 0}, InvalidInputError),
    ):
        assert_rejection(
            expected_error,
            pricing.implied_volatility,
            engine,
            contract,
            context,
            price,
            **{"lower_bound": 0.0, "upper_bound": 4.0, **controls},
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
    assert engine.step_count == 256
