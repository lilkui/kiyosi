"""Heston pricing, numerical boundaries and Python workflow contracts."""

import inspect
import math
from datetime import datetime, timedelta

import pytest
import QuantLib as ql
from kiyosi import (
    InvalidInputError,
    NonConvergenceError,
    UnsupportedOperationError,
    pricing,
)
from kiyosi.instruments import EuropeanOption
from kiyosi.market import (
    HestonParameters,
    PricingContext,
)
from kiyosi.pricing import AnalyticEuropeanEngine, AnalyticHestonEuropeanEngine

START = datetime(2025, 1, 1)
END = datetime(2026, 1, 1)
PARAMETERS = {
    "risk_free_rate": 0.05,
    "dividend_yield": 0.02,
    "initial_variance": 0.04,
    "long_run_variance": 0.04,
    "mean_reversion_speed": 1.5,
    "vol_of_vol": 0.3,
    "correlation": -0.7,
}


def model(**changes):
    return HestonParameters(**(PARAMETERS | changes))


def context(parameters=None, **changes):
    return PricingContext(
        **(
            {
                "model_parameters": parameters or model(),
                "spot_price": 100,
                "valuation_time": START,
            }
            | changes
        )
    )


def option(**changes):
    return EuropeanOption(
        **(
            {
                "option_type": "call",
                "strike": 100,
                "effective_time": START,
                "expiry_time": END,
            }
            | changes
        )
    )


def test_analytic_strike_batch_preserves_independent_prices_and_errors():
    engine = AnalyticHestonEuropeanEngine()
    strikes = (125, 40, 100, 200, 100)
    for at in (START, END):
        snapshot = context(valuation_time=at)
        for direction in ("call", "put"):
            template = option(option_type=direction)
            expected = tuple(
                engine.price(template.replace(strike=strike), snapshot)
                for strike in strikes
            )
            assert (
                engine.price_strikes(template, snapshot, strikes=iter(strikes))
                == expected
            )
            assert engine.price_strikes(template, snapshot, strikes=[]) == ()
            with pytest.raises(InvalidInputError, match="strike"):
                engine.price_strikes(template, snapshot, strikes=(100, 0))
            with pytest.raises(TypeError):
                engine.price_strikes(template, snapshot, strikes=(100, True))
    with pytest.raises(NonConvergenceError):
        AnalyticHestonEuropeanEngine(max_evaluations=1).price_strikes(
            option(), context(), strikes=strikes
        )


def test_analytic_heston_strike_batch_stops_at_input_limit():
    engine = AnalyticHestonEuropeanEngine()

    def strikes():
        for _ in range(1_048_577):
            yield 90.0
        pytest.fail("read beyond the first strike exceeding the batch limit")

    with pytest.raises(InvalidInputError, match="strike batch exceeds"):
        engine.price_strikes(option(), context(valuation_time=END), strikes=strikes())


def reference(parameters, instrument, tolerance, *, exp_sinh=False):
    """Price a Heston option with QuantLib 1.44 Gatheral integration.

    Parameters
    ----------
    parameters : HestonParameters
        Model with flat risk-free and dividend rates.
    instrument : EuropeanOption
        Contract to price at START with spot 100.
    tolerance : float
        Integration tolerance.
    exp_sinh : bool, optional
        Use exp-sinh integration; otherwise use adaptive Lobatto integration.

    Returns
    -------
    float
        Independent reference price.
    """
    assert ql.__version__ == "1.44"
    qstart = ql.Date(START.day, START.month, START.year)
    end = instrument.expiry_time
    with ql.SavedSettings():
        ql.Settings.instance().evaluationDate = qstart
        risk = ql.YieldTermStructureHandle(
            ql.FlatForward(qstart, parameters.flat_risk_free_rate, ql.Actual365Fixed())
        )
        dividend = ql.YieldTermStructureHandle(
            ql.FlatForward(qstart, parameters.flat_dividend_yield, ql.Actual365Fixed())
        )
        process = ql.HestonProcess(
            risk,
            dividend,
            ql.QuoteHandle(ql.SimpleQuote(100)),
            parameters.initial_variance,
            parameters.mean_reversion_speed,
            parameters.long_run_variance,
            parameters.vol_of_vol,
            parameters.correlation,
        )
        contract = ql.VanillaOption(
            ql.PlainVanillaPayoff(
                ql.Option.Call if instrument.option_type == "call" else ql.Option.Put,
                instrument.strike,
            ),
            ql.EuropeanExercise(ql.Date(end.day, end.month, end.year)),
        )
        qmodel = ql.HestonModel(process)
        if exp_sinh or abs(parameters.correlation) == 1:
            engine = ql.AnalyticHestonEngine(
                qmodel,
                ql.AnalyticHestonEngine.Gatheral,
                ql.FourierIntegration.expSinh(tolerance),
            )
        else:
            engine = ql.AnalyticHestonEngine(qmodel, tolerance, 100_000)
        contract.setPricingEngine(engine)
        return contract.NPV()


def test_prices_match_converged_quantlib_references(subtests):
    engine = AnalyticHestonEuropeanEngine()
    refined = AnalyticHestonEuropeanEngine(
        absolute_tolerance=1e-11, relative_tolerance=1e-11, max_evaluations=40_000
    )
    for parameters in (
        model(),
        model(mean_reversion_speed=0.2, vol_of_vol=1.0, correlation=-0.9),
        model(correlation=0.8, vol_of_vol=0.8),
    ):
        for days in (7, 365, 3650):
            for strike in (80, 100, 120):
                for kind in ("call", "put"):
                    contract = option(
                        option_type=kind,
                        strike=strike,
                        expiry_time=START + timedelta(days=days),
                    )
                    with subtests.test(
                        days=days,
                        strike=strike,
                        kind=kind,
                        correlation=parameters.correlation,
                    ):
                        coarse = reference(parameters, contract, 1e-10)
                        expected = reference(parameters, contract, 1e-12)
                        assert coarse == pytest.approx(
                            expected, rel=0, abs=2e-10 + 2e-12 * abs(expected)
                        )
                        actual = engine.price(contract, context(parameters))
                        fine = refined.price(contract, context(parameters))
                        assert actual == pytest.approx(
                            expected, rel=0, abs=1e-8 + 1e-8 * abs(expected)
                        )
                        assert fine == pytest.approx(
                            expected, rel=0, abs=2e-10 + 2e-11 * abs(expected)
                        )


