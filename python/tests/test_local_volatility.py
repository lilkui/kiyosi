"""Local-volatility contracts and independent numerical references."""

import math
from datetime import datetime, timedelta

import pytest
import QuantLib as ql
from kiyosi import InvalidInputError, UnsupportedOperationError, pricing
from kiyosi.instruments import AmericanOption, EuropeanOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    LocalVolatilityParameters,
    LocalVolatilitySurface,
    PricingContext,
    RateTermStructure,
)
from support.assertions import assert_decimal_equal
from support.terminal import assert_terminal_greeks
from test_support_matrix import HESTON_ENGINES, terminal_cases, terminal_delta

START, END = datetime(2025, 1, 1), datetime(2026, 1, 1)


def test_surface_rejects_oversized_shape_before_collecting_values():
    def spots():
        yield from range(1, 4098)
        pytest.fail("read past the first spot exceeding the surface cell limit")

    times = (START + timedelta(microseconds=offset) for offset in range(4096))
    with pytest.raises(InvalidInputError, match="surface exceeds 16,777,216 cells"):
        LocalVolatilitySurface(times=times, spots=spots(), values=None)


def test_european_surface_matches_independent_strips_and_preserves_order():
    pricer = engine()
    template = option()
    market = context(surface(((0.30, 0.15), (0.35, 0.20))))
    short = START + timedelta(days=1)
    expiries = (
        END,
        START,
        START + timedelta(days=30),
        START + timedelta(days=90),
        short,
        END,
    )
    strikes = (110, 90, 100, 90, 95)
    rows = pricer.price_surface(
        template, market, expiries=iter(expiries), strikes=iter(strikes)
    )
    assert rows[0] == rows[5]
    assert rows[1] == (0, 10, 0, 10, 5)
    for expiry, row in zip(expiries, rows, strict=True):
        assert row[1] == row[3]
        expected = pricer.price_strikes(
            template.replace(expiry_time=expiry), market, strikes=strikes
        )
        if expiry == short:
            assert row == expected
        else:
            assert row == pytest.approx(expected, abs=0.001, rel=0)
    assert pricer.price_surface(template, market, expiries=(END,), strikes=()) == ((),)
    with pytest.raises(InvalidInputError):
        pricer.price_surface(
            template, market, expiries=(END + timedelta(days=1),), strikes=strikes
        )


def surface(values=((0.2, 0.2), (0.2, 0.2))):
    return LocalVolatilitySurface(times=[START, END], spots=[80, 120], values=values)


def context(surf=None, spot=100):
    return PricingContext(
        model_parameters=LocalVolatilityParameters(
            risk_free_rate=0.05, dividend_yield=0.02, surface=surf or surface()
        ),
        spot_price=spot,
        valuation_time=START,
    )


def option(direction="call", end=END):
    return EuropeanOption(
        option_type=direction, strike=100, effective_time=START, expiry_time=end
    )


def engine(n=800, t=800, upper=400):
    return pricing.FiniteDifferenceVanillaEngine(
        asset_step_count=n, time_step_count=t, asset_upper_boundary=upper
    )


def quantlib_skew(n, spot, direction):
    """Price the supplied local-volatility skew with an independent PDE.

    Parameters
    ----------
    n : int
        Number of time and spatial steps.
    spot : float
        Valuation spot.
    direction : {'call', 'put'}
        Payoff direction.

    Returns
    -------
    tuple
        Price, delta, gamma and the QuantLib local-volatility surface.

    Notes
    -----
    Uses a log-space mesher without fitting an implied-volatility surface.
    """
    start, end = ql.Date(1, 1, 2025), ql.Date(1, 1, 2026)
    ql.Settings.instance().evaluationDate = start
    # QuantLib uses price rows and time columns, the transpose of our API.
    matrix = ql.Matrix(2, 2)
    matrix[0][0], matrix[1][0] = 0.3, 0.15
    matrix[0][1], matrix[1][1] = 0.35, 0.2
    local = ql.FixedLocalVolSurface(
        start, [0.0, 1.0], [80.0, 120.0], matrix, ql.Actual365Fixed()
    )
    risk = ql.YieldTermStructureHandle(ql.FlatForward(start, 0.05, ql.Actual365Fixed()))
    dividend = ql.YieldTermStructureHandle(
        ql.FlatForward(start, 0.02, ql.Actual365Fixed())
    )
    # This Black vol sizes the independent mesher, not the PDE's diffusion.
    black = ql.BlackVolTermStructureHandle(
        ql.BlackConstantVol(start, ql.NullCalendar(), 0.5, ql.Actual365Fixed())
    )
    process = ql.GeneralizedBlackScholesProcess(
        ql.QuoteHandle(ql.SimpleQuote(spot)),
        dividend,
        risk,
        black,
        ql.LocalVolTermStructureHandle(local),
    )
    payoff = ql.PlainVanillaPayoff(
        ql.Option.Call if direction == "call" else ql.Option.Put, 100
    )
    contract = ql.VanillaOption(payoff, ql.EuropeanExercise(end))
    contract.setPricingEngine(
        ql.FdBlackScholesVanillaEngine(
            process, n, n, 2, ql.FdmSchemeDesc.CrankNicolson(), True
        )
    )
    return contract.NPV(), contract.delta(), contract.gamma(), local


