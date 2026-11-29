"""American approximation contracts shared by the Rust implementation."""

import importlib
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta
from fractions import Fraction
from functools import partial

import pytest
from kiyosi import (
    InvalidInputError,
    NonConvergenceError,
    RootNotBracketedError,
    UnsupportedOperationError,
    pricing,
)
from kiyosi.instruments import AmericanOption, CashOrNothingOption, EuropeanOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
)
from kiyosi.pricing import (
    AnalyticEuropeanEngine,
    BjerksundStenslandVanillaEngine,
    QuadratureVanillaEngine,
    implied_volatility,
    numerical_greeks,
)
from quantlib_reference import american, oracle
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
def base_option(base_terms):
    return AmericanOption(**base_terms)


@pytest.fixture
def base_context(make_market):
    return make_market()


@pytest.fixture
def base_engine():
    return BjerksundStenslandVanillaEngine()


@pytest.fixture
def make_market(base_terms):
    def create(spot=100, rate=0.05, dividend=0.03, volatility=0.2, at=None):
        return PricingContext(
            model_parameters=BlackScholesMertonParameters(
                risk_free_rate=rate, dividend_yield=dividend, volatility=volatility
            ),
            spot_price=spot,
            valuation_time=at or base_terms["effective_time"],
        )

    return create


def test_construction_protocols_validation_order_and_ownership(base_option, base_terms):
    for strike in (0, -1, float("nan"), float("inf")):
        assert_rejection(
            InvalidInputError,
            AmericanOption,
            **dict(base_terms, strike=strike, expiry_time=datetime(2024, 1, 1)),
        )
    assert_rejection(
        InvalidInputError,
        AmericanOption,
        **dict(base_terms, expiry_time=datetime(2024, 1, 1)),
    )
    for fields in (
        {"strike": True},
        {"strike": "100"},
        {"strike": 1 + 0j},
        {"strike": None},
        {"effective_time": datetime(2025, 1, 1).date()},
        {"expiry_time": "2026-01-01"},
        {"option_type": 1},
        {"unknown": 1},
    ):
        with pytest.raises(TypeError):
            AmericanOption(**dict(base_terms, **fields))
    assert_rejection(ValueError, AmericanOption, **dict(base_terms, option_type="CALL"))
    with pytest.raises(OverflowError):
        AmericanOption(**dict(base_terms, strike=10**1000))
    assert AmericanOption(**dict(base_terms, strike=Fraction(201, 2))).strike == 100.5
    assert base_option == AmericanOption(**base_terms)
    assert base_option.effective_time == base_terms["effective_time"]
    assert base_option.expiry_time == base_terms["expiry_time"]
    assert base_option.option_type == "call"
    with pytest.raises(AttributeError):
        base_option.strike = 105


def test_greeks_defaults_scalar_differences_and_shared_solving(
    base_context, base_engine, base_option, base_terms, subtests
):

    differences = importlib.import_module("price_differences").price_differences
    for direction in ("call", "put"):
        option = AmericanOption(**dict(base_terms, option_type=direction))
        result = base_engine.price_with_greeks(option, base_context, greeks="all")
        numerical = differences(base_engine, option, base_context)
        for name in GREEKS:
            with subtests.test(direction=direction, name=name):
                assert getattr(result, name) == pytest.approx(
                    getattr(numerical, name), rel=0, abs=1e-7
                )
                selected = base_engine.price_with_greeks(option, base_context, name)
                assert selected.require(name) == getattr(result, name)
                assert (
                    getattr(selected, "gamma" if name == "delta" else "delta") is None
                )
        assert implied_volatility(
            base_engine,
            option,
            base_context,
            result.price,
            lower_bound=0.0,
            upper_bound=4.0,
        ) == pytest.approx(0.2, rel=0, abs=1e-6)
        assert implied_volatility(
            base_engine,
            option,
            base_context,
            result.price,
            lower_bound=0.1,
            upper_bound=0.4,
        ) == pytest.approx(0.2, rel=0, abs=1e-6)
    quote = base_engine.price(base_option, base_context)
    with ThreadPoolExecutor(max_workers=4) as pool:
        values = list(
            pool.map(
                lambda _: implied_volatility(
                    base_engine,
                    base_option,
                    base_context,
                    quote,
                    lower_bound=0.0,
                    upper_bound=4.0,
                ),
                range(8),
            )
        )
    for value in values:
        assert value == pytest.approx(0.2, rel=0, abs=1e-6)
    assert_rejection(
        RootNotBracketedError,
        implied_volatility,
        base_engine,
        base_option,
        base_context,
        -1,
        lower_bound=0.0,
        upper_bound=4.0,
    )
    assert_rejection(
        NonConvergenceError,
        implied_volatility,
        base_engine,
        base_option,
        base_context,
        quote,
        max_iterations=1,
        price_tolerance=1e-16,
        parameter_tolerance=1e-16,
        lower_bound=0.0,
        upper_bound=4.0,
    )
    assert base_context.spot_price == 100
    assert base_context.model_parameters.volatility == 0.2
    assert base_engine.price(base_option, base_context) == quote


