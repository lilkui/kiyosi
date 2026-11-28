from datetime import datetime

import pytest

"""Heston fixed-grid pricing and Python boundary contracts."""

import inspect
import json
import math
from concurrent.futures import ThreadPoolExecutor
from datetime import timedelta
from pathlib import Path

from kiyosi import ComputationFailureError, InvalidInputError, UnsupportedOperationError
from kiyosi.instruments import AmericanOption, CashOrNothingOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    RateTermStructure,
    TradingCalendar,
)
from kiyosi.pricing import (
    AnalyticHestonEuropeanEngine,
    FiniteDifferenceHestonVanillaEngine,
    implied_volatility,
)
from test_heston import END, START, context, model, option, reference


def test_oversized_heston_batch_returns_workspace_error():
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=2**31 - 1,
        variance_step_count=2**31 - 1,
        time_step_count=1,
        asset_upper_boundary=300,
    )
    contract = option()
    market = context(model())
    strikes = [90, 110]
    with pytest.raises(InvalidInputError, match="workspace exceeds 1 GiB"):
        engine.price_strikes(contract, market, strikes=strikes)
    with pytest.raises(InvalidInputError, match="workspace exceeds 1 GiB"):
        engine.price_surface(
            contract,
            market,
            expiries=[START + timedelta(days=30), END],
            strikes=strikes,
        )


def test_american_heston_surface_caps_combined_expiry_rollbacks():
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=96,
        variance_step_count=64,
        time_step_count=1600,
        asset_upper_boundary=400,
    )
    put = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    expiries = [END - timedelta(days=i) for i in range(120)]
    with pytest.raises(InvalidInputError, match="one billion grid updates"):
        engine.price_surface(put, context(model()), expiries=expiries, strikes=[100])


def test_absorbing_heston_american_batches_bound_distinct_exercise_searches():
    times = [START + timedelta(minutes=i) for i in range(1, 20_001)]
    factors = [1.0] * len(times)
    factors[18_998] = 1.05
    curve = RateTermStructure(reference_time=START, times=times, factors=factors)
    market = context(
        model(
            risk_free_rate=curve,
            dividend_yield=0,
            initial_variance=0,
            long_run_variance=0,
        )
    )
    put = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=times[-1]
    )
    engine = FiniteDifferenceHestonVanillaEngine()
    prices = engine.price_strikes(put, market, strikes=(105,) * 50_001)
    # The interior exercise date discounts strike at the curve's peak factor.
    assert prices == pytest.approx((1.05 * 105 - 100,) * 50_001, rel=0, abs=1e-12)
    strikes = [95 + i / 5_000 for i in range(50_001)]
    with pytest.raises(InvalidInputError, match="one billion grid updates"):
        engine.price_strikes(put, market, strikes=strikes)
    with pytest.raises(InvalidInputError, match="one billion grid updates"):
        engine.price_surface(
            put, market, expiries=(times[-1], times[18_999]), strikes=strikes[:26_000]
        )


@pytest.mark.parametrize("asset_upper_boundary", [None, 400])
@pytest.mark.parametrize("dated", [False, True])
def test_american_surface_matches_scalar_expiries_and_preserves_order(
    asset_upper_boundary, dated
):
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_upper_boundary=asset_upper_boundary
    )
    parameters = model()
    if dated:
        curve = RateTermStructure(
            reference_time=START,
            times=[START + timedelta(days=60), END],
            factors=[0.99, 0.95],
        )
        parameters = model(risk_free_rate=curve)
    market = context(parameters)
    put = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    expiries = (END, START, START + timedelta(days=30), START + timedelta(days=90), END)
    strikes = (110, 90, 100, 90)
    rows = engine.price_surface(
        put, market, expiries=iter(expiries), strikes=iter(strikes)
    )
    assert rows[0] == rows[4]
    assert rows[1] == (10.0, 0.0, 0.0, 0.0)
    for expiry, row in zip(expiries, rows, strict=True):
        expected = engine.price_strikes(
            put.replace(expiry_time=expiry), market, strikes=strikes
        )
        if dated:
            assert row == expected
        else:
            assert row == pytest.approx(expected, rel=0, abs=0.003)
        assert row[1] == row[3]


