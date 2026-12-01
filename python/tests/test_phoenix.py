"""Phoenix contracts and quadrature through the installed Rust public API."""

import inspect
import math
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timedelta
from datetime import time as clock_time
from functools import partial

import pytest
from kiyosi import (
    InvalidInputError,
    MissingHistoryError,
    RootNotBracketedError,
    UnsupportedOperationError,
)
from kiyosi.instruments import (
    CouponObservation,
    KnockInObservation,
    KnockOutObservation,
    PhoenixOption,
    SnowballObservation,
)
from kiyosi.market import (
    RateTermStructure,
    TradingCalendar,
)
from kiyosi.pricing import (
    QuadratureAutocallableEngine,
    implied_volatility,
    numerical_greeks,
)
from support.assertions import assert_decimal_equal, assert_rejection
from test_snowball import market, structured

GREEKS = (
    "delta",
    "gamma",
    "speed",
    "vega",
    "vanna",
    "zomma",
    "rho",
    "theta",
    "charm",
    "color",
)

START, MIDDLE, END = datetime(2025, 1, 1), datetime(2025, 2, 3), datetime(2025, 4, 1)


def contract(**changes):
    fields = {
        "calendar": TradingCalendar.weekdays(),
        "coupon_per_period": 0.01,
        "initial_spot": 100,
        "knock_in_level": 80,
        "upper_strike": 100,
        "lower_strike": 60,
        "knock_in_observation": KnockInObservation.at_expiry(),
        "effective_time": START,
        "expiry_time": END,
        "barrier_state": "no_event",
        "knock_out_observations": [
            KnockOutObservation(at, level)
            for at, level in zip([MIDDLE, END], [110, 110], strict=True)
        ],
        "coupon_observations": [
            CouponObservation(at, level)
            for at, level in zip([MIDDLE, END], [90, 90], strict=True)
        ],
    }
    fields.update(changes)
    return PhoenixOption(
        **fields,
    )


def test_factory_lockout_counts_use_integer_protocol_and_core_validation(subtests):
    from kiyosi.instruments import PhoenixOption

    class Count:
        def __index__(self):
            return 1

    factory = partial(
        PhoenixOption.fixed_coupon,
        coupon_per_period=0.01,
        initial_spot=100,
        knock_in_level=80,
        knock_out_level=110,
        autocall_times=[MIDDLE, END],
        effective_time=START,
        expiry_time=END,
    )
    note = factory(lockout_periods=Count())
    assert note.knock_out_times == (END,)
    assert note.coupon_times == (MIDDLE, END)
    assert factory().knock_out_times == (MIDDLE, END)
    assert (
        inspect.signature(PhoenixOption.fixed_coupon)
        .parameters["lockout_periods"]
        .default
        == 0
    )
    assert "lockout_periods" not in inspect.signature(PhoenixOption).parameters
    with pytest.raises(TypeError):
        note.replace(lockout_periods=0)
    for value, error in (
        (True, TypeError),
        (False, TypeError),
        (1.0, TypeError),
        (0.5, TypeError),
        (None, TypeError),
        ("1", TypeError),
        (-1, OverflowError),
        (2**100, OverflowError),
        (2, InvalidInputError),
    ):
        with subtests.test(value=value), pytest.raises(error):
            factory(lockout_periods=value)
    result = QuadratureAutocallableEngine().price_with_greeks(
        note, market(110, MIDDLE), "delta"
    )
    assert math.isfinite(result.require("delta"))


@pytest.mark.parametrize("coupon", (-0.01, 0, 0.01))
def test_coupon_properties_roundtrip_through_construction_and_replacement(coupon):
    note = contract(coupon_per_period=coupon)
    fields = {
        name: getattr(note, name)
        for name in inspect.signature(PhoenixOption).parameters
    }
    assert PhoenixOption(**fields) == note
    assert note.replace(coupon_per_period=coupon) == note
    assert note.replace() == note
    assert note.replace(coupon_per_period=Ellipsis) == note
    with pytest.raises(TypeError):
        note.replace(coupon_per_period=None)
    assert PhoenixOption(**fields) == note


