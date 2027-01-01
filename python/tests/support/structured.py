from datetime import datetime, timedelta
from datetime import time as clock_time
from functools import cache

from kiyosi import instruments
from kiyosi.instruments import KnockInObservation
from kiyosi.market import (
    BlackScholesMertonParameters,
    PricingContext,
    TradingCalendar,
)
from quantlib_reference import structured


@cache
def references():
    return tuple(structured.rows())


def contract(row):
    inputs = row["inputs"]
    number = lambda key: float(inputs[key])
    common = {
        key: datetime.fromisoformat(inputs[key])
        for key in ("effective_time", "expiry_time")
    }
    if row["instrument"] == "Accumulator":
        return instruments.Accumulator(
            knock_out_settled=False,
            observation_clock_time=clock_time(),
            **common,
            **{
                key: number(key)
                for key in (
                    "strike",
                    "knock_out_level",
                    "daily_quantity",
                    "acceleration_factor",
                    "accumulated_quantity",
                )
            },
        )
    phoenix = row["instrument"] == "PhoenixOption"
    common.update(
        calendar=TradingCalendar.weekdays(),
        principal_redemption_ratio=number("principal_redemption_ratio"),
        barrier_state=inputs["history"],
    )
    if phoenix:
        common.update(
            knock_out_observations=[
                instruments.KnockOutObservation(
                    common["expiry_time"], number("knock_out_level")
                )
            ],
            coupon_observations=[
                instruments.CouponObservation(
                    common["expiry_time"], number("coupon_barrier_level")
                )
            ],
        )
    else:
        common["autocall_observations"] = instruments.SnowballObservation.from_columns(
            [common["expiry_time"]],
            [number("knock_out_level")],
            knock_out_coupon_rates=[number("coupon_rate")],
        )
    if row["instrument"] != "BinarySnowballOption":
        common.update(
            knock_in_level=number("knock_in_level"),
            knock_in_observation=(
                KnockInObservation.every_trading_day(clock_time())
                if inputs["knock_in_mode"] == "every_trading_day"
                else KnockInObservation.at_expiry()
            ),
        )
    if row["instrument"] in ("SnowballOption", "PhoenixOption"):
        common.update(
            {
                key: number(key)
                for key in ("initial_spot", "upper_strike", "lower_strike")
            }
        )
    if phoenix:
        common["coupon_per_period"] = number("coupon_per_period")
    else:
        common["maturity_coupon_rate"] = number("maturity_coupon_rate")
    if row["instrument"] == "TernarySnowballOption":
        common["minimum_coupon_rate"] = number("minimum_coupon_rate")
    return getattr(instruments, row["instrument"])(**common)


def market(row):
    inputs = row["inputs"]
    return PricingContext(
        model_parameters=BlackScholesMertonParameters(
            risk_free_rate=float(inputs["rate"]),
            dividend_yield=float(inputs["dividend"]),
            volatility=float(inputs["volatility"]),
        ),
        spot_price=float(inputs["spot"]),
        valuation_time=datetime.combine(
            datetime.fromisoformat(inputs["valuation"]), datetime.min.time()
        )
        + timedelta(hours=int(inputs["valuation_hour"])),
    )


def settings(row):
    inputs = row["inputs"]
    result = {"asset_step_count": int(inputs["asset_step_count"])}
    if row["engine"].startswith("FiniteDifference"):
        result.update(
            time_step_count=int(inputs["time_step_count"]),
            asset_upper_boundary=float(inputs["asset_upper_boundary"]),
            scheme=inputs["scheme"],
        )
    else:
        result["integration_standard_deviations"] = float(
            inputs["integration_standard_deviations"]
        )
    return result


def short_autocallables(*, binary_coupon):
    end = datetime(2025, 1, 13)
    times = [datetime(2025, 1, 3), datetime(2025, 1, 8), end]
    levels = [101, 100, 99]
    common = {
        "calendar": TradingCalendar.weekdays(),
        "effective_time": datetime(2025, 1, 1),
        "expiry_time": end,
        "barrier_state": "no_event",
    }
    calls = instruments.SnowballObservation.from_columns(
        times, levels, knock_out_coupon_rates=[0.08] * 3
    )
    yield (
        None,
        instruments.BinarySnowballOption(
            **common, maturity_coupon_rate=binary_coupon, autocall_observations=calls
        ),
    )
    for mode, observation in (
        ("at_expiry", KnockInObservation.at_expiry()),
        ("every_trading_day", KnockInObservation.every_trading_day(clock_time())),
    ):
        terms = dict(**common, knock_in_level=99, knock_in_observation=observation)
        strikes = {"initial_spot": 100, "upper_strike": 100, "lower_strike": 60}
        coupons = {"maturity_coupon_rate": 0.06, "autocall_observations": calls}
        yield mode, instruments.SnowballOption(**terms, **strikes, **coupons)
        yield (
            mode,
            instruments.TernarySnowballOption(
                **terms, **coupons, minimum_coupon_rate=0.02
            ),
        )
        yield (
            mode,
            instruments.PhoenixOption(
                **terms,
                **strikes,
                coupon_per_period=0.08,
                knock_out_observations=[
                    instruments.KnockOutObservation(at, level)
                    for at, level in zip(times, levels, strict=True)
                ],
                coupon_observations=[
                    instruments.CouponObservation(at, level)
                    for at, level in zip(times, [100, 99, 98], strict=True)
                ],
            ),
        )
