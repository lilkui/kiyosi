"""Caller-owned accrued state uses the requested valuation boundary."""

import copy
from datetime import datetime, time, timedelta

import pytest
from kiyosi import InvalidInputError
from kiyosi.instruments import Accumulator

START = datetime(2025, 1, 6)


def accumulator():
    return Accumulator(
        strike=100,
        knock_out_level=120,
        daily_quantity=1,
        acceleration_factor=2,
        effective_time=START,
        expiry_time=START + timedelta(days=2),
        observation_clock_time=time(),
        accumulated_quantity=1,
        knock_out_settled=False,
    )


def test_accumulator_partial_history_and_combined_replacement_preserve_values():
    original = accumulator()
    settled = original.replace(knock_out_settled=True)
    assert settled.accumulated_quantity == 1
    changed = original.replace(accumulated_quantity=3, daily_quantity=2)
    assert changed.knock_out_settled is False
    assert changed.accumulated_quantity == 3
    assert original.replace(accumulated_quantity=..., knock_out_settled=...) == original
    cleared = original.replace(accumulated_quantity=None)
    assert cleared.accumulated_quantity is None
    assert cleared.knock_out_settled is False
    assert original.replace(accumulated_quantity=0).accumulated_quantity == 0
    with pytest.raises(InvalidInputError):
        original.replace(accumulated_quantity=-1, knock_out_settled=True)
    assert original.accumulated_quantity == 1
    assert original.knock_out_settled is False
    for value in (original, settled, changed, cleared):
        assert copy.copy(value) == value
