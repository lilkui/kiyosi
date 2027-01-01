#!/usr/bin/env python3
"""Compare native Kiyosi and QuantLib latency for the reviewed cases."""

import argparse
import datetime
import hashlib
import json
import math
import os
import platform
import re
import shlex
import statistics
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(ROOT / "tools"))
from _atomic_write import atomic_text_writer

BUILD = HERE / "build"
QUANTLIB = BUILD / "quantlib_bench"
BUILD_RECORD = BUILD / "quantlib_bench.build.json"
REPORT = BUILD / "report.json"
BACKENDS = ("kiyosi", "quantlib")
PAIRS = 15
TARGET_NS = 20_000_000
ERRORS = (RuntimeError, ValueError, OSError, KeyError, TypeError, OverflowError)


def write_json(path, data):
    with atomic_text_writer(path) as output:
        json.dump(data, output, indent=2, allow_nan=False)
        output.write("\n")


def entries(directory):
    rows = {}
    for path in sorted(directory.glob("*.json")):
        for row in json.loads(path.read_bytes())["cases"]:
            key = row["id"]
            if key in rows:
                raise ValueError(f"duplicate ID in {path}: {key}")
            rows[key] = row
    return rows


def suite():
    cases = entries(HERE / "cases")
    references = entries(HERE / "references")
    required = (HERE / "required_cases.txt").read_text().splitlines()
    if not required or len(required) != len(set(required)):
        raise ValueError("required case IDs must be nonempty and unique")
    for name, rows in (("cases", cases), ("references", references)):
        if set(required) != rows.keys():
            raise ValueError(
                f"{name} do not match required IDs: {set(required) ^ rows.keys()}"
            )
    for key, case in cases.items():
        source = references[key]["provenance"]
        if source["family"] != case["family"] or source["inputs"] != case["inputs"]:
            raise ValueError(f"reference family or inputs differ for {key}")
    return cases, references


def command(argv, *, timeout=None):
    """Run a command and return stdout with useful failure diagnostics."""
    try:
        result = subprocess.run(
            argv, cwd=ROOT, text=True, capture_output=True, check=True, timeout=timeout
        )
    except subprocess.TimeoutExpired as error:
        raise RuntimeError(
            f"{argv[0]} timed out after {error.timeout:g} seconds"
        ) from error
    except FileNotFoundError as error:
        raise RuntimeError(f"missing executable: {argv[0]}") from error
    except subprocess.CalledProcessError as error:
        raise RuntimeError(
            f"{' '.join(map(str, argv))}: {error.stderr.strip() or error.stdout.strip() or f'exit {error.returncode}'}"
        ) from error
    return result.stdout.strip()


def optional_command(argv):
    """Identify unavailable metadata explicitly."""
    try:
        return command(argv)
    except RuntimeError as error:
        return f"unavailable: {error}"


def source_state():
    return {
        "revision": optional_command(["git", "rev-parse", "HEAD"]),
        "dirty_state": optional_command(["git", "status", "--porcelain"]),
    }


def build_rust():
    argv = [
        "cargo",
        "build",
        "--release",
        "--locked",
        "-p",
        "kiyosi-quantlib-bench",
        "--bin",
        "quantlib_bench",
        "--message-format=json-render-diagnostics",
    ]
    for line in command(argv).splitlines():
        artifact = json.loads(line)
        if (
            artifact.get("executable")
            and artifact["target"]["name"] == "quantlib_bench"
        ):
            return Path(artifact["executable"]), argv
    raise RuntimeError("Cargo did not report the quantlib_bench executable")


def fingerprints(executables):
    result = {}
    for backend, path in executables.items():
        with path.open("rb") as file:
            digest = hashlib.file_digest(file, "sha256").hexdigest()
        result[backend] = {"path": str(path), "sha256": digest}
    return result


