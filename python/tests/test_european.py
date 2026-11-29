"""Public API checks, through the Rust extension."""

import math
import numbers
from concurrent.futures import ThreadPoolExecutor
from datetime import UTC, date, datetime
from fractions import Fraction

import pytest
from kiyosi import InvalidInputError
from kiyosi.instruments import EuropeanOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
)
from kiyosi.pricing import AnalyticEuropeanEngine
from support.assertions import assert_decimal_equal, assert_rejection


@pytest.fixture
def base_parameters():
    return BlackScholesMertonParameters(
        risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
    )


def make_option(**changes):
    values = {
        "option_type": "call",
        "strike": 100.0,
        "effective_time": datetime(2025, 1, 1),
        "expiry_time": datetime(2026, 1, 1),
    }
    values.update(changes)
    return EuropeanOption(**values)


@pytest.fixture
def make_context(base_parameters):
    def create(**changes):
        values = {
            "model_parameters": base_parameters,
            "spot_price": 100.0,
            "valuation_time": datetime(2025, 1, 1),
        }
        values.update(changes)
        return PricingContext(**values)

    return create


@pytest.mark.parametrize(
    "direction,expected", (("call", 9.227005508154036), ("put", 6.330080627549918))
)
def test_call_and_put_prices(direction, expected):
    parameters = BlackScholesMertonParameters(
        risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
    )
    context = PricingContext(
        model_parameters=parameters,
        spot_price=100.0,
        valuation_time=datetime(2025, 1, 1),
    )
    option = EuropeanOption(
        option_type=direction,
        strike=100.0,
        effective_time=datetime(2025, 1, 1),
        expiry_time=datetime(2026, 1, 1),
    )
    assert AnalyticEuropeanEngine().price(option, context) == pytest.approx(
        expected, rel=0, abs=1e-12
    )


def test_timezone_free_datetimes_use_stored_components(make_context, subtests):
    class ShadowedTime(datetime):
        year = property(lambda self: 67562)
        hour = property(lambda self: 25)
        microsecond = property(lambda self: 1000001)
        tzinfo = property(lambda self: UTC)

    local = ShadowedTime(2025, 1, 1, 8, 9, 10, 123456)
    expected = datetime(2025, 1, 1, 8, 9, 10, 123456)
    assert make_context(valuation_time=local).valuation_time == expected
    assert make_option(effective_time=local).effective_time == expected
    for time in (
        datetime(1, 1, 1),
        datetime(1600, 1, 1),
        datetime(2500, 1, 1),
        datetime(9999, 12, 31),
        datetime.max,
    ):
        assert make_context(valuation_time=time).valuation_time == time
    for bad in (
        "2025-01-01",
        None,
        1,
        date(2025, 1, 1),
        datetime(2025, 1, 1, tzinfo=UTC),
    ):
        with subtests.test(bad=bad), pytest.raises(TypeError):
            make_context(valuation_time=bad)
        with subtests.test(bad=bad), pytest.raises(TypeError):
            make_option(effective_time=bad)


def test_strict_numeric_protocol_and_native_conversion_failures(make_context, subtests):
    for field in ("risk_free_rate", "dividend_yield", "volatility"):
        for bad in (True, False, "0.2", None, complex(1)):
            values = {
                "risk_free_rate": 0.05,
                "dividend_yield": 0.02,
                "volatility": 0.2,
            }
            values[field] = bad
            with subtests.test(field=field, bad=bad), pytest.raises(TypeError):
                BlackScholesMertonParameters(**values)
    for bad in (True, "100", None):
        with pytest.raises(TypeError):
            make_option(strike=bad)
        with pytest.raises(TypeError):
            make_context(spot_price=bad)
    with pytest.raises(OverflowError):
        make_option(strike=10**1000)
    assert make_option(strike=Fraction(201, 2)).strike == 100.5

    @numbers.Real.register
    class BrokenReal:
        def __float__(self):
            raise MemoryError("conversion failed")

    with pytest.raises(MemoryError):
        make_option(strike=BrokenReal())
    with pytest.raises(TypeError):
        make_option(option_type=1)
    assert_rejection(ValueError, make_option, option_type="Call")
    with pytest.raises(TypeError):
        EuropeanOption("call", 100, datetime(2025, 1, 1), datetime(2026, 1, 1))


def test_domain_errors_and_failed_construction_preserve_inputs(make_context, subtests):
    context, option = make_context(), make_option()
    for bad in (0, -1, math.nan, math.inf, -math.inf):
        factories = (
            (
                lambda bad=bad: make_option(strike=bad),
                InvalidInputError,
            ),
            (
                lambda bad=bad: make_context(spot_price=bad),
                InvalidInputError,
            ),
            (
                lambda bad=bad: BlackScholesMertonParameters(
                    risk_free_rate=0, dividend_yield=0, volatility=bad
                ),
                InvalidInputError,
            ),
        )
        for make, expected_error in factories if bad != 0 else factories[:2]:
            with (
                subtests.test(bad=bad, expected_error=expected_error),
                pytest.raises(expected_error) as error,
            ):
                make()
            assert type(error.value) is expected_error
    for field, expected_error in (
        ("risk_free_rate", InvalidInputError),
        ("dividend_yield", InvalidInputError),
    ):
        values = {"risk_free_rate": 0, "dividend_yield": 0, "volatility": 0.2}
        values[field] = math.inf
        with pytest.raises(expected_error) as error:
            BlackScholesMertonParameters(**values)
        assert type(error.value) is expected_error
    with pytest.raises(InvalidInputError) as error:
        make_option(effective_time=datetime(2027, 1, 1))
    assert type(error.value) is InvalidInputError
    assert_decimal_equal(
        AnalyticEuropeanEngine().price(option, context), 9.227005508154036
    )


def test_owned_readonly_values_and_concurrent_pricing(make_context):
    context, option, engine = (
        make_context(),
        make_option(),
        AnalyticEuropeanEngine(),
    )
    saved = context.model_parameters
    with pytest.raises(AttributeError):
        context.spot_price = 200
    with pytest.raises(AttributeError):
        saved.volatility = 0
    with pytest.raises(AttributeError):
        option.strike = 0
    expected = engine.price(option, context)
    with ThreadPoolExecutor(max_workers=4) as pool:
        futures = [pool.submit(engine.price, option, context) for _ in range(16)]
        prices = [future.result() for future in futures]
        distinct = list(
            pool.map(
                lambda _: AnalyticEuropeanEngine().price(make_option(), make_context()),
                range(16),
            )
        )
    assert prices == [expected] * 16
    assert distinct == prices
    del context
    assert saved.volatility == 0.2