def test_model_validation_replacement_and_owned_context(subtests):
    original = model()
    for name in PARAMETERS:
        for value in (None, True, "0.04"):
            with subtests.test(name=name, value=value), pytest.raises(TypeError):
                model(**{name: value})
    for name in (
        "initial_variance",
        "long_run_variance",
        "mean_reversion_speed",
        "vol_of_vol",
    ):
        for value in (-1e-16, math.inf, math.nan):
            with (
                subtests.test(name=name, value=value),
                pytest.raises(InvalidInputError),
            ):
                original.replace(**{name: value})
    for rho in (-1 - 1e-15, 1 + 1e-15, math.inf, math.nan):
        with (
            subtests.test(rho=rho),
            pytest.raises(InvalidInputError),
        ):
            original.replace(correlation=rho)
    changed = original.replace(initial_variance=0.09, correlation=1)
    assert changed.initial_variance == 0.09
    assert changed.correlation == 1
    assert changed.long_run_variance == 0.04
    assert original == model()
    defaults = {
        name: p.default
        for name, p in inspect.signature(original.replace).parameters.items()
    }
    assert original.replace(**defaults) == original
    for name in PARAMETERS:
        with subtests.test(name=name), pytest.raises(TypeError):
            original.replace(**{name: None})
    snapshot = context(original)
    assert snapshot.model_parameters == original
    assert snapshot.model_parameters is not original
    assert snapshot.replace(model_parameters=changed).model_parameters == changed
    with pytest.raises(AttributeError):
        original.initial_variance = 0.09


def test_numerical_controls_native_conversions_and_failure_state(subtests):
    engine = AnalyticHestonEuropeanEngine()
    assert (
        (
            engine.absolute_tolerance,
            engine.relative_tolerance,
            engine.max_evaluations,
        )
    ) == ((1e-8, 1e-8, 1_000_000))
    for name in ("absolute_tolerance", "relative_tolerance"):
        assert (
            inspect.signature(AnalyticHestonEuropeanEngine).parameters[name].kind
            is inspect.Parameter.KEYWORD_ONLY
        )
        for value in (-1, math.inf, math.nan):
            with (
                subtests.test(name=name, value=value),
                pytest.raises(InvalidInputError),
            ):
                AnalyticHestonEuropeanEngine(**{name: value})
        with pytest.raises(TypeError):
            AnalyticHestonEuropeanEngine(**{name: True})
    for controls in (
        {"absolute_tolerance": 0, "relative_tolerance": 0},
        {"max_evaluations": 0},
    ):
        with subtests.test(controls=controls), pytest.raises(InvalidInputError):
            AnalyticHestonEuropeanEngine(**controls)
    for value, error in (
        (True, TypeError),
        (1.5, TypeError),
        (-1, OverflowError),
        (1 << 100, OverflowError),
    ):
        with subtests.test(value=value), pytest.raises(error):
            AnalyticHestonEuropeanEngine(max_evaluations=value)
    snapshot = context()
    saved = snapshot.model_parameters
    limited = AnalyticHestonEuropeanEngine(max_evaluations=1)
    for _ in range(2):
        with pytest.raises(NonConvergenceError):
            limited.price(option(), snapshot)
    assert limited.max_evaluations == 1
    assert snapshot.model_parameters == saved
    assert engine.price(option(), snapshot) == pytest.approx(
        9.01127840754174, rel=0, abs=1e-7
    )
    absolute_only = AnalyticHestonEuropeanEngine(relative_tolerance=0)
    assert absolute_only.price(option(), snapshot) == pytest.approx(
        9.01127840754174, rel=0, abs=1e-8
    )


def test_time_expiry_and_unsupported_operations(subtests):
    engine = AnalyticHestonEuropeanEngine(max_evaluations=1)
    terminal = context(spot_price=110, valuation_time=END)
    assert engine.price(option(), terminal) == 10
    assert engine.price(option(option_type="put"), terminal) == 0
    for instant in (
        END + timedelta(days=1),
        datetime(2026, 1, 1, 0, 0, 0, 1),
    ):
        with subtests.test(instant=instant), pytest.raises(InvalidInputError):
            engine.price(option(), context(valuation_time=instant))
    for snapshot in (context(), terminal):
        result = AnalyticHestonEuropeanEngine().price_with_greeks(
            option(), snapshot, "delta"
        )
        assert result.price == AnalyticHestonEuropeanEngine().price(option(), snapshot)
        assert result.delta is None
        assert result.status("delta") == "unsupported"
        result = AnalyticHestonEuropeanEngine().price_with_greeks(
            option(), snapshot, []
        )
        assert result.price == AnalyticHestonEuropeanEngine().price(option(), snapshot)
        with pytest.raises(UnsupportedOperationError):
            pricing.implied_volatility(
                engine, option(), snapshot, 9, lower_bound=0.0, upper_bound=4.0
            )
        with pytest.raises(UnsupportedOperationError):
            AnalyticEuropeanEngine().price(option(), snapshot)
    with pytest.raises(TypeError):
        context(valuation_time=datetime(2025, 1, 1).date())