def build(source):
    config = shlex.split(os.getenv("QUANTLIB_CONFIG", "quantlib-config"))
    version = command([*config, "--version"])
    if version != "1.44":
        raise ValueError(f"QuantLib 1.44 required, found {version}")
    cxx = shlex.split(os.getenv("CXX", "c++"))
    cpp = [
        *cxx,
        "-std=c++17",
        *shlex.split(command([*config, "--cflags"])),
        *shlex.split(os.getenv("CXXFLAGS", "")),
        "-O3",
        "-DNDEBUG",
        str(HERE / "quantlib.cpp"),
        *shlex.split(command([*config, "--libs"])),
        "-o",
        str(QUANTLIB),
    ]
    rust, cargo = build_rust()
    command(cpp)
    record = {
        "source": source,
        "rust_command": cargo,
        "rustc": command(["rustc", "--version"]),
        "cargo": command(["cargo", "--version"]),
        "rustflags": os.getenv("RUSTFLAGS"),
        "cpp_command": cpp,
        "cxx_version": command([*cxx, "--version"]),
        "quantlib_config_version": version,
        "executables": fingerprints({"kiyosi": rust, "quantlib": QUANTLIB}),
    }
    write_json(BUILD_RECORD, record)
    return record


def adapters(report, no_build):
    record = (
        json.loads(BUILD_RECORD.read_bytes()) if no_build else build(report["source"])
    )
    report["build"] = record
    tools = {
        "kiyosi": Path(record["executables"]["kiyosi"]["path"]),
        "quantlib": QUANTLIB,
    }
    if fingerprints(tools) != record["executables"]:
        raise ValueError(
            "adapter differs from build record, rebuild without --no-build"
        )
    info = {
        name: json.loads(command([path, "--info"], timeout=120))
        for name, path in tools.items()
    }
    report["libraries"] = info
    if (
        info["kiyosi"]["library"] != "kiyosi"
        or info["quantlib"]["library"] != "QuantLib"
    ):
        raise ValueError("incorrect native adapter identity")
    if not info["kiyosi"].get("fd_greeks_single_rollback"):
        raise ValueError("Kiyosi adapter requires single-rollback FD Greeks")
    if info["quantlib"]["version"] != "1.44":
        raise ValueError("QuantLib 1.44 headers required")
    linkage = report["runtime_linkage"] = optional_command(["ldd", QUANTLIB])
    paths = report["quantlib_runtime_paths"] = []
    for path in re.findall(
        r"(?m)libQuantLib\S* => (.+?)(?: \(0x[\da-fA-F]+\))?$", linkage
    ):
        resolved = Path(path).resolve()
        paths.append(str(resolved))
        version = re.search(r"(?:QuantLib[-_]|\.so\.)(\d+\.\d+)", resolved.name)
        if version and version[1] != "1.44":
            raise ValueError(f"QuantLib 1.44 required, found {path}")
    return tools


def finite(value):
    return type(value) in (float, int) and math.isfinite(value)


def native(executable, case, backend, iterations, *, warmup, seed=None):
    profile = case["profiles"][backend]
    params = {
        **profile,
        **case["inputs"],
        "family": case["family"],
        "iterations": iterations,
    }
    if not warmup:
        params["skip_warmup"] = "true"
    if seed is not None:
        params["seed"] = seed
        if "calibration_seed" in profile:
            params["calibration_seed"] = (
                seed + case["mc_validation"]["calibration_seed_offset"]
            )
    batch = json.loads(
        command([executable, *(f"{k}={v}" for k, v in params.items())], timeout=120)
    )
    if not isinstance(batch, dict):
        raise TypeError(f"invalid batch for {backend}/{case['id']}")
    greeks = batch.get("greeks", {})
    if (
        not finite(batch["price"])
        or type(batch["iterations"]) is not int
        or batch["iterations"] != iterations
        or type(batch["elapsed_ns"]) is not int
        or batch["elapsed_ns"] <= 0
        or batch["warmup_iterations"] != (3 if warmup else 0)
        or not isinstance(greeks, dict)
        or greeks.keys() != case.get("greek_error_budgets", {}).keys()
        or not all(map(finite, greeks.values()))
    ):
        raise ValueError(f"invalid native batch for {backend}/{case['id']}: {batch}")
    return batch


