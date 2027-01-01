"""Shared numerical and domain-error assertions."""

from itertools import repeat

import pytest
from kiyosi import InvalidInputError


def assert_rejection(expected_error, operation, *args, **kwargs):
    with pytest.raises(expected_error) as error:
        operation(*args, **kwargs)
    assert type(error.value) is expected_error


def assert_decimal_equal(actual, expected, *, places=7):
    # Decimal-place budgets round the difference rather than setting a relative error.
    assert actual == expected or round(abs(actual - expected), places) == 0


def assert_strike_batch_limit(engine, option, context, limit, message):
    reached_limit = False

    def strikes():
        nonlocal reached_limit
        yield from repeat(100.0, limit)
        reached_limit = True
        yield 100.0
        pytest.fail("read past the first excess strike")

    with pytest.raises(InvalidInputError, match=message):
        engine.price_strikes(option, context, strikes=strikes())
    assert reached_limit, "rejected a batch within the limit"