def test_owned_defaults_replacement_and_strict_representations(subtests):
    note = contract(barrier_state=None)
    assert note.principal_redemption_ratio == 1
    assert note.barrier_state is None
    assert note.coupon_barrier_levels == ((90, 90))
    assert note.knock_out_observations == (
        KnockOutObservation(MIDDLE, 110),
        KnockOutObservation(END, 110),
    )
    assert note.knock_out_times == ((MIDDLE, END))
    assert (
        note.replace(
            barrier_state="no_event",
        ).replace(barrier_state=None)
        == note
    )
    assert "PhoenixOption(coupon_per_period=" in repr(note)
    for fields in (
        {"coupon_per_period": True},
        {"coupon_per_period": "0.1"},
        {"principal_redemption_ratio": None},
        {"initial_spot": True},
        {"knock_out_observations": [(END, 110)]},
        {"effective_time": datetime(2025, 1, 1).date()},
        {"knock_in_observation": 1},
        {"knock_in_observation": "daily"},
        {"barrier_state": True},
    ):
        with subtests.test(fields=fields), pytest.raises(TypeError):
            contract(**fields)
    assert_rejection(ValueError, contract, barrier_state="unknown")
    for replacement in (
        note.replace(),
        note.replace(
            barrier_state=Ellipsis,
        ),
    ):
        assert replacement == note
        assert replacement is not note
    with pytest.raises(InvalidInputError):
        note.replace(knock_out_observations=[])
    with pytest.raises(TypeError):
        note.replace(barrier_state=True)
    with pytest.raises(AttributeError):
        note.coupon_per_period = 1
    engine = QuadratureAutocallableEngine()
    assert ((engine.asset_step_count, engine.integration_standard_deviations)) == (
        (512, 8)
    )
    with pytest.raises(TypeError):
        engine.price(object(), market())
    with pytest.raises(TypeError):
        implied_volatility(
            engine,
            object(),
            market(),
            1,
            lower_bound=0.0,
            upper_bound=4.0,
        )


def test_core_validation_order_errors_and_history():
    for fields, expected_error in (
        ({"coupon_per_period": math.nan}, InvalidInputError),
        ({"initial_spot": 0}, InvalidInputError),
        ({"lower_strike": 101}, InvalidInputError),
        ({"principal_redemption_ratio": -1}, InvalidInputError),
        ({"knock_out_observations": []}, InvalidInputError),
        (
            {"knock_out_observations": [KnockOutObservation(END, 110)] * 2},
            InvalidInputError,
        ),
        ({"expiry_time": datetime(2024, 1, 1)}, InvalidInputError),
    ):
        assert_rejection(expected_error, contract, **fields)
    for value in (-1, math.nan, math.inf):
        assert_rejection(
            InvalidInputError,
            CouponObservation,
            END,
            value,
        )
    assert_rejection(
        TypeError,
        contract,
        knock_out_observations=[SnowballObservation(END, 110, coupon_rate=0.1)],
    )
    engine = QuadratureAutocallableEngine()
    unknown = contract(
        knock_in_observation=KnockInObservation.every_trading_day(clock_time()),
        barrier_state=None,
    )
    assert_rejection(
        MissingHistoryError,
        engine.price,
        unknown,
        market(valuation=MIDDLE),
    )
    at_start = market()
    knocked_in = contract(barrier_state="knocked_in")
    with pytest.raises(InvalidInputError, match="^knock-in predates monitoring$"):
        engine.price(knocked_in, at_start)
    knocked_out = contract(barrier_state="knocked_out")
    with pytest.raises(InvalidInputError, match="^knock-out predates observations$"):
        engine.price(knocked_out, at_start)
    with pytest.raises(InvalidInputError):
        contract(
            expiry_time=datetime(2025, 4, 5),
            knock_out_observations=[KnockOutObservation(datetime(2025, 2, 1), 110)],
        )
    with pytest.raises(InvalidInputError):
        contract(expiry_time=datetime(2025, 4, 5), barrier_state=None)
    for valuation in (datetime(2024, 12, 31), datetime(2025, 4, 1, 0, 0, 0, 1)):
        assert_rejection(
            InvalidInputError,
            engine.price,
            contract(),
            market(valuation=valuation),
        )
    curve = RateTermStructure(
        reference_time=START,
        times=[END, END + (END - START)],
        factors=[math.exp(-0.04 * 90 / 365), (math.exp(-0.04 * 90 / 365)) * 0.5],
    )
    assert_rejection(
        UnsupportedOperationError,
        engine.price_with_greeks,
        contract(),
        market(rate=curve),
        [],
    )
    assert_rejection(
        InvalidInputError,
        partial(numerical_greeks, engine),
        contract(),
        market(),
        "delta",
        spot_shift=0,
    )
    assert unknown.barrier_state is None


