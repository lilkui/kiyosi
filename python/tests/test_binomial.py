"""CRR public contracts shared by the Rust implementation."""

import importlib
import math
import numbers
from datetime import datetime, timedelta
from functools import partial

import pytest
import QuantLib as ql
from kiyosi import (
    ComputationFailureError,
    InvalidInputError,
    RootNotBracketedError,
    UnsupportedOperationError,
)
from kiyosi.instruments import (
    AmericanOption,
    AssetOrNothingOption,
    CashOrNothingOption,
    EuropeanOption,
)
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
    RateTermStructure,
)
from kiyosi.pricing import (
    CoxRossRubinsteinDigitalEngine,
    CoxRossRubinsteinVanillaEngine,
    implied_volatility,
    numerical_greeks,
)
from support.assertions import assert_rejection

START, END = datetime(2025, 1, 1), datetime(2026, 1, 1)
GREEKS = (
    "delta",
    "gamma",
    "speed",
    "theta",
    "charm",
    "color",
    "vega",
    "volga",
    "vanna",
    "zomma",
    "rho",
    "dividend_rho",
)
VANILLA = (EuropeanOption, AmericanOption)
DIGITAL = (CashOrNothingOption, AssetOrNothingOption)


def test_binomial_batch_stops_at_contract_count_limit():
    put = contract(AmericanOption, "put")

    def instruments():
        for _ in range(1_048_577):
            yield put
        pytest.fail("read beyond the first contract exceeding the batch limit")

    with pytest.raises(InvalidInputError, match="contract batch exceeds"):
        CoxRossRubinsteinVanillaEngine().price_many(instruments(), market())


def test_vanilla_batch_matches_scalar_prices_and_preserves_input_order():
    engine = CoxRossRubinsteinVanillaEngine(step_count=192)
    snapshot = market()
    call = contract(EuropeanOption)
    put = contract(AmericanOption, "put")
    instruments = (put, call, put)
    expected = tuple(engine.price(option, snapshot) for option in instruments)
    assert engine.price_many(iter(instruments), snapshot) == expected
    assert engine.price_many((), snapshot) == ()
    with pytest.raises(UnsupportedOperationError):
        engine.price_many((call, contract(CashOrNothingOption)), snapshot)
    assert engine.price_many(instruments, snapshot) == expected


def test_deterministic_binomial_batch_matches_scalars_across_interleaved_expiries():
    middle = START + timedelta(days=180)
    curve = RateTermStructure(reference_time=START, times=[middle, END], factors=[1, 1])
    snapshot = market(rate=curve, dividend=0, sigma=0)
    engine = CoxRossRubinsteinVanillaEngine()
    put = contract(AmericanOption, "put").replace(strike=110)
    early = put.replace(expiry_time=middle, strike=105)
    terminal = put.replace(expiry_time=START, strike=102)
    call = contract(EuropeanOption).replace(strike=90)
    options = (put, early, terminal, call, put, early)
    assert engine.price_many(options, snapshot) == tuple(
        engine.price(option, snapshot) for option in options
    )


def test_banded_american_put_preserves_price_within_the_truncation_budget():
    put = AmericanOption(
        option_type="put", strike=100, effective_time=START, expiry_time=END
    )
    snapshot = market(spot=100, rate=0.05, dividend=0.02, sigma=0.2)
    engine = CoxRossRubinsteinVanillaEngine(step_count=4800)
    exact = engine.price(put, snapshot)
    for tolerance in (0.1, 1e-6):
        bounded = engine.replace(rollback_tolerance=tolerance).price(put, snapshot)
        assert exact - tolerance - 1e-9 <= bounded <= exact + 1e-9
    fine = engine.replace(step_count=20_000)
    with pytest.raises(InvalidInputError):
        fine.price(put, snapshot)
    configured = fine.replace(rollback_tolerance=1e-6)
    assert configured == CoxRossRubinsteinVanillaEngine(
        step_count=20_000, rollback_tolerance=1e-6
    )
    assert configured.replace(rollback_tolerance=None) == fine
    quote = configured.price(put, snapshot)
    assert implied_volatility(
        configured, put, snapshot, quote, lower_bound=0.15, upper_bound=0.25
    ) == pytest.approx(0.2, rel=0, abs=1e-8)
    assert quote == pytest.approx(
        engine.replace(step_count=10_000).price(put, snapshot), abs=1e-4
    )
    with pytest.raises(InvalidInputError, match="rollback_tolerance"):
        fine.replace(rollback_tolerance=0)
    with pytest.raises(TypeError):
        fine.replace(rollback_tolerance=True)


