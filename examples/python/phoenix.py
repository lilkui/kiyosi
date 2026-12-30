"""构建凤凰票据并反解隐含票息率。"""

from datetime import datetime, time

from kiyosi.instruments import (
    KnockOutObservation,
    PhoenixOption,
)
from kiyosi.market import (
    BlackScholesMertonParameters,
    ObservationSchedule,
    PricingContext,
)
from kiyosi.pricing import FiniteDifferenceAutocallableEngine, implied_coupon

start, end = datetime(2025, 1, 2, 15), datetime(2025, 7, 2, 15)
times = ObservationSchedule.monthly(
    start_time=start,
    end_time=end,
    first_observation_month=1,
    observation_clock_time=time(15),
)

# 波动率使用交易时间，利率和连续股息率使用自然时间。
context = PricingContext(
    model_parameters=BlackScholesMertonParameters(
        risk_free_rate=0.02,
        dividend_yield=0,
        volatility=0.20,
        variance_time_convention="business",
        calendar=times.calendar,
    ),
    spot_price=100,
    valuation_time=start,
)
engine = FiniteDifferenceAutocallableEngine()

# 前两期正常观察票息和敲入，从第三期开始允许敲出。
standard = PhoenixOption.standard(
    coupon_per_period=0.01,
    initial_spot=100,
    knock_in_level=80,
    knock_out_level=103,
    coupon_barrier_level=90,
    lockout_periods=2,
    knock_in_observation_clock_time=time(15),
    autocall_times=times,
    effective_time=start,
    expiry_time=end,
)
# 工厂生成六次票息观察与四次敲出观察。
assert tuple(observation.time for observation in standard.coupon_observations) == tuple(
    times
)
assert (
    tuple(observation.time for observation in standard.knock_out_observations)
    == tuple(times)[2:]
)

# 敲出与派息使用独立的观察列表。4 月 15 日只观察敲出。
custom = standard.replace(
    knock_out_observations=[KnockOutObservation(datetime(2025, 4, 15, 15), 103)],
)
assert custom.coupon_observations == standard.coupon_observations
knock_out_time = custom.knock_out_observations[0].time
assert all(
    observation.time != knock_out_time for observation in custom.coupon_observations
)

# 首次敲出观察时，障碍为 103，此后每次敲出观察递减 1。
step_down = PhoenixOption.step_down(
    coupon_per_period=0.01,
    initial_spot=100,
    knock_in_level=80,
    initial_knock_out_level=103,
    knock_out_level_decrement=1,
    coupon_barrier_level=90,
    lockout_periods=2,
    knock_in_observation_clock_time=time(15),
    autocall_times=times,
    effective_time=start,
    expiry_time=end,
)

# FCN 每期无条件付息。若未敲出且到期严格低于 80，承担从 100 算起的跌幅。
# coupon_per_period=0.01 表示每期本金的 1%，不按天数折算。
fcn = PhoenixOption.fixed_coupon(
    coupon_per_period=0.01,
    initial_spot=100,
    expiry_knock_in_level=80,
    knock_out_level=103,
    autocall_times=times,
    effective_time=start,
    expiry_time=end,
)

# DCN 每期达到 85 才派息。前三期不敲出，最后一期止盈线降至 68。
# 若到期收在 [68, 85)，返还本金且当期不付息。低于 68 时承担全部跌幅。
dcn = PhoenixOption.dynamic_coupon(
    coupon_per_period=0.013,
    initial_spot=100,
    knock_out_level=100,
    final_knock_out_level=68,
    coupon_barrier_level=85,
    lockout_periods=3,
    autocall_times=times,
    effective_time=start,
    expiry_time=end,
)
assert dcn.knock_out_levels == (100, 100, 68)

# 价格以单位本金计，求解值为每期绝对票息率。
for name, note in (
    ("标准凤凰", standard),
    ("降敲凤凰", step_down),
    ("FCN", fcn),
    ("DCN", dcn),
):
    print(f"{name} 单位本金价格：{engine.price(note, context):.6f}")
    target = 1.0
    quote = implied_coupon(
        engine, note, context, target, lower_bound=0, upper_bound=0.5
    )
    quoted = note.with_coupon(**quote)
    coupon = quote["coupon_per_period"]
    repriced = engine.price(quoted, context)
    print(f"{name} 平价票息：{coupon:.4%}（每期），回代价格：{repriced:.8f}")
    assert abs(repriced - target) < 1e-7
