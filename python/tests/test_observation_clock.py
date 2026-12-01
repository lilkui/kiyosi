"""Observation clocks are explicit and independent of maturity settlement."""

import datetime as datetime_module
import math
from datetime import UTC, date, datetime, time, timedelta

import pytest
from kiyosi import InvalidInputError, UnsupportedOperationError
from kiyosi.instruments import (
    Accumulator,
    KnockInObservation,
    RangeAccrualOption,
    SnowballObservation,
    SnowballOption,
)
from kiyosi.market import (
    BlackScholesMertonParameters,
    ObservationSchedule,
    PricingContext,
    TradingCalendar,
)
from kiyosi.pricing import (
    FiniteDifferenceAutocallableEngine,
    MonteCarloAutocallableEngine,
    QuadratureAccumulatorEngine,
    QuadratureAutocallableEngine,
    implied_volatility,
)
from price_differences import price_differences

START = datetime(2025, 1, 6, 9)
END = datetime(2025, 1, 6, 18)
CLOCK = time(15, 0, 0, 123456)


def range_terms():
    return {
        "notional": 1000,
        "annual_coupon_rate": 0.12,
        "lower_bound": 90,
        "upper_bound": 110,
        "effective_time": START,
        "expiry_time": END,
    }


def snowball_terms():
    return {
        "maturity_coupon_rate": 0.12,
        "initial_spot": 100,
        "knock_in_level": 80,
        "upper_strike": 100,
        "lower_strike": 0,
        "effective_time": START,
        "expiry_time": END,
        "autocall_observations": [SnowballObservation(END, 1000, coupon_rate=0)],
    }


def context(at, spot=100, rate=0):
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=rate, dividend_yield=0, volatility=0
        ),
        spot_price=spot,
        valuation_time=at,
    )


def test_clock_requires_naive_time_and_preserves_microseconds(subtests):
    class HiddenTimezone(time):
        tzinfo = property(lambda self: None)

    class NanosecondTime(time):
        nanosecond = 1

    for value in (
        date(2025, 1, 6),
        START,
        "15:00",
        15,
        True,
        None,
        time(15, tzinfo=UTC),
        HiddenTimezone(15, tzinfo=UTC),
        NanosecondTime(15),
    ):
        with subtests.test(value=value), pytest.raises(TypeError):
            RangeAccrualOption(observation_clock_time=value, **range_terms())
    with pytest.raises(TypeError):
        RangeAccrualOption(**range_terms())
    note = RangeAccrualOption(observation_clock_time=CLOCK, **range_terms())
    assert note.observation_clock_time == CLOCK
    replacement = note.replace(observation_clock_time=time(14, 30, 1, 999999))
    assert replacement.observation_clock_time == time(14, 30, 1, 999999)
    assert note.observation_clock_time == CLOCK


def test_generated_sequences_use_explicit_clock_and_complete_upper_bound():
    schedule = ObservationSchedule.monthly(
        start_time=datetime(2025, 1, 31, 9),
        end_time=datetime(2025, 3, 31, 14),
        first_observation_month=1,
        observation_clock_time=CLOCK,
    )
    assert list(schedule) == [datetime(2025, 2, 28, 15, 0, 0, 123456)]
    empty = ObservationSchedule.fixed_interval(
        start_time=datetime(2025, 1, 3, 16),
        end_time=datetime(2025, 1, 6, 14),
        interval_days=1,
        observation_clock_time=CLOCK,
    )
    assert list(empty) == []


def test_range_accrual_rejects_empty_schedule_atomically():
    with pytest.raises(InvalidInputError):
        RangeAccrualOption(
            observation_clock_time=time(15),
            **(range_terms() | {"effective_time": datetime(2025, 1, 6, 16)}),
        )
    note = RangeAccrualOption(observation_clock_time=CLOCK, **range_terms())
    with pytest.raises(InvalidInputError):
        note.replace(observation_clock_time=time(8))
    assert note.observation_clock_time == CLOCK