def contract(kind, direction="call", strike=100):
    terms = {
        "option_type": direction,
        "strike": strike,
        "effective_time": START,
        "expiry_time": END,
    }
    if kind is CashOrNothingOption:
        terms["payout"] = 10
    return kind(**terms)


def market(spot=100, rate=0.05, dividend=0.02, sigma=0.2, valuation=START):
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=rate, dividend_yield=dividend, volatility=sigma
        ),
        spot_price=spot,
        valuation_time=valuation,
    )


def engine_for(kind, steps=256):
    factory = (
        CoxRossRubinsteinVanillaEngine
        if kind in VANILLA
        else CoxRossRubinsteinDigitalEngine
    )
    return factory(step_count=steps)


def rollback(
    kind, direction, steps, spot=100, rate=0.05, dividend=0.02, sigma=0.2, strike=100
):
    """Compute independent CRR prices and node Greeks by explicit rollback.

    Parameters
    ----------
    kind : type or str
        Contract class or barrier activation choice used by the test.
    direction : {'call', 'put'} or None
        Terminal payoff direction; touch contracts have no strike direction.
    steps : int
        Positive CRR time-step count.
    spot : float, optional
        Underlying spot price.
    rate : float, optional
        Annual continuously compounded risk-free rate.
    dividend : float, optional
        Annual continuously compounded dividend yield.
    sigma : float, optional
        Annualized volatility in decimal units.
    strike : float, optional
        Exercise price.

    Returns
    -------
    tuple of float or None
        Price, node delta and node gamma; unavailable node Greeks are None.
    """
    up = math.exp(sigma / math.sqrt(steps))
    down = 1 / up
    probability = (math.exp((rate - dividend) / steps) - down) / (up - down)
    discount = math.exp(-rate / steps)
    sign = 1 if direction == "call" else -1
    values = []
    for node in range(steps + 1):
        terminal = spot * math.exp((2 * node - steps) * sigma / math.sqrt(steps))
        itm = sign * (terminal - strike) > 0
        values.append(
            (10 if kind is CashOrNothingOption else terminal) * itm
            if kind in DIGITAL
            else max(sign * (terminal - strike), 0)
        )
    first, second = [], []
    for level in range(steps, 0, -1):
        if level == 1:
            first = values[:2]
        if level == 2:
            second = values[:3]
        values = [
            discount * ((1 - probability) * values[n] + probability * values[n + 1])
            for n in range(level)
        ]
        if kind is AmericanOption:
            values = [
                max(
                    v,
                    sign
                    * (
                        spot * math.exp((2 * n - level + 1) * sigma / math.sqrt(steps))
                        - strike
                    ),
                )
                for n, v in enumerate(values)
            ]
    delta = (first[1] - first[0]) / (spot * (up - down))
    gamma = (
        None
        if steps == 1
        else (
            (second[2] - second[1]) / (spot * (up**2 - 1))
            - (second[1] - second[0]) / (spot * (1 - down**2))
        )
        / (spot * (up**2 - down**2) / 2)
    )
    return values[0], delta, gamma


def test_default_steps_and_european_price():
    option = EuropeanOption(
        option_type="call",
        strike=100,
        effective_time=datetime(2025, 1, 1),
        expiry_time=datetime(2026, 1, 1),
    )
    context = PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=0.05, dividend_yield=0.02, volatility=0.2
        ),
        spot_price=100,
        valuation_time=datetime(2025, 1, 1),
    )
    engine = CoxRossRubinsteinVanillaEngine()
    assert engine.step_count == 256
    assert engine.price(option, context) == CoxRossRubinsteinVanillaEngine(
        step_count=256
    ).price(option, context)
    assert engine.price(option, context) == pytest.approx(
        9.227005508154036, rel=0, abs=0.01
    )


def test_configuration_representation_and_domain_boundaries():
    @numbers.Integral.register
    class Index:
        def __index__(self):
            return 17

    for factory in (CoxRossRubinsteinVanillaEngine, CoxRossRubinsteinDigitalEngine):
        assert factory().step_count == 256
        assert factory(step_count=Index()).step_count == 17
        for count in (1, 1_000_000):
            engine = factory(step_count=count)
            assert engine.step_count == count
            with pytest.raises(AttributeError):
                engine.step_count = 5
        for count in (0, -1, 1_000_001):
            assert_rejection(InvalidInputError, factory, step_count=count)
        for count in (True, False, 1.0, 1.5, "1", None):
            with pytest.raises(TypeError):
                factory(step_count=count)
        for count in (2**31, -(2**31) - 1):
            with pytest.raises(OverflowError):
                factory(step_count=count)
        with pytest.raises(TypeError):
            factory(unknown=1)