def test_shape_node_value_and_native_conversion_errors(subtests):
    base = {"times": [START, END], "spots": [80, 120], "values": [[0.2, 0.2]] * 2}
    for change in [
        {"times": []},
        {"times": [START]},
        {"times": [END, START]},
        {"times": [START, START]},
        {"spots": []},
        {"spots": [80]},
        {"spots": [120, 80]},
        {"spots": [80, 80]},
        {"values": []},
        {"values": [[0.2]] * 2},
        {"values": [[0.2, 0.2]]},
        *[{"spots": [v, 120]} for v in [0, -1, math.nan, math.inf]],
        *[{"values": [[0.2, v]] * 2} for v in [0, -1, math.nan, math.inf]],
    ]:
        with subtests.test(change=change), pytest.raises(InvalidInputError):
            LocalVolatilitySurface(**(base | change))
    for change in [
        {"spots": [True, 120]},
        {"values": [[0.2, False]] * 2},
        {"values": [0.2, 0.3]},
        {"times": [datetime(2025, 1, 1).date(), END]},
    ]:
        with subtests.test(change=change), pytest.raises(TypeError):
            LocalVolatilitySurface(**(base | change))
    with pytest.raises(TypeError):
        surface().volatility(START, True)
    with pytest.raises(TypeError):
        LocalVolatilityParameters(
            risk_free_rate=True, dividend_yield=0, surface=surface()
        )
    with pytest.raises(TypeError):
        PricingContext(model_parameters=object(), spot_price=100, valuation_time=START)


@pytest.mark.parametrize(
    "times, spots, message",
    [
        ([START], [90, 110], "times must contain at least two"),
        ([START, END], [90], "spots must contain at least two"),
        ([START, END], [110, 90], "spots must contain at least two"),
        ([START, END], [0, 110], "spots must be finite and positive"),
    ],
    ids=["single-time", "single-spot", "descending-spots", "nonpositive-spot"],
)
def test_surface_rejects_invalid_axes_before_reading_values(times, spots, message):
    def spots_input():
        yield from spots
        if len(spots) == 2 and spots[0] >= spots[1]:
            pytest.fail("read another spot after an out-of-order node")

    def rows():
        pytest.fail("read values after an invalid axis")
        yield [0.2, 0.2]

    with pytest.raises(InvalidInputError, match=message):
        LocalVolatilitySurface(times=times, spots=spots_input(), values=rows())


def test_surface_rejects_short_row_before_consuming_more_rows():
    def rows():
        yield [0.2]
        pytest.fail("read another row after an incomplete row")

    with pytest.raises(
        InvalidInputError, match="values shape must match times and spots"
    ):
        LocalVolatilitySurface(times=[START, END], spots=[90, 110], values=rows())


def test_surface_rejects_extra_rows_and_columns_before_reading_past_shape():
    def oversized(items):
        yield from items
        pytest.fail("read past the table shape")

    row = [0.2, 0.3]
    for values in (oversized([row, row, row]), [oversized([0.2, 0.3, 0.4]), row]):
        with pytest.raises(
            InvalidInputError, match="values shape must match times and spots"
        ):
            LocalVolatilitySurface(times=[START, END], spots=[80, 120], values=values)


@pytest.mark.parametrize("volatility", [0.0, -0.2, math.nan, math.inf])
def test_surface_stops_reading_at_invalid_volatility_cell(volatility):
    def invalid_row():
        yield 0.2
        yield volatility
        pytest.fail("read after an invalid volatility")

    with pytest.raises(
        InvalidInputError, match=r"values\[1\]\[1\].*finite and positive"
    ):
        LocalVolatilitySurface(
            times=[START, END],
            spots=[80, 100, 120],
            values=[[0.2, 0.2, 0.2], invalid_row()],
        )


