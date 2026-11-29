"""Finite-difference public contracts and independent reference profiles."""

import importlib
import math
import numbers
from datetime import datetime, timedelta
from functools import partial
from itertools import repeat
from struct import calcsize
from typing import get_args

import pytest
import QuantLib as ql
from kiyosi import (
    InvalidInputError,
    NonConvergenceError,
    RootNotBracketedError,
    UnsupportedOperationError,
)
from kiyosi.instruments import (
    AmericanOption,
    AssetOrNothingOption,
    CashOrNothingOption,
    EuropeanOption,
)
from kiyosi.market import RateTermStructure
from kiyosi.pricing import (
    AnalyticEuropeanEngine,
    FiniteDifferenceBarrierEngine,
    FiniteDifferenceDigitalEngine,
    FiniteDifferenceDoubleBarrierEngine,
    FiniteDifferenceHestonVanillaEngine,
    FiniteDifferenceScheme,
    FiniteDifferenceVanillaEngine,
    implied_volatility,
    numerical_greeks,
)
from support.assertions import assert_rejection
from test_binomial import DIGITAL, END, START, VANILLA, contract, market

KINDS = (*VANILLA, *DIGITAL)
FACTORIES = (
    FiniteDifferenceVanillaEngine,
    FiniteDifferenceDigitalEngine,
    FiniteDifferenceBarrierEngine,
    FiniteDifferenceDoubleBarrierEngine,
)
SCHEMES = ("explicit_euler", "implicit_euler", "crank_nicolson", "rannacher")


@pytest.mark.parametrize("heston", (False, True), ids=("bsm", "heston"))
def test_fd_strike_batch_stops_reading_at_workspace_limit(heston):
    from test_heston import context as heston_context

    engine = (
        FiniteDifferenceHestonVanillaEngine()
        if heston
        else FiniteDifferenceVanillaEngine()
    )
    context = heston_context() if heston else market()
    limit = (1 << 28) // (calcsize("P") + 3 * calcsize("d"))

    def strikes():
        yield from repeat(100.0, limit + 1)
        pytest.fail("read past the first strike exceeding the workspace limit")

    with pytest.raises(InvalidInputError, match="strike batch exceeds workspace"):
        engine.price_strikes(contract(EuropeanOption), context, strikes=strikes())


@pytest.mark.parametrize("american", (False, True), ids=("european", "american"))
@pytest.mark.parametrize("heston", (False, True), ids=("bsm", "heston"))
def test_surface_stops_reading_strikes_at_workspace_limit(american, heston):
    from test_heston import context as heston_context

    engine = (
        FiniteDifferenceHestonVanillaEngine()
        if heston
        else FiniteDifferenceVanillaEngine()
    )
    context = heston_context() if heston else market()
    instrument = contract(AmericanOption) if american else contract(EuropeanOption)

    def strikes():
        for _ in range(16_774):
            yield 100.0
        pytest.fail(
            "read beyond the first strike exceeding the surface workspace limit"
        )

    with pytest.raises(
        InvalidInputError, match="surface output exceeds workspace budget"
    ):
        engine.price_surface(
            instrument, context, expiries=[END] * 1000, strikes=strikes()
        )


def engine_for(kind, **settings):
    return (
        FiniteDifferenceVanillaEngine
        if kind in VANILLA
        else FiniteDifferenceDigitalEngine
    )(**settings)


def test_settings_defaults_representation_validation_and_immutability():
    @numbers.Integral.register
    class Index:
        def __index__(self):
            return 17

    assert get_args(FiniteDifferenceScheme) == SCHEMES
    for factory in FACTORIES:
        engine = factory()
        assert (
            (
                engine.asset_step_count,
                engine.time_step_count,
                engine.scheme,
                engine.asset_upper_boundary,
            )
        ) == ((800, 400, "rannacher", None))
        assert factory(asset_step_count=Index()).asset_step_count == 17
        for count in (3, 10_001, 1_000_000):
            assert factory(asset_step_count=count).asset_step_count == count
        for count in (1, 100_001, 1_000_000):
            assert factory(time_step_count=count).time_step_count == count
        for name, minimum in (("asset_step_count", 3), ("time_step_count", 1)):
            for bad in (-1, 0, minimum - 1):
                assert_rejection(InvalidInputError, factory, **{name: bad})
            for bad in (True, False, 1.0, 1.5, "3", None):
                with pytest.raises(TypeError):
                    factory(**{name: bad})
            for bad in (2**31, -(2**31) - 1):
                with pytest.raises(OverflowError):
                    factory(**{name: bad})
        for name in ("asset_step_count", "time_step_count"):
            assert_rejection(InvalidInputError, factory, **{name: 2**31 - 1})
        for bad in (0, -1, math.nan, math.inf):
            assert_rejection(InvalidInputError, factory, asset_upper_boundary=bad)
        for bad in (True, "400", object()):
            with pytest.raises(TypeError):
                factory(asset_upper_boundary=bad)
        for bad in (None, 0, True):
            with pytest.raises(TypeError):
                factory(scheme=bad)
        assert_rejection(ValueError, factory, scheme="CrankNicolson")
        for choice in SCHEMES:
            assert factory(scheme=choice).scheme == choice
        with pytest.raises(TypeError):
            factory(unknown=1)
        with pytest.raises(TypeError):
            factory(400)
        with pytest.raises(TypeError):
            factory(asset_step_count=0, asset_upper_boundary=True)
        for name in (
            "asset_step_count",
            "time_step_count",
            "scheme",
            "asset_upper_boundary",
        ):
            with pytest.raises(AttributeError):
                setattr(engine, name, 1)


