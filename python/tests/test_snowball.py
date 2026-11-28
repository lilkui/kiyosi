"""Basic snowball contracts through the installed Rust extension."""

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
    SnowballObservation,
    SnowballOption,
)
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
    RateTermStructure,
    TradingCalendar,
)
from kiyosi.pricing import (
    QuadratureAutocallableEngine,
    implied_volatility,
    numerical_greeks,
)
from quantlib_reference import structured
from support.assertions import assert_decimal_equal, assert_rejection

START, END = datetime(2025, 1, 1), datetime(2025, 4, 1)


def contract(**changes):
    fields = {
        "calendar": TradingCalendar.weekdays(),
        "maturity_coupon_rate": 0.06,
        "initial_spot": 100,
        "knock_in_level": 80,
        "upper_strike": 100,
        "lower_strike": 60,
        "effective_time": START,
        "expiry_time": END,
        "knock_in_observation": KnockInObservation.at_expiry(),
        "autocall_observations": SnowballObservation.from_columns(
            [END], [110], knock_out_coupon_rates=[0.08]
        ),
    }
    fields.update(changes)
    return SnowballOption(
        **fields,
    )


def market(spot=100, valuation=START, volatility=0.3, rate=0.04, dividend=0.01):
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=rate, dividend_yield=dividend, volatility=volatility
        ),
        spot_price=spot,
        valuation_time=valuation,
    )


def test_deterministic_snowball_greeks_ignore_events_after_redemption():
    redemption = datetime(2025, 2, 3)
    note = contract(
        autocall_observations=[
            SnowballObservation(redemption, 90, coupon_rate=0.08),
            SnowballObservation(END, 110, coupon_rate=0.08),
        ]
    )
    engine = QuadratureAutocallableEngine()
    payment = 1 + 0.08 * (redemption - START).days / 365
    for valuation in (datetime(2025, 1, 2), redemption):
        context = market(110, valuation, volatility=0, rate=0, dividend=0)
        result = engine.price_with_greeks(note, context, ("delta", "gamma", "rho"))
        assert result.price == pytest.approx(payment, rel=0, abs=1e-14)
        assert result.delta == pytest.approx(0, abs=1e-12)
        assert result.gamma == pytest.approx(0, abs=1e-12)
        expected_rho = -payment * (redemption - valuation).days / 365
        assert result.rho == pytest.approx(expected_rho, rel=0, abs=1e-9)
        at_barrier = engine.price_with_greeks(
            note, context.replace(spot_price=90), "delta"
        )
        assert at_barrier.status("delta") == "undefined"


@pytest.mark.parametrize(
    "spot,expected", ((70, 0.7), (80, 1 + 0.06 * 90 / 365), (110, 1 + 0.08 * 90 / 365))
)
def test_current_settlement(spot, expected):
    engine = QuadratureAutocallableEngine()
    note = contract()
    assert_decimal_equal(
        engine.price(note, market(spot, END)),
        expected,
    )


def test_core_defaults_ownership_and_native_protocol_errors(subtests):
    engine = QuadratureAutocallableEngine()
    assert ((engine.asset_step_count, engine.integration_standard_deviations)) == (
        (512, 8)
    )
    assert contract().principal_redemption_ratio == 1
    assert contract().barrier_state is None
    observations = SnowballObservation.from_columns(
        iter([END]), iter([110]), knock_out_coupon_rates=[0]
    )
    note = contract(autocall_observations=iter(observations))
    observations.clear()
    assert note.autocall_observations == (SnowballObservation(END, 110, coupon_rate=0),)
    assert note.autocall_times == ((END,))
    assert note.knock_out_levels == ((110,))
    assert note.knock_out_coupon_rates == ((0,))
    known = note.replace(
        barrier_state="no_event",
    )
    assert known.barrier_state == "no_event"
    for replacement in (
        known.replace(),
        known.replace(
            barrier_state=Ellipsis,
        ),
    ):
        assert replacement == known
        assert replacement is not known
    assert known.autocall_observations == note.autocall_observations
    assert note.barrier_state is None
    assert known.replace(barrier_state=None) == note
    for changes, exception in (
        ({"barrier_state": True}, TypeError),
        ({"barrier_state": "unknown"}, ValueError),
        ({"barrier_state": "none"}, ValueError),
        ({"autocall_observations": []}, InvalidInputError),
    ):
        with subtests.test(changes=changes):
            assert_rejection(exception, note.replace, **changes)
    assert note == contract(
        autocall_observations=[SnowballObservation(END, 110, coupon_rate=0)]
    )
    for fields in (
        {"initial_spot": True},
        {"initial_spot": "100"},
        {"principal_redemption_ratio": None},
        {"autocall_observations": [(END, 110)]},
        {"effective_time": datetime(2025, 1, 1).date()},
        {"knock_in_observation": 1},
    ):
        with subtests.test(fields=fields), pytest.raises(TypeError):
            contract(**fields)
    with pytest.raises(TypeError):
        contract(knock_in_observation="daily")
    for factory, fields in (
        (SnowballObservation, {"coupon_rate": None}),
        (SnowballObservation, {"coupon_rate": True}),
    ):
        with pytest.raises(TypeError):
            factory(END, 110, **fields)
    for fields, error in (
        ({"asset_step_count": True}, TypeError),
        ({"asset_step_count": 4.5}, TypeError),
        ({"asset_step_count": 2**100}, OverflowError),
        ({"integration_standard_deviations": None}, TypeError),
    ):
        with pytest.raises(error):
            QuadratureAutocallableEngine(**fields)
    with pytest.raises(AttributeError):
        note.initial_spot = 5


