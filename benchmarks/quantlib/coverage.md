# 覆盖范围与排除项

默认清单包含 67 个用例，涉及 20 个符合条件的引擎，覆盖 54 个必测语义单元。5 个用例测量价格和 Greeks，涵盖解析欧式、有限差分欧式和有限差分美式 3 类请求。欧式看涨、下敲出看涨和美式看跌各有一个蒙特卡洛用例使用 8 个 Kiyosi 工作线程。

[suite_coverage.py](suite_coverage.py) 独立于 `cases/` 维护必测的请求类型、引擎、模型和合约语义。报告的 `coverage.cells` 记录各单元匹配的用例 ID，以及两个原生适配器在 `--info` 注册表中的支持情况。

未指定 `--case` 时，默认清单和自定义清单都须覆盖全部必测单元。报告为每个缺失单元生成一行 `missing_coverage`。指定一个或多个 `--case ID` 时，聚焦模式（`coverage.mode = focused`）按所提供的清单报告覆盖情况，允许只覆盖部分单元。覆盖匹配以适配器的实际输入和隐含合约语义为准。非常数局部波动率单元要求使用非常数曲面。

Greeks 用例通过 `inputs` 为两个后端提供相同的合约条款和市场参数。解析欧式用例的后端 `profiles` 必须为空。有限差分用例在 `inputs` 中指定行权方式，各后端的 `profiles` 只接受对应的网格设置。

报告将未知 ID 或不支持的语义标为 `unsupported`，将构建、版本检查或动态库加载失败标为 `prerequisite_failed`。缺少参考值或后端响应格式错误也会使运行失败。未通过的用例比值均为 `null`。

## 排除的引擎

以下引擎在相同合约、模型与算法下，没有经过验证的 QuantLib 内置直接对应实现。仅价格相近、代理组合复制或自定义 QuantLib 产品引擎均不符合纳入条件。

| 引擎 | 排除原因 |
| --- | --- |
| BjerksundStenslandVanillaEngine | Kiyosi 使用 2002 版近似公式；QuantLib 使用 1993 版。 |
| AnalyticRangeAccrualEngine | QuantLib 的利率区间累计在合约与模型语义上不同。 |
| QuadratureBarrierEngine | 缺少经验证的对应内置数值积分引擎。 |
| QuadratureAccumulatorEngine, QuadratureAutocallableEngine | 缺少经验证的原生合约和引擎对应实现。 |
| CoxRossRubinsteinDigitalEngine | QuantLib 的二叉树香草引擎要求普通香草收益。 |
| FiniteDifferenceDoubleBarrierEngine, FiniteDifferenceDoubleTouchEngine | 缺少经验证的对应原生 BSM/局部波动率有限差分引擎。 |
| FiniteDifferenceAccumulatorEngine, FiniteDifferenceAutocallableEngine | 缺少经验证的原生合约和引擎对应实现。 |
| MonteCarloDigitalEngine | QuantLib 的美式首达数字期权不同于欧式到期数字期权。 |
| MonteCarloAsianEngine | 连续平均不同于 QuantLib 的离散定盘蒙特卡洛。 |
| MonteCarloAccumulatorEngine, MonteCarloAutocallableEngine | 缺少经验证的原生合约和引擎对应实现。 |

## 纳入基准测试的引擎限制

- 美式数值积分：QuantLib 的 QdFpAmerican 通过迭代求解行权边界定价，而非逆向积分延续价值。
- 有限差分二元障碍：在 BSM 与给定局部波动率下，覆盖到期结算的现金或资产二元障碍、到期结算的单不触碰及触碰即付的单触碰。到期结算的单触碰缺少经过验证的通用原生映射。
- 解析双障碍：仅限连续监控 BSM、零返还金且行权价严格位于上下障碍之间。双触碰仅匹配到期现金赔付；排除 KIKO/KOKI 混合触发与资产赔付双触碰。
- 蒙特卡洛障碍：仅限零返还金的连续监控单障碍。
- 亚式期权：仅限自估值日至到期日的新起算（unseasoned）连续平均、平坦利率且无历史样本。算术平均用例排除接近零的持有成本与奇异 Levy 分母；详见[测试方法](methodology.md#数字期权与亚式期权)。
- 障碍与触碰合约：仅限初始未触碰的连续监控合约，不含定期监控、历史记录或离散分红跳变。解析香草障碍的敲入返还金在到期支付，敲出返还金在触碰时支付。触碰即付的不触碰期权在业务上无实际合约意义。

Greeks 用例覆盖平坦 BSM 的三个解析欧式香草场景，以及有限差分欧式看涨和美式看跌。解析用例请求 Delta、Gamma、Theta、Vega、Rho 和 Dividend Rho。有限差分用例请求 Delta、Gamma 和 Theta。精度门限与延迟比值适用于所记录的用例与参数配置。