@pytest.mark.parametrize("kind", KINDS)
def test_analysis_requests_shifts_failures_and_input_ownership(kind):
    engine, option, context = engine_for(kind), contract(kind), market()
    baseline = engine.price(option, context)
    for settings in (
        {"spot_shift": 0},
        {"volatility_shift": math.nan},
        {"rate_shift": math.inf},
        {"time_shift": timedelta(days=0)},
    ):
        assert_rejection(
            InvalidInputError,
            partial(numerical_greeks, engine),
            option,
            context,
            "delta",
            **settings,
        )
    for settings in (
        {"spot_shift": True},
        {"rate_shift": "1"},
        {"time_shift": True},
        {"time_shift": 1.5},
        {"unknown": 1},
    ):
        with pytest.raises(TypeError):
            numerical_greeks(engine, option, context, "delta", **settings)
    with pytest.raises(TypeError):
        numerical_greeks(engine, option, context, "delta", time_shift=2**31)
    with pytest.raises(TypeError):
        engine.price_with_greeks(option, context)
    with pytest.raises(TypeError):
        engine.price_with_greeks(option, context, "delta", greeks="all")
    assert_rejection(ValueError, engine.price_with_greeks, option, context, "unknown")
    other = contract(CashOrNothingOption if kind in VANILLA else EuropeanOption)
    with pytest.raises(UnsupportedOperationError):
        engine.price(other, context)
    with pytest.raises(UnsupportedOperationError):
        implied_volatility(
            engine, other, context, baseline, lower_bound=0.0, upper_bound=4.0
        )
    for shift in (1e-300, 100):
        assert (
            numerical_greeks(engine, option, context, "speed", spot_shift=shift).speed
            is None
        )
    assert engine.price(option, context) == baseline
    assert (
        (
            context.spot_price,
            context.model_parameters.volatility,
            engine.asset_upper_boundary,
        )
    ) == ((100, 0.2, None))
    result = engine.price_with_greeks(option, context, "delta")
    del engine, option, context
    assert math.isfinite(result.price) and math.isfinite(result.delta)


def test_curve_greek_bumps_preserve_existing_parallel_spread(subtests):
    risk = RateTermStructure(
        reference_time=START,
        times=[datetime(2025, 6, 30), END],
        factors=[
            math.exp(-0.02 * 180 / 365),
            math.exp(-(0.02 * 180 + 0.08 * 185) / 365),
        ],
    ).shifted(0.01)
    context = market(rate=risk)
    original = context.model_parameters
    option = contract(EuropeanOption)
    greeks = ("delta", "vega", "rho")
    expected = AnalyticEuropeanEngine().price_with_greeks(option, context, greeks)
    actual = FiniteDifferenceVanillaEngine().price_with_greeks(option, context, greeks)
    assert actual.price == pytest.approx(expected.price, rel=0, abs=1e-3)
    for greek in greeks:
        with subtests.test(greek=greek):
            assert actual.require(greek) == pytest.approx(
                expected.require(greek), rel=0, abs=1e-3
            )
    assert context.model_parameters == original
    assert context.model_parameters.risk_free_curve == risk


def test_implied_volatility_and_solver_failures():
    for kind in KINDS:
        for direction in ("call", "put"):
            engine, option, context = (
                engine_for(kind),
                contract(kind, direction),
                market(),
            )
            quote = engine.price(option, context)
            assert implied_volatility(
                engine,
                option,
                context,
                quote,
                lower_bound=0.1,
                upper_bound=0.22,
            ) == pytest.approx(0.2, rel=0, abs=1e-7)
            assert_rejection(
                RootNotBracketedError,
                implied_volatility,
                engine,
                option,
                context,
                -1,
                lower_bound=0.1,
                upper_bound=0.22,
            )
            assert_rejection(
                InvalidInputError,
                implied_volatility,
                engine,
                option,
                context,
                math.nan,
                lower_bound=0.0,
                upper_bound=4.0,
            )
            assert_rejection(
                NonConvergenceError,
                implied_volatility,
                engine,
                option,
                context,
                quote,
                lower_bound=0.11,
                upper_bound=0.23,
                max_iterations=1,
                price_tolerance=1e-15,
                parameter_tolerance=1e-15,
            )
            assert engine.price(option, context) == quote
    engine = FiniteDifferenceVanillaEngine(
        scheme="explicit_euler", asset_step_count=80, time_step_count=50
    )
    option, context = contract(EuropeanOption), market()
    assert_rejection(
        InvalidInputError,
        implied_volatility,
        engine,
        option,
        context,
        engine.price(option, context),
        lower_bound=0.0,
        upper_bound=4.0,
    )