def test_domain_validation_timing_and_failure_state():
    assert_rejection(
        InvalidInputError,
        SnowballObservation.from_columns,
        [END],
        [],
        knock_out_coupon_rates=[0],
    )
    for fields, expected_error in (
        ({"autocall_observations": []}, InvalidInputError),
        (
            {
                "autocall_observations": [SnowballObservation(END, 110, coupon_rate=0)]
                * 2
            },
            InvalidInputError,
        ),
        ({"lower_strike": 101}, InvalidInputError),
        ({"initial_spot": 0}, InvalidInputError),
        ({"maturity_coupon_rate": math.inf}, InvalidInputError),
        (
            {"autocall_observations": [CouponObservation(END, 1)]},
            TypeError,
        ),
        ({"expiry_time": datetime(2024, 1, 1)}, InvalidInputError),
    ):
        assert_rejection(expected_error, contract, **fields)
    assert_rejection(
        InvalidInputError,
        SnowballObservation,
        END,
        math.nan,
        coupon_rate=0,
    )
    engine = QuadratureAutocallableEngine()
    unknown = contract(
        knock_in_observation=KnockInObservation.every_trading_day(clock_time())
    )
    assert_rejection(
        MissingHistoryError,
        engine.price,
        unknown,
        market(valuation=datetime(2025, 1, 2)),
    )
    assert_rejection(
        InvalidInputError,
        lambda: engine.price(contract(barrier_state="knocked_in"), market(100, START)),
    )
    assert_rejection(
        InvalidInputError,
        lambda: engine.price(
            unknown.replace(barrier_state="knocked_out"), market(100, START)
        ),
    )
    # Calendar compatibility is checked before valuation-dependent history.
    with pytest.raises(InvalidInputError):
        contract(
            expiry_time=datetime(2025, 4, 5),
            autocall_observations=[
                SnowballObservation(datetime(2025, 2, 1), 110, coupon_rate=0)
            ],
        )
    with pytest.raises(InvalidInputError):
        contract(
            expiry_time=datetime(2025, 4, 5),
            autocall_observations=[
                SnowballObservation(datetime(2025, 2, 3), 110, coupon_rate=0)
            ],
        )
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
        if kind != "SnowballOption":
            continue
        with subtests.test(name=name):
            start, end, valuation = (
                datetime.fromisoformat(inputs[k])
                for k in ("effective_time", "expiry_time", "valuation")
            )
            note = contract(
                effective_time=start,
                expiry_time=end,
                maturity_coupon_rate=inputs["maturity_coupon_rate"],
                principal_redemption_ratio=inputs["principal_redemption_ratio"],
                barrier_state=inputs["history"],
                knock_in_level=inputs["knock_in_level"],
                knock_in_observation=(
                    KnockInObservation.every_trading_day(clock_time())
                    if inputs["knock_in_mode"] == "every_trading_day"
                    else KnockInObservation.at_expiry()
                ),
                autocall_observations=SnowballObservation.from_columns(
                    [end], [110], knock_out_coupon_rates=[inputs["coupon_rate"]]
                ),
            )
            context = market(
                inputs["spot"], valuation, inputs["volatility"], inputs["rate"]
            )
            assert engine.price(note, context) == pytest.approx(
                structured.price(kind, inputs),
                rel=0,
                abs=1e-10,
            )


