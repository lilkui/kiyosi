from datetime import datetime

import pytest

"""Heston fixed-grid pricing and Python boundary contracts."""

import inspect
import json
import math
from datetime import timedelta
from pathlib import Path

from kiyosi import ComputationFailureError, InvalidInputError, UnsupportedOperationError
from kiyosi.instruments import AmericanOption, CashOrNothingOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    RateTermStructure,
)
from kiyosi.pricing import (
    AnalyticHestonEuropeanEngine,
    FiniteDifferenceHestonVanillaEngine,
    implied_volatility,
)
from test_heston import END, START, context, model, option


def test_american_heston_surface_preserves_iterable_axes():
    engine = FiniteDifferenceHestonVanillaEngine()
    market = context(model())
    put = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    expiries = (END, START, START + timedelta(days=90), END)
    strikes = (110, 90, 110)
    rows = engine.price_surface(
        put, market, expiries=iter(expiries), strikes=iter(strikes)
    )
    assert rows[0] == rows[-1]
    assert rows[1] == (10.0, 0.0, 10.0)
    for expiry, row in zip(expiries[:-1], rows[:-1], strict=True):
        expected = engine.price_strikes(
            put.replace(expiry_time=expiry), market, strikes=strikes
        )
        assert row == pytest.approx(expected, rel=0, abs=0.003)


def test_european_surface_matches_analytic_prices_and_preserves_both_input_orders():
    engine = FiniteDifferenceHestonVanillaEngine()
    analytic = AnalyticHestonEuropeanEngine()
    market = context(model())
    template = option()
    expiries = (END, START, START + timedelta(days=90), END)
    strikes = (110, 90, 100, 90)
    rows = engine.price_surface(
        template, market, expiries=iter(expiries), strikes=iter(strikes)
    )
    assert rows[0] == rows[3]
    assert rows[1] == (0.0, 10.0, 0.0, 10.0)
    for expiry, row in zip(expiries, rows, strict=True):
        expected = analytic.price_strikes(
            template.replace(expiry_time=expiry), market, strikes=strikes
        )
        assert row == pytest.approx(expected, rel=0, abs=0.002)
        assert row[1] == row[3]
    assert engine.price_surface(template, market, expiries=(END,), strikes=()) == ((),)
    with pytest.raises(InvalidInputError):
        engine.price_surface(
            template, market, expiries=(START - timedelta(days=1),), strikes=strikes
        )
    unsupported = CashOrNothingOption(
        option_type="put", strike=100, payout=1, effective_time=START, expiry_time=END
    )
    with pytest.raises(UnsupportedOperationError):
        engine.price_surface(unsupported, market, expiries=(END,), strikes=strikes)


def test_heston_strike_batches_match_independent_prices_in_input_order():
    engine = FiniteDifferenceHestonVanillaEngine()
    market = context(model())
    strikes = (110, 90, 100, 90)
    call = option(option_type="call")
    put = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    for contract in (call, put):
        prices = engine.price_strikes(contract, market, strikes=iter(strikes))
        if isinstance(contract, AmericanOption):
            expected = tuple(
                engine.price(contract.replace(strike=strike), market)
                for strike in strikes
            )
            tolerance = 2e-4
        else:
            analytic = AnalyticHestonEuropeanEngine()
            expected = tuple(
                analytic.price(contract.replace(strike=strike), market)
                for strike in strikes
            )
            tolerance = 2e-3
        assert prices == pytest.approx(expected, abs=tolerance, rel=0)
    assert engine.price_strikes(call, market, strikes=[]) == ()
    with pytest.raises(InvalidInputError):
        engine.price_strikes(call, market, strikes=(90, 0))
    with pytest.raises(TypeError):
        engine.price_strikes(call, market, strikes=(90, True))