def test_current_daily_observation_uses_the_exact_microsecond():
    option = Accumulator(
        strike=100,
        knock_out_level=110,
        daily_quantity=1,
        acceleration_factor=1,
        effective_time=datetime(2025, 1, 6, 15, 0, 0, 123455),
        expiry_time=END,
        observation_clock_time=CLOCK,
    )
    engine = QuadratureAccumulatorEngine()
    observed = datetime(2025, 1, 6, 15, 0, 0, 123456)
    assert engine.price(option, context(observed, 105)) == 5
    with pytest.raises(InvalidInputError):
        engine.price(
            option,
            context(observed.replace(microsecond=123457), 105),
        )


def test_knock_in_observation_replacement_switches_rule_and_clock_atomically():
    expiry = SnowballOption(
        calendar=TradingCalendar.weekdays(),
        knock_in_observation=KnockInObservation.at_expiry(),
        **snowball_terms(),
    )
    daily_rule = KnockInObservation.every_trading_day(CLOCK)
    daily = expiry.replace(knock_in_observation=daily_rule)
    assert daily.knock_in_observation == daily_rule
    assert daily.knock_in_observation.observation_clock_time == CLOCK
    assert expiry.knock_in_observation == KnockInObservation.at_expiry()
    assert daily.replace(knock_in_observation=KnockInObservation.at_expiry()) == expiry
    changed_clock = time(14, 30, 1, 999999)
    changed = daily.replace(
        knock_in_observation=KnockInObservation.every_trading_day(changed_clock)
    )
    assert changed.knock_in_observation.observation_clock_time == changed_clock
    assert daily.knock_in_observation == daily_rule
    assert daily.replace(knock_in_observation=Ellipsis) == daily
    for invalid in (None, "every_trading_day", CLOCK):
        with pytest.raises(TypeError):
            daily.replace(knock_in_observation=invalid)
    assert daily.knock_in_observation == daily_rule


@pytest.mark.parametrize(
    "observation,kind,clock",
    [
        (KnockInObservation.at_expiry(), "at_expiry", None),
        (KnockInObservation.every_trading_day(CLOCK), "every_trading_day", CLOCK),
    ],
)
def test_knock_in_observation_owned_values_roundtrip(observation, kind, clock):
    assert observation.kind == kind
    assert observation.observation_clock_time == clock
    assert (
        eval(
            repr(observation),
            {
                "KnockInObservation": KnockInObservation,
                "datetime": datetime_module,
            },
        )
        == observation
    )
    with pytest.raises(AttributeError):
        observation.observation_clock_time = CLOCK


@pytest.mark.parametrize(
    "clock", [None, True, 15, "15:00", datetime(2025, 1, 6, 15), time(15, tzinfo=UTC)]
)
def test_knock_in_observation_requires_timezone_free_clock(clock):
    with pytest.raises(TypeError):
        KnockInObservation.every_trading_day(clock)