def test_zero_lower_strike_affine_tail_and_negative_price():
    # High-volatility affine-tail portfolio.
    import QuantLib as ql

    end = datetime(2026, 1, 1)
    context = market(20, volatility=2)
    discount = math.exp(-0.04)
    forward = 20 * math.exp(0.03)
    put = ql.BlackCalculator(
        ql.PlainVanillaPayoff(ql.Option.Put, 100), forward, 2, discount
    ).value()
    note = contract(
        expiry_time=end,
        principal_redemption_ratio=0.25,
        lower_strike=0,
        knock_in_level=100,
        maturity_coupon_rate=0,
        autocall_observations=SnowballObservation.from_columns(
            [end], [100], knock_out_coupon_rates=[0]
        ),
    )
    price = QuadratureAutocallableEngine().price(note, context)
    assert price < 0
    assert price == pytest.approx(0.25 * discount - put / 100, rel=0, abs=1e-10)


@pytest.mark.parametrize("principal,rate,dividend", ((1, 0, 0), (0.25, 0.04, 0.03)))
@pytest.mark.parametrize(
    "mode,history",
    (
        ("at_expiry", None),
        ("every_trading_day", "knocked_in"),
        ("every_trading_day", "no_event"),
    ),
)
def test_multi_observation_affine_tails_preserve_cash_asset_and_greeks(
    principal, rate, dividend, mode, history
):
    engine = QuadratureAutocallableEngine()
    valuation = datetime(2025, 1, 2, 12)
    time = 4.5 / 365
    note = contract(
        expiry_time=datetime(2025, 1, 7),
        lower_strike=0,
        principal_redemption_ratio=principal,
        maturity_coupon_rate=0,
        knock_in_observation=(
            KnockInObservation.every_trading_day(clock_time())
            if mode == "every_trading_day"
            else KnockInObservation.at_expiry()
        ),
        barrier_state=history,
        autocall_observations=SnowballObservation.from_columns(
            [
                datetime(2025, 1, 3),
                datetime(2025, 1, 6),
                datetime(2025, 1, 7),
            ],
            [110] * 3,
            knock_out_coupon_rates=[0] * 3,
        ),
    )
    context = market(15, valuation, 0.2, rate, dividend)
    # Recovery to the knock-in, cap or knock-out levels is negligible over 4.5 days.
    delta = math.exp(-dividend * time) / 100
    expected = 15 * delta + (principal - 1) * math.exp(-rate * time)
    price = engine.price(note, context)
    assert price == pytest.approx(expected, rel=0, abs=1e-9)
    result = engine.price_with_greeks(note, context, "delta")
    assert result.price == price
    assert result.delta == pytest.approx(delta, rel=0, abs=1e-8)


def test_daily_layers_and_domain_convergence():
    dates = [datetime(2025, 2, 1), datetime(2025, 3, 1), END]
    context = market(volatility=0.3)
    prices = []
    for mode in ("at_expiry", "every_trading_day"):
        note = contract(
            calendar=TradingCalendar.all_days(),
            knock_in_level=95,
            knock_in_observation=(
                KnockInObservation.every_trading_day(clock_time())
                if mode == "every_trading_day"
                else KnockInObservation.at_expiry()
            ),
            autocall_observations=SnowballObservation.from_columns(
                dates, [110, 108, 105], knock_out_coupon_rates=[0.08] * 3
            ),
        )
        values = [
            QuadratureAutocallableEngine(
                asset_step_count=n, integration_standard_deviations=e
            ).price(note, context)
            for n, e in ((512, 8), (1024, 8), (1024, 10))
        ]
        assert values[0] == pytest.approx(values[1], rel=0, abs=1e-4)
        assert values[1] == pytest.approx(values[2], rel=0, abs=1e-4)
        prices.append(values[0])
    assert prices[1] < prices[0] - 0.001


