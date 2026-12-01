"""Digital contracts shared by the Rust implementation."""

import importlib
import math
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta
from fractions import Fraction
from functools import partial

import pytest
import QuantLib as ql
from kiyosi import (
    InvalidInputError,
    RootNotBracketedError,
    UnsupportedOperationError,
)
from kiyosi.instruments import AssetOrNothingOption, CashOrNothingOption, EuropeanOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
    RateTermStructure,
)
from kiyosi.pricing import (
    AnalyticDigitalEngine,
    AnalyticEuropeanEngine,
    implied_volatility,
    numerical_greeks,
)
from support.assertions import assert_rejection

GREEKS = (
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
)


@pytest.fixture
def base_terms():
    return {
        "option_type": "call",
        "strike": 100,
        "effective_time": datetime(2025, 1, 1),
        "expiry_time": datetime(2026, 1, 1),
    }


@pytest.fixture
def base_context(base_terms):
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
        ),
        spot_price=100,
        valuation_time=base_terms["effective_time"],
    )


@pytest.fixture
def base_engine():
    return AnalyticDigitalEngine()


@pytest.fixture
def make_options(base_terms):
    def create(**changes):
        terms = dict(base_terms, **changes)
        return (CashOrNothingOption(**terms, payout=10), AssetOrNothingOption(**terms))

    return create


@pytest.mark.parametrize(
    "cls,expected,extra",
    (
        (CashOrNothingOption, 4.945810910532236, {"payout": 10}),
        (AssetOrNothingOption, 58.6851146134764, {}),
    ),
)
def test_prices_greeks_and_volatility_recovery(
    base_context, base_engine, base_terms, cls, expected, extra
):
    option = cls(**base_terms, **extra)
    result = base_engine.price_with_greeks(option, base_context, greeks="all")
    assert result.price == pytest.approx(expected, rel=0, abs=1e-12)
    assert implied_volatility(
        base_engine,
        option,
        base_context,
        result.price,
        lower_bound=0.1,
        upper_bound=0.22,
    ) == pytest.approx(0.2, rel=0, abs=1e-7)
    for name in GREEKS:
        selected = base_engine.price_with_greeks(option, base_context, name)
        assert getattr(selected, name) == getattr(result, name)
        assert selected.require(name) == getattr(result, name)
        assert getattr(selected, "gamma" if name == "delta" else "delta") is None
    assert option.option_type == "call"
    assert option.strike == 100
    assert option.effective_time == base_terms["effective_time"]
    assert option.expiry_time == base_terms["expiry_time"]
    assert option == cls(**base_terms, **extra)
    with pytest.raises(AttributeError):
        option.strike = 105


def test_live_quantlib_prices_greeks_and_scalar_differences(base_engine, subtests):

    digital = importlib.import_module("quantlib_reference.digital")
    oracle = importlib.import_module("quantlib_reference.oracle")
    differences = importlib.import_module("price_differences").price_differences
    oracle.require_version()
    config = oracle.load_fixture("digital.json")
    cases = dict(digital.scenarios(config))
    for identifier in ("ql-digital-cash-call-100-365d", "ql-digital-asset-put-100-1d"):
        inputs = cases[identifier]
        cls = (
            CashOrNothingOption if inputs["payoff"] == "cash" else AssetOrNothingOption
        )
        option = cls(
            option_type=inputs["option"],
            strike=inputs["strike"],
            effective_time=datetime.fromisoformat(inputs["effective_time"]),
            expiry_time=datetime.fromisoformat(inputs["expiry_time"]),
            **({"payout": inputs["payout"]} if inputs["payoff"] == "cash" else {}),
        )
        context = PricingContext(
            model_parameters=BlackScholesMertonParameters(
                risk_free_rate=inputs["rate"],
                dividend_yield=inputs["dividend"],
                volatility=inputs["volatility"],
            ),
            spot_price=inputs["spot"],
            valuation_time=datetime.fromisoformat(inputs["valuation"]),
        )
        with ql.SavedSettings():
            reference, uncertainty = oracle.reference(inputs, digital.STABILITY)
        # Reference time Greeks are unavailable when a whole-day stencil reaches expiry.
        smooth = (option.expiry_time - context.valuation_time).days > 2
        names = tuple(reference.keys() - {"price"}) if smooth else ("delta", "gamma")
        result = base_engine.price_with_greeks(option, context, names)
        for name, expected in reference.items():
            if name != "price" and name not in names:
                continue
            with subtests.test(case=identifier, measure=name):
                assert getattr(result, name) == pytest.approx(
                    expected,
                    rel=0,
                    abs=config["profile_defaults"]["tolerances"][name]
                    + uncertainty[f"uncertainty_{name}"],
                )
        if smooth:
            for bump in (0.01, 0.02):
                numeric = differences(
                    base_engine, option, context, names, spot_shift=bump
                )
                for name in names:
                    with subtests.test(case=identifier, measure=name, bump=bump):
                        assert getattr(numeric, name) == pytest.approx(
                            reference[name],
                            rel=0,
                            abs=config["profile_defaults"]["numerical_tolerances"][name]
                            + uncertainty[f"uncertainty_{name}"],
                        )