def test_fixed_american_surface_uses_an_independent_mesh_for_short_tenors():
    engine = FiniteDifferenceHestonVanillaEngine(asset_upper_boundary=400)
    market = context(model())
    put = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    short = START + timedelta(days=1)
    strikes = (90, 95, 100, 105, 110)
    rows = engine.price_surface(
        put, market, expiries=(short, START + timedelta(days=60), END), strikes=strikes
    )
    expected = engine.price_strikes(
        put.replace(expiry_time=short), market, strikes=strikes
    )
    assert rows[0] == expected


def test_automatic_american_surface_uses_an_independent_mesh_for_short_tenors():
    engine = FiniteDifferenceHestonVanillaEngine()
    market = context(model(dividend_yield=0))
    call = AmericanOption(
        option_type="call", strike=100, effective_time=START, expiry_time=END
    )
    short = START + timedelta(seconds=1)
    mid = START + timedelta(days=90)
    expected = AnalyticHestonEuropeanEngine().price(option(expiry_time=short), market)
    for expiries in ((short, END), (short, mid, END)):
        rows = engine.price_surface(call, market, expiries=expiries, strikes=(100,))
        assert rows[0] == pytest.approx((expected,), rel=0, abs=1e-6)


def test_european_heston_surface_resolves_startup_grid_cutoff():
    short = START + timedelta(microseconds=23)
    next_expiry = START + timedelta(microseconds=24)
    template = option()
    market = context(model())
    analytic = AnalyticHestonEuropeanEngine()
    rows = FiniteDifferenceHestonVanillaEngine().price_surface(
        template, market, expiries=(short, next_expiry, END, short), strikes=(100,)
    )
    assert rows[0] == rows[3]
    assert rows[0][0] < rows[1][0]
    for expiry, row in zip((short, next_expiry), rows[:2], strict=True):
        expected = analytic.price(option(expiry_time=expiry), market)
        assert row == pytest.approx((expected,), abs=1e-8, rel=0)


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


def test_automatic_heston_strike_batch_ignores_template_strike():
    engine = FiniteDifferenceHestonVanillaEngine()
    market = context(model(risk_free_rate=-1))
    template = option(option_type="put")
    strikes = (110, 90, 110)
    actual = engine.price_strikes(
        template.replace(strike=1e308), market, strikes=strikes
    )
    assert actual == engine.price_strikes(template, market, strikes=strikes)
    assert actual == pytest.approx(
        [engine.price(template.replace(strike=strike), market) for strike in strikes],
        rel=0,
        abs=1e-5,
    )


def test_explicit_heston_strike_batch_matches_scalar_prices():
    engine = FiniteDifferenceHestonVanillaEngine(asset_upper_boundary=400)
    market = context(model())
    template = option(option_type="call")
    strikes = (110, 90, 100, 90)
    actual = engine.price_strikes(template, market, strikes=strikes)
    expected = tuple(
        engine.price(template.replace(strike=strike), market) for strike in strikes
    )
    assert actual == pytest.approx(expected, rel=0, abs=0.002)
    assert actual[1] == actual[3]
    with pytest.raises(InvalidInputError):
        engine.price_strikes(template, market, strikes=(90, 400))


