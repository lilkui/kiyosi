"""Validated immutable edits of option contracts."""

import inspect
from datetime import datetime
from datetime import time as clock_time

import pytest
from kiyosi import InvalidInputError
from kiyosi import instruments as i
from kiyosi.instruments import KnockInObservation
from kiyosi.market import ObservationSchedule, TradingCalendar
from support.assertions import assert_rejection

START, END = datetime(2025, 1, 1), datetime(2026, 1, 1)


VANILLA_AND_DIGITAL = (
    i.AmericanOption,
    i.EuropeanOption,
    i.CashOrNothingOption,
    i.AssetOrNothingOption,
)


def vanilla_and_digital_inputs():
    for factory in VANILLA_AND_DIGITAL:
        terms = {
            "option_type": "call",
            "strike": 100,
            "effective_time": START,
            "expiry_time": END,
        }
        if factory is i.CashOrNothingOption:
            terms["payout"] = 10
        yield factory, terms


def contract_inputs():
    yield from vanilla_and_digital_inputs()
    yield (
        i.BarrierOption,
        {
            "option_type": "call",
            "strike": 100,
            "effective_time": START,
            "expiry_time": END,
            "barrier_level": 120,
            "barrier_type": "up_and_out",
            "rebate": 0,
            "rebate_timing": "at_expiry",
            "observation_schedule": None,
            "touch_state": "untouched",
        },
    )
    yield (
        i.DoubleBarrierOption,
        {
            "option_type": "call",
            "strike": 100,
            "effective_time": START,
            "expiry_time": END,
            "lower_barrier": 80,
            "upper_barrier": 120,
            "barrier_type": "knock_out",
            "rebate": 0,
            "rebate_timing": "at_expiry",
            "observation_schedule": None,
            "touch_state": "untouched",
        },
    )
    yield (
        i.BinaryBarrierOption,
        {
            "payoff_type": "cash",
            "option_type": "call",
            "strike": 100,
            "effective_time": START,
            "expiry_time": END,
            "barrier_level": 120,
            "barrier_type": "up_and_out",
            "observation_schedule": None,
            "touch_state": "untouched",
            "payout": 10,
        },
    )
    yield (
        i.BinaryBarrierOption,
        {
            "payoff_type": "asset",
            "option_type": "call",
            "strike": 100,
            "effective_time": START,
            "expiry_time": END,
            "barrier_level": 120,
            "barrier_type": "up_and_out",
            "observation_schedule": None,
            "touch_state": "untouched",
        },
    )
    yield (
        i.TouchOption,
        {
            "payoff_type": "cash",
            "effective_time": START,
            "expiry_time": END,
            "barrier_level": 120,
            "barrier_type": "up_and_in",
            "settlement_timing": "at_expiry",
            "observation_schedule": None,
            "touch_state": "untouched",
            "payout": 10,
        },
    )
    yield (
        i.TouchOption,
        {
            "payoff_type": "asset",
            "effective_time": START,
            "expiry_time": END,
            "barrier_level": 120,
            "barrier_type": "up_and_in",
            "settlement_timing": "at_expiry",
            "observation_schedule": None,
            "touch_state": "untouched",
        },
    )
    yield (
        i.DoubleTouchOption,
        {
            "barrier_type": "knock_in",
            "effective_time": START,
            "expiry_time": END,
            "lower_barrier": 80,
            "upper_barrier": 120,
            "settlement_timing": "at_expiry",
            "observation_schedule": None,
            "touch_state": "untouched",
            "payout": 10,
        },
    )
    yield (
        i.Accumulator,
        {
            "knock_out_settled": False,
            "observation_clock_time": clock_time(),
            "option_type": "call",
            "strike": 100,
            "knock_out_level": 120,
            "daily_quantity": 1,
            "acceleration_factor": 2,
            "accumulated_quantity": 3,
            "effective_time": START,
            "expiry_time": END,
            "knock_out_observation_schedule": [END],
        },
    )
    yield (
        i.RangeAccrualOption,
        {
            "observation_clock_time": clock_time(),
            "notional": 1000,
            "annual_coupon_rate": 0.12,
            "lower_bound": 90,
            "upper_bound": 110,
            "effective_time": START,
            "expiry_time": END,
            "realized_hit_count": 1,
        },
    )
    yield (
        i.SnowballOption,
        {
            "calendar": TradingCalendar.weekdays(),
            "maturity_coupon_rate": 0.1,
            "initial_spot": 100,
            "knock_in_level": 80,
            "upper_strike": 100,
            "lower_strike": 0,
            "knock_in_observation": KnockInObservation.every_trading_day(clock_time()),
            "barrier_state": "no_event",
            "principal_redemption_ratio": 1,
            "effective_time": START,
            "expiry_time": END,
            "autocall_observations": [i.SnowballObservation(END, 110, coupon_rate=0)],
        },
    )
    yield (
        i.PhoenixOption,
        {
            "calendar": TradingCalendar.weekdays(),
            "coupon_per_period": 0.1,
            "initial_spot": 100,
            "knock_in_level": 80,
            "upper_strike": 100,
            "lower_strike": 0,
            "knock_in_observation": KnockInObservation.every_trading_day(clock_time()),
            "barrier_state": "no_event",
            "principal_redemption_ratio": 1,
            "effective_time": START,
            "expiry_time": END,
            "knock_out_observations": [
                i.KnockOutObservation(datetime(2025, 12, 31), 110),
                i.KnockOutObservation(END, 110),
            ],
            "coupon_observations": [
                i.CouponObservation(datetime(2025, 12, 31), 0),
                i.CouponObservation(END, 0),
            ],
        },
    )
    yield (
        i.BinarySnowballOption,
        {
            "calendar": TradingCalendar.weekdays(),
            "maturity_coupon_rate": 0.1,
            "barrier_state": "no_event",
            "principal_redemption_ratio": 1,
            "effective_time": START,
            "expiry_time": END,
            "autocall_observations": [i.SnowballObservation(END, 110, coupon_rate=0)],
        },
    )
    yield (
        i.TernarySnowballOption,
        {
            "calendar": TradingCalendar.weekdays(),
            "maturity_coupon_rate": 0.1,
            "minimum_coupon_rate": 0.02,
            "knock_in_level": 80,
            "knock_in_observation": KnockInObservation.every_trading_day(clock_time()),
            "barrier_state": "no_event",
            "principal_redemption_ratio": 1,
            "effective_time": START,
            "expiry_time": END,
            "autocall_observations": [i.SnowballObservation(END, 110, coupon_rate=0)],
        },
    )
    yield (
        i.GeometricAveragePriceOption,
        {
            "option_type": "call",
            "strike": 100,
            "effective_time": START,
            "averaging_start_time": START,
            "expiry_time": END,
            "realized_average": None,
        },
    )
    yield (
        i.ArithmeticAveragePriceOption,
        {
            "option_type": "call",
            "strike": 100,
            "effective_time": START,
            "averaging_start_time": START,
            "expiry_time": END,
            "realized_average": None,
        },
    )