def test_constructor_domains_and_native_representation_errors(base_terms, subtests):
    for cls in (CashOrNothingOption, AssetOrNothingOption):
        extra = {"payout": 10} if cls is CashOrNothingOption else {}
        for strike in (0, -1, math.nan, math.inf):
            assert_rejection(
                InvalidInputError,
                cls,
                **dict(base_terms, strike=strike),
                **extra,
            )
        assert_rejection(
            InvalidInputError,
            cls,
            **dict(base_terms, expiry_time=datetime(2024, 1, 1)),
            **extra,
        )
        for field in ("strike", *extra):
            for value in (True, "1", None, 1j):
                with (
                    subtests.test(field=field, value=value),
                    pytest.raises(TypeError),
                ):
                    cls(**(base_terms | extra | {field: value}))
            with pytest.raises(OverflowError):
                cls(**(base_terms | extra | {field: 10**1000}))
        for value in (True, 1, None):
            with pytest.raises(TypeError):
                cls(**dict(base_terms, option_type=value), **extra)
        assert_rejection(
            ValueError, cls, **dict(base_terms, option_type="Call"), **extra
        )
        for field in ("effective_time", "expiry_time"):
            for value in ("2025-01-01", None, datetime(2025, 1, 1).date()):
                with pytest.raises(TypeError):
                    cls(**dict(base_terms, **{field: value}), **extra)
        with pytest.raises(TypeError):
            cls("call", 100, datetime(2025, 1, 1), datetime(2026, 1, 1))
    for payout in (0, -1, math.nan, math.inf):
        assert_rejection(
            InvalidInputError,
            CashOrNothingOption,
            **base_terms,
            payout=payout,
        )
    # All representation checks precede the core's payout-first domain validation.
    with pytest.raises(TypeError):
        CashOrNothingOption(**dict(base_terms, strike=True), payout=0)
    with pytest.raises(InvalidInputError, match="^payout must be finite and positive$"):
        CashOrNothingOption(**dict(base_terms, strike=0), payout=0)
    valid = CashOrNothingOption(
        **dict(base_terms, strike=Fraction(201, 2)), payout=Fraction(3, 2)
    )
    assert valid.strike == 100.5
    assert valid.payout == 1.5