def test_owned_inputs_properties_replacement_and_fixed_coordinates():
    rows = [[0.2, 0.4], [0.4, 0.8]]
    s = LocalVolatilitySurface(
        times=iter([START, END]), spots=iter([80, 120]), values=iter(rows)
    )
    rows[0][0] = 99
    copied = [list(row) for row in s.values]
    copied[0][0] = 98
    copied_spots = list(s.spots)
    copied_spots[0] = 1
    assert s.values == (((0.2, 0.4), (0.4, 0.8)))
    assert s.spots == ((80, 120))
    assert s.times[0] == datetime(2025, 1, 1)
    c = context(s)
    m = c.model_parameters
    assert isinstance(m, LocalVolatilityParameters)
    moved = c.replace(spot_price=140, valuation_time=START + timedelta(days=182))
    assert moved.model_parameters.surface == s
    assert c.spot_price == 100
    replacement = m.replace(risk_free_rate=0.07, surface=surface())
    assert replacement.flat_risk_free_rate == 0.07
    assert m.flat_risk_free_rate == 0.05
    assert m.surface == s
    for change in [{"risk_free_rate": math.nan}, {"dividend_yield": math.inf}]:
        with pytest.raises(InvalidInputError):
            m.replace(**change)
        assert m.surface == s
    with pytest.raises(InvalidInputError):
        c.replace(valuation_time=END + timedelta(days=1))
    with pytest.raises(AttributeError):
        s.spots = [1, 2]
    with pytest.raises(TypeError):
        m.replace(surface=None)
    assert m.replace(surface=Ellipsis) == m


@pytest.mark.parametrize("direction", ["call", "put"])
def test_constant_surface_prices_and_greeks_match_bsm(direction):
    bsm = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
        ),
        spot_price=100,
        valuation_time=START,
    )
    actual = engine().price_with_greeks(
        option(direction),
        context(),
        ["delta", "gamma"],
    )
    expected = pricing.AnalyticEuropeanEngine().price_with_greeks(
        option(direction), bsm, ["delta", "gamma"]
    )
    for value, ref, tolerance in [
        (actual.price, expected.price, 0.002),
        (actual.delta, expected.delta, 0.0002),
        (actual.gamma, expected.gamma, 0.00003),
    ]:
        assert value == pytest.approx(ref, rel=0, abs=tolerance)


def test_skew_prices_and_greeks_match_converged_quantlib_reference(subtests):
    with ql.SavedSettings():
        for direction in ["call", "put"]:
            for spot in [70.0, 100.0, 140.0]:
                with subtests.test(direction=direction, spot=spot):
                    coarse = quantlib_skew(1600, spot, direction)
                    fine = quantlib_skew(3200, spot, direction)
                    for a, b, budget in zip(
                        coarse[:3],
                        fine[:3],
                        [0.0002, 0.00001, 0.000001],
                        strict=True,
                    ):
                        assert a == pytest.approx(b, rel=0, abs=budget)
                    s = surface(((0.3, 0.15), (0.35, 0.2)))
                    # Check oracle interpolation and both price tails away from time knots.
                    for price in [70, 80, 100, 120, 140]:
                        assert_decimal_equal(
                            s.volatility(START + timedelta(days=182), price),
                            fine[3].localVol(182 / 365, price, True),
                        )
                    result = engine(1600, 1600).price_with_greeks(
                        option(direction),
                        context(s, spot),
                        ["delta", "gamma"],
                    )
                    for value, ref, budget in zip(
                        [result.price, result.delta, result.gamma],
                        fine[:3],
                        [0.002, 0.0002, 0.00003],
                        strict=True,
                    ):
                        assert value == pytest.approx(ref, rel=0, abs=budget)