@pytest.mark.parametrize(
    ("days", "spot", "tolerance"), [(1, 100.0, 1.5e-5), (365, 96.0, 3.5e-4)]
)
def test_heston_grid_resolves_low_integrated_variance(days, spot, tolerance):
    contract = option(expiry_time=START + timedelta(days=days))
    market = context(
        model(
            risk_free_rate=0.04,
            dividend_yield=0.01,
            initial_variance=0.005**2,
            long_run_variance=0.005**2,
            vol_of_vol=0,
        ),
        spot_price=spot,
    )
    expected = AnalyticHestonEuropeanEngine().price(contract, market)
    engine = FiniteDifferenceHestonVanillaEngine()
    saved = engine.solve(contract, market, spot_range=(spot - 0.01, spot + 0.01))
    assert engine.price(contract, market) == pytest.approx(
        expected, abs=tolerance, rel=0
    )
    assert saved.price(spot) == pytest.approx(expected, abs=tolerance, rel=0)


def test_absorbing_heston_preserves_quoted_forward_payoffs():
    risk, dividend = (
        RateTermStructure(reference_time=START, times=[END], factors=[factor])
        for factor in (0.75, 0.625)
    )
    spot = 1.2e17
    market = context(
        model(
            risk_free_rate=risk,
            dividend_yield=dividend,
            initial_variance=0,
            long_run_variance=0,
        ),
        spot_price=spot,
    )
    engine = FiniteDifferenceHestonVanillaEngine()
    spots = (spot - 16, spot, spot + 16)
    for direction, expected in (("call", (0, 0, 10)), ("put", (10, 0, 0))):
        contract = option(option_type=direction, strike=1e17)
        saved = engine.solve(contract, market, spot_range=(spots[0], spots[-1]))
        direct = tuple(
            engine.price(contract, market.replace(spot_price=query)) for query in spots
        )
        assert direct == pytest.approx(expected, abs=1e-12, rel=0)
        assert saved.price_many(spots) == pytest.approx(expected, abs=1e-12, rel=0)


def test_rejects_oversized_heston_workspace_before_pricing():
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=4000, variance_step_count=4000, time_step_count=1
    )
    market = context()
    with pytest.raises(InvalidInputError):
        engine.price(option(), market)
    with pytest.raises(InvalidInputError):
        engine.solve(option(), market, spot_range=(90, 110))
    assert engine.price(option(), market.replace(valuation_time=END)) == 0


def test_single_row_heston_workspace_includes_asset_axis_buffers():
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=7_000_000, time_step_count=1
    )
    market = context(model(vol_of_vol=0, initial_variance=1e6))
    with pytest.raises(InvalidInputError, match="workspace"):
        engine.price(option(), market)


def test_heston_workspace_includes_off_grid_curve_knots():
    curve = RateTermStructure(
        reference_time=START,
        times=[START + timedelta(days=1), END],
        factors=[0.999, 0.95],
    )
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=3,
        variance_step_count=2_003_246,
        time_step_count=44,
        variance_upper_boundary=0.01,
    )
    with pytest.raises(InvalidInputError, match="workspace"):
        engine.price(option(), context(model(risk_free_rate=curve)))


def test_heston_grid_rejects_oversized_rollback_before_pricing():
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=1000, variance_step_count=200, time_step_count=100_000
    )
    with pytest.raises(InvalidInputError, match="rollback"):
        engine.price(option(), context())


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


def test_absorbing_zero_and_node_curves_keep_interior_exercise():
    parameters = model(
        risk_free_rate=0.05,
        dividend_yield=0.2,
        initial_variance=0,
        long_run_variance=0,
        mean_reversion_speed=0,
    )
    snapshot = context(parameters, spot_price=30)
    contract = AmericanOption(
        option_type="put",
        strike=100,
        effective_time=START,
        expiry_time=datetime(2028, 1, 1),
    )
    optimum = math.log(5 / 6) / -0.15
    expected = 100 * math.exp(-0.05 * optimum) - 30 * math.exp(-0.2 * optimum)
    engine = FiniteDifferenceHestonVanillaEngine(time_step_count=1)
    assert engine.price(contract, snapshot) == pytest.approx(expected, rel=0, abs=1e-12)
    assert expected > 70
    for side, rate, dividend in (("call", 1e-18, 0), ("put", 0, 1e-18)):
        parameters = model(
            risk_free_rate=rate,
            dividend_yield=dividend,
            initial_variance=0,
            long_run_variance=0,
        )
        assert engine.price(
            option(option_type=side, strike=1e18),
            context(parameters, spot_price=1e18),
        ) == pytest.approx(1, rel=0, abs=1e-12)
    middle = datetime(2025, 7, 1)
    curve = RateTermStructure(
        reference_time=START, times=[middle, END], factors=[math.exp(0.1), 1]
    )
    parameters = model(
        risk_free_rate=curve,
        dividend_yield=0,
        initial_variance=0,
        long_run_variance=0,
    )
    contract = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    assert engine.price(
        contract, context(parameters, spot_price=0.01)
    ) == pytest.approx(100 * math.exp(0.1) - 0.01, rel=0, abs=1e-12)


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


