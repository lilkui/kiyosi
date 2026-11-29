"""Range coupon contracts and independent marginal/payoff references."""

import math
from datetime import date, datetime, time, timedelta
from datetime import time as clock_time
from functools import partial

import pytest
from kiyosi import (
    InvalidInputError,
    MissingHistoryError,
    RootNotBracketedError,
    UnsupportedOperationError,
)
from kiyosi.instruments import RangeAccrualOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
    RateTermStructure,
    TradingCalendar,
)
from kiyosi.pricing import (
    AnalyticRangeAccrualEngine,
    implied_volatility,
    numerical_greeks,
)
from support.assertions import assert_rejection
from support.terminal import assert_terminal_greeks

START = datetime(2025, 1, 1)


def instant(value):
    return (
        datetime.combine(value, time())
        if isinstance(value, date) and not isinstance(value, datetime)
        else value
    )


def contract(**changes):
    values = {
        "calendar": TradingCalendar.all_days(),
        "notional": 1000,
        "annual_coupon_rate": 0.12,
        "lower_bound": 95,
        "upper_bound": 110,
        "effective_time": START,
        "expiry_time": START + timedelta(days=16),
    }
    values.update(changes)
    return RangeAccrualOption(observation_clock_time=clock_time(), **values)


def market(valuation=START, spot=100, rate=0.04, dividend=0.01, volatility=0.2):
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=rate, dividend_yield=dividend, volatility=volatility
        ),
        spot_price=spot,
        valuation_time=valuation,
    )


def reference(option, context):
    hits = option.realized_hit_count or 0
    total = 0
    model = context.model_parameters
    valuation = context.valuation_time
    current = option.effective_time + timedelta(days=1)
    while current <= option.expiry_time:
        if option.calendar.is_trading_day(current.date()):
            total += 1
            observed = instant(current)
            if observed == valuation:
                hits += option.lower_bound <= context.spot_price <= option.upper_bound
            elif observed > valuation:
                elapsed = (observed - valuation).total_seconds() / (365 * 86400)
                mean = (
                    math.log(context.spot_price)
                    - model.risk_free_curve.log_factor(valuation, observed)
                    + model.dividend_curve.log_factor(valuation, observed)
                    - 0.5 * model.volatility**2 * elapsed
                )
                width = model.volatility * math.sqrt(2 * elapsed)
                upper = math.erfc((mean - math.log(option.upper_bound)) / width) / 2
                lower = (
                    0
                    if option.lower_bound == 0
                    else math.erfc((mean - math.log(option.lower_bound)) / width) / 2
                )
                hits += upper - lower
        current += timedelta(days=1)
    return (
        option.notional
        * option.annual_coupon_rate
        * (option.expiry_time - option.effective_time).days
        / 365
        * hits
        / total
        * model.risk_free_curve.factor(valuation, option.expiry_time)
    )


def test_schedule_snapshots_survive_calendar_replacement_and_owner_deletion():
    original = contract(expiry_time=START + timedelta(days=3))
    snapshot = original.observation_schedule
    closed = (START + timedelta(days=1)).date()
    calendar = TradingCalendar.custom(base=original.calendar, closed_dates=[closed])
    updated = original.replace(calendar=calendar)
    assert tuple(updated.observation_schedule) == tuple(snapshot)[1:]
    assert updated.observation_schedule.calendar == calendar
    del original, updated
    assert tuple(snapshot) == tuple(START + timedelta(days=n) for n in range(1, 4))
    assert snapshot.calendar.is_trading_day(closed)


def test_native_representation_errors_and_unsupported_pairs(subtests):
    from kiyosi.instruments import EuropeanOption
    from kiyosi.pricing import AnalyticEuropeanEngine

    option, context = contract(), market()
    engine = AnalyticRangeAccrualEngine()
    vanilla = EuropeanOption(
        option_type="call",
        strike=100,
        effective_time=START,
        expiry_time=option.expiry_time,
    )
    for field in ("effective_time", "expiry_time"):
        for value in ("2025-01-01", START.date()):
            with (
                subtests.test(field=field, value=value),
                pytest.raises(TypeError),
            ):
                contract(**{field: value})
    for value in (2**31, -(2**31) - 1):
        with pytest.raises(OverflowError):
            option.replace(
                realized_hit_count=value,
            )
    assert option.replace(notional=2000).notional == 2000
    with pytest.raises(UnsupportedOperationError):
        engine.price(vanilla, context)
    with pytest.raises(UnsupportedOperationError):
        implied_volatility(
            engine,
            vanilla,
            context,
            1,
            lower_bound=0.0,
            upper_bound=4.0,
        )
    with pytest.raises(UnsupportedOperationError):
        AnalyticEuropeanEngine().price(option, context)
    with pytest.raises(TypeError):
        numerical_greeks(
            engine,
            option,
            context,
            "delta",
            spot_shift=True,
        )
    with pytest.raises(TypeError):
        implied_volatility(
            engine,
            option,
            context,
            True,
            lower_bound=0.0,
            upper_bound=4.0,
        )
    assert option.replace() == option
    assert option == contract()