def test_quantlib_european_profile(subtests):
    oracle = importlib.import_module("quantlib_reference.oracle")
    oracle.require_version()
    profile = next(
        p
        for p in oracle.load_fixture("numerical_engines.json")["profiles"]
        if p["engine"] == "FiniteDifferenceVanillaEngine"
    )
    engine = FiniteDifferenceVanillaEngine(**profile["settings"])
    scenario = next(
        row
        for row in oracle.load_fixture("scenarios.json")["scenarios"]
        if row["case_id"] == "ql-european-call-100-365d"
    )
    inputs = scenario["inputs"]
    option = EuropeanOption(
        option_type=inputs["option"],
        strike=inputs["strike"],
        effective_time=datetime.fromisoformat(inputs["effective_time"]),
        expiry_time=datetime.fromisoformat(inputs["expiry_time"]),
    )
    context = market(
        inputs["spot"],
        inputs["rate"],
        inputs["dividend"],
        inputs["volatility"],
        datetime.fromisoformat(inputs["valuation"]),
    )
    with ql.SavedSettings():
        reference, metadata = oracle.reference(inputs)
    names = sorted(reference.keys() - {"price"})
    result = engine.price_with_greeks(option, context, names)
    for name, expected in reference.items():
        budget = (
            profile["tolerances"]
            if name in ("price", "delta", "gamma")
            else profile["numerical_tolerances"]
        )
        with subtests.test(case=scenario["case_id"], measure=name):
            assert getattr(result, name) == pytest.approx(
                expected,
                rel=0,
                abs=budget[name] + metadata[f"uncertainty_{name}"],
            )


def test_existing_quantlib_digital_profiles(subtests):

    digital = importlib.import_module("quantlib_reference.digital")
    oracle = importlib.import_module("quantlib_reference.oracle")
    oracle.require_version()
    config = oracle.load_fixture("digital.json")
    profile = next(
        p for p in config["profiles"] if p["engine"] == "FiniteDifferenceDigitalEngine"
    )
    cases = dict(digital.scenarios(config))
    for identifier in ("ql-digital-cash-call-100-365d", "ql-digital-asset-put-100-1d"):
        inputs = cases[identifier]
        kind = (
            CashOrNothingOption if inputs["payoff"] == "cash" else AssetOrNothingOption
        )
        option = kind(
            option_type=inputs["option"],
            strike=inputs["strike"],
            effective_time=datetime.fromisoformat(inputs["effective_time"]),
            expiry_time=datetime.fromisoformat(inputs["expiry_time"]),
            **({"payout": inputs["payout"]} if kind is CashOrNothingOption else {}),
        )
        context = market(
            inputs["spot"],
            inputs["rate"],
            inputs["dividend"],
            inputs["volatility"],
            datetime.fromisoformat(inputs["valuation"]),
        )
        with ql.SavedSettings():
            reference, uncertainty = oracle.reference(inputs, digital.STABILITY)
        boundary = (option.expiry_time - context.valuation_time).days <= 2
        settings = profile["settings"] | (
            profile["boundary_settings"] if boundary else {}
        )
        # Exercise boundary cases and wide-bump acceptance scenarios.
        wrapped = (
            not boundary
            and inputs["spot"] == 100
            and inputs["expiry_time"] == "2026-01-06"
        )
        names = sorted(reference.keys() - {"price"}) if wrapped else ["delta", "gamma"]
        result = FiniteDifferenceDigitalEngine(**settings).price_with_greeks(
            option, context, names
        )
        for name in ["price", *names]:
            with subtests.test(case=identifier, measure=name):
                assert getattr(result, name) == pytest.approx(
                    reference[name],
                    rel=0,
                    abs=profile["numerical_tolerances"][name]
                    + uncertainty[f"uncertainty_{name}"],
                )


