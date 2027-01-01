"""Independent product/model coverage required by the counterpart inventory."""

import math
from datetime import date

# Keep this inventory independent of cases/: deleting a scenario must expose a gap.
REQUIRED = []

GREEK_BUNDLES = {
    "european_bsm_greeks": ("delta", "gamma", "theta", "vega", "rho", "dividend_rho"),
    "fd_bsm_greeks": ("delta", "gamma", "theta"),
}
BSM_GREEK_INPUTS = {
    "option",
    "valuation",
    "expiry",
    "spot",
    "strike",
    "rate",
    "dividend",
    "volatility",
}
FD_GREEK_INPUTS = BSM_GREEK_INPUTS | {"product", "exercise"}
SHARED_INPUTS = FD_GREEK_INPUTS | {
    "activation", "averaging_start", "barrier", "barrier_type", "cash", "direction",
    "lower", "operation", "payoff", "payout", "rebate", "settlement",
    "initial_variance", "long_run_variance", "mean_reversion_speed", "vol_of_vol",
    "correlation", "surface_low", "surface_high", "surface_start_low",
    "surface_start_high", "surface_end_low", "surface_end_high",
}
GREEK_PROFILE_KEYS = {
    "european_bsm_greeks": {"kiyosi": set(), "quantlib": set()},
    "fd_bsm_greeks": {
        "kiyosi": {"space", "time", "scheme", "upper"},
        "quantlib": {"space", "time", "scheme", "domain", "damping"},
    },
}


def require(engine, family, product, *, model="bsm", exercise="european", **terms):
    """Declare one required semantic cell, independent of scenario IDs."""
    selector = {"product": product, "exercise": exercise, **terms}
    REQUIRED.append(
        {
            "id": f"{family}/" + "/".join(map(str, selector.values())),
            "engine": engine,
            "family": family,
            "model": model,
            "selector": selector,
        }
    )


require("AnalyticEuropeanEngine", "european_bsm", "vanilla")
require("AnalyticEuropeanEngine", "european_bsm_greeks", "vanilla")
for exercise in ("european", "american"):
    require(
        "FiniteDifferenceVanillaEngine", "fd_bsm_greeks", "vanilla", exercise=exercise
    )
for payout in ("cash", "asset"):
    require("AnalyticDigitalEngine", "digital_bsm", "digital", payout=payout)
require("AnalyticGeometricAveragePriceEngine", "geometric_asian_bsm", "geometric_asian")
require(
    "TurnbullWakemanArithmeticAveragePriceEngine",
    "arithmetic_asian_bsm",
    "arithmetic_asian",
)
require("AnalyticBarrierEngine", "single_barrier_bsm", "barrier")
for payout in ("cash", "asset"):
    require(
        "AnalyticBinaryBarrierEngine",
        "binary_barrier_bsm",
        "binary_barrier",
        payout=payout,
    )
    for activation, settlement in (("in", "hit"), ("in", "expiry"), ("out", "expiry")):
        require(
            "AnalyticBinaryBarrierEngine",
            "touch_bsm",
            "touch",
            payout=payout,
            activation=activation,
            settlement=settlement,
        )
require("AnalyticDoubleBarrierEngine", "double_barrier_bsm", "double_barrier")
for activation in ("in", "out"):
    require(
        "AnalyticDoubleTouchEngine",
        "double_touch_bsm",
        "double_touch",
        payout="cash",
        activation=activation,
        settlement="expiry",
    )
require("AnalyticHestonEuropeanEngine", "heston_analytic", "vanilla", model="heston")
require("QuadratureVanillaEngine", "quadrature_vanilla", "vanilla")
for payout in ("cash", "asset"):
    require("QuadratureDigitalEngine", "quadrature_digital", "digital", payout=payout)
for exercise in ("european", "american"):
    require(
        "CoxRossRubinsteinVanillaEngine", "crr_vanilla", "vanilla", exercise=exercise
    )
require("CoxRossRubinsteinBarrierEngine", "crr_barrier", "barrier")
for family, model in (("fd_bsm", "bsm"), ("fd_local_vol", "local_volatility")):
    for exercise in ("european", "american"):
        require(
            "FiniteDifferenceVanillaEngine",
            family,
            "vanilla",
            model=model,
            exercise=exercise,
        )
    for payout in ("cash", "asset"):
        require(
            "FiniteDifferenceDigitalEngine",
            family,
            "digital",
            model=model,
            payout=payout,
        )
        require(
            "FiniteDifferenceBinaryBarrierEngine",
            family,
            "binary_barrier",
            model=model,
            payout=payout,
        )
        for activation, settlement in (("out", "expiry"), ("in", "hit")):
            require(
                "FiniteDifferenceBinaryBarrierEngine",
                family,
                "touch",
                model=model,
                payout=payout,
                activation=activation,
                settlement=settlement,
            )
    require("FiniteDifferenceBarrierEngine", family, "barrier", model=model)