def test_american_reference_and_exercise_bounds():
    references = (
        Path(__file__).resolve().parents[2]
        / "benchmarks/quantlib/references/heston.json"
    )
    cases = json.loads(references.read_text(encoding="utf-8"))["cases"]
    fixture = next(case for case in cases if case["id"] == "heston-fd-american-put")
    evidence = fixture["provenance"]["evidence"]
    coarse, fine = evidence["extrapolated_prices"]
    reference_price = fixture["value"]
    budget = 0.001 + 1e-4 * abs(reference_price)
    assert fixture["uncertainty"] == pytest.approx(
        max(abs(fine - coarse), abs(fine - evidence["independent_extrapolate"])),
        rel=0,
        abs=1e-15,
    )
    assert fixture["uncertainty"] < budget / 10
    engine = FiniteDifferenceHestonVanillaEngine()
    contract = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    actual = engine.price(contract, context())
    assert actual == pytest.approx(reference_price, rel=0, abs=budget)
    temporal = [
        FiniteDifferenceHestonVanillaEngine(time_step_count=n).price(
            contract, context()
        )
        for n in (100, 200)
    ] + [actual]
    assert abs(temporal[2] - temporal[1]) < abs(temporal[1] - temporal[0])
    assert actual >= engine.price(option(option_type="put"), context())
    call = AmericanOption(
        option_type="call", strike=100, effective_time=START, expiry_time=END
    )
    snapshot = context(model(dividend_yield=0))
    expected = AnalyticHestonEuropeanEngine().price(option(), snapshot)
    assert engine.price(call, snapshot) == pytest.approx(
        expected, rel=0, abs=0.001 + 1e-4 * expected
    )
    immediate = context(model(risk_free_rate=0.03, dividend_yield=0.1), spot_price=200)
    assert engine.price(call, immediate) == pytest.approx(100, rel=0, abs=1e-10)


def test_defaults_signatures_and_lossless_conversion(subtests):
    engine = FiniteDifferenceHestonVanillaEngine()
    assert (
        (
            engine.asset_step_count,
            engine.variance_step_count,
            engine.time_step_count,
        )
    ) == ((400, 100, 400))
    assert engine.asset_upper_boundary is None
    assert engine.variance_upper_boundary is None
    signature = inspect.signature(FiniteDifferenceHestonVanillaEngine)
    assert tuple(signature.parameters) == (
        (
            "asset_step_count",
            "variance_step_count",
            "time_step_count",
            "asset_upper_boundary",
            "variance_upper_boundary",
        )
    )
    assert all(
        p.kind is inspect.Parameter.KEYWORD_ONLY for p in signature.parameters.values()
    )
    for name in ("asset_step_count", "variance_step_count", "time_step_count"):
        for value, error in (
            (True, TypeError),
            (1.5, TypeError),
            ("10", TypeError),
            (1 << 100, OverflowError),
        ):
            with subtests.test(name=name, value=value), pytest.raises(error):
                FiniteDifferenceHestonVanillaEngine(**{name: value})
    for name in ("asset_upper_boundary", "variance_upper_boundary"):
        with subtests.test(name=name), pytest.raises(TypeError):
            FiniteDifferenceHestonVanillaEngine(**{name: True})
        for value in (0, -1, math.nan, math.inf):
            with (
                subtests.test(name=name, value=value),
                pytest.raises(InvalidInputError),
            ):
                FiniteDifferenceHestonVanillaEngine(**{name: value})
    for kwargs in (
        {"asset_step_count": 2},
        {"variance_step_count": 2},
        {"time_step_count": 0},
    ):
        with subtests.test(kwargs=kwargs), pytest.raises(InvalidInputError):
            FiniteDifferenceHestonVanillaEngine(**kwargs)
    with pytest.raises(AttributeError):
        engine.time_step_count = 1


@pytest.mark.parametrize(
    "changes,expected",
    (
        ({}, 9.01127840754174),
        ({"vol_of_vol": 0.9}, 7.783760588260141),
        (
            {"mean_reversion_speed": 0.2, "vol_of_vol": 1.0, "correlation": -0.9},
            6.256279042682394,
        ),
    ),
)
@pytest.mark.parametrize("side", ("call", "put"))
def test_european_prices_match_shared_independent_anchors(changes, expected, side):
    engine = FiniteDifferenceHestonVanillaEngine()
    parameters = model(**changes)
    snapshot = context(parameters)
    contract = option(option_type=side)
    ref = (
        expected
        if side == "call"
        else expected - 100 * (math.exp(-0.02) - math.exp(-0.05))
    )
    assert engine.price(contract, snapshot) == pytest.approx(
        ref, rel=0, abs=0.001 + 1e-4 * abs(ref)
    )