def test_independent_quantlib_terminal_portfolios(subtests):
    engine = QuadratureAutocallableEngine()
    for name, kind, inputs in structured.scenarios():
        if kind != "PhoenixOption":
            continue
        with subtests.test(name=name):
            start, end, valuation = (
                datetime.fromisoformat(inputs[k])
                for k in ("effective_time", "expiry_time", "valuation")
            )
            note = contract(
                effective_time=start,
                expiry_time=end,
                coupon_per_period=inputs["coupon_per_period"],
                principal_redemption_ratio=inputs["principal_redemption_ratio"],
                barrier_state=inputs["history"],
                knock_in_level=inputs["knock_in_level"],
                knock_in_observation=(
                    KnockInObservation.every_trading_day(clock_time())
                    if inputs["knock_in_mode"] == "every_trading_day"
                    else KnockInObservation.at_expiry()
                ),
                knock_out_observations=[
                    KnockOutObservation(at, level)
                    for at, level in zip([end], [110], strict=True)
                ],
                coupon_observations=[
                    CouponObservation(at, level)
                    for at, level in zip(
                        [end], [inputs["coupon_barrier_level"]], strict=True
                    )
                ],
            )
            context = market(
                inputs["spot"], valuation, inputs["volatility"], inputs["rate"]
            )
            assert engine.price(note, context) == pytest.approx(
                structured.price(kind, inputs),
                rel=0,
                abs=1e-10,
            )


@pytest.mark.parametrize("coupon", (0.08, -0.2, 0))
def test_signed_coupons_are_discounted_on_their_own_dates_and_past_coupons_excluded(
    coupon,
):
    engine = QuadratureAutocallableEngine()
    note = contract(
        coupon_per_period=coupon,
        knock_out_observations=[
            KnockOutObservation(at, level)
            for at, level in zip([MIDDLE, END], [200, 190], strict=True)
        ],
        coupon_observations=[
            CouponObservation(at, level)
            for at, level in zip([MIDDLE, END], [0] * 2, strict=True)
        ],
    )
    for valuation in (START, MIDDLE, datetime(2025, 2, 3, 0, 0, 0, 1)):
        v = (
            valuation
            if isinstance(valuation, datetime)
            else datetime.combine(valuation, datetime.min.time())
        )
        t = lambda d, v=v: (
            (datetime.combine(d, datetime.min.time()) - v).total_seconds()
            / (365 * 86400)
        )
        expected = math.exp(-0.04 * t(END))
        for current in (MIDDLE, END):
            if t(current) >= 0:
                expected += coupon * math.exp(-0.04 * t(current))
        assert engine.price(
            note,
            market(valuation=valuation, volatility=1e-8),
        ) == pytest.approx(expected, rel=0, abs=1e-9)


