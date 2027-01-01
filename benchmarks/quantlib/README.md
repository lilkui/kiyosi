# QuantLib 原生基准测试

在相同的精度门限下比较 Kiyosi Rust 和 QuantLib C++ 的原生定价延迟。固定清单包含 [67 个用例](required_cases.txt)。合约范围见[覆盖范围与排除项](coverage.md)，误差预算和参考值复现步骤见[测试方法](methodology.md)。

## 运行

使用 Linux、Rust 1.85+、Python 3.12+ 虚拟环境、C++17 编译器、Boost 头文件和以 `-O3 -DNDEBUG` 编译的 QuantLib C++ 1.44。确保 `quantlib-config` 在 PATH 中，动态链接器能载入 QuantLib。完整清单需要至少 8 个可用逻辑 CPU。Python 脚本仅使用标准库。

在仓库根目录执行以下命令。首次运行构建两个适配器。

```sh
# 校验精度并计时
python benchmarks/quantlib/run.py

# 只做精度校验，包含蒙特卡洛多种子检验
python benchmarks/quantlib/run.py --no-build --validate-only

# 选择一个或多个用例
python benchmarks/quantlib/run.py --no-build --case european-bsm-atm-call --case fd-bsm-american-put-greeks
```

非标准安装可设置 `QUANTLIB_CONFIG` 和 `LD_LIBRARY_PATH`。编译器和附加参数分别读取 `CXX` 与 `CXXFLAGS`。`--no-build` 复用构建记录中的程序，要求两个程序的路径和指纹与记录一致。修改原生代码后请重新构建。

## 读报告

每次运行将结果原子写入 `benchmarks/quantlib/build/report.json`，覆盖该路径的上次报告。请在空闲机器上单独运行。报告记录源码及构建版本、编译参数、机器信息、实际用例参数、参考值、原始样本与失败原因。

- 两端均须满足 `abs(value - reference) + uncertainty <= budget`。初始校验、批次调整和计时各自检查价格及全部请求的 Greeks。蒙特卡洛用例还须通过多种子检验。
- 初始校验和每个验证种子各执行一次请求。调整批次和正式采样时，原生程序先预热三次，再对预先构造的合约、模型和引擎计时。每个后端独立调整迭代次数，目标批次时长为 20 毫秒。单批超时为 120 秒。
- 正式计时采集 15 对样本，第一对先运行 Kiyosi，之后逐对交替顺序。用每批耗时除以迭代次数，统计中位数与四分位距。Greeks 用例每次请求同时返回价格和整组 Greeks。
- `ratio` 是 QuantLib 与 Kiyosi 的中位延迟之比，大于 1 表示 Kiyosi 延迟较低。`-8-workers` 比较 Kiyosi 八线程与 QuantLib 单线程。Kiyosi 自身的并行加速比需用配对用例的单线程中位延迟除以八线程中位延迟。
- 校验模式或用例失败时，`ratio` 为 `null`。用例失败不影响其他用例执行，任一失败使进程以非零状态退出。运行期间适配器文件发生变化时，整份报告的比值失效。

## 测试

```sh
# 检查清单、计时和报告，并用 Rust 适配器验证单工作线程请求
python -m unittest discover -s benchmarks/quantlib

# 在安装 QuantLib 的机器上检查两端全部用例
python benchmarks/quantlib/run.py --validate-only
```
