"""American least-squares Monte Carlo through the installed public API."""

import math
from functools import partial
from itertools import repeat

import pytest
from kiyosi import (
    ComputationFailureError,
    InvalidInputError,
    UnsupportedOperationError,
)
from kiyosi.instruments import AmericanOption, CashOrNothingOption
from kiyosi.market import (
    RateTermStructure,
)
from kiyosi.pricing import (
    CoxRossRubinsteinVanillaEngine,
    MonteCarloVanillaEngine,
    implied_volatility,
    numerical_greeks,
)
from support.assertions import assert_rejection
from test_binomial import END, START, market


def contract(direction="put", strike=100):
    return AmericanOption(
        option_type=direction, strike=strike, effective_time=START, expiry_time=END
    )


def test_american_strike_batch_stops_reading_at_workspace_limit():
    limit = 1 << 24

    def strikes():
        yield from repeat(100.0, limit + 1)
        pytest.fail("read past the first strike exceeding the workspace limit")

    with pytest.raises(InvalidInputError, match="strike batch workspace"):
        MonteCarloVanillaEngine().price_strikes(contract(), market(), strikes=strikes())


def test_validation_representations_and_failure_state():
    engine = MonteCarloVanillaEngine(path_count=127, step_count=6, seed=42)
    option, context = contract(), market()
    price = engine.price(option, context)
    for name in ("spot_shift", "volatility_shift", "rate_shift"):
        for value in (True, "1", object()):
            with pytest.raises(TypeError):
                numerical_greeks(engine, option, context, "delta", **{name: value})
        for value in (0, -1, math.inf, math.nan):
            assert_rejection(
                InvalidInputError,
                partial(numerical_greeks, engine),
                option,
                context,
                "delta",
                **{name: value},
            )
    for value in (True, 1.5, 2.0):
        with pytest.raises(TypeError):
            numerical_greeks(engine, option, context, "theta", time_shift=value)
    with pytest.raises(TypeError):
        numerical_greeks(engine, option, context, "theta", time_shift=2**31)
    curve = RateTermStructure(
        reference_time=START,
        times=[END, END + (END - START)],
        factors=[0.95, (0.95) * 0.5],
    )
    curved = context.replace(
        model_parameters=context.model_parameters.replace(risk_free_rate=curve)
    )
    assert_rejection(
        UnsupportedOperationError,
        engine.price_with_greeks,
        option,
        curved,
        [],
    )
    assert_rejection(ComputationFailureError, engine.price, option, market(sigma=1000))
    assert_rejection(
        ComputationFailureError,
        partial(numerical_greeks, engine),
        option,
        context,
        "rho",
        rate_shift=1000,
    )
    digital = CashOrNothingOption(
        option_type="call",
        strike=100,
        payout=1,
        effective_time=START,
        expiry_time=END,
    )
    with pytest.raises(UnsupportedOperationError):
        engine.price(digital, context)
    with pytest.raises(UnsupportedOperationError):
        engine.price_with_greeks(digital, context, "delta")
    with pytest.raises(UnsupportedOperationError):
        implied_volatility(
            engine, digital, context, 1, lower_bound=0.0, upper_bound=4.0
        )
    assert engine.price(option, context) == price
    assert context.model_parameters.volatility == 0.2
    with pytest.raises(AttributeError):
        engine.step_count = 2


@pytest.mark.parametrize("scale,seed", ((0.01, 1), (1, 7), (100, 42)))
def test_default_spot_greeks_converge_across_seeds_and_price_scales(scale, seed):
    reference = CoxRossRubinsteinVanillaEngine(step_count=3200).price_with_greeks(
        contract(), market(), ["delta", "gamma"]
    )
    option = contract(strike=100 * scale)
    context = market(spot=100 * scale)
    engine = MonteCarloVanillaEngine(seed=seed, max_active_workers=1)
    result = engine.price_with_greeks(option, context, ["delta", "gamma"])
    explicit = numerical_greeks(
        engine, option, context, ["delta", "gamma"], spot_shift=8 * scale
    )
    assert ((result.delta, result.gamma)) == ((explicit.delta, explicit.gamma))
    assert result.delta == pytest.approx(reference.delta, rel=0, abs=0.02)
    assert result.gamma * scale == pytest.approx(reference.gamma, rel=0, abs=0.004)


def test_out_of_sample_american_price_and_training_count_conversion():
    put = contract()
    snapshot = market(rate=0.05, dividend=0.02, sigma=0.2)
    reference = CoxRossRubinsteinVanillaEngine(step_count=2000).price(put, snapshot)
    engine = MonteCarloVanillaEngine(
        path_count=8192,
        step_count=32,
        seed=42,
        max_active_workers=1,
        antithetic=True,
    )
    price = engine.price_american_out_of_sample(put, snapshot, training_path_count=4096)
    assert price == pytest.approx(reference, rel=0, abs=0.25)
    with pytest.raises(TypeError):
        engine.price_american_out_of_sample(put, snapshot, training_path_count=True)
    with pytest.raises(InvalidInputError):
        engine.price_american_out_of_sample(put, snapshot, training_path_count=0)


def test_american_monte_carlo_strike_batch_preserves_iterable_order():
    snapshot = market(rate=0.05, dividend=0.02, sigma=0.25)
    strikes = (100, 70, 110, 100)
    engine = MonteCarloVanillaEngine(
        path_count=1025,
        step_count=32,
        seed=42,
        antithetic=True,
        max_active_workers=2,
    )
    put = contract()
    prices = engine.price_strikes(put, snapshot, strikes=iter(strikes))
    assert prices == tuple(engine.price(contract(strike=k), snapshot) for k in strikes)
    assert engine.price_strikes(put, snapshot, strikes=()) == ()
    with pytest.raises(InvalidInputError):
        engine.price_strikes(put, snapshot, strikes=(100, -1))