def test_completed_daily_monitoring_has_no_implied_volatility_or_expiry_greeks_jump(
    subtests,
):
    daily = SnowballOption(
        calendar=TradingCalendar.weekdays(),
        knock_in_observation=KnockInObservation.every_trading_day(time(15)),
        barrier_state="no_event",
        **(
            snowball_terms()
            | {
                "autocall_observations": [
                    SnowballObservation(datetime(2025, 1, 6, 10), 1000, coupon_rate=0)
                ]
            }
        ),
    )
    expiry = daily.replace(
        knock_in_observation=KnockInObservation.at_expiry(),
        barrier_state=daily.barrier_state,
    )
    expected = 1 + 0.12 * 9 / (365 * 24)
    for engine in (
        MonteCarloAutocallableEngine(path_count=128, seed=42),
        FiniteDifferenceAutocallableEngine(),
        QuadratureAutocallableEngine(),
    ):
        for hour in (16, 18):
            for volatility in (0, 0.0001):
                with subtests.test(
                    engine=type(engine).__name__, hour=hour, volatility=volatility
                ):
                    market = context(datetime(2025, 1, 6, hour), 70).replace(
                        model_parameters=BlackScholesMertonParameters(
                            risk_free_rate=0,
                            dividend_yield=0,
                            volatility=volatility,
                        )
                    )
                    actual = engine.price(daily, market)
                    assert actual == pytest.approx(expected, rel=0, abs=1e-8)
                    with pytest.raises(UnsupportedOperationError):
                        implied_volatility(
                            engine,
                            daily,
                            market,
                            actual,
                            lower_bound=0.0,
                            upper_bound=4.0,
                        )
                    assert engine.price(expiry, market) == pytest.approx(
                        0.7, rel=0, abs=1e-5
                    )
        result = engine.price_with_greeks(
            daily,
            context(END, 80),
            ["delta", "gamma"],
        )
        assert result.delta == 0
        assert result.gamma == 0
    assert (
        QuadratureAutocallableEngine()
        .price_with_greeks(expiry, context(END, 80), "delta")
        .delta
        is None
    )


@pytest.mark.parametrize(
    "engine,relative_tolerance,absolute_tolerance",
    (
        pytest.param(FiniteDifferenceAutocallableEngine(), 1e-3, 1e-6, id="fd"),
        pytest.param(
            MonteCarloAutocallableEngine(path_count=64, seed=42), 0, 1e-7, id="mc"
        ),
    ),
)
def test_default_time_greeks_respect_cashflow_relevant_knock_in_events(
    engine, relative_tolerance, absolute_tolerance, subtests
):
    start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
    market = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.04, dividend_yield=0.01, volatility=0.2
        ),
        spot_price=75,
        valuation_time=datetime(2025, 1, 2, 12),
    )
    note = SnowballOption(
        calendar=TradingCalendar.weekdays(),
        maturity_coupon_rate=0.06,
        initial_spot=100,
        knock_in_level=75,
        upper_strike=100,
        lower_strike=60,
        barrier_state="no_event",
        effective_time=start,
        expiry_time=end,
        knock_in_observation=KnockInObservation.every_trading_day(time()),
        autocall_observations=[SnowballObservation(end, 110, coupon_rate=0.08)],
    )
    fixed = note.replace(
        lower_strike=100,
        maturity_coupon_rate=0,
        autocall_observations=[SnowballObservation(end, 110, coupon_rate=0)],
    )
    for valuation in (start, market.valuation_time):
        with subtests.test(fixed_cashflow_at=valuation):
            result = engine.price_with_greeks(
                fixed,
                market.replace(valuation_time=valuation),
                ["delta", "gamma", "theta", "charm", "color"],
            )
            years = (end - valuation).total_seconds() / (365 * 86400)
            assert result.price == pytest.approx(
                math.exp(-0.04 * years), rel=0, abs=1e-12
            )
            assert (result.delta, result.gamma, result.charm, result.color) == (
                0,
                0,
                0,
                0,
            )
            assert result.theta == pytest.approx(
                0.04 * result.price, rel=0, abs=0.00000365
            )

    request = ["theta", "charm", "color"]
    # Live daily fixings constrain the default roll. Completed knock-in leaves a full day.
    for state, step in (
        ("no_event", timedelta(hours=6)),
        ("knocked_in", timedelta(days=1)),
    ):
        with subtests.test(barrier_state=state):
            contract = note.replace(barrier_state=state)
            result = engine.price_with_greeks(contract, market, request)
            expected = price_differences(
                engine, contract, market, request, time_shift=step
            )
            assert result.price == expected.price
            for greek in request:
                # Native spatial derivatives and scalar spot stencils differ by truncation.
                assert result.require(greek) == pytest.approx(
                    getattr(expected, greek),
                    rel=relative_tolerance,
                    abs=absolute_tolerance,
                )
