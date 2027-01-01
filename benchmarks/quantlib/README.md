# QuantLib 原生基准测试

基准测试采用相同的精度门限校验 Kiyosi Rust 和 QuantLib C++，并对通过门限的用例比较延迟。用例范围见[覆盖范围与排除项](coverage.md)，参考值和算法见[测试方法](methodology.md)。

## 环境要求

- Linux、Rust/Cargo、Python 3.12+（仅需标准库）。
- C++17 编译器与 Boost 头文件。
- 使用 `-O3 -DNDEBUG` 编译的 QuantLib C++ **1.44**，且可通过 `quantlib-config` 和运行时链接器找到。仅安装 Python 版 QuantLib 包无法满足要求。仅使用 Cargo 的库开发工作流不需要 QuantLib。
- 完整清单中的多线程蒙特卡洛用例需要至少 8 个可用逻辑 CPU。可用 CPU 不足时，可通过 `--case` 选择单工作线程用例。

## 运行方式

在仓库根目录下执行：

```sh
# 构建两个配套程序，校验精度，对全部用例计时并写入 report.json
python3 benchmarks/quantlib/run.py

# 聚焦单个用例；重复指定 --case 可选择多个用例
python3 benchmarks/quantlib/run.py --case european-bsm-atm-call --report /tmp/bsm.json

# 比较一次有限差分定价返回价格、Delta、Gamma 和 Theta 的延迟
python3 benchmarks/quantlib/run.py --case fd-bsm-american-put-greeks --report /tmp/fd-greeks.json

# 使用已有二进制文件校验精度，不计时
python3 benchmarks/quantlib/run.py --no-build --validate-only

# 在相同合约与路径数下对比 Kiyosi 使用 1 个和 8 个工作线程时的延迟
python3 benchmarks/quantlib/run.py --case mc-european-call --case mc-european-call-8-workers
```

若 QuantLib 安装在非标准路径：

```sh
QUANTLIB_CONFIG=/opt/quantlib-1.44/bin/quantlib-config \
LD_LIBRARY_PATH=/opt/quantlib-1.44/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH} \
python3 benchmarks/quantlib/run.py
```

| 选项 | 用途 |
| --- | --- |
| `--case ID` | 选择指定用例，可重复传入。未指定该选项时，即使使用自定义清单，也必须包含全部必测覆盖单元。 |
| `--cases PATH`, `--references PATH` | 加载 JSON 文件或目录，默认为运行脚本同级的 `cases/` 和 `references/`。使用部分清单时需配合 `--case`。 |
| `--no-build` | 复用 QuantLib 适配器。两个适配器的路径和指纹均与构建记录匹配时，脚本使用记录中的 Rust 适配器。否则，脚本使用 Cargo 目标目录下的 `release/quantlib_bench`。 |
| `--rust-executable PATH` | 与 `--no-build` 一起使用，指定已有的 Rust 适配器。默认构建模式使用 Cargo 报告的可执行文件路径。 |
| `--validate-only` | 校验所选用例的价格、请求的 Greeks 和蒙特卡洛种子集，跳过计时。 |
| `--target-ms MS` | 自适应计时批次的最短时长，默认为 `20`。 |
| `--report PATH` | JSON 报告输出路径，默认为 `benchmarks/quantlib/report.json`。 |
| `--quantlib-config`, `--cxx`, `--cxxflags` | 覆盖构建配置，也可通过 `QUANTLIB_CONFIG`、`CXX`、`CXXFLAGS` 设置。 |

有限差分 Greeks 用例要求 Rust 适配器声明支持单次网格回推。缺少该声明时，脚本将用例标为 `unsupported`，此时可构建支持该能力的适配器来运行该用例。

运行 `python3 benchmarks/quantlib/run.py --help` 查看全部选项。

## 解读结果

两端的每项指标都须满足 `abs(value - reference) + reference_uncertainty <= error_budget`。蒙特卡洛用例还根据验证种子集检查经验误差、偏差和离散度。