def check_batch(data, batch, case, reference):
    """Record maximum absolute errors and check budgets including uncertainty."""
    budgets = {"price": case["error_budget"], **case.get("greek_error_budgets", {})}
    values = {"price": batch["price"], **batch.get("greeks", {})}
    for metric, budget in budgets.items():
        ref = reference if metric == "price" else reference["greeks"][metric]
        expected, uncertainty = ref["value"], ref["uncertainty"]
        if not (
            finite(expected)
            and finite(budget)
            and budget > 0
            and finite(uncertainty)
            and 0 <= uncertainty <= budget * 0.1
        ):
            raise ValueError(f"invalid reference or budget for {metric}")
        error = abs(values[metric] - expected)
        if not finite(error):
            raise ValueError(f"{metric} error overflow")
        worst = data["max_errors"]
        worst[metric] = max(error, worst.get(metric, 0))
        if error + uncertainty > budget:
            raise ValueError(
                f"{metric} error {error} + uncertainty {uncertainty} exceeds {budget}"
            )


def seed_ensemble(case, reference, executable, backend, ensemble):
    """Measure error and dispersion outside the timed batches."""
    policy = case["mc_validation"]
    seeds = policy["seeds"]
    timing_seed = policy["timing_seed"]
    profile = case["profiles"][backend]
    if (
        len(set(seeds)) != len(seeds)
        or len(seeds) < 16
        or timing_seed in seeds
        or profile["seed"] != timing_seed
    ):
        raise ValueError(
            "MC requires distinct validation seeds and a separate timing seed"
        )
    if "calibration_seed" in profile:
        offset = policy["calibration_seed_offset"]
        pricing = {*seeds, timing_seed}
        if profile["calibration_seed"] != timing_seed + offset or any(
            seed + offset in pricing for seed in pricing
        ):
            raise ValueError("MC calibration seeds must be separate from pricing seeds")
    prices = ensemble["prices"] = []
    for seed in seeds:
        try:
            sample = native(executable, case, backend, 1, warmup=False, seed=seed)
            prices.append(sample["price"])
        except ERRORS as error:
            raise ValueError(f"seed {seed}: {error}") from error
    errors = [price - reference["value"] for price in prices]
    maximum = max(map(abs, errors))
    rmse = (
        maximum * math.sqrt(statistics.mean((error / maximum) ** 2 for error in errors))
        if maximum
        else 0.0
    )
    bias = statistics.mean(errors)
    dispersion = statistics.stdev(errors)
    uncertainty = reference["uncertainty"]
    ensemble.update(
        rmse=rmse,
        signed_bias=bias,
        sample_stddev=dispersion,
        max_absolute_error=maximum,
        passed=(
            maximum + uncertainty <= case["error_budget"]
            and rmse + uncertainty <= policy["max_rmse"]
            and abs(bias) + uncertainty <= policy["max_abs_bias"]
            and dispersion <= policy["max_sample_stddev"]
        ),
    )