def test_coarse_wide_asset_grid_keeps_heston_price_within_payoff_bounds():
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=3,
        variance_step_count=3,
        time_step_count=1,
        asset_upper_boundary=1e308,
    )
    assert 0 < engine.price(option(), context()) <= 100 * math.exp(-0.02)


@pytest.mark.parametrize(
    ("assets", "variances", "steps"), [(400, 100, 80), (640, 100, 150)]
)
def test_shared_engine_concurrency_and_price_scaling(
    assets, variances, steps, subtests
):
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=assets, variance_step_count=variances, time_step_count=steps
    )
    expected = engine.price(option(), context())
    with ThreadPoolExecutor(max_workers=4) as pool:
        actual = list(pool.map(lambda _: engine.price(option(), context()), range(4)))
    assert actual == [expected] * 4
    for scale in (1e-100, 1e100):
        with subtests.test(scale=scale):
            value = engine.price(
                option(strike=100 * scale), context(spot_price=100 * scale)
            )
            assert value / scale == pytest.approx(expected, rel=0, abs=1e-11)


def test_deterministic_variance_and_nonabsorbing_zero(subtests):
    engine = FiniteDifferenceHestonVanillaEngine()
    assert engine.price(option(), context(model(vol_of_vol=1e-8))) == pytest.approx(
        9.227005508154036, rel=0, abs=0.002
    )
    for changes in (
        {"vol_of_vol": 0, "initial_variance": 0.01, "long_run_variance": 0.09},
        {"initial_variance": 0},
    ):
        snapshot = context(model(**changes))
        ref = AnalyticHestonEuropeanEngine().price(option(), snapshot)
        with subtests.test(changes=changes):
            assert engine.price(option(), snapshot) == pytest.approx(
                ref, rel=0, abs=0.001 + 1e-4 * ref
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


def test_refined_tail_price_uses_relative_acceptance():
    contract = option(
        option_type="put", strike=70, expiry_time=START + timedelta(days=30)
    )
    expected = 3.105513031411244e-6
    estimates = [
        reference(model(), contract, tolerance) for tolerance in (1e-10, 1e-12)
    ]
    assert abs(estimates[1] - estimates[0]) < expected * 0.001
    assert estimates[1] == pytest.approx(expected, rel=0, abs=expected * 0.001)
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=1200, variance_step_count=200, time_step_count=100
    )
    actual = engine.price(contract, context())
    assert abs(actual / expected - 1) < 0.01


def test_american_heston_dense_curves_preserve_price_and_bound_boundary_work():
    contract = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=40, variance_step_count=3, time_step_count=1
    )

    def market(count, perturbation, dividend=0.02):
        curve = RateTermStructure(
            reference_time=START,
            times=[START + (END - START) * (j / count) for j in range(1, count + 1)],
            factors=[
                math.exp(-0.05 * j / count - perturbation * (j % 2))
                for j in range(1, count + 1)
            ],
        )
        return context(model(risk_free_rate=curve, dividend_yield=dividend))

    flat = engine.price(contract, market(2000, 0.0))
    assert flat > 0
    assert engine.price(contract, market(2000, 0.000005)) == pytest.approx(
        flat, rel=0, abs=0.002
    )
    assert engine.price(contract, market(6000, 0.000005)) == pytest.approx(
        flat, rel=0, abs=0.002
    )
    assert engine.price(contract, market(6000, 0.00002)) == pytest.approx(
        flat, rel=0, abs=0.01
    )
    with pytest.raises(InvalidInputError, match="exercise boundary"):
        engine.price(contract, market(6000, 0.00002, 0.2))