def test_solver_failures_and_no_mutation():
    engine, option, context = AnalyticRangeAccrualEngine(), contract(), market()
    assert_rejection(
        RootNotBracketedError,
        implied_volatility,
        engine,
        option,
        context,
        -1,
        lower_bound=0.1,
        upper_bound=0.4,
    )
    assert_rejection(
        UnsupportedOperationError,
        implied_volatility,
        engine,
        contract(annual_coupon_rate=0),
        context,
        0,
        lower_bound=0.0,
        upper_bound=4.0,
    )
    assert_rejection(
        UnsupportedOperationError,
        implied_volatility,
        engine,
        option.replace(
            realized_hit_count=15,
        ),
        market(option.expiry_time),
        0,
        lower_bound=0.0,
        upper_bound=4.0,
    )
    assert_rejection(
        MissingHistoryError,
        implied_volatility,
        engine,
        option,
        market(START + timedelta(days=3)),
        0,
        lower_bound=0.0,
        upper_bound=4.0,
    )
    assert option == contract()
    assert context.model_parameters.volatility == 0.2


def test_daily_coupon_matches_exact_marginal_sum():
    option = contract(expiry_time=START + timedelta(days=365))
    context = market()
    assert AnalyticRangeAccrualEngine().price(option, context) == pytest.approx(
        reference(option, context), rel=0, abs=1e-10
    )
    assert implied_volatility(
        AnalyticRangeAccrualEngine(),
        option,
        context,
        reference(option, context),
        lower_bound=0.1,
        upper_bound=0.4,
    ) == pytest.approx(context.model_parameters.volatility, rel=0, abs=1e-8)


def test_terms_representation_and_owning_replacement(subtests):
    option = contract()
    assert option.realized_hit_count is None
    assert option.notional == 1000
    assert option.annual_coupon_rate == 0.12
    assert option.lower_bound == 95
    assert option.upper_bound == 110
    changed = option.replace(
        realized_hit_count=3,
    )
    assert changed.realized_hit_count == 3
    assert changed.replace(realized_hit_count=None) == option
    for value in (True, 1.0, 1.5, "1"):
        with subtests.test(value=value):
            with pytest.raises(TypeError):
                contract(realized_hit_count=value)
            with pytest.raises(TypeError):
                option.replace(
                    realized_hit_count=value,
                )
    with pytest.raises(OverflowError):
        contract(realized_hit_count=2**100)
    for name in ("notional", "annual_coupon_rate", "lower_bound", "upper_bound"):
        for value in (True, "100"):
            with subtests.test(name=name, value=value), pytest.raises(TypeError):
                contract(**{name: value})
        for value in (-1, math.inf, math.nan):
            with pytest.raises(InvalidInputError, match=name):
                contract(**{name: value})
    for values in (
        {"notional": 0},
        {"lower_bound": 110},
        {"upper_bound": 90},
        {"realized_hit_count": -1},
    ):
        with pytest.raises(InvalidInputError, match=next(iter(values))):
            contract(**values)
    assert_rejection(InvalidInputError, contract, expiry_time=START)
    with pytest.raises(InvalidInputError, match="realized_hit_count"):
        option.replace(
            realized_hit_count=-1,
        )
    assert option == contract()
    assert "realized_hit_count" in repr(changed)
    with pytest.raises(AttributeError):
        option.notional = 2


def test_closed_bounds_and_expiry_coupon(subtests):
    option = contract(expiry_time=START + timedelta(days=2), realized_hit_count=1)
    engine = AnalyticRangeAccrualEngine()
    for spot, hit in (
        (math.nextafter(95, 0), False),
        (95, True),
        (math.nextafter(95, 100), True),
        (math.nextafter(110, 100), True),
        (110, True),
        (math.nextafter(110, 120), False),
    ):
        with subtests.test(spot=spot):
            result = engine.price_with_greeks(
                option,
                market(option.expiry_time, spot),
                greeks="all",
            )
            assert result.price == pytest.approx(
                1000 * 0.12 / 365 * (1 + hit), rel=0, abs=1e-12
            )
            assert_terminal_greeks(result, None)


