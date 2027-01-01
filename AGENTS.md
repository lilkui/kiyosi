# Repository Guidelines

## Project structure

Kiyosi is a derivatives pricing library with a standalone Rust core and a Python API.

- `crates/kiyosi/src/` holds instruments, pricing engines, market data, risk, and calendar logic. Put pricing algorithms here.
- `crates/kiyosi-python/src/` holds the PyO3 bindings. `python/src/kiyosi/` holds the Python API and `_native.pyi` stub.
- Integration suites live in `crates/kiyosi/tests/` and `python/tests/`. Python reference fixtures live in `python/tests/quantlib_reference/`.
- Runnable examples live in `examples/python/`. `benchmarks/quantlib/` holds adapters, reference data, and reproduction instructions.

## Build and development

Use Rust 1.85+ and Python 3.12+. Run commands from the repository root. Use a virtual environment for Python.

- Build the Rust core (the default workspace member) with `cargo build --locked`.
- `python -m pip install -e '.[test]'` builds the native extension with Maturin and installs the editable package with test dependencies. Rerun after changing Rust code used by Python.
- Exercise the installed Python API with `python examples/python/european_option.py`.

## Coding style

- Use four-space indentation, `snake_case` for modules and functions, and `PascalCase` for types.
- Run `cargo fmt --all --check` and `cargo clippy --workspace --all-targets --locked -- -D warnings`.
- Keep `_native.pyi` and Python exports in sync with public bindings.
- CI uses Ruff for Python linting and formatting, and ty for the package and typing fixtures. See [the CI workflow](.github/workflows/ci.yml) for exact checks.

## Documentation

- Describe current behavior in the present tense. Omit transitional language, including references to changes or continuity.
- Follow [RFC 1574](https://rust-lang.github.io/rfcs/1574-more-api-documentation-conventions.html) and the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/documentation.html) for Rust API docs.
- Write Python docstrings in [NumPy style](https://numpydoc.readthedocs.io/en/latest/format.html).

## Testing

Check existing coverage before adding a regression. Place it in the suite that owns the behavior. Use multiple suites only when each catches a different failure.

- The Rust core (`crates/kiyosi`) covers pricing and risk calculations, convergence, numerical edge cases, and domain rules such as validation, calendars, and settlement. Use it by default for broad parameter sweeps and numerical reference comparisons.
- In the PyO3 bindings (`crates/kiyosi-python`), use Rust unit tests for internals you can exercise directly, such as dispatch helpers.
- In `python/tests/`, test the installed API's imports, signatures, defaults, input conversion, exception mapping, engine dispatch, and return types and fields. Use small, representative end-to-end cases. For example, one Python pricing case checks that a grid setting reaches the engine, while Rust tests grid convergence. Numerical tests that need Python reference tools, such as live QuantLib comparisons, also belong here.

Name Rust `#[test]` functions for the behavior they verify. In Python, use `test_*.py` files and `test_*` functions. Use independent reference values and explicit tolerances for pricing regressions. Fix the seed in Monte Carlo tests.

| Suite | Command |
| --- | --- |
| Rust core | `cargo test --release --locked` |
| PyO3 binding unit tests | `cargo test -p kiyosi-python --lib --release --locked` |
| Python | `python -m pytest` |

CI checks benchmark case coverage with `unittest`.

## QuantLib benchmark maintenance

Use `benchmarks/quantlib/` only to compare native Kiyosi and QuantLib latency for the reviewed cases in `cases/` under the same accuracy thresholds. Expand the suite or CLI only for an explicit comparison need. Prioritize fixes for accuracy, timing fairness, or reproducibility, and avoid speculative hardening for hypothetical inputs or workflows outside those cases.

- Generate references and calibrate settings offline, treating checked-in files as fixed inputs. When changing a case, verify its references and document how to reproduce them in [methodology.md](benchmarks/quantlib/methodology.md).
- Limit case integrity checks to required case IDs, uniqueness, and matching reference families and inputs. Leave financial validation to pricing engines and native adapters, and numerical edge cases to the Rust core.
- Publish a latency ratio only when both adapters pass every applicable price and Greeks check across validation, adaptive batching, and timing, plus multi-seed Monte Carlo checks where applicable. Include reference uncertainty in each error budget.
- Preserve native timing, warmups, adaptive batches, and alternating paired samples. Record the raw samples, settings, build and machine details, and failures needed to reproduce and interpret results.
- After simplifying the runner, verify the full checked-in suite against the previous version. Limit benchmark tests to case integrity, adapter execution, accuracy checks, timing, and reporting.

## Commits

Use Conventional Commits.

## Agent skills

- Use local Markdown files for issues and specs. See `docs/agents/issue-tracker.md`.
- For triage, use the default label vocabulary in `docs/agents/triage-labels.md`.
- For domain docs, follow the single-context layout in `docs/agents/domain.md`.