@pytest.mark.parametrize("steps", (1, 2, 3, 17, 255, 256, 257))
@pytest.mark.parametrize("kind", (*VANILLA, *DIGITAL))
@pytest.mark.parametrize("direction", ("call", "put"))
def test_node_greeks_and_prices_match_explicit_rollback(steps, kind, direction):
    option = contract(kind, direction)
    engine = engine_for(kind, steps)
    expected = rollback(kind, direction, steps)
    result = engine.price_with_greeks(option, market(), ("delta", "gamma"))
    assert result.price == pytest.approx(expected[0], rel=0, abs=1e-10)
    assert result.delta == pytest.approx(expected[1], rel=0, abs=1e-10)
    if steps >= 2:
        assert result.gamma == pytest.approx(expected[2], rel=0, abs=1e-10)
        gamma_only = engine.price_with_greeks(option, market(), "gamma")
        assert result.gamma == gamma_only.gamma
        assert gamma_only.delta is None
    elif kind in VANILLA:
        assert result.gamma is not None
    else:
        assert result.gamma is None
    assert result.vega is None
    assert result.price == engine.price(option, market())


@pytest.mark.parametrize("kind", (*VANILLA, *DIGITAL))
def test_flat_rate_applicability_validation_order_and_failures(kind):
    curve = RateTermStructure(
        reference_time=START,
        times=[END, END + (END - START)],
        factors=[math.exp(-0.05), (math.exp(-0.05)) * 0.5],
    )
    engine, option = engine_for(kind), contract(kind)
    for valuation in (START, END):
        context = market(rate=curve, valuation=valuation)
        assert_rejection(UnsupportedOperationError, engine.price, option, context)
        assert_rejection(
            UnsupportedOperationError,
            engine.price_with_greeks,
            option,
            context,
            [],
        )
    for field in ("rate", "dividend"):
        context = market(**{field: curve})
        assert_rejection(UnsupportedOperationError, engine.price, option, context)
    flat = RateTermStructure.flat(rate=0.05, reference_time=START)
    assert engine.price(option, market(rate=flat)) == engine.price(option, market())
    for sigma, rate, dividend in (
        (1e-200, 0.05, 0.02),
        (50, 0.05, 0.02),
        (0.2, -1000, -1000),
    ):
        assert_rejection(
            ComputationFailureError,
            engine.price,
            option,
            market(sigma=sigma, rate=rate, dividend=dividend),
        )
    if kind in VANILLA:
        for shifts in (
            {"spot_shift": 0},
            {"volatility_shift": math.nan},
            {"rate_shift": -1},
            {"time_shift": timedelta(days=0)},
        ):
            assert_rejection(
                InvalidInputError,
                partial(numerical_greeks, engine),
                option,
                market(),
                "delta",
                **shifts,
            )
    for shifts in (
        {"spot_shift": True},
        {"time_shift": 1.5},
        {"time_shift": True},
        {"unknown": 1},
    ):
        with pytest.raises(TypeError):
            numerical_greeks(engine, option, market(), "delta", **shifts)
    with pytest.raises(TypeError):
        numerical_greeks(engine, option, market(), "delta", time_shift=2**31)
    mismatch = contract(CashOrNothingOption if kind in VANILLA else EuropeanOption)
    for operation, args in (
        (engine.price, (mismatch, market())),
        (engine.price_with_greeks, (mismatch, market(), "delta")),
        (
            partial(implied_volatility, lower_bound=0.0, upper_bound=4.0),
            (engine, mismatch, market(), 10),
        ),
    ):
        with pytest.raises(UnsupportedOperationError):
            operation(*args)


def test_digital_greek_availability():
    for kind in DIGITAL:
        for steps in (1, 2, 256):
            engine, option = engine_for(kind, steps), contract(kind)
            expected = engine.price_with_greeks(option, market(), greeks="all")
            for name in GREEKS:
                assert (getattr(expected, name) is not None) == (
                    name == "delta" or (name == "gamma" and steps >= 2)
                )
                selected = engine.price_with_greeks(
                    option,
                    market(),
                    name,
                )
                if getattr(expected, name) is not None:
                    assert getattr(selected, name) == pytest.approx(
                        getattr(expected, name), rel=0, abs=1e-12
                    )
                assert selected.price == expected.price
                if name not in ("delta", "gamma"):
                    assert selected.status(name) == "unsupported"