def test_expiry_applicability_errors_and_state(subtests):
    engine = FiniteDifferenceHestonVanillaEngine()
    snapshot = context()
    saved_model = snapshot.model_parameters
    end = snapshot.replace(valuation_time=END, spot_price=110)
    assert engine.price(option(), end) == 10
    for when in (END + timedelta(microseconds=1), END + timedelta(days=1)):
        with subtests.test(when=when), pytest.raises(InvalidInputError):
            engine.price(option(), snapshot.replace(valuation_time=when))
    bsm = end.replace(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
        )
    )
    with pytest.raises(UnsupportedOperationError):
        engine.price(option(), bsm)
    result = engine.price_with_greeks(option(), snapshot, "delta")
    assert result.price == engine.price(option(), snapshot)
    assert result.delta is None
    assert result.status("delta") == "unsupported"
    with pytest.raises(UnsupportedOperationError):
        implied_volatility(
            engine, option(), snapshot, 9, lower_bound=0.0, upper_bound=4.0
        )
    for controls in (
        {"asset_upper_boundary": 100},
        {"variance_upper_boundary": 0.04},
    ):
        with subtests.test(controls=controls), pytest.raises(InvalidInputError):
            FiniteDifferenceHestonVanillaEngine(**controls).price(option(), snapshot)
    extreme = context(
        model(
            risk_free_rate=0,
            dividend_yield=0,
            initial_variance=2000,
            long_run_variance=2000,
            mean_reversion_speed=0,
            vol_of_vol=0,
        ),
        spot_price=1e200,
    )
    put = option(option_type="put", strike=1e-200)
    assert AnalyticHestonEuropeanEngine().price(put, extreme) > 0.9e-200
    for _ in range(2):
        with pytest.raises(ComputationFailureError):
            engine.price(put, extreme)
    assert snapshot.model_parameters == saved_model
    assert snapshot.spot_price == 100
    assert engine.time_step_count == 400
    short = RateTermStructure(
        reference_time=START, times=[datetime(2025, 7, 1)], factors=[0.98]
    )
    with pytest.raises(InvalidInputError):
        engine.price(
            option(), end.replace(model_parameters=model(risk_free_rate=short))
        )


def test_maturity_moneyness_and_nonflat_rate_prices(subtests):
    engine = FiniteDifferenceHestonVanillaEngine()
    for expiry, strike in (
        (START + timedelta(days=7), 100),
        (datetime(2030, 1, 1), 120),
        (END, 50),
        (END, 150),
    ):
        contract = option(expiry_time=expiry, strike=strike)
        ref = AnalyticHestonEuropeanEngine().price(contract, context())
        with subtests.test(expiry=expiry, strike=strike):
            assert engine.price(contract, context()) == pytest.approx(
                ref, rel=0, abs=1e-5 * strike + 1e-4 * ref
            )
    risk = RateTermStructure(
        reference_time=START,
        times=[datetime(2025, 7, 1), END],
        factors=[1.01, 0.98],
    )
    dividend = RateTermStructure(
        reference_time=START,
        times=[datetime(2025, 4, 1), END],
        factors=[0.99, 0.97],
    )
    snapshot = context(model(risk_free_rate=risk, dividend_yield=dividend))
    ref = AnalyticHestonEuropeanEngine().price(option(), snapshot)
    assert engine.price(option(), snapshot) == pytest.approx(
        ref, rel=0, abs=0.001 + 1e-4 * ref
    )


def test_spatial_time_and_domain_refinement_are_checked_separately(subtests):
    snapshot = context()
    ref = 9.01127840754174
    base = {
        "asset_step_count": 400,
        "variance_step_count": 100,
        "time_step_count": 100,
    }

    def price(**changes):
        return FiniteDifferenceHestonVanillaEngine(**(base | changes)).price(
            option(), snapshot
        )

    baseline = price()
    spatial = [price(asset_step_count=n) for n in (100, 200)] + [baseline]
    assert abs(spatial[2] - ref) < abs(spatial[1] - ref)
    assert abs(spatial[1] - ref) < abs(spatial[0] - ref)
    variance = [price(variance_step_count=n) for n in (25, 50)] + [baseline]
    assert abs(variance[2] - variance[1]) < abs(variance[1] - variance[0])
    temporal = [price(time_step_count=n) for n in (25, 50)] + [baseline]
    assert abs(temporal[2] - temporal[1]) < 0.4 * abs(temporal[1] - temporal[0])
    for controls in (
        {"asset_upper_boundary": 800},
        {"variance_upper_boundary": 0.6},
    ):
        with subtests.test(controls=controls):
            enlarged = price(**controls)
            assert enlarged == pytest.approx(spatial[-1], rel=0, abs=0.0005)
            assert enlarged == pytest.approx(ref, rel=0, abs=0.001 + 1e-4 * ref)