def contracts():
    for factory, fields in contract_inputs():
        yield factory(**fields)


UPDATES = {
    "calendar": TradingCalendar.all_days(),
    "option_type": "put",
    "strike": 105,
    "effective_time": datetime(2025, 1, 2),
    "expiry_time": datetime(2026, 1, 2),
    "averaging_start_time": datetime(2025, 1, 2),
    "barrier_level": 125,
    "lower_barrier": 85,
    "upper_barrier": 125,
    "rebate": 5,
    "rebate_rate": 0.02,
    "annual_rebate_rate": 0.06,
    "rebate_timing": "at_hit",
    "settlement_timing": "at_hit",
    "touch_state": "touched",
    "payout": 15,
    "knock_out_level": 125,
    "daily_quantity": 2,
    "acceleration_factor": 3,
    "accumulated_quantity": 4,
    "knock_out_settled": None,
    "notional": 2000,
    "annual_coupon_rate": 0.15,
    "lower_bound": 85,
    "upper_bound": 115,
    "realized_hit_count": 2,
    "initial_spot": 110,
    "knock_in_level": 75,
    "upper_strike": 105,
    "lower_strike": 5,
    "knock_in_observation": KnockInObservation.at_expiry(),
    "observation_clock_time": clock_time(1, 2, 3, 456789),
    "barrier_state": None,
    "principal_redemption_ratio": 0.9,
    "autocall_observations": [i.SnowballObservation(END, 115, coupon_rate=0)],
    "maturity_coupon_rate": 0.15,
    "minimum_coupon_rate": 0.03,
    "coupon_rate": 0.15,
    "coupon_per_period": 0.02,
    "lockout_periods": 1,
    "realized_average": 105,
}
NULLABLE = {
    "observation_schedule",
    "touch_state",
    "barrier_state",
    "realized_hit_count",
    "accumulated_quantity",
    "knock_out_settled",
    "knock_out_observation_schedule",
}


