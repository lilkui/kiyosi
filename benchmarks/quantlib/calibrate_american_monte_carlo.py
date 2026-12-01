"""Record LSM pricing-path, exercise-grid and calibration-path refinements."""

import copy
import json
import statistics
import time

from calibrate_numerical import NUMERICAL_REFERENCE, load_american_evidence
from run import (
    HERE,
    accuracy,
    command,
    executable_fingerprints,
    executable_fingerprints_changed,
    load_entries,
    match_build_evidence,
    native,
    prebuilt_rust_executable,
    read_build_evidence,
    seed_ensemble,
    write_report,
)


def main():
    started = time.monotonic()
    case = load_entries(HERE / "cases/american_monte_carlo.json")["mc-american-put"]
    reference = load_entries(HERE / "references/american_monte_carlo.json")[case["id"]]
    american = load_american_evidence(HERE)
    reference["value"] = american["quantlib_first_order_time_extrapolation"]
    reference["provenance"]["source"] = NUMERICAL_REFERENCE
    reference["provenance"]["evidence"] = american
    quantlib = HERE / "build/quantlib_bench"
    evidence = read_build_evidence(quantlib)
    executables = {
        "kiyosi": prebuilt_rust_executable(evidence, quantlib_executable=quantlib),
        "quantlib": quantlib,
    }
    fingerprints = executable_fingerprints(executables)
    document = {
        "schema_version": 1,
        "protocol": "methodology.md#american-least-squares-monte-carlo; limits and seeds declared before outputs",
        "build_evidence": match_build_evidence(evidence, fingerprints),
        "libraries": {
            backend: json.loads(command([str(binary), "--info"]))
            for backend, binary in executables.items()
        },
        "reference": {key: reference[key] for key in ("value", "uncertainty")},
        "error_budget": case["error_budget"],
        "mc_validation": case["mc_validation"],
        "experiments": [],
        "development_timing": "Potentially contended by concurrent calibration; final suite measures quiet timing",
    }
    for backend, executable in executables.items():
        profiles = [
            ("baseline", {}),
            ("pricing_paths", {"path_count": 131072, "step_count": 50}),
            ("coarser_exercise", {"path_count": 131072, "step_count": 25}),
            ("finer_exercise", {"path_count": 131072, "step_count": 100}),
        ]
        if backend == "quantlib":
            profiles.append(
                (
                    "calibration_paths",
                    {
                        "path_count": 131072,
                        "step_count": 50,
                        "calibration_path_count": 65536,
                    },
                )
            )
        baseline = None
        for dimension, refinement in profiles:
            experiment = copy.deepcopy(case)
            experiment["profiles"][backend].update(refinement)
            ensemble = seed_ensemble(experiment, reference, executable, backend)
            timing = native(executable, experiment, backend, 1)
            row = {
                "backend": backend,
                "dimension": dimension,
                "profile": experiment["profiles"][backend],
                "seed_ensemble": ensemble,
                "timing_seed_accuracy": accuracy(
                    timing["price"], reference, case["error_budget"]
                ),
            }
            if dimension == "baseline":
                if not ensemble["passed"]:
                    raise RuntimeError(
                        f"selected {backend} profile failed the seed ensemble"
                    )
                if not row["timing_seed_accuracy"]["passed"]:
                    raise RuntimeError(
                        f"selected {backend} profile failed the timing seed"
                    )
            if dimension == "pricing_paths":
                baseline = ensemble
            if baseline is not None and dimension != "pricing_paths":
                deltas = [
                    fine["price"] - coarse["price"]
                    for fine, coarse in zip(
                        ensemble["samples"], baseline["samples"], strict=True
                    )
                ]
                row["difference_from_pricing_paths"] = {
                    "mean": statistics.mean(deltas),
                    "mean_standard_error": statistics.stdev(deltas)
                    / len(deltas) ** 0.5,
                    "maximum_absolute": max(map(abs, deltas)),
                }
            document["experiments"].append(row)
            print(
                backend,
                dimension,
                "RMSE",
                ensemble["rmse"],
                "bias",
                ensemble["signed_bias"],
                "SD",
                ensemble["sample_stddev"],
                "max",
                ensemble["max_absolute_error"],
                "pass",
                ensemble["passed"],
                flush=True,
            )

    document["wall_seconds"] = time.monotonic() - started
    document["selected_profiles"] = case["profiles"]
    document["selection_rule"] = "Configured profiles pass both accuracy gates."
    reference["provenance"]["lsm_refinement"] = {
        "source": "calibration/american_monte_carlo.json",
        "experiments": [
            {
                **{key: value for key, value in row.items() if key != "seed_ensemble"},
                "metrics": {
                    key: value
                    for key, value in row["seed_ensemble"].items()
                    if key != "samples"
                },
            }
            for row in document["experiments"]
        ],
    }
    if executable_fingerprints_changed(executables, fingerprints):
        raise RuntimeError(
            "native executables changed during American Monte Carlo calibration"
        )
    write_report(HERE / "calibration/american_monte_carlo.json", document)
    write_report(
        HERE / "references/american_monte_carlo.json",
        {
            "schema_version": 1,
            "cases": [
                reference,
                {
                    "id": "mc-american-put-8-workers",
                    "value": reference["value"],
                    "uncertainty": reference["uncertainty"],
                    "provenance": {
                        "method": reference["provenance"]["method"],
                        "source": f"references/american_monte_carlo.json (mc-american-put); {NUMERICAL_REFERENCE}",
                    },
                },
            ],
        },
    )


if __name__ == "__main__":
    main()
