# 覆盖范围与排除项

[必测清单](required_cases.txt)包含 67 个用例，涉及 20 个引擎。5 个用例测量价格和 Greeks。欧式看涨、下敲出看涨和美式看跌各有一个使用 8 个 Kiyosi 工作线程的蒙特卡洛用例。

清单、用例和参考值的 ID 必须唯一且集合一致。参考值中的定价类别和输入须与用例一致。两个适配器共用合约与市场输入，各自读取数值参数。原生适配器与定价引擎负责校验合约。用例是否代表预期的金融场景由人工审阅。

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