for exercise in ("european", "american"):
    require(
        "FiniteDifferenceHestonVanillaEngine",
        f"heston_fd_{exercise}",
        "vanilla",
        model="heston",
        exercise=exercise,
    )
    require(
        "MonteCarloVanillaEngine", f"mc_{exercise}_bsm", "vanilla", exercise=exercise
    )
require("MonteCarloBarrierEngine", "mc_barrier_bsm", "barrier")

# Implicit semantics follow the native adapters, not case ID spelling.
BARRIER_PRODUCTS = {
    "single_barrier_bsm": "barrier",
    "binary_barrier_bsm": "binary_barrier",
    "touch_bsm": "touch",
    "double_barrier_bsm": "double_barrier",
    "double_touch_bsm": "double_touch",
}
PRODUCTS = {
    **BARRIER_PRODUCTS,
    "european_bsm": "vanilla",
    "european_bsm_greeks": "vanilla",
    "digital_bsm": "digital",
    "geometric_asian_bsm": "geometric_asian",
    "arithmetic_asian_bsm": "arithmetic_asian",
    "quadrature_vanilla": "vanilla",
    "quadrature_digital": "digital",
    "crr_vanilla": "vanilla",
    "crr_barrier": "barrier",
    "heston_analytic": "vanilla",
    "heston_fd_european": "vanilla",
    "heston_fd_american": "vanilla",
    "mc_european_bsm": "vanilla",
    "mc_american_bsm": "vanilla",
    "mc_barrier_bsm": "barrier",
}


def finite_number(value):
    """Accept JSON numbers without bool-to-number coercion."""
    return type(value) is int or (type(value) is float and math.isfinite(value))


def positive_number(value):
    return finite_number(value) and value > 0


def validate_single_barrier_level(spot, barrier, direction):
    """Require an untouched barrier for both native prices and Decimal references."""
    if direction not in ("up", "down"):
        raise ValueError("direction must be up or down")
    touched = spot >= barrier if direction == "up" else spot <= barrier
    if touched:
        raise ValueError("barrier must be initially untouched")


def validate_double_barrier_levels(family, inputs):
    """Both native adapters require an interior strike even for a zero payoff."""
    lower, upper = inputs.get("lower"), inputs.get("upper")
    if not finite_number(lower) or not finite_number(upper) or not 0 < lower < upper:
        raise ValueError("invalid lower or upper barrier")
    fields = ("spot", "strike") if family == "double_barrier_bsm" else ("spot",)
    for field in fields:
        if not finite_number(inputs.get(field)) or not lower < inputs[field] < upper:
            raise ValueError(f"{field} must be between barriers")


def validate_barrier_terms(family, inputs):
    """Check the native barrier choices before pricing or counting a case."""
    if family not in BARRIER_PRODUCTS:
        raise ValueError("unsupported barrier reference family")
    if inputs.get("activation") not in ("in", "out"):
        raise ValueError("activation must be in or out")
    if family in ("binary_barrier_bsm", "touch_bsm"):
        if inputs.get("payoff") not in ("cash", "asset"):
            raise ValueError("payoff must be cash or asset")
    elif "payoff" in inputs:
        raise ValueError(f"{family} has no payoff selector")
    if family == "touch_bsm":
        allowed = ("hit", "expiry") if inputs["activation"] == "in" else ("expiry",)
        if inputs.get("settlement") not in allowed:
            raise ValueError("invalid touch settlement")
    elif "settlement" in inputs:
        raise ValueError(f"{family} has no settlement selector")


def fd_touch_settlement(activation, settlement):
    if (activation, settlement) not in (("in", "at_hit"), ("out", "at_expiry")):
        raise ValueError("FD touch settlement requires at_hit for in or at_expiry for out")
    return settlement.removeprefix("at_")


def valid_profile(family, inputs, profile):
    """Keep contract and market terms common to both native adapters."""
    if not isinstance(profile, dict) or not SHARED_INPUTS.isdisjoint(profile):
        return False
    # "upper" is a grid setting for finite differences and a double-barrier level.
    if family in ("double_barrier_bsm", "double_touch_bsm") and "upper" in profile:
        return False
    if family == "crr_vanilla" or (
        family in ("fd_bsm", "fd_local_vol", "fd_bsm_greeks")
        and inputs.get("product") == "vanilla"
    ):
        return inputs.get("exercise") in ("american", "european")
    return True


