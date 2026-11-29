"""Intraday contracts use the same timestamp and event semantics as Rust."""

import inspect
import math
from datetime import UTC, date, datetime, timedelta
from datetime import time as clock_time

import pytest
from kiyosi import InvalidInputError
from kiyosi.instruments import (
    Accumulator,
    BinarySnowballOption,
    CouponObservation,
    EuropeanOption,
    KnockInObservation,
    KnockOutObservation,
    PhoenixOption,
    RangeAccrualOption,
    SnowballObservation,
    SnowballOption,
    TernarySnowballOption,
)
from kiyosi.market import (
    BlackScholesMertonParameters,
    LocalVolatilitySurface,
    ObservationSchedule,
    PricingContext,
    RateTermStructure,
    TradingCalendar,
)
from kiyosi.pricing import (
    AnalyticEuropeanEngine,
    numerical_greeks,
)


def time(day, hour, microsecond=0):
    return datetime(2025, 1, day, hour, microsecond=microsecond)


def test_datetime_precision_attribute_is_read_once():
    reads = 0

    class DatetimeWithPrecision(datetime):
        @property
        def nanosecond(self):
            nonlocal reads
            reads += 1
            return 0

    option = EuropeanOption(
        option_type="call",
        strike=100,
        effective_time=time(2, 10),
        expiry_time=DatetimeWithPrecision(2025, 1, 3, 10),
    )
    assert option.expiry_time == time(3, 10)
    assert reads == 1


@pytest.mark.parametrize("constructor", ("schedule", "curve", "local_volatility"))
def test_timestamp_constructors_stop_reading_at_duplicate(constructor):
    start, first, end = time(2, 10), time(3, 10), time(6, 10)

    def duplicates():
        yield first
        yield first
        pytest.fail("timestamp iterable read past the duplicate")

    with pytest.raises(InvalidInputError, match="order|increas"):
        if constructor == "schedule":
            ObservationSchedule(times=duplicates(), start_time=start, end_time=end)
        elif constructor == "curve":
            RateTermStructure(reference_time=start, times=duplicates(), factors=[1, 1])
        else:
            LocalVolatilitySurface(
                times=duplicates(), spots=[90, 110], values=[[0.2, 0.2], [0.2, 0.2]]
            )


def test_observation_schedule_checks_life_before_reading_more_times():
    start, end = time(2, 10), time(6, 10)

    def outside_life():
        yield end + timedelta(microseconds=1)
        pytest.fail("timestamp iterable read past the out-of-life observation")

    with pytest.raises(InvalidInputError, match="within life bounds"):
        ObservationSchedule(times=outside_life(), start_time=start, end_time=end)
    with pytest.raises(InvalidInputError, match="end precedes start"):
        ObservationSchedule(times=outside_life(), start_time=end, end_time=start)


@pytest.mark.parametrize(
    ("factory", "field", "record"),
    [
        (SnowballOption, "autocall_observations", SnowballObservation),
        (BinarySnowballOption, "autocall_observations", SnowballObservation),
        (TernarySnowballOption, "autocall_observations", SnowballObservation),
        (PhoenixOption, "knock_out_observations", KnockOutObservation),
        (PhoenixOption, "coupon_observations", CouponObservation),
    ],
    ids=["snowball", "binary", "ternary", "phoenix-knock-out", "phoenix-coupon"],
)
def test_raw_autocallables_stop_reading_invalid_record_times(factory, field, record):
    start, first, end = time(2, 10), time(3, 10), time(6, 10)
    fields = {
        "effective_time": start,
        "expiry_time": end,
        "calendar": TradingCalendar.all_days(),
    }
    if factory is not BinarySnowballOption:
        fields.update(
            knock_in_level=80,
            knock_in_observation=KnockInObservation.at_expiry(),
        )
    if factory in (SnowballOption, PhoenixOption):
        fields.update(initial_spot=100, upper_strike=100, lower_strike=60)
    if factory is PhoenixOption:
        fields.update(
            coupon_per_period=0.01,
            knock_out_observations=[KnockOutObservation(first, 110)],
            coupon_observations=[CouponObservation(first, 90)],
        )
    else:
        fields.update(
            maturity_coupon_rate=0.06,
            autocall_observations=[SnowballObservation(first, 110, coupon_rate=0.08)],
        )
    if factory is TernarySnowballOption:
        fields["minimum_coupon_rate"] = 0

    def rows(times):
        for at in times:
            yield (
                record(at, 110, coupon_rate=0.08)
                if record is SnowballObservation
                else record(at, 110)
            )
        pytest.fail("iterator read past the invalid observation")

    note = factory(**fields)
    with pytest.raises(InvalidInputError, match="ordered"):
        factory(**(fields | {field: rows([first, first])}))
    with pytest.raises(InvalidInputError, match="ordered"):
        note.replace(**{field: rows([first, first])})
    with pytest.raises(InvalidInputError, match="life bounds"):
        factory(**(fields | {field: rows([end + timedelta(microseconds=1)])}))
    with pytest.raises(InvalidInputError, match="life bounds"):
        note.replace(expiry_time=first, **{field: rows([end])})
    assert getattr(note, field) == tuple(fields[field])