用例通过初始校验后才进入计时。初始校验、自适应批次或计时样本中任一指标未通过时，比值记为 `null`，命令以失败状态退出。原生定价批次的时限为 120 秒，超时记为该用例失败。各用例独立运行。

计时使用预先构造的合约、定价上下文、模型和引擎。脚本交替采集 15 组双后端样本，每个计时批次预热三次。适配器支持跳过预热时，初始校验和每个蒙特卡洛种子的校验各执行一次请求。计时包含后端实际执行的计算，例如 QuantLib 的敏感度和样本方差计算。

延迟比值为 `Q/K`，大于 1 表示 Kiyosi 延迟更低。JSON 报告记录原始样本、后端参数、参考值证据、覆盖范围、机器和构建信息。请在空闲机器上测量。结果仅适用于报告中的场景和参数。

`-greeks` 用例的计时和 `Q/K` 均以一次原生请求为单位，每次请求返回价格和整组 Greeks。对每个后端，报告在 `accuracy.greeks` 中记录各项 Greek 在校验批次中的最大误差、对应数值和通过状态。价格同样按最大误差记录，`accuracy.price_passed` 和 `accuracy.passed` 分别表示价格和整组指标是否通过。

报告的 `profiles.kiyosi.workers` 和 `profiles.quantlib.workers` 记录每个蒙特卡洛用例的工作线程配置。`-8-workers` 用例使用 8 个 Kiyosi 工作线程与 1 个 QuantLib 工作线程，其 `Q/K` 比值对应这两个配置。Kiyosi 的并行加速比为同一场景下 1 个工作线程与 8 个工作线程的 Kiyosi 中位延迟之比。

报告的 `source` 记录运行脚本时的检出版本和工作区状态，`build.source` 记录构建二进制文件时的版本和状态。构建记录与 QuantLib 可执行文件放在同一目录，文件名为可执行文件名加 `.build.json`。使用 `--no-build` 时，脚本校验二进制文件的指纹后保留构建记录。
脚本在报价前后校验两个适配器的指纹。若任一适配器在运行期间发生变化，脚本判定运行失败并丢弃计时结果。

## 测试与维护

覆盖范围与报告检查无需安装 QuantLib：

```sh
python3 -m unittest discover -s benchmarks/quantlib -p test_coverage.py
```

完整测试套件依赖两个原生程序。部分测试在默认配置下就需要原生二进制文件。设置 `KIYOSI_QUANTLIB_LIVE` 可启用更多 QuantLib 检查。

```sh
python3 benchmarks/quantlib/run.py --validate-only --case european-bsm-atm-call-greeks
KIYOSI_QUANTLIB_LIVE=1 python3 -m unittest discover -s benchmarks/quantlib -p 'test_*.py'
```

[quantlib.cpp](quantlib.cpp) 是 QuantLib 适配器。[Rust benchmark 包](rust/Cargo.toml)包含 Kiyosi 适配器 [quantlib_bench](rust/src/bin/quantlib_bench/main.rs) 和离线校准程序 [quantlib_bench_references](rust/src/bin/quantlib_bench_references.rs)，两者均调用 Kiyosi 定价引擎。

场景输入、误差预算与后端参数配置位于 `cases/*.json`。参考值、不确定度与来源信息位于 `references/*.json`。每条参考记录的 `provenance.family` 和 `provenance.inputs` 必须分别与用例的 `family` 和 `inputs` 一致，自定义清单也遵循此规则。离线收敛证据位于 `calibration/*.json` 和 `cases/heston.json` 的 `calibration` 字段。修改场景时，请遵循[参考值与校准流程](methodology.md#维护)。

比较 FD 调用策略与求解器精度时，基线程序须为 release 构建、支持 `upper=automatic`，且普通欧式与连续单障碍的均匀网格终端收益按节点取值：

```sh
python3 benchmarks/quantlib/compare_fd_accuracy.py --baseline-executable /path/to/reference-quantlib_bench
```

输出默认为 `calibration/fd_accuracy.json`；用 `--report` 指定复测文件。验收规则与校准探针见[有限差分说明](methodology.md#有限差分)。