def test_monitoring_schedules_round_trip_for_continuous_and_scheduled_contracts(
    subtests,
):
    times = (datetime(2025, 1, 4), END)
    for factory, fields in contract_inputs():
        if "touch_state" not in fields:
            continue
        with subtests.test(contract=factory.__name__):
            continuous = factory(
                **(
                    fields
                    | {"touch_state": None, "calendar": TradingCalendar.all_days()}
                )
            )
            assert continuous.observation_schedule is None
            assert (
                continuous.replace(observation_schedule=continuous.observation_schedule)
                == continuous
            )
            scheduled = continuous.replace(observation_schedule=times)
            schedule = scheduled.observation_schedule
            assert schedule.times == times
            assert scheduled.observation_times == times
            assert scheduled.observation_mode == "scheduled"
            assert scheduled.replace(observation_schedule=schedule) == scheduled
            assert (
                factory(
                    **fields
                    | {
                        "touch_state": None,
                        "observation_schedule": schedule,
                    }
                )
                == scheduled
            )
            assert scheduled.replace(observation_schedule=None) == continuous
            with pytest.raises(TypeError, match="observation_times"):
                factory(**fields, observation_times=times)
            with pytest.raises(TypeError, match="observation_times"):
                scheduled.replace(observation_times=times)


def test_raw_monitoring_times_use_the_replacement_contract_dates(subtests):
    start, end = datetime(2024, 12, 31), datetime(2026, 1, 2)
    for factory, fields in contract_inputs():
        for name in {
            "observation_schedule",
            "knock_out_observation_schedule",
        } & fields.keys():
            with subtests.test(contract=factory.__name__):
                original = factory(**fields)
                updated = original.replace(
                    effective_time=start, expiry_time=end, **{name: [start, end]}
                )
                assert getattr(updated, name).times == (start, end)
                with pytest.raises(InvalidInputError):
                    original.replace(**{name: [start, end]})


def test_every_field_replaces_without_mutating_omitted_terms_or_history(subtests):
    for original in contracts():
        factory = type(original)
        initial = {name: getattr(original, name) for name in original._STATE_FIELDS}
        with subtests.test(contract=type(original).__name__, operation="omission"):
            unchanged = original.replace()
            assert unchanged == original
            assert unchanged is not original
            forwarded = {
                name: field.default
                for name, field in inspect.signature(
                    original.replace
                ).parameters.items()
            }
            replay = original.replace(**forwarded)
            assert replay == original
            assert replay is not original
        for name in inspect.signature(original.replace).parameters:
            value = UPDATES.get(name)
            if name in {"observation_schedule", "knock_out_observation_schedule"}:
                value = ObservationSchedule(
                    times=[START if name == "knock_out_observation_schedule" else END],
                    start_time=original.effective_time,
                    end_time=original.expiry_time,
                    calendar=original.calendar,
                )
            if name == "knock_out_observations":
                value = [i.KnockOutObservation(END, 115)]
            if name == "coupon_observations":
                value = [i.CouponObservation(END, 0)]
            if name == "barrier_type":
                value = (
                    "knock_out"
                    if isinstance(original, i.DoubleTouchOption)
                    else "knock_in"
                    if isinstance(original, i.DoubleBarrierOption)
                    else "down_and_out"
                    if isinstance(original, i.TouchOption)
                    else "down_and_in"
                )
            with subtests.test(contract=type(original).__name__, field=name):
                updates = {name: value}
                if isinstance(original, (i.BinaryBarrierOption, i.TouchOption)):
                    if name == "payoff_type":
                        value = "asset" if original.payoff_type == "cash" else "cash"
                        updates = {
                            name: value,
                            "payout": None if value == "asset" else 10,
                        }
                    elif name == "payout" and original.payoff_type == "asset":
                        updates["payoff_type"] = "cash"
                if name == "effective_time" and isinstance(
                    original,
                    (i.GeometricAveragePriceOption, i.ArithmeticAveragePriceOption),
                ):
                    updates["averaging_start_time"] = value
                for field in (
                    "touch_state",
                    "barrier_state",
                    "realized_average",
                    "realized_hit_count",
                    "accumulated_quantity",
                    "knock_out_settled",
                ):
                    if hasattr(original, field):
                        updates.setdefault(field, getattr(original, field))
                changed = original.replace(**updates)
                assert getattr(changed, name) == (
                    tuple(value) if isinstance(value, list) else value
                )
                assert changed == factory(**(initial | updates))
                if name in NULLABLE:
                    assert (
                        getattr(original.replace(**updates | {name: None}), name)
                        is None
                    )
                assert original == factory(**initial)


@pytest.mark.parametrize("factory,terms", list(vanilla_and_digital_inputs()))
def test_vanilla_and_digital_replacements_own_their_terms(factory, terms):
    original = factory(**terms)
    changes = {
        "option_type": "put",
        "strike": 105,
        "effective_time": END,
        "expiry_time": datetime(2027, 1, 1),
    }
    updated = original.replace(**changes)
    assert_rejection(InvalidInputError, original.replace, strike=0)
    assert_rejection(
        InvalidInputError, original.replace, expiry_time=datetime(2024, 1, 1)
    )
    assert_rejection(TypeError, original.replace, option_type=1)
    assert_rejection(TypeError, original.replace, effective_time=START.date())
    if factory is i.CashOrNothingOption:
        assert_rejection(InvalidInputError, original.replace, payout=0)
    elif factory is i.AssetOrNothingOption:
        assert_rejection(TypeError, original.replace, payout=7)
    assert original == factory(**terms)
    del original
    assert updated == factory(**(terms | changes))
    assert updated.strike == 105


