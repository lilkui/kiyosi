"""Shared FD model contracts through the public Python interface."""

from datetime import timedelta

import pytest
from kiyosi import InvalidInputError, pricing
from kiyosi.market import (
    LocalVolatilitySurface,
)
from test_local_volatility import START, context
from test_support_matrix import HESTON_ENGINES, terminal_cases


def representatives():
    found = set()
    for contract, names, _ in terminal_cases():
        for name in names:
            if (
                name.startswith("FiniteDifference")
                and name not in HESTON_ENGINES
                and name not in found
            ):
                found.add(name)
                yield contract, name


def test_fd_native_spot_controls_validate_per_request(subtests):
    local = context()
    for contract, name in representatives():
        factory = getattr(pricing, name)
        with subtests.test(engine=name):
            engine = factory()
            for invalid in (0, -0.001, float("nan"), float("inf")):
                with pytest.raises(InvalidInputError):
                    engine.price_with_greeks(
                        contract, local, "delta", spot_shift=invalid
                    )
            with pytest.raises(TypeError):
                engine.price_with_greeks(contract, local, "delta", spot_shift=True)
            with pytest.raises(TypeError):
                factory(spot_shift=0.001)


def test_active_products_reject_missing_surface_coverage_and_unstable_steps(subtests):
    short = context(
        LocalVolatilitySurface(
            times=[START, START + timedelta(days=2)],
            spots=[80, 120],
            values=[[0.2, 0.2], [0.2, 0.2]],
        )
    )
    for contract, name in representatives():
        with subtests.test(engine=name):
            with pytest.raises(InvalidInputError):
                getattr(pricing, name)().price(contract, short)
            with pytest.raises(InvalidInputError):
                getattr(pricing, name)(
                    asset_step_count=800,
                    time_step_count=1,
                    scheme="explicit_euler",
                ).price(contract, context())