def test_two_event_prices_match_independent_conditional_payoff_integral():
    calendar = TradingCalendar.custom(
        base=TradingCalendar.all_days(),
        closed_dates=[
            (START + timedelta(days=i)).date()
            for i in range(91)
            if START + timedelta(days=i) not in (START, MIDDLE, END)
        ],
    )
    first, remaining = 33 / 365, 57 / 365
    sigma, rate, dividend = 0.3, 0.04, 0.01
    drift = rate - dividend - sigma**2 / 2
    width = sigma * math.sqrt(first)
    normal = lambda z: math.erfc(-z / math.sqrt(2)) / 2
    z_for = lambda level: (math.log(level / 100) - drift * first) / width

    def terminal_expectation(spot, previously_in, coupon):
        threshold = 100 if previously_in else 95
        # Principal and capped loss are a piecewise affine terminal portfolio.
        pieces = [
            (0, 60, 0.6, 0),
            (60, threshold, 0, 0.01),
            (threshold, math.inf, 1, 0),
        ]
        deviation = sigma * math.sqrt(remaining)
        mean = math.log(spot) + drift * remaining
        value = coupon * normal((mean - math.log(90)) / deviation)
        for lower, upper, cash, asset in pieces:
            low = (math.log(lower) - mean) / deviation if lower else -math.inf
            high = (math.log(upper) - mean) / deviation
            value += cash * (normal(high) - normal(low))
            value += (
                asset
                * spot
                * math.exp((rate - dividend) * remaining)
                * (normal(high - deviation) - normal(low - deviation))
            )
        return value * math.exp(-rate * remaining)

    for mode in ("at_expiry", "every_trading_day"):
        for coupon in (0.08, -0.2):

            def reference(panels, mode=mode, coupon=coupon):
                value = (1 + coupon) * (1 - normal(z_for(110)))
                for left, right in zip(
                    [-12, z_for(90), z_for(95)],
                    [z_for(90), z_for(95), z_for(110)],
                    strict=True,
                ):
                    h = (right - left) / panels
                    points = (
                        [math.nextafter(left, right)]
                        + [left + h * i for i in range(1, panels)]
                        + [math.nextafter(right, left)]
                    )

                    def integrand(z, right=right):
                        spot = 100 * math.exp(drift * first + width * z)
                        payoff = terminal_expectation(
                            spot,
                            mode == "every_trading_day" and right <= z_for(95),
                            coupon,
                        )
                        payoff += coupon if right > z_for(90) else 0
                        return payoff * math.exp(-z * z / 2) / math.sqrt(2 * math.pi)

                    value += (
                        h
                        / 3
                        * math.fsum(
                            integrand(z)
                            * (1 if i in (0, panels) else 4 if i % 2 else 2)
                            for i, z in enumerate(points)
                        )
                    )
                return value * math.exp(-rate * first)

            coarse, fine = reference(1024), reference(2048)
            assert coarse == pytest.approx(fine, rel=0, abs=1e-9)
            note = contract(
                calendar=calendar,
                coupon_per_period=coupon,
                knock_in_level=95,
                knock_in_observation=(
                    KnockInObservation.every_trading_day(clock_time())
                    if mode == "every_trading_day"
                    else KnockInObservation.at_expiry()
                ),
            )
            assert QuadratureAutocallableEngine().price(
                note, market()
            ) == pytest.approx(fine, rel=0, abs=1e-6)


def test_grid_domain_and_bump_convergence():
    values = []
    for mode in ("at_expiry", "every_trading_day"):
        note = contract(
            knock_in_level=95,
            knock_in_observation=(
                KnockInObservation.every_trading_day(clock_time())
                if mode == "every_trading_day"
                else KnockInObservation.at_expiry()
            ),
            knock_out_observations=[
                KnockOutObservation(at, level)
                for at, level in zip(
                    [MIDDLE, datetime(2025, 3, 3), END], [110, 108, 105], strict=True
                )
            ],
            coupon_observations=[
                CouponObservation(at, level)
                for at, level in zip(
                    [MIDDLE, datetime(2025, 3, 3), END], [95] * 3, strict=True
                )
            ],
        )
        prices = [
            QuadratureAutocallableEngine(
                asset_step_count=n, integration_standard_deviations=e
            ).price(note, market())
            for n, e in ((512, 8), (1024, 8), (1024, 10))
        ]
        assert prices[0] == pytest.approx(prices[1], rel=0, abs=1e-4)
        assert prices[1] == pytest.approx(prices[2], rel=0, abs=1e-4)
        values.append(prices[0])
    assert values[1] < values[0] - 0.001
    end = datetime(2026, 1, 1)
    note = contract(
        expiry_time=end,
        knock_out_observations=[
            KnockOutObservation(at, level)
            for at, level in zip([datetime(2025, 6, 2), end], [110, 105], strict=True)
        ],
        coupon_observations=[
            CouponObservation(at, level)
            for at, level in zip([datetime(2025, 6, 2), end], [95, 95], strict=True)
        ],
    )
    context = market(101.5, datetime(2025, 1, 15), volatility=0.25)
    coarse = {"spot_shift": 0.5, "volatility_shift": 0.002, "rate_shift": 0.001}
    fine = {"spot_shift": 0.25, "volatility_shift": 0.001, "rate_shift": 0.0005}
    standard = numerical_greeks(
        QuadratureAutocallableEngine(),
        note,
        context,
        greeks="all",
        **coarse,
    )
    engine = QuadratureAutocallableEngine(asset_step_count=1024)
    refined = numerical_greeks(engine, note, context, greeks="all", **coarse)
    smaller = numerical_greeks(engine, note, context, greeks="all", **fine)
    tolerances = {
        "delta": (3e-6, 0.005),
        "gamma": (3e-7, 0.01),
        "speed": (1e-7, 0.05),
        "vega": (3e-6, 0.005),
        "vanna": (1e-7, 0.05),
        "zomma": (1e-7, 0.05),
        "rho": (3e-6, 0.005),
        "theta": (1e-7, 0.02),
        "charm": (1e-7, 0.05),
        "color": (1e-7, 0.05),
    }
    assert standard.price == pytest.approx(refined.price, rel=0, abs=1e-4)
    for greek, (absolute, relative) in tolerances.items():
        target = getattr(refined, greek)
        assert target is not None
        for actual in (getattr(standard, greek), getattr(smaller, greek)):
            assert actual == pytest.approx(
                target, rel=0, abs=absolute + relative * abs(target)
            )


