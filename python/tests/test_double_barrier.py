"""Double-barrier contracts and independent analytic references."""

import math
from datetime import datetime
from itertools import product

import pytest
import QuantLib as ql
from kiyosi import (
    InvalidInputError,
    UnsupportedOperationError,
)
from kiyosi.instruments import DoubleBarrierOption, EuropeanOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
)
from kiyosi.pricing import (
    AnalyticDoubleBarrierEngine,
    AnalyticEuropeanEngine,
    numerical_greeks,
)
from support.assertions import assert_rejection

START, END = datetime(2025, 1, 1), datetime(2026, 1, 1)


def contract(**changes):
    return DoubleBarrierOption(
        **(
            {
                "option_type": "call",
                "strike": 100,
                "effective_time": START,
                "expiry_time": END,
                "lower_barrier": 80,
                "upper_barrier": 120,
                "barrier_type": "knock_out",
            }
            | changes
        )
    )


def market(spot=100, time=START, rate=0.04, dividend=0.01, volatility=0.2):
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=rate, dividend_yield=dividend, volatility=volatility
        ),
        spot_price=spot,
        valuation_time=time,
    )


def reference(direction, kind, spot=100, volatility=0.2, series=20):
    saved = ql.SavedSettings()
    try:
        start, end = ql.Date(1, 1, 2025), ql.Date(1, 1, 2026)
        ql.Settings.instance().evaluationDate = start
        dc = ql.Actual365Fixed()
        process = ql.BlackScholesMertonProcess(
            ql.QuoteHandle(ql.SimpleQuote(spot)),
            ql.YieldTermStructureHandle(ql.FlatForward(start, 0.01, dc)),
            ql.YieldTermStructureHandle(ql.FlatForward(start, 0.04, dc)),
            ql.BlackVolTermStructureHandle(
                ql.BlackConstantVol(start, ql.NullCalendar(), volatility, dc)
            ),
        )
        option = ql.DoubleBarrierOption(
            ql.DoubleBarrier.KnockIn
            if kind == "knock_in"
            else ql.DoubleBarrier.KnockOut,
            80,
            120,
            0,
            ql.PlainVanillaPayoff(
                ql.Option.Call if direction == "call" else ql.Option.Put, 100
            ),
            ql.EuropeanExercise(end),
        )
        option.setPricingEngine(ql.AnalyticDoubleBarrierEngine(process, series))
        return option.NPV()
    finally:
        del saved


def test_prices_greeks_and_parity_match_live_quantlib():
    engine = AnalyticDoubleBarrierEngine()
    for direction, kind in product(("call", "put"), ("knock_in", "knock_out")):
        option = contract(option_type=direction, barrier_type=kind)
        expected = reference(direction, kind)
        assert expected == pytest.approx(
            reference(direction, kind, series=10),
            rel=0,
            abs=1e-10,
        )
        result = engine.price_with_greeks(option, market(), ["delta", "gamma"])
        assert result.price == pytest.approx(expected, rel=0, abs=1e-9)
        low, high = [reference(direction, kind, spot=s) for s in (99.99, 100.01)]
        assert result.delta == pytest.approx((high - low) / 0.02, rel=0, abs=1e-7)
        assert result.gamma == pytest.approx(
            (high - 2 * expected + low) / 0.01**2, rel=0, abs=1e-6
        )
        assert result.vega is None
        other = contract(
            option_type=direction,
            barrier_type="knock_in" if kind == "knock_out" else "knock_out",
        )
        vanilla = EuropeanOption(
            option_type=direction, strike=100, effective_time=START, expiry_time=END
        )
        assert result.price + engine.price(other, market()) == pytest.approx(
            AnalyticEuropeanEngine().price(vanilla, market()),
            rel=0,
            abs=1e-9,
        )