@pytest.mark.parametrize("kind", (*VANILLA, *DIGITAL))
@pytest.mark.parametrize("direction", ("call", "put"))
def test_implied_volatility_tree_bounds_failures_and_preserved_state(kind, direction):
    engine = engine_for(kind, 17)
    option, context = (
        contract(kind, direction),
        market(rate=0.15, dividend=0),
    )
    quote = engine.price(option, context)
    assert implied_volatility(
        engine, option, context, quote, upper_bound=0.4, lower_bound=0.0
    ) == pytest.approx(0.2, rel=0, abs=1e-6)
    assert_rejection(
        RootNotBracketedError,
        implied_volatility,
        engine,
        option,
        context,
        quote,
        upper_bound=0.01,
        lower_bound=0.0,
    )
    assert_rejection(
        RootNotBracketedError,
        implied_volatility,
        engine,
        option,
        context,
        -1,
        upper_bound=0.4,
        lower_bound=0.0,
    )
    assert_rejection(
        InvalidInputError,
        implied_volatility,
        engine,
        option,
        context,
        math.nan,
        lower_bound=0.0,
        upper_bound=4.0,
    )
    assert_rejection(
        InvalidInputError,
        implied_volatility,
        engine,
        option,
        context,
        quote,
        max_iterations=0,
        lower_bound=0.0,
        upper_bound=4.0,
    )
    assert engine.price(option, context) == quote
    assert engine.step_count == 17
    assert context.spot_price == 100
    assert context.model_parameters.volatility == 0.2


def test_deterministic_endpoints_and_extreme_tail_regression():
    for rate in (-3.2, 3.2):
        for kind in DIGITAL:
            for direction in ("call", "put"):
                pays = (direction == "call") == (rate > 0)
                expected = (
                    (10 * math.exp(-rate) if kind is CashOrNothingOption else 100)
                    if pays
                    else 0
                )
                assert engine_for(kind).price(
                    contract(kind, direction), market(rate=rate, dividend=0)
                ) == pytest.approx(expected, rel=0, abs=1e-9)
    context = market(spot=1e280, rate=0.04, dividend=0.01)
    option = contract(EuropeanOption, strike=1e280 * math.exp(8))
    expected = rollback(
        EuropeanOption,
        "call",
        2048,
        spot=1e280,
        rate=0.04,
        dividend=0.01,
        strike=option.strike,
    )[0]
    assert expected > 0
    assert engine_for(EuropeanOption, 2048).price(
        option, context
    ) / expected == pytest.approx(1, rel=0, abs=1e-9)


def test_quantlib_european_profile(subtests):
    oracle = importlib.import_module("quantlib_reference.oracle")
    oracle.require_version()
    profile = next(
        p
        for p in oracle.load_fixture("numerical_engines.json")["profiles"]
        if p["engine"] == "CoxRossRubinsteinVanillaEngine"
    )
    engine = CoxRossRubinsteinVanillaEngine(**profile["settings"])
    for scenario in oracle.load_fixture("scenarios.json")["scenarios"]:
        inputs = scenario["inputs"]
        option = EuropeanOption(
            option_type=inputs["option"],
            strike=inputs["strike"],
            effective_time=datetime.fromisoformat(inputs["effective_time"]),
            expiry_time=datetime.fromisoformat(inputs["expiry_time"]),
        )
        context = market(
            inputs["spot"],
            inputs["rate"],
            inputs["dividend"],
            inputs["volatility"],
            datetime.fromisoformat(inputs["valuation"]),
        )
        with ql.SavedSettings():
            reference, metadata = oracle.reference(inputs)
        if oracle.exclusions(inputs):
            # The numerical profile excludes wide-bump near-expiry stencils.
            reference = {
                name: value
                for name, value in reference.items()
                if name in ("price", "delta", "gamma")
            }
        names = sorted(reference.keys() - {"price"})
        result = engine.price_with_greeks(option, context, names)
        if "vega" in reference:
            vega = numerical_greeks(
                engine, option, context, "vega", **profile["shifts"]
            ).vega
        for name, expected in reference.items():
            budget = (
                profile["tolerances"]
                if name in ("price", "delta", "gamma")
                else profile["numerical_tolerances"]
            )
            with subtests.test(case=scenario["case_id"], measure=name):
                assert (
                    vega if name == "vega" else getattr(result, name)
                ) == pytest.approx(
                    expected,
                    rel=0,
                    abs=budget[name] + metadata[f"uncertainty_{name}"],
                )