def market(at, spot=105):
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0, dividend_yield=0, volatility=0.0001
        ),
        spot_price=spot,
        valuation_time=at,
    )


def accumulator(**changes):
    fields = {
        "strike": 100,
        "knock_out_level": 110,
        "daily_quantity": 1,
        "acceleration_factor": 1,
        "effective_time": time(6, 9),
        "expiry_time": time(7, 15),
    }
    fields.update(changes)
    return Accumulator(observation_clock_time=clock_time(15), **fields)


def test_contract_schedules_expose_effective_observations(subtests):
    calendar = TradingCalendar.custom(
        base=TradingCalendar.weekdays(), closed_dates=[date(2025, 1, 7)]
    )
    clock = clock_time(15, microsecond=123456)
    start = datetime(2025, 1, 6, 15, microsecond=123456)
    last = datetime(2025, 1, 8, 15, microsecond=123456)
    expiry = datetime(2025, 1, 8, 17)
    life = {"effective_time": start, "expiry_time": expiry, "calendar": calendar}
    accrual = RangeAccrualOption(
        notional=1000,
        annual_coupon_rate=0.12,
        lower_bound=90,
        upper_bound=110,
        observation_clock_time=clock,
        **life,
    )
    schedule = accrual.observation_schedule
    del accrual
    assert list(schedule) == [last]
    accumulator = Accumulator(
        strike=90,
        knock_out_level=120,
        daily_quantity=1,
        acceleration_factor=2,
        observation_clock_time=clock,
        **life,
    )
    assert list(accumulator.accumulation_schedule) == [start, last]
    assert accumulator.knock_out_observation_schedule is None
    for explicit in ([], [datetime(2025, 1, 6, 16)]):
        changed = accumulator.replace(knock_out_observation_schedule=explicit)
        assert list(changed.knock_out_observation_schedule) == explicit
        assert list(changed.accumulation_schedule) == [start, last]
    observations = SnowballObservation.from_columns(
        [expiry], [110], knock_out_coupon_rates=[0]
    )
    terms = dict(
        initial_spot=100,
        knock_in_level=80,
        upper_strike=100,
        lower_strike=0,
        knock_in_observation=KnockInObservation.every_trading_day(clock),
        autocall_observations=observations,
        **life,
    )
    notes = [
        SnowballOption(maturity_coupon_rate=0.1, **terms),
        PhoenixOption(
            coupon_per_period=0.1,
            **dict(
                {
                    key: value
                    for key, value in terms.items()
                    if key != "autocall_observations"
                },
                knock_out_observations=[
                    KnockOutObservation(at, level)
                    for at, level in zip([expiry], [110], strict=True)
                ],
                coupon_observations=[
                    CouponObservation(at, level)
                    for at, level in zip([expiry], [0], strict=True)
                ],
            ),
        ),
        TernarySnowballOption(
            maturity_coupon_rate=0.1,
            minimum_coupon_rate=0.02,
            knock_in_level=80,
            knock_in_observation=KnockInObservation.every_trading_day(clock),
            autocall_observations=observations,
            **life,
        ),
    ]
    for note in notes:
        with subtests.test(note=type(note).__name__):
            assert list(note.knock_in_observation_schedule) == [start, last]
            expiry_only = note.replace(
                knock_in_observation=KnockInObservation.at_expiry(),
            )
            assert list(expiry_only.knock_in_observation_schedule) == [expiry]
            assert note.knock_in_observation_schedule.times == (start, last)
    binary = BinarySnowballOption(
        maturity_coupon_rate=0.1, autocall_observations=observations, **life
    )
    assert binary.knock_in_observation_schedule is None