def test_current_events_history_and_unavailable_sensitivities():
    middle = datetime(2025, 2, 3)
    note = contract(
        barrier_state="no_event",
        autocall_observations=SnowballObservation.from_columns(
            [middle, END], [110, 110], knock_out_coupon_rates=[0.08, 0.08]
        ),
    )
    engine = QuadratureAutocallableEngine()
    current = market(110, middle)
    result = engine.price_with_greeks(note, current, greeks="all")
    assert_decimal_equal(result.price, 1 + 0.08 * 33 / 365)
    assert result.delta is None
    assert result.gamma is None
    assert result.theta is None
    assert ((result.vega, result.rho)) == ((0, 0))
    assert_rejection(
        UnsupportedOperationError,
        implied_volatility,
        engine,
        note,
        current,
        result.price,
        lower_bound=0.0,
        upper_bound=4.0,
    )
    past = market(110, datetime(2025, 2, 3, 0, 0, 0, 1))
    assert_rejection(
        MissingHistoryError,
        engine.price,
        note.replace(barrier_state=None),
        past,
    )
    settled = note.replace(
        barrier_state="knocked_out",
    )
    result = engine.price_with_greeks(
        settled,
        market(valuation=datetime(2025, 3, 3)),
        greeks="all",
    )
    assert result.price == 0
    for greek in (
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
        assert getattr(result, greek) == 0
    expiry = engine.price_with_greeks(note, market(80, END), greeks="all")
    assert expiry.delta is None
    daily = contract(
        knock_in_observation=KnockInObservation.every_trading_day(clock_time()),
        barrier_state="knocked_in",
    )
    assert engine.price(daily, market(90, END)) == 0.9
    # Midnight KI is strict; intraday spot does not create a historical breach.
    daily = daily.replace(
        barrier_state="no_event",
    )
    snapshot = market(80, datetime(2025, 1, 2, 12))
    result = engine.price_with_greeks(daily, snapshot, "theta")
    assert result.status("theta") == "available"


def test_settings_errors_and_fixed_cashflows():
    for fields in (
        {"asset_step_count": 3},
        {"integration_standard_deviations": 0},
        {"integration_standard_deviations": math.nan},
    ):
        assert_rejection(InvalidInputError, QuadratureAutocallableEngine, **fields)
    note = contract(
        lower_strike=100,
        maturity_coupon_rate=0,
        barrier_state="no_event",
        autocall_observations=SnowballObservation.from_columns(
            [END], [110], knock_out_coupon_rates=[0]
        ),
    )
    engine = QuadratureAutocallableEngine()
    context = market(80)
    result = engine.price_with_greeks(note, context, greeks="all")
    assert result.price == pytest.approx(math.exp(-0.04 * 90 / 365), rel=0, abs=1e-15)
    assert result.delta == 0
    assert result.rho * -1 > 0
    assert_rejection(
        UnsupportedOperationError,
        implied_volatility,
        engine,
        note,
        context,
        result.price,
        lower_bound=0.0,
        upper_bound=4.0,
    )


def test_all_greeks_and_volatility_recovery_against_digital_formula(subtests):
    # Equal terminal strikes remove KI dependence, leaving cash plus a digital.
    end = datetime(2026, 1, 1)
    note = contract(
        expiry_time=end,
        lower_strike=100,
        maturity_coupon_rate=0,
        autocall_observations=SnowballObservation.from_columns(
            [end], [100], knock_out_coupon_rates=[0.1]
        ),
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


def test_two_event_prices_match_independent_conditional_payoff_integral():
    middle = datetime(2025, 2, 3)
    calendar = TradingCalendar.custom(
        base=TradingCalendar.all_days(),
        closed_dates=[
            (START + timedelta(days=i)).date()
            for i in range(91)
            if START + timedelta(days=i) not in (START, middle, END)
        ],
    )
    first, remaining = 33 / 365, 57 / 365
    sigma, rate, dividend = 0.3, 0.04, 0.01
    drift = rate - dividend - sigma**2 / 2
    width = sigma * math.sqrt(first)
    normal = lambda z: math.erfc(-z / math.sqrt(2)) / 2
    knock_out = (math.log(110 / 100) - drift * first) / width
    knock_in = (math.log(95 / 100) - drift * first) / width

    def terminal_expectation(spot, previously_in):
        threshold = 100 if previously_in else 95
        intact = 1 if previously_in else 1 + 0.06 * 90 / 365
        pieces = [
            (0, 60, 0.6, 0),
            (60, threshold, 0, 0.01),
            (threshold, 110, intact, 0),
            (110, math.inf, 1 + 0.08 * 90 / 365, 0),
        ]
        deviation = sigma * math.sqrt(remaining)
        mean = math.log(spot) + drift * remaining
        value = 0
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

        def integrand(z, previously_in):
            spot = 100 * math.exp(drift * first + width * z)
            payoff = terminal_expectation(spot, previously_in)
            return payoff * math.exp(-z * z / 2) / math.sqrt(2 * math.pi)

        def reference(panels, mode=mode):
            value = (1 + 0.08 * first) * (1 - normal(knock_out))
            # Splitting at the KI boundary preserves the jump in continuation value.
            for left, right in ((-12, knock_in), (knock_in, knock_out)):
                h = (right - left) / panels
                # Use interior endpoint limits at the discontinuity.
                points = (
                    [math.nextafter(left, right)]
                    + [left + h * i for i in range(1, panels)]
                    + [math.nextafter(right, left)]
                )
                value += (
                    h
                    / 3
                    * math.fsum(
                        integrand(z, mode == "every_trading_day" and right <= knock_in)
                        * (1 if i in (0, panels) else 4 if i % 2 else 2)
                        for i, z in enumerate(points)
                    )
                )
            return value * math.exp(-rate * first)

        coarse, fine = reference(2048), reference(4096)
        assert coarse == pytest.approx(fine, rel=0, abs=1e-9)
        note = contract(
            calendar=calendar,
            knock_in_level=95,
            knock_in_observation=(
                KnockInObservation.every_trading_day(clock_time())
                if mode == "every_trading_day"
                else KnockInObservation.at_expiry()
            ),
            autocall_observations=SnowballObservation.from_columns(
                [middle, END], [110, 110], knock_out_coupon_rates=[0.08, 0.08]
            ),
        )
        assert QuadratureAutocallableEngine().price(note, market()) == pytest.approx(
            fine, rel=0, abs=1e-6
        )


def test_dense_deterministic_ladders_and_short_terminal_transition():
    dates = [START + timedelta(days=i) for i in range(1, 33)]
    note = contract(
        calendar=TradingCalendar.all_days(),
        expiry_time=dates[-1],
        barrier_state="no_event",
        principal_redemption_ratio=0.5,
        autocall_observations=SnowballObservation.from_columns(
            dates,
            [125 - 15 * i / 32 for i in range(1, 33)],
            knock_out_coupon_rates=[0.08 * 365 / i for i in range(1, 33)],
        ),
    )
    engine = QuadratureAutocallableEngine(asset_step_count=128)
    for spot, payoff in (
        (50, 0.1),
        (70, 0.2),
        (90, 0.5 + 0.06 * 32 / 365),
        (120, 0.58),
        (140, 0.58),
    ):
        assert engine.price(
            note,
            market(
                spot,
                volatility=1e-8,
                rate=0,
                dividend=0,
            ),
        ) == pytest.approx(payoff, rel=0, abs=1e-8)
    valuation = datetime(2025, 4, 1) - timedelta(seconds=1)
    note = contract(
        lower_strike=100,
        maturity_coupon_rate=0,
        autocall_observations=SnowballObservation.from_columns(
            [END], [100], knock_out_coupon_rates=[0.1]
        ),
    )
    for sigma in (0.01, 0.2):
        t = 1 / (365 * 86400)
        d2 = (0.03 - sigma**2 / 2) * math.sqrt(t) / sigma
        expected = math.exp(-0.04 * t) * (
            1 + 0.1 * 90 / 365 * math.erfc(-d2 / math.sqrt(2)) / 2
        )
        assert engine.price(
            note,
            market(100, valuation, volatility=sigma),
        ) == pytest.approx(expected, rel=0, abs=1e-9)


def test_multi_event_greeks_stay_stable_across_grid_and_bump_refinement(subtests):
    end = datetime(2026, 1, 1)
    note = contract(
        expiry_time=end,
        barrier_state="no_event",
        autocall_observations=SnowballObservation.from_columns(
            [datetime(2025, 6, 2), end],
            [110, 105],
            knock_out_coupon_rates=[0.08, 0.08],
        ),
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
        with subtests.test(greek=greek):
            assert target is not None
            for actual in (getattr(standard, greek), getattr(smaller, greek)):
                assert actual == pytest.approx(
                    target, rel=0, abs=absolute + relative * abs(target)
                )
