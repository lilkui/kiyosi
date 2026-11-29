import inspect
from datetime import UTC, datetime, timedelta
from datetime import time as clock_time

import pytest
from kiyosi import InvalidInputError
from kiyosi.instruments import Accumulator
from kiyosi.market import (
    ObservationSchedule,
    TradingCalendar,
)
from support.assertions import assert_rejection
from test_accumulator import START

END = datetime(2025, 1, 6)


def contract(**changes):
    return Accumulator(
        observation_clock_time=clock_time(),
        **{
            "knock_out_settled": False,
            "strike": 100,
            "knock_out_level": 110,
            "daily_quantity": 1,
            "acceleration_factor": 2,
            "accumulated_quantity": 3,
            "effective_time": START,
            "expiry_time": END,
        }
        | changes,
    )


def test_explicit_knock_out_schedule_round_trips_without_freezing_daily_rule():
    start, end, later = (datetime(2025, 1, day) for day in (3, 4, 6))
    calendar = TradingCalendar.all_days()
    daily = contract(effective_time=start, expiry_time=end, calendar=calendar)
    extended = daily.replace(
        expiry_time=later,
        knock_out_observation_schedule=daily.knock_out_observation_schedule,
    )
    assert extended.knock_out_observation_schedule is None
    assert extended.accumulation_schedule.times == (
        start,
        end,
        datetime(2025, 1, 5),
        later,
    )

    weekdays = daily.replace(calendar=TradingCalendar.weekdays())
    schedule = daily.accumulation_schedule
    explicit = weekdays.replace(
        expiry_time=later, knock_out_observation_schedule=schedule
    )
    assert explicit.calendar == calendar
    assert explicit.knock_out_observation_schedule == schedule
    with pytest.raises(InvalidInputError):
        explicit.replace(expiry_time=start)
    assert explicit.knock_out_observation_schedule.times == (start, end)

    disabled = explicit.replace(knock_out_observation_schedule=[])
    assert disabled.knock_out_observation_schedule.times == ()
    assert disabled.knock_out_observation_schedule.calendar == calendar
    assert disabled.replace(knock_out_observation_schedule=None) == extended


def test_direction_dates_defaults_history_replacement_and_ownership(subtests):
    default = contract()
    assert default.option_type == "call"
    assert default.knock_out_observation_schedule is None
    assert default == contract(option_type="call", knock_out_observation_schedule=None)
    source = [START, END]
    option = contract(option_type="put", knock_out_observation_schedule=source)
    source.clear()
    assert option.knock_out_observation_schedule.times == (START, END)
    updated = option.replace(
        accumulated_quantity=0.25,
    )
    assert updated.option_type == "put"
    assert updated.knock_out_observation_schedule.times == (START, END)
    assert updated.accumulated_quantity == 0.25
    assert option.accumulated_quantity == 3
    assert (
        updated.replace(
            accumulated_quantity=3,
        )
        == option
    )
    assert default != contract(knock_out_observation_schedule=[])
    assert default != contract(option_type="put")
    assert "option_type='put'" in repr(option)
    assert "knock_out_observation_schedule=[datetime.date" in repr(option)
    assert "knock_out_observation_schedule=None" in repr(default)
    assert "knock_out_observation_schedule=[]" in repr(
        contract(knock_out_observation_schedule=[])
    )
    for field, value in (
        ("option_type", "call"),
        ("knock_out_observation_schedule", []),
    ):
        with subtests.test(field=field), pytest.raises(AttributeError):
            setattr(option, field, value)
    with pytest.raises(InvalidInputError):
        option.replace(
            accumulated_quantity=-1,
        )
    assert option.knock_out_observation_schedule.times == (START, END)
    signature = inspect.signature(Accumulator)
    assert signature.parameters["knock_out_observation_schedule"].default is None
    assert signature.parameters["option_type"].kind == inspect.Parameter.KEYWORD_ONLY
    schedule = ObservationSchedule.monthly(
        observation_clock_time=clock_time(),
        start_time=START,
        end_time=datetime(2025, 2, 3),
        first_observation_month=1,
        calendar=TradingCalendar.weekdays(),
    )
    assert (
        contract(
            expiry_time=datetime(2025, 2, 3),
            knock_out_observation_schedule=schedule,
        ).knock_out_observation_schedule
        == schedule
    )
    assert contract(
        knock_out_observation_schedule=iter([END])
    ).knock_out_observation_schedule.times == (END,)


def test_representation_and_explicit_schedule_validation(subtests):
    for value in (None, True, 1, [], object()):
        with subtests.test(direction=value), pytest.raises(TypeError):
            contract(option_type=value)
    for value in ("Call", "PUT", "decumulator", ""):
        with subtests.test(direction=value):
            assert_rejection(ValueError, contract, option_type=value)
    for value in (
        True,
        1,
        "2025-01-06",
        [None],
        [True],
        ["2025-01-06"],
        [datetime(2025, 1, 6, tzinfo=UTC)],
    ):
        with subtests.test(dates=value), pytest.raises(TypeError):
            contract(knock_out_observation_schedule=value)
    for value in (
        [END, END],
        [END, START],
        [START - timedelta(days=1)],
        [END + timedelta(days=1)],
    ):
        with subtests.test(dates=value), pytest.raises(InvalidInputError):
            contract(knock_out_observation_schedule=value)
