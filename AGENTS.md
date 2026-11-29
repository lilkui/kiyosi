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

- Run the core suite with `cargo test --release --locked`.
- Run binding unit tests with `cargo test -p kiyosi-python --lib --release --locked`.
- Run the Python suite with `python -m pytest`.

Name Rust `#[test]` functions for the behavior they verify. Use `test_*.py` files and `test_*` functions in Python. Use independent reference values and explicit tolerances for pricing regressions, and fixed seeds for Monte Carlo tests. CI checks benchmark case coverage with `unittest`.

## Commits

Use Conventional Commits.

## Agent skills

- Use local Markdown files for issues and specs. See `docs/agents/issue-tracker.md`.
- For triage, use the default label vocabulary in `docs/agents/triage-labels.md`.
- For domain docs, follow the single-context layout in `docs/agents/domain.md`.