def test_dense_fixed_heston_batch_resolves_the_full_strike_range():
    market = context(model())
    template = option()
    strikes = tuple(85 + 30 * i / 63 for i in range(64))
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=256,
        variance_step_count=64,
        time_step_count=128,
        asset_upper_boundary=400,
    )
    expected = AnalyticHestonEuropeanEngine().price_strikes(
        template, market, strikes=strikes
    )
    assert engine.price_strikes(template, market, strikes=strikes) == pytest.approx(
        expected, rel=0, abs=0.002
    )


def test_heston_finite_difference_with_recurring_calendar_rates():
    end = START + timedelta(days=364)
    curve = RateTermStructure.flat(
        0.05, reference_time=START, max_time=end, calendar=TradingCalendar.weekdays()
    )
    market = context(model(risk_free_rate=curve))
    contract = option(expiry_time=end)
    expected = AnalyticHestonEuropeanEngine().price(contract, market)
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=256, variance_step_count=96, time_step_count=52
    )
    assert engine.price(contract, market) == pytest.approx(expected, abs=0.001, rel=0)


def test_dense_european_surface_fits_the_indexed_payoff_work_budget():
    expiries = tuple(START + timedelta(days=day) for day in range(90, 1601))
    strikes = tuple(95 + i / 70 for i in range(700))
    template = option().replace(expiry_time=expiries[-1])
    market = context(model())
    engine = FiniteDifferenceHestonVanillaEngine(
        asset_step_count=64,
        variance_step_count=16,
        time_step_count=1600,
        asset_upper_boundary=400,
    )
    surface = engine.price_surface(template, market, expiries=expiries, strikes=strikes)
    assert len(surface) == len(expiries)
    selected = engine.price_surface(
        template, market, expiries=(expiries[0], expiries[-1]), strikes=strikes
    )
    assert surface[0] == pytest.approx(selected[0], abs=1e-9, rel=0)
    assert surface[-1] == pytest.approx(selected[-1], abs=1e-9, rel=0)


def test_fixed_american_batch_with_partial_strike_tile_matches_scalar_prices():
    engine = FiniteDifferenceHestonVanillaEngine(asset_upper_boundary=400)
    market = context(model())
    template = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    strikes = (105, 95, 100, 103, 107, 97, 109, 95)
    values = engine.price_strikes(template, market, strikes=strikes)
    assert values[1] == values[-1]
    assert values == pytest.approx(
        [engine.price(template.replace(strike=strike), market) for strike in strikes],
        abs=0.002,
        rel=0,
    )


def test_dated_american_expiry_tiles_match_independent_strips():
    curve = RateTermStructure(
        reference_time=START,
        times=[START + timedelta(days=150), END],
        factors=[0.98, 0.945],
    )
    market = context(model(risk_free_rate=curve))
    put = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    engine = FiniteDifferenceHestonVanillaEngine()
    strikes = (110, 90, 100, 90)
    expiries = (
        END,
        *(START + timedelta(days=days) for days in range(280, 341, 10)),
        END,
    )
    rows = engine.price_surface(put, market, expiries=expiries, strikes=strikes)
    assert rows[0] == rows[-1]
    for expiry, row in zip(expiries, rows, strict=True):
        assert row[1] == row[3]
        expected = engine.price_strikes(
            put.replace(expiry_time=expiry), market, strikes=strikes
        )
        assert row == pytest.approx(expected, abs=0.003, rel=0)