def test_analysis_rejects_protocols_and_unsupported_pairs(
    base_context, base_engine, base_option, base_terms
):
    for settings in (
        {"spot_shift": 0},
        {"volatility_shift": float("nan")},
        {"rate_shift": -1},
        {"time_shift": timedelta(days=0)},
    ):
        assert_rejection(
            InvalidInputError,
            partial(numerical_greeks, base_engine),
            base_option,
            base_context,
            "delta",
            **settings,
        )
    for settings in (
        {"spot_shift": True},
        {"volatility_shift": "0.01"},
        {"time_shift": 1.5},
        {"time_shift": True},
        {"unknown": 1},
    ):
        with pytest.raises(TypeError):
            numerical_greeks(
                base_engine, base_option, base_context, "delta", **settings
            )
    with pytest.raises(TypeError):
        numerical_greeks(
            base_engine, base_option, base_context, "delta", time_shift=2**31
        )
    for settings in (
        {"max_iterations": True},
        {"max_iterations": 1.5},
        {"lower_bound": True},
        {"unknown": 1},
    ):
        with pytest.raises(TypeError):
            implied_volatility(
                base_engine,
                base_option,
                base_context,
                10,
                **{"lower_bound": 0.0, "upper_bound": 4.0, **settings},
            )
    with pytest.raises(OverflowError):
        implied_volatility(
            base_engine,
            base_option,
            base_context,
            10,
            max_iterations=2**31,
            lower_bound=0.0,
            upper_bound=4.0,
        )
    with pytest.raises(TypeError):
        implied_volatility(
            base_engine,
            base_option,
            base_context,
            True,
            lower_bound=0.0,
            upper_bound=4.0,
        )
    for kwargs in (
        {"greeks": None},
        {"greeks": 1},
    ):
        with pytest.raises(TypeError):
            numerical_greeks(base_engine, base_option, base_context, **kwargs)
    for instrument in (
        EuropeanOption(**base_terms),
        CashOrNothingOption(**base_terms, payout=10),
    ):
        with pytest.raises(UnsupportedOperationError):
            base_engine.price(instrument, base_context)
        with pytest.raises(UnsupportedOperationError):
            base_engine.price_with_greeks(instrument, base_context, "delta")
        with pytest.raises(UnsupportedOperationError):
            implied_volatility(
                base_engine,
                instrument,
                base_context,
                10,
                lower_bound=0.0,
                upper_bound=4.0,
            )
    with pytest.raises(UnsupportedOperationError):
        AnalyticEuropeanEngine().price(base_option, base_context)
    with pytest.raises(UnsupportedOperationError):
        implied_volatility(
            AnalyticEuropeanEngine(),
            base_option,
            base_context,
            10,
            lower_bound=0.0,
            upper_bound=4.0,
        )


AMERICAN_REFERENCE = oracle.load_fixture("american.json")


@pytest.mark.parametrize(
    "scenario", AMERICAN_REFERENCE["scenarios"], ids=lambda row: row["case_id"]
)
def test_american_engines_match_refined_quantlib(scenario, make_market, subtests):
    inputs = scenario["inputs"]
    option = AmericanOption(
        option_type=inputs["option"],
        strike=inputs["strike"],
        effective_time=datetime.fromisoformat(inputs["effective_time"]),
        expiry_time=datetime.fromisoformat(inputs["expiry_time"]),
    )
    context = make_market(
        inputs["spot"],
        inputs["rate"],
        inputs["dividend"],
        inputs["volatility"],
        datetime.fromisoformat(inputs["valuation"]),
    )
    measures = oracle.MEASURES if scenario["wrapper"] else ("price", "delta", "gamma")
    reference = scenario["outputs"]
    uncertainty = scenario["uncertainty"]
    assert (
        reference.keys()
        == uncertainty.keys()
        == set(measures) - american.exclusions(inputs).keys()
    )
    names = sorted(reference.keys() - {"price"})
    for profile in AMERICAN_REFERENCE["profiles"]:
        engine_name = profile["engine"]
        engine = getattr(pricing, engine_name)(**profile["settings"])
        native = engine_name in (
            "CoxRossRubinsteinVanillaEngine",
            "FiniteDifferenceVanillaEngine",
        )
        with subtests.test(engine=engine_name):
            if native:
                result = engine.price_with_greeks(option, context, names)
                actual = {name: getattr(result, name) for name in reference}
                if engine_name == "CoxRossRubinsteinVanillaEngine" and "vega" in names:
                    actual["vega"] = numerical_greeks(
                        engine, option, context, "vega", **profile["shifts"]
                    ).vega
            elif scenario["wrapper"]:
                result = numerical_greeks(
                    engine, option, context, names, **profile["shifts"]
                )
                actual = {name: getattr(result, name) for name in reference}
            else:
                actual = {"price": engine.price(option, context)}

            for name, value in actual.items():
                if name == "price" and engine_name in (
                    "BjerksundStenslandVanillaEngine",
                    "MonteCarloVanillaEngine",
                ):
                    tolerance = profile["tolerances"][name]
                else:
                    budget = (
                        "tolerances"
                        if native and name in ("price", "delta", "gamma")
                        else "numerical_tolerances"
                    )
                    tolerance = profile[budget][name] + uncertainty[name]
                with subtests.test(measure=name):
                    assert value == pytest.approx(reference[name], rel=0, abs=tolerance)


@pytest.mark.parametrize("direction", ("call", "put"))
def test_american_quadrature_strike_batch_matches_scalar_continuation(
    base_option, make_market, direction
):
    option = base_option.replace(option_type=direction)
    context = make_market(dividend=0.06, volatility=0.25)
    engine = QuadratureVanillaEngine()
    strikes = (110, 75, 100, 130, 75)
    prices = engine.price_strikes(option, context, strikes=iter(strikes))
    expected = tuple(engine.price(option.replace(strike=k), context) for k in strikes)
    assert prices == pytest.approx(expected, abs=5e-11, rel=0)
    assert prices[1] == prices[4]
    assert engine.price_strikes(option, context, strikes=()) == ()
    with pytest.raises(InvalidInputError):
        engine.price_strikes(option, context, strikes=(100, -1))