def test_weekend_calendar_full_term_and_zero_coupon():
    option = contract(
        calendar=TradingCalendar.weekdays(),
        effective_time=datetime(2025, 1, 3),
        expiry_time=datetime(2025, 1, 6),
    )
    context = market(datetime(2025, 1, 3))
    engine = AnalyticRangeAccrualEngine()
    assert engine.price(option, context) == pytest.approx(
        reference(option, context), rel=0, abs=1e-12
    )
    sunday = contract(
        calendar=TradingCalendar.weekdays(), expiry_time=datetime(2025, 1, 5)
    )
    assert engine.price(sunday, market()) == pytest.approx(
        reference(sunday, market()), rel=0, abs=1e-12
    )
    short_curve = RateTermStructure(
        reference_time=START, times=[START + timedelta(days=1)], factors=[0.999]
    )
    short = market(rate=short_curve)
    assert_rejection(
        InvalidInputError,
        engine.price,
        contract(
            calendar=TradingCalendar.weekdays(),
        ),
        short,
    )
    assert (
        engine.price(
            contract(calendar=TradingCalendar.weekdays(), annual_coupon_rate=0),
            short,
        )
        == 0
    )
    assert_rejection(
        InvalidInputError,
        engine.price,
        contract(
            calendar=TradingCalendar.weekdays(),
        ),
        market(dividend=short_curve),
    )
    weekend = market(datetime(2025, 1, 4, 12))
    result = engine.price_with_greeks(
        option,
        weekend,
        ["theta", "charm", "color"],
        time_shift=timedelta(days=1),
    )
    before = market(datetime(2025, 1, 3, 12))
    after = market(datetime(2025, 1, 5, 12))
    assert result.theta == pytest.approx(
        (reference(option, after) - reference(option, before)) / (2 / 365),
        rel=0,
        abs=3.65e-10,
    )
    assert result.charm is not None
    assert result.color is not None
    assert_rejection(
        MissingHistoryError,
        engine.price,
        contract(calendar=TradingCalendar.weekdays(), annual_coupon_rate=0),
        market(START + timedelta(days=3)),
    )


def test_adjacent_price_bounds_at_tiny_volatility(subtests):
    below = math.nextafter(100.0, 0.0)
    above = math.nextafter(100.0, math.inf)
    engine = AnalyticRangeAccrualEngine()
    for lower, upper, volatility, expected, days in (
        (100, above, 1e-16, 0.5, 1),
        (below, 100, 1e-16, 0.5, 1),
        (below, above, 1e-16, 1.0, 1),
        (100, above, 1e-16, 0.5, 2),
        (100, above, math.ulp(0.0), 0.5, 1),
        (below, 100, math.ulp(0.0), 0.5, 1),
        (below, above, math.ulp(0.0), 1.0, 1),
        (below, 110, 1e-14, 0.6069959804126283, 1),
        (90, above, 1e-14, 0.6069959804126285, 1),
    ):
        with subtests.test(lower=lower, upper=upper, days=days):
            option = contract(
                notional=365 / days,
                annual_coupon_rate=1,
                lower_bound=lower,
                upper_bound=upper,
                expiry_time=START + timedelta(days=days),
            )
            context = market(rate=0, dividend=0, volatility=volatility)
            assert engine.price(option, context) == pytest.approx(
                expected, rel=0, abs=2e-14
            )


def test_curve_knot_uses_right_hand_time_greek_between_observations():
    valuation = START + timedelta(days=3)
    option = contract(
        calendar=TradingCalendar.weekdays(),
        effective_time=START + timedelta(days=2),
        expiry_time=START + timedelta(days=5),
    )
    rate = RateTermStructure(
        reference_time=START - timedelta(days=5),
        times=[valuation, option.expiry_time],
        factors=[0.999, 1.002],
    )
    context = market(valuation, rate=rate)
    after = market(valuation + timedelta(days=1), rate=rate)
    result = AnalyticRangeAccrualEngine().price_with_greeks(
        option, context, "theta", time_shift=timedelta(days=1)
    )
    assert result.theta == pytest.approx(
        (reference(option, after) - reference(option, context)) * 365,
        rel=0,
        abs=3.65e-10,
    )


def test_event_availability_and_shift_validation():
    engine = AnalyticRangeAccrualEngine()
    option = contract(realized_hit_count=0)
    result = engine.price_with_greeks(
        option,
        market(START + timedelta(days=1), spot=95),
        greeks="all",
    )
    for name in (
        "delta",
        "gamma",
        "speed",
        "vanna",
        "zomma",
        "theta",
        "charm",
        "color",
    ):
        assert getattr(result, name) is None
    assert result.vega is not None
    assert result.rho is not None
    assert_rejection(
        InvalidInputError,
        partial(numerical_greeks, engine),
        option,
        market(),
        "delta",
        volatility_shift=0,
    )
    with pytest.raises(TypeError):
        AnalyticRangeAccrualEngine(unknown=1)