def test_product_engine_matrix_including_terminal_shortcuts(subtests):
    for contract, names, terminal_price in terminal_cases():
        for name in names:
            for time in [START, END]:
                with subtests.test(
                    product=type(contract).__name__, engine=name, time=time
                ):
                    e = getattr(pricing, name)()
                    c = context().replace(valuation_time=time, spot_price=105)
                    if (
                        not name.startswith("FiniteDifference")
                        or name in HESTON_ENGINES
                    ):
                        with pytest.raises(UnsupportedOperationError):
                            e.price(contract, c)
                        continue
                    bsm = c.replace(
                        model_parameters=BlackScholesMertonParameters(
                            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
                        )
                    )
                    result = e.price_with_greeks(contract, c, ["delta", "gamma"])
                    expected = e.price_with_greeks(contract, bsm, ["delta", "gamma"])
                    assert result.price == pytest.approx(
                        expected.price, rel=0, abs=0.002
                    )
                    for greek in ["delta", "gamma"]:
                        a, b = getattr(result, greek), getattr(expected, greek)
                        if b is None:
                            assert a is None
                        else:
                            assert a == pytest.approx(b, rel=0, abs=0.0002)
                    if time == END:
                        assert result.price == pytest.approx(
                            terminal_price, rel=0, abs=1e-10
                        )
                        assert result.require("delta") == pytest.approx(
                            terminal_delta(contract), rel=0, abs=1e-10
                        )
                        assert result.require("gamma") == 0
                    for request in [
                        "all",
                        ["delta", "vega"],
                    ]:
                        result = e.price_with_greeks(contract, c, request)
                        assert result.vega is None


def test_unsupported_greeks_solvers_expiry_and_coverage():
    c = context()
    for time in [START, END]:
        rolled = c.replace(valuation_time=time)
        baseline = engine().price_with_greeks(option(), rolled, ["delta", "gamma"])
        for greeks in ["all", ["delta", "vega"]]:
            result = engine().price_with_greeks(option(), rolled, greeks)
            assert result.price == baseline.price
            assert result.vega is None
            assert result.theta is None
            assert result.speed is None
            assert result.delta == baseline.delta
        result = engine().price_with_greeks(option(), rolled, "theta")
        assert result.price == baseline.price
        assert result.status("theta") == "unsupported"
        with pytest.raises(UnsupportedOperationError):
            pricing.implied_volatility(
                engine(),
                option(),
                rolled,
                10,
                lower_bound=0.0,
                upper_bound=4.0,
            )
    terminal = engine().price_with_greeks(
        option(),
        c.replace(valuation_time=END, spot_price=110),
        ["delta", "gamma"],
    )
    assert terminal.price == 10
    assert_terminal_greeks(
        terminal, 1, requested=("delta", "gamma"), supported=("delta", "gamma")
    )
    with pytest.raises(InvalidInputError):
        engine().price(option(end=END + timedelta(days=1)), c)
    dated = RateTermStructure(
        reference_time=START, times=[START + timedelta(days=182)], factors=[0.98]
    )
    short = c.replace(model_parameters=c.model_parameters.replace(risk_free_rate=dated))
    with pytest.raises(InvalidInputError):
        engine().price(option(), short)


def test_american_local_volatility_strips_match_refined_scalar_pricing():
    market = context(surface(((0.30, 0.15), (0.35, 0.20))))
    put = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    strikes = (110, 88, 100, 96, 105, 100, 90, 101, 113)
    batch = pricing.FiniteDifferenceVanillaEngine(
        asset_step_count=800, time_step_count=400, asset_upper_boundary=400
    )
    refined = batch.replace(asset_step_count=1600, time_step_count=800)
    actual = batch.price_strikes(put, market, strikes=iter(strikes))
    assert actual[2] == actual[5]
    expected = [refined.price(put.replace(strike=strike), market) for strike in strikes]
    assert actual == pytest.approx(expected, abs=0.002, rel=0)


def test_american_local_surface_matches_separate_expiry_strips():
    snapshot = context(surface(((0.30, 0.21), (0.34, 0.23))))
    pricer = pricing.FiniteDifferenceVanillaEngine(
        asset_upper_boundary=400, asset_step_count=800, time_step_count=400
    )
    put = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    expiries = (
        END,
        START + timedelta(days=220),
        START,
        START + timedelta(days=260),
        START + timedelta(days=320),
        END,
    )
    strikes = (105, 90, 100, 95, 110, 95)
    rows = pricer.price_surface(put, snapshot, expiries=expiries, strikes=strikes)
    assert rows[0] == rows[-1]
    assert rows[2] == (5, 0, 0, 0, 10, 0)
    for expiry, row in zip(expiries, rows, strict=True):
        assert row[3] == row[5]
        expected = pricer.price_strikes(
            put.replace(expiry_time=expiry), snapshot, strikes=strikes
        )
        assert row == pytest.approx(expected, abs=0.002, rel=0)