def test_settlement_replacements_roundtrip_and_switch_cash_and_asset(subtests):
    for asset in contracts():
        if (
            not isinstance(asset, (i.BinaryBarrierOption, i.TouchOption))
            or asset.payout is not None
        ):
            continue
        with subtests.test(contract=type(asset).__name__):
            assert asset.replace(payout=asset.payout) == asset
            cash = asset.replace(payoff_type="cash", payout=10)
            assert cash.payout == 10
            assert cash.payoff_type == "cash"
            assert cash.replace() == cash
            assert cash.replace(payoff_type="asset") == asset
            with pytest.raises(TypeError):
                cash.replace(payout=None)
            assert asset.payout is None
            with pytest.raises(InvalidInputError):
                asset.replace(payoff_type="cash", payout=-1)
            assert asset.payout is None
            assert cash.payout == 10


def test_validation_representation_errors_and_failure_state(subtests):
    for original in contracts():
        fields = inspect.signature(original.replace).parameters
        invalid = (
            "strike"
            if "strike" in fields
            else "payout"
            if "payout" in fields
            else "notional"
            if "notional" in fields
            else "initial_spot"
            if "initial_spot" in fields
            else "maturity_coupon_rate"
        )
        value = float("nan") if invalid == "maturity_coupon_rate" else -1
        updates = {invalid: value}
        if invalid == "payout" and isinstance(original, i.TouchOption):
            updates["payoff_type"] = "cash"
        with subtests.test(contract=type(original).__name__):
            with pytest.raises(InvalidInputError):
                original.replace(**updates)
            for field in fields:
                with subtests.test(field=field), pytest.raises(TypeError):
                    original.replace(
                        **{field: 1 if field == "knock_out_settled" else True}
                    )
                nullable_payout = field == "payout" and isinstance(
                    original, (i.BinaryBarrierOption, i.TouchOption)
                )
                if (
                    field not in NULLABLE
                    and field != "realized_average"
                    and not nullable_payout
                ):
                    error = (
                        InvalidInputError
                        if field == "observation_clock_time"
                        and isinstance(
                            original,
                            (
                                i.SnowballOption,
                                i.PhoenixOption,
                                i.TernarySnowballOption,
                            ),
                        )
                        else TypeError
                    )
                    with pytest.raises(error):
                        original.replace(**{field: None})
            with pytest.raises(TypeError):
                original.replace(unknown=1)
            with pytest.raises(TypeError):
                original.replace(1)


def test_monitoring_schedule_selects_mode_and_preserves_history_validation(subtests):
    for original in contracts():
        if not hasattr(original, "observation_mode"):
            continue
        with subtests.test(contract=type(original).__name__):
            scheduled = original.replace(
                observation_schedule=[END], touch_state=original.touch_state
            )
            assert original.replace(observation_schedule=[END]) == scheduled
            assert scheduled.touch_state == original.touch_state
            assert scheduled.observation_mode == "scheduled"
            assert scheduled.observation_times == (END,)
            assert scheduled.replace() == scheduled
            assert scheduled.replace(observation_schedule=...) == scheduled
            with pytest.raises(InvalidInputError):
                scheduled.replace(observation_schedule=[])
            assert scheduled.replace(observation_schedule=None) == original
            continuous = scheduled.replace(
                observation_schedule=None, touch_state=scheduled.touch_state
            )
            assert continuous == original
            assert continuous.observation_mode == "continuous"
            assert continuous.observation_times is None
            cleared = scheduled.replace(observation_schedule=None, touch_state=None)
            assert cleared.touch_state is None
            assert (
                scheduled.replace(touch_state=None).replace(observation_schedule=None)
                == cleared
            )
            assert scheduled.observation_times == ((END,))


def test_replaced_phoenix_observations_are_owned_and_coupon_is_periodic():
    note = next(value for value in contracts() if isinstance(value, i.PhoenixOption))
    records = [i.KnockOutObservation(END, 115)]
    changed = note.replace(
        knock_out_observations=records,
        coupon_per_period=0.02,
        barrier_state=note.barrier_state,
    )
    records.clear()
    assert changed.knock_out_levels == ((115,))
    assert changed.coupon_per_period == 0.02
    assert note.coupon_per_period == 0.1
    assert note.knock_out_levels == ((110, 110))
    with pytest.raises(TypeError):
        note.replace(coupon_rate=0.1, coupon_per_period=0.02)