def matches(case, cell):
    """Match actual adapter semantics, including implicit European/expiry terms."""
    if any(case.get(key) != cell[key] for key in ("engine", "family", "model")):
        return False
    family = case["family"]
    inputs = case.get("inputs")
    profiles = case.get("profiles")
    if not isinstance(inputs, dict) or not isinstance(profiles, dict):
        return False
    if not positive_number(inputs.get("spot")) or not all(
        finite_number(inputs.get(key)) for key in ("rate", "dividend")
    ):
        return False
    if cell["selector"]["product"] not in ("touch", "double_touch") and (
        inputs.get("option") not in ("call", "put")
        or not positive_number(inputs.get("strike"))
    ):
        return False
    if cell["selector"].get("payout") == "cash":
        amount = "payout" if family in BARRIER_PRODUCTS else "cash"
        if not positive_number(inputs.get(amount)):
            return False
    if case["model"] == "bsm" and not positive_number(inputs.get("volatility")):
        return False
    if case["model"] == "heston":
        rho = inputs.get("correlation")
        if not finite_number(rho) or abs(rho) >= 1:
            return False
        for key in ("initial_variance", "long_run_variance", "mean_reversion_speed", "vol_of_vol"):
            if not positive_number(inputs.get(key)):
                return False
    if not all(
        valid_profile(family, inputs, profiles.get(backend))
        for backend in ("kiyosi", "quantlib")
    ):
        return False
    if family in GREEK_BUNDLES:
        budgets = case.get("greek_error_budgets")
        if not isinstance(budgets, dict) or set(budgets) != set(GREEK_BUNDLES[family]):
            return False
        required_inputs = (
            FD_GREEK_INPUTS if family == "fd_bsm_greeks" else BSM_GREEK_INPUTS
        )
        if not required_inputs <= inputs.keys():
            return False
        for backend, allowed_keys in GREEK_PROFILE_KEYS[family].items():
            if not profiles[backend].keys() <= allowed_keys:
                return False
    semantics = {
        "product": PRODUCTS.get(family),
        "exercise": "american"
        if family in ("heston_fd_american", "mc_american_bsm")
        else "european",
        "settlement": "expiry",
        **inputs,
    }
    if family == "double_touch_bsm":
        semantics["payout"] = "cash"
    if family in ("binary_barrier_bsm", "touch_bsm", "quadrature_digital"):
        semantics["payout"] = inputs.get("payoff")
    product = semantics["product"]
    direction = inputs.get("direction")
    if "barrier_type" in inputs:
        if family not in ("crr_barrier", "fd_bsm", "fd_local_vol"):
            return False
        if inputs["barrier_type"] not in ("up_in", "up_out", "down_in", "down_out"):
            return False
        direction, semantics["activation"] = inputs["barrier_type"].split("_")
    try:
        valuation = date.fromisoformat(inputs["valuation"])
        expiry = date.fromisoformat(inputs["expiry"])
        if (
            valuation.isoformat() != inputs["valuation"]
            or expiry.isoformat() != inputs["expiry"]
            or expiry <= valuation
        ):
            return False
        if product in BARRIER_PRODUCTS.values():
            if family.startswith("double_"):
                validate_double_barrier_levels(family, inputs)
            else:
                if not positive_number(inputs.get("barrier")):
                    return False
                validate_single_barrier_level(inputs["spot"], inputs["barrier"], direction)
        if family in ("fd_bsm", "fd_local_vol") and product == "touch":
            semantics["settlement"] = fd_touch_settlement(
                semantics.get("activation"), inputs.get("settlement")
            )
        elif family in BARRIER_PRODUCTS:
            validate_barrier_terms(family, inputs)
        elif family == "mc_barrier_bsm":
            validate_barrier_terms("single_barrier_bsm", inputs)
    except (KeyError, TypeError, ValueError):
        return False
    if family == "fd_local_vol":
        points = [
            inputs.get(key)
            for key in (
                "surface_start_low",
                "surface_start_high",
                "surface_end_low",
                "surface_end_high",
            )
        ]
        if (
            inputs.get("operation") != "price"
            or not positive_number(inputs.get("surface_low"))
            or not positive_number(inputs.get("surface_high"))
            or inputs["surface_low"] >= inputs["surface_high"]
            or not positive_number(profiles["quantlib"].get("mesher_vol"))
            or not all(map(positive_number, points))
            or len(set(points)) < 2
        ):
            return False
    if family in ("geometric_asian_bsm", "arithmetic_asian_bsm") and inputs.get(
        "averaging_start"
    ) != inputs.get("valuation"):
        return False
    if family == "arithmetic_asian_bsm":
        # Both native adapters exclude near-zero Levy denominators.
        carry = inputs["rate"] - inputs["dividend"]
        variance = inputs["volatility"] * inputs["volatility"]
        if (
            abs(carry) < 1e-6
            or abs(carry + variance) < 1e-6
            or abs(2 * carry + variance) < 1e-6
        ):
            return False
    return all(semantics.get(key) == value for key, value in cell["selector"].items())


def audit(cases):
    """Return each required cell and its matching scenario IDs."""
    return [
        {
            **cell,
            "cases": [case["id"] for case in cases.values() if matches(case, cell)],
        }
        for cell in REQUIRED
    ]