def test_american_long_expiry_domain_matches_live_quantlib():

    american = importlib.import_module("quantlib_reference.american")
    inputs = {
        "option": "call",
        "strike": 100,
        "spot": 100,
        "rate": 0.03,
        "dividend": 0.05,
        "volatility": 1.0,
        "effective_time": "2025-01-01",
        "valuation": "2025-01-01",
        "expiry_time": "2035-01-01",
    }
    with ql.SavedSettings():
        reference = american.native(tuple(sorted(inputs.items())), (3200, 3200))[
            "price"
        ]
    option = AmericanOption(
        option_type="call",
        strike=100,
        effective_time=START,
        expiry_time=datetime(2035, 1, 1),
    )
    context = market(rate=0.03, dividend=0.05, sigma=1)
    coarse = FiniteDifferenceVanillaEngine(time_step_count=200).price(option, context)
    engine = FiniteDifferenceVanillaEngine(time_step_count=1600)
    refined = engine.price(option, context)
    assert coarse == pytest.approx(reference, rel=0, abs=0.2)
    assert refined == pytest.approx(reference, rel=0, abs=0.03)
    assert abs(refined - reference) < abs(coarse - reference)
    assert engine.price_with_greeks(option, context, "vega").price == refined


@pytest.mark.parametrize("upper", [None, 140])
def test_bsm_strike_batch_matches_analytic_prices_in_input_order(upper):
    snapshot = market()
    engine = FiniteDifferenceVanillaEngine(
        asset_upper_boundary=upper, asset_step_count=800, time_step_count=200
    )
    strikes = (121, 77, 101, 89, 121)
    if upper is None:
        strikes += (200,)
    for direction in ("call", "put"):
        template = EuropeanOption(
            option_type=direction, strike=130, effective_time=START, expiry_time=END
        )
        prices = engine.price_strikes(template, snapshot, strikes=iter(strikes))
        expected = [
            AnalyticEuropeanEngine().price(template.replace(strike=strike), snapshot)
            for strike in strikes
        ]
        assert prices == pytest.approx(expected, abs=0.0003, rel=0)
        assert prices[0] == prices[4]
        if upper is not None:
            with pytest.raises(InvalidInputError, match="upper bound"):
                engine.price_strikes(template, snapshot, strikes=(*strikes, upper))


def test_american_strike_batch_matches_scalar_prices_in_input_order():
    put = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    context = market(spot=100, rate=0.05, dividend=0.02, sigma=0.25)
    engine = FiniteDifferenceVanillaEngine()
    strikes = (110, 90, 100, 95, 105, 90)
    prices = engine.price_strikes(put, context, strikes=iter(strikes))
    expected = tuple(engine.price(put.replace(strike=k), context) for k in strikes)
    assert prices[1] == prices[5]
    assert prices == pytest.approx(expected, abs=0.001, rel=0)
    assert engine.price_strikes(put, context, strikes=()) == ()
    assert_rejection(
        InvalidInputError, engine.price_strikes, put, context, strikes=(100, 0)
    )


def test_bsm_european_surface_matches_analytic_across_dated_rates():
    curve = RateTermStructure(
        reference_time=START,
        times=[START + timedelta(days=150), END],
        factors=[0.98, 0.945],
    )
    context = market(spot=100, rate=curve, dividend=0.02, sigma=0.25)
    template = EuropeanOption(
        option_type="call", strike=100, effective_time=START, expiry_time=END
    )
    expiries = (
        END,
        START,
        START + timedelta(days=110),
        START + timedelta(days=225),
        END,
    )
    strikes = (110, 90, 100, 95, 90)
    rows = FiniteDifferenceVanillaEngine().price_surface(
        template, context, expiries=expiries, strikes=strikes
    )
    assert rows[0] == rows[4]
    analytic = AnalyticEuropeanEngine()
    for expiry, row in zip(expiries, rows, strict=True):
        assert row[1] == row[4]
        reference = tuple(
            analytic.price(template.replace(strike=k, expiry_time=expiry), context)
            for k in strikes
        )
        assert row == pytest.approx(reference, abs=0.001, rel=0)


def test_american_bsm_surface_matches_independent_strips_and_preserves_order():
    template = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    snapshot = market(spot=100, rate=0.05, dividend=0.02, sigma=0.25)
    short = START + timedelta(days=1)
    expiries = (END, START, START + timedelta(days=145), short, END)
    strikes = (110, 90, 100, 95, 90)
    engine = FiniteDifferenceVanillaEngine()
    rows = engine.price_surface(
        template, snapshot, expiries=iter(expiries), strikes=iter(strikes)
    )
    assert rows[0] == rows[-1]
    assert rows[1] == (10, 0, 0, 0, 0)
    for expiry, row in zip(expiries, rows, strict=True):
        assert row[1] == row[-1]
        expected = engine.price_strikes(
            template.replace(expiry_time=expiry), snapshot, strikes=strikes
        )
        if expiry == short:
            assert row == expected
        assert row == pytest.approx(expected, abs=0.002, rel=0)