def measure(case, reference, tools, validate_only):
    result = {
        **case,
        "reference": {k: v for k, v in reference.items() if k != "provenance"},
        "backends": {},
        "status": "failed",
        "ratio": None,
    }

    def batch(backend, stage, iterations):
        data = result["backends"][backend]
        sample = native(
            tools[backend], case, backend, iterations, warmup=stage != "validation"
        )
        data[stage].append(sample)
        check_batch(data, sample, case, reference)
        return sample["elapsed_ns"]

    try:
        stage = "validation"
        for backend in BACKENDS:
            result["backends"][backend] = {
                "max_errors": {},
                "validation": [],
                "adaptation": [],
                "samples": [],
            }
            batch(backend, stage, 1)

        if case["family"].startswith("mc_"):
            stage = "seed_ensemble"
            for backend in BACKENDS:
                ensemble = result["backends"][backend][stage] = {}
                seed_ensemble(case, reference, tools[backend], backend, ensemble)
                if not ensemble["passed"]:
                    raise ValueError(
                        "Monte Carlo accuracy or dispersion exceeds limits"
                    )

        if not validate_only:
            stage = "adaptation"
            counts = {}
            for backend in BACKENDS:
                count = 1
                for _ in range(12):
                    elapsed = batch(backend, stage, count)
                    if elapsed >= TARGET_NS:
                        break
                    count = min(
                        1_000_000_000,
                        max(count + 1, math.ceil(count * TARGET_NS / elapsed * 1.1)),
                    )
                else:
                    raise ValueError("cannot adapt batch")
                counts[backend] = count

            stage = "samples"
            for index in range(PAIRS):
                for backend in BACKENDS if index % 2 == 0 else BACKENDS[::-1]:
                    batch(backend, stage, counts[backend])

            data = result["backends"]
            for backend in BACKENDS:
                samples = data[backend]["samples"]
                times = [s["elapsed_ns"] / s["iterations"] for s in samples]
                low, median, high = statistics.quantiles(times, n=4, method="inclusive")
                data[backend].update(median_ns=median, iqr_ns=high - low)
            result["ratio"] = (
                data["quantlib"]["median_ns"] / data["kiyosi"]["median_ns"]
            )
        result["status"] = "passed"
    except ERRORS as error:
        result["error"] = f"{backend}/{stage}: {error}"
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", action="append", help="select a case ID, repeatable")
    parser.add_argument(
        "--validate-only", action="store_true", help="check accuracy without timing"
    )
    parser.add_argument(
        "--no-build", action="store_true", help="use the recorded adapter build"
    )
    args = parser.parse_args(argv)
    start = time.monotonic()
    report = {
        "status": "failed",
        "cases": [],
        "utc": datetime.datetime.now(datetime.UTC).isoformat(),
        "source": source_state(),
        "machine": {
            "os": platform.platform(),
            "cpu": optional_command(["lscpu"]),
            "python": sys.version,
        },
        "protocol": {
            "validate_only": args.validate_only,
            "target_ns": TARGET_NS,
            "paired_samples": PAIRS,
            "order": "alternating, kiyosi first in pair 1",
            "warmup_iterations": 3,
        },
    }
    try:
        BUILD.mkdir(exist_ok=True)
        cases, references = suite()
        selected = dict.fromkeys(args.case or cases)
        if unknown := selected.keys() - cases.keys():
            raise ValueError(f"unknown case IDs: {sorted(unknown)}")
        tools = adapters(report, args.no_build)
        for key in selected:
            row = measure(cases[key], references[key], tools, args.validate_only)
            report["cases"].append(row)
        if fingerprints(tools) != report["build"]["executables"]:
            raise ValueError("native executables changed during the benchmark")
        if all(row["status"] == "passed" for row in report["cases"]):
            report["status"] = "passed"
    except ERRORS as error:
        report["error"] = str(error)
        for row in report["cases"]:
            row.update(status="failed", ratio=None)
        print(f"benchmark failed: {error}", file=sys.stderr)

    report["wall_seconds"] = time.monotonic() - start
    try:
        write_json(REPORT, report)
    except (OSError, ValueError) as error:
        print(f"cannot write {REPORT}: {error}", file=sys.stderr)
        return 1
    for row in report["cases"]:
        print(row["id"], row["status"], end=" ")
        if row["ratio"] is None:
            print(row.get("error", ""))
        else:
            k, q = (row["backends"][name]["median_ns"] / 1000 for name in BACKENDS)
            print(f"K {k:.3f} us  Q {q:.3f} us  Q/K {row['ratio']:.3f}")
    return 0 if report["status"] == "passed" else 1


if __name__ == "__main__":
    sys.exit(main())