def test_subday_time_bumps_converge_to_intraday_theta(subtests):
    class NanosecondDuration(timedelta):
        nanoseconds = 1

    option = EuropeanOption(
        option_type="call",
        strike=100,
        effective_time=time(2, 11),
        expiry_time=time(2, 13),
    )
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0,
            dividend_yield=0,
            volatility=0.2,
        ),
        spot_price=100,
        valuation_time=time(2, 12),
    )
    engine = AnalyticEuropeanEngine()
    exact = engine.price_with_greeks(option, context, "theta").require("theta")
    errors = [
        abs(
            numerical_greeks(
                engine,
                option,
                context,
                "theta",
                time_shift=timedelta(seconds=seconds),
            ).require("theta")
            - exact
        )
        for seconds in (60, 1)
    ]
    assert errors[1] < errors[0]
    assert errors[1] < abs(exact) * 1e-7
    for shift in (timedelta(), timedelta(microseconds=-1)):
        with subtests.test(shift=shift), pytest.raises(InvalidInputError):
            numerical_greeks(
                engine,
                option,
                context,
                "theta",
                time_shift=shift,
            )
    for shift in (True, 1, 0.001, NanosecondDuration(microseconds=1)):
        with subtests.test(shift=shift), pytest.raises(TypeError):
            numerical_greeks(
                engine,
                option,
                context,
                "theta",
                time_shift=shift,
            )


def test_time_inputs_reject_dates_timezones_and_lost_precision(subtests):
    class NanosecondTime(datetime):
        nanosecond = 1

    class HiddenTimezone(datetime):
        tzinfo = property(lambda self: None)

    for value in (
        date(2025, 1, 6),
        time(6, 9).replace(tzinfo=UTC),
        HiddenTimezone(2025, 1, 6, tzinfo=UTC),
        NanosecondTime(2025, 1, 6),
        True,
        1,
        "2025-01-06",
    ):
        for operation in (
            lambda value=value: market(value),
            lambda value=value: accumulator(effective_time=value),
            lambda value=value: RateTermStructure.flat(0.02, reference_time=value),
            lambda value=value: SnowballObservation.from_columns(
                [value], [110], knock_out_coupon_rates=[0]
            ),
            lambda value=value: ObservationSchedule.fixed_interval(
                observation_clock_time=clock_time(),
                start_time=value,
                end_time=time(7, 15),
                interval_days=1,
            ),
        ):
            with subtests.test(value=value), pytest.raises(TypeError):
                operation()
    assert TradingCalendar.weekdays().is_trading_day(date(2025, 1, 6))
    with pytest.raises(TypeError):
        TradingCalendar.weekdays().is_trading_day(time(6, 9))


def test_intraday_expiry_and_accrual_preserve_microseconds(subtests):
    start, expiry = time(6, 10, 123456), time(6, 15, 654321)
    context = market(start, 100).replace(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
        )
    )
    call = EuropeanOption(
        option_type="call", strike=100, effective_time=start, expiry_time=expiry
    )
    put = call.replace(option_type="put")
    years = (18000 + 0.530865) / (365 * 86400)
    engine = AnalyticEuropeanEngine()
    assert engine.price(call, context) - engine.price(put, context) == pytest.approx(
        100 * (math.exp(-0.02 * years) - math.exp(-0.05 * years)), rel=0, abs=1e-12
    )
    assert context.model_parameters.risk_free_curve.factor(
        start, expiry
    ) == pytest.approx(math.exp(-0.05 * years), rel=0, abs=1e-15)
    assert engine.price(call, market(expiry, 110)) == 10
    for at in (time(6, 15, 654323), time(6, 15, 654322)):
        with subtests.test(at=at), pytest.raises(InvalidInputError):
            engine.price(call, market(at))
    assert call.expiry_time.tzinfo is None
    assert call.expiry_time == expiry
    assert "effective_time" in inspect.signature(EuropeanOption).parameters
    with pytest.raises(TypeError):
        call.replace(expiry_date=expiry)
    with pytest.raises(InvalidInputError):
        call.replace(expiry_time=time(6, 9))
    assert call.expiry_time == expiry