def test_all_greeks_and_volatility_recovery_against_digital_formula(subtests):
    # Equal terminal strikes remove KI dependence, leaving cash plus a digital.
    end = datetime(2026, 1, 1)
    note = contract(
        expiry_time=end,
        lower_strike=100,
        coupon_per_period=0.1,
        knock_out_observations=[
            KnockOutObservation(at, level)
            for at, level in zip([end], [100], strict=True)
        ],
        coupon_observations=[
            CouponObservation(at, level) for at, level in zip([end], [100], strict=True)
        ],
    )
    engine = QuadratureAutocallableEngine()
    spot, vol, rate = 103, 0.3, -0.04

    def value(s=spot, sigma=vol, rf=rate, t=1):
        d2 = (math.log(s / 100) + (rf - 0.01 - sigma**2 / 2) * t) / (
            sigma * math.sqrt(t)
        )
        return math.exp(-rf * t) * (1 + 0.1 * math.erfc(-d2 / math.sqrt(2)) / 2)

    h, v, r = 0.25, (vol + 0.002) - vol, (rate + 0.001) - rate

    def delta(sigma=vol, t=1):
        return (value(spot + h, sigma, t=t) - value(spot - h, sigma, t=t)) / (2 * h)

    def gamma(sigma=vol, t=1):
        return (
            value(spot + h, sigma, t=t)
            - 2 * value(sigma=sigma, t=t)
            + value(spot - h, sigma, t=t)
        ) / h**2

    dt = 1 / 365
    # At the effective date the shared contract uses a forward time stencil.
    expected = {
        "delta": delta(),
        "gamma": gamma(),
        "speed": (
            value(spot + 2 * h)
            - 2 * value(spot + h)
            + 2 * value(spot - h)
            - value(spot - 2 * h)
        )
        / (2 * h**3),
        "vega": (value(sigma=vol + v) - value(sigma=vol - v)) / (2 * v),
        "vanna": (delta(vol + v) - delta(vol - v)) / (2 * v),
        "zomma": (gamma(vol + v) - gamma(vol - v)) / (2 * v),
        "rho": (value(rf=rate + r) - value(rf=rate - r)) / (2 * r),
        "theta": (value(t=1 - dt) - value()) / dt,
        "charm": (delta(t=1 - dt) - delta()) / dt,
        "color": (gamma(t=1 - dt) - gamma()) / dt,
    }
    context = market(spot, volatility=vol, rate=rate)
    result = numerical_greeks(
        engine,
        note,
        context,
        greeks="all",
        spot_shift=h,
        volatility_shift=0.002,
        rate_shift=0.001,
    )
    for greek, target in expected.items():
        with subtests.test(greek=greek):
            assert getattr(result, greek) == pytest.approx(
                target, rel=0, abs=1e-9 + 1e-5 * abs(target)
            )
    quote = value()
    solved = implied_volatility(
        engine,
        note,
        context,
        quote,
        lower_bound=0.25,
        upper_bound=0.4,
        price_tolerance=1e-11,
    )
    assert solved == pytest.approx(vol, rel=0, abs=1e-7)
    assert_rejection(
        RootNotBracketedError,
        implied_volatility,
        engine,
        note,
        context,
        10,
        lower_bound=0.1,
        upper_bound=0.5,
    )
    assert context.model_parameters.volatility == vol
    with ThreadPoolExecutor(max_workers=3) as pool:
        prices = list(
            pool.map(
                lambda s: engine.price(
                    note,
                    market(s, volatility=vol, rate=rate),
                ),
                [90, 100, 110],
            )
        )
    for s, actual in zip([90, 100, 110], prices, strict=True):
        assert actual == pytest.approx(value(s=s), rel=0, abs=1e-12)