def test_defaults_representations_core_validation_and_owned_replacement(subtests):
    from kiyosi.instruments import BarrierOption

    option = contract()
    single = BarrierOption(
        option_type="call",
        strike=100,
        effective_time=START,
        expiry_time=END,
        barrier_level=80,
        barrier_type="down_and_out",
    )
    for field in (
        "rebate",
        "rebate_timing",
        "observation_times",
        "touch_state",
    ):
        assert getattr(option, field) == getattr(single, field)
    assert ((option.lower_barrier, option.upper_barrier, option.barrier_type)) == (
        (80, 120, "knock_out")
    )
    assert (
        (
            option.option_type,
            option.strike,
            option.effective_time,
            option.expiry_time,
        )
    ) == (("call", 100, START, END))
    for field in ("strike", "lower_barrier", "upper_barrier", "rebate"):
        for value in (True, "100", None, 1 + 0j):
            with (
                subtests.test(field=field, value=value),
                pytest.raises(TypeError),
            ):
                contract(**{field: value})
        with pytest.raises(OverflowError):
            contract(**{field: 10**1000})
    for field in (
        "option_type",
        "barrier_type",
        "rebate_timing",
        "touch_state",
    ):
        with subtests.test(field=field):
            assert_rejection(ValueError, contract, **{field: "unknown"})
        with pytest.raises(TypeError):
            contract(**{field: True})
    for field in ("effective_time", "expiry_time"):
        with pytest.raises(TypeError):
            contract(**{field: "2025-01-01"})
    for values, expected_error in [
        ({"lower_barrier": 0}, InvalidInputError),
        ({"lower_barrier": math.nan}, InvalidInputError),
        ({"upper_barrier": math.inf}, InvalidInputError),
        ({"upper_barrier": 80}, InvalidInputError),
        ({"lower_barrier": 130}, InvalidInputError),
        ({"strike": 0}, InvalidInputError),
        ({"expiry_time": datetime(2024, 1, 1)}, InvalidInputError),
        ({"rebate": -1}, InvalidInputError),
        ({"rebate": math.nan}, InvalidInputError),
        (
            {"barrier_type": "knock_in", "rebate_timing": "at_hit"},
            InvalidInputError,
        ),
        ({"observation_schedule": []}, InvalidInputError),
        (
            {"observation_schedule": [END, END]},
            InvalidInputError,
        ),
        (
            {"observation_schedule": [END, START]},
            InvalidInputError,
        ),
        (
            {
                "observation_schedule": [datetime(2026, 1, 2)],
            },
            InvalidInputError,
        ),
    ]:
        with subtests.test(values=values):
            assert_rejection(expected_error, lambda values=values: contract(**values))
    for changes, error in [
        ({"touch_state": "unknown"}, ValueError),
        ({"touch_state": False}, TypeError),
        ({"strike": True}, TypeError),
    ]:
        assert_rejection(error, option.replace, **changes)
        assert option == contract()
    known = option.replace(
        touch_state="untouched",
    )
    assert known.replace() == known
    assert known.replace(touch_state=None) == option
    assert option.touch_state is None
    scheduled = contract(observation_schedule=(d for d in [START, END]))
    assert scheduled.observation_times == ((START, END))
    assert scheduled.observation_schedule.times == ((START, END))
    with pytest.raises(AttributeError):
        option.upper_barrier = 130


def test_shared_analysis_solving_errors_and_concurrent_reads_preserve_inputs():
    from concurrent.futures import ThreadPoolExecutor
    from datetime import timedelta

    from kiyosi.market import RateTermStructure
    from kiyosi.pricing import implied_volatility

    option = contract(lower_barrier=50, upper_barrier=200)
    context = market()
    engine = AnalyticDoubleBarrierEngine()
    quote = engine.price(option, context)
    solved = implied_volatility(
        engine,
        option,
        context,
        quote,
        lower_bound=0.15,
        upper_bound=0.25,
    )
    assert solved == pytest.approx(0.2, rel=0, abs=1e-7)
    known = option.replace(
        touch_state="untouched",
    )
    later = market(time=START + timedelta(days=1))
    result = engine.price_with_greeks(known, later, greeks="all")
    for name in (
        "delta",
        "gamma",
        "vega",
        "rho",
        "theta",
        "speed",
        "charm",
        "color",
        "vanna",
        "zomma",
    ):
        assert math.isfinite(getattr(result, name))
    for field in (
        "spot_shift",
        "volatility_shift",
        "rate_shift",
        "time_shift",
    ):
        assert_rejection(
            InvalidInputError,
            lambda field=field: numerical_greeks(
                engine,
                option,
                context,
                ["delta"],
                **{field: timedelta() if field == "time_shift" else 0},
            ),
        )
        with pytest.raises(TypeError):
            numerical_greeks(
                engine,
                option,
                context,
                ["delta"],
                **{field: True},
            )
    with pytest.raises(TypeError):
        numerical_greeks(
            engine,
            option,
            context,
            ["delta"],
            time_shift=1.5,
        )
    with pytest.raises(OverflowError):
        implied_volatility(
            engine,
            option,
            context,
            quote,
            max_iterations=2**80,
            lower_bound=0.0,
            upper_bound=4.0,
        )
    fixed = contract(rebate=3, touch_state="touched")
    assert_rejection(
        UnsupportedOperationError,
        lambda: implied_volatility(
            engine,
            fixed,
            later,
            engine.price(fixed, later),
            lower_bound=0.0,
            upper_bound=4.0,
        ),
    )
    node = RateTermStructure(
        reference_time=START,
        times=[END, END + (END - START)],
        factors=[math.exp(-0.04), (math.exp(-0.04)) * 0.5],
    )
    curved = context.replace(
        model_parameters=context.model_parameters.replace(risk_free_rate=node)
    )
    assert_rejection(
        UnsupportedOperationError,
        lambda: engine.price(option, curved),
    )
    assert_rejection(
        UnsupportedOperationError,
        lambda: engine.price_with_greeks(option, curved, []),
    )
    assert_rejection(
        UnsupportedOperationError,
        lambda: implied_volatility(
            engine,
            option,
            curved,
            math.nan,
            lower_bound=0.0,
            upper_bound=4.0,
        ),
    )
    near = market(80.005)
    guarded = engine.price_with_greeks(contract(), near, ["delta", "gamma", "vega"])
    assert guarded.delta is None
    assert guarded.gamma is None
    assert guarded.vega is not None
    with ThreadPoolExecutor(max_workers=2) as pool:
        assert (
            list(
                pool.map(
                    lambda _: engine.price(option, context),
                    range(4),
                )
            )
            == [quote] * 4
        )
    assert option == contract(lower_barrier=50, upper_barrier=200)
    assert context == market()