def test_requests_settings_solver_errors_and_failure_state(
    base_context, base_engine, base_terms, make_options
):
    for option in make_options():
        quote = base_engine.price(option, base_context)
        for changes in (
            {},
            {"greeks": True},
            {"greeks": [1]},
        ):
            with pytest.raises(TypeError):
                numerical_greeks(base_engine, option, base_context, **changes)
        assert_rejection(
            ValueError, base_engine.price_with_greeks, option, base_context, "Delta"
        )
        for field in (
            "spot_shift",
            "volatility_shift",
            "rate_shift",
            "time_shift",
        ):
            for value in (True, "1") + (
                ()
                if field in ("spot_shift", "volatility_shift", "time_shift")
                else (None,)
            ):
                with pytest.raises(TypeError):
                    numerical_greeks(
                        base_engine, option, base_context, "delta", **{field: value}
                    )
            for value in (0, -1):
                assert_rejection(
                    InvalidInputError,
                    partial(numerical_greeks, base_engine),
                    option,
                    base_context,
                    "delta",
                    **{
                        field: timedelta(days=value) if field == "time_shift" else value
                    },
                )
        with pytest.raises(TypeError):
            numerical_greeks(base_engine, option, base_context, "delta", time_shift=1.5)
        with pytest.raises(TypeError):
            numerical_greeks(
                base_engine, option, base_context, "delta", time_shift=2**40
            )
        for settings in (
            {"lower_bound": -0.1},
            {"lower_bound": 4},
            {"upper_bound": math.inf},
            {"max_iterations": 0},
            {"price_tolerance": 0},
            {"parameter_tolerance": math.nan},
        ):
            assert_rejection(
                InvalidInputError,
                implied_volatility,
                base_engine,
                option,
                base_context,
                quote,
                **{"lower_bound": 0.0, "upper_bound": 4.0, **settings},
            )
        for value, expected_error in (
            (math.nan, InvalidInputError),
            (-1, RootNotBracketedError),
            (1000, RootNotBracketedError),
        ):
            assert_rejection(
                expected_error,
                implied_volatility,
                base_engine,
                option,
                base_context,
                value,
                lower_bound=0.0,
                upper_bound=4.0,
            )
        for settings in ({"lower_bound": True}, {"max_iterations": 1.0}):
            with pytest.raises(TypeError):
                implied_volatility(
                    base_engine,
                    option,
                    base_context,
                    quote,
                    **{"lower_bound": 0.0, "upper_bound": 4.0, **settings},
                )
        assert base_engine.price(option, base_context) == quote
        assert base_context.model_parameters.volatility == 0.2
        with pytest.raises(UnsupportedOperationError):
            AnalyticEuropeanEngine().price(option, base_context)
    with pytest.raises(UnsupportedOperationError):
        base_engine.price(EuropeanOption(**base_terms), base_context)


def test_curves_coverage_time_knots_and_concurrency(
    base_context, base_engine, base_terms, make_options
):
    start, end = base_terms["effective_time"], base_terms["expiry_time"]
    knot = start + timedelta(days=180)
    curve = RateTermStructure(
        reference_time=start,
        times=[knot, end],
        factors=[
            math.exp(-0.02 * 180 / 365),
            math.exp(-0.02 * 180 / 365 - 0.08 * 185 / 365),
        ],
    )
    model = base_context.model_parameters.replace(risk_free_rate=curve)
    context = base_context.replace(model_parameters=model, valuation_time=knot)
    flat = context.replace(
        model_parameters=model.replace(
            risk_free_rate=RateTermStructure.flat(0.08, reference_time=knot)
        )
    )
    short = RateTermStructure(reference_time=start, times=[knot], factors=[0.99])
    uncovered = base_context.replace(
        model_parameters=model.replace(dividend_yield=short)
    )
    for option in make_options():
        actual = base_engine.price_with_greeks(option, context, greeks="all")
        expected = base_engine.price_with_greeks(option, flat, greeks="all")
        for name in ("price", *GREEKS):
            assert getattr(actual, name) == pytest.approx(
                getattr(expected, name), rel=0, abs=1e-10
            )
        assert_rejection(InvalidInputError, base_engine.price, option, uncovered)
        assert_rejection(
            InvalidInputError,
            implied_volatility,
            base_engine,
            option,
            uncovered,
            0,
            lower_bound=0.0,
            upper_bound=4.0,
        )
        with ThreadPoolExecutor(max_workers=4) as pool:
            prices = list(
                pool.map(
                    lambda _, option=option: base_engine.price(option, context),
                    range(16),
                )
            )
        assert prices == [actual.price] * 16