def test_coupon_above_knock_out_zero_coupon_and_expiry_without_observation():
    engine = QuadratureAutocallableEngine()
    note = contract(
        knock_out_observations=[
            KnockOutObservation(at, level)
            for at, level in zip([MIDDLE, END], [110, 110], strict=True)
        ],
        coupon_observations=[
            CouponObservation(at, level)
            for at, level in zip([MIDDLE, END], [120, 120], strict=True)
        ],
    )
    assert_decimal_equal(engine.price(note, market(110, MIDDLE)), 1)
    assert_decimal_equal(
        engine.price(note, market(120, MIDDLE)),
        1 + 0.01,
    )
    zero = contract(coupon_per_period=0)
    result = engine.price_with_greeks(zero, market(90, MIDDLE), "delta")
    assert result.delta is not None
    no_expiry_event = contract(
        knock_out_observations=[
            KnockOutObservation(at, level)
            for at, level in zip([MIDDLE], [110], strict=True)
        ],
        coupon_observations=[
            CouponObservation(at, level)
            for at, level in zip([MIDDLE], [90], strict=True)
        ],
    )
    assert engine.price(no_expiry_event, market(100, END)) == 1
    # An effective-date observation pays the full periodic coupon.
    immediate = contract(
        knock_out_observations=[
            KnockOutObservation(at, level)
            for at, level in zip([START, END], [110, 110], strict=True)
        ],
        coupon_observations=[
            CouponObservation(at, level)
            for at, level in zip([START, END], [90, 90], strict=True)
        ],
    )
    result = engine.price_with_greeks(immediate, market(90), "delta")
    assert result.delta is None
    assert_decimal_equal(engine.price(immediate, market(110)), 1.01)


def test_dense_deterministic_ladder_and_short_terminal_transition():
    dates = [START + timedelta(days=i) for i in range(1, 33)]
    note = contract(
        calendar=TradingCalendar.all_days(),
        expiry_time=dates[-1],
        principal_redemption_ratio=0.5,
        knock_out_observations=[
            KnockOutObservation(at, level)
            for at, level in zip(
                dates, [125 - 15 * i / 32 for i in range(1, 33)], strict=True
            )
        ],
        coupon_observations=[
            CouponObservation(at, level)
            for at, level in zip(dates, [90] * 32, strict=True)
        ],
    )
    engine = QuadratureAutocallableEngine(asset_step_count=1024)
    for spot, expected in (
        (50, 0.1),
        (70, 0.2),
        (95, 0.82),
        (120, 0.61),
        (140, 0.51),
    ):
        assert engine.price(
            note,
            market(
                spot,
                volatility=1e-8,
                rate=0,
                dividend=0,
            ),
        ) == pytest.approx(expected, rel=0, abs=1e-8)
    valuation = datetime(2025, 4, 1) - timedelta(seconds=1)
    note = contract(
        lower_strike=100,
        knock_out_observations=[
            KnockOutObservation(at, level)
            for at, level in zip([END], [110], strict=True)
        ],
        coupon_observations=[
            CouponObservation(at, level) for at, level in zip([END], [100], strict=True)
        ],
    )
    for sigma in (0.01, 0.2):
        t = 1 / (365 * 86400)
        d2 = (0.03 - sigma * sigma / 2) * math.sqrt(t) / sigma
        expected = math.exp(-0.04 * t) * (1 + 0.01 * math.erfc(-d2 / math.sqrt(2)) / 2)
        assert engine.price(
            note,
            market(100, valuation, volatility=sigma),
        ) == pytest.approx(expected, rel=0, abs=1e-9)
