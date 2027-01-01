# Kiyosi

[![PyPI version](https://img.shields.io/pypi/v/kiyosi)](https://pypi.org/project/kiyosi/)
[![CI](https://github.com/lilkui/kiyosi/actions/workflows/ci.yml/badge.svg)](https://github.com/lilkui/kiyosi/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](https://github.com/lilkui/kiyosi/blob/main/LICENSE.txt)

**简体中文** | [English](https://github.com/lilkui/kiyosi/blob/main/README.en.md) · [在线文档](https://lilkui.github.io/kiyosi/)

Kiyosi 是一个衍生品定价库，核心引擎用 Rust 编写，并提供 Python API。

## 特性

- **产品覆盖**：支持香草、数字、障碍、亚式期权，以及雪球、凤凰、累购累沽和区间累计等结构化产品。
- **定价模型**：支持 Black–Scholes–Merton（BSM）、局部波动率和 Heston 模型。
- **定价引擎**：提供解析解、数值积分、二叉树、有限差分及蒙特卡洛等方法，可在兼容引擎之间切换。
- **风险分析**：支持希腊值计算、隐含波动率反解，以及雪球和凤凰的隐含票息反解。
- **场外估值**：提供上交所交易日历、交易时间波动率惯例、观察日程生成及存续期历史状态估值。
- **批量计算**：支持多行权价和多合约定价，以及有限差分网格复用和价格曲面求解。
- **并行计算**：耗时调用释放 GIL，支持 Python 多线程并发及并行蒙特卡洛模拟。
- **Python API**：提供类型注解，不可变对象可通过 `.replace(...)` 更新参数。

## 安装

**要求：** Python ≥ 3.12

通过 PyPI 安装（推荐，提供 Linux x86_64 glibc 与 Windows x86_64 预编译 wheel）：

```bash
pip install kiyosi
```

在其他平台（如 macOS、Linux ARM64）安装或从源码构建时，需先安装 **Rust ≥ 1.85** 和本机编译工具链：

```bash
git clone https://github.com/lilkui/kiyosi.git
cd kiyosi
pip install .
```

Rust 用户也可直接从本仓库引入独立的 Rust 核心库 [`crates/kiyosi/`](https://github.com/lilkui/kiyosi/tree/main/crates/kiyosi)（需要 **Rust ≥ 1.85**，不依赖 Python）。

## 快速上手

公开 API 分为三个子模块：`kiyosi.instruments`（合约定义）、`kiyosi.market`（市场参数、利率曲线、交易日历与观察日程）和 `kiyosi.pricing`（定价引擎与反解器）。

使用 BSM 解析引擎为欧式看涨期权定价，计算希腊值，并反解隐含波动率：

```python
from datetime import datetime

from kiyosi.instruments import EuropeanOption
from kiyosi.market import BlackScholesMertonParameters, PricingContext
from kiyosi.pricing import AnalyticEuropeanEngine, implied_volatility

start, end = datetime(2025, 1, 1), datetime(2026, 1, 1)
option = EuropeanOption(
    option_type="call",
    strike=100.0,
    effective_time=start,
    expiry_time=end,
)
context = PricingContext(
    model_parameters=BlackScholesMertonParameters(
        risk_free_rate=0.05,
        dividend_yield=0.02,
        volatility=0.20,
    ),
    spot_price=100.0,
    valuation_time=start,
)
engine = AnalyticEuropeanEngine()
result = engine.price_with_greeks(option, context, greeks=["delta", "gamma", "theta"])
price = result.price
sigma = implied_volatility(
    engine, option, context, observed_price=price, lower_bound=0.1, upper_bound=0.3
)
print(f"Price: {price:.6f}")  # Price: 9.227006
print(f"Delta: {result.require('delta'):.6f}")  # Delta: 0.586851
print(f"Gamma: {result.require('gamma'):.6f}")  # Gamma: 0.018951
print(f"Theta: {result.require('theta'):.6f}")  # Theta: -5.089319
print(f"Implied volatility: {sigma:.2%}")  # Implied volatility: 20.00%
```

<details>
<summary>示例：标准雪球定价与平价票息反解</summary>

结合上交所交易日历与交易时间波动率，为标准雪球定价并反解平价票息：

```python
from datetime import datetime, time

from kiyosi.instruments import SnowballOption
from kiyosi.market import (
    BlackScholesMertonParameters,
    ObservationSchedule,
    PricingContext,
    TradingCalendar,
)
from kiyosi.pricing import FiniteDifferenceAutocallableEngine, implied_coupon

start, end = datetime(2025, 1, 2, 15), datetime(2026, 1, 5, 15)
calendar = TradingCalendar.sse()
schedule = ObservationSchedule.monthly(
    start_time=start,
    end_time=end,
    first_observation_month=1,
    observation_clock_time=time(15),
    calendar=calendar,
)
note = SnowballOption.standard(
    coupon_rate=0.12,
    initial_spot=100.0,
    knock_in_level=80.0,
    knock_out_level=103.0,
    autocall_times=schedule,
    knock_in_observation_clock_time=time(15),
    effective_time=start,
    expiry_time=end,
)
context = PricingContext(
    model_parameters=BlackScholesMertonParameters(
        risk_free_rate=0.02,
        dividend_yield=0.0,
        volatility=0.20,
        variance_time_convention="business",
        calendar=calendar,
    ),
    spot_price=100.0,
    valuation_time=start,
)
engine = FiniteDifferenceAutocallableEngine()
unit_price = engine.price(note, context)
quote = implied_coupon(
    engine, note, context, observed_price=1.0, quote_convention="shift_maturity_coupon"
)
quoted_note = note.with_coupon(**quote)
repriced = engine.price(quoted_note, context)
print(f"Unit price: {unit_price:.6f}")  # Unit price: 0.989426
print(f"Par annual coupon: {quote['first_observation_coupon']:.2%}")  # Par annual coupon: 15.82%
print(f"Repriced unit price: {repriced:.6f}")  # Repriced unit price: 1.000000
```

</details>

更多示例见 [`examples/python/`](https://github.com/lilkui/kiyosi/tree/main/examples/python)。

## 支持的产品与算法

| 金融产品 | BSM | 局部波动率 | Heston |
| --- | --- | --- | --- |
| 欧式香草期权 | 解析解、数值积分、二叉树、有限差分、蒙特卡洛模拟 | 有限差分 | 解析解、有限差分 |
| 美式香草期权 | Bjerksund–Stensland 2002 近似、数值积分、二叉树、有限差分、最小二乘蒙特卡洛模拟 | 有限差分 | 有限差分 |
| 数字期权 | 解析解、数值积分、二叉树、有限差分、蒙特卡洛模拟 | 有限差分 | — |
| 几何平均亚式期权 | 解析解（连续平均）、蒙特卡洛模拟 | — | — |
| 算术平均亚式期权 | Turnbull–Wakeman 连续平均近似、蒙特卡洛模拟 | — | — |
| 单障碍期权 | 解析解、数值积分、二叉树、有限差分、蒙特卡洛模拟 | 有限差分 | — |
| 双障碍期权 | 解析解（级数）、有限差分、蒙特卡洛模拟 | 有限差分 | — |
| 二元障碍、单触碰与单不触碰期权 | 解析解、有限差分 | 有限差分 | — |
| 双触碰与双不触碰期权 | 解析解（级数）、有限差分 | 有限差分 | — |
| 雪球、二元雪球、三元雪球 | 数值积分、有限差分、蒙特卡洛模拟 | 有限差分 | — |
| 凤凰结构 | 数值积分、有限差分、蒙特卡洛模拟 | 有限差分 | — |
| 累购、累沽 | 数值积分、有限差分、蒙特卡洛模拟 | 有限差分 | — |
| 区间累计 | 解析解（区间概率求和） | — | — |

## 基准测试

在相同精度门限下，对比 Kiyosi（Rust）与 QuantLib 1.44（C++ `-O3 -DNDEBUG`）的原生计算延迟。结果见 [Kiyosi 与 QuantLib 性能对比报告](https://lilkui.github.io/kiyosi/reports/quantlib-benchmark.html)，本地复现见 [`benchmarks/quantlib/`](https://github.com/lilkui/kiyosi/tree/main/benchmarks/quantlib)。

## 免责声明

本项目仅供研究与学习，用于生产环境前请自行验证。本库的公开 API 不保证稳定。

## 许可证

[MIT](https://github.com/lilkui/kiyosi/blob/main/LICENSE.txt)
