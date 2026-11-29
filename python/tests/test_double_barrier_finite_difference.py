"""Double barriers: public contracts and independent pricing references."""

import importlib
import math
from datetime import datetime, timedelta
from itertools import product

import pytest
import QuantLib as ql
from kiyosi import (
    InvalidInputError,
    RootNotBracketedError,
    UnsupportedOperationError,
    pricing,
)
from kiyosi.instruments import DoubleBarrierOption, EuropeanOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
)
from kiyosi.pricing import numerical_greeks
from support.assertions import assert_rejection
from support.terminal import assert_terminal_greeks

START, END = datetime(2025, 1, 1), datetime(2026, 1, 1)
FIRST = START + timedelta(days=180)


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


def market(spot=100, *, time=START, volatility=0.2, dividend=0.01):
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.04, dividend_yield=dividend, volatility=volatility
        ),
        spot_price=spot,
        valuation_time=time,
    )


def continuous_reference(direction, kind, *, spot=100, series=10):
    """Price a zero-rebate double barrier with QuantLib analytics.

    Parameters
    ----------
    direction : {'call', 'put'} or None
        Terminal payoff direction; touch contracts have no strike direction.
    kind : type or str
        Contract class or barrier activation choice used by the test.
    spot : float, optional
        Underlying spot price.
    series : int, optional
        QuantLib image-series truncation budget.

    Returns
    -------
    float
        Independent discounted payoff value.

    Notes
    -----
    Only zero rebates are supported: the QuantLib analytic engine ignores
    the rebate argument.
    """
    with ql.SavedSettings():
        beginning, expiry = ql.Date(1, 1, 2025), ql.Date(1, 1, 2026)
        ql.Settings.instance().evaluationDate = beginning
        day_count = ql.Actual365Fixed()
        process = ql.BlackScholesMertonProcess(
            ql.QuoteHandle(ql.SimpleQuote(spot)),
            ql.YieldTermStructureHandle(ql.FlatForward(beginning, 0.01, day_count)),
            ql.YieldTermStructureHandle(ql.FlatForward(beginning, 0.04, day_count)),
            ql.BlackVolTermStructureHandle(
                ql.BlackConstantVol(beginning, ql.NullCalendar(), 0.2, day_count)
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
            ql.EuropeanExercise(expiry),
        )
        option.setPricingEngine(ql.AnalyticDoubleBarrierEngine(process, series))
        return option.NPV()


def continuous_rebate_references(count):
    # Integrate the killed-Brownian kernel in y, then discount -d(survival).
    # Source: https://www.stat.uchicago.edu/~lalley/Courses/312/BrownianMotion312.pdf, exercise 6.
    width = math.log(125 / 80)
    survival_terms, integral_terms = [], []
    for index in range(count):
        frequency = 2 * index + 1
        coefficient = 4 * (-1 if index % 2 else 1) / (frequency * math.pi)
        decay = 0.5 * 0.2**2 * (frequency * math.pi / width) ** 2
        survival_terms.append(coefficient * math.exp(-decay))
        integral_terms.append(
            coefficient * -math.expm1(-(0.04 + decay)) / (0.04 + decay)
        )
    discounted_survival = math.exp(-0.04) * math.fsum(survival_terms)
    return {
        "at_expiry": 3 * (math.exp(-0.04) - discounted_survival),
        "at_hit": 3 * (1 - discounted_survival - 0.04 * math.fsum(integral_terms)),
        "untouched": 3 * discounted_survival,
    }


def test_continuous_prices_and_greeks_match_stable_independent_references(subtests):
    for direction, kind in product(("call", "put"), ("knock_in", "knock_out")):
        expected = continuous_reference(direction, kind)
        assert expected == pytest.approx(
            continuous_reference(direction, kind, series=20), rel=0, abs=1e-11
        )
        option = contract(option_type=direction, barrier_type=kind)
        errors = []
        for count in (80, 320):
            actual = pricing.FiniteDifferenceDoubleBarrierEngine(
                asset_step_count=count, time_step_count=count
            ).price(option, market())
            errors.append(abs(actual - expected))
        with subtests.test(direction=direction, kind=kind):
            assert errors[1] < errors[0]
            assert errors[1] < 0.01
        engine = pricing.FiniteDifferenceDoubleBarrierEngine(
            asset_step_count=640, time_step_count=800
        )
        actual = engine.price_with_greeks(option, market(), ["delta", "gamma"])
        h = 0.025
        derivatives = []
        for shift in (h, h / 2):
            high = continuous_reference(direction, kind, spot=100 + shift)
            low = continuous_reference(direction, kind, spot=100 - shift)
            derivatives.append(
                ((high - low) / (2 * shift), (high - 2 * expected + low) / shift**2)
            )
        assert derivatives[0][0] == pytest.approx(derivatives[1][0], rel=0, abs=1e-6)
        assert derivatives[0][1] == pytest.approx(derivatives[1][1], rel=0, abs=1e-6)
        assert actual.delta == pytest.approx(derivatives[1][0], rel=0, abs=0.003)
        assert actual.gamma == pytest.approx(derivatives[1][1], rel=0, abs=0.0005)


def test_in_out_parity_preserves_expiry_rebates_and_native_greeks():
    engine = pricing.FiniteDifferenceDoubleBarrierEngine(
        asset_step_count=800, time_step_count=800, asset_upper_boundary=400
    )
    for mode, direction in product(("continuous", "scheduled"), ("call", "put")):
        terms = {
            "option_type": direction,
            "rebate": 2,
            "observation_schedule": [FIRST, END] if mode == "scheduled" else None,
        }
        values = [
            engine.price_with_greeks(
                contract(**terms, barrier_type=kind),
                market(),
                ["delta", "gamma"],
            )
            for kind in ("knock_in", "knock_out")
        ]
        vanilla = pricing.AnalyticEuropeanEngine().price_with_greeks(
            EuropeanOption(
                option_type=direction,
                strike=100,
                effective_time=START,
                expiry_time=END,
            ),
            market(),
            ["delta", "gamma"],
        )
        for measure, budget in (
            ("price", 0.01),
            ("delta", 0.003),
            ("gamma", 0.0005),
        ):
            expected = getattr(vanilla, measure) + (
                2 * math.exp(-0.04) if measure == "price" else 0
            )
            assert sum(getattr(value, measure) for value in values) == pytest.approx(
                expected, rel=0, abs=budget
            )


def test_greek_stencils_and_implied_volatility_follow_existing_contracts():
    engine = pricing.FiniteDifferenceDoubleBarrierEngine(
        asset_step_count=400, time_step_count=800
    )
    option = contract()
    native = engine.price_with_greeks(
        option,
        market(),
        ["delta", "gamma", "vega", "rho"],
    )

    differences = importlib.import_module("price_differences").price_differences
    bumped = differences(
        engine,
        option,
        market(),
        greeks=(
            "delta",
            "gamma",
            "vega",
            "rho",
        ),
    )
    assert native.price == engine.price(option, market())
    for measure, budget in (
        ("delta", 1e-4),
        ("gamma", 2e-4),
        ("vega", 1e-7),
        ("rho", 1e-7),
    ):
        assert getattr(native, measure) == pytest.approx(
            getattr(bumped, measure), rel=0, abs=budget
        )
    solved = pricing.implied_volatility(
        engine,
        option,
        market(),
        native.price,
        lower_bound=0.15,
        upper_bound=0.25,
    )
    assert solved == pytest.approx(0.2, rel=0, abs=1e-6)
    assert_rejection(
        UnsupportedOperationError,
        lambda: pricing.implied_volatility(
            engine,
            option.replace(
                touch_state="touched",
            ),
            market(time=START + timedelta(days=1)),
            0,
            lower_bound=0.0,
            upper_bound=4.0,
        ),
    )
    scheduled = contract(
        observation_schedule=[FIRST, END],
        touch_state="untouched",
    )
    event = engine.price_with_greeks(
        scheduled,
        market(time=FIRST),
        ["theta", "charm", "color"],
    )
    assert event.theta is None
    assert event.charm is None
    assert event.color is None
    at_expiry = engine.price_with_greeks(
        option.replace(
            touch_state="untouched",
        ),
        market(110, time=END),
        greeks="all",
    )
    assert at_expiry.price == 10
    assert_terminal_greeks(at_expiry, 1)


@pytest.mark.parametrize("lower,upper,dividend", ((80, 102, 0), (98, 120, 0.08)))
@pytest.mark.parametrize("timing", ("at_hit", "at_expiry"))
def test_continuous_future_hits_discount_rebates_at_the_correct_time(
    lower, upper, dividend, timing
):
    engine = pricing.FiniteDifferenceDoubleBarrierEngine(
        asset_step_count=800, time_step_count=2000
    )
    hit_time = (
        math.log(upper / 100) / 0.04 if dividend == 0 else math.log(100 / lower) / 0.04
    )
    option = contract(
        lower_barrier=lower,
        upper_barrier=upper,
        rebate=3,
        rebate_timing=timing,
    )
    expected = 3 * math.exp(-0.04 * (hit_time if timing == "at_hit" else 1))
    actual = engine.price(
        option,
        market(volatility=1e-12, dividend=dividend),
    )
    assert actual == pytest.approx(expected, rel=0, abs=1e-4)


def test_continuous_stochastic_rebates_match_independent_exit_time_series(subtests):
    references = continuous_rebate_references(129)
    refined = continuous_rebate_references(257)
    for timing, value in references.items():
        assert value == pytest.approx(refined[timing], rel=0, abs=2e-8)
    engine = pricing.FiniteDifferenceDoubleBarrierEngine(
        asset_step_count=640, time_step_count=800
    )
    # q = r - sigma^2/2 makes log spot driftless and S the log-interval midpoint.
    context = market(dividend=0.02)
    for kind, timing in (
        ("knock_out", "at_hit"),
        ("knock_out", "at_expiry"),
        ("knock_in", "at_expiry"),
    ):
        terms = {
            "upper_barrier": 125,
            "barrier_type": kind,
            "rebate_timing": timing,
        }
        base = engine.price(contract(**terms), context)
        actual = engine.price(contract(**terms, rebate=3), context) - base
        expected = references["untouched" if kind == "knock_in" else timing]
        with subtests.test(kind=kind, timing=timing):
            assert actual == pytest.approx(expected, rel=0, abs=0.001)


def test_requests_representations_and_failures_preserve_inputs():
    engine = pricing.FiniteDifferenceDoubleBarrierEngine(asset_upper_boundary=400)
    instrument = contract(touch_state="untouched")
    context = market()
    result = engine.price_with_greeks(instrument, context, greeks="all")
    for name in (
        "delta",
        "gamma",
        "speed",
        "theta",
        "charm",
        "color",
        "vega",
        "vanna",
        "zomma",
        "rho",
    ):
        assert math.isfinite(getattr(result, name)), name
        selected = engine.price_with_greeks(instrument, context, name)
        assert getattr(result, name) == getattr(selected, name)
    for name, value in (
        ("spot_shift", True),
        ("volatility_shift", "0.1"),
        ("rate_shift", object()),
        ("time_shift", 1.5),
    ):
        with pytest.raises(TypeError):
            numerical_greeks(
                engine,
                instrument,
                context,
                "delta",
                **{name: value},
            )
    for request, controls in (
        ([], {"spot_shift": 0}),
        (["delta"], {"spot_shift": 0}),
    ):
        assert_rejection(
            InvalidInputError,
            lambda request=request, controls=controls: numerical_greeks(
                engine,
                instrument,
                context,
                request,
                **controls,
            ),
        )
    collapsed = numerical_greeks(
        engine,
        instrument,
        context,
        ["delta", "gamma", "speed"],
        spot_shift=1e-300,
    )
    assert collapsed.delta is None
    assert collapsed.gamma is None
    assert collapsed.speed is None
    for bound in (80, 120):
        discontinuous = engine.price_with_greeks(
            contract(), market(bound), greeks="all"
        )
        assert all(
            getattr(discontinuous, name) is None
            for name in (
                "delta",
                "gamma",
                "speed",
                "charm",
                "color",
                "vanna",
                "zomma",
            )
        )
    assert_rejection(
        RootNotBracketedError,
        lambda: pricing.implied_volatility(
            engine,
            instrument,
            context,
            -1,
            lower_bound=0.15,
            upper_bound=0.25,
        ),
    )
    with pytest.raises(TypeError):
        pricing.implied_volatility(
            engine,
            instrument,
            context,
            True,
            lower_bound=0.0,
            upper_bound=4.0,
        )
    with pytest.raises(TypeError):
        pricing.implied_volatility(
            engine,
            instrument,
            context,
            result.price,
            max_iterations=1.5,
            lower_bound=0.0,
            upper_bound=4.0,
        )
    vanilla = EuropeanOption(
        option_type="call", strike=100, effective_time=START, expiry_time=END
    )
    with pytest.raises(UnsupportedOperationError):
        engine.price(vanilla, context)
    assert engine.price(instrument, context) == result.price
    assert context.model_parameters.volatility == 0.2
